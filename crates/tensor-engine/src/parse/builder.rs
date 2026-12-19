//! Reduction arena. Hidden lists stay as ropes until one linear public-view pass.

use super::input::permit;
use crate::control::{Control, Phase};
use crate::language::{ChildInfo, ERROR, FieldId, Language, SymbolId};
use crate::table::StateId;
use crate::tree::{
    EditFact, EditFacts, FLAG_EXTRA, FLAG_EXTRA_SCOPE, FLAG_HAS_ERROR, FLAG_MISSING, FLAG_NESTED,
    Node, NodeRef, ReusedIdentity, Tree,
};
use std::cell::RefCell;

pub(super) const NONE: u32 = u32::MAX;

// Raw arena only. A provisional field on a paired group needs a syntax owner.
const PENDING_FIELD: u8 = 32;

#[derive(Clone, Copy)]
pub(super) struct Edge {
    pub node: u32,
    pub info: ChildInfo,
}

/// Handle into the publish walk's supertype arena: innermost link and depth.
#[derive(Clone, Copy)]
struct Supers {
    head: u32,
    len: u32,
}

impl Supers {
    const EMPTY: Self = Self { head: NONE, len: 0 };
}

/// One open raw node of the publish walk: its unread edges and what its
/// descendants inherit. The walk reads each raw edge in place, in source order.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy)]
struct Walk {
    symbol: SymbolId,
    next: u32,
    end: u32,
    start: u32,
    field: FieldId,
    field_path: u32,
    pending_field: bool,
    extra: bool,
    supers: Supers,
    auxiliary: bool,
    /// End of the previous raw sibling read in this frame; the node's own
    /// padding start until the first edge is read.
    previous_end: u32,
    query_parent: Option<(u32, u32)>,
    /// This frame's raw node is reached by first-sibling edges only.
    spine: bool,
    /// No edge has been read in this frame yet.
    first: bool,
    /// First edge past the extras read so far that is not an extra: the
    /// structural sibling whose child index those extras share.
    structural: u32,
}

impl Walk {
    fn new(
        node: Node,
        field: FieldId,
        field_path: u32,
        extra: bool,
        supers: Supers,
        auxiliary: bool,
        fact: EditFact,
    ) -> Self {
        Self {
            symbol: node.symbol,
            next: node.first_child,
            end: node.first_child + node.child_count,
            start: node.start,
            field,
            field_path,
            pending_field: node.flags & PENDING_FIELD != 0,
            extra,
            supers,
            auxiliary,
            previous_end: fact.padding_start,
            query_parent: None,
            spine: fact.spine,
            first: true,
            structural: node.first_child,
        }
    }

    /// After an extra edge, move `structural` to the next edge that is not an
    /// extra. It only moves forward, so a frame passes each edge once.
    fn pass_extras(
        &mut self,
        builder: &Builder,
        raw_node: Node,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if raw_node.flags & FLAG_EXTRA == 0 {
            return Some(());
        }
        self.structural = self.structural.max(self.next);
        while self.structural < self.end {
            permit(control, Phase::Publish, raw_node.start, 1).then_some(())?;
            let sibling = builder.edges[self.structural as usize].node;
            if builder.nodes[sibling as usize].flags & FLAG_EXTRA == 0 {
                break;
            }
            self.structural += 1;
        }
        Some(())
    }

    /// The alias an extra borrows from the structural sibling after it.
    fn alias_ahead(&self, builder: &Builder, raw_node: Node) -> Option<SymbolId> {
        if raw_node.flags & FLAG_EXTRA == 0 || self.structural >= self.end {
            return None;
        }
        builder.edges[self.structural as usize].info.alias
    }
}

pub(super) struct Builder {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    /// Unfinished EOF island: its wrapper is absorbed into the final ERROR root.
    pub(super) open_error: Option<u32>,
    skipped_units: crate::fasthash::FastSet<u32>,
    identities: crate::fasthash::FastMap<u32, ReusedIdentity>,
    copied_query_parents: crate::fasthash::FastMap<u32, (u32, u32)>,
    /// Visible-node weight per raw node; recovery asks the same subtrees
    /// repeatedly and raw nodes never change after they are built.
    weights: RefCell<Vec<Option<u32>>>,
}

impl Builder {
    pub fn new(bytes: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(bytes / 2 + 8),
            edges: Vec::with_capacity(bytes / 2 + 8),
            open_error: None,
            skipped_units: crate::fasthash::FastSet::default(),
            identities: crate::fasthash::FastMap::default(),
            copied_query_parents: crate::fasthash::FastMap::default(),
            weights: RefCell::new(Vec::new()),
        }
    }

    pub fn node(&self, id: u32) -> Node {
        self.nodes[id as usize]
    }

    pub(super) fn mark_pending_group_field(
        &mut self,
        language: &Language,
        raw: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let mut group = self.node(self.edges[self.node(raw).first_child as usize].node);
        while !language.is_visible(group.symbol) {
            permit(control, Phase::Recover, group.start, 1).then_some(())?;
            if group.child_count != 1 {
                return Some(());
            }
            let edge = self.edges[group.first_child as usize];
            if edge.info != ChildInfo::default() {
                return Some(());
            }
            group = self.node(edge.node);
        }
        if group.child_count < 2 {
            return Some(());
        }
        let open = self.node(self.edges[group.first_child as usize].node);
        let close =
            self.node(self.edges[(group.first_child + group.child_count - 1) as usize].node);
        if open.start < open.end
            && open.end <= close.start
            && close.start < close.end
            && (open.flags | close.flags) & (FLAG_EXTRA | FLAG_MISSING) == 0
            && super::facts::paired_closer(language, open.symbol, group.start, control)
                == Some(close.symbol)
        {
            self.nodes[raw as usize].flags |= PENDING_FIELD;
        }
        control.is_none_or(|c| c.failure().is_none()).then_some(())
    }

    /// Only actual unit copying supplies identity, never source similarity.
    pub(super) fn retain_identity(&mut self, raw: u32, previous: NodeRef<'_, '_>, interior: bool) {
        if interior && let Some(r) = previous.query_parent_range() {
            self.copied_query_parents
                .insert(raw, (r.start_byte, r.end_byte));
        }
        self.identities.insert(
            raw,
            ReusedIdentity {
                index: raw,
                identity: previous.id(),
                symbol: previous.symbol(),
                start: previous.start_byte(),
                end: previous.end_byte(),
                children: previous.child_count(),
                flags: if previous.is_extra() { FLAG_EXTRA } else { 0 },
            },
        );
    }

    /// A plain binary fold of a repetition, with no observable field, alias or
    /// extra on either join edge. Leaf units may themselves contain syntax.
    fn repeat_pair(&self, raw: u32) -> Option<(u32, u32)> {
        let node = self.node(raw);
        if node.child_count != 2 {
            return None;
        }
        let at = node.first_child as usize;
        let (a, b) = (self.edges[at], self.edges[at + 1]);
        [a, b]
            .iter()
            .all(|e| {
                e.info == ChildInfo::default()
                    && self.node(e.node).symbol == node.symbol
                    && self.node(e.node).flags & FLAG_EXTRA == 0
            })
            .then_some((a.node, b.node))
    }

    #[allow(clippy::option_option)]
    fn repeat_fold(
        &self,
        raw: u32,
        at: u32,
        control: Option<&dyn Control>,
    ) -> Option<Option<(u32, u32)>> {
        let node = self.node(raw);
        if node.child_count <= 2 {
            return Some(self.repeat_pair(raw));
        }
        if !permit(control, Phase::Publish, at, node.child_count as usize) {
            return None;
        }
        let first = node.first_child as usize;
        let mut children = self.edges[first..first + node.child_count as usize]
            .iter()
            .filter(|edge| self.node(edge.node).flags & FLAG_EXTRA == 0);
        let pair = match (children.next(), children.next(), children.next()) {
            (Some(left), Some(right), None)
                if [left, right].into_iter().all(|edge| {
                    edge.info == ChildInfo::default() && self.node(edge.node).symbol == node.symbol
                }) =>
            {
                Some((left.node, right.node))
            }
            _ => None,
        };
        Some(pair)
    }

    /// Charge the closed repeat's halving passes to progress without rotating raw nodes.
    fn observe_repeat_balance(&self, root: u32, at: u32, control: &dyn Control) -> Option<()> {
        let Some((mut prefix, _)) = self.repeat_fold(root, at, Some(control))? else {
            return Some(());
        };
        let mut spine = 0_usize;
        while let Some((left, _)) = self.repeat_fold(prefix, at, Some(control))? {
            if !control.charge(Phase::Publish, at, 1) {
                return None;
            }
            spine += 1;
            prefix = left;
        }
        Self::observe_balancing_passes(spine, at, control)
    }

    fn observe_balancing_passes(mut spine: usize, at: u32, control: &dyn Control) -> Option<()> {
        // Pinned cadence: a pass charges full groups of rotations, at least one decision.
        const ROTATIONS_PER_DECISION: usize = 16;
        while spine >= 2 {
            spine /= 2;
            if !control.advance_parse_in(
                Phase::Publish,
                at,
                (spine / ROTATIONS_PER_DECISION).max(1),
            ) {
                return None;
            }
        }
        Some(())
    }

    /// A finished repeat keeps the outermost right unit. Its closed left
    /// spine pairs adjoining units from the right. Higher rotations join
    /// groups, not visible children; only the first pairing changes a leaf
    /// unit's nearest branching parent. Record those ranges, not another tree.
    fn repeat_query_parents(
        &self,
        raw: u32,
        parents: &mut crate::fasthash::FastMap<u32, (u32, u32)>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let Some((mut prefix, _)) = self.repeat_pair(raw) else {
            return Some(());
        };
        while let Some((prior, right)) = self.repeat_pair(prefix) {
            if !permit(control, Phase::Publish, self.node(prefix).start, 1) {
                return None;
            }
            let Some((rest, left)) = self.repeat_pair(prior) else {
                break;
            };
            if self.repeat_pair(rest).is_none()
                || self.repeat_pair(left).is_some()
                || self.repeat_pair(right).is_some()
            {
                break;
            }
            let bounds = (self.node(left).start, self.node(right).end);
            for unit in [left, right] {
                if self.node(unit).child_count == 1 {
                    parents.insert(unit, bounds);
                }
            }
            prefix = rest;
        }
        Some(())
    }

    fn collapses_single_repeat(
        language: &Language,
        owner: SymbolId,
        repeat: SymbolId,
        at: u32,
        control: Option<&dyn Control>,
    ) -> Option<bool> {
        // The sole nonempty alternative of a bare repeat exposes its only
        // unit directly. A repeat in a sequence keeps its unary wrapper.
        if !permit(control, Phase::Publish, at, 1) {
            return None;
        }
        Some(language.bare_repeat_target(owner) == Some(repeat))
    }

    fn repeat_query_steps(
        &self,
        root: u32,
        joins: &mut crate::fasthash::FastMap<u32, u32>,
        scratch: &mut RepeatScratch,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let Some((prefix, _)) = self.repeat_fold(root, self.node(root).start, control)? else {
            return Some(());
        };
        scratch.units.clear();
        scratch.pending.clear();
        scratch.pending.push(prefix);
        while let Some(id) = scratch.pending.pop() {
            if !permit(control, Phase::Publish, self.node(id).start, 1) {
                return None;
            }
            if let Some((left, right)) = self.repeat_fold(id, self.node(id).start, control)? {
                joins.insert(id, 0);
                scratch.pending.extend([right, left]);
            } else {
                scratch.units.push(id);
            }
        }
        self.balanced_prefix_visits(
            &scratch.units,
            1,
            &mut scratch.groups,
            control,
            |node, visits| {
                joins.insert(node, visits);
            },
        )?;
        joins.insert(root, 0);
        Some(())
    }

    fn balanced_prefix_visits(
        &self,
        units: &[u32],
        unit_visits: u32,
        groups: &mut Vec<(usize, usize, u32)>,
        control: Option<&dyn Control>,
        mut record: impl FnMut(u32, u32),
    ) -> Option<()> {
        // The closed prefix packs equal-size right groups. The enclosing
        // join stays put. Count visits without materializing the rotated tree.
        groups.clear();
        if units.is_empty() {
            return Some(());
        }
        groups.push((0, units.len(), 1_u32));
        while let Some((start, end, enters)) = groups.pop() {
            let group = &units[start..end];
            if !permit(control, Phase::Publish, self.node(group[0]).start, 1) {
                return None;
            }
            if let [unit] = group {
                record(*unit, enters + unit_visits);
            } else {
                let right_size = 1 << (usize::BITS - (group.len() - 1).leading_zeros() - 1);
                let split = end - right_size;
                groups.extend([(split, end, 0), (start, split, enters + 1)]);
            }
        }
        Some(())
    }

    pub(super) fn mark_skipped_unit(&mut self, node: u32) {
        self.skipped_units.insert(node);
    }

    fn error_rope(node: Node) -> bool {
        node.symbol == crate::language::END && node.child_count != 0
    }

    /// Each extension of an ERROR by a discarded grammatical node and a raw
    /// lexical error has a pivot between its old region and the new unit. After
    /// balancing, pivots stay in source order; only the join's entry moves.
    fn error_join_query_steps(
        &self,
        root: u32,
        visits: &mut crate::fasthash::FastMap<u32, u32>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let mut spine = Vec::new();
        let mut prefix = root;
        loop {
            let mut children = self.child_ids(prefix);
            let (Some(left), Some(pivot), Some(right), None) = (
                children.next(),
                children.next(),
                children.next(),
                children.next(),
            ) else {
                break;
            };
            if !Self::error_rope(self.node(left))
                || self.skipped_units.contains(&pivot)
                || !self.skipped_units.contains(&right)
                || self.node(right).symbol != ERROR
            {
                break;
            }
            permit(control, Phase::Publish, self.node(prefix).start, 1).then_some(())?;
            spine.push((prefix, right));
            prefix = left;
        }
        let [_, (outer, _), closed @ ..] = spine.as_slice() else {
            return Some(());
        };
        if closed.is_empty() {
            return Some(());
        }
        // The two rightmost groups remain on the outer spine. The first
        // hidden join still enters before the balanced prefix.
        visits.insert(*outer, 0);
        let mut units = vec![prefix];
        for &(join, unit) in closed.iter().rev() {
            visits.insert(join, 0);
            units.push(unit);
        }
        let mut groups = Vec::new();
        self.balanced_prefix_visits(&units, 0, &mut groups, control, |node, enters| {
            visits.insert(node, enters + u32::from(node == prefix));
        })
    }

    fn skipped_query_steps(
        &self,
        root: u32,
        steps: &mut crate::fasthash::FastMap<u32, (u32, usize)>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if self.skipped_units.is_empty() {
            return Some(());
        }
        let mut groups = Vec::new();
        let mut record = |run: &[u32], steps: &mut crate::fasthash::FastMap<_, _>| {
            if let Some((&last, prefix)) = run.split_last() {
                steps.insert(last, (1, 0));
                if let Some(&first) = prefix.first() {
                    self.balanced_prefix_visits(prefix, 1, &mut groups, control, |node, visits| {
                        let spine = if node == first { prefix.len() - 1 } else { 0 };
                        steps.insert(node, (visits, spine));
                    })?;
                }
            }
            Some(())
        };
        let mut run = Vec::new();
        let mut pending = vec![self.child_ids(root)];
        while let Some(children) = pending.last_mut() {
            let Some(id) = children.next() else {
                pending.pop();
                continue;
            };
            let node = self.node(id);
            if !permit(control, Phase::Publish, node.start, 1) {
                return None;
            }
            if Self::error_rope(node) {
                pending.push(self.child_ids(id));
            } else if self.skipped_units.contains(&id) {
                run.push(id);
            } else if !run.is_empty() {
                record(&run, steps)?;
                run.clear();
            }
        }
        record(&run, steps)
    }

    pub(super) fn is_open_error(&self, id: u32) -> bool {
        self.open_error == Some(id)
    }

    pub(super) fn child_ids(&self, id: u32) -> impl Iterator<Item = u32> + '_ {
        self.child_edges(id).iter().map(|edge| edge.node)
    }

    pub(super) fn child_edges(&self, id: u32) -> &[Edge] {
        let node = self.node(id);
        let start = node.first_child as usize;
        &self.edges[start..start + node.child_count as usize]
    }

    pub fn leaf(&mut self, symbol: SymbolId, start: u32, end: u32, extra: bool) -> u32 {
        let id = u32::try_from(self.nodes.len()).unwrap_or(u32::MAX);
        self.nodes.push(Node {
            symbol,
            grammar_symbol: symbol,
            start,
            end,
            flags: if extra { FLAG_EXTRA } else { 0 },
            parent: NONE,
            ..Node::default()
        });
        id
    }

    pub fn branch_with_control(
        &mut self,
        symbol: SymbolId,
        start: u32,
        end: u32,
        children: impl Iterator<Item = Edge>,
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        if !permit(control, Phase::Recognize, start, 1) {
            return None;
        }
        let first_child = u32::try_from(self.edges.len()).ok()?;
        let mut flags = if symbol == ERROR { FLAG_HAS_ERROR } else { 0 };
        let mut untracked = false;
        for edge in children {
            let node = self.nodes[edge.node as usize];
            if !permit(control, Phase::Recognize, node.start, 1) {
                return None;
            }
            let error_child = node.symbol == ERROR || node.flags & FLAG_MISSING != 0;
            untracked |= error_child;
            if error_child || node.flags & FLAG_HAS_ERROR != 0 {
                flags |= FLAG_HAS_ERROR;
            }
            self.edges.push(edge);
        }
        let id = u32::try_from(self.nodes.len()).ok()?;
        let child_count = u32::try_from(self.edges.len()).ok()?.checked_sub(first_child)?;
        self.nodes.push(Node {
            symbol,
            grammar_symbol: symbol,
            start,
            end,
            flags,
            public_states: if symbol != ERROR && untracked {
                crate::states::NodeStates::INVALID
            } else {
                crate::states::NodeStates::default()
            },
            first_child,
            child_count,
            parent: NONE,
            ..Node::default()
        });
        Some(id)
    }

    pub fn mark_extra(&mut self, id: u32) {
        self.nodes[id as usize].flags |= FLAG_EXTRA;
    }

    /// Extend one committed recovery region after a failed synchronization.
    /// An invisible arena rope retains the old edges without quadratic copying;
    /// END is never emitted as a public node or counted as a grammar child.
    pub fn extend_error_with_control(
        &mut self,
        id: u32,
        end: u32,
        children: impl Iterator<Item = Edge>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if !permit(control, Phase::Recover, end, 1) {
            return None;
        }
        let original = self.node(id);
        let rope = u32::try_from(self.nodes.len()).ok()?;
        self.nodes.push(Node {
            symbol: crate::language::END,
            grammar_symbol: crate::language::END,
            flags: original.flags & FLAG_HAS_ERROR,
            ..original
        });
        let first_child = u32::try_from(self.edges.len()).ok()?;
        self.edges.push(Edge {
            node: rope,
            info: ChildInfo::default(),
        });
        for edge in children {
            if !permit(control, Phase::Recover, self.node(edge.node).start, 1) {
                return None;
            }
            self.edges.push(edge);
        }
        let child_count = u32::try_from(self.edges.len()).ok()?.checked_sub(first_child)?;
        self.nodes[id as usize] = Node {
            end,
            first_child,
            child_count,
            ..original
        };
        Some(())
    }

    pub fn missing(&mut self, symbol: SymbolId, pos: u32) -> u32 {
        let node = self.leaf(symbol, pos, pos, false);
        self.nodes[node as usize].flags |= FLAG_MISSING | FLAG_HAS_ERROR;
        node
    }

    pub fn states(&mut self, id: u32, before: StateId, after: StateId) {
        let node = &mut self.nodes[id as usize];
        node.parse_state = before;
        node.next_parse_state = after;
    }
    pub fn public_states(
        &mut self,
        id: u32,
        entry: crate::states::PublicState,
        exit: crate::states::PublicState,
    ) {
        self.copy_public_states(id, crate::states::NodeStates::new(entry, exit));
    }

    pub(super) fn copy_public_states(&mut self, id: u32, states: crate::states::NodeStates) {
        self.nodes[id as usize].public_states = states;
    }

    pub(super) fn completion(&mut self, id: u32, origin: crate::states::PublicState) {
        self.nodes[id as usize].public_states.completion = origin;
    }

    /// An unclosed prefix returned to the same error island contributes
    /// error-mode leaves. A completed public branch owns its earlier reading.
    pub(super) fn discard_unfinished_prefix(
        &mut self,
        language: &Language,
        entries: impl Iterator<Item = u32>,
        after: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let mut pending: Vec<_> = entries.collect();
        let mut leaves = Vec::new();
        while let Some(id) = pending.pop() {
            if id == NONE {
                return Some(());
            }
            let node = self.node(id);
            if !permit(control, Phase::Recover, node.start, 1) {
                return None;
            }
            if node.start < after || node.flags & (FLAG_EXTRA | FLAG_HAS_ERROR) != 0 {
                return Some(());
            }
            if node.child_count == 0 {
                leaves.push(id);
                continue;
            }
            if language.is_visible(node.symbol) {
                return Some(());
            }
            for offset in 0..node.child_count {
                if !permit(control, Phase::Recover, node.start, 1) {
                    return None;
                }
                let edge = self.edges[(node.first_child + offset) as usize];
                if edge.info.alias.is_some() {
                    return Some(());
                }
                pending.push(edge.node);
            }
        }
        for id in leaves {
            self.nodes[id as usize].public_states = crate::states::NodeStates::default();
        }
        Some(())
    }

    /// The rightmost ordinary zero-width syntax, excluding MISSING and extras.
    pub fn empty_end(
        &self,
        language: &Language,
        mut id: u32,
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        loop {
            let node = self.node(id);
            if !permit(control, Phase::Recover, node.start, 1) {
                return None;
            }
            if node.start < node.end && language.is_visible(node.symbol) {
                return None;
            }
            let mut last = None;
            for edge in self.edges
                [node.first_child as usize..(node.first_child + node.child_count) as usize]
                .iter()
                .rev()
            {
                let child = self.node(edge.node);
                if !permit(control, Phase::Recover, child.start, 1) {
                    return None;
                }
                if child.flags & FLAG_EXTRA == 0 {
                    last = Some(edge.node);
                    break;
                }
            }
            match last {
                Some(child) => id = child,
                None => {
                    return (node.start == node.end && node.flags & FLAG_MISSING == 0)
                        .then_some(node.end);
                }
            }
        }
    }

    /// Count the public forest, not lexical leaves or raw LR stack entries.
    /// cost versus cost-hidden probes distinguish a visible expression (one
    /// discarded tree) from its hidden three-child counterpart (three trees).
    #[allow(clippy::too_many_lines)]
    pub fn error_weight(&self, language: &Language, id: u32, control: Option<&dyn Control>) -> u32 {
        struct Frame {
            id: u32,
            next: u32,
            sum: u32,
            started: bool,
        }
        let mut cache = self.weights.borrow_mut();
        if cache.len() < self.nodes.len() {
            cache.resize(self.nodes.len(), None);
        }
        if let Some(cached) = cache[id as usize] {
            return cached;
        }
        let root_node = self.nodes[id as usize];
        if !permit(control, Phase::Recover, root_node.start, 1) {
            return 0;
        }
        if root_node.flags & FLAG_EXTRA != 0 {
            cache[id as usize] = Some(0);
            return 0;
        }
        if language.is_visible(root_node.symbol) {
            cache[id as usize] = Some(1);
            return 1;
        }
        let mut stack = vec![Frame {
            id,
            next: 0,
            sum: 0,
            started: true,
        }];
        let mut result = 0;
        while let Some(top) = stack.last_mut() {
            let node = self.nodes[top.id as usize];
            if !top.started {
                top.started = true;
                if !permit(control, Phase::Recover, node.start, 1) {
                    return 0;
                }
                if node.flags & FLAG_EXTRA != 0 {
                    result = 0;
                    cache[top.id as usize] = Some(0);
                    stack.pop();
                    if let Some(parent) = stack.last_mut() {
                        parent.sum = parent.sum.saturating_add(0);
                    } else {
                        break;
                    }
                    continue;
                }
                if language.is_visible(node.symbol) {
                    result = 1;
                    cache[top.id as usize] = Some(1);
                    stack.pop();
                    if let Some(parent) = stack.last_mut() {
                        parent.sum = parent.sum.saturating_add(1);
                    } else {
                        break;
                    }
                    continue;
                }
                if let Some(cached) = cache[top.id as usize] {
                    result = cached;
                    stack.pop();
                    if let Some(parent) = stack.last_mut() {
                        parent.sum = parent.sum.saturating_add(cached);
                    } else {
                        break;
                    }
                    continue;
                }
            }
            if top.next < node.child_count {
                if !permit(control, Phase::Recover, node.start, 1) {
                    return 0;
                }
                let edge = self.edges[(node.first_child + top.next) as usize];
                top.next += 1;
                let child = self.nodes[edge.node as usize];
                if edge.info.alias.is_some() {
                    top.sum = top
                        .sum
                        .saturating_add(u32::from(child.flags & FLAG_EXTRA == 0));
                    continue;
                }
                if let Some(cached) = cache[edge.node as usize] {
                    top.sum = top.sum.saturating_add(cached);
                    continue;
                }
                stack.push(Frame {
                    id: edge.node,
                    next: 0,
                    sum: 0,
                    started: false,
                });
            } else {
                let value = top.sum;
                cache[top.id as usize] = Some(value);
                result = value;
                stack.pop();
                if let Some(parent) = stack.last_mut() {
                    parent.sum = parent.sum.saturating_add(value);
                } else {
                    break;
                }
            }
        }
        result
    }

    /// Hidden reductions do not close a public recovery island. Find its last
    /// exposed node without crossing a visible owner or an aliased child.
    pub fn trailing_error(
        &self,
        language: &Language,
        id: u32,
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        if id == NONE {
            return None;
        }
        let mut todo = vec![(id, false)];
        while let Some((id, aliased)) = todo.pop() {
            let node = self.node(id);
            if !permit(control, Phase::Recover, node.start, 1) {
                return None;
            }
            if aliased || node.symbol == ERROR || language.is_visible(node.symbol) {
                return (node.symbol == ERROR && node.flags & FLAG_HAS_ERROR != 0).then_some(id);
            }
            for offset in 0..node.child_count {
                if !permit(control, Phase::Recover, node.start, 1) {
                    return None;
                }
                let edge = self.edges[(node.first_child + offset) as usize];
                todo.push((edge.node, edge.info.alias.is_some()));
            }
        }
        None
    }

    /// Only the document boundary absorbs its outer extras and final separators.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn document_with_control(
        &mut self,
        root: u32,
        siblings: impl Iterator<Item = u32>,
        end: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if !permit(control, Phase::Publish, end, 1) {
            return None;
        }
        let original = self.nodes[root as usize];
        let first = u32::try_from(self.edges.len()).ok()?;
        let mut start = end;
        let mut flags = original.flags;
        for sibling in siblings {
            if !permit(control, Phase::Publish, self.node(sibling).start, 1) {
                return None;
            }
            let node = self.nodes[sibling as usize];
            if sibling != root || node.start != node.end {
                start = start.min(node.start);
            }
            flags |= node.flags & FLAG_HAS_ERROR;
            if sibling == root {
                for offset in 0..original.child_count {
                    if !permit(control, Phase::Publish, original.start, 1) {
                        return None;
                    }
                    let edge = self.edges[(original.first_child + offset) as usize];
                    self.edges.push(edge);
                }
            } else {
                self.edges.push(Edge {
                    node: sibling,
                    info: ChildInfo::default(),
                });
            }
        }
        let child_count = u32::try_from(self.edges.len()).ok()?.checked_sub(first)?;
        self.nodes[root as usize] = Node {
            start,
            end,
            first_child: first,
            child_count,
            flags,
            public_states: crate::states::NodeStates::default(),
            ..original
        };
        Some(())
    }

    #[allow(clippy::cast_possible_truncation)]
    pub fn finish_with_control<'l>(
        self,
        language: &'l Language,
        root: u32,
        source: &[u8],
        accepted_at: u32,
        control: Option<&dyn Control>,
    ) -> Option<Tree<'l>> {
        if control.is_some_and(|c| !c.checkpoint(Phase::Publish, self.node(root).start)) {
            return None;
        }
        let mut state = PublishState::new(&self, root, accepted_at);
        while let Some(job) = state.jobs.pop() {
            state.run_job(&self, language, job, control)?;
        }
        state.publish(language, source, control)
    }
}

/// One link per actual field edge, shared by all flattened descendants.
/// Resolving its first exposed child also resolves its unresolved prefix,
/// so a long hidden list does not copy or revisit a path per child.
struct FieldPath {
    field: FieldId,
    previous: u32,
    target: u32,
    inherited: bool,
}

#[derive(Clone, Copy)]
struct EdgeCtx {
    frame_symbol: SymbolId,
    edge_node: u32,
    raw_node: Node,
    parent: u32,
    first_child: u32,
    symbol: SymbolId,
    field: FieldId,
    field_path: u32,
    extra: bool,
    scoped: bool,
    auxiliary: bool,
    inherited_supers: Supers,
    gate: Option<(u32, u32)>,
    edge_fact: EditFact,
    error_visits: Option<u32>,
    alias_ahead: Option<SymbolId>,
}

#[derive(Default)]
struct RepeatScratch {
    units: Vec<u32>,
    pending: Vec<u32>,
    groups: Vec<(usize, usize, u32)>,
}

struct PublishState {
    nodes: Vec<Node>,
    children: Vec<u32>,
    supertypes: Vec<(u32, SymbolId)>,
    inherited_fields: Vec<(u32, FieldId)>,
    lookup_fields: Vec<(u32, FieldId, u32)>,
    search_fences: Vec<(u32, u32, u32, u32, SymbolId, Option<SymbolId>)>,
    extra_aliases: Vec<(u32, Option<SymbolId>)>,
    query_parents: Vec<(u32, u32, u32)>,
    repeat_parents: crate::fasthash::FastMap<u32, (u32, u32)>,
    repeat_steps: crate::fasthash::FastMap<u32, u32>,
    repeat_scratch: RepeatScratch,
    query_steps: Vec<(u32, u32)>,
    identities: Vec<ReusedIdentity>,
    facts: EditFacts,
    field_paths: Vec<FieldPath>,
    jobs: Vec<(u32, u32, EditFact)>,
    walk: Vec<Walk>,
    skipped_steps: crate::fasthash::FastMap<u32, (u32, usize)>,
    error_join_steps: crate::fasthash::FastMap<u32, u32>,
    links: Vec<(SymbolId, u32)>,
    damaged_root: bool,
    accepted_at: u32,
}

impl PublishState {
    fn new(builder: &Builder, root: u32, accepted_at: u32) -> Self {
        let end = builder.node(root).end;
        // No flatten-on-reduce: a left-recursive hidden repeat would copy its
        // entire prefix on every reduction. Each raw edge is visited once here.
        let mut nodes = Vec::with_capacity(builder.nodes.len());
        let mut identities = Vec::new();
        // Edit attribution reads the raw sibling order, which the spliced
        // public arena no longer carries.
        let mut facts = EditFacts::with_capacity(builder.nodes.len());
        if let Some(&identity) = builder.identities.get(&root) {
            identities.push(ReusedIdentity {
                index: 0,
                ..identity
            });
        }
        let mut root_node = builder.nodes[root as usize];
        root_node.end = end;
        root_node.parent = NONE;
        root_node.field = 0;
        root_node.flags &= !(FLAG_EXTRA | FLAG_NESTED | PENDING_FIELD);
        let damaged_root = root_node.symbol != ERROR && root_node.flags & FLAG_HAS_ERROR != 0;
        nodes.push(root_node);
        let root_fact = EditFact {
            padding_start: 0,
            spine: true,
        };
        facts.push(root_fact);
        Self {
            nodes,
            children: Vec::with_capacity(builder.edges.len()),
            supertypes: Vec::new(),
            inherited_fields: Vec::new(),
            lookup_fields: Vec::new(),
            search_fences: Vec::new(),
            extra_aliases: Vec::new(),
            query_parents: Vec::new(),
            repeat_parents: crate::fasthash::FastMap::default(),
            repeat_steps: crate::fasthash::FastMap::default(),
            repeat_scratch: RepeatScratch::default(),
            query_steps: {
                let mut v = Vec::with_capacity(builder.nodes.len());
                v.push((0, 0));
                v
            },
            identities,
            facts,
            field_paths: Vec::new(),
            jobs: {
                let mut v = Vec::with_capacity(builder.nodes.len().clamp(8, 256));
                v.push((root, 0_u32, root_fact));
                v
            },
            walk: Vec::with_capacity(32),
            skipped_steps: crate::fasthash::FastMap::default(),
            error_join_steps: crate::fasthash::FastMap::default(),
            links: Vec::new(),
            damaged_root,
            accepted_at,
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn run_job(
        &mut self,
        builder: &Builder,
        language: &Language,
        (raw, parent, fact): (u32, u32, EditFact),
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let progress = control.filter(|c| c.observes_parse());
        let node = builder.node(raw);
        if !permit(control, Phase::Publish, node.start, 1) {
            return None;
        }
        // Finalization visits every retained branch, including hidden rules.
        // Notifications during this pass keep the accepted parser position.
        if node.child_count != 0
            && progress.is_some_and(|c| !c.advance_parse_in(Phase::Publish, self.accepted_at, 1))
        {
            return None;
        }
        if language
            .symbol(builder.node(raw).symbol)
            .is_some_and(|s| s.role == crate::language::SymbolRole::Auxiliary)
        {
            builder.repeat_query_parents(raw, &mut self.repeat_parents, control)?;
        }
        if node.symbol == ERROR {
            builder.skipped_query_steps(raw, &mut self.skipped_steps, control)?;
            builder.error_join_query_steps(raw, &mut self.error_join_steps, control)?;
        }
        let first_child = u32::try_from(self.children.len()).ok()?;
        self.walk.push(Walk::new(
            builder.nodes[raw as usize],
            0,
            NONE,
            false,
            Supers::EMPTY,
            false,
            fact,
        ));
        let mut hidden_steps = 0_u32;
        while let Some(frame) = self.walk.last_mut() {
            if frame.next == frame.end {
                self.walk.pop();
                continue;
            }
            let edge = builder.edges[frame.next as usize];
            frame.next += 1;
            let raw_node = builder.nodes[edge.node as usize];
            frame.pass_extras(builder, raw_node, control)?;
            let frame_snap = *frame;
            frame.previous_end = raw_node.end;
            frame.first = false;
            self.step_edge(
                builder,
                language,
                (parent, first_child, edge, raw_node, frame_snap),
                &mut hidden_steps,
                control,
            )?;
        }
        self.query_steps[parent as usize].1 = hidden_steps;
        let child_count = u32::try_from(self.children.len()).ok()?.checked_sub(first_child)?;
        let node = &mut self.nodes[parent as usize];
        node.first_child = first_child;
        node.child_count = child_count;
        Some(())
    }

    #[allow(clippy::cast_possible_truncation)]
    fn step_edge(
        &mut self,
        builder: &Builder,
        language: &Language,
        (parent, first_child, edge, raw_node, frame): (u32, u32, Edge, Node, Walk),
        hidden_steps: &mut u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if !permit(
            control,
            Phase::Publish,
            frame.start,
            (frame.supers.len as usize).saturating_add(1),
        ) {
            return None;
        }
        let progress = control.filter(|c| c.observes_parse());
        let edge_fact = EditFact {
            padding_start: frame.previous_end,
            spine: frame.spine && frame.first,
        };
        if let Some((visits, spine)) = self.skipped_steps.remove(&edge.node) {
            *hidden_steps = hidden_steps.saturating_add(visits);
            if let Some(progress) = progress {
                if !progress.advance_parse_in(Phase::Publish, self.accepted_at, 1) {
                    return None;
                }
                Builder::observe_balancing_passes(spine, self.accepted_at, progress)?;
                for _ in 1..visits {
                    if !progress.advance_parse_in(Phase::Publish, self.accepted_at, 1) {
                        return None;
                    }
                }
            }
        }
        let error_visits = self.error_join_steps.remove(&edge.node);
        if raw_node.child_count == 0 {
            *hidden_steps = hidden_steps.saturating_add(error_visits.unwrap_or_default());
        }
        if !permit(control, Phase::Publish, raw_node.start, 1) {
            return None;
        }
        // One symbol-table read per raw node: without an alias the
        // public symbol is the raw one, so visibility, supertype and
        // role all come from this entry.
        let raw_info = language.symbol(raw_node.symbol);
        let mut inherited_supers = frame.supers;
        if raw_info.is_some_and(|s| s.supertype) {
            let head = u32::try_from(self.links.len()).ok()?;
            self.links.push((raw_node.symbol, inherited_supers.head));
            inherited_supers = Supers {
                head,
                len: inherited_supers.len + 1,
            };
        }
        let symbol = edge.info.alias.unwrap_or(raw_node.symbol);
        // An extra is the node's own flag. Below a hidden extra the fields of
        // its own rules still label the cursor, but no parent lookup sees them.
        let extra = raw_node.flags & FLAG_EXTRA != 0;
        let edge_field = if frame.pending_field && self.nodes[parent as usize].symbol == ERROR {
            0
        } else {
            edge.info.field
        };
        let field = if extra {
            0
        } else if edge_field != 0 {
            edge_field
        } else {
            frame.field
        };
        let field_path = if extra {
            NONE
        } else if edge_field != 0 {
            let path = u32::try_from(self.field_paths.len()).ok()?;
            self.field_paths.push(FieldPath {
                field: edge_field,
                previous: frame.field_path,
                target: NONE,
                inherited: frame.extra || (frame.auxiliary && inherited_supers.len != 0),
            });
            path
        } else {
            frame.field_path
        };
        let visible = edge.info.alias.is_some()
            || symbol == ERROR
            || raw_info.is_some_and(|info| info.visible);
        let ctx = EdgeCtx {
            frame_symbol: frame.symbol,
            edge_node: edge.node,
            raw_node,
            parent,
            first_child,
            symbol,
            field,
            field_path,
            extra,
            scoped: frame.extra,
            auxiliary: frame.auxiliary,
            inherited_supers,
            gate: frame.query_parent,
            edge_fact,
            error_visits,
            alias_ahead: frame.alias_ahead(builder, raw_node),
        };
        if visible {
            self.emit_visible_child(builder, ctx, hidden_steps, control)
        } else {
            self.enter_hidden_child(builder, language, raw_info, ctx, hidden_steps, control)
        }
    }

    fn emit_visible_child(
        &mut self,
        builder: &Builder,
        child: EdgeCtx,
        hidden_steps: &mut u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if self.damaged_root
            && child.parent == 0
            && (child.raw_node.symbol == ERROR || child.raw_node.flags & FLAG_MISSING != 0)
        {
            self.nodes[0].public_states = crate::states::NodeStates::INVALID;
        }
        // Only the frame of `raw` itself remains: a direct child.
        let nested = self.walk.len() > 1;
        let public = u32::try_from(self.nodes.len()).ok()?;
        if let Some((start, end)) = child
            .gate
            .or_else(|| builder.copied_query_parents.get(&child.edge_node).copied())
        {
            self.query_parents.push((public, start, end));
        }
        if let Some(&identity) = builder.identities.get(&child.edge_node) {
            self.identities.push(ReusedIdentity {
                index: public,
                ..identity
            });
        }
        self.nodes.push(Node {
            symbol: child.symbol,
            field: child.field,
            parent: child.parent,
            flags: child.raw_node.flags & !(FLAG_NESTED | PENDING_FIELD)
                | if child.extra { FLAG_EXTRA } else { 0 }
                | if child.scoped { FLAG_EXTRA_SCOPE } else { 0 }
                | if nested { FLAG_NESTED } else { 0 },
            first_child: 0,
            child_count: 0,
            ..child.raw_node
        });
        self.facts.push(child.edge_fact);
        if child.extra {
            self.extra_aliases.push((public, child.alias_ahead));
        }
        self.query_steps
            .push((std::mem::take(hidden_steps), 0));
        self.record_supertypes(
            public,
            child.inherited_supers.head,
            child.raw_node.start,
            control,
        )?;
        self.resolve_field_paths(
            child.parent,
            public,
            child.field_path,
            child.raw_node.start,
            control,
        )?;
        // CLI w3g_fields: repetition of a supertype inherits its
        // field entry rather than a direct child result. A cursor
        // still labels the edge, but single lookup delegates into
        // the exposed child (and can therefore return None).
        if child.field != 0 && !child.scoped && child.auxiliary && child.inherited_supers.len != 0 {
            self.inherited_fields.push((public, child.field));
        }
        self.children.push(public);
        self.jobs
            .push((child.edge_node, public, child.edge_fact));
        Some(())
    }

    fn record_supertypes(
        &mut self,
        public: u32,
        mut link: u32,
        start: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        while link != NONE {
            if !permit(control, Phase::Publish, start, 1) {
                return None;
            }
            let (supertype, previous) = self.links[link as usize];
            self.supertypes.push((public, supertype));
            link = previous;
        }
        Some(())
    }

    fn resolve_field_paths(
        &mut self,
        parent: u32,
        public: u32,
        mut path: u32,
        start: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        while path != NONE {
            if !permit(control, Phase::Publish, start, 1) {
                return None;
            }
            let entry = &mut self.field_paths[path as usize];
            if entry.target != NONE {
                break;
            }
            entry.target = public;
            if !entry.inherited {
                // Unlike the cursor projection, an explicit outer
                // edge survives an inner field on the same path.
                self.lookup_fields.push((parent, entry.field, public));
            }
            path = entry.previous;
        }
        Some(())
    }

    #[allow(clippy::cast_possible_truncation)]
    fn enter_hidden_child(
        &mut self,
        builder: &Builder,
        language: &Language,
        raw_info: Option<&crate::language::SymbolInfo>,
        hidden: EdgeCtx,
        hidden_steps: &mut u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let progress = control.filter(|c| c.observes_parse());
        let is_aux = raw_info.is_some_and(|s| s.role == crate::language::SymbolRole::Auxiliary);
        let starts_repeat = hidden.frame_symbol != hidden.raw_node.symbol && is_aux;
        if hidden.raw_node.child_count != 0 {
            if let Some(progress) = progress {
                if !progress.advance_parse_in(Phase::Publish, self.accepted_at, 1) {
                    return None;
                }
                if starts_repeat {
                    builder.observe_repeat_balance(hidden.edge_node, self.accepted_at, progress)?;
                }
            }
            if starts_repeat {
                builder.repeat_query_steps(
                    hidden.edge_node,
                    &mut self.repeat_steps,
                    &mut self.repeat_scratch,
                    control,
                )?;
            }
            let visits = if let Some(visits) = hidden
                .error_visits
                .or_else(|| self.repeat_steps.remove(&hidden.edge_node))
            {
                visits
            } else {
                u32::from(
                    !(starts_repeat
                        && hidden.raw_node.child_count == 1
                        && !(hidden.extra || hidden.scoped)
                        && Builder::collapses_single_repeat(
                            language,
                            hidden.frame_symbol,
                            hidden.raw_node.symbol,
                            hidden.raw_node.start,
                            control,
                        )?),
                )
            };
            *hidden_steps = hidden_steps.saturating_add(visits);
        } else {
            // A hidden leaf remains a search candidate even though
            // flattening exposes no node for it. In particular, a
            // zero-width token can precede a same-start public extra.
            let fence_child = u32::try_from(self.children.len()).ok()?.checked_sub(hidden.first_child)?;
            self.search_fences.push((
                hidden.parent,
                fence_child,
                hidden.raw_node.start,
                hidden.raw_node.end,
                hidden.raw_node.symbol,
                hidden.alias_ahead,
            ));
        }
        // Explicit fields deeper in a hidden rule override inherited
        // ones. Anonymous children inherit too; extras never do.
        let auxiliary = hidden.auxiliary || is_aux;
        if starts_repeat {
            builder.repeat_query_parents(hidden.edge_node, &mut self.repeat_parents, control)?;
        }
        let mut child_frame = Walk::new(
            hidden.raw_node,
            hidden.field,
            hidden.field_path,
            hidden.extra || hidden.scoped,
            hidden.inherited_supers,
            auxiliary,
            hidden.edge_fact,
        );
        child_frame.query_parent = if hidden.raw_node.child_count > 1 {
            Some((hidden.raw_node.start, hidden.raw_node.end))
        } else {
            self.repeat_parents.remove(&hidden.edge_node).or(hidden.gate)
        };
        self.walk.push(child_frame);
        Some(())
    }

    fn publish<'l>(
        &mut self,
        language: &'l Language,
        source: &[u8],
        control: Option<&dyn Control>,
    ) -> Option<Tree<'l>> {
        let root = self.nodes[0];
        let mut start = root.start;
        for offset in 0..root.child_count {
            if !permit(control, Phase::Publish, root.start, 1) {
                return None;
            }
            let child_idx = self.children[(root.first_child + offset) as usize] as usize;
            start = start.min(self.nodes[child_idx].start);
        }
        self.nodes[0].start = start;
        let nodes = std::mem::take(&mut self.nodes);
        let children = std::mem::take(&mut self.children);
        let facts = std::mem::replace(&mut self.facts, EditFacts::new());
        #[cfg(debug_assertions)]
        debug_assert_eq!(
            facts.node_count(),
            nodes.len(),
            "one edit fact per published node"
        );
        let mut tree = Tree::from_parts_with_control(
            language,
            nodes,
            children,
            0,
            source,
            control,
            Some(facts),
        )?;
        tree.retain_node_ids(std::mem::take(&mut self.identities), control)?;
        // The metadata setters sort synchronously. Reserve comparison-scale
        // work before entering them; allocator/sort internals are not preemptible.
        let sort_work =
            |len: usize| len.saturating_mul((usize::BITS - len.leading_zeros()) as usize + 1);
        let supertypes = std::mem::take(&mut self.supertypes);
        let inherited_fields = std::mem::take(&mut self.inherited_fields);
        let lookup_fields = std::mem::take(&mut self.lookup_fields);
        let search_fences = std::mem::take(&mut self.search_fences);
        let extra_aliases = std::mem::take(&mut self.extra_aliases);
        let metadata = sort_work(supertypes.len())
            .saturating_add(sort_work(inherited_fields.len()))
            .saturating_add(sort_work(lookup_fields.len()))
            .saturating_add(search_fences.len())
            .saturating_add(extra_aliases.len());
        if !permit(control, Phase::Publish, root.end, metadata) {
            return None;
        }
        tree.set_supertypes(supertypes);
        tree.set_inherited_fields(inherited_fields);
        tree.set_lookup_fields(lookup_fields);
        tree.set_search_fences(search_fences);
        tree.set_extra_aliases(extra_aliases);
        let query_parents = std::mem::take(&mut self.query_parents);
        if !permit(control, Phase::Publish, root.end, query_parents.len()) {
            return None;
        }
        tree.set_query_parents(query_parents);
        tree.set_query_steps(std::mem::take(&mut self.query_steps));
        if control.is_some_and(|c| !c.checkpoint(Phase::Publish, root.end)) {
            return None;
        }
        Some(tree)
    }
}

#[cfg(all(test, feature = "compiler"))]
#[path = "../../tests/parse/alias_budget.rs"]
mod alias_budget;
