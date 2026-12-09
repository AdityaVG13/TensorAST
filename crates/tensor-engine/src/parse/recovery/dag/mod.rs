//! Identity-merged bounded recovery version DAG (`RecoveryDag`) and active-beam
//! policy adapters for `parse::recovery`.
//!
//! Layer 3.5 inside `recovery/`: consumes `facts`, `machine`, `frontier`, while never
//! importing `nominate`, `session`, or `publish` (strictly acyclic).

pub(crate) mod budget;
pub(crate) mod dominance;
pub(crate) mod merge;

#[cfg(feature = "shadow_audit")]
use budget::recovery_dag_active;
use budget::{LOOKAHEAD_CONFIRM, MAX_PRUNE_SPREAD};
use dominance::{
    EDGE_COMPLETE_SUFFIX, EDGE_CONTAINED_REPAIR, EDGE_CONTEXTUAL_END, EDGE_EOF_SUB_SKIP,
    EDGE_HALTED_RAW, EDGE_IN_ERROR, EDGE_LAYOUT_CROSSED, EDGE_NORMAL_PATH, EDGE_PAUSED,
    EDGE_PUBLIC_LEAF, EDGE_RECOVERY_RUN, EDGE_SWAPPED_AT_MERGE, JoinedSeedMask, RepairEdge,
};
use merge::{
    EdgeInsertOutcome, EquivalenceClass, RecoveryDag, SavedErrorArena, build_bucket_key,
    compute_line_and_error_metrics, estimate_remaining_non_extra_tokens, journal_repair_metrics,
};

use super::frontier::{
    Frontier, FrontierSeed, IslandCrossings, Policy, SessionStats, completed_suffix,
    prefers_twin_over_primary, same_enclosure,
};
use super::machine::{Head, HeadPhase, Machine};
use crate::control::{Refusal, Work};
use crate::parse::deferred::{ProbeCursor, normal};
use crate::parse::input::Input;
use std::cmp::Ordering;

/// Count how many handles are packed on `frontier` (`1 + frontier.alt` chain length).
#[cfg(all(test, feature = "compiler"))]
#[must_use]
pub(in crate::parse::recovery) fn packed_handle_count(frontier: &Frontier) -> usize {
    let mut count = 1usize;
    let mut cur = frontier.alt.as_deref();
    while let Some(next) = cur {
        count += 1;
        cur = next.alt.as_deref();
    }
    count
}

#[derive(Clone)]
struct EdgePayload {
    normal_path: normal::Path,
    pops: u32,
    error_start: u32,
    stalls: u8,
    island_span: Option<(u32, u32)>,
    island_cost: u32,
    island_trees: u32,
    island_skips: u32,
    island_origin: ProbeCursor,
    pasts: Vec<Head>,
    past_tags: Vec<super::frontier::PastTag>,
    joined_seeds: Vec<FrontierSeed>,
    had_alt: bool,
}

#[allow(clippy::too_many_arguments)]
fn frontier_to_edge(
    machine: &Machine<'_>,
    dag: &mut RecoveryDag,
    f: &Frontier,
    payload_idx: usize,
    pack_group: u16,
    pack_pos: u8,
    had_alt: bool,
    work: Work<'_>,
) -> Result<(RepairEdge, EdgePayload), Refusal> {
    let (clean_shifts, missing_count, j_skips) = journal_repair_metrics(machine, f.head, work)?;
    let skipped_count = j_skips.max(u16::try_from(f.island_skips).unwrap_or(u16::MAX));
    let stack_node = machine.arena.stack(f.head.stack);
    let visible_weight = stack_node
        .value
        .visible_weight
        .saturating_add(f.island_trees.saturating_mul(super::facts::TREE));
    let (line_penalty, error_bytes) = compute_line_and_error_metrics(
        f.error_start,
        f.island_span,
        f.head.cursor.pos,
        stack_node.value.err_cost,
    );
    let (contained, complete) = if !f.in_error() {
        (
            machine.has_unresumed_contained_repair(f.head.stack, f.head.cursor.pos)?,
            completed_suffix(machine, f, work)?,
        )
    } else {
        (false, false)
    };
    let saved_errors_head = if f.saved_errors.is_empty() {
        None
    } else {
        dag.saved_errors.intern_slice(&f.saved_errors)
    };
    let mut joined_mask = JoinedSeedMask::from_owner(f.owner);
    for seed in &f.joined_seeds {
        joined_mask.insert_owner(seed.owner);
    }
    let mut flags = 0_u16;
    if f.in_error() {
        flags |= EDGE_IN_ERROR;
    }
    if matches!(f.head.phase, HeadPhase::PausedAtError) {
        flags |= EDGE_PAUSED;
    }
    if f.halted_raw.is_some() {
        flags |= EDGE_HALTED_RAW;
    }
    if f.public_leaf.is_some() {
        flags |= EDGE_PUBLIC_LEAF;
    }
    if f.contextual_end.is_some() {
        flags |= EDGE_CONTEXTUAL_END;
    }
    if f.eof_substituted_skip {
        flags |= EDGE_EOF_SUB_SKIP;
    }
    if !f.in_error() && f.head.journal.is_some() {
        flags |= EDGE_NORMAL_PATH;
    }
    if f.island_crossings.layout {
        flags |= EDGE_LAYOUT_CROSSED;
    }
    if f.island_crossings.recovery_run {
        flags |= EDGE_RECOVERY_RUN;
    }
    if f.swapped_at_merge {
        flags |= EDGE_SWAPPED_AT_MERGE;
    }
    if contained {
        flags |= EDGE_CONTAINED_REPAIR;
    }
    if complete {
        flags |= EDGE_COMPLETE_SUFFIX;
    }
    let edge = RepairEdge {
        head: f.head,
        cost: f.cost,
        dynamic: f.head.dynamic,
        line_penalty,
        visible_weight,
        error_bytes,
        missing_count,
        skipped_count,
        confirmed_clean_shifts: clean_shifts,
        stack_depth_non_extra: u16::try_from(stack_node.depth_non_extra).unwrap_or(u16::MAX),
        owner: u16::try_from(f.owner).unwrap_or(u16::MAX),
        nodes: f.nodes,
        birth: f.birth,
        payload_idx: u32::try_from(payload_idx).unwrap_or(u32::MAX),
        pack_group,
        pack_pos,
        saved_errors_head,
        joined_seeds: joined_mask,
        flags,
        origin: f.origin,
        halted_raw: f.halted_raw,
        public_leaf: f.public_leaf,
        contextual_end: f.contextual_end,
    };
    let payload = EdgePayload {
        normal_path: f.normal_path.clone(),
        pops: f.pops,
        error_start: f.error_start,
        stalls: f.stalls,
        island_span: f.island_span,
        island_cost: f.island_cost,
        island_trees: f.island_trees,
        island_skips: f.island_skips,
        island_origin: f.island_origin,
        pasts: f.pasts.clone(),
        past_tags: f.past_tags.clone(),
        joined_seeds: f.joined_seeds.clone(),
        had_alt,
    };
    Ok((edge, payload))
}

fn edge_to_frontier(
    edge: &RepairEdge,
    saved_errors: &SavedErrorArena,
    payloads: &[EdgePayload],
) -> Frontier {
    let p = &payloads[edge.payload_idx as usize];
    Frontier {
        head: edge.head,
        owner: usize::from(edge.owner),
        origin: edge.origin,
        cost: edge.cost,
        nodes: edge.nodes,
        pops: p.pops,
        error_start: p.error_start,
        stalls: p.stalls,
        island_span: p.island_span,
        island_cost: p.island_cost,
        island_trees: p.island_trees,
        island_skips: p.island_skips,
        island_origin: p.island_origin,
        island_crossings: IslandCrossings {
            layout: (edge.flags & EDGE_LAYOUT_CROSSED) != 0,
            recovery_run: (edge.flags & EDGE_RECOVERY_RUN) != 0,
        },
        alt: None,
        birth: edge.birth,
        pasts: p.pasts.clone(),
        past_tags: p.past_tags.clone(),
        joined_seeds: p.joined_seeds.clone(),
        normal_path: p.normal_path.clone(),
        halted_raw: edge.halted_raw,
        public_leaf: edge.public_leaf,
        contextual_end: edge.contextual_end,
        saved_errors: saved_errors.to_vec(edge.saved_errors_head),
        swapped_at_merge: (edge.flags & EDGE_SWAPPED_AT_MERGE) != 0,
        eof_substituted_skip: (edge.flags & EDGE_EOF_SUB_SKIP) != 0,
    }
}

fn unpack_chain(
    mut frontier: Frontier,
    pack_group: u16,
    out: &mut Vec<(Frontier, u16, u8, bool)>,
) {
    let parent_phase = frontier.head.phase;
    let had_alt = frontier.alt.is_some();
    let mut next_alt = frontier.alt.take();
    out.push((frontier, pack_group, 0, had_alt));
    let mut pos = 1_u8;
    while let Some(mut child) = next_alt {
        next_alt = child.alt.take();
        child.head.phase = parent_phase;
        out.push((*child, pack_group, pos, true));
        pos = pos.saturating_add(1);
    }
}

fn flatten_to_frontiers(
    machine: &mut Machine<'_>,
    cls: &EquivalenceClass,
    saved_errors: &SavedErrorArena,
    payloads: &[EdgePayload],
    work: Work<'_>,
) -> Result<Frontier, Refusal> {
    let mut reconstructed: Vec<Frontier> = cls
        .edges()
        .map(|edge| edge_to_frontier(edge, saved_errors, payloads))
        .collect();

    if let Some(primary_edge) = cls.best_edge()
        && reconstructed.len() >= 2
        && !reconstructed[0].in_error()
        && !reconstructed[0].head.in_extra()
        && reconstructed[0].effective_cost() > 0
    {
        let primary_group = primary_edge.pack_group;
        let mut best_idx = 0usize;
        for (candidate_idx, edge) in cls.edges().enumerate().skip(1) {
            // Preserve the existing primary/twin order among already-packed edges (`pack_group`
            // identical); only arbitrate `same_enclosure || prefers_twin_over_primary` for
            // newly merged top-level peers (`pack_group != primary_group && pack_pos == 0`).
            if edge.pack_group == primary_group || edge.pack_pos != 0 {
                continue;
            }
            let prefer_candidate = same_enclosure(
                machine,
                &reconstructed[best_idx],
                &reconstructed[candidate_idx],
                work,
            )? || prefers_twin_over_primary(
                machine,
                &reconstructed[best_idx],
                &reconstructed[candidate_idx],
                work,
            )?;
            if prefer_candidate {
                best_idx = candidate_idx;
            }
        }
        let had_new_peer = cls
            .edges()
            .skip(1)
            .any(|e| e.pack_group != primary_group && e.pack_pos == 0);
        if best_idx != 0 {
            let winner = reconstructed.remove(best_idx);
            let mut old_primary = reconstructed.remove(0);
            old_primary.swapped_at_merge = false;
            reconstructed.insert(0, winner);
            reconstructed[0].swapped_at_merge = true;
            reconstructed.insert(1, old_primary);
        } else if had_new_peer && !payloads[primary_edge.payload_idx as usize].had_alt {
            reconstructed[0].swapped_at_merge = false;
            for twin in reconstructed.iter_mut().skip(1) {
                twin.swapped_at_merge = false;
            }
        }
    }

    let mut primary = reconstructed.remove(0);
    let mut tail: Option<Box<Frontier>> = None;
    for mut twin in reconstructed.into_iter().rev() {
        twin.alt = tail;
        tail = Some(Box::new(twin));
    }
    primary.alt = tail;
    Ok(primary)
}

/// Active-beam frontier condensation entrypoint (routes through `RecoveryDag`, with
/// `shadow_audit` fallback when `ShadowMode::RecoveryDag` evaluates the legacy path).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn condense(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    source: Option<&[u8]>,
    work: Work<'_>,
    live: &mut Vec<Frontier>,
    separate_owners: bool,
    settled_out: &mut Option<usize>,
    stats: &mut SessionStats,
) -> Result<u32, Refusal> {
    #[cfg(feature = "shadow_audit")]
    if !recovery_dag_active() {
        return super::frontier::condense_frontiers(
            machine,
            input,
            work,
            live,
            separate_owners,
            settled_out,
            stats,
        );
    }
    condense_frontiers_dag(
        machine,
        input,
        source,
        work,
        live,
        Policy::TransitiveProgress,
        separate_owners,
        settled_out,
        stats,
    )
}

/// Active-beam cross-class dominance pricing entrypoint (routes through `RecoveryDag`,
/// with `shadow_audit` fallback when `ShadowMode::RecoveryDag` evaluates legacy).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn better_exists(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    live: &[Frontier],
    finished: &Option<(Frontier, bool)>,
    self_idx: usize,
    estimate: u32,
    pos: u32,
    insertion: Option<(usize, u32, u32)>,
    new_resumes: Option<usize>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    #[cfg(feature = "shadow_audit")]
    if !recovery_dag_active() {
        return super::frontier::better_exists(
            machine,
            live,
            finished,
            self_idx,
            estimate,
            pos,
            insertion,
            new_resumes,
        );
    }
    better_exists_dag(
        machine,
        input,
        live,
        finished,
        self_idx,
        estimate,
        pos,
        insertion,
        new_resumes,
        work,
    )
}

fn merge_paused_enclosures(
    machine: &mut Machine<'_>,
    live: &mut Vec<Frontier>,
    separate_owners: bool,
    stats: &mut SessionStats,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let mut p_idx = 0usize;
    while p_idx < live.len() {
        let mut merged_paused = false;
        for j in 0..p_idx {
            let (pi, pj) = (
                matches!(live[p_idx].head.phase, HeadPhase::PausedAtError),
                matches!(live[j].head.phase, HeadPhase::PausedAtError),
            );
            let owners_ok = !separate_owners
                || live[j].owner == live[p_idx].owner
                || (live[j].effective_cost() == live[p_idx].effective_cost()
                    && live[j].head.dynamic == live[p_idx].head.dynamic
                    && live[j]
                        .origin
                        .zip(live[p_idx].origin)
                        .is_some_and(|(a, b)| a.same_closed(b)));
            if pi
                && pj
                && live[j].saved_errors.is_empty()
                && live[p_idx].saved_errors.is_empty()
                && owners_ok
                && live[j].state(machine) == live[p_idx].state(machine)
                && live[j].head.cursor == live[p_idx].head.cursor
                && live[j].head.in_extra() == live[p_idx].head.in_extra()
                && live[j].effective_cost() == live[p_idx].effective_cost()
                && live[j].head.dynamic == live[p_idx].head.dynamic
                && live[j]
                    .head
                    .look
                    .zip(live[p_idx].head.look)
                    .is_some_and(|(a, b)| a.token == b.token && a.after == b.after)
                && same_enclosure(machine, &live[j], &live[p_idx], work)?
            {
                let removed = live.remove(p_idx);
                live[j] = removed;
                stats.merges += 1;
                merged_paused = true;
                break;
            }
        }
        if !merged_paused {
            p_idx += 1;
        }
    }
    Ok(())
}

fn resolve_separate_owner_classes(dag: &mut RecoveryDag, settled_out: &mut Option<usize>) {
    for cls in &mut dag.classes {
        if cls.len() < 2 {
            continue;
        }
        let Some((winner_owner, winner_group)) = cls
            .edges()
            .filter(|e| e.pack_pos == 0)
            .min_by_key(|e| e.owner)
            .map(|e| (e.owner, e.pack_group))
        else {
            continue;
        };
        if cls
            .edges()
            .any(|e| e.pack_pos == 0 && e.owner != winner_owner)
        {
            cls.retain_group(winner_group);
            cls.sort_edges();
            *settled_out = Some(usize::from(winner_owner));
        }
    }
}

fn prune_closed_peer_skips(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    dag: &mut RecoveryDag,
    payloads: &[EdgePayload],
    work: Work<'_>,
) -> Result<(), Refusal> {
    let saved_errors = &dag.saved_errors;
    for cls in &mut dag.classes {
        if cls.len() < 2 {
            continue;
        }
        let Some(primary_edge) = cls.best_edge().copied() else {
            continue;
        };
        if primary_edge.in_error() || primary_edge.cost == 0 || primary_edge.head.in_extra() {
            continue;
        }
        let p_front = edge_to_frontier(&primary_edge, saved_errors, payloads);
        let mut drop_groups: Vec<u16> = Vec::new();
        let mut primary_lost = false;
        for cand_edge in cls.edges().skip(1) {
            if cand_edge.pack_pos != 0
                || cand_edge.pack_group == primary_edge.pack_group
                || cand_edge.effective_cost() != primary_edge.effective_cost()
                || cand_edge.dynamic != primary_edge.dynamic
            {
                continue;
            }
            let c_front = edge_to_frontier(cand_edge, saved_errors, payloads);
            match super::frontier::compare_closed_peer_skip(
                machine, input, &p_front, &c_front, work,
            )? {
                Ordering::Greater => drop_groups.push(cand_edge.pack_group),
                Ordering::Less => {
                    primary_lost = true;
                    drop_groups.push(primary_edge.pack_group);
                    break;
                }
                Ordering::Equal => {}
            }
        }
        for dg in drop_groups {
            cls.remove_group(dg);
        }
        if primary_lost {
            cls.sort_edges();
        }
    }
    Ok(())
}

/// Condense live frontiers through `RecoveryDag`:
/// - Collision-free `RecoveryBucketKey` using exact `cursor.snapshot`
/// - `MAX_PACKED_EDGES = 4` undominated handles per `EquivalenceClass`
/// - Two-regime Pareto dominance (`MAX_PRUNE_SPREAD = 4000`, `LOOKAHEAD_CONFIRM = 2`,
///   EOF short-tail cutoff, shallow-return layout guard)
/// - Bounded `MAX_ACTIVE_CLASSES = 16` eviction reserving `MIN_PURE_STRUCTURAL_SLOTS = 4`
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn condense_frontiers_dag(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    source: Option<&[u8]>,
    work: Work<'_>,
    live: &mut Vec<Frontier>,
    _policy: Policy,
    separate_owners: bool,
    settled_out: &mut Option<usize>,
    stats: &mut SessionStats,
) -> Result<u32, Refusal> {
    live.retain(|f| {
        !matches!(
            f.head.phase,
            HeadPhase::Halted | HeadPhase::Finished { .. }
        )
    });
    if live.is_empty() {
        return Ok(u32::MAX);
    }

    for i in 0..live.len() {
        for j in 0..i {
            if super::frontier::pair_repairs(machine, live, j, i) {
                break;
            }
        }
    }

    // Handle `PausedAtError` enclosure merges cleanly (replacing duplicates rather than
    // spawning extra `alt` twin seeds) before packing into `RecoveryDag`.
    merge_paused_enclosures(machine, live, separate_owners, stats, work)?;

    let mut unpacked = Vec::with_capacity(live.len() * 2);
    for (group_idx, f) in live.drain(..).enumerate() {
        unpack_chain(f, u16::try_from(group_idx).unwrap_or(u16::MAX), &mut unpacked);
    }

    let mut dag = RecoveryDag::new();
    let mut payloads = Vec::with_capacity(unpacked.len());
    let mut rejected_group: Option<u16> = None;

    for (f, pack_group, pack_pos, had_alt) in unpacked {
        if pack_pos > 0 && rejected_group == Some(pack_group) {
            continue;
        }
        let payload_idx = payloads.len();
        let (edge, payload) = frontier_to_edge(
            machine,
            &mut dag,
            &f,
            payload_idx,
            pack_group,
            pack_pos,
            had_alt,
            work,
        )?;
        let key = build_bucket_key(machine, f.head, f.owner, separate_owners, work)?;

        let (outcome, merges) =
            dag.insert_edge_outcome(machine, key, &edge, separate_owners, work)?;
        if pack_pos == 0 && outcome == EdgeInsertOutcome::Rejected {
            rejected_group = Some(pack_group);
        }
        stats.merges += merges;
        payloads.push(payload);
    }

    if separate_owners {
        resolve_separate_owner_classes(&mut dag, settled_out);
    } else {
        prune_closed_peer_skips(machine, input, &mut dag, &payloads, work)?;
    }

    if dag.classes.len() >= 2 {
        stats.evictions += dag.prune_dominated(input, source, input.end_byte(), work)?;
    }
    stats.evictions += dag.evict_to_bound(work)?;
    for cls in &dag.classes {
        let front = flatten_to_frontiers(machine, cls, &dag.saved_errors, &payloads, work)?;
        live.push(front);
    }
    live.sort_by_key(Frontier::transitive_key);

    let min_clean = live
        .iter()
        .filter(|f| !f.in_error())
        .map(|f| f.cost)
        .min()
        .unwrap_or(u32::MAX);
    Ok(min_clean)
}

/// Two-regime `better_exists` check for `RecoveryDag` mode:
/// retires the `1800` cliff in favor of `MAX_PRUNE_SPREAD = 4000`, preserves
/// pure-structural branches against unconfirmed synthetic insertions (`LOOKAHEAD_CONFIRM = 2`),
/// and enforces shallow-return layout protection across differing layout snapshots.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn better_exists_dag(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    live: &[Frontier],
    finished: &Option<(Frontier, bool)>,
    self_idx: usize,
    estimate: u32,
    pos: u32,
    insertion: Option<(usize, u32, u32)>,
    new_resumes: Option<usize>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let self_f = &live[self_idx];
    let self_cursor = self_f.head.cursor;
    let self_cost = self_f.cost.saturating_sub(self_f.island_cost);
    let (_, self_missing, _) = journal_repair_metrics(machine, self_f.head, work)?;
    let remaining_tokens =
        estimate_remaining_non_extra_tokens(self_f.head, input, input.raw_source());
    let is_skip_check = new_resumes.is_some();
    if let Some((fin, _)) = finished
        && fin.cost <= estimate
    {
        return Ok(true);
    }
    let spread_limit = if is_skip_check
        || self_missing > 0
        || remaining_tokens < u32::from(LOOKAHEAD_CONFIRM)
    {
        super::facts::MAX_COST_DIFFERENCE
    } else {
        MAX_PRUNE_SPREAD
    };

    for (k, other) in live.iter().enumerate() {
        if k == self_idx
            || other.head.cursor.pos < pos
            || matches!(
                other.head.phase,
                HeadPhase::Halted | HeadPhase::Finished { .. }
            )
        {
            continue;
        }
        if let Some(first_new) = new_resumes
            && k >= first_new
            && !other.in_error()
            && other.cost < self_cost
            && other.head.cursor == self_cursor
        {
            return Ok(false);
        }
        let oc = other.effective_cost();
        if let Some((host, nodes, discarded_marker)) = insertion
            && k == host
            && !other.in_error()
            && other.head.cursor == self_cursor
        {
            let pop_cost = estimate.saturating_add(discarded_marker);
            if oc < pop_cost
                && pop_cost
                    .saturating_sub(oc)
                    .saturating_mul(nodes.saturating_add(1))
                    > super::facts::MAX_COST_DIFFERENCE
            {
                return Ok(true);
            }
            continue;
        }
        if other.in_error() {
            continue;
        }
        let (other_clean_shifts, _, _) = journal_repair_metrics(machine, other.head, work)?;
        let other_contained =
            machine.has_unresumed_contained_repair(other.head.stack, other.head.cursor.pos)?;
        let other_confirmed =
            other_clean_shifts >= LOOKAHEAD_CONFIRM || other.nodes > u32::from(LOOKAHEAD_CONFIRM);
        let other_depth = u16::try_from(machine.arena.stack(other.head.stack).depth_non_extra)
            .unwrap_or(u16::MAX);
        let (_, other_err_bytes) = compute_line_and_error_metrics(
            other.error_start,
            other.island_span,
            other.head.cursor.pos,
            machine.arena.stack(other.head.stack).value.err_cost,
        );
        if self_f.in_error()
            && self_missing == 0
            && other_depth == 1
            && other_err_bytes > 0
            && other.head.cursor.snapshot != self_cursor.snapshot
            && other_clean_shifts < LOOKAHEAD_CONFIRM
        {
            continue;
        }
        let eff_spread = if is_skip_check
            || self_missing > 0
            || remaining_tokens < u32::from(LOOKAHEAD_CONFIRM)
            || other_confirmed
            || other.nodes >= u32::from(LOOKAHEAD_CONFIRM)
        {
            super::facts::MAX_COST_DIFFERENCE
        } else {
            spread_limit
        };
        if oc < estimate
            && estimate
                .saturating_sub(oc)
                .saturating_mul(other.nodes.saturating_add(1))
                > eff_spread
            && ((new_resumes.is_none() && other.head.cursor.pos > pos) || !other_contained)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
