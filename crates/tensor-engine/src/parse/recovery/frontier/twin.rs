//! Equal-cost twin arbitration across diverged reductions, enclosure checks,
//! nominee pairing, and closed-peer skip resolution.

use super::NomineePlacement;
use super::dispute::{Dispute, Exchange};
use super::dominance::Frontier;
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR};
use crate::lexer::Token;
use crate::parse::input::Input;
use crate::parse::recovery::dag::budget::overflow_room;
use crate::parse::recovery::machine::{
    Head, HeadPhase, Machine, Operator, RecoveryOutcome, StackId, StackValue, Step,
};
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;
use std::cmp::Ordering;

struct ReduceSide {
    head: Head,
    caller: StackId,
    err: u32,
    slice: Vec<StackValue>,
    keeps_orig: bool,
}

fn resolved_operand(
    machine: &Machine<'_>,
    pair: &Dispute,
    kept: &ReduceSide,
    other: &ReduceSide,
) -> Option<bool> {
    let (common, retained, replaced, suffix) = trim_common_prefix_suffix(&kept.slice, &other.slice);
    if common == 0 {
        return None;
    }
    let outside = if suffix.is_empty()
        && kept.err == 0
        && retained
            .first()
            .is_some_and(|v| machine.is_nonterminal_or_aux(v.symbol))
    {
        Some(&machine.arena.stack(kept.head.stack).value)
    } else if clean_suffix(suffix) {
        None
    } else {
        return None;
    };
    let retain = Exchange::between(retained, replaced, outside)?.retains_original(machine, pair)?;
    (retain || (kept.err == other.err && !suffix.is_empty())).then_some(retain)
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
    let same_caller = left.caller == right.caller && twin_headers_match(frontier, twin);
    if (same_caller || right.err == left.err)
        && let Some(pair) = Dispute::between(machine, left.head, right.head, work)?
    {
        let (kept, other, order) = pair.in_repair_order(left, right);
        if same_caller && let Some(retain) = resolved_operand(machine, &pair, kept, other) {
            return Ok((order == Ordering::Less) == retain);
        }
        if !pair.extended()
            && right.err == left.err
            && (pair.span.1 == pair.skipped.token.start
                || padded_operand_shift(&pair, &other.slice, &kept.slice, other.head, work)?)
        {
            let keep = kept.keeps_orig || slice_prefers_first(machine, &kept.slice, &other.slice);
            let winner = if keep { order } else { order.reverse() };
            return Ok(winner == Ordering::Less);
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
    let preferred = if same_handle {
        Ordering::Equal
    } else {
        history_order(machine, frontier, &twin, pre_work)?.preference()
    };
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
        head: frontier.head,
        caller: left_caller,
        err: left_err,
        slice: left_slice,
        keeps_orig: preferred == Ordering::Greater,
    };
    let right = ReduceSide {
        head: twin.head,
        caller: right_caller,
        err: right_err,
        slice: right_slice,
        keeps_orig: preferred == Ordering::Less,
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
pub(in crate::parse::recovery) fn distinct_shift_callers(
    machine: &Machine<'_>,
    a: Head,
    b: Head,
) -> bool {
    let shift_caller = |head: Head| -> Option<(StateId, Token)> {
        let jid = head.journal?;
        let Step::Shift {
            look, extra: false, ..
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
        && !unit.is_error_node
        && error.err_cost == enclosed.err_cost
}

fn clean_suffix(suffix: &[StackValue]) -> bool {
    suffix
        .iter()
        .any(|v| v.flags & FLAG_EXTRA == 0 && !v.contained_err && v.span.0 < v.span.1)
}

fn keeps_unit(kept: &[StackValue], other: &[StackValue]) -> bool {
    kept.first().is_some_and(|v| !v.contained_err) && unit_error_beats_enclosed(kept, other)
}

fn twin_headers_match(a: &Frontier, b: &Frontier) -> bool {
    !a.head.in_extra()
        && !b.head.in_extra()
        && a.cost == b.cost
        && a.head.dynamic == b.head.dynamic
        && a.head.cursor == b.head.cursor
}

#[derive(Clone, Copy)]
enum HistoryOrder {
    Settled(Ordering),
    Reopenable(Ordering),
}

impl HistoryOrder {
    fn preference(self) -> Ordering {
        match self {
            Self::Settled(order) | Self::Reopenable(order) => order,
        }
    }
}

fn prefix_can_end(machine: &Machine<'_>, mut caller: StackId, pos: u32) -> Result<bool, Refusal> {
    loop {
        machine.work().require(pos as usize, 1)?;
        let node = machine.arena.stack(caller);
        if machine.state_reaches_end(node.value.state) {
            return Ok(true);
        }
        let Some(parent) = node.parent else {
            return Ok(false);
        };
        caller = parent;
    }
}

fn completed_item_order(
    machine: &Machine<'_>,
    primary: Head,
    peer: Head,
) -> Result<Ordering, Refusal> {
    let state = machine.arena.stack(primary.stack).value.state;
    let [action @ Action::Reduce { child_count, .. }] = machine.reductions_before(primary)? else {
        return Ok(Ordering::Equal);
    };
    let at_end = machine.language().table.actions(state, END);
    if *child_count < 2
        || state != machine.arena.stack(peer.stack).value.state
        || (!at_end.is_empty() && at_end != [*action])
    {
        return Ok(Ordering::Equal);
    }
    let (Some((left, left_caller, _)), Some((right, right_caller, _))) = (
        machine.reduce_handle_summary(primary, *child_count)?,
        machine.reduce_handle_summary(peer, *child_count)?,
    ) else {
        return Ok(Ordering::Equal);
    };
    let order = (left == 0).cmp(&(right == 0));
    if order != Ordering::Equal
        && at_end.is_empty()
        && (machine.arena.stack(left_caller).value.state
            != machine.arena.stack(right_caller).value.state
            || prefix_can_end(machine, left_caller, primary.cursor.pos)?
            || prefix_can_end(machine, right_caller, peer.cursor.pos)?)
    {
        return Ok(Ordering::Equal);
    }
    Ok(order)
}

fn history_order(
    machine: &Machine<'_>,
    primary: &Frontier,
    peer: &Frontier,
    work: Work<'_>,
) -> Result<HistoryOrder, Refusal> {
    if !twin_headers_match(primary, peer)
        || matches!(primary.head.phase, HeadPhase::ErrorMode(_))
        || matches!(peer.head.phase, HeadPhase::ErrorMode(_))
    {
        return Ok(HistoryOrder::Settled(Ordering::Equal));
    }
    let paused = primary.owner == peer.owner
        && matches!(primary.head.phase, HeadPhase::PausedAtError)
        && primary
            .head
            .look
            .is_some_and(|l| l.token.start < l.token.end);
    if paused || (primary.owner == peer.owner && rejected_end(primary.head)) {
        let order = completed_item_order(machine, primary.head, peer.head)?;
        if order != Ordering::Equal {
            return Ok(HistoryOrder::Settled(order));
        }
    }
    compare_stacks(machine, primary.head, peer.head, paused, work)
}

fn rejected_end(head: Head) -> bool {
    matches!(head.phase, HeadPhase::PausedAtError)
        && head.look.is_some_and(|look| look.token.symbol == END)
}

fn omit_shared_extras(
    left: &mut Vec<StackValue>,
    right: &mut Vec<StackValue>,
    pos: u32,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let extra = |v: &StackValue| v.flags & FLAG_EXTRA != 0 && !v.contained_err && !v.is_error_node;
    let identity = |v: &StackValue| extra(v).then_some((v.symbol, v.span, v.flags));
    work.require(pos as usize, left.len().saturating_add(right.len()))?;
    if left
        .iter()
        .filter_map(identity)
        .eq(right.iter().filter_map(identity))
    {
        left.retain(|v| !extra(v));
        right.retain(|v| !extra(v));
    }
    Ok(())
}

fn compare_stacks(
    machine: &Machine<'_>,
    primary: Head,
    peer: Head,
    paused: bool,
    work: Work<'_>,
) -> Result<HistoryOrder, Refusal> {
    let mut left = collect_stack_values(machine, primary, work)?;
    let mut right = collect_stack_values(machine, peer, work)?;
    let unfinished = rejected_end(primary)
        && machine.arena.stack(primary.stack).value.state
            == machine.arena.stack(peer.stack).value.state
        && machine.reductions_before(primary)?.is_empty()
        && !prefix_can_end(machine, primary.stack, primary.cursor.pos)?
        && !prefix_can_end(machine, peer.stack, peer.cursor.pos)?;
    if unfinished {
        omit_shared_extras(&mut left, &mut right, primary.cursor.pos, work)?;
    }
    let (common, a, b, suffix) = trim_common_prefix_suffix(&left, &right);
    if !clean_suffix(suffix) {
        return Ok(HistoryOrder::Settled(Ordering::Equal));
    }
    for (kept, other, order) in [(a, b, Ordering::Greater), (b, a, Ordering::Less)] {
        if keeps_unit(kept, other) {
            return Ok(HistoryOrder::Settled(order));
        }
        let Some(exchange) = Exchange::between(kept, other, None) else {
            continue;
        };
        if !exchange.can_rank_exchange(machine, &left[..common], primary, work, unfinished)? {
            continue;
        }
        let equivalent = unfinished && exchange.equivalent_shift(machine);
        let shared = (equivalent || paused || exchange.overlaps())
            && exchange.shared_suffix(machine, suffix)?;
        if equivalent && shared {
            return Ok(HistoryOrder::Settled(order));
        }
        if shared
            && let Some(pair) = Dispute::between(machine, primary, peer, work)?
            && pair.skipped.after.snapshot == primary.cursor.snapshot
            && let Some(retain) = exchange.retains_original(machine, &pair)
        {
            let preference = if retain { order } else { order.reverse() };
            let interrupted = primary.look.is_some_and(|look| look.token.symbol == ERROR)
                && !machine.state_reaches_end(machine.arena.stack(primary.stack).value.state);
            return Ok(if paused && !interrupted {
                HistoryOrder::Reopenable(preference)
            } else {
                HistoryOrder::Settled(preference)
            });
        }
        if exchange.direct(machine) {
            return Ok(HistoryOrder::Settled(order));
        }
    }
    Ok(HistoryOrder::Settled(Ordering::Equal))
}

pub(in crate::parse::recovery) fn same_repair(
    machine: &Machine<'_>,
    prior: Head,
    next: Head,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    Ok(matches!(
        compare_stacks(machine, prior, next, true, work)?,
        HistoryOrder::Reopenable(_)
    ))
}

pub(in crate::parse::recovery) fn prefers_twin_over_primary(
    machine: &Machine<'_>,
    primary: &Frontier,
    peer: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    Ok(history_order(machine, primary, peer, work)?.preference() == Ordering::Less)
}

fn slice_prefers_first(
    machine: &Machine<'_>,
    preferred: &[StackValue],
    other: &[StackValue],
) -> bool {
    let (_, kept, replaced, _) = trim_common_prefix_suffix(preferred, other);
    keeps_unit(kept, replaced)
        || Exchange::between(kept, replaced, None).is_some_and(|e| e.direct(machine))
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
    if machine.summary(st)?.can_shift() {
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
    let Some(peer) = frontier.alt.as_deref() else {
        return Ok(());
    };
    let choice = history_order(machine, frontier, peer, work)?;
    let keep_both = matches!(choice, HistoryOrder::Reopenable(_));
    let take = match choice.preference() {
        Ordering::Greater if peer.owner == frontier.owner => {
            if !keep_both {
                frontier.alt = None;
            }
            return Ok(());
        }
        Ordering::Less => true,
        _ => !frontier.swapped_at_merge && same_enclosure(machine, frontier, peer, work)?,
    };
    if take && let Some(mut chosen) = frontier.alt.take() {
        std::mem::swap(&mut chosen.head.look, &mut frontier.head.look);
        std::mem::swap(&mut chosen.head.phase, &mut frontier.head.phase);
        std::mem::swap(frontier, &mut *chosen);
        if keep_both {
            chosen.alt = frontier.alt.take();
            frontier.alt = Some(chosen);
        } else {
            frontier.alt = None;
        }
    }
    Ok(())
}

pub(in crate::parse::recovery) fn push_nominee(
    machine: &Machine<'_>,
    live: &mut Vec<Frontier>,
    first_new: usize,
    cand: Frontier,
    separate_owners: bool,
    work: Work<'_>,
) -> Result<NomineePlacement, Refusal> {
    if separate_owners {
        let pos = cand.head.cursor.pos;
        let cand_state = cand.state(machine);
        let cand_extra = cand.head.in_extra();
        let cand_cost = cand.effective_cost();
        let peers = &mut live[first_new..];
        work.require(pos as usize, peers.len() + 1)?;
        for (offset, peer) in peers.iter_mut().enumerate() {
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
            return Ok(NomineePlacement::Packed(first_new + offset));
        }
        if live.len() >= overflow_room() {
            return Ok(NomineePlacement::AtCapacity);
        }
    }
    let index = live.len();
    live.push(cand);
    Ok(NomineePlacement::Added(index))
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
        s.contained_err && s.err_cost == 0 && (s.span.0 < origin_start || s.span.1 > origin_end)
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
        || matches!(
            me.head.phase,
            HeadPhase::Halted | HeadPhase::Finished { .. }
        )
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
            && !matches!(
                other.head.phase,
                HeadPhase::Halted | HeadPhase::Finished { .. }
            )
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
    if left.owner != right.owner
        || !twin_headers_match(left, right)
        || [left, right]
            .iter()
            .any(|side| side.in_error() || side.alt.is_some() || side.head.look.is_some())
    {
        return Ok(Ordering::Equal);
    }
    let Some(pair) = Dispute::between(machine, left.head, right.head, work)? else {
        return Ok(Ordering::Equal);
    };
    let (skip_side, pop_side, retain) = pair.in_repair_order(left, right);
    let pos = pop_side.head.cursor.pos;
    let pop_span = pair.span;
    let token = pair.skipped.token;
    if !pair.isolated
        || pair.popped != 1
        || pair.skipped.after.pos != token.end
        || pair.skipped.after.snapshot != pop_side.head.cursor.snapshot
    {
        return Ok(Ordering::Equal);
    }
    let left_slots = collect_stack_values(machine, pop_side.head, work)?;
    let right_slots = collect_stack_values(machine, skip_side.head, work)?;
    let (before, enclosed, retained, suffix) = trim_common_prefix_suffix(&left_slots, &right_slots);
    let ([closed], [short, dropped]) = (enclosed, retained) else {
        return Ok(Ordering::Equal);
    };
    let anchor = short.span.1;
    if before == 0
        || suffix.is_empty()
        || !unit_error_beats_enclosed(retained, enclosed)
        || closed.visible_weight != short.visible_weight
        || pop_span.1 > anchor
        || dropped.span != (token.start, token.end)
    {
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
    let retained_close = first.is_some_and(|slot| {
        content(slot) && (rewound_closer || !input.can_restart_as_visible(slot.state, token))
    });
    let pref = if retained_close
        || (rewound_closer && !continued && input.separator_end(pos) >= input.end_byte())
    {
        retain
    } else if continued {
        retain.reverse()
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
    pair: &Dispute,
    left_slice: &[StackValue],
    right_slice: &[StackValue],
    primary: Head,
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
    let tok = pair.skipped.token;
    Ok(pair.popped == 1 + trailing_extras
        && pair.span.1 < tok.start
        && tok.start == clean.span.0
        && tok.end < clean.span.1
        && pair.skipped.after.pos == tok.end
        && pair.skipped.after.snapshot == primary.cursor.snapshot)
}
