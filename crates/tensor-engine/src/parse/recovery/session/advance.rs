//! Normal and extra-frame frontier stepping within a recovery round.
//!
//! Layer 2 inside `session/` (depends on `context` and `pressure`).
//! Handles lookahead preparation, deferred cohort resolution, eager/contextual/EOF
//! pre-operator reductions, twin reduction arbitration, extra-frame entry/exit
//! propagation onto saved pasts, and lockstep shift advancement.

use super::super::eof::{eof_terminator_completion, record_finished};
use super::super::facts::contextual_end_unit;
use super::super::frontier::{
    Frontier, absorb_reduced, arbitrate_twin_on_reduce, meets_recovered_duplicate,
    prefer_unfinished_twin, resolve_pausing_twin, restore_error_frame, step_twin_non_reduce,
};
use super::super::machine::{
    Extra, Finish, Head, HeadPhase, Machine, Observation, Operator, RecoveryOutcome, StackValue,
    Step,
};
use super::super::nominate::resolve_cohort_action;
use super::context::{MAX_NORMAL_STALLS, RoundState, SessionEnv, is_settled_phase};
use crate::control::{Phase, Refusal, Work};
use crate::language::SymbolId;
use crate::parse::deferred::{ClosedPrefix, ProbeCursor};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

enum LookPrep {
    Ready(Observation),
    RetryWithTwin,
    Stop,
}

enum PreReduceOutcome {
    NotApplied(Option<(ProbeCursor, StateId, SymbolId)>),
    ContinueLoop,
    StopFalse,
}

/// Loop-local state carried across steps of a single `advance_normal` invocation.
struct NormalPassCtx {
    index: usize,
    refreshed_origin: Option<PublicState>,
    previous_look: Option<Observation>,
    made_progress: bool,
    splits: Vec<Frontier>,
}

struct NormalOutcomeStep {
    op: Operator,
    outcome: RecoveryOutcome,
    look: Observation,
    look_visible: bool,
    refresh: bool,
    leave_info: Option<(u32, u32)>,
    contextual_end: Option<(ProbeCursor, StateId, SymbolId)>,
}

fn retained_run(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    finished: &(Frontier, bool),
) -> Result<Option<Observation>, Refusal> {
    let head = frontier.head;
    let (peer, halted) = finished;
    if *halted
        || env.machine.language().scanner.is_empty()
        || frontier.owner != peer.owner
        || head.in_extra()
        || head.look.is_some()
        || frontier.alt.is_some()
        || !matches!(head.phase, HeadPhase::Normal)
    {
        return Ok(None);
    }
    let Some(last) = head.journal else {
        return Ok(None);
    };
    let machine = &*env.machine;
    let top = machine.arena.stack(head.stack);
    let marker = machine.arena.journal(last);
    let Step::Return {
        popped: 0,
        keep,
        span,
        caller_state,
        ..
    } = marker.step
    else {
        return Ok(None);
    };
    if !top.value.is_error_node
        || top.value.state != caller_state
        || top.height > keep
        || top.value.err_cost == 0
        || top.value.span != span
        || head.cursor.pos != span.1
    {
        return Ok(None);
    }
    let Some(skip) = marker.parent else {
        return Ok(None);
    };
    let Step::Skip {
        look: skipped,
        extra: false,
        ..
    } = machine.arena.journal(skip).step
    else {
        return Ok(None);
    };
    if skipped.after != head.cursor
        || skipped.token.end != head.cursor.pos
        || skipped.token.start <= span.0
    {
        return Ok(None);
    }
    let mut journal = peer.head.journal;
    let mut direct = None;
    for _ in 0..super::super::facts::MAX_STEP_LOOP {
        let Some(id) = journal else { break };
        env.work.require(head.cursor.pos as usize, 1)?;
        let entry = machine.arena.journal(id);
        journal = entry.parent;
        match entry.step {
            Step::Shift {
                look, extra: false, ..
            } if look.token == skipped.token && look.after == skipped.after => {
                if let Some(direct) = direct {
                    let run = env.input.completed_peer_run(
                        caller_state,
                        top.value.public,
                        head.cursor,
                        direct,
                    );
                    env.work.require_checkpoint(head.cursor.pos as usize)?;
                    return Ok(run);
                }
                break;
            }
            Step::Shift {
                look, extra: false, ..
            } if look.token.start >= span.1 => direct = Some(look),
            Step::Shift { extra: true, .. } | Step::Reduce { .. } => direct = None,
            _ => break,
        }
    }
    Ok(None)
}

pub(super) fn advance_normal(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    last: &mut u32,
) -> Result<(bool, Vec<Frontier>), Refusal> {
    if let Some(finished) = &state.finished
        && let Some(run) = retained_run(env, &state.live[index], finished)?
    {
        state.live[index].head.look = Some(run);
    }
    if let Some(expected) = super::pressure::crowded_returns(env, state, index, *last)? {
        let mut replay = RoundState {
            live: state.live[index..].to_vec(),
            finished: None,
            session_closed: None,
            eof_reach: None,
            cohort: Vec::new(),
            eof_display: Vec::new(),
        };
        let mut horizon = *last;
        for (i, missed) in expected.into_iter().enumerate() {
            let (stopped, splits) = advance_one(env, &mut replay, i, &mut horizon, true)?;
            let actual = replay.live[i].head;
            if stopped
                || !splits.is_empty()
                || actual.phase != HeadPhase::PausedAtError
                || actual.cursor != missed.cursor
                || actual.look != missed.look
                || actual.dynamic != missed.dynamic
                || env.machine.arena.stack(actual.stack).value
                    != env.machine.arena.stack(missed.stack).value
            {
                return advance_one(env, state, index, last, false);
            }
        }
        state.live[index..].swap_with_slice(&mut replay.live);
        return Ok((false, Vec::new()));
    }
    advance_one(env, state, index, last, false)
}

fn advance_one(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    last: &mut u32,
    primary_only: bool,
) -> Result<(bool, Vec<Frontier>), Refusal> {
    let mut pass = NormalPassCtx {
        index,
        refreshed_origin: None,
        previous_look: None,
        made_progress: false,
        splits: Vec::new(),
    };
    for _ in 0..super::super::facts::MAX_STEP_LOOP {
        env.work
            .require(state.live[index].head.cursor.pos as usize, 1)?;
        let had_pending = state.live[index].head.look.is_some();
        let look = match prepare_normal_look(env, &mut state.live[index], had_pending, &mut pass)? {
            LookPrep::Ready(look) => look,
            LookPrep::RetryWithTwin => continue,
            LookPrep::Stop => return Ok((false, pass.splits)),
        };
        let state_id = state.live[index].state(env.machine);
        let action = resolve_normal_action(env, state, index, look, state_id, primary_only)?;
        env.work
            .require_checkpoint(state.live[index].head.cursor.pos as usize)?;
        let contextual_end =
            match try_pre_operator_reductions(env, state, &mut pass, state_id, look, action)? {
                PreReduceOutcome::NotApplied(ctx) => ctx,
                PreReduceOutcome::ContinueLoop => continue,
                PreReduceOutcome::StopFalse => return Ok((false, pass.splits)),
            };
        let Some(op) = action_to_operator(action, state_id, state.live[index].head.in_extra())
        else {
            state.live[index].head.phase = HeadPhase::Halted;
            return Ok((false, pass.splits));
        };
        env.machine.set_contested(state.live.len() > 1);
        if let Operator::Reduce(reduce_action) = op
            && state.live[index].alt.is_some()
        {
            match arbitrate_normal_twin_reduce(env, state, &mut pass, reduce_action, look)? {
                Some(true) => continue,
                Some(false) => return Ok((false, pass.splits)),
                None => {}
            }
        }
        let look_visible = env.machine.is_visible_symbol(look.token.symbol);
        let known_shift = match action {
            Some(Action::Shift {
                state: target,
                extra,
            }) if !extra || target == state_id => Some((target, extra)),
            _ => None,
        };
        if matches!(op, Operator::Shift | Operator::Extra(_)) && state.live[index].alt.is_some() {
            step_twin_non_reduce(
                env.machine,
                env.input,
                &mut state.live[index],
                op,
                known_shift,
                look_visible,
            )?;
        }
        let refresh = should_refresh_after_eager_reduce(
            env,
            &state.live,
            index,
            op,
            had_pending,
            state_id,
        )?;
        let leave_info = if matches!(op, Operator::Extra(Extra::Leave)) {
            env.machine.extra_leave_info(state.live[index].head)?
        } else {
            None
        };
        let outcome = match (op, known_shift) {
            (Operator::Shift, Some((target, extra))) => {
                env.machine
                    .apply_known_shift(state.live[index].head, target, extra)?
            }
            _ => env.machine.apply(env.input, state.live[index].head, op)?,
        };
        let step = NormalOutcomeStep {
            op,
            outcome,
            look,
            look_visible,
            refresh,
            leave_info,
            contextual_end,
        };
        if let Some(stop) = apply_normal_outcome(env, state, &mut pass, step, last)? {
            return Ok((stop, pass.splits));
        }
    }
    if !pass.made_progress {
        state.live[index].head.phase = HeadPhase::Halted;
    }
    Ok((false, pass.splits))
}

fn pause_frontier_at_error(
    machine: &mut Machine<'_>,
    frontier: &mut Frontier,
    work: Work<'_>,
) -> Result<(), Refusal> {
    frontier.head.phase = HeadPhase::PausedAtError;
    resolve_pausing_twin(machine, frontier, work)?;
    frontier.normal_path = crate::parse::deferred::normal::Path::default();
    frontier.nodes = 0;
    Ok(())
}

fn prepare_normal_look(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &mut Frontier,
    had_pending: bool,
    pass: &mut NormalPassCtx,
) -> Result<LookPrep, Refusal> {
    if !had_pending {
        match env.machine.observe_with_origin(
            env.input,
            frontier.head,
            pass.refreshed_origin.take(),
        )? {
            RecoveryOutcome::Continue(mut next) => {
                if let Some(mut obs) = next.look {
                    if let Some(prev) = pass.previous_look.take()
                        && (obs.token, obs.after) == (prev.token, prev.after)
                    {
                        obs.origin = prev.origin;
                    }
                    next.look = Some(obs);
                } else {
                    pass.previous_look = None;
                }
                frontier.head = next;
            }
            _ => {
                frontier.head.phase = HeadPhase::Halted;
                return Ok(LookPrep::Stop);
            }
        }
        if matches!(frontier.head.phase, HeadPhase::PausedAtError) {
            pause_frontier_at_error(env.machine, frontier, env.work)?;
            return Ok(LookPrep::Stop);
        }
    }
    let Some(look) = frontier.head.look else {
        frontier.head.phase = HeadPhase::Halted;
        return Ok(LookPrep::Stop);
    };
    if prefer_unfinished_twin(env.machine, env.input, frontier, look, env.work)? {
        return Ok(LookPrep::RetryWithTwin);
    }
    Ok(LookPrep::Ready(look))
}

fn resolve_normal_action(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    look: Observation,
    state_id: StateId,
    primary_only: bool,
) -> Result<Option<Action>, Refusal> {
    let top_public = env
        .machine
        .arena
        .stack(state.live[index].head.stack)
        .value
        .public;
    let raw_table_action =
        env.input
            .action_for(state_id, top_public, look.token, Some(look.after));
    env.work
        .require_checkpoint(state.live[index].head.cursor.pos as usize)?;
    if let Some(Action::Deferred { decision }) = raw_table_action {
        if state.live[index].alt.is_some()
            && let Some(cached) = env
                .machine
                .cached_deferred(state.live[index].head, look.token.symbol)
        {
            return Ok(cached);
        }
        let decided = if primary_only {
            let Some((primary, _)) = super::pressure::ordered_fork(
                env.machine,
                decision,
                state.live[index].head.cursor.pos,
                env.work,
            )?
            else {
                return Ok(raw_table_action);
            };
            Some(Some(primary))
        } else {
            resolve_cohort_action(
                env.machine,
                env.input,
                &state.live,
                &state.cohort,
                index,
                look,
                decision,
                env.config.separate_owners,
                env.work,
            )?
        };
        if let Some(decided) = decided {
            if state.live[index].alt.is_none() {
                state.live[index].normal_path = crate::parse::deferred::normal::Path::default();
            }
            env.machine
                .cache_deferred(state.live[index].head, look.token.symbol, decided);
            return Ok(decided);
        }
    } else if let Some(
        act @ (Action::Shift { .. }
        | Action::Accept
        | Action::Reduce {
            child_count: 0 | 2..,
            ..
        }),
    ) = raw_table_action
    {
        return Ok(Some(act));
    }
    let mut path = std::mem::take(&mut state.live[index].normal_path);
    let act = env.machine.resolved_action_with_path(
        env.input,
        state.live[index].head,
        state.live[index].alt.is_none().then_some(&mut path),
    )?;
    state.live[index].normal_path = path;
    Ok(act)
}

fn commit_potential_reduce(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &mut [Frontier],
    pass: &mut NormalPassCtx,
    prod: Action,
    look: Observation,
    contextual_end: Option<(ProbeCursor, StateId, SymbolId)>,
) -> Result<Option<PreReduceOutcome>, Refusal> {
    let index = pass.index;
    let Some(reduced) = env.machine.apply_potential_reduce(live[index].head, prod)? else {
        return Ok(None);
    };
    live[index].nodes = live[index]
        .nodes
        .saturating_add(env.machine.visible_nodes_for(prod));
    live[index].head = reduced;
    if let Some(ctx) = contextual_end {
        live[index].contextual_end = Some(ctx);
    }
    if live[index].head.look.is_none() {
        pass.previous_look = Some(look);
    }
    if absorb_reduced(env.machine, live, index, env.config.separate_owners)? {
        Ok(Some(PreReduceOutcome::StopFalse))
    } else {
        Ok(Some(PreReduceOutcome::ContinueLoop))
    }
}

fn top_contextual_pair(machine: &Machine<'_>, head: Head) -> Option<(StackValue, StackValue)> {
    let top = machine.arena.stack(head.stack);
    if top.value.flags & FLAG_EXTRA == 0
        && top.value.span.0 < top.value.span.1
        && top.value.span.1 == head.cursor.pos
        && let Some(parent_id) = top.parent
    {
        let parent = machine.arena.stack(parent_id);
        (parent.value.flags & FLAG_EXTRA == 0).then_some((parent.value, top.value))
    } else {
        None
    }
}

fn try_pre_operator_reductions(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &mut NormalPassCtx,
    state_id: StateId,
    look: Observation,
    action: Option<Action>,
) -> Result<PreReduceOutcome, Refusal> {
    let index = pass.index;
    let pos = state.live[index].head.cursor.pos;
    let mut contextual_end = None;
    for phase in 0..3u8 {
        let (prod, ctx_end) = match phase {
            0 => match action {
                Some(selected) => match eof_terminator_completion(
                    env.machine,
                    env.input,
                    &state.live[index],
                    look,
                    selected,
                    env.work,
                )? {
                    Some(completion) => (completion, None),
                    None => break,
                },
                None => continue,
            },
            1 if action.is_none() && (look.at_end() || pos >= env.input.end_byte()) => {
                let Some(hidden) = crate::parse::actions::hidden_end_reduction(
                    env.machine.language(),
                    state_id,
                    pos,
                    env.input.control(),
                ) else {
                    continue;
                };
                env.work.require_checkpoint(pos as usize)?;
                (hidden, None)
            }
            2 if action.is_none() && look.at_end() => {
                let Some((below, leaf)) = top_contextual_pair(env.machine, state.live[index].head)
                else {
                    break;
                };
                let Some((unit, next_st, sym)) = contextual_end_unit(
                    env.machine.language(),
                    state_id,
                    (below.state, below.public),
                    leaf.symbol,
                    pos,
                    env.input.control(),
                ) else {
                    break;
                };
                env.work.require_checkpoint(pos as usize)?;
                contextual_end = Some((state.live[index].head.cursor, next_st, sym));
                (unit, contextual_end)
            }
            _ => continue,
        };
        if let Some(done) =
            commit_potential_reduce(env, &mut state.live, pass, prod, look, ctx_end)?
        {
            return Ok(done);
        }
    }
    Ok(PreReduceOutcome::NotApplied(contextual_end))
}

fn action_to_operator(action: Option<Action>, state: StateId, in_extra: bool) -> Option<Operator> {
    match action {
        Some(a @ Action::Reduce { .. }) => Some(Operator::Reduce(a)),
        Some(Action::Shift {
            state: target,
            extra: true,
        }) if target != state => Some(Operator::Extra(Extra::Enter)),
        Some(Action::Shift { .. }) => Some(Operator::Shift),
        Some(Action::Accept) if in_extra => Some(Operator::Extra(Extra::Leave)),
        Some(Action::Accept) => Some(Operator::Finish(Finish::Accept)),
        Some(Action::Deferred { .. }) => None,
        None => Some(Operator::ReclassifyWord),
    }
}

fn record_origin_reduce(
    machine: &Machine<'_>,
    frontier: &mut Frontier,
    head: Head,
    action: Action,
    require_live: bool,
    session_closed: &mut Option<ClosedPrefix>,
) {
    let Some(origin) = frontier.origin.as_mut() else {
        return;
    };
    let reduced_val = machine.arena.stack(head.stack).value;
    origin.observe_reduce(
        machine.language(),
        reduced_val,
        action,
        frontier.cost,
        head.dynamic,
    );
    if (!require_live || origin.live)
        && let Some(closed) = origin.closed
        && session_closed.is_none_or(|old| {
            closed.start < old.start || (closed.start == old.start && closed.end > old.end)
        })
    {
        *session_closed = Some(closed);
    }
}

fn arbitrate_normal_twin_reduce(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &mut NormalPassCtx,
    reduce_action: Action,
    look: Observation,
) -> Result<Option<bool>, Refusal> {
    let index = pass.index;
    let (handled, split_twin) = arbitrate_twin_on_reduce(
        env.machine,
        env.input,
        &mut state.live[index],
        reduce_action,
    )?;
    if let Some(split) = split_twin {
        pass.splits.push(split);
    }
    if !handled {
        return Ok(None);
    }
    if matches!(state.live[index].head.phase, HeadPhase::Halted) {
        return Ok(Some(false));
    }
    let head = state.live[index].head;
    record_origin_reduce(
        env.machine,
        &mut state.live[index],
        head,
        reduce_action,
        false,
        &mut state.session_closed,
    );
    if state.live[index].head.look.is_none() {
        pass.previous_look = Some(look);
    }
    if absorb_reduced(
        env.machine,
        &mut state.live,
        index,
        env.config.separate_owners,
    )? {
        Ok(Some(false))
    } else {
        Ok(Some(true))
    }
}

/// Only a sole survivor owns its lexical history; clear its buffered lookahead after an
/// eager reduction whose caller-visible lexical mode switches to a scanner-free state
/// (`recover_versions.rs:1063-1107, 1175-1188`).
fn should_refresh_after_eager_reduce(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &[Frontier],
    index: usize,
    op: Operator,
    had_pending: bool,
    state_id: StateId,
) -> Result<bool, Refusal> {
    let Operator::Reduce(a @ Action::Reduce { child_count, .. }) = op else {
        return Ok(false);
    };
    let active_count = live
        .iter()
        .filter(|f| !is_settled_phase(f.head.phase))
        .count();
    let head = live[index].head;
    if had_pending || live[index].alt.is_some() || active_count != 1 {
        return Ok(false);
    }
    let eager = crate::parse::actions::eager_reduction(
        env.machine.language(),
        state_id,
        head.cursor.pos,
        env.input.control(),
        Phase::Recover,
    );
    env.work.require_checkpoint(head.cursor.pos as usize)?;
    if eager != Some(a) {
        return Ok(false);
    }
    let floor = env.machine.floor_of(head);
    let mut non_extra_seen = 0usize;
    let mut subject = None;
    let mut below_state = None;
    let mut cur = Some(head.stack);
    while let Some(id) = cur {
        env.work.require(head.cursor.pos as usize, 1)?;
        let node = env.machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            if subject.is_none() && Some(id) != floor {
                subject = Some(node.value);
            }
            if non_extra_seen == usize::from(child_count) {
                below_state = Some(node.value.state);
                break;
            }
            non_extra_seen += 1;
        }
        if Some(id) == floor {
            break;
        }
        cur = node.parent;
    }
    let ok = if let (Some(subject), Some(below)) = (subject, below_state) {
        env.input.reduction_lookahead(
            state_id,
            head.cursor,
            a,
            below,
            crate::lexer::Token {
                symbol: subject.symbol,
                start: subject.span.0,
                end: subject.span.1,
            },
            Phase::Recover,
        )
    } else {
        false
    };
    env.work.require_checkpoint(head.cursor.pos as usize)?;
    Ok(ok)
}

/// Propagate the completed multi-token extra frame (`Step::EnterExtra..LeaveExtra`)
/// onto every saved `past` journal so returns from any past keep the parsed extra.
fn propagate_extra_frame_to_pasts(
    machine: &mut Machine<'_>,
    frontier: &mut Frontier,
    work: Work<'_>,
) -> Result<(), Refusal> {
    if frontier.pasts.is_empty() {
        return Ok(());
    }
    let mut seg = Vec::new();
    let mut cur = frontier.head.journal;
    let mut depth = 0usize;
    while let Some(jid) = cur {
        work.require(frontier.head.cursor.pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        seg.push(node.step);
        match node.step {
            Step::LeaveExtra => depth += 1,
            Step::EnterExtra(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        cur = node.parent;
    }
    if depth != 0 || seg.is_empty() {
        return Ok(());
    }
    seg.reverse();
    let new_cursor = frontier.head.cursor;
    for past in &mut frontier.pasts {
        let mut j = past.journal;
        for &step in &seg {
            j = Some(machine.arena.push_journal(j, new_cursor.pos, step)?);
        }
        past.journal = j;
        past.cursor = new_cursor;
    }
    Ok(())
}

fn handle_shifted_progress(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &mut [Frontier],
    pass: &mut NormalPassCtx,
    prev_pos: u32,
    last: &mut u32,
) -> Result<Option<bool>, Refusal> {
    let index = pass.index;
    if !live[index].head.in_extra() {
        live[index].island_span = None;
        live[index].island_cost = 0;
        live[index].island_trees = 0;
        live[index].island_skips = 0;
        live[index].island_crossings.layout = false;
        live[index].public_leaf = None;
    }
    let pos = live[index].head.cursor.pos;
    if pos > prev_pos {
        live[index].stalls = 0;
        pass.made_progress = true;
    } else {
        live[index].stalls = live[index].stalls.saturating_add(1);
        if live[index].stalls > MAX_NORMAL_STALLS {
            live[index].head.phase = HeadPhase::Halted;
            return Ok(Some(false));
        }
    }
    if pos > *last
        || ((index > 0
            || (env.config.separate_owners
                && live.len() >= 2
                && prev_pos < *last
                && live.iter().any(|f| f.owner != live[index].owner)))
            && pos == *last)
        || meets_recovered_duplicate(env.machine, env.input, live, index, env.work)?
    {
        *last = (*last).max(pos);
        return Ok(Some(true));
    }
    Ok(None)
}

fn apply_normal_reduce_step(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &mut Frontier,
    next: &mut Head,
    session_closed: &mut Option<ClosedPrefix>,
    pass: &mut NormalPassCtx,
    step_info: (Action, Observation, bool),
) -> Result<(), Refusal> {
    let (action, look, refresh) = step_info;
    frontier.nodes = frontier
        .nodes
        .saturating_add(env.machine.visible_nodes_for(action));
    record_origin_reduce(
        env.machine,
        frontier,
        *next,
        action,
        true,
        session_closed,
    );
    if refresh {
        let next_st = env.machine.arena.stack(next.stack).value.state;
        if crate::parse::actions::scanner_free(
            env.machine.language(),
            next_st,
            next.cursor.pos,
            env.input.control(),
            Phase::Recover,
        ) {
            next.look = None;
            pass.refreshed_origin = Some(look.origin);
        }
        env.work.require_checkpoint(next.cursor.pos as usize)?;
    }
    if next.look.is_none() {
        pass.previous_look = Some(look);
    }
    Ok(())
}

fn apply_normal_extra_step(
    machine: &mut Machine<'_>,
    frontier: &mut Frontier,
    next: Head,
    op: Operator,
    leave_info: Option<(u32, u32)>,
) {
    if matches!(op, Operator::Extra(Extra::Enter)) {
        if let Some(origin) = frontier.origin.as_mut()
            && frontier.head.cursor.pos < origin.end
        {
            origin.live = false;
        }
        machine.set_frame_nodes(next.frame, frontier.nodes);
    } else if let Some((saved_nodes, inner_err)) = leave_info {
        frontier.cost = frontier.cost.saturating_sub(inner_err);
        frontier.nodes = if matches!(next.phase, HeadPhase::ErrorMode(_)) {
            saved_nodes
        } else {
            saved_nodes.saturating_add(1)
        };
    }
}

fn apply_normal_outcome(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &mut NormalPassCtx,
    step: NormalOutcomeStep,
    last: &mut u32,
) -> Result<Option<bool>, Refusal> {
    let index = pass.index;
    let mut next = match step.outcome {
        RecoveryOutcome::Continue(next) => next,
        RecoveryOutcome::CompleteDocument(done) => {
            state.live[index].head = done;
            record_finished(
                env.machine,
                env.source,
                &mut state.finished,
                state.live[index].clone(),
                false,
                env.config.separate_owners,
            )?;
            return Ok(Some(false));
        }
        RecoveryOutcome::HaltedForest(done) => {
            state.live[index].head = done;
            record_finished(
                env.machine,
                env.source,
                &mut state.finished,
                state.live[index].clone(),
                true,
                env.config.separate_owners,
            )?;
            return Ok(Some(false));
        }
        RecoveryOutcome::Inadmissible => {
            if matches!(step.op, Operator::ReclassifyWord) {
                pause_frontier_at_error(env.machine, &mut state.live[index], env.work)?;
            } else {
                state.live[index].head.phase = HeadPhase::Halted;
            }
            return Ok(Some(false));
        }
    };
    let shifted = matches!(step.op, Operator::Shift);
    let mut was_reduce = false;
    if shifted && step.look_visible {
        state.live[index].nodes = state.live[index].nodes.saturating_add(1);
    } else if let Operator::Reduce(a) = step.op {
        was_reduce = true;
        apply_normal_reduce_step(
            env,
            &mut state.live[index],
            &mut next,
            &mut state.session_closed,
            pass,
            (a, step.look, step.refresh),
        )?;
    } else {
        apply_normal_extra_step(
            env.machine,
            &mut state.live[index],
            next,
            step.op,
            step.leave_info,
        );
    }
    let prev_pos = state.live[index].head.cursor.pos;
    state.live[index].head = next;
    state.live[index].contextual_end = step.contextual_end;
    if matches!(state.live[index].head.phase, HeadPhase::ErrorMode(_)) {
        if step.leave_info.is_some() {
            restore_error_frame(&mut state.live[index]);
            propagate_extra_frame_to_pasts(env.machine, &mut state.live[index], env.work)?;
        }
        return Ok(Some(false));
    }
    if was_reduce
        && absorb_reduced(
            env.machine,
            &mut state.live,
            index,
            env.config.separate_owners,
        )?
    {
        return Ok(Some(false));
    }
    if shifted {
        return handle_shifted_progress(env, &mut state.live, pass, prev_pos, last);
    }
    Ok(None)
}
