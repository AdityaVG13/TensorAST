//! Pull one independent region at a time. A region ends only where no state can
//! compete for a list, hold a capture, or complete across its edge.
use super::super::types::{
    CaptureQuantifier, Expr, NodeRef, Order, Pattern, Query, QueryCursor, QueryMatch, QueryText,
    Selector, Step, charge,
};
use super::capture_prefix::captures;
use super::model::{Entry, Page, Region, accepts_selector, effective_top, entries_into};
use super::pool;
use super::run::{RootFilter, build_fixed_root_filters, run_with_filters};
use crate::control::Control;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Horizon {
    Skip,
    Entry,
    Subtree,
}

struct RootTest<'q> {
    selector: &'q Selector,
    horizon: Horizon,
}

impl<'q> RootTest<'q> {
    fn local(
        pattern: &'q Pattern,
        order: Order,
        finite_lists: bool,
        control: Option<&dyn Control>,
        byte: u32,
    ) -> Option<Self> {
        let mut step = &pattern.step;
        while let Expr::Group(seq) = &step.expr {
            if !charge(control, byte, 1)
                || seq.steps.len() != 1
                || seq.trailing_anchor
                || step.quant != CaptureQuantifier::One
                || step.anchor
                || step.field.is_some()
                || !step.captures.is_empty()
            {
                return None;
            }
            step = &seq.steps[0];
        }
        let Expr::Node(selector, children, negated) = &step.expr else {
            return None;
        };
        if !pattern.rooted
            || pattern.directive
            || !fixed_extent(step, control, byte)
            || matches!(selector, Selector::Super(_, None)) && !children.steps.is_empty()
        {
            return None;
        }
        // Definite states can expose captures without completing. Keep those
        // releases in the same scope as the matches they can precede.
        if matches!(order, Order::Capture)
            && pattern.predicates.is_empty()
            && children.steps.iter().any(|s| {
                !charge(control, byte, 1)
                    || pattern
                        .definite_steps
                        .iter()
                        .any(|r| !charge(control, byte, 1) || r.contains(&s.offset))
            })
        {
            return None;
        }
        // At a finite limit a completed root can still own a list while a
        // descendant competes. Keep the outermost admission and all nested
        // admissions in the same scheduler, even for a childless query step.
        let horizon = if !finite_lists && children.steps.is_empty() && negated.is_empty() {
            Horizon::Entry
        } else {
            Horizon::Subtree
        };
        Some(Self { selector, horizon })
    }
}

fn fixed_extent(step: &Step, control: Option<&dyn Control>, byte: u32) -> bool {
    charge(control, byte, 1)
        && step.quant == CaptureQuantifier::One
        && match &step.expr {
            Expr::Node(_, seq, _) | Expr::Group(seq) => {
                seq.steps.iter().all(|s| fixed_extent(s, control, byte))
            }
            Expr::Alternation(arms) => arms.iter().all(|s| fixed_extent(s, control, byte)),
        }
}

struct Frontier<'q, 't, 'l> {
    tests: Vec<RootTest<'q>>,
    pending: Option<NodeRef<'t, 'l>>,
    parents: Vec<(NodeRef<'t, 'l>, u32)>,
}

impl<'t, 'l> Frontier<'_, 't, 'l> {
    fn first_child_in_window(
        parent: NodeRef<'t, 'l>,
        start_byte: u32,
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        if start_byte == 0 {
            return Some(0);
        }
        let count = parent.child_count();
        let mut lo = 0_u32;
        let mut hi = count;
        while lo < hi {
            if !charge(control, parent.start_byte(), 1) {
                return None;
            }
            let mid = lo + (hi - lo) / 2;
            let Some(c) = parent.child(mid) else { break };
            if c.end_byte() < start_byte {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Some(lo)
    }

    fn take(
        &mut self,
        query: &Query,
        cursor: &QueryCursor,
        control: Option<&dyn Control>,
    ) -> Option<(NodeRef<'t, 'l>, Horizon, u32)> {
        let max_depth = cursor.max_start_depth;
        let bytes = &cursor.bytes;
        let byte_start = cursor
            .containing_bytes
            .as_ref()
            .map_or(bytes.start, |r| bytes.start.max(r.start));
        let has_window = bytes.start > 0
            || bytes.end != u32::MAX
            || cursor.points.start != (0, 0)
            || cursor.points.end != (u32::MAX, u32::MAX)
            || cursor.containing_bytes.is_some()
            || cursor.containing_points.is_some();
        // Finite match limits must still observe match-limit pressure across
        // the tree for parity with whole-tree execution.
        let prune_window = has_window && cursor.budget().is_none();

        loop {
            let node = match self.pending.take() {
                Some(root) => {
                    if prune_window && !cursor.intersects_for_descent(root) {
                        return None;
                    }
                    root
                }
                None => loop {
                    let (parent, next) = self.parents.last_mut()?;
                    if !charge(control, parent.start_byte(), 1) {
                        return None;
                    }
                    if let Some(child) = parent.child(*next) {
                        *next += 1;
                        if prune_window {
                            if bytes.end != u32::MAX && child.start_byte() >= bytes.end {
                                self.parents.pop();
                                continue;
                            }
                            if let Some(cb) = &cursor.containing_bytes
                                && child.start_byte() > cb.end
                            {
                                self.parents.pop();
                                continue;
                            }
                            let non_monotonic_points = child.has_declared_range_origins();
                            if !cursor.intersects_for_descent(child)
                                || !child.query_parent_range().is_none_or(|r| {
                                    cursor.intersects_span_for_descent(r, non_monotonic_points)
                                })
                            {
                                continue;
                            }
                        }
                        break child;
                    }
                    self.parents.pop();
                },
            };
            let depth = u32::try_from(self.parents.len()).unwrap_or(u32::MAX);
            if !charge(control, node.start_byte(), self.tests.len()) {
                return None;
            }
            let horizon = self
                .tests
                .iter()
                .filter(|test| accepts_selector(test.selector, query, node, control))
                .map(|test| test.horizon)
                .max()
                .unwrap_or(Horizon::Skip);
            if horizon != Horizon::Subtree
                && max_depth.is_none_or(|max| depth < max)
                && node.child_count() != 0
            {
                let first = if prune_window {
                    Self::first_child_in_window(node, byte_start, control)?
                } else {
                    0
                };
                if first < node.child_count() {
                    self.parents.push((node, first));
                }
            }
            if horizon != Horizon::Skip {
                return Some((node, horizon, depth));
            }
        }
    }
}

enum Scope<'q, 't, 'l> {
    Whole(Option<NodeRef<'t, 'l>>),
    Local(Frontier<'q, 't, 'l>),
}

struct QueryProgress<'t, 'l> {
    stack: Vec<(NodeRef<'t, 'l>, Option<u32>)>,
    reached: crate::fasthash::FastMap<u32, bool>,
    work: u32,
    byte: u32,
}

impl<'t, 'l> QueryProgress<'t, 'l> {
    fn new(root: NodeRef<'t, 'l>) -> Self {
        Self {
            stack: vec![(root, None)],
            reached: std::collections::HashMap::default(),
            work: 0,
            byte: root.start_byte(),
        }
    }

    fn advance(
        &mut self,
        target: Option<(NodeRef<'t, 'l>, bool)>,
        callback: &mut dyn FnMut(u32) -> bool,
    ) -> bool {
        // The pinned cursor reports every thousand navigation operations.
        // Matcher work, predicate reads and rows delivered are not visits.
        const VISITS_PER_NOTIFICATION: u32 = 1000;
        if target.is_some_and(|(node, leave)| {
            self.reached
                .get(&node.index())
                .is_some_and(|&left| left || !leave)
        }) {
            return true;
        }
        while let Some(&(node, next)) = self.stack.last() {
            let (before, tail) = node.query_steps();
            let (work, leave) = match next {
                None => {
                    self.byte = node.start_byte();
                    let work = if self.stack.len() == 1 {
                        1
                    } else {
                        before.saturating_add(1)
                    };
                    if let Some(top) = self.stack.last_mut() {
                        top.1 = Some(0);
                    }
                    (work, false)
                }
                Some(next) => {
                    if let Some(child) = node.child(next) {
                        if let Some(top) = self.stack.last_mut() {
                            top.1 = Some(next + 1);
                        }
                        self.stack.push((child, None));
                        continue;
                    }
                    self.stack.pop();
                    self.byte = node.start_byte();
                    (tail.saturating_add(1), true)
                }
            };
            self.work = self.work.saturating_add(work);
            while self.work >= VISITS_PER_NOTIFICATION {
                self.work -= VISITS_PER_NOTIFICATION;
                if !callback(self.byte) {
                    return false;
                }
            }
            self.reached.insert(node.index(), leave);
            if target == Some((node, leave)) {
                break;
            }
        }
        true
    }
}

/// One query traversal. Pulling or dropping it is the only way it does work.
/// States with cross-subtree dependencies retain their common scheduling scope.
pub struct QueryWalk<'q, 't, 'l> {
    cursor: &'q mut QueryCursor,
    query: &'q Query,
    order: Order,
    scope: Scope<'q, 't, 'l>,
    page: Option<Page<'t, 'l>>,
    base: u32,
    next_id: u32,
    progress: Option<QueryProgress<'t, 'l>>,
    progress_nodes: Vec<NodeRef<'t, 'l>>,
    entries_buf: Vec<Entry<'t, 'l>>,
    children_buf: Vec<usize>,
    walk_stack: Vec<(NodeRef<'t, 'l>, Option<usize>)>,
    fixed_filters: Option<Vec<RootFilter<'q>>>,
    stopped: bool,
}

impl<'q, 't, 'l> QueryWalk<'q, 't, 'l> {
    pub(in crate::query) fn new(
        cursor: &'q mut QueryCursor,
        query: &'q Query,
        root: NodeRef<'t, 'l>,
        order: Order,
        control: Option<&dyn Control>,
    ) -> Self {
        let finite_lists = cursor.budget().is_some();
        // A blocked finished capture may retain its list through the next
        // rooted entry. A subtree boundary is not a capture pause.
        let shared_captures = matches!(order, Order::Capture)
            && pool::selected(cursor, query)
            && query.patterns.iter().all(|p| p.disabled || p.predicates.is_empty())
            && query.patterns.iter().any(|p| {
                !p.disabled && matches!(&effective_top(&p.step).expr, Expr::Node(_, seq, _) if !seq.steps.is_empty())
            });
        // The depth filter restricts results, not which states use the list pool.
        let tests = (charge(control, root.start_byte(), query.patterns.len())
            && !root.has_changes()
            && !shared_captures
            && (!finite_lists || cursor.max_start_depth.is_none()))
        .then(|| {
            query
                .patterns
                .iter()
                .filter(|p| !p.disabled)
                .map(|p| RootTest::local(p, order, finite_lists, control, root.start_byte()))
                .collect::<Option<Vec<_>>>()
        })
        .flatten();
        let scope = match tests {
            Some(tests) => Scope::Local(Frontier {
                pending: (!tests.is_empty()).then_some(root),
                parents: Vec::new(),
                tests,
            }),
            None => Scope::Whole(Some(root)),
        };
        cursor.exceeded = false;
        Self {
            cursor,
            query,
            order,
            scope,
            page: None,
            base: 0,
            next_id: 0,
            progress: None,
            progress_nodes: Vec::new(),
            entries_buf: Vec::new(),
            children_buf: Vec::new(),
            walk_stack: Vec::new(),
            fixed_filters: None,
            stopped: false,
        }
    }

    /// Resume using the supplied predicate text. No text borrow survives a pull.
    pub fn next_with(
        &mut self,
        source: &[u8],
        mut text: QueryText<'_, 't, 'l>,
    ) -> Option<(QueryMatch<'t, 'l>, usize)> {
        self.pull(source, &mut text, None)
    }

    /// Enable notifications for the streaming public cursor. Private bounded
    /// executions use a separate permission and publish their batch atomically.
    #[doc(hidden)]
    pub(in crate::query) fn with_cursor_progress(mut self, root: NodeRef<'t, 'l>) -> Self {
        self.progress = Some(QueryProgress::new(root));
        self
    }

    /// Advance to the next complete row, unless a progress callback refuses.
    #[doc(hidden)]
    pub fn next_with_progress(
        &mut self,
        source: &[u8],
        mut text: QueryText<'_, 't, 'l>,
        callback: &mut dyn FnMut(u32) -> bool,
    ) -> Option<(QueryMatch<'t, 'l>, usize)> {
        let row = self.pull_observed(source, &mut text, None, Some(callback));
        if row.is_none() {
            self.stopped = true;
        }
        row
    }

    pub(in crate::query) fn pull(
        &mut self,
        source: &[u8],
        text: &mut QueryText<'_, 't, 'l>,
        control: Option<&dyn Control>,
    ) -> Option<(QueryMatch<'t, 'l>, usize)> {
        self.pull_observed(source, text, control, None)
    }

    #[allow(clippy::too_many_lines)]
    fn pull_observed(
        &mut self,
        source: &[u8],
        text: &mut QueryText<'_, 't, 'l>,
        control: Option<&dyn Control>,
        mut callback: Option<&mut dyn FnMut(u32) -> bool>,
    ) -> Option<(QueryMatch<'t, 'l>, usize)> {
        if self.stopped {
            return None;
        }
        loop {
            if let Some((mut matched, index, finish)) = self
                .page
                .as_mut()
                .and_then(|page| page.next(control, &mut self.cursor.exceeded))
            {
                if let (Some(progress), Some(callback)) =
                    (&mut self.progress, callback.as_deref_mut())
                {
                    let target = self
                        .progress_nodes
                        .get(finish / 2)
                        .map(|&node| (node, finish % 2 != 0));
                    if !progress.advance(target, callback) {
                        return None;
                    }
                }
                matched.id = self.base.wrapping_add(matched.id);
                return Some((matched, index));
            }
            self.page = None;
            let region = match &mut self.scope {
                Scope::Whole(root) => root.take().map(|node| (node, Horizon::Subtree, 0)),
                Scope::Local(frontier) => frontier.take(self.query, self.cursor, control),
            };
            let Some((node, horizon, depth)) = region else {
                if let (Some(progress), Some(callback)) =
                    (&mut self.progress, callback.as_deref_mut())
                {
                    progress.advance(None, callback);
                }
                return None;
            };
            if let (Some(progress), Some(callback)) = (&mut self.progress, callback.as_deref_mut())
                && !progress.advance(Some((node, false)), callback)
            {
                return None;
            }
            let single;
            let (nodes, children) = if horizon == Horizon::Entry {
                single = [Entry {
                    node,
                    children_start: 0,
                    children_end: 0,
                    parent: None,
                    position: 0,
                    exit: 1,
                }];
                (&single[..], &[][..])
            } else {
                entries_into(
                    node,
                    control,
                    &mut self.entries_buf,
                    &mut self.children_buf,
                    &mut self.walk_stack,
                );
                (&self.entries_buf[..], &self.children_buf[..])
            };
            if self.progress.is_some() {
                self.progress_nodes.clear();
                self.progress_nodes
                    .extend(nodes.iter().map(|entry| entry.node));
            }
            let fixed_roots = matches!(self.scope, Scope::Local(_));
            let cached_filters = if fixed_roots && control.is_none() {
                Some(
                    self.fixed_filters
                        .get_or_insert_with(|| build_fixed_root_filters(self.query))
                        .as_slice(),
                )
            } else {
                None
            };
            let region = Region {
                root: node,
                nodes,
                children,
                execution_root: depth == 0,
                fixed_roots,
            };
            let mut settings = self.cursor.clone();
            settings.max_start_depth = settings.max_start_depth.map(|max| max - depth);
            let page = match self.order {
                Order::Capture => {
                    captures(&mut settings, self.query, region, source, text, control)?
                }
                Order::Match => {
                    let mut trace = pool::CaptureTrace::default();
                    let rows = run_with_filters(
                        &mut settings,
                        self.query,
                        region,
                        (source, text),
                        (false, control),
                        Some(&mut trace),
                        cached_filters,
                    )
                    .into_iter();
                    Page::Matches {
                        rows,
                        first_pressure: trace.first_pressure,
                    }
                }
            };
            self.cursor.exceeded |= settings.exceeded;
            self.base = self.next_id;
            self.next_id = self.next_id.wrapping_add(u32::try_from(page.ids_used()).unwrap_or(u32::MAX));
            self.page = Some(page);
        }
    }
}
