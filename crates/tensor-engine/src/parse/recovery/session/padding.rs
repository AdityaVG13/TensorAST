//! Scanner padding-return probing and single-word return cost arbitration.
//!
//! Layer 1 inside `session/` (depends only on `context`).
//! Evaluates whether a return target can observe a grammar token inside padding
//! before the rejected lookahead, or discard a single word more cheaply than an
//! insertion peer.

use super::super::frontier::Frontier;
use super::super::machine::{Head, HeadPhase, Machine, Observation, ReturnTarget, StackId, Step};
use super::context::{MAX_JOURNAL_WALK, SessionEnv, is_settled_phase};
use crate::control::{Phase, Refusal};
use crate::language::{Language, SymbolId, SymbolRole};
use crate::parse::deferred::{ProbeCursor, ProbeToken};
use crate::parse::input::Input;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

/// Query parameters for checking whether `target_state` reaches `look` through
/// whitespace/padding tokens emitted by an external scanner.
pub(super) struct PaddingReturnCheck {
    pub(super) depth: usize,
    pub(super) is_observed: bool,
    pub(super) caller: StackId,
    pub(super) target_state: StateId,
    pub(super) cursor: ProbeCursor,
    pub(super) look: Observation,
}

enum PaddingNext {
    State(StateId),
    Return(bool),
}

struct PaddingReduceState {
    symbol: SymbolId,
    repeated: bool,
    completed_handle: bool,
    folded_repeat: bool,
}

struct PaddingProbe<'a> {
    caller: StackId,
    target_state: StateId,
    probe: ProbeToken,
    cursor: ProbeCursor,
    row: &'a [Action],
}

fn non_consuming_repeated_terminator(
    machine: &Machine<'_>,
    caller: StackId,
    symbol: SymbolId,
    probe_symbol: SymbolId,
    pos: u32,
) -> Result<bool, Refusal> {
    let caller_node = machine.arena.stack(caller);
    if !machine.language().scanner.is_terminator(probe_symbol)
        || caller_node.value.symbol != symbol
    {
        return Ok(false);
    }
    let mut scan = caller_node.parent;
    while let Some(id) = scan {
        machine.work().require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if machine.paired_closer(n.value.symbol) == Some(symbol) {
            return Ok(true);
        }
        scan = n.parent;
    }
    Ok(false)
}

fn line_break_owned_by_skip_or_peer(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    live: &[Frontier],
    index: usize,
    cursor: ProbeCursor,
    look: Observation,
    probe: ProbeToken,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let is_ext = language
        .symbol(probe.token.symbol)
        .is_some_and(|info| info.role == SymbolRole::External);
    if probe.after.snapshot != cursor.snapshot
        || (is_ext && !language.scanner.is_terminator(probe.token.symbol))
        || !input.shifted_line_break(probe.token.start, probe.token.end)
    {
        return Ok(false);
    }
    machine.work().require_checkpoint(cursor.pos as usize)?;
    let me = &live[index];
    let origin = me.island_origin;
    if !is_ext && cursor.pos > origin.pos {
        for (k, peer) in live.iter().enumerate() {
            if k == index
                || peer.in_error()
                || !matches!(peer.head.phase, HeadPhase::Normal)
                || peer.owner != me.owner
                || peer.head.in_extra() != me.head.in_extra()
                || peer.head.cursor.pos < cursor.pos
            {
                continue;
            }
            let mut jcur = peer.head.journal;
            while let Some(jid) = jcur {
                machine.work().require(cursor.pos as usize, 1)?;
                let node = machine.arena.journal(jid);
                if let Step::Missing { from, .. } = node.step
                    && from == origin
                {
                    return Ok(true);
                }
                jcur = node.parent;
            }
        }
    }
    if me.island_skips != 1 {
        return Ok(false);
    }
    let Some(jid) = me.head.journal else {
        return Ok(false);
    };
    let Step::Skip {
        look: skipped,
        extra: false,
        ..
    } = machine.arena.journal(jid).step
    else {
        return Ok(false);
    };
    if skipped.after != cursor || skipped.token.start >= skipped.token.end {
        return Ok(false);
    }
    let skipped_closer = machine.is_closer_symbol(skipped.token.symbol)
        && input.separator_span(cursor.pos, look.token.start);
    machine.work().require_checkpoint(cursor.pos as usize)?;
    if skipped_closer {
        return Ok(true);
    }
    for (k, peer) in live.iter().enumerate() {
        if k == index
            || peer.in_error()
            || is_settled_phase(peer.head.phase)
            || peer.owner != me.owner
            || peer.head.in_extra() != me.head.in_extra()
            || peer.head.cursor != origin
        {
            continue;
        }
        let Some(pjid) = peer.head.journal else {
            continue;
        };
        if !matches!(
            machine.arena.journal(pjid).step,
            Step::Return { popped: 1.., .. }
        ) {
            continue;
        }
        let peer_st = peer.state(machine);
        if language
            .table
            .actions(peer_st, skipped.token.symbol)
            .is_empty()
        {
            continue;
        }
        let obs = input.observe_at(peer_st, peer.head.cursor, Phase::Recover);
        machine.work().require_checkpoint(cursor.pos as usize)?;
        if obs == Some((skipped.token, skipped.after)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn step_padding_reduce_stack(
    language: &Language,
    stack_states: &mut Vec<(StateId, bool)>,
    production: u32,
    child_count: u16,
    state: &mut PaddingReduceState,
) -> Option<StateId> {
    let prod = language.productions.get(production as usize)?;
    if prod.children.len() != usize::from(child_count) {
        return None;
    }
    if state.repeated {
        state.completed_handle |=
            language.grammar_is_visible(prod.lhs) && prod.rhs.last() == Some(&state.symbol);
        state.folded_repeat |= child_count > 1
            && language
                .symbol(prod.lhs)
                .is_some_and(|i| i.role == SymbolRole::Auxiliary)
            && language.productions.iter().any(|p| {
                p.lhs == prod.lhs && p.rhs.len() >= 2 && p.rhs.first() == Some(&prod.lhs)
            });
    }
    let mut rem = usize::from(child_count);
    let mut idx = stack_states.len();
    let mut trailing_extras = 0usize;
    while idx > 1 && stack_states[idx - 1].1 {
        idx -= 1;
        trailing_extras += 1;
    }
    while rem > 0 {
        if idx <= 1 {
            return None;
        }
        idx -= 1;
        if !stack_states[idx].1 {
            rem -= 1;
        }
    }
    let target = language.table.goto(stack_states[idx - 1].0, prod.lhs)?;
    stack_states.truncate(idx);
    stack_states.push((target, false));
    for _ in 0..trailing_extras {
        stack_states.push((target, true));
    }
    Some(target)
}

fn resolve_padding_next_state(
    machine: &Machine<'_>,
    probe_ctx: &PaddingProbe<'_>,
    reduce_state: &mut PaddingReduceState,
) -> Result<PaddingNext, Refusal> {
    let language = machine.language();
    match probe_ctx.row {
        [Action::Shift { state, extra: false }] => Ok(PaddingNext::State(*state)),
        [Action::Reduce { .. }] => {
            let mut stack_states: Vec<(StateId, bool)> = Vec::new();
            let mut scan = Some(probe_ctx.caller);
            while let Some(id) = scan {
                machine.work().require(probe_ctx.cursor.pos as usize, 1)?;
                let n = machine.arena.stack(id);
                stack_states.push((n.value.state, n.value.flags & FLAG_EXTRA != 0));
                scan = n.parent;
            }
            stack_states.reverse();
            let mut current = probe_ctx.target_state;
            for _ in 0..MAX_JOURNAL_WALK {
                match language.table.actions(current, probe_ctx.probe.token.symbol) {
                    [Action::Shift { state, extra: false }] => {
                        return Ok(PaddingNext::State(*state));
                    }
                    [
                        Action::Reduce {
                            production,
                            child_count,
                        },
                    ] => {
                        machine
                            .work()
                            .require(probe_ctx.probe.token.start as usize, 1)?;
                        let Some(next) = step_padding_reduce_stack(
                            language,
                            &mut stack_states,
                            *production,
                            *child_count,
                            reduce_state,
                        ) else {
                            return Ok(PaddingNext::Return(false));
                        };
                        current = next;
                    }
                    [Action::Shift { extra: true, .. } | Action::Deferred { .. }] => {
                        return Ok(PaddingNext::Return(true));
                    }
                    _ => return Ok(PaddingNext::Return(false)),
                }
            }
            Ok(PaddingNext::Return(false))
        }
        _ => Ok(PaddingNext::Return(true)),
    }
}

/// True when a scanner-enabled language's `target_state` observes a grammar token inside the
/// whitespace/padding between `cursor.pos` and `look.token.start` that reaches `look.token`.
pub(super) fn return_through_padding(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &[Frontier],
    index: usize,
    check: PaddingReturnCheck,
) -> Result<bool, Refusal> {
    let language = env.machine.language();
    let symbol = check.look.token.symbol;
    if language.scanner.is_empty()
        || check.look.at_end()
        || check.look.token.start <= check.cursor.pos
    {
        return Ok(false);
    }
    let probe = env.input.recovery_token(check.target_state, check.cursor);
    env.machine
        .work()
        .require_checkpoint(check.cursor.pos as usize)?;
    let Some(probe) = probe else {
        return Ok(false);
    };
    let row = language.table.actions(check.target_state, probe.token.symbol);
    if row.is_empty() || probe.token.start < check.cursor.pos || probe.token.end > check.look.token.start
    {
        return Ok(false);
    }
    let symbol_is_ext = language
        .symbol(symbol)
        .is_some_and(|info| info.role == SymbolRole::External);
    if symbol_is_ext
        && matches!(row, [Action::Shift { state, extra: true }] if *state == check.target_state)
    {
        return Ok(false);
    }
    let consuming = probe.token.start < probe.token.end
        && (check.is_observed || !language.scanner.is_layout(probe.token.symbol));
    if !consuming
        && !non_consuming_repeated_terminator(
            env.machine,
            check.caller,
            symbol,
            probe.token.symbol,
            check.cursor.pos,
        )?
    {
        return Ok(false);
    }
    // A checkpoint-preserving line break adds no scanner evidence to a skip; keep an earlier
    // operand rewind or skipped closer when it owns the same token.
    if check.depth == 0
        && line_break_owned_by_skip_or_peer(
            env.machine,
            env.input,
            live,
            index,
            check.cursor,
            check.look,
            probe,
        )?
    {
        return Ok(false);
    }
    env.machine
        .work()
        .require_checkpoint(check.cursor.pos as usize)?;
    let suppressed = language.scanner.is_suppress(probe.token.symbol);
    let terminator = language.scanner.is_terminator(probe.token.symbol);
    let repeated = !suppressed && terminator && probe.token.start == probe.token.end;
    let mut reduce_state = PaddingReduceState {
        symbol,
        repeated,
        completed_handle: false,
        folded_repeat: false,
    };
    let probe_ctx = PaddingProbe {
        caller: check.caller,
        target_state: check.target_state,
        probe,
        cursor: check.cursor,
        row,
    };
    let next = match resolve_padding_next_state(env.machine, &probe_ctx, &mut reduce_state)? {
        PaddingNext::State(next) => next,
        PaddingNext::Return(result) => return Ok(result),
    };
    if probe.token.start < probe.token.end
        && !env
            .input
            .shifted_line_break(probe.token.start, probe.token.end)
    {
        env.machine
            .work()
            .require_checkpoint(check.cursor.pos as usize)?;
        return Ok(!language.table.actions(next, symbol).is_empty());
    }
    env.machine
        .work()
        .require_checkpoint(check.cursor.pos as usize)?;
    if !suppressed && !terminator {
        return Ok(true);
    }
    let obs = env.input.observe_at(next, probe.after, Phase::Recover);
    env.machine
        .work()
        .require_checkpoint(check.cursor.pos as usize)?;
    Ok(obs.is_some_and(|(tok, _)| {
        !language.table.actions(next, tok.symbol).is_empty()
            || (repeated
                && reduce_state.completed_handle
                && !reduce_state.folded_repeat
                && tok == check.look.token)
    }))
}

/// A single discarded word can reach the same caller state as an inserted `MISSING` word
/// at a strictly lower price (`recover_versions_nomination::cheaper_word_return`, e.g.
/// `valval upper = ...` popping `upper` at cost 605 vs inserting `MISSING identifier` at 610).
pub(super) fn cheaper_word_return(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    failed: &Frontier,
    insertion: &Frontier,
    base_past: Head,
    target: ReturnTarget,
    cursor_look: (ProbeCursor, Observation),
) -> Result<bool, Refusal> {
    let (cursor, look) = cursor_look;
    let language = env.machine.language();
    let top_node = env.machine.arena.stack(base_past.stack);
    if top_node.parent != Some(target.caller) {
        return Ok(false);
    }
    let word = top_node.value;
    if word.flags & FLAG_EXTRA != 0
        || word.contained_err
        || word.span.0 >= word.span.1
        || word.span.1 != cursor.pos
        || language.lexer.word != Some(word.symbol)
        || look.token.start >= look.token.end
        || env.machine.is_extra_token(target.state, look.token.symbol)
        || !matches!(
            language.table.actions(target.state, look.token.symbol),
            [Action::Shift { extra: false, .. }]
        )
    {
        return Ok(false);
    }
    let mut missing_match = false;
    let mut jcur = insertion.head.journal;
    while let Some(jid) = jcur {
        env.work.require(cursor.pos as usize, 1)?;
        let node = env.machine.arena.journal(jid);
        if let Step::Missing {
            symbol,
            from,
            after,
            ..
        } = node.step
        {
            missing_match =
                symbol == word.symbol && after == cursor && from.snapshot == after.snapshot;
            break;
        }
        jcur = node.parent;
    }
    if !missing_match {
        return Ok(false);
    }
    let Some((_, cand_cost, _, _)) = env.machine.return_with_island_unchecked(
        env.source,
        base_past,
        target.caller,
        failed.cost,
        failed.island_span,
        failed.island_trees,
    )?
    else {
        return Ok(false);
    };
    if cand_cost >= insertion.effective_cost() {
        return Ok(false);
    }
    let observed = env.input.observe_at(target.state, cursor, Phase::Recover)
        == Some((look.token, look.after));
    env.work.require_checkpoint(cursor.pos as usize)?;
    Ok(observed)
}
