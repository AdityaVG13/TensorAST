//! Equal-cost twin arbitration across diverged reductions, enclosure checks,
//! nominee pairing, and closed-peer skip resolution. Imports only `super::dominance`.

use super::dominance::Frontier;
use crate::control::{Phase, Refusal, Work};
use crate::language::ERROR;
use crate::lexer::Token;
use crate::parse::input::Input;
use crate::parse::recovery::dag::budget::overflow_room;
use crate::parse::recovery::facts::state_has_any_extra;
use crate::parse::recovery::machine::{
    Head, HeadPhase, JournalId, Machine, Observation, Operator, RecoveryOutcome, StackId,
    StackValue, Step, extract_steps,
};
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;
use std::cmp::Ordering;

struct ReduceSide {
    caller: StackId,
    err: u32,
    slice: Vec<StackValue>,
    keeps_orig: bool,
}

fn twin_wins_diverged_reduce(
    machine: &Machine<'_>,
    frontier: &Frontier,
    twin: &Frontier,
    left: &ReduceSide,
    right: &ReduceSide,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let left_top = machine.arena.stack(frontier.head.stack).value;
    let right_top = machine.arena.stack(twin.head.stack).value;
    let different_extent = left_top.span != right_top.span;
    if different_extent && frontier.cost != twin.cost {
        return Ok(twin.cost <= frontier.cost);
    }
    if different_extent && encloses_peer_region(machine, twin, frontier, work)? {
        return Ok(true);
    }
    if different_extent && encloses_peer_region(machine, frontier, twin, work)? {
        return Ok(false);
    }
    if right.err == left.err {
        let shifts_skip = |a: &ReduceSide, ah: Head, b: &ReduceSide, bh: Head| -> Result<bool, Refusal> {
            Ok(padded_operand_shift(machine, &a.slice, &b.slice, ah, bh, work)?
                || shifts_peer_skipped_token(machine, ah, bh, work)?)
        };
        if shifts_skip(left, frontier.head, right, twin.head)? {
            return Ok(right.keeps_orig || slice_prefers_first(machine, &right.slice, &left.slice));
        }
        if shifts_skip(right, twin.head, left, frontier.head)? {
            return Ok(!(left.keeps_orig || slice_prefers_first(machine, &left.slice, &right.slice)));
        }
    }
    if right.err > left.err {
        return Ok(false);
    }
    if frontier.cost != twin.cost {
        return Ok(twin.cost < frontier.cost);
    }
    if left.caller != right.caller {
        return Ok((right.err < left.err || !frontier.swapped_at_merge)
            && same_stack_states(
                machine,
                left.caller,
                right.caller,
                work,
                frontier.head.cursor.pos,
            )?);
    }
    Ok(!frontier.swapped_at_merge)
}

/// Advance BOTH `frontier` and its attached equal-cost twin across `Reduce(action)` and
/// arbitrate when their popped handles diverge (`recover_versions_cohort::reduce_predecessors`):
/// - Returns `(handled, split_twin)`. When `handled == true`, `frontier` itself has ALREADY
///   had `Reduce(action)` applied (and swapped with `twin` if `twin` won); when `handled == false`,
///   neither reduction succeeded and caller falls back to ordinary `machine.apply`.
pub(in crate::parse::recovery) fn arbitrate_twin_on_reduce(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    frontier: &mut Frontier,
    action: Action,
) -> Result<(bool, Option<Frontier>), Refusal> {
    let Some(mut twin) = frontier.alt.take() else {
        return Ok((false, None));
    };
    let Action::Reduce { child_count, .. } = action else {
        frontier.alt = Some(twin);
        return Ok((false, None));
    };
    let left_summary = machine.reduce_handle_summary(frontier.head, child_count)?;
    let right_summary = machine.reduce_handle_summary(twin.head, child_count)?;
    let (Some((left_err, left_caller, left_slice)), Some((right_err, right_caller, right_slice))) =
        (left_summary, right_summary)
    else {
        return Ok((false, Some(*twin)));
    };
    let same_handle = left_slice == right_slice;
    let pre_work = Work::new(input.control(), Phase::Recover);
    let right_keeps_orig =
        !same_handle && prefers_twin_over_primary(machine, frontier, &twin, pre_work)?;
    let left_keeps_orig =
        !same_handle && prefers_twin_over_primary(machine, &twin, frontier, pre_work)?;
    // Advance twin on the same reduction while preserving its own `look` (`None` after shift,
    // matching `recover_versions_cohort::reduce_predecessors`): if the twin wins, its `None`
    // lookahead forces re-observation in the reduced state so `keyword_as_word` sees
    // `receiver == top.state` and `session` preserves the prior `PublicState` origin.
    let prev_twin_look = twin.head.look;
    twin.head.look = frontier.head.look;
    let vis_nodes = machine.visible_nodes_for(action);
    let twin_reduced = match machine.apply(input, twin.head, Operator::Reduce(action))? {
        RecoveryOutcome::Continue(mut next) => {
            next.look = prev_twin_look;
            twin.head = next;
            twin.nodes = twin.nodes.saturating_add(vis_nodes);
            true
        }
        _ => false,
    };
    if !twin_reduced {
        return Ok((false, Some(*twin)));
    }
    // Advance primary so BOTH `frontier` and `twin` are in their reduced state before
    // comparing extents, enclosing peer regions, and caller states.
    let RecoveryOutcome::Continue(primary_next) =
        machine.apply(input, frontier.head, Operator::Reduce(action))?
    else {
        frontier.head.phase = HeadPhase::Halted;
        return Ok((true, Some(*twin)));
    };
    frontier.head = primary_next;
    frontier.nodes = frontier.nodes.saturating_add(vis_nodes);

    if frontier.state(machine) != twin.state(machine) {
        // Twin diverged into a distinct outer caller state: split it back out as a live frontier.
        return Ok((true, Some(*twin)));
    }
    if same_handle {
        // Still congruent within this reduction; keep twin attached.
        frontier.alt = Some(twin);
        return Ok((true, None));
    }
    let work = Work::new(input.control(), Phase::Recover);
    let left = ReduceSide {
        caller: left_caller,
        err: left_err,
        slice: left_slice,
        keeps_orig: left_keeps_orig,
    };
    let right = ReduceSide {
        caller: right_caller,
        err: right_err,
        slice: right_slice,
        keeps_orig: right_keeps_orig,
    };
    let different_parent = left_caller != right_caller;
    let won = twin_wins_diverged_reduce(machine, frontier, &twin, &left, &right, work)?;
    if won {
        if different_parent {
            let mut old = std::mem::replace(frontier, *twin);
            old.alt = None;
            old.swapped_at_merge = false;
            frontier.swapped_at_merge = true;
            frontier.alt = Some(Box::new(old));
        } else {
            *frontier = *twin;
        }
        return Ok((true, None));
    }
    if different_parent {
        frontier.alt = Some(twin);
    }
    Ok((true, None))
}

/// Keep an attached twin synchronized across `Shift` or `Extra` operators without re-invoking
/// `Deferred` ownership resolution on the twin's stack (`recover_versions.rs:535`).
pub(in crate::parse::recovery) fn step_twin_non_reduce(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    frontier: &mut Frontier,
    op: Operator,
    known_shift: Option<(StateId, bool)>,
    look_visible: bool,
) -> Result<(), Refusal> {
    let Some(mut twin) = frontier.alt.take() else {
        return Ok(());
    };
    twin.head.look = frontier.head.look;
    let outcome = match (op, known_shift) {
        (Operator::Shift, Some((target, extra))) => {
            machine.apply_known_shift(twin.head, target, extra)?
        }
        _ => machine.apply(input, twin.head, op)?,
    };
    if let RecoveryOutcome::Continue(next) = outcome {
        twin.head = next;
        if matches!(op, Operator::Shift) && look_visible {
            twin.nodes = twin.nodes.saturating_add(1);
        }
        frontier.alt = Some(twin);
    }
    Ok(())
}

/// True when both heads just shifted the exact same non-empty token from distinct LR callers
/// (`recover_versions_owner::shift_caller`), so unequal dynamic precedence must stay unmerged.
pub(in crate::parse::recovery) fn distinct_shift_callers(machine: &Machine<'_>, a: Head, b: Head) -> bool {
    let shift_caller = |head: Head| -> Option<(StateId, Token)> {
        let jid = head.journal?;
        let Step::Shift {
            look,
            extra: false,
            ..
        } = machine.arena.journal(jid).step
        else {
            return None;
        };
        if look.token.start >= look.token.end {
            return None;
        }
        let parent = machine.arena.stack(head.stack).parent?;
        Some((machine.arena.stack(parent).value.state, look.token))
    };
    matches!(
        (shift_caller(a), shift_caller(b)),
        (Some((left, tok)), Some((right, same))) if left != right && tok == same
    )
}

/// Verify exact non-extra LR stack-state congruence (skipping extra/ERROR slots so stacks
/// sharing identical LR caller states merge cleanly, matching `recover_versions_owner::can_merge`).
fn same_stack_states(
    machine: &Machine<'_>,
    mut a: StackId,
    mut b: StackId,
    work: Work<'_>,
    pos: u32,
) -> Result<bool, Refusal> {
    if a == b {
        return Ok(true);
    }
    let next_non_extra = |mut id: StackId| -> StackId {
        loop {
            let node = machine.arena.stack(id);
            if node.value.flags & FLAG_EXTRA == 0 || node.parent.is_none() {
                return id;
            }
            id = node.parent.unwrap_or(id);
        }
    };
    a = next_non_extra(a);
    b = next_non_extra(b);
    let na = machine.arena.stack(a);
    let nb = machine.arena.stack(b);
    if na.depth_non_extra != nb.depth_non_extra || na.value.state != nb.value.state {
        return Ok(false);
    }
    for _ in 0..64 {
        work.require(pos as usize, 1)?;
        let node_a = machine.arena.stack(a);
        let node_b = machine.arena.stack(b);
        if node_a.value.state != node_b.value.state {
            return Ok(false);
        }
        match (node_a.parent, node_b.parent) {
            (None, None) => return Ok(true),
            (Some(pa), Some(pb)) => {
                let na = next_non_extra(pa);
                let nb = next_non_extra(pb);
                if na == nb {
                    return Ok(true);
                }
                a = na;
                b = nb;
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

fn stacks_equal(
    machine: &Machine<'_>,
    mut a: Option<StackId>,
    mut b: Option<StackId>,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    loop {
        if a == b {
            return Ok(true);
        }
        let (Some(ia), Some(ib)) = (a, b) else {
            return Ok(false);
        };
        work.require(pos as usize, 1)?;
        let na = machine.arena.stack(ia);
        let nb = machine.arena.stack(ib);
        if na.height != nb.height || na.value != nb.value {
            return Ok(false);
        }
        a = na.parent;
        b = nb.parent;
    }
}

fn collect_stack_values(
    machine: &Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<Vec<StackValue>, Refusal> {
    let mut vals = Vec::new();
    let mut cur = Some(head.stack);
    while let Some(id) = cur {
        work.require(head.cursor.pos as usize, 1)?;
        let node = machine.arena.stack(id);
        vals.push(node.value);
        cur = node.parent;
    }
    vals.reverse();
    Ok(vals)
}

fn trim_common_prefix_suffix<'a>(
    left: &'a [StackValue],
    right: &'a [StackValue],
) -> (usize, &'a [StackValue], &'a [StackValue], &'a [StackValue]) {
    let common = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    let (rem_l, rem_r) = (&left[common..], &right[common..]);
    let suffix = rem_l
        .iter()
        .rev()
        .zip(rem_r.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mid_l = &rem_l[..rem_l.len() - suffix];
    let mid_r = &rem_r[..rem_r.len() - suffix];
    let common_suffix = &rem_l[rem_l.len() - suffix..];
    (common, mid_l, mid_r, common_suffix)
}

fn unit_error_beats_enclosed(mid_p: &[StackValue], mid_o: &[StackValue]) -> bool {
    let ([unit, error], [enclosed]) = (mid_p, mid_o) else {
        return false;
    };
    unit.flags & FLAG_EXTRA == 0
        && enclosed.flags & FLAG_EXTRA == 0
        && unit.symbol == enclosed.symbol
        && unit.state == enclosed.state
        && unit.span.0 == enclosed.span.0
        && unit.span.1 <= error.span.0
        && error.span.1 == enclosed.span.1
        && error.span.0 < error.span.1
        && error.symbol == ERROR
        && error.flags & FLAG_EXTRA != 0
        && error.state == unit.state
        && enclosed.is_error_node
        && enclosed.err_cost > 0
        && unit.err_cost == 0
        && !unit.contained_err
        && error.err_cost == enclosed.err_cost
}

fn original_error_beats_replacement(
    machine: &Machine<'_>,
    mid_p: &[StackValue],
    mid_o: &[StackValue],
) -> bool {
    let ([original, skipped_err], [popped_err, replacement]) = (mid_p, mid_o) else {
        return false;
    };
    popped_err.flags & FLAG_EXTRA != 0
        && popped_err.symbol == ERROR
        && popped_err.is_error_node
        && skipped_err.flags & FLAG_EXTRA != 0
        && skipped_err.symbol == ERROR
        && skipped_err.is_error_node
        && original.flags & FLAG_EXTRA == 0
        && replacement.flags & FLAG_EXTRA == 0
        && !original.contained_err
        && !replacement.contained_err
        && !machine.is_nonterminal_or_aux(original.symbol)
        && original.symbol == replacement.symbol
        && original.state == replacement.state
        && original.span.0 < original.span.1
        && replacement.span.0 < replacement.span.1
        && original.span.1 == replacement.span.0
        && original.span == popped_err.span
        && replacement.span == skipped_err.span
}

fn slices_prefer_first(
    machine: &Machine<'_>,
    preferred: &[StackValue],
    other: &[StackValue],
    require_clean_suffix: bool,
    require_common_gt_one: bool,
) -> bool {
    let (common, mid_p, mid_o, suffix) = trim_common_prefix_suffix(preferred, other);
    if require_clean_suffix
        && (suffix.is_empty()
            || !suffix
                .iter()
                .any(|v| v.flags & FLAG_EXTRA == 0 && !v.contained_err && v.span.0 < v.span.1))
    {
        return false;
    }
    unit_error_beats_enclosed(mid_p, mid_o)
        || ((!require_common_gt_one || common > 1)
            && original_error_beats_replacement(machine, mid_p, mid_o))
}

fn twin_headers_match(a: &Frontier, b: &Frontier) -> bool {
    !a.head.in_extra()
        && !b.head.in_extra()
        && a.cost == b.cost
        && a.head.dynamic == b.head.dynamic
        && a.head.cursor == b.head.cursor
}

/// Strictly anti-symmetric (permutation-invariant) twin arbitration when two equal-cost,
/// equal-dynamic histories at the same `(state, cursor)` have shifted a shared clean suffix:
/// 1. `completed_before_disjoint_error` (`recover_versions_owner.rs:863-929`):
///    `[unit, ERROR]` beats `[enclosed]` when `unit` is clean and `ERROR` accounts for the
///    exact trailing discarded bytes.
/// 2. `keeps_original_terminal` (`recover_versions_owner.rs:719-770`):
///    `[original, ERROR]` beats `[ERROR, replacement]` when both preserve the same symbol
///    over the exact same `[lo, hi]` extent and share a clean following suffix.
pub(in crate::parse::recovery) fn prefers_twin_over_primary(
    machine: &Machine<'_>,
    primary: &Frontier,
    peer: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if !twin_headers_match(primary, peer)
        || matches!(primary.head.phase, HeadPhase::ErrorMode(_))
        || matches!(peer.head.phase, HeadPhase::ErrorMode(_))
    {
        return Ok(false);
    }
    let left = collect_stack_values(machine, primary.head, work)?;
    let right = collect_stack_values(machine, peer.head, work)?;
    Ok(slices_prefer_first(machine, &right, &left, true, true))
}

/// Strictly anti-symmetric handle-slice comparison: returns `true` when `preferred` preserves
/// `[original, ERROR]` or `[unit, ERROR]` over `other`'s `[ERROR, replacement]` or `[enclosed]`.
fn slice_prefers_first(
    machine: &Machine<'_>,
    preferred: &[StackValue],
    other: &[StackValue],
) -> bool {
    slices_prefer_first(machine, preferred, other, false, false)
}

struct DivergentReturnShift {
    shifted: Option<Token>,
    pspan: (u32, u32),
    ppop: usize,
    qpop: usize,
    p_has_skip: bool,
    peer_before_return: Option<JournalId>,
}

fn has_preceding_skip(
    machine: &Machine<'_>,
    mut scan: Option<JournalId>,
    pos: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for _ in 0..64 {
        let Some(sid) = scan else {
            break;
        };
        work.require(pos, 1)?;
        let sn = machine.arena.journal(sid);
        match sn.step {
            Step::Skip { .. } => return Ok(true),
            Step::Return { .. } | Step::Shift { .. } | Step::Missing { .. } => break,
            _ => {}
        }
        scan = sn.parent;
    }
    Ok(false)
}

type PeerReturn = ((u32, u32), usize);

fn find_peer_return(
    machine: &Machine<'_>,
    cur_q: &mut Option<JournalId>,
    pos: usize,
    work: Work<'_>,
) -> Result<Option<PeerReturn>, Refusal> {
    while let Some(qid) = *cur_q {
        work.require(pos, 1)?;
        let qnode = machine.arena.journal(qid);
        *cur_q = qnode.parent;
        if let Step::Return { span, popped, .. } = qnode.step {
            return Ok(Some((span, popped)));
        }
    }
    Ok(None)
}

fn scan_single_preceding_skip(
    machine: &Machine<'_>,
    mut scan_q: Option<JournalId>,
    pos: usize,
    work: Work<'_>,
) -> Result<Option<(Observation, bool)>, Refusal> {
    let mut found: Option<(Observation, bool)> = None;
    for _ in 0..64 {
        let Some(sid) = scan_q else {
            break;
        };
        work.require(pos, 1)?;
        let sn = machine.arena.journal(sid);
        match sn.step {
            Step::Skip { look, extra, .. } => {
                if found.is_some() {
                    return Ok(None);
                }
                found = Some((look, extra));
            }
            Step::Return { .. } | Step::Shift { .. } | Step::Missing { .. } => break,
            _ => {}
        }
        scan_q = sn.parent;
    }
    Ok(found)
}

fn find_divergent_return_shift(
    machine: &Machine<'_>,
    primary: Head,
    peer: Head,
    pos: usize,
    work: Work<'_>,
) -> Result<Option<DivergentReturnShift>, Refusal> {
    let mut shifted: Option<Token> = None;
    let mut cur_p = primary.journal;
    let mut cur_q = peer.journal;
    for _ in 0..256 {
        let Some(pid) = cur_p else {
            break;
        };
        work.require(pos, 1)?;
        let pnode = machine.arena.journal(pid);
        cur_p = pnode.parent;
        match pnode.step {
            Step::Shift {
                look,
                extra: false,
                ..
            } if look.token.start < look.token.end => {
                shifted = Some(look.token);
            }
            Step::Return {
                span: pspan,
                popped: ppop,
                ..
            } => {
                let p_has_skip = has_preceding_skip(machine, cur_p, pos, work)?;
                let Some((qspan, qpop)) = find_peer_return(machine, &mut cur_q, pos, work)?
                else {
                    return Ok(None);
                };
                if (qspan, qpop) == (pspan, ppop) {
                    shifted = None;
                    continue;
                }
                return Ok(Some(DivergentReturnShift {
                    shifted,
                    pspan,
                    ppop,
                    qpop,
                    p_has_skip,
                    peer_before_return: cur_q,
                }));
            }
            _ => {}
        }
    }
    Ok(None)
}

/// True when `primary` popped syntax BEFORE a shifted token (with zero skipped units in that
/// island) while `peer` did NOT pop and skipped ONLY that exact token
/// (`recover_versions_owner::shifts_peer_skipped_token` + `recover_attach::disputes_skip`).
fn shifts_peer_skipped_token(
    machine: &Machine<'_>,
    primary: Head,
    peer: Head,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = primary.cursor.pos as usize;
    let Some(div) = find_divergent_return_shift(machine, primary, peer, pos, work)? else {
        return Ok(false);
    };
    let Some(tok) = div.shifted else {
        return Ok(false);
    };
    // `primary` must pop at exact `lo` with zero skipped units (`pops_before`: `self.at == token.start`).
    if div.ppop == 0 || div.p_has_skip || div.pspan.1 != tok.start || div.qpop != 0 {
        return Ok(false);
    }
    let Some((q_look, _)) =
        scan_single_preceding_skip(machine, div.peer_before_return, pos, work)?
    else {
        return Ok(false);
    };
    Ok(q_look.token == tok)
}

/// True when `wide_f`'s top reduced node encloses `narrow_f`'s `[ERROR, narrow]` pair at equal
/// cost/dynamic/prefix (`recover_versions_owner::encloses_peer_region`).
fn encloses_peer_region(
    machine: &Machine<'_>,
    wide_f: &Frontier,
    narrow_f: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if wide_f.owner != narrow_f.owner
        || wide_f.head.dynamic != narrow_f.head.dynamic
        || wide_f.effective_cost() != narrow_f.effective_cost()
    {
        return Ok(false);
    }
    let wide_node = machine.arena.stack(wide_f.head.stack);
    let narrow_node = machine.arena.stack(narrow_f.head.stack);
    let Some(narrow_parent) = narrow_node.parent else {
        return Ok(false);
    };
    let region_node = machine.arena.stack(narrow_parent);
    let (wide, narrow, region) = (wide_node.value, narrow_node.value, region_node.value);
    if wide.flags & FLAG_EXTRA != 0
        || narrow.flags & FLAG_EXTRA != 0
        || wide.symbol != narrow.symbol
        || wide.span.1 != narrow.span.1
        || !wide.is_error_node
        || narrow.contained_err
        || narrow.err_cost != 0
        || !region.is_error_node
        || region.flags & FLAG_EXTRA == 0
        || region.symbol != ERROR
        || wide.err_cost == 0
        || wide.err_cost != region.err_cost
        || region.span.0 != wide.span.0
        || region.span.1 != narrow.span.0
        || !stacks_equal(
            machine,
            wide_node.parent,
            region_node.parent,
            wide_f.head.cursor.pos,
            work,
        )?
    {
        return Ok(false);
    }
    let mut cur = wide_f.head.journal;
    for _ in 0..64 {
        let Some(jid) = cur else {
            break;
        };
        work.require(wide_f.head.cursor.pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        if let Step::Return { span, .. } = node.step {
            return Ok(span.0 < span.1 && span.1 <= narrow.span.0);
        }
        cur = node.parent;
    }
    Ok(false)
}

/// True when a shiftless multi-child potential reduction at the paused head collapses `primary`
/// and `peer` to identical reduced stacks despite diverged handles (`recover_versions_owner::same_enclosure`).
pub(in crate::parse::recovery) fn same_enclosure(
    machine: &mut Machine<'_>,
    primary: &Frontier,
    peer: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if !twin_headers_match(primary, peer)
        || matches!(primary.head.phase, HeadPhase::ErrorMode(_))
        || matches!(peer.head.phase, HeadPhase::ErrorMode(_))
    {
        return Ok(false);
    }
    let st = primary.state(machine);
    if machine.state_has_shift(st)? || state_has_any_extra(machine.language(), st) {
        return Ok(false);
    }
    let &[action @ Action::Reduce { child_count, .. }] = machine.potential_reductions(st)? else {
        return Ok(false);
    };
    if child_count < 2 {
        return Ok(false);
    }
    let (Some((_, _, l_slice)), Some((_, _, r_slice))) = (
        machine.reduce_handle_summary(primary.head, child_count)?,
        machine.reduce_handle_summary(peer.head, child_count)?,
    ) else {
        return Ok(false);
    };
    if l_slice == r_slice {
        return Ok(false);
    }
    let (Some(l_red), Some(r_red)) = (
        machine.apply_potential_reduce(primary.head, action)?,
        machine.apply_potential_reduce(peer.head, action)?,
    ) else {
        return Ok(false);
    };
    stacks_equal(
        machine,
        Some(l_red.stack),
        Some(r_red.stack),
        l_red.cursor.pos,
        work,
    )
}

/// Settle an attached equal-cost twin before a frontier pauses at a subsequent failure
/// (`recover_versions_owner::resolve_pausing_twin`).
pub(in crate::parse::recovery) fn resolve_pausing_twin(
    machine: &mut Machine<'_>,
    frontier: &mut Frontier,
    work: Work<'_>,
) -> Result<(), Refusal> {
    if frontier.alt.is_none() || frontier.head.in_extra() {
        return Ok(());
    }
    let (take_twin, drop_twin) = match frontier.alt.as_deref() {
        Some(peer) => {
            let take = prefers_twin_over_primary(machine, frontier, peer, work)?
                || (!frontier.swapped_at_merge && same_enclosure(machine, frontier, peer, work)?);
            let drop = !take
                && peer.owner == frontier.owner
                && prefers_twin_over_primary(machine, peer, frontier, work)?;
            (take, drop)
        }
        None => (false, false),
    };
    if take_twin {
        let look = frontier.head.look;
        let phase = frontier.head.phase;
        if let Some(mut chosen) = frontier.alt.take() {
            chosen.head.look = look;
            chosen.head.phase = phase;
            chosen.alt = None;
            *frontier = *chosen;
        }
    } else if drop_twin {
        frontier.alt = None;
    }
    Ok(())
}

/// Resuming one LR head from two ordinary callers occupies one slot (`recover_versions_owner::push_nominee`).
/// Merges same-head different-owner nominees into `peer.alt` when `separate_owners == true`, and
/// caps `live.len()` at `MAX_VERSIONS + 2` (`VERSION_ROOM`) to prevent unbounded multi-owner blowup.
pub(in crate::parse::recovery) fn push_nominee(
    machine: &Machine<'_>,
    live: &mut Vec<Frontier>,
    first_new: usize,
    cand: Frontier,
    separate_owners: bool,
    work: Work<'_>,
) -> Result<(), Refusal> {
    if separate_owners {
        let pos = cand.head.cursor.pos;
        let cand_state = cand.state(machine);
        let cand_extra = cand.head.in_extra();
        let cand_cost = cand.effective_cost();
        let peers = &mut live[first_new..];
        work.require(pos as usize, peers.len() + 1)?;
        for peer in peers {
            if peer.owner == cand.owner
                || peer.alt.is_some()
                || cand.alt.is_some()
                || peer.in_error()
                || cand.in_error()
                || peer.state(machine) != cand_state
                || peer.head.cursor != cand.head.cursor
                || peer.head.in_extra() != cand_extra
                || peer.effective_cost() != cand_cost
            {
                continue;
            }
            if peer.head.dynamic != cand.head.dynamic {
                let Some((a, b)) = peer.origin.zip(cand.origin) else {
                    continue;
                };
                if !a.live || !b.live || (a.start, a.end) != (b.start, b.end) {
                    continue;
                }
                if has_unpriced_damage_outside(machine, peer.head, cand.head, a.start, a.end, work)?
                {
                    continue;
                }
            }
            peer.alt = Some(Box::new(cand));
            return Ok(());
        }
        if live.len() >= overflow_room() {
            return Ok(());
        }
    }
    live.push(cand);
    Ok(())
}

fn has_unpriced_damage_outside(
    machine: &Machine<'_>,
    left_head: Head,
    right_head: Head,
    origin_start: u32,
    origin_end: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let left = collect_stack_values(machine, left_head, work)?;
    let right = collect_stack_values(machine, right_head, work)?;
    let common = left.iter().zip(&right).take_while(|(a, b)| a == b).count();
    let is_unpriced_outside = |s: &StackValue| {
        s.contained_err
            && s.err_cost == 0
            && (s.span.0 < origin_start || s.span.1 > origin_end)
    };
    let shared_bad = left[..common].iter().any(|s| {
        let recognized_run = s.flags & FLAG_EXTRA != 0
            && s.symbol == ERROR
            && s.visible_weight == 0
            && s.span.1 > s.span.0;
        !recognized_run && is_unpriced_outside(s)
    });
    if shared_bad {
        return Ok(true);
    }
    Ok(left[common..]
        .iter()
        .chain(&right[common..])
        .any(is_unpriced_outside))
}

/// Two repairs of the same head each carry the same two callers. Transpose their
/// `(primary, alt)` pairs by caller so the next reduction can price both repairs
/// without dropping either (`recover_versions_owner::pair_repairs`).
pub(in crate::parse::recovery) fn pair_repairs(
    machine: &Machine<'_>,
    live: &mut [Frontier],
    earlier: usize,
    later: usize,
) -> bool {
    let (before, after) = live.split_at_mut(later);
    let (a, b) = (&mut before[earlier], &mut after[0]);
    let same_head = |l: &Frontier, r: &Frontier| {
        !matches!(l.head.phase, HeadPhase::ErrorMode(_))
            && !matches!(r.head.phase, HeadPhase::ErrorMode(_))
            && l.head.in_extra() == r.head.in_extra()
            && l.head.cursor == r.head.cursor
            && l.state(machine) == r.state(machine)
    };
    let can_merge = |l: &Frontier, r: &Frontier| {
        !matches!(
            l.head.phase,
            HeadPhase::PausedAtError | HeadPhase::Halted | HeadPhase::Finished { .. }
        ) && !matches!(
            r.head.phase,
            HeadPhase::PausedAtError | HeadPhase::Halted | HeadPhase::Finished { .. }
        ) && same_head(l, r)
            && l.effective_cost() == r.effective_cost()
            && l.head.dynamic == r.head.dynamic
    };
    let paused = matches!(a.head.phase, HeadPhase::PausedAtError)
        && matches!(b.head.phase, HeadPhase::PausedAtError)
        && same_head(a, b)
        && a.effective_cost() == b.effective_cost()
        && a.head.look.zip(b.head.look).is_some_and(|(l, r)| {
            l.token == r.token
                && l.after == r.after
                && l.receiver == r.receiver
                && a.state(machine) == l.receiver
        })
        && a.alt.as_deref().is_some_and(|x| same_head(a, x))
        && b.alt.as_deref().is_some_and(|y| same_head(b, y));
    if a.owner != b.owner || a.head.dynamic != b.head.dynamic || !(paused || can_merge(a, b)) {
        return false;
    }
    let (Some(x), Some(y)) = (a.alt.as_deref(), b.alt.as_deref()) else {
        return false;
    };
    if x.owner == a.owner
        || x.owner != y.owner
        || !can_merge(x, y)
        || x.head.dynamic != y.head.dynamic
    {
        return false;
    }
    let Some(x) = a.alt.as_deref_mut() else {
        return false;
    };
    let look = b.head.look;
    let phase = b.head.phase;
    std::mem::swap(x, b);
    std::mem::swap(&mut x.birth, &mut b.birth);
    if paused {
        b.head.look = look;
        b.head.phase = phase;
        b.nodes = 0;
    }
    std::mem::swap(&mut x.alt, &mut b.alt);
    true
}

/// A reduction that lands on the exact `(state, cursor, in_extra, cost, dynamic)` of another
/// active repaired frontier is absorbed there as its twin immediately (`recover_versions::absorb_reduced`).
pub(in crate::parse::recovery) fn absorb_reduced(
    machine: &Machine<'_>,
    live: &mut [Frontier],
    index: usize,
    separate_owners: bool,
) -> Result<bool, Refusal> {
    let me = &live[index];
    if me.cost == 0
        || me.in_error()
        || matches!(me.head.phase, HeadPhase::Halted | HeadPhase::Finished { .. })
    {
        return Ok(false);
    }
    let my_state = me.state(machine);
    let my_cursor = me.head.cursor;
    let my_extra = me.head.in_extra();
    let my_cost = me.cost;
    let my_dyn = me.head.dynamic;
    let my_owner = me.owner;
    let Some(host) = live.iter().enumerate().position(|(k, other)| {
        k != index
            && !other.in_error()
            && !matches!(other.head.phase, HeadPhase::Halted | HeadPhase::Finished { .. })
            && other.alt.is_none()
            && (!separate_owners || other.owner == my_owner)
            && other.state(machine) == my_state
            && other.head.cursor == my_cursor
            && other.head.in_extra() == my_extra
            && other.cost == my_cost
            && other.head.dynamic == my_dyn
    }) else {
        return Ok(false);
    };
    let mut absorbed = live[index].clone();
    absorbed.alt = None;
    live[host].alt = Some(Box::new(absorbed));
    live[index].head.phase = HeadPhase::Halted;
    Ok(true)
}

/// Settle an equal-cost merge when one frontier popped and shifted `token` to close a region
/// while its peer skipped `token` into a separate `ERROR` and both share a clean suffix
/// (`recover_versions_owner.rs:533-658`: `join_predecessor` + `compare_closed_peer_skip`).
pub(in crate::parse::recovery) fn compare_closed_peer_skip(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    left: &Frontier,
    right: &Frontier,
    work: Work<'_>,
) -> Result<Ordering, Refusal> {
    let pref = compare_closed_peer_skip_one(machine, input, left, right, work)?;
    if pref != Ordering::Equal {
        return Ok(pref);
    }
    Ok(compare_closed_peer_skip_one(machine, input, right, left, work)?.reverse())
}

fn compare_closed_peer_skip_one(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    pop_side: &Frontier,
    skip_side: &Frontier,
    work: Work<'_>,
) -> Result<Ordering, Refusal> {
    if pop_side.owner != skip_side.owner
        || pop_side.in_error()
        || skip_side.in_error()
        || pop_side.alt.is_some()
        || skip_side.alt.is_some()
        || pop_side.head.look.is_some()
        || skip_side.head.look.is_some()
        || pop_side.head.in_extra()
        || skip_side.head.in_extra()
    {
        return Ok(Ordering::Equal);
    }
    let pos = pop_side.head.cursor.pos;
    let pop_steps = extract_steps(machine, pop_side.head, work)?;
    let skip_steps = extract_steps(machine, skip_side.head, work)?;
    let [
        Step::Return {
            popped: 1,
            span: pop_span,
            ..
        },
        Step::Shift {
            look: shift_look,
            extra: false,
            ..
        },
        later @ ..,
    ] = pop_steps.as_slice()
    else {
        return Ok(Ordering::Equal);
    };
    let [
        Step::Skip {
            look: skip_look,
            extra: false,
            ..
        },
        Step::Return { popped: 0, .. },
        peer_later @ ..,
    ] = skip_steps.as_slice()
    else {
        return Ok(Ordering::Equal);
    };
    let token = shift_look.token;
    if skip_look.token != token
        || token.start >= token.end
        || skip_look.after.pos != token.end
        || skip_look.after.snapshot != pop_side.head.cursor.snapshot
        || pop_span.1 > token.start
    {
        return Ok(Ordering::Equal);
    }
    if !later
        .iter()
        .chain(peer_later)
        .all(|step| matches!(step, Step::Reduce { .. } | Step::Shift { extra: false, .. }))
    {
        return Ok(Ordering::Equal);
    }
    let left_slots = collect_stack_values(machine, pop_side.head, work)?;
    let right_slots = collect_stack_values(machine, skip_side.head, work)?;
    if left_slots.len().checked_add(1) != Some(right_slots.len()) {
        return Ok(Ordering::Equal);
    }
    let same_slot = |a: &StackValue, b: &StackValue| {
        (
            a.state,
            a.symbol,
            a.span,
            a.flags,
            a.visible_weight,
            a.contained_err,
            a.err_cost,
            a.is_error_node,
        ) == (
            b.state,
            b.symbol,
            b.span,
            b.flags,
            b.visible_weight,
            b.contained_err,
            b.err_cost,
            b.is_error_node,
        )
    };
    let before = left_slots
        .iter()
        .zip(&right_slots)
        .take_while(|(a, b)| same_slot(a, b))
        .count();
    let ([closed, suffix @ ..], [short, dropped, other_suffix @ ..]) =
        (&left_slots[before..], &right_slots[before..])
    else {
        return Ok(Ordering::Equal);
    };
    let suffix_matches = suffix.len() == other_suffix.len()
        && suffix.iter().zip(other_suffix).all(|(a, b)| same_slot(a, b));
    let anchor = short.span.1;
    let same_region = before > 0
        && suffix_matches
        && !suffix.is_empty()
        && closed.flags & FLAG_EXTRA == 0
        && short.flags & FLAG_EXTRA == 0
        && (closed.symbol, closed.state, dropped.state, closed.span.0)
            == (short.symbol, short.state, short.state, short.span.0)
        && pop_span.1 <= anchor
        && anchor <= token.start
        && closed.span.1 == token.end
        && closed.visible_weight == short.visible_weight
        && closed.is_error_node
        && !short.is_error_node
        && short.err_cost == 0
        && dropped.err_cost > 0
        && closed.err_cost == dropped.err_cost
        && dropped.flags & FLAG_EXTRA != 0
        && dropped.symbol == ERROR
        && dropped.span == (token.start, token.end);
    if !same_region {
        return Ok(Ordering::Equal);
    }
    let content = |next: &StackValue| {
        next.flags & FLAG_EXTRA == 0
            && next.span.0 >= token.end
            && next.span.0 < next.span.1
            && !input.separator_span(next.span.0, next.span.1)
    };
    let continued = suffix.iter().any(content);
    let first = suffix.iter().find(|next| next.flags & FLAG_EXTRA == 0);
    let rewound_closer = machine.is_closer_symbol(token.symbol)
        && token.start.checked_add(1) == Some(token.end)
        && anchor <= token.start
        && input.separator_span(anchor, token.start)
        && pop_span.1 == anchor
        && pop_span.0 < pop_span.1
        && pop_span.1 - pop_span.0 == 1;
    let pref = if rewound_closer
        && (first.is_some_and(content)
            || (!continued && input.separator_end(pos) >= input.end_byte()))
    {
        Ordering::Less
    } else if continued {
        Ordering::Greater
    } else {
        Ordering::Equal
    };
    work.require_checkpoint(pos as usize)?;
    Ok(pref)
}

/// True when `left_slice` keeps `[ERROR, extras..., clean]` while `right_slice` folds the
/// same repair into a single `[damaged]` nonterminal (`recover_versions_cohort::completed_operand_return`
/// + `recover_attach::confirms_operand`, e.g. JS `for (var foo = bar in baz)`).
fn padded_operand_shift(
    machine: &Machine<'_>,
    left_slice: &[StackValue],
    right_slice: &[StackValue],
    primary: Head,
    peer: Head,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some(trailing_extras) = left_slice.len().checked_sub(right_slice.len() + 1) else {
        return Ok(false);
    };
    let pos = primary.cursor.pos as usize;
    work.require(pos, left_slice.len())?;
    let shared = left_slice
        .iter()
        .zip(right_slice)
        .take_while(|(a, b)| a == b)
        .count();
    let ([error, after @ ..], [damaged, other_suffix @ ..]) =
        (&left_slice[shared..], &right_slice[shared..])
    else {
        return Ok(false);
    };
    let Some((extras, [clean, suffix @ ..])) = after.split_at_checked(trailing_extras) else {
        return Ok(false);
    };
    let shape_ok = error.flags & FLAG_EXTRA != 0
        && error.symbol == ERROR
        && error.err_cost > 0
        && clean.flags & FLAG_EXTRA == 0
        && !clean.contained_err
        && damaged.flags & FLAG_EXTRA == 0
        && damaged.err_cost == error.err_cost
        && clean.symbol == damaged.symbol
        && clean.state == damaged.state
        && damaged.span.0 == error.span.0
        && clean.span.1 == damaged.span.1
        && extras.iter().all(|s| {
            s.flags & FLAG_EXTRA != 0
                && !s.contained_err
                && s.span.0 < s.span.1
                && s.span.0 >= error.span.1
                && s.span.1 <= clean.span.0
        })
        && suffix == other_suffix;
    if !shape_ok {
        return Ok(false);
    }
    let Some(div) = find_divergent_return_shift(machine, primary, peer, pos, work)? else {
        return Ok(false);
    };
    let Some(tok) = div.shifted else {
        return Ok(false);
    };
    if div.p_has_skip
        || div.ppop != 1 + trailing_extras
        || div.qpop != 0
        || div.pspan.1 >= tok.start
        || tok.start != clean.span.0
        || tok.end >= clean.span.1
    {
        return Ok(false);
    }
    let Some((look, extra)) =
        scan_single_preceding_skip(machine, div.peer_before_return, pos, work)?
    else {
        return Ok(false);
    };
    Ok(!extra
        && look.token == tok
        && look.after.pos == tok.end
        && look.after.snapshot == primary.cursor.snapshot)
}
