//! Error-mode step execution: preempts, return pass dispatch, EOF halt, and skip-unit advance.
//!
//! Layer 3 inside `session/` (depends on `context`, `returns`).
//! Advances an `ErrorMode` frontier on the current failed lookahead: handles nonterminal
//! and single-token extra preempts, borrows repaired layout boundaries from sibling peers,
//! invokes `run_error_return_phase`, and finishes via EOF halt or `SkipUnit`.

use super::super::dag;
use super::super::dag::ReturnProgress;
use super::super::dag::budget::overflow_room;
use super::super::eof::{
    EofCompletion, best_halted_past, closer_padding_cursor, eof_completion, record_finished,
    retain_physical_end, return_before_optional_body, top_non_extra,
};
use super::super::facts::{ErrorExtra, RECOVERY_COST, TREE};
use super::super::frontier::{Frontier, returned_frontier, save_error_frame};
use super::super::machine::{
    Extra, Finish, Head, HeadPhase, ObsOrigin, Observation, Operator, RecoveryOutcome, Step,
    extend_span,
};
use super::super::nominate::skipped_name_opener;
use super::context::{
    ErrorEntryConfig, MAX_SKIP_STALLS, RoundState, SessionEnv, build_pasts_slice, default_past_tag,
    is_crossed_layout, span_price_or_zero,
};
use super::returns::{ErrorStepContext, build_error_step_context, run_error_return_phase};
use crate::control::{Phase, Refusal};
use crate::language::{ERROR, SymbolRole};
use crate::lexer::Token;
use crate::parse::deferred::ProbeCursor;
use crate::parse::deferred::version_law::MAX_VERSIONS;
use crate::states::PublicState;
use crate::table::{Action, StateId};

/// Execute one error-mode round step (or initial post-pause entry step) on `state.live[index]`.
pub(super) fn step_error(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    entry: ErrorEntryConfig<'_>,
) -> Result<(), Refusal> {
    env.input.invalidate_cohort();
    let Some((current_head, current_state, look)) =
        prepare_error_observation(env, &mut state.live[index])?
    else {
        return Ok(());
    };
    let Some((current_head, look)) = try_error_preempt(
        env,
        state,
        index,
        current_head,
        current_state,
        look,
        entry.outside_forked,
    )?
    else {
        return Ok(());
    };

    let ctx = build_error_step_context(
        env,
        &state.live[index],
        state.live.len(),
        (current_head, current_state, look),
        entry,
    );

    // Shallow-first ReturnToCaller across all potential-reduction pasts (at most ONE return per error round).
    let skipped_name = skipped_name_opener(env.machine, env.input, current_head, look, env.work)?;
    let progress =
        if look.token.symbol == ERROR || skipped_name || !(entry.permits_pop || ctx.at_end()) {
            ReturnProgress::None
        } else {
            run_error_return_phase(env, state, index, entry.eof_owners, &ctx)?
        };

    if ctx.at_end() {
        return finish_error_at_eof(env, state, index, &ctx);
    }

    if should_halt_instead_of_skip(env, state.live.len(), &ctx, progress) {
        state.live[index].head.phase = HeadPhase::Halted;
        return Ok(());
    }
    let skip_estimate = state.live[index]
        .cost
        .saturating_add(TREE)
        .saturating_add(span_price_or_zero(
            env.source,
            ctx.current_cursor.pos,
            ctx.look.token.end,
            ctx.current_cursor.pos,
            env.work,
        )?);
    let priced_out = dag::better_exists(
        env.machine,
        env.input,
        &state.live,
        &state.finished,
        index,
        skip_estimate,
        ctx.current_cursor.pos,
        None,
        Some(ctx.pre_return_live),
        env.work,
    )?;
    if priced_out {
        state.live[index].head.phase = HeadPhase::Halted;
        return Ok(());
    }
    if state.live[index].island_crossings.recovery_run
        && ctx.look.substituted_tail(env.input.end_byte())
        && state.live.len() < overflow_room()
        && let Some((token, after, provenance)) = env.input.state_recovery_observation(
            ctx.current_state,
            ctx.current_cursor,
            false,
            env.work,
        )?
        && token.end < ctx.look.token.end
        && !env
            .source
            .get(token.end as usize)
            .is_some_and(|&b| env.machine.language().is_quote_byte(b))
    {
        let alt_look = env.input.build_observation(
            ctx.current_state,
            ctx.current_cursor,
            token,
            after,
            provenance,
            ctx.look.origin,
        );
        let duplicate = state.live.iter().any(|f| {
            f.in_error()
                && f.head.stack == state.live[index].head.stack
                && f.head.cursor == state.live[index].head.cursor
                && f.head.look == Some(alt_look)
        });
        if !duplicate {
            let mut alt = state.live[index].clone();
            alt.birth = env.alloc_birth();
            alt.head.look = Some(alt_look);
            alt.eof_substituted_skip = false;
            state.live.push(alt);
        }
        state.live[index].eof_substituted_skip = true;
    }

    apply_error_skip_mode(
        env,
        &mut state.live[index],
        ctx.current_head,
        ctx.current_state,
        ctx.look,
        true,
    )
}

fn prepare_error_observation(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &mut Frontier,
) -> Result<Option<(Head, StateId, Observation)>, Refusal> {
    let obs_stack = if !frontier.head.in_extra()
        && let Some(&base0) = frontier.pasts.first()
    {
        base0.stack
    } else {
        frontier.head.stack
    };
    if frontier.head.look.is_none() {
        let probe = Head {
            stack: obs_stack,
            ..frontier.head
        };
        match env.machine.apply(env.input, probe, Operator::Observe)? {
            RecoveryOutcome::Continue(next) => {
                frontier.head.look = next.look;
                frontier.head.phase = next.phase;
            }
            _ => {
                frontier.head.phase = HeadPhase::Halted;
                return Ok(None);
            }
        }
    }
    let Some(look) = frontier.head.look else {
        frontier.head.phase = HeadPhase::Halted;
        return Ok(None);
    };
    let current_state = env.machine.arena.stack(obs_stack).value.state;
    if look.token.start == look.token.end
        && look.after.snapshot != frontier.head.cursor.snapshot
        && frontier.island_trees == 1
        && let Some(span) = frontier.island_span
        && frontier.island_origin.snapshot == frontier.head.cursor.snapshot
    {
        let direct =
            env.input
                .restart_after_literal(current_state, frontier.head.cursor, span, look);
        env.work
            .require_checkpoint(frontier.head.cursor.pos as usize)?;
        if let Some(resumed) = direct {
            frontier.head.look = Some(resumed);
            return Ok(Some((frontier.head, current_state, resumed)));
        }
    }
    Ok(Some((frontier.head, current_state, look)))
}

fn try_error_preempt(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    mut current_head: Head,
    current_state: StateId,
    mut look: Observation,
    outside_forked: bool,
) -> Result<Option<(Head, Observation)>, Refusal> {
    // 0a. EOF inside an unfinished nonterminal extra frame dissolves the extra frames back to
    //     the outer stack (`recover_versions_error::abandon_extras`), unless the paused entry
    //     already forked that dissolved copy.
    if look.at_end() && current_head.in_extra() {
        if !outside_forked
            && let RecoveryOutcome::Continue(dissolved) =
                env.machine
                    .apply(env.input, current_head, Operator::Extra(Extra::Dissolve))?
        {
            if state.live[index].island_skips == 0 && state.live[index].island_cost == 0 {
                state.live[index].cost = state.live[index].cost.saturating_sub(RECOVERY_COST);
            }
            state.live[index].head = dissolved;
            state.live[index].pasts.clear();
            state.live[index].past_tags.clear();
            state.live[index].alt = None;
            state.live[index].nodes = 0;
        } else {
            state.live[index].head.phase = HeadPhase::Halted;
        }
        return Ok(None);
    }

    let error_extra = if look.at_end() {
        None
    } else {
        env.machine
            .error_extra(current_state, look.token.symbol, look.token.start)?
    };

    // 0b. Save outer ErrorMode when entering a nonterminal extra frame inside ErrorMode.
    if let Some(ErrorExtra::Entry(entry)) = error_extra {
        if let RecoveryOutcome::Continue(entered) = env.machine.apply(
            env.input,
            current_head,
            Operator::Extra(Extra::EnterAt(entry)),
        )? {
            env.machine
                .set_frame_nodes(entered.frame, state.live[index].nodes);
            state.live[index].head = entered;
            save_error_frame(&mut state.live[index]);
        } else {
            state.live[index].head.phase = HeadPhase::Halted;
        }
        return Ok(None);
    }

    // 0c. Single-token extras in error mode are shifted/absorbed with 0 tree cost and never trigger ReturnToCaller
    //     (`recover_versions_error.rs:265-277`).
    if error_extra == Some(ErrorExtra::Token) {
        apply_error_skip_mode(
            env,
            &mut state.live[index],
            current_head,
            current_state,
            look,
            false,
        )?;
        return Ok(None);
    }

    if let Some(boundary_look) = repaired_layout_boundary(env, &state.live, index, look)? {
        look = boundary_look;
        state.live[index].head.look = Some(look);
        current_head.look = Some(look);
    }
    if let Some(after) =
        closer_padding_cursor(env.machine, env.input, &state.live[index], look, env.work)?
    {
        state.live[index].head.cursor = after;
        state.live[index].head.look = None;
        state.live[index].stalls = 0;
        return Ok(None);
    }
    Ok(Some((current_head, look)))
}

fn peer_repaired_boundary(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    peer: &Frontier,
    cursor: ProbeCursor,
    skipped: Observation,
    raw: Observation,
) -> Result<Option<(Token, ProbeCursor)>, Refusal> {
    if !matches!(peer.head.phase, HeadPhase::Normal)
        || peer.head.in_extra()
        || peer.owner != frontier.owner
        || peer.head.frame != frontier.head.frame
        || peer.head.cursor != frontier.island_origin
    {
        return Ok(None);
    }
    let language = env.machine.language();
    let peer_state = env.machine.arena.stack(peer.head.stack).value.state;
    let [Action::Shift {
        state: target,
        extra: false,
    }] = language.table.actions(peer_state, skipped.token.symbol)
    else {
        return Ok(None);
    };
    let mut inserted_here = false;
    let mut jcur = peer.head.journal;
    while let Some(jid) = jcur {
        env.work.require(peer.head.cursor.pos as usize, 1)?;
        let node = env.machine.arena.journal(jid);
        match node.step {
            Step::Reduce { .. } => jcur = node.parent,
            Step::Missing { after, .. } => {
                inserted_here = after == peer.head.cursor
                    && after.snapshot == frontier.island_origin.snapshot;
                break;
            }
            _ => break,
        }
    }
    if !inserted_here {
        return Ok(None);
    }
    let obs = env
        .input
        .observe_at(peer_state, peer.head.cursor, Phase::Recover);
    env.work
        .require_checkpoint(peer.head.cursor.pos as usize)?;
    if obs != Some((skipped.token, cursor)) {
        return Ok(None);
    }
    let Some(probe) = env.input.recovery_token(*target, cursor) else {
        env.work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    };
    env.work.require_checkpoint(cursor.pos as usize)?;
    if probe.token.start < cursor.pos
        || probe.token.start > raw.token.start
        || probe.token.end != probe.token.start
        || probe.after.pos > raw.token.start
        || probe.after.snapshot == cursor.snapshot
        || !language.scanner.layout_frame_boundary(probe.token.symbol)
        || !matches!(
            language.table.actions(*target, probe.token.symbol),
            [Action::Shift { extra: false, .. }]
        )
    {
        return Ok(None);
    }
    Ok(Some((probe.token, probe.after)))
}

/// Borrow a zero-width layout boundary hidden by the error lexer's padding skip when a
/// repaired sibling (`Normal` peer at the island origin after an in-place `Missing` insertion)
/// shifts the same skipped token and observes a `layout_frame_boundary` at `cursor`
/// (`recover_versions_nomination::repaired_layout_boundary`).
fn repaired_layout_boundary(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &[Frontier],
    index: usize,
    raw: Observation,
) -> Result<Option<Observation>, Refusal> {
    let language = env.machine.language();
    let frontier = &live[index];
    let cursor = frontier.head.cursor;
    let active_island = match frontier.head.phase {
        HeadPhase::ErrorMode(island) => island,
        _ => return Ok(None),
    };
    if live.len() < 2
        || raw.at_end()
        || raw.token.start <= cursor.pos
        || raw.token.start == raw.token.end
        || raw.after.snapshot != cursor.snapshot
        || !language.scanner.has_layout()
        || !env.input.shifted_line_break(cursor.pos, raw.token.start)
    {
        env.work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    }
    env.work.require_checkpoint(cursor.pos as usize)?;
    let skipped = match frontier.head.journal {
        Some(jid) => match env.machine.arena.journal(jid).step {
            Step::Skip {
                look,
                island,
                extra: false,
            } if island == active_island
                && look.after == cursor
                && look.token.start < look.token.end =>
            {
                look
            }
            _ => return Ok(None),
        },
        None => return Ok(None),
    };
    let mut boundary: Option<(Token, ProbeCursor)> = None;
    for peer in live {
        env.work.require(cursor.pos as usize, 1)?;
        let Some(candidate) =
            peer_repaired_boundary(env, frontier, peer, cursor, skipped, raw)?
        else {
            continue;
        };
        if boundary.is_some_and(|seen| seen != candidate) {
            return Ok(None);
        }
        boundary = Some(candidate);
    }
    Ok(boundary.map(|(token, after)| Observation {
        token,
        after,
        provenance: ObsOrigin::ErrorLexer,
        origin: PublicState::default(),
        receiver: raw.receiver,
        keyword_fallback: None,
    }))
}

fn finish_error_at_eof(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    ctx: &ErrorStepContext,
) -> Result<(), Refusal> {
    if state.live.len() < overflow_room() {
        let pasts_slice = build_pasts_slice(&state.live[index], ctx.current_head);
        if let Some((mut returned, candidate_cost, popped_count, ret_start, past_idx)) =
            return_before_optional_body(
                env.machine,
                env.input,
                env.source,
                env.work,
                &state.live[index],
                ctx.look,
                &pasts_slice,
            )?
        {
            let tag = state.live[index]
                .past_tags
                .get(past_idx)
                .copied()
                .unwrap_or_else(|| default_past_tag(&state.live[index]));
            retain_physical_end(
                env.machine,
                env.input,
                &state.live[index],
                &state.live,
                &mut returned,
            )?;
            env.stats.pops_emitted += 1;
            let birth = env.alloc_birth();
            state.live.push(returned_frontier(
                returned,
                tag,
                candidate_cost,
                1,
                state.live[index].pops.saturating_add(popped_count),
                state.live[index].error_start.min(ret_start),
                None,
                birth,
            ));
        }
    }
    state.eof_reach = Some(ctx.look.token.end.max(ctx.current_cursor.pos));
    let upto = if ctx.competes_with_insertion() {
        ctx.look.token.end.max(ctx.current_cursor.pos)
    } else {
        ctx.current_cursor.pos
    };
    let complete_handle = eof_complete_handle(env, state.live[index].head)?;
    let (halted_head, halted_tag, halted_cost, display) = best_halted_past(
        env.machine,
        env.source,
        &state.live[index],
        upto,
        complete_handle,
        env.work,
    )?;
    if let RecoveryOutcome::HaltedForest(halted) =
        env.machine
            .apply(env.input, halted_head, Operator::Finish(Finish::Halt))?
    {
        if let Some(display) = display
            && let RecoveryOutcome::HaltedForest(shown) =
                env.machine
                    .apply(env.input, display, Operator::Finish(Finish::Halt))?
        {
            state.eof_display.push(((halted.stack, halted.journal), shown));
        }
        let mut fin = state.live[index].clone();
        fin.head = halted;
        fin.owner = halted_tag.owner;
        fin.origin = halted_tag.origin;
        fin.pasts.clear();
        fin.past_tags.clear();
        fin.joined_seeds.clear();
        fin.alt = None;
        fin.cost = halted_cost;
        fin.halted_raw = Some(state.live[index].head.stack);
        record_finished(
            env.machine,
            env.source,
            &mut state.finished,
            fin,
            true,
            ctx.config.separate_owners,
        )?;
    }
    state.live[index].head.phase = HeadPhase::Halted;
    Ok(())
}

/// Whether the raw EOF head is a fresh terminal leaf classified `CompleteHandle`.
fn eof_complete_handle(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    head: Head,
) -> Result<bool, Refusal> {
    let top = env.machine.arena.stack(head.stack).value;
    let leaf = top_non_extra(env.machine, head.stack, head.cursor.pos, env.work)?
        .map_or(top, |(_, _, v)| v);
    if top.contained_err
        || env
            .machine
            .language()
            .symbol(leaf.symbol)
            .is_none_or(|s| s.role != SymbolRole::Terminal)
    {
        return Ok(false);
    }
    Ok(matches!(
        eof_completion(env.machine, env.input, head, env.work)?,
        EofCompletion::CompleteHandle(_)
    ))
}

/// A resumed past owns a scanner-checkpoint-changing external token or a full table;
/// do not also keep skipping in parallel (`recover_versions_error.rs:860-876`).
fn should_halt_instead_of_skip(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    live_len: usize,
    ctx: &ErrorStepContext,
    progress: ReturnProgress,
) -> bool {
    match progress {
        ReturnProgress::None => return false,
        ReturnProgress::OwnsLine => return true,
        ReturnProgress::Resumed => {}
    }
    let (retired_paused, inserted_count) = ctx.admission;
    let base_pre = ctx
        .pre_return_live
        .saturating_add(retired_paused)
        .saturating_sub(inserted_count);
    let represented = match env.machine.cohort_width().or(env.input.repair_width) {
        Some((at, tok, after, width))
            if (at, tok, after) == (ctx.current_cursor, ctx.look.token, ctx.look.after) =>
        {
            base_pre.max(width)
        }
        _ => base_pre,
    };
    let occupied = represented
        .saturating_add(inserted_count)
        .saturating_add(live_len.saturating_sub(ctx.pre_return_live));
    let changes_checkpoint = ctx.look.after.snapshot != ctx.current_cursor.snapshot
        && env
            .machine
            .language()
            .symbol(ctx.look.token.symbol)
            .is_some_and(|s| s.role == SymbolRole::External);
    occupied > MAX_VERSIONS || changes_checkpoint
}

fn apply_error_skip_mode(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &mut Frontier,
    current_head: Head,
    current_state: StateId,
    look: Observation,
    charge_non_extra: bool,
) -> Result<(), Refusal> {
    let current_cursor = current_head.cursor;
    let RecoveryOutcome::Continue(skipped) =
        env.machine
            .apply(env.input, current_head, Operator::SkipUnit)?
    else {
        frontier.head.phase = HeadPhase::Halted;
        return Ok(());
    };
    for past in &mut frontier.pasts {
        let mut ph = *past;
        ph.look = Some(look);
        ph.phase = current_head.phase;
        if let RecoveryOutcome::Continue(next_p) =
            env.machine.apply(env.input, ph, Operator::SkipUnit)?
        {
            *past = next_p;
        }
    }
    frontier.head = skipped;
    let crossed_layout = is_crossed_layout(env.machine, current_cursor, look);
    if skipped.cursor.pos > current_cursor.pos
        || (crossed_layout && env.input.closes_scanner_scope(current_cursor, skipped.cursor))
    {
        frontier.stalls = 0;
    } else {
        frontier.stalls = frontier.stalls.saturating_add(1);
        if frontier.stalls > MAX_SKIP_STALLS {
            frontier.head.phase = HeadPhase::Halted;
        }
    }
    if charge_non_extra {
        let is_extra = env
            .machine
            .is_extra_token(current_state, look.token.symbol);
        if !is_extra {
            let (new_span, span_delta) = extend_span(
                env.source,
                frontier.island_span,
                look.token.start,
                look.token.end,
                env.work,
            )?;
            let tree_delta = if look.token.symbol != ERROR
                && env.machine.is_visible_symbol(look.token.symbol)
            {
                TREE
            } else {
                0
            };
            let skip_cost = tree_delta.saturating_add(span_delta);
            frontier.island_span = Some(new_span);
            frontier.island_cost = frontier.island_cost.saturating_add(skip_cost);
            if tree_delta > 0 {
                frontier.island_trees = frontier.island_trees.saturating_add(1);
            }
            frontier.error_start = frontier.error_start.min(look.token.start);
            frontier.cost = frontier.cost.saturating_add(skip_cost);
        }
        frontier.nodes = frontier.nodes.saturating_add(1);
    }
    frontier.island_skips = frontier.island_skips.saturating_add(1);
    frontier.island_crossings.layout = crossed_layout;
    if let ObsOrigin::ExternalScanner { row: Some(row), .. } = look.provenance
        && crate::scan::is_recovery_run(
            &env.machine.language().scanner,
            row,
            look.token.symbol,
        )
    {
        frontier.island_crossings.recovery_run = true;
    }
    env.stats.skips_emitted += 1;
    Ok(())
}
