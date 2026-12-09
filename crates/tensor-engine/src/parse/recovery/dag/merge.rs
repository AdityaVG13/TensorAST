//! Identity-merged bounded recovery version DAG (`RecoveryDag`), collision-free
//! `RecoveryBucketKey`, append-only `SavedErrorArena`, packed `EquivalenceClass`
//! (`MAX_PACKED_EDGES = 4`), and bounded stack-suffix compatibility verification.
//! Layer 2 inside `dag/` (depends on `budget`, `dominance`, `facts`, `frontier`, `machine`).

use super::budget::{
    EvictionRank, LOOKAHEAD_CONFIRM, MAX_ACTIVE_CLASSES, MAX_PACKED_EDGES,
    MIN_PURE_STRUCTURAL_SLOTS, STACK_VERIFY_DEPTH, active_beam_cap, charge_work, max_packed_edges,
};
use super::dominance::{
    EDGE_EOF_SUB_SKIP, EDGE_NORMAL_PATH, JoinedSeedMask, RepairEdge, SavedErrorListId,
    cross_class_dominates, strictly_dominates,
};
use super::super::facts::{SUMMARY_DEPTH, TREE};
use super::super::frontier::{SavedErrorFrame, distinct_shift_callers, progress_dominates};
use super::super::machine::{Head, HeadPhase, Machine, StackId, Step};
use crate::control::{Refusal, Work};
use crate::language::END;
use crate::parse::input::Input;
use crate::table::StateId;
use crate::tree::FLAG_EXTRA;
use std::cmp::{Ordering, Reverse};

/// Collision-free equivalence bucket key using exact interned `ProbeCursor.snapshot`
/// (`parse/input.rs`, uniquely deduplicated via `ScanState::equivalent`), plus exact
/// `HeadPhase`, `frame_base` (`Machine::floor`), `owner_or_zero`, `non_extra_depth`,
/// and enclosing public symbol identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RecoveryBucketKey {
    pub(crate) pos: u32,
    pub(crate) state: StateId,
    pub(crate) snapshot: usize,
    pub(crate) phase_tag: u8,
    pub(crate) frame_base: Option<StackId>,
    pub(crate) owner_or_zero: u16,
    pub(crate) non_extra_depth: u16,
    pub(crate) enclosure_public: u16,
}

#[derive(Clone)]
struct SavedErrorListNode {
    pub(crate) parent: Option<SavedErrorListId>,
    pub(crate) frame: SavedErrorFrame,
}

/// Append-only arena interning `SavedErrorFrame` chains via `SavedErrorListId`
/// so `RepairEdge` stays `Copy` and `Extra::Enter`/`Leave` inside error islands
/// avoids deep cloning.
#[derive(Default)]
pub(crate) struct SavedErrorArena {
    nodes: Vec<SavedErrorListNode>,
}

impl SavedErrorArena {
    pub(crate) fn intern_slice(&mut self, frames: &[SavedErrorFrame]) -> Option<SavedErrorListId> {
        let mut head = None;
        for frame in frames {
            let id = SavedErrorListId(u32::try_from(self.nodes.len()).ok()?);
            self.nodes.push(SavedErrorListNode {
                parent: head,
                frame: frame.clone(),
            });
            head = Some(id);
        }
        head
    }

    pub(crate) fn to_vec(&self, mut head: Option<SavedErrorListId>) -> Vec<SavedErrorFrame> {
        let mut out = Vec::new();
        while let Some(id) = head {
            let node = &self.nodes[id.0 as usize];
            out.push(node.frame.clone());
            head = node.parent;
        }
        out.reverse();
        out
    }
}

/// Equivalence class packing up to `MAX_PACKED_EDGES = 4` Pareto-undominated
/// derivation edges at one verified `(RecoveryBucketKey, saved_errors_head, suffix)`.
pub(crate) struct EquivalenceClass {
    pub(crate) key: RecoveryBucketKey,
    pub(crate) saved_errors_head: Option<SavedErrorListId>,
    pub(crate) seq_id: u32,
    edges: [Option<RepairEdge>; MAX_PACKED_EDGES],
    len: u8,
    pub(crate) joined_seeds: JoinedSeedMask,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeInsertOutcome {
    Inserted,
    Deduplicated,
    Rejected,
}

impl EquivalenceClass {
    #[must_use]
    pub(crate) fn new(
        key: RecoveryBucketKey,
        saved_errors_head: Option<SavedErrorListId>,
        seq_id: u32,
        first: &RepairEdge,
    ) -> Self {
        let mut edges = [None; MAX_PACKED_EDGES];
        edges[0] = Some(*first);
        Self {
            key,
            saved_errors_head,
            seq_id,
            edges,
            len: 1,
            joined_seeds: first.joined_seeds,
        }
    }

    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.len as usize
    }

    pub(crate) fn edges(&self) -> impl Iterator<Item = &RepairEdge> {
        self.edges[..self.len()].iter().flatten()
    }

    pub(crate) fn best_edge(&self) -> Option<&RepairEdge> {
        self.edges[0].as_ref()
    }

    #[must_use]
    pub(crate) fn is_pure_structural(&self) -> bool {
        self.edges().any(RepairEdge::is_pure_structural)
    }

    #[must_use]
    fn eviction_rank(&self) -> EvictionRank {
        let best = self.best_edge();
        let in_error = best.is_some_and(RepairEdge::in_error);
        let best_cost = best.map_or(u32::MAX, RepairEdge::effective_cost);
        let best_dynamic = best.map_or(i32::MIN, |e| e.dynamic);
        let best_line_plus_visible =
            best.map_or(u32::MAX, |e| e.line_penalty.saturating_add(e.visible_weight));
        let best_missing_count = self
            .edges()
            .map(|e| e.missing_count)
            .min()
            .unwrap_or(u16::MAX);
        let best_error_bytes = best.map_or(u32::MAX, |e| e.error_bytes);
        EvictionRank {
            in_error,
            best_cost,
            best_dynamic,
            best_line_plus_visible,
            best_missing_count,
            best_error_bytes,
            seq_id: self.seq_id,
        }
    }

    #[must_use]
    pub(crate) fn transitive_key(&self) -> (bool, u32, Reverse<i32>, u32) {
        match self.best_edge() {
            Some(best) => (
                best.in_error(),
                best.effective_cost(),
                Reverse(best.dynamic),
                best.birth,
            ),
            None => (true, u32::MAX, Reverse(i32::MIN), u32::MAX),
        }
    }

    fn group_sort_key(&self, pack_group: u16, count: usize) -> (u32, Reverse<i32>, u32, u16) {
        let mut best: Option<&RepairEdge> = None;
        for slot in &self.edges[..count] {
            if let Some(edge) = slot.as_ref()
                && edge.pack_group == pack_group
                && best.is_none_or(|prev| edge.pack_pos < prev.pack_pos)
            {
                best = Some(edge);
            }
        }
        match best {
            Some(primary) => (
                primary.effective_cost(),
                Reverse(primary.dynamic),
                primary.birth,
                pack_group,
            ),
            None => (u32::MAX, Reverse(i32::MIN), u32::MAX, pack_group),
        }
    }

    pub(crate) fn sort_edges(&mut self) {
        let count = self.len();
        if count <= 1 {
            return;
        }
        let mut keys = [(u32::MAX, Reverse(i32::MIN), u32::MAX, u16::MAX); MAX_PACKED_EDGES];
        for (i, slot) in self.edges[..count].iter().enumerate() {
            if let Some(edge) = slot.as_ref() {
                keys[i] = self.group_sort_key(edge.pack_group, count);
            }
        }
        let mut indices = [0usize, 1, 2, 3];
        indices[..count].sort_by(|&ia, &ib| match (&self.edges[ia], &self.edges[ib]) {
            (Some(a), Some(b)) => keys[ia]
                .cmp(&keys[ib])
                .then_with(|| a.pack_pos.cmp(&b.pack_pos))
                .then_with(|| a.birth.cmp(&b.birth)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });
        let snapshot = self.edges;
        for (dst, &src) in indices[..count].iter().enumerate() {
            self.edges[dst] = snapshot[src];
        }
    }

    /// Pack `incoming` into this equivalence class up to `MAX_PACKED_EDGES = 4`,
    /// preserving Pareto-undominated distinct semantic handles and keeping strict
    /// minimum cost for identical handles. Never discards an equal-cost distinct twin.
    #[cfg(test)]
    pub(crate) fn insert_edge(
        &mut self,
        machine: &Machine<'_>,
        incoming: &RepairEdge,
        pos: u32,
        floor: Option<StackId>,
        work: Work<'_>,
    ) -> Result<(bool, usize), Refusal> {
        let (outcome, merges) = self.insert_edge_outcome(machine, incoming, pos, floor, work)?;
        Ok((outcome == EdgeInsertOutcome::Inserted, merges))
    }

    pub(crate) fn insert_edge_outcome(
        &mut self,
        machine: &Machine<'_>,
        incoming: &RepairEdge,
        pos: u32,
        floor: Option<StackId>,
        work: Work<'_>,
    ) -> Result<(EdgeInsertOutcome, usize), Refusal> {
        let count_before = self.len();
        for existing in self.edges.iter().take(count_before).flatten() {
            if existing.pack_group != incoming.pack_group
                && !verify_stack_suffix_compatible(
                    machine,
                    existing.head.stack,
                    incoming.head.stack,
                    floor,
                    pos,
                    work,
                )?
            {
                return Ok((EdgeInsertOutcome::Rejected, 0));
            }
        }

        let mut idx = 0;
        while idx < self.len() {
            if let Some(existing) = self.edges[idx] {
                if existing.pack_group != incoming.pack_group
                    && same_semantic_handle(&existing, incoming)
                {
                    self.joined_seeds = self.joined_seeds.union(incoming.joined_seeds);
                    if edge_order_key(incoming) < edge_order_key(&existing) {
                        self.edges[idx] = Some(*incoming);
                        self.sort_edges();
                        return Ok((EdgeInsertOutcome::Inserted, 1));
                    }
                    return Ok((EdgeInsertOutcome::Deduplicated, 1));
                }
                if existing.pack_group != incoming.pack_group
                    && strictly_dominates(&existing, incoming)
                    && progress_dominates(
                        existing.effective_cost(),
                        existing.nodes,
                        incoming.effective_cost(),
                    )
                {
                    return Ok((EdgeInsertOutcome::Rejected, 1));
                }
                if existing.pack_group != incoming.pack_group
                    && strictly_dominates(incoming, &existing)
                    && progress_dominates(
                        incoming.effective_cost(),
                        incoming.nodes,
                        existing.effective_cost(),
                    )
                {
                    self.remove_at(idx);
                    continue;
                }
            }
            idx += 1;
        }

        self.joined_seeds = self.joined_seeds.union(incoming.joined_seeds);

        let count = self.len();
        if count < max_packed_edges() {
            self.edges[count] = Some(*incoming);
            self.len += 1;
            self.sort_edges();
            return Ok((EdgeInsertOutcome::Inserted, usize::from(count > 0)));
        }

        self.sort_edges();
        let evict_slot = self.select_packed_evict_slot(incoming);
        if let Some(slot) = evict_slot
            && let Some(worst) = self.edges[slot]
            && edge_order_key(incoming) < edge_order_key(&worst)
        {
            self.edges[slot] = Some(*incoming);
            self.sort_edges();
            return Ok((EdgeInsertOutcome::Inserted, 1));
        }
        Ok((EdgeInsertOutcome::Rejected, 1))
    }

    fn select_packed_evict_slot(&self, incoming: &RepairEdge) -> Option<usize> {
        let count = self.len();
        if count == 0 {
            return None;
        }
        let pure_count = self.edges().filter(|e| e.is_pure_structural()).count();
        if incoming.is_pure_structural() || pure_count > 1 {
            return Some(count - 1);
        }
        for pos in (0..count).rev() {
            if let Some(edge) = self.edges[pos]
                && !edge.is_pure_structural()
            {
                return Some(pos);
            }
        }
        None
    }

    fn remove_at(&mut self, index: usize) {
        let count = self.len();
        if index >= count {
            return;
        }
        for i in index..count - 1 {
            self.edges[i] = self.edges[i + 1];
        }
        self.edges[count - 1] = None;
        self.len -= 1;
    }

    pub(crate) fn remove_group(&mut self, pack_group: u16) {
        let mut i = 0;
        while i < self.len() {
            if self.edges[i].is_some_and(|e| e.pack_group == pack_group) {
                self.remove_at(i);
            } else {
                i += 1;
            }
        }
    }

    pub(crate) fn retain_group(&mut self, pack_group: u16) {
        let mut i = 0;
        while i < self.len() {
            if self.edges[i].is_some_and(|e| e.pack_group != pack_group) {
                self.remove_at(i);
            } else {
                i += 1;
            }
        }
    }
}

#[must_use]
fn edge_order_key(edge: &RepairEdge) -> (u32, Reverse<i32>, u32, u8, u16) {
    (
        edge.effective_cost(),
        Reverse(edge.dynamic),
        edge.birth,
        edge.pack_pos,
        edge.pack_group,
    )
}

#[must_use]
fn same_origin_closed(a: &RepairEdge, b: &RepairEdge) -> bool {
    match (a.origin, b.origin) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            ((x.closed.is_none() && y.closed.is_none()) || x.same_closed(y))
                && (x.start, x.end, x.live) == (y.start, y.end, y.live)
        }
        _ => false,
    }
}

#[must_use]
fn same_semantic_handle(a: &RepairEdge, b: &RepairEdge) -> bool {
    a.owner == b.owner
        && a.head.stack == b.head.stack
        && a.missing_count == b.missing_count
        && a.skipped_count == b.skipped_count
        && a.in_error() == b.in_error()
        && (a.flags & EDGE_NORMAL_PATH) == (b.flags & EDGE_NORMAL_PATH)
        && same_origin_closed(a, b)
}

#[must_use]
const fn head_floor(head: Head) -> Option<StackId> {
    match head.phase {
        HeadPhase::InExtraFrame { frame_base, .. } => Some(frame_base),
        _ => None,
    }
}

#[must_use]
const fn head_phase_tag(phase: HeadPhase) -> u8 {
    match phase {
        HeadPhase::Normal => 0,
        HeadPhase::ErrorMode(_) => 1,
        HeadPhase::PausedAtError => 2,
        HeadPhase::InExtraFrame { .. } => 3,
        HeadPhase::Finished { .. } | HeadPhase::Halted => 4,
    }
}

/// Extract exact collision-free `RecoveryBucketKey` for `head` using exact `cursor.snapshot`.
pub(crate) fn build_bucket_key(
    machine: &Machine<'_>,
    head: Head,
    owner: usize,
    separate_owners: bool,
    work: Work<'_>,
) -> Result<RecoveryBucketKey, Refusal> {
    let stack_node = machine.arena.stack(head.stack);
    let state = stack_node.value.state;
    let non_extra_depth = u16::try_from(stack_node.depth_non_extra).unwrap_or(u16::MAX);
    let floor = head_floor(head);
    let enclosure_public = head_enclosure_public(machine, head.stack, floor);
    charge_work(work, head.cursor.pos, 1)?;
    Ok(RecoveryBucketKey {
        pos: head.cursor.pos,
        state,
        snapshot: head.cursor.snapshot,
        phase_tag: head_phase_tag(head.phase),
        frame_base: floor,
        owner_or_zero: if separate_owners {
            u16::try_from(owner).unwrap_or(u16::MAX)
        } else {
            0
        },
        non_extra_depth,
        enclosure_public,
    })
}

/// Bounded stack-suffix compatibility check up to `STACK_VERIFY_DEPTH.min(SUMMARY_DEPTH)`.
/// Returns `Ok(false)` on any divergence so incompatible derivations occupy separate
/// sub-buckets rather than corrupting each other.
pub(in crate::parse::recovery) fn verify_stack_suffix_compatible(
    machine: &Machine<'_>,
    a_stack: StackId,
    b_stack: StackId,
    floor: Option<StackId>,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    verify_stack_compatible_up_to(
        machine,
        a_stack,
        b_stack,
        floor,
        pos,
        Some(STACK_VERIFY_DEPTH.min(SUMMARY_DEPTH)),
        work,
    )
}

/// Unbounded stack-lineage compatibility check up to `floor` before merging an
/// unequal-cost full-stack twin.
pub(in crate::parse::recovery) fn verify_full_stack_compatible(
    machine: &Machine<'_>,
    a_stack: StackId,
    b_stack: StackId,
    floor: Option<StackId>,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    verify_stack_compatible_up_to(machine, a_stack, b_stack, floor, pos, None, work)
}

fn verify_stack_compatible_up_to(
    machine: &Machine<'_>,
    a_stack: StackId,
    b_stack: StackId,
    floor: Option<StackId>,
    pos: u32,
    max_depth: Option<usize>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if a_stack == b_stack {
        return Ok(true);
    }
    if max_depth.is_some() {
        charge_work(work, pos, 1)?;
    }
    let mut a_cur = Some(a_stack);
    let mut b_cur = Some(b_stack);
    let mut checked = 0usize;
    while max_depth.is_none_or(|limit| checked < limit) {
        if max_depth.is_none() {
            charge_work(work, pos, 1)?;
        }
        let Some(a_id) = next_non_extra(machine, &mut a_cur, floor) else {
            return Ok(next_non_extra(machine, &mut b_cur, floor).is_none());
        };
        let Some(b_id) = next_non_extra(machine, &mut b_cur, floor) else {
            return Ok(false);
        };
        if a_id == b_id {
            return Ok(true);
        }
        let na = machine.arena.stack(a_id);
        let nb = machine.arena.stack(b_id);
        if na.depth_non_extra != nb.depth_non_extra
            || na.value.state != nb.value.state
            || na.value.public != nb.value.public
        {
            return Ok(false);
        }
        a_cur = na.parent;
        b_cur = nb.parent;
        checked += 1;
    }
    Ok(true)
}

#[must_use]
const fn strict_cost_dynamic_winner(best: &RepairEdge, edge: &RepairEdge) -> Option<bool> {
    if edge.effective_cost() < best.effective_cost()
        && edge.dynamic > best.dynamic
        && edge.missing_count <= best.missing_count
    {
        Some(true)
    } else if best.effective_cost() < edge.effective_cost()
        && best.dynamic > edge.dynamic
        && best.missing_count <= edge.missing_count
    {
        Some(false)
    } else {
        None
    }
}

fn class_edges_stack_compatible(
    machine: &Machine<'_>,
    cls: &EquivalenceClass,
    edge: &RepairEdge,
    floor: Option<StackId>,
    pos: u32,
    full_stack: bool,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for existing in cls.edges() {
        if existing.pack_group == edge.pack_group {
            continue;
        }
        let ok = if full_stack {
            verify_full_stack_compatible(
                machine,
                existing.head.stack,
                edge.head.stack,
                floor,
                pos,
                work,
            )?
        } else {
            verify_stack_suffix_compatible(
                machine,
                existing.head.stack,
                edge.head.stack,
                floor,
                pos,
                work,
            )?
        };
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

fn next_non_extra(
    machine: &Machine<'_>,
    cursor: &mut Option<StackId>,
    floor: Option<StackId>,
) -> Option<StackId> {
    while let Some(id) = *cursor {
        if Some(id) == floor {
            *cursor = None;
            return None;
        }
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            return Some(id);
        }
        *cursor = node.parent;
    }
    None
}

/// Bounded journal scan extracting `(confirmed_clean_shifts, missing_count, skipped_count)`
/// along `head.journal`.
pub(crate) fn journal_repair_metrics(
    machine: &Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<(u16, u16, u16), Refusal> {
    let mut clean_tail = 0_u16;
    let mut tail_broken = false;
    let mut missing = 0_u16;
    let mut skipped = 0_u16;
    let mut jcur = head.journal;
    let mut walked = 0usize;
    charge_work(work, head.cursor.pos, 1)?;
    while let Some(jid) = jcur {
        if walked >= 64 {
            break;
        }
        let node = machine.arena.journal(jid);
        match node.step {
            Step::Shift { extra, .. } => {
                if !tail_broken && !extra {
                    clean_tail = clean_tail.saturating_add(1);
                }
            }
            Step::Missing { .. } => {
                tail_broken = true;
                missing = missing.saturating_add(1);
            }
            Step::Skip { .. } => {
                tail_broken = true;
                skipped = skipped.saturating_add(1);
            }
            Step::Reduce { .. }
            | Step::Return { .. }
            | Step::EnterExtra(_)
            | Step::LeaveExtra
            | Step::DissolveExtras(_) => {}
        }
        jcur = node.parent;
        walked += 1;
    }
    Ok((clean_tail, missing, skipped))
}

#[must_use]
pub(crate) fn compute_line_and_error_metrics(
    error_start: u32,
    island_span: Option<(u32, u32)>,
    cursor_pos: u32,
    stack_err_cost: u32,
) -> (u32, u32) {
    let (span_start, span_end) = match island_span {
        Some((s, e)) => (s, e.max(s)),
        None if error_start < cursor_pos => (error_start, cursor_pos),
        None => (0, 0),
    };
    let error_bytes = span_end.saturating_sub(span_start);
    let line_penalty = stack_err_cost % TREE;
    (line_penalty, error_bytes)
}

/// Bounded identity-merged DAG over active recovery equivalence classes.
pub(crate) struct RecoveryDag {
    pub(crate) classes: Vec<EquivalenceClass>,
    pub(crate) saved_errors: SavedErrorArena,
    pub(crate) next_seq: u32,
}

impl RecoveryDag {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self {
            classes: Vec::new(),
            saved_errors: SavedErrorArena::default(),
            next_seq: 0,
        }
    }

    /// Insert or merge `edge` under exact `key` + `saved_errors_head`, verifying
    /// bounded stack-suffix compatibility so incompatible deep stack lineages
    /// occupy separate equivalence classes rather than corrupting each other.
    ///
    /// Returns `(inserted_or_updated, merges_count)`.
    #[cfg(test)]
    pub(crate) fn insert_edge(
        &mut self,
        machine: &Machine<'_>,
        key: RecoveryBucketKey,
        edge: &RepairEdge,
        separate_owners: bool,
        work: Work<'_>,
    ) -> Result<(bool, u32), Refusal> {
        let (outcome, merges) =
            self.insert_edge_outcome(machine, key, edge, separate_owners, work)?;
        Ok((outcome == EdgeInsertOutcome::Inserted, merges))
    }

    fn resolve_class_winner(
        &mut self,
        idx: usize,
        key: RecoveryBucketKey,
        edge: &RepairEdge,
        edge_wins: bool,
    ) -> (EdgeInsertOutcome, u32) {
        if edge_wins {
            let seq_id = self.classes[idx].seq_id;
            let old_joined = self.classes[idx].joined_seeds;
            let mut replaced =
                EquivalenceClass::new(key, edge.saved_errors_head, seq_id, edge);
            replaced.joined_seeds = replaced.joined_seeds.union(old_joined);
            self.classes[idx] = replaced;
            (EdgeInsertOutcome::Inserted, 1)
        } else {
            self.classes[idx].joined_seeds =
                self.classes[idx].joined_seeds.union(edge.joined_seeds);
            (EdgeInsertOutcome::Rejected, 1)
        }
    }

    pub(crate) fn insert_edge_outcome(
        &mut self,
        machine: &Machine<'_>,
        key: RecoveryBucketKey,
        edge: &RepairEdge,
        separate_owners: bool,
        work: Work<'_>,
    ) -> Result<(EdgeInsertOutcome, u32), Refusal> {
        let saved_errors_head = edge.saved_errors_head;
        let mut target_idx: Option<usize> = None;
        let mut dom_action: Option<(usize, bool)> = None;

        for (idx, cls) in self.classes.iter().enumerate() {
            if cls.edges().any(|e| e.pack_group == edge.pack_group) {
                target_idx = Some(idx);
                break;
            }
        }
        let can_try_merge =
            target_idx.is_none() && (key.phase_tag == 0 || key.phase_tag == 3) && saved_errors_head.is_none();
        if can_try_merge {
            for (idx, cls) in self.classes.iter().enumerate() {
                charge_work(work, key.pos, 1)?;
                if cls.saved_errors_head.is_some() {
                    continue;
                }
                let base_compat = same_base_bucket(cls.key, key);
                let key_compat = (base_compat && cls.key.owner_or_zero == key.owner_or_zero)
                    || (separate_owners
                        && base_compat
                        && cls.best_edge().is_some_and(|best| {
                            best.effective_cost() == edge.effective_cost()
                                && best.dynamic == edge.dynamic
                                && best
                                    .origin
                                    .zip(edge.origin)
                                    .is_some_and(|(a, b)| a.same_closed(b))
                        }));
                if !key_compat {
                    continue;
                }
                let Some(best) = cls.best_edge() else {
                    continue;
                };
                let floor = if cls.key.frame_base == key.frame_base {
                    key.frame_base
                } else {
                    None
                };
                if best.effective_cost() != edge.effective_cost() {
                    if separate_owners
                        || key.phase_tag != 0
                        || edge.head.in_extra()
                        || best.head.in_extra()
                    {
                        continue;
                    }
                    let Some(edge_wins) = strict_cost_dynamic_winner(best, edge) else {
                        continue;
                    };
                    if (best.effective_cost() > 0 || edge.effective_cost() > 0)
                        && distinct_shift_callers(machine, best.head, edge.head)
                    {
                        continue;
                    }
                    if edge_wins
                        && !cls
                            .edges()
                            .all(|e| strict_cost_dynamic_winner(e, edge) == Some(true))
                    {
                        continue;
                    }
                    if !class_edges_stack_compatible(
                        machine, cls, edge, floor, key.pos, true, work,
                    )? {
                        continue;
                    }
                    dom_action = Some((idx, edge_wins));
                    break;
                }
                if !class_edges_stack_compatible(
                    machine, cls, edge, floor, key.pos, false, work,
                )? {
                    continue;
                }
                if best.dynamic != edge.dynamic {
                    if edge.effective_cost() > 0
                        && !edge.head.in_extra()
                        && distinct_shift_callers(machine, best.head, edge.head)
                    {
                        continue;
                    }
                    dom_action = Some((idx, edge.dynamic > best.dynamic));
                    break;
                }
                target_idx = Some(idx);
                break;
            }
        }

        if let Some((idx, edge_wins)) = dom_action {
            return Ok(self.resolve_class_winner(idx, key, edge, edge_wins));
        }

        if let Some(idx) = target_idx {
            let floor = if self.classes[idx].key.frame_base == key.frame_base {
                key.frame_base
            } else {
                None
            };
            if class_edges_stack_compatible(
                machine,
                &self.classes[idx],
                edge,
                floor,
                key.pos,
                false,
                work,
            )? {
                let (outcome, merges) =
                    self.classes[idx].insert_edge_outcome(machine, edge, key.pos, floor, work)?;
                return Ok((outcome, merges as u32));
            }
        }

        let seq_id = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        self.classes.push(EquivalenceClass::new(
            key,
            saved_errors_head,
            seq_id,
            edge,
        ));
        Ok((EdgeInsertOutcome::Inserted, 0))
    }

    /// Prune dominated equivalence classes under two-regime Pareto dominance (`MAX_PRUNE_SPREAD = 4000`).
    pub(crate) fn prune_dominated(
        &mut self,
        input: &Input<'_, '_, '_>,
        source: Option<&[u8]>,
        end_byte: u32,
        work: Work<'_>,
    ) -> Result<u32, Refusal> {
        if self.classes.len() < 2 {
            return Ok(0);
        }
        let has_eof_sub = self
            .classes
            .iter()
            .any(|c| c.edges().any(|e| (e.flags & EDGE_EOF_SUB_SKIP) != 0));
        let global_rem = self
            .classes
            .iter()
            .filter_map(|c| c.best_edge())
            .map(|e| estimate_remaining_non_extra_tokens(e.head, input, source))
            .max()
            .unwrap_or(0);
        let mut keep = vec![true; self.classes.len()];
        let mut evictions = 0_u32;

        for i in 0..self.classes.len() {
            let Some(bi) = self.classes[i].best_edge().copied() else {
                keep[i] = false;
                continue;
            };
            for (j, cand_cls) in self.classes.iter().enumerate() {
                if i == j {
                    continue;
                }
                charge_work(work, bi.head.cursor.pos, 1)?;
                let Some(aj) = cand_cls.best_edge() else {
                    continue;
                };
                if cross_class_dominates(aj, &bi, global_rem, end_byte, has_eof_sub) {
                    keep[i] = false;
                    evictions += 1;
                    break;
                }
            }
        }

        let mut idx = 0usize;
        self.classes.retain(|_| {
            let k = keep[idx];
            idx += 1;
            k
        });
        Ok(evictions)
    }

    /// Deterministically evict down to `MAX_ACTIVE_CLASSES = 16`, reserving up to
    /// `MIN_PURE_STRUCTURAL_SLOTS = 4` slots for pure structural (`missing_count == 0`)
    /// classes so synthetic insertions never starve deep structural branches.
    pub(crate) fn evict_to_bound(&mut self, work: Work<'_>) -> Result<u32, Refusal> {
        let cap = active_beam_cap();
        if self.classes.len() <= cap {
            return Ok(0);
        }
        let pos = self.classes.first().map_or(0, |c| c.key.pos);
        charge_work(work, pos, self.classes.len())?;

        if cap < MAX_ACTIVE_CLASSES {
            self.classes.sort_by_key(EquivalenceClass::transitive_key);
            let before = self.classes.len();
            self.classes.truncate(cap);
            return Ok(before.saturating_sub(self.classes.len()) as u32);
        }

        let mut indexed: Vec<(usize, bool, EvictionRank)> = self
            .classes
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.is_pure_structural(), c.eviction_rank()))
            .collect();

        let mut structural: Vec<(usize, EvictionRank)> = indexed
            .iter()
            .filter(|(_, is_pure, _)| *is_pure)
            .map(|&(i, _, rank)| (i, rank))
            .collect();
        structural.sort_by_key(|&(_, rank)| rank);

        let mut chosen = vec![false; self.classes.len()];
        let mut kept = 0usize;
        for &(i, _) in structural.iter().take(MIN_PURE_STRUCTURAL_SLOTS) {
            chosen[i] = true;
            kept += 1;
        }

        indexed.sort_by_key(|&(_, _, rank)| rank);
        for &(i, _, _) in &indexed {
            if kept >= cap {
                break;
            }
            if !chosen[i] {
                chosen[i] = true;
                kept += 1;
            }
        }

        let before = self.classes.len();
        let mut idx = 0usize;
        self.classes.retain(|_| {
            let k = chosen[idx];
            idx += 1;
            k
        });
        let evicted = before.saturating_sub(self.classes.len()) as u32;
        self.classes.sort_by_key(EquivalenceClass::transitive_key);
        Ok(evicted)
    }
}

#[must_use]
pub(in crate::parse::recovery) fn head_enclosure_public(
    machine: &Machine<'_>,
    stack: StackId,
    floor: Option<StackId>,
) -> u16 {
    let mut cur = machine.arena.stack(stack).parent;
    let mut steps = 0usize;
    while let Some(id) = cur {
        if Some(id) == floor || steps >= STACK_VERIFY_DEPTH {
            break;
        }
        let n = machine.arena.stack(id);
        if n.value.flags & FLAG_EXTRA == 0 {
            return n.value.public.id();
        }
        cur = n.parent;
        steps += 1;
    }
    0
}

#[must_use]
fn same_base_bucket(a: RecoveryBucketKey, b: RecoveryBucketKey) -> bool {
    a.pos == b.pos
        && a.state == b.state
        && a.snapshot == b.snapshot
        && a.phase_tag == b.phase_tag
        && (a.frame_base == b.frame_base || (a.phase_tag == 3 && b.phase_tag == 3))
        && a.non_extra_depth == b.non_extra_depth
        && a.enclosure_public == b.enclosure_public
}

/// Fast, bounded check for remaining non-extra tokens in `input`/`source` starting
/// at `head.cursor.pos` (used for the EOF short-tail cutoff `< LOOKAHEAD_CONFIRM`).
#[must_use]
pub(crate) fn estimate_remaining_non_extra_tokens(
    head: Head,
    input: &Input<'_, '_, '_>,
    source: Option<&[u8]>,
) -> u32 {
    let end_byte = input.end_byte();
    let pos = head.cursor.pos;
    if pos >= end_byte {
        return 0;
    }
    if let Some(look) = head.look {
        if look.token.symbol == END || look.token.start >= end_byte {
            return 0;
        }
        let after_pos = look.after.pos.max(look.token.end);
        if after_pos >= end_byte {
            return 1;
        }
        if let Some(src) = source {
            let tail = src.get(after_pos as usize..end_byte as usize).unwrap_or(&[]);
            let has_more = tail
                .iter()
                .take(128)
                .any(|b| !b.is_ascii_whitespace());
            return if has_more || tail.len() > 128 {
                u32::from(LOOKAHEAD_CONFIRM)
            } else {
                1
            };
        }
        return if end_byte.saturating_sub(after_pos) > 1 {
            u32::from(LOOKAHEAD_CONFIRM)
        } else {
            1
        };
    }
    if let Some(src) = source {
        let tail = src.get(pos as usize..end_byte as usize).unwrap_or(&[]);
        let mut chunks = 0_u32;
        let mut in_word = false;
        for &b in tail.iter().take(128) {
            if b.is_ascii_whitespace() {
                in_word = false;
            } else if !in_word {
                in_word = true;
                chunks += 1;
                if chunks >= u32::from(LOOKAHEAD_CONFIRM) {
                    return chunks;
                }
            }
        }
        return if tail.len() > 128 {
            u32::from(LOOKAHEAD_CONFIRM)
        } else {
            chunks
        };
    }
    if end_byte.saturating_sub(pos) > 2 {
        u32::from(LOOKAHEAD_CONFIRM)
    } else {
        1
    }
}
