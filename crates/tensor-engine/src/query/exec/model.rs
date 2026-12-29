//! Core query-execution data types, node-table builder, and [`Matcher`] primitives.
//!
//! Leaf module for `query::exec`: depends only on `query::types` and `query::text`
//! so every execution submodule (`completion`, `stream`, `live`, `matcher`,
//! `pool`, `exposure`, `run`, `capture_prefix`, `pull`) forms a strict DAG.

use super::super::text;
use super::super::types::{
    CaptureQuantifier, Expr, FieldId, NodeRef, Query, QueryCursor, QueryMatch, Selector, Step,
    charge,
};
use crate::control::Control;

/// Path from the caller's search root, independent of region boundaries.
/// Finite pools still schedule invisible nodes, but cannot emit their matches.
#[derive(Clone, Copy)]
pub(super) struct Visit<'t, 'l> {
    pub(super) node: NodeRef<'t, 'l>,
    pub(super) depth: u32,
    pub(super) visible: bool,
}

impl<'t, 'l> Visit<'t, 'l> {
    pub(super) fn root(node: NodeRef<'t, 'l>, cursor: &QueryCursor) -> Self {
        Self {
            node,
            depth: 0,
            visible: !cursor.has_window() || cursor.intersects_for_descent(node),
        }
    }

    pub(super) fn child(self, node: NodeRef<'t, 'l>, cursor: &QueryCursor) -> Self {
        let visible = self.visible
            && (!cursor.has_window()
                || cursor.intersects_for_descent(node)
                    && node.query_parent_range().is_none_or(|range| {
                        cursor.intersects_span_for_descent(range, node.has_declared_range_origins())
                    }));
        Self {
            node,
            depth: self.depth + 1,
            visible,
        }
    }

    pub(super) fn entry(
        self,
        index: usize,
        parent: Option<usize>,
        position: usize,
        children_start: u32,
    ) -> Entry<'t, 'l> {
        Entry {
            node: self.node,
            depth: self.depth,
            visible: self.visible,
            children_start,
            children_end: children_start,
            parent,
            position,
            exit: index * 2 + 1,
        }
    }
}

pub(super) struct Entry<'t, 'l> {
    pub(super) node: NodeRef<'t, 'l>,
    pub(super) depth: u32,
    visible: bool,
    pub(super) children_start: u32,
    pub(super) children_end: u32,
    pub(super) parent: Option<usize>,
    pub(super) position: usize,
    pub(super) exit: usize,
}

#[cfg(all(test, feature = "compiler"))]
pub(super) struct NodeTable<'t, 'l> {
    pub(super) entries: Vec<Entry<'t, 'l>>,
    pub(super) children: Vec<usize>,
}

#[cfg(all(test, feature = "compiler"))]
impl NodeTable<'_, '_> {
    pub(super) fn children(&self, index: usize) -> &[usize] {
        let e = &self.entries[index];
        &self.children[e.children_start as usize..e.children_end as usize]
    }
}

#[derive(Clone, Debug)]
pub(super) struct Found {
    pub(super) captures: Vec<(usize, u32)>,
    pub(super) first: usize,
    pub(super) next: usize,
    pub(super) finish: usize,
    pub(super) provisional: bool,
}

pub(super) type OneStepFn<'a> = &'a dyn Fn(&Step, &[usize], usize) -> Vec<Found>;

pub(super) struct AncestorClaim {
    pub(super) pattern: usize,
    pub(super) first: usize,
    pub(super) step: usize,
    pub(super) global: usize,
    pub(super) valid: bool,
}

pub(super) struct Completed<'t, 'l> {
    pub(super) matched: QueryMatch<'t, 'l>,
    pub(super) origin: usize,
    pub(super) finish: usize,
    pub(super) serial: usize,
    pub(super) provisional: bool,
    pub(super) accepted: bool,
    pub(super) held_from: Option<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct Region<'a, 't, 'l> {
    pub(super) root: NodeRef<'t, 'l>,
    pub(super) nodes: &'a [Entry<'t, 'l>],
    pub(super) children: &'a [usize],
    pub(super) execution_root: bool,
    pub(super) fixed_roots: bool,
}

pub(super) struct Position {
    pub(super) serial: usize,
    pub(super) index: usize,
    pub(super) width: usize,
}

pub(super) enum Page<'t, 'l> {
    Matches {
        rows: std::vec::IntoIter<Completed<'t, 'l>>,
        first_pressure: Option<usize>,
    },
    Captures {
        matches: Vec<Completed<'t, 'l>>,
        positions: std::vec::IntoIter<Position>,
        ids_used: usize,
        pressure_remaining: Option<usize>,
    },
}

impl<'t, 'l> Page<'t, 'l> {
    pub(super) fn ids_used(&self) -> usize {
        match self {
            Self::Matches { rows, .. } => rows.len(),
            Self::Captures { ids_used, .. } => *ids_used,
        }
    }

    pub(super) fn next(
        &mut self,
        control: Option<&dyn Control>,
        exceeded: &mut bool,
    ) -> Option<(QueryMatch<'t, 'l>, usize, usize)> {
        match self {
            Self::Matches {
                rows,
                first_pressure,
            } => {
                for row in rows {
                    if !charge(control, row.matched.root.start_byte(), 1) {
                        return None;
                    }
                    if first_pressure.is_some_and(|at| at <= row.finish) {
                        *exceeded = true;
                        *first_pressure = None;
                    }
                    if row.accepted {
                        return Some((row.matched, 0, row.finish));
                    }
                }
                *exceeded |= first_pressure.take().is_some();
                None
            }
            Self::Captures {
                matches,
                positions,
                pressure_remaining,
                ..
            } => {
                let remaining = positions.len();
                let Some(Position {
                    serial,
                    index,
                    width,
                }) = positions.next()
                else {
                    *exceeded |= pressure_remaining.take().is_some();
                    return None;
                };
                let matched = &matches[serial].matched;
                charge(control, matched.captures[index].node.start_byte(), width).then(|| {
                    let row = QueryMatch {
                        id: matched.id,
                        pattern_index: matched.pattern_index,
                        captures: matched.captures[..width].to_vec(),
                        root: matched.root,
                    };
                    if *pressure_remaining == Some(remaining) {
                        *exceeded = true;
                        *pressure_remaining = None;
                    }
                    (row, index, matches[serial].finish)
                })
            }
        }
    }
}

pub(super) struct Matcher<'a, 't, 'l> {
    pub(super) query: &'a Query,
    pub(super) control: Option<&'a dyn Control>,
    pub(super) nodes: &'a [Entry<'t, 'l>],
    pub(super) children_buf: &'a [usize],
    pub(super) prefixes: std::cell::Cell<bool>,
    pub(super) budget: Option<usize>,
    pub(super) capture_mode: bool,
    pub(super) first_pressure: std::cell::Cell<Option<usize>>,
    pub(super) event: std::cell::Cell<usize>,
    pub(super) next_global: std::cell::Cell<usize>,
    pub(super) ancestors: std::cell::RefCell<Vec<AncestorClaim>>,
}

impl<'a, 't, 'l> Matcher<'a, 't, 'l> {
    pub(super) fn new(
        query: &'a Query,
        control: Option<&'a dyn Control>,
        nodes: &'a [Entry<'t, 'l>],
        children_buf: &'a [usize],
        budget: Option<usize>,
        capture_mode: bool,
    ) -> Self {
        Self {
            query,
            control,
            nodes,
            children_buf,
            prefixes: std::cell::Cell::new(false),
            budget,
            capture_mode,
            first_pressure: std::cell::Cell::new(None),
            event: std::cell::Cell::new(0),
            next_global: std::cell::Cell::new(0),
            ancestors: std::cell::RefCell::new(Vec::new()),
        }
    }

    #[inline]
    pub(super) fn children(&self, index: usize) -> &'a [usize] {
        let e = &self.nodes[index];
        &self.children_buf[e.children_start as usize..e.children_end as usize]
    }

    pub(super) fn note_pressure(&self) {
        if self.first_pressure.get().is_none() {
            self.first_pressure.set(Some(self.event.get()));
        }
    }

    pub(super) fn charge(&self, index: usize, work: usize) -> bool {
        charge(self.control, self.nodes[index].node.start_byte(), work)
    }

    /// Whether the parent of `child` is followed by a sibling of its own.
    pub(super) fn has_next_sibling(&self, child: usize) -> bool {
        let Some(parent) = self.nodes[child].parent else {
            return false;
        };
        let Some(grand) = self.nodes[parent].parent else {
            return false;
        };
        self.children(grand).last() != Some(&parent)
    }

    /// The list budget as a count; unbounded runs never reach it.
    pub(super) fn lists(&self) -> usize {
        self.budget.unwrap_or(usize::MAX)
    }

    pub(super) fn alloc(&self) -> usize {
        let g = self.next_global.get();
        self.next_global.set(g + 1);
        g
    }

    pub(super) fn same_captures(&self, index: usize, a: &[(usize, u32)], b: &[(usize, u32)]) -> bool {
        if !self.charge(index, 1) {
            return true;
        }
        if a.len() != b.len() {
            return false;
        }
        for (a, b) in a.iter().zip(b) {
            if !self.charge(index, 1) {
                return true;
            }
            if a != b {
                return false;
            }
        }
        true
    }

    pub(super) fn copy(&self, index: usize, found: &Found) -> Option<Found> {
        if !self.charge(index, 1) {
            return None;
        }
        let mut captures = Vec::with_capacity(found.captures.len());
        for &capture in &found.captures {
            if !self.charge(index, 1) {
                return None;
            }
            captures.push(capture);
        }
        Some(Found {
            captures,
            first: found.first,
            next: found.next,
            finish: found.finish,
            provisional: found.provisional,
        })
    }

    pub(super) fn remove<T>(&self, origin: usize, states: &mut Vec<T>, index: usize) -> Option<T> {
        for i in index..states.len() - 1 {
            if !self.charge(origin, 1) {
                return None;
            }
            states.swap(i, i + 1);
        }
        states.pop()
    }

    pub(super) fn any<T>(
        &self,
        index: usize,
        values: impl IntoIterator<Item = T>,
        mut predicate: impl FnMut(T) -> bool,
    ) -> bool {
        for value in values {
            if !self.charge(index, 1) || predicate(value) {
                return true;
            }
        }
        false
    }

    pub(super) fn count<T>(
        &self,
        index: usize,
        values: impl IntoIterator<Item = T>,
        mut predicate: impl FnMut(T) -> bool,
    ) -> usize {
        let mut count = 0;
        for value in values {
            if !self.charge(index, 1) {
                return count;
            }
            count += usize::from(predicate(value));
        }
        count
    }

    pub(super) fn admits_origin(&self, cursor: &QueryCursor, index: usize) -> bool {
        let entry = &self.nodes[index];
        entry.visible
            && cursor.max_start_depth.is_none_or(|max| entry.depth <= max)
            && cursor.admits_start(entry.node)
    }

    pub(super) fn accepts_node(&self, index: usize, selector: &Selector, negated: &[FieldId]) -> bool {
        self.selector(selector, self.nodes[index].node)
            && !self.any(index, negated, |field| {
                !matches!(
                    self.nodes[index].node.lookup_field_with(*field, || self.charge(index, 1)),
                    std::ops::ControlFlow::Continue(None)
                )
            })
    }

    pub(super) fn selector(&self, selector: &Selector, node: NodeRef<'_, '_>) -> bool {
        accepts_selector(selector, self.query, node, self.control)
    }

    /// On equal rank, a local list retires first. Synthetic claims reserve
    /// capacity but do not identify a waiter that can be retired.
    pub(super) fn retire_blocker<T, K: Ord>(
        &self,
        origin: usize,
        active: &mut Vec<T>,
        local_rank: impl Fn(&T) -> Option<K>,
        ancestor_rank: impl Fn(&AncestorClaim) -> K,
    ) -> Option<bool> {
        enum Owner {
            Local(usize),
            Ancestor(usize),
        }
        let mut best: Option<(K, Owner)> = None;
        for (index, waiter) in active.iter().enumerate() {
            if !self.charge(origin, 1) {
                return None;
            }
            if let Some(key) = local_rank(waiter)
                && best.as_ref().is_none_or(|(old, _)| key < *old)
            {
                best = Some((key, Owner::Local(index)));
            }
        }
        for (index, claim) in self.ancestors.borrow().iter().enumerate() {
            if !self.charge(origin, 1) {
                return None;
            }
            if claim.valid && claim.global != usize::MAX {
                let key = ancestor_rank(claim);
                if best.as_ref().is_none_or(|(old, _)| key < *old) {
                    best = Some((key, Owner::Ancestor(index)));
                }
            }
        }
        match best {
            None => return Some(false),
            Some((_, Owner::Local(index))) => {
                self.remove(origin, active, index)?;
            }
            Some((_, Owner::Ancestor(index))) => self.ancestors.borrow_mut()[index].valid = false,
        }
        Some(true)
    }
}

pub(super) fn entries_into<'t, 'l>(
    root: Visit<'t, 'l>,
    cursor: &QueryCursor,
    control: Option<&dyn Control>,
    out: &mut Vec<Entry<'t, 'l>>,
    children: &mut Vec<usize>,
    stack: &mut Vec<(Visit<'t, 'l>, Option<usize>)>,
) {
    out.clear();
    children.clear();
    stack.clear();
    stack.push((root, None));
    while let Some((visit, parent)) = stack.pop() {
        let node = visit.node;
        if !charge(control, node.start_byte(), 1) {
            out.clear();
            children.clear();
            return;
        }
        let index = out.len();
        let position = if let Some(parent) = parent {
            let pe = &mut out[parent];
            let pos = (pe.children_end - pe.children_start) as usize;
            children[pe.children_start as usize + pos] = index;
            pe.children_end += 1;
            pos
        } else {
            0
        };
        let count = node.child_count();
        let Ok(children_start) = u32::try_from(children.len()) else {
            out.clear();
            children.clear();
            return;
        };
        if count != 0 {
            let Some(new_len) = children.len().checked_add(count as usize) else {
                out.clear();
                children.clear();
                return;
            };
            if u32::try_from(new_len).is_err() || !charge(control, node.start_byte(), count as usize)
            {
                out.clear();
                children.clear();
                return;
            }
            children.resize(new_len, 0);
        }
        out.push(visit.entry(index, parent, position, children_start));
        for i in (0..count).rev() {
            if !charge(control, node.start_byte(), 0) {
                out.clear();
                children.clear();
                return;
            }
            if let Some(child) = node.child(i) {
                stack.push((visit.child(child, cursor), Some(index)));
            }
        }
    }
    for i in (0..out.len()).rev() {
        if !charge(control, out[i].node.start_byte(), 1) {
            out.clear();
            children.clear();
            return;
        }
        let end = out[i].children_end as usize;
        if end > out[i].children_start as usize {
            let last = children[end - 1];
            out[i].exit = out[last].exit;
        }
    }
}

#[cfg(all(test, feature = "compiler"))]
pub(super) fn entries<'t, 'l>(
    root: Visit<'t, 'l>,
    cursor: &QueryCursor,
    control: Option<&dyn Control>,
) -> NodeTable<'t, 'l> {
    let mut out = Vec::new();
    let mut children = Vec::new();
    let mut stack = Vec::new();
    entries_into(root, cursor, control, &mut out, &mut children, &mut stack);
    NodeTable {
        entries: out,
        children,
    }
}

pub(super) fn accepts_selector(
    selector: &Selector,
    query: &Query,
    node: NodeRef<'_, '_>,
    control: Option<&dyn Control>,
) -> bool {
    let same = |id| {
        if id == crate::language::ERROR {
            return node.is_error();
        }
        query
            .kinds
            .get(usize::from(id))
            .is_some_and(|(name, named)| {
                *named == node.is_named()
                    && if control.is_none() {
                        name.as_bytes() == node.kind().as_bytes()
                    } else {
                        text::equal(
                            name.as_bytes(),
                            node.kind().as_bytes(),
                            control,
                            node.start_byte(),
                        )
                    }
            })
    };
    match selector {
        // Neither wildcard matches an ERROR node (corpora/engine-query-v1/
        // lane06-json-*wildcard*); only `(ERROR)` names it.
        Selector::Any => !node.is_error(),
        Selector::Named => node.is_named() && !node.is_error(),
        Selector::Symbol(id) => same(*id),
        Selector::Super(id, sub) => node.has_supertype(*id) && sub.is_none_or(same),
        Selector::Missing { kind, supertype } => {
            node.is_missing()
                && supertype.is_none_or(|id| node.has_supertype(id))
                && kind.is_none_or(same)
        }
    }
}

pub(super) fn effective_top(step: &Step) -> &Step {
    let mut cur = step;
    loop {
        match &cur.expr {
            Expr::Group(seq)
                if seq.steps.len() == 1
                    && cur.captures.is_empty()
                    && cur.field.is_none()
                    && !cur.anchor
                    && matches!(cur.quant, CaptureQuantifier::One) =>
            {
                cur = &seq.steps[0];
            }
            _ => return cur,
        }
    }
}

pub(super) fn optional_empty(step: &Step, index: usize, mut found: Vec<Found>) -> Vec<Found> {
    if found.is_empty()
        && matches!(
            step.quant,
            CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
        )
    {
        found.push(Found {
            captures: Vec::new(),
            first: index,
            next: 0,
            finish: index * 2,
            provisional: false,
        });
    }
    found
}

pub(super) fn repeated(step: &Step) -> bool {
    matches!(
        step.quant,
        CaptureQuantifier::OneOrMore | CaptureQuantifier::ZeroOrMore
    )
}

pub(super) fn retained_width(step: &Step, control: Option<&dyn Control>, byte: u32) -> usize {
    if !charge(control, byte, 1) {
        return 0;
    }
    match &step.expr {
        Expr::Node(_, sequence, _) | Expr::Group(sequence) => {
            let mut captured = 0usize;
            let mut width = 0;
            for step in &sequence.steps {
                if !charge(control, byte, 1) {
                    return 0;
                }
                captured += usize::from(!step.captures.is_empty());
                width = width.max(retained_width(step, control, byte));
            }
            captured.max(width)
        }
        Expr::Alternation(alternatives) => {
            let mut width = 0;
            for step in alternatives {
                if !charge(control, byte, 1) {
                    return 0;
                }
                width = width.max(retained_width(step, control, byte));
            }
            width
        }
    }
}
