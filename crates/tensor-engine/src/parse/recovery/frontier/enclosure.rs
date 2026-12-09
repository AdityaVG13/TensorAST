//! Unfinished EOF twin arbitration, recovered-duplicate rewind detection, and
//! deferred `InsertMissing` return forking. Imports only `super::dominance`.

use super::dominance::{Frontier, PastTag};
use crate::control::{Refusal, Work};
use crate::language::END;
use crate::parse::actions::{action as table_action, hidden_end_reduction};
use crate::parse::deferred::{ProbeCursor, plan as deferred_plan};
use crate::parse::input::Input;
use crate::parse::recovery::dag::budget::overflow_room;
use crate::parse::recovery::machine::{
    Head, HeadPhase, Machine, ObsOrigin, Observation, RecoveryOutcome, StackId, Step,
};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

fn unfinished_twin_compatible(primary: &Frontier, twin: &Frontier, same_owner: bool) -> bool {
    primary.head.dynamic == twin.head.dynamic && (!same_owner || primary.owner == twin.owner)
}

/// Prefer the un-coalesced twin when both histories sit at the physical end of input and
/// neither can complete without another repair (`recover_versions_boundary::prefer_unfinished_twin`).
pub(in crate::parse::recovery) fn prefer_unfinished_twin(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    frontier: &mut Frontier,
    look: Observation,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some(alt) = frontier.alt.as_deref() else {
        return Ok(false);
    };
    let unequal = frontier.effective_cost() != alt.effective_cost();
    if (frontier.head.cursor.pos < input.end_byte() && look.after.pos < input.end_byte())
        || !unfinished_twin_compatible(frontier, alt, look.token.start != look.token.end)
        || (!unequal && alt.birth < frontier.birth)
        || (look.token.start != look.token.end && unequal)
    {
        return Ok(false);
    }
    if unfinished_end(machine, input, frontier, unequal, work)? != Some(true)
        || unfinished_end(machine, input, alt, unequal, work)? != Some(true)
    {
        return Ok(false);
    }
    if let Some(twin) = frontier.alt.take() {
        *frontier = *twin;
        return Ok(true);
    }
    Ok(false)
}

/// At observed end with no admitted one-terminal completion, prefer an unfinished
/// equal-cost/dynamic twin whose damage starts later (`recover_versions_boundary::prefer_unfinished_twin`).
pub(in crate::parse::recovery) fn prefer_unfinished_eof_twin(
    paused: &Frontier,
    saved_twin: Option<&Frontier>,
    twin_pasts_start: Option<usize>,
    target: &mut Frontier,
    pasts: &mut [Head],
    past_tags: &mut [PastTag],
) {
    let Some(twin) = saved_twin else { return };
    if twin.cost != paused.cost
        || !unfinished_twin_compatible(paused, twin, true)
        || twin.error_start <= paused.error_start
    {
        return;
    }
    let mut twin_head = twin.head;
    twin_head.look = paused.head.look;
    target.head = twin_head;
    target.error_start = twin.error_start;
    if let Some(split) = twin_pasts_start
        && split < pasts.len()
    {
        pasts.rotate_left(split);
        past_tags.rotate_left(split);
    }
}

fn required_unit_start(
    machine: &Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<Option<u32>, Refusal> {
    let mut final_token = head
        .look
        .filter(|l| l.token.end > l.token.start)
        .map(|l| l.token);
    if final_token.is_none() {
        let mut jcur = head.journal;
        while let Some(jid) = jcur {
            work.require(head.cursor.pos as usize, 1)?;
            let node = machine.arena.journal(jid);
            if let Step::Shift { look, .. } = node.step
                && look.token.end > look.token.start
            {
                final_token = Some(look.token);
                break;
            }
            jcur = node.parent;
        }
    }
    Ok(final_token
        .filter(|t| machine.language().is_visible(t.symbol))
        .map(|t| t.start))
}

fn observe_at_end(
    input: &mut Input<'_, '_, '_>,
    state: StateId,
    cursor: ProbeCursor,
    held: Option<Observation>,
    work: Work<'_>,
) -> Result<Option<Observation>, Refusal> {
    if let Some(l) = held {
        return Ok(Some(l));
    }
    let Some(next) = input.recovery_token(state, cursor) else {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    };
    work.require_checkpoint(cursor.pos as usize)?;
    Ok(Some(Observation {
        token: next.token,
        after: next.after,
        receiver: state,
        origin: PublicState::INVALID,
        provenance: ObsOrigin::ErrorLexer,
        keyword_fallback: None,
    }))
}

fn end_insertion_accepts(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    head: Head,
    look: Observation,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let state = machine.arena.stack(head.stack).value.state;
    let syms: Vec<_> = language
        .table
        .action_cells(state)
        .filter_map(|(s, _)| (s != END && s != crate::language::ERROR).then_some(s))
        .collect();
    let mut probe_base = head;
    probe_base.look = Some(look);
    for sym in syms {
        work.require(head.cursor.pos as usize, 1)?;
        let Some(mut cur) = machine.try_insert_head_at_end(input, work, probe_base, sym)? else {
            continue;
        };
        cur.look = Some(look);
        for _ in 0..64 {
            work.require(cur.cursor.pos as usize, 1)?;
            let st = machine.arena.stack(cur.stack).value.state;
            match table_action(language, st, END) {
                Some(Action::Accept) => return Ok(true),
                Some(act @ Action::Reduce { .. }) => {
                    let Some(next) = machine.apply_potential_reduce(cur, act)? else {
                        break;
                    };
                    cur = next;
                }
                _ => break,
            }
        }
    }
    Ok(false)
}

fn unfinished_end(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    frontier: &Frontier,
    require_unit: bool,
    work: Work<'_>,
) -> Result<Option<bool>, Refusal> {
    if frontier.head.in_extra() || frontier.in_error() {
        return Ok(None);
    }
    let language = machine.language();
    let mut head = frontier.head;
    head.phase = HeadPhase::Normal;
    let mut held = head.look;
    let unit_start = if require_unit {
        let Some(start) = required_unit_start(machine, head, work)? else {
            return Ok(None);
        };
        Some(start)
    } else {
        None
    };
    let mut shifted_final = head.cursor.pos >= input.end_byte();
    let mut completed_unit = false;
    for _ in 0..64 {
        work.require(head.cursor.pos as usize, 1)?;
        let state = machine.arena.stack(head.stack).value.state;
        let Some(look) = observe_at_end(input, state, head.cursor, held, work)? else {
            return Ok(None);
        };
        if look.after.pos < input.end_byte() {
            return Ok(None);
        }
        let mut action = table_action(language, state, look.token.symbol);
        if action.is_none() {
            if look.token.start != look.token.end
                || !language.table.actions(state, look.token.symbol).is_empty()
            {
                return Ok(None);
            }
            action = hidden_end_reduction(language, state, head.cursor.pos, input.control());
            work.require_checkpoint(head.cursor.pos as usize)?;
        }
        match action {
            None => {
                if look.token.symbol == END
                    && end_insertion_accepts(machine, input, work, head, look)?
                {
                    return Ok(Some(false));
                }
                return Ok(Some(!require_unit || completed_unit));
            }
            Some(Action::Accept) => return Ok(Some(false)),
            Some(act @ Action::Reduce { child_count, .. }) => {
                let Some(next) = machine.apply_potential_reduce(head, act)? else {
                    return Ok(None);
                };
                head = next;
                let top = machine.arena.stack(head.stack).value;
                if require_unit
                    && language.is_visible(top.symbol)
                    && unit_start.is_some_and(|start| top.span.0 < start)
                {
                    return Ok(None);
                }
                completed_unit |=
                    shifted_final && child_count > 0 && language.is_visible(top.symbol);
                held = Some(look);
            }
            Some(Action::Shift {
                state: target,
                extra: false,
            }) if look.token.symbol != END => {
                head.look = Some(look);
                let RecoveryOutcome::Continue(next) =
                    machine.apply_known_shift(head, target, false)?
                else {
                    return Ok(None);
                };
                head = next;
                shifted_final |= head.cursor.pos >= input.end_byte();
                held = None;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Keep a return that shifted the replacement of a reduced token and its skip peer in the
/// same round so both reach the merge before reducing (`recover_versions_replay::meets_recovered_duplicate`).
pub(in crate::parse::recovery) fn meets_recovered_duplicate(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    source: &[u8],
    live: &[Frontier],
    index: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let current = &live[index];
    let peers = &live[index + 1..];
    if peers.is_empty()
        || current.cost == 0
        || current.in_error()
        || current.head.in_extra()
    {
        return Ok(false);
    }
    work.require(current.head.cursor.pos as usize, peers.len())?;
    for peer in peers {
        if peer.in_error()
            || matches!(peer.head.phase, HeadPhase::Halted | HeadPhase::Finished { .. })
            || peer.head.in_extra()
            || peer.owner != current.owner
            || peer.head.cursor != current.head.cursor
            || peer.cost != current.cost
            || peer.head.dynamic != current.head.dynamic
        {
            continue;
        }
        if rewinds_reduced_token(machine, input, source, current, peer, work)?
            || rewinds_reduced_token(machine, input, source, peer, current, work)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn bounded_journal_steps(
    machine: &Machine<'_>,
    head: Head,
    pos: usize,
    work: Work<'_>,
) -> Result<Option<Vec<Step>>, Refusal> {
    let mut out = Vec::new();
    let mut next = head.journal;
    while let Some(id) = next {
        if out.len() >= 128 {
            return Ok(None);
        }
        work.require(pos, 1)?;
        let node = machine.arena.journal(id);
        out.push(node.step);
        next = node.parent;
    }
    out.reverse();
    Ok(Some(out))
}

fn has_open_paired_group(
    machine: &Machine<'_>,
    stack: StackId,
    pos: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut scan = Some(stack);
    while let Some(id) = scan {
        work.require(pos, 1)?;
        let node = machine.arena.stack(id);
        let v = node.value;
        if v.flags & FLAG_EXTRA == 0 && v.span.0 < v.span.1 {
            if machine.is_closer_symbol(v.symbol) {
                return Ok(false);
            }
            if machine.is_paired_opener(v.symbol) {
                return Ok(true);
            }
        }
        scan = node.parent;
    }
    Ok(false)
}

fn rewinds_reduced_token(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    source: &[u8],
    rewound: &Frontier,
    skipped: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if rewound.pops == 0 || rewound.pops > 2 || skipped.pops != 0 {
        return Ok(false);
    }
    let cursor = rewound.head.cursor;
    let (Some(rewound_steps), Some(skipped_steps)) = (
        bounded_journal_steps(machine, rewound.head, cursor.pos as usize, work)?,
        bounded_journal_steps(machine, skipped.head, cursor.pos as usize, work)?,
    ) else {
        return Ok(false);
    };
    let Some(pop_at) = rewound_steps
        .iter()
        .position(|s| matches!(s, Step::Return { .. }))
    else {
        return Ok(false);
    };
    if pop_at > 0 && matches!(rewound_steps[pop_at - 1], Step::Skip { .. }) {
        return Ok(false);
    }
    let [
        Step::Return {
            popped: pop_cnt,
            span: pop_span,
            ..
        },
        Step::Shift {
            look: shift_look,
            extra: false,
            ..
        },
        ..,
    ] = rewound_steps[pop_at..]
    else {
        return Ok(false);
    };
    if pop_cnt == 0 || pop_span.0 >= pop_span.1 || pop_span.1 > shift_look.token.start {
        return Ok(false);
    }
    let Some(skip_at) = skipped_steps
        .iter()
        .position(|s| matches!(s, Step::Return { .. }))
    else {
        return Ok(false);
    };
    if skip_at < 2 {
        return Ok(false);
    }
    let (
        Step::Reduce {
            action:
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            ..
        },
        Step::Skip {
            look: skip_look,
            extra: false,
            ..
        },
        Step::Return {
            popped: 0,
            span: skip_span,
            ..
        },
    ) = (
        skipped_steps[skip_at - 2],
        skipped_steps[skip_at - 1],
        skipped_steps[skip_at],
    )
    else {
        return Ok(false);
    };
    if skip_look.token != shift_look.token
        || skip_span != (shift_look.token.start, shift_look.token.end)
        || skip_look.after.pos != shift_look.token.end
        || skip_look.after.snapshot != cursor.snapshot
    {
        return Ok(false);
    }
    let Some(rule) = machine.language().productions.get(production as usize) else {
        return Ok(false);
    };
    if rule.rhs.as_ref() != [shift_look.token.symbol] || !rule.plain_step(0) {
        return Ok(false);
    }
    let (Some(old), Some(replacement)) = (
        source.get(pop_span.0 as usize..pop_span.1 as usize),
        source.get(shift_look.token.start as usize..shift_look.token.end as usize),
    ) else {
        return Ok(false);
    };
    if old.len() != replacement.len() {
        return Ok(false);
    }
    work.require(cursor.pos as usize, old.len())?;
    if old != replacement {
        return Ok(false);
    }
    if input.local_bracket_frame(cursor) {
        return Ok(true);
    }
    work.require_checkpoint(cursor.pos as usize)?;
    // Walk `skipped`'s stack for an unmatched paired opener (`recover_versions_replay::has_open_group`).
    has_open_paired_group(machine, skipped.head.stack, cursor.pos as usize, work)
}

#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct MissingForkTarget {
    pub raw_inserted: Head,
    pub failed_cursor: ProbeCursor,
    pub look: Observation,
}

/// When a mid-stream `MISSING` insertion shifts directly into a `Deferred` conflict cell
/// containing a `Shift` arm alongside `Reduce` arms, spawn a copy for each `Reduce` arm
/// that reaches a non-extra `Shift` on `look` (`recover_versions_cohort::fork_missing_returns`).
pub(in crate::parse::recovery) fn fork_missing_returns(
    machine: &mut Machine<'_>,
    live: &mut Vec<Frontier>,
    primary: &Frontier,
    target: MissingForkTarget,
    work: Work<'_>,
    alloc_birth: &mut impl FnMut() -> u32,
) -> Result<(), Refusal> {
    if target.raw_inserted.cursor.snapshot != target.failed_cursor.snapshot
        || target.look.token.end <= target.look.token.start
    {
        return Ok(());
    }
    let raw_target = machine.arena.stack(target.raw_inserted.stack).value.state;
    if machine.arena.stack(primary.head.stack).value.state != raw_target {
        return Ok(());
    }
    let language = machine.language();
    let Some(Action::Deferred { decision }) =
        table_action(language, raw_target, target.look.token.symbol)
    else {
        return Ok(());
    };
    let pos = primary.head.cursor.pos;
    let Some(plan) = deferred_plan(&language.deferred.plans, decision, work.control(), pos) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(());
    };
    work.require(pos as usize, plan.actions.len())?;
    if !plan
        .actions
        .iter()
        .any(|a| matches!(a, Action::Shift { extra: false, .. }))
    {
        return Ok(());
    }
    let actions: Vec<Action> = plan.actions.to_vec();
    for action in actions {
        work.require(pos as usize, 1)?;
        if live.len() >= overflow_room() {
            break;
        }
        if !matches!(action, Action::Reduce { .. }) {
            continue;
        }
        if let Some(mut reduced) = machine.apply_potential_reduce(primary.head, action)? {
            let st = machine.arena.stack(reduced.stack).value.state;
            if matches!(
                table_action(language, st, target.look.token.symbol),
                Some(Action::Shift { extra: false, .. })
            ) {
                reduced.look = None;
                let mut peer = primary.clone();
                peer.head = reduced;
                peer.nodes = peer.nodes.saturating_add(1);
                peer.alt = None;
                peer.birth = alloc_birth();
                live.push(peer);
            }
        }
    }
    Ok(())
}
