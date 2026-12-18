//! Exhausted-layout recovery, clean trial probes, and layout/projection arbitration.
//! Layer 2 of `eof/*` above `primitives` and `gates` (strictly acyclic).

use super::super::facts::{SUMMARY_DEPTH, resume_lookahead};
use super::super::frontier::{Frontier, InsertedPeer, PastTag};
use super::super::machine::{
    Arena, Head, HeadPhase, JournalId, Machine, ObsOrigin, Observation, Operator,
    RecoveryOutcome, ReturnTarget, StackId, StackValue, Step,
};
use super::super::trace::{self, LawId, RecoveryEvent};
use super::gates::after_inner_terminator;
use super::primitives::{
    CleanTrialMode, ReduceStop, TrialEnd, clean_shifted_opener, extract_stack_entries,
    extract_stack_until, extract_stack_values, is_empty_end_return, journal_reduce_actions,
    normal_head, observes_held, reduce_until_symbol, run_clean_trial, same_stack_slot,
    stack_accepts_end, stacks_match,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, Language, SymbolId, SymbolRole};
use crate::parse::deferred::{ProbeCursor, ProbeToken};
use crate::parse::input::Input;
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

/// Outcome of native exhausted-layout recovery before entering the general lockstep session.
pub(in crate::parse::recovery) enum ExhaustedOutcome {
    /// Complete explicit-end prefix: apply journal on `head`, commit `after`, halt at `pos`.
    PrefixHalt { head: Head, after: ProbeCursor },
    /// Resume cleanly at `cursor` after reducing `reductions` and wrapping above `keep_depth`
    /// (trimming up to `trim_top` trailing zero-weight whitespace tokens from the stack top).
    WrapAndResume {
        reductions: Vec<Action>,
        keep_non_extra: usize,
        trim_top: usize,
        cursor: ProbeCursor,
    },
    /// Commit `reductions` and halt cleanly at `pos` (setting `recovery_final_at`).
    ReduceAndHalt { reductions: Vec<Action> },
    /// Apply normalized EOF-weight abort reductions and halt without truncating at `pos`.
    NormalizedHalt,
    /// Apply normalized EOF-weight reductions, wrap at root, and resume at `cursor`.
    NormalizedWrapAndResume { cursor: ProbeCursor },
}

fn emit_exhausted(machine: &Machine<'_>, head: Head, pos: u32, law: LawId, matched: bool) {
    trace::emit(|| {
        let top = machine.arena.stack(head.stack);
        RecoveryEvent::ExhaustedOutcome {
            pos,
            law,
            matched,
            top_sym: top.value.symbol,
            height: top.height,
        }
    });
}

fn extract_stack_at_pos(
    machine: &Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<Option<Vec<(StackId, StackValue)>>, Refusal> {
    let pos = head.cursor.pos;
    let stack = extract_stack_entries(machine, head.stack, false, pos, work)?;
    let Some(&(_, top)) = stack.last() else {
        return Ok(None);
    };
    if top.span.1 != pos {
        return Ok(None);
    }
    Ok(Some(stack))
}

fn clean_trial_completes(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    caller_id: StackId,
    cursor: ProbeCursor,
    first: ProbeToken,
    mode: CleanTrialMode,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let cand_head = normal_head(caller_id, cursor);
    let (end, _) = run_clean_trial(machine, input, cand_head, Some(first), mode, work)?;
    Ok(matches!(end, TrialEnd::Accepted | TrialEnd::CompletedEntry))
}

/// Inspect an unobserved layout-exhaustion failure (`actual.is_none()`, `pos < end_byte`)
/// and return a native USRM resolution if one applies.
pub(in crate::parse::recovery) fn resolve_exhausted_layout(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    head: Head,
    observed_err: Option<Observation>,
    work: Work<'_>,
) -> Result<Option<ExhaustedOutcome>, Refusal> {
    if head.in_extra() {
        return Ok(None);
    }
    let at = head.cursor;
    let pos = at.pos;
    if pos >= input.end_byte() {
        return Ok(None);
    }
    if let Some(outcome) = try_exhausted_prefix(machine, input, head, false, work)? {
        emit_exhausted(machine, head, pos, LawId::ExhaustedPrefixEof, true);
        return Ok(Some(outcome));
    }
    if let Some(outcome) = try_exhausted_document(machine, input, source, head, work)? {
        emit_exhausted(machine, head, pos, LawId::ExhaustedDocument, true);
        return Ok(Some(outcome));
    }
    // `exhausted_prefix` (`Primitive::EofExhausted`) runs after `exhausted_document` so
    // multiline external continuations keep their own document recovery before prefix halt.
    if let Some(outcome) = try_exhausted_prefix(machine, input, head, true, work)? {
        emit_exhausted(machine, head, pos, LawId::ExhaustedPrefixExhausted, true);
        return Ok(Some(outcome));
    }
    if let Some(outcome) = try_exhausted_line_forest(machine, input, head, work)? {
        emit_exhausted(machine, head, pos, LawId::ExhaustedLineForest, true);
        return Ok(Some(outcome));
    }
    if let Some(outcome) = try_exhausted_quote_caller(machine, input, source, head, work)? {
        emit_exhausted(machine, head, pos, LawId::ExhaustedQuoteCaller, true);
        return Ok(Some(outcome));
    }
    let sc_end = input.scanner_end_at(at).is_some();
    let layout_zw = observed_err.is_some_and(|o| {
        o.token.symbol != END
            && o.token.start == o.token.end
            && o.after.snapshot != at.snapshot
            && machine.language().scanner.is_layout(o.token.symbol)
    });
    if (sc_end || layout_zw || observed_err.is_some_and(|o| o.token.symbol == ERROR))
        && let Some(outcome) = try_exhausted_error_caller(
            machine,
            input,
            source,
            head,
            observed_err,
            sc_end || layout_zw,
            work,
        )?
    {
        emit_exhausted(machine, head, pos, LawId::ExhaustedErrorCaller, true);
        return Ok(Some(outcome));
    }
    Ok(None)
}

struct CallerSymProbe {
    caller_id: StackId,
    caller_state: StateId,
    cursor: ProbeCursor,
    top_state: StateId,
    err_tok: crate::lexer::Token,
    sc_end: bool,
}

fn resolve_exhausted_caller_sym(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe_req: CallerSymProbe,
    work: Work<'_>,
) -> Result<Option<(SymbolId, bool)>, Refusal> {
    let language = machine.language();
    let cursor = probe_req.cursor;
    let err_tok = probe_req.err_tok;
    let mut verified_sc_end = false;
    let sym_in = if err_tok.symbol == ERROR {
        let Some(probe) = input.recovery_token(probe_req.caller_state, cursor) else {
            work.require_checkpoint(cursor.pos as usize)?;
            return Ok(None);
        };
        work.require_checkpoint(cursor.pos as usize)?;
        let zw_layout = probe_req.sc_end
            && probe.token.start == probe.token.end
            && language.scanner.is_layout(probe.token.symbol);
        if probe.token.symbol == ERROR
            || probe.token.symbol == END
            || (!probe_req.sc_end && probe.token.start < err_tok.end)
            || (probe.token.end <= probe.token.start && !zw_layout)
        {
            return Ok(None);
        }
        if probe_req.sc_end
            && probe.token.start < err_tok.end
            && !clean_trial_completes(
                machine,
                input,
                probe_req.caller_id,
                cursor,
                probe,
                CleanTrialMode::AcceptCompleteOrSettle,
                work,
            )?
        {
            return Ok(None);
        }
        if probe_req.sc_end && probe.token.start < err_tok.end {
            verified_sc_end = true;
        }
        probe.token.symbol
    } else {
        err_tok.symbol
    };
    let Some(sym) =
        resume_lookahead(machine.language(), input, probe_req.caller_state, cursor, sym_in)
    else {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    };
    work.require_checkpoint(cursor.pos as usize)?;
    if sym == ERROR
        || (!probe_req.sc_end && sym == END)
        || (sym != err_tok.symbol
            && matches!(
                crate::parse::actions::action(machine.language(), probe_req.top_state, sym),
                Some(Action::Shift { extra: false, .. } | Action::Reduce { .. })
            ))
    {
        return Ok(None);
    }
    Ok(Some((sym, verified_sc_end)))
}

fn has_next_non_ws_line(source: &[u8], pos: u32) -> bool {
    source
        .get(pos as usize..)
        .and_then(|s| s.iter().position(|&c| c == b'\n').map(|i| &s[i + 1..]))
        .is_some_and(|rest| {
            rest.iter()
                .any(|&c| !matches!(c, b' ' | b'\t' | b'\n' | b'\r'))
        })
}

fn discarded_crosses_newline(
    language: &Language,
    source: &[u8],
    kept: StackValue,
    discarded: &[(StackId, StackValue)],
) -> Option<bool> {
    let disc_at = discarded
        .iter()
        .filter_map(|&(_, v)| {
            (v.span.1 > v.span.0 && !language.scanner.is_layout(v.symbol)).then_some(v.span.0)
        })
        .min()?;
    let valid = |p: u32| if (p as usize) <= source.len() { p } else { 0 };
    let a = valid(kept.span.1.saturating_sub(1).max(kept.span.0));
    let b = valid(disc_at);
    Some(source[a.min(b) as usize..a.max(b) as usize].contains(&b'\n'))
}

fn layout_probe_action_ok(
    language: &Language,
    state: StateId,
    tok: crate::lexer::Token,
) -> bool {
    let zw = tok.start == tok.end && language.scanner.is_layout(tok.symbol);
    (tok.end > tok.start || zw)
        && matches!(
            crate::parse::actions::action(language, state, tok.symbol),
            Some(Action::Reduce { .. } | Action::Shift { extra: false, .. })
        )
}

struct EndDiscardSpec {
    keep_non_extra: usize,
    cursor: ProbeCursor,
    sym: SymbolId,
    verified_sc_end: bool,
}

fn exhausted_caller_allows_end_discard(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    non_extra: &[(StackId, StackValue)],
    spec: EndDiscardSpec,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    if spec.verified_sc_end || spec.keep_non_extra <= 1 {
        return Ok(true);
    }
    let kept = non_extra[spec.keep_non_extra - 1].1;
    if discarded_crosses_newline(language, source, kept, &non_extra[spec.keep_non_extra..])
        != Some(false)
    {
        return Ok(true);
    }
    let has_next_line = has_next_non_ws_line(source, spec.cursor.pos);
    let (caller_id, caller_val) = non_extra[spec.keep_non_extra - 1];
    let caller_state = caller_val.state;
    let first = (spec.sym != END && spec.cursor.pos < input.end_byte() && has_next_line)
        .then(|| input.recovery_token(caller_state, spec.cursor))
        .flatten();
    if spec.sym != END && spec.cursor.pos < input.end_byte() && has_next_line {
        work.require_checkpoint(spec.cursor.pos as usize)?;
    }
    let Some(f) = first else {
        return Ok(false);
    };
    if !layout_probe_action_ok(language, caller_state, f.token) {
        return Ok(false);
    }
    clean_trial_completes(
        machine,
        input,
        caller_id,
        spec.cursor,
        f,
        CleanTrialMode::AcceptOrCompleteEntry,
        work,
    )
}

fn try_exhausted_error_caller(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    head: Head,
    observed_err: Option<Observation>,
    sc_end: bool,
    work: Work<'_>,
) -> Result<Option<ExhaustedOutcome>, Refusal> {
    let language = machine.language();
    if !language.scanner.has_layout() {
        return Ok(None);
    }
    let at = head.cursor;
    let pos = at.pos;
    if sc_end
        && language.scanner.has_dedent_eof()
        && source
            .get(pos as usize..)
            .unwrap_or(&[])
            .iter()
            .all(|&b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
    {
        return Ok(None);
    }
    let top_state = machine.arena.stack(head.stack).value.state;
    let non_extra = extract_stack_entries(machine, head.stack, true, pos, work)?;
    if non_extra.len() <= 2 {
        return Ok(None);
    }
    let min_keep = non_extra.len().saturating_sub(16).max(2);
    let mut cursor = at;
    for _step in 0..=if sc_end { 4 } else { 0 } {
        let next_unit = if sc_end {
            input.symbolic_observation(top_state, cursor, None, PublicState::default(), true)?
        } else {
            None
        };
        let err_tok = match (next_unit, observed_err) {
            (Some(unit), _) => unit.token,
            (None, Some(err_obs)) => err_obs.token,
            (None, None) => return Ok(None),
        };
        let at_end = err_tok.symbol == END
            || (err_tok.end == err_tok.start
                && machine.language().scanner.is_layout(err_tok.symbol));
        for keep_non_extra in (min_keep..non_extra.len()).rev() {
            work.require(cursor.pos as usize, 1)?;
            let (caller_id, caller_val) = non_extra[keep_non_extra - 1];
            let caller_state = caller_val.state;
            let Some((sym, verified_sc_end)) = resolve_exhausted_caller_sym(
                machine,
                input,
                CallerSymProbe {
                    caller_id,
                    caller_state,
                    cursor,
                    top_state,
                    err_tok,
                    sc_end,
                },
                work,
            )?
            else {
                continue;
            };
            if at_end
                && !exhausted_caller_allows_end_discard(
                    machine,
                    input,
                    source,
                    &non_extra,
                    EndDiscardSpec {
                        keep_non_extra,
                        cursor,
                        sym,
                        verified_sc_end,
                    },
                    work,
                )?
            {
                continue;
            }
            return Ok(Some(ExhaustedOutcome::WrapAndResume {
                reductions: if verified_sc_end {
                    complete_sole_prefix(machine, head, work)?
                } else {
                    Vec::new()
                },
                keep_non_extra,
                trim_top: 0,
                cursor,
            }));
        }
        if let Some(unit) = next_unit
            && unit.token.start == unit.token.end
            && unit.after.snapshot != cursor.snapshot
            && machine.language().scanner.is_layout(unit.token.symbol)
        {
            cursor = unit.after;
            continue;
        }
        break;
    }
    Ok(None)
}

fn try_exhausted_prefix(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    head: Head,
    include_exhausted: bool,
    work: Work<'_>,
) -> Result<Option<ExhaustedOutcome>, Refusal> {
    let language = machine.language();
    let at = head.cursor;
    let pos = at.pos;
    let top_node = machine.arena.stack(head.stack);
    let top = top_node.value;
    if top_node.height <= 2 && !language.symbol(top.symbol).is_some_and(|info| info.named) {
        return Ok(None);
    }
    if top.flags & FLAG_EXTRA != 0
        || top.contained_err
        || top.span.0 == top.span.1
        || top.span.1 != pos
        || !input.scanner_owns_recovery()
    {
        return Ok(None);
    }
    if !language
        .symbol(top.symbol)
        .is_some_and(|info| info.role == SymbolRole::External)
    {
        if include_exhausted {
            emit_exhausted(machine, head, pos, LawId::ExhaustedPrefixSkipRole, false);
        }
        return Ok(None);
    }
    let mut terminals = language
        .scanner
        .explicit_end_terminals(pos, include_exhausted, work)
        .filter(|&sym| {
            !language.is_visible(sym)
                && crate::parse::actions::action(language, top.state, sym).is_some()
        });
    let Some(symbol) = terminals.next() else {
        work.require_checkpoint(pos as usize)?;
        if include_exhausted {
            emit_exhausted(machine, head, pos, LawId::ExhaustedPrefixNoTerm, false);
        }
        return Ok(None);
    };
    if terminals.any(|other| other != symbol) {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(pos as usize)?;
    let Some((cur, ReduceStop::Shift { extra: false, .. }, _)) =
        reduce_until_symbol(machine, head, symbol, 192, false, work)?
    else {
        return Ok(None);
    };
    let Some(after) = input.recovery_missing(at, symbol) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    work.require_checkpoint(pos as usize)?;
    if after != at {
        return Ok(None);
    }
    if let RecoveryOutcome::Continue(inserted) =
        machine.apply(input, cur, Operator::InsertMissing(symbol))?
        && stack_accepts_end(machine, inserted, work)?
    {
        return Ok(Some(ExhaustedOutcome::PrefixHalt {
            head: inserted,
            after,
        }));
    }
    Ok(None)
}

fn try_exhausted_document(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    head: Head,
    work: Work<'_>,
) -> Result<Option<ExhaustedOutcome>, Refusal> {
    let language = machine.language();
    let at = head.cursor;
    let pos = at.pos;
    let Some(stack) = extract_stack_at_pos(machine, head, work)? else {
        return Ok(None);
    };
    let Some(((_, top), callers)) = stack.split_last() else {
        return Ok(None);
    };
    let Some((&(root_id, root), ancestors)) = callers.split_first() else {
        return Ok(None);
    };
    if callers.len() > 32
        || top.flags & FLAG_EXTRA != 0
        || top.contained_err
        || !language
            .symbol(top.symbol)
            .is_some_and(|info| info.role == SymbolRole::External)
    {
        return Ok(None);
    }
    let Some(span) = source.get(top.span.0 as usize..top.span.1 as usize) else {
        return Ok(None);
    };
    work.require(pos as usize, span.len())?;
    if !span.iter().any(|&b| matches!(b, b'\n' | b'\r')) {
        return Ok(None);
    }
    let Some(verdict) = input.scanner_end_at(at) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    work.require_checkpoint(pos as usize)?;
    let Some(fresh) = input.fresh_document(at) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    let Some(first) = input.recovery_token(root.state, fresh) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    work.require_checkpoint(pos as usize)?;
    let Some(padding) = source.get(pos as usize..first.token.start as usize) else {
        return Ok(None);
    };
    if !padding.is_empty() {
        work.require(pos as usize, padding.len())?;
        if !padding.iter().all(|&b| matches!(b, b' ' | b'\t')) {
            return Ok(None);
        }
    }
    if first.token.end <= first.token.start
        || !matches!(
            crate::parse::actions::action(language, root.state, first.token.symbol),
            Some(Action::Shift { extra: false, .. })
        )
    {
        return Ok(None);
    }
    let mut completed_prefix = false;
    for (index, &(anc_id, anc)) in ancestors.iter().enumerate() {
        work.require(pos as usize, 1)?;
        let anc_tok = input.recovery_token(anc.state, at);
        work.require_checkpoint(pos as usize)?;
        if let Some(look) = anc_tok
            && let Some(action) =
                crate::parse::actions::action(language, anc.state, look.token.symbol)
        {
            let shifted = stack.get(index + 2).is_some_and(|&(_, next)| {
                matches!(action, Action::Shift { state, extra: false } if next.state == state)
                    && next.symbol == look.token.symbol
                    && next.span.0 < next.span.1
                    && next.flags & FLAG_EXTRA == 0
                    && !next.contained_err
            });
            let same_span =
                (look.token.start, look.token.end) == (first.token.start, first.token.end);
            if look.token.end > pos && !(shifted && same_span) {
                return Ok(None);
            }
        }
        if !completed_prefix && machine.is_nonterminal_or_aux(anc.symbol) {
            let prefix_head = Head {
                stack: anc_id,
                ..head
            };
            if stack_accepts_end(machine, prefix_head, work)? {
                completed_prefix = true;
            } else if let Some((finished_head, _, _, _, _)) =
                after_inner_terminator(machine, prefix_head, verdict, work)?
                && stack_accepts_end(machine, finished_head, work)?
            {
                completed_prefix = true;
            }
        }
    }
    if completed_prefix {
        return Ok(Some(ExhaustedOutcome::NormalizedHalt));
    }
    let root_head = normal_head(root_id, fresh);
    let (end, stopped_at) = run_clean_trial(
        machine,
        input,
        root_head,
        Some(first),
        CleanTrialMode::AcceptClean,
        work,
    )?;
    if end == TrialEnd::Accepted {
        return Ok(Some(ExhaustedOutcome::NormalizedWrapAndResume {
            cursor: fresh,
        }));
    }
    if let Some(stopped) = stopped_at
        && stopped.pos > pos
        && input.scanner_end_at(stopped).is_some()
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(Some(ExhaustedOutcome::NormalizedHalt));
    }
    work.require_checkpoint(pos as usize)?;
    Ok(None)
}

fn try_exhausted_line_forest(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    head: Head,
    work: Work<'_>,
) -> Result<Option<ExhaustedOutcome>, Refusal> {
    let at = head.cursor;
    let pos = at.pos;
    if !input.scanner_ended_before_line_tail(at) {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(pos as usize)?;
    let reductions = complete_sole_prefix(machine, head, work)?;
    if reductions.is_empty() {
        return Ok(None);
    }
    let mut root_id = head.stack;
    while let Some(p) = machine.arena.stack(root_id).parent {
        work.require(pos as usize, 1)?;
        root_id = p;
    }
    let root_state = machine.arena.stack(root_id).value.state;
    if let Some(fresh) = input.fresh_document(at)
        && let Some(first) = input.recovery_token(root_state, fresh)
        && first.token.end > first.token.start
    {
        work.require_checkpoint(pos as usize)?;
        let root_head = normal_head(root_id, fresh);
        let (end, _) = run_clean_trial(
            machine,
            input,
            root_head,
            Some(first),
            CleanTrialMode::AcceptClean,
            work,
        )?;
        if end == TrialEnd::Accepted {
            return Ok(Some(ExhaustedOutcome::WrapAndResume {
                reductions,
                keep_non_extra: 1,
                trim_top: 0,
                cursor: fresh,
            }));
        }
    }
    work.require_checkpoint(pos as usize)?;
    Ok(Some(ExhaustedOutcome::ReduceAndHalt { reductions }))
}

fn try_exhausted_quote_caller(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    head: Head,
    work: Work<'_>,
) -> Result<Option<ExhaustedOutcome>, Refusal> {
    let language = machine.language();
    let at = head.cursor;
    let pos = at.pos;
    let Some(stack) = extract_stack_at_pos(machine, head, work)? else {
        return Ok(None);
    };
    let Some(&(_, top)) = stack.last() else {
        return Ok(None);
    };
    let facts = language.recovery_facts();
    let opener_closer = |sym: SymbolId| machine.paired_closer(sym).or_else(|| facts.inferred_closer(sym));
    let mut keep = stack.len();
    for &(_, slot) in stack.iter().rev().take(32) {
        work.require(pos as usize, 1)?;
        let zero_hidden = slot.span.0 == slot.span.1
            && (slot.visible_weight == 0 || language.scanner.is_layout(slot.symbol));
        if slot.flags & FLAG_EXTRA != 0
            || slot.contained_err
            || (slot.span.0 >= slot.span.1 && !zero_hidden)
        {
            return Ok(None);
        }
        keep -= 1;
        if machine.is_quote_terminal(slot.symbol) || opener_closer(slot.symbol).is_some() {
            break;
        }
    }
    let closes_onto = |machine: &mut Machine<'_>,
                       open: StackValue,
                       prior_id: StackId,
                       syms: &[SymbolId]|
     -> Result<bool, Refusal> {
        for &sym in syms {
            work.require(pos as usize, 1)?;
            if let Some((fin, lhs, rhs, _, _)) = after_inner_terminator(machine, head, sym, work)? {
                let fin_node = machine.arena.stack(fin.stack);
                if rhs.first() == Some(&open.symbol)
                    && (language.grammar_is_visible(lhs)
                        || language.is_visible(lhs)
                        || language.is_named(lhs))
                    && fin_node.parent == Some(prior_id)
                    && fin_node.value.span == (open.span.0, pos)
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    };
    if keep < 2 {
        return Ok(None);
    }
    let open = stack[keep].1;
    let paired_closer = machine.paired_closer(open.symbol).or_else(|| facts.inferred_closer(open.symbol));
    let is_quote = machine.is_quote_terminal(open.symbol);
    if (!is_quote && paired_closer.is_none()) || input.scanner_end_at(at).is_none() {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(pos as usize)?;
    if stack.len() > keep + 1 {
        let close_syms: Vec<SymbolId> = if let Some(c) = paired_closer {
            vec![c]
        } else {
            let mut syms = Vec::new();
            for (sym, _) in language.table.action_cells(top.state) {
                work.require(pos as usize, 1)?;
                if machine.is_quote_terminal(sym) {
                    syms.push(sym);
                }
            }
            syms
        };
        if !closes_onto(machine, open, stack[keep - 1].0, &close_syms)? {
            return Ok(None);
        }
    }
    let Some((cand_idx, prior_depth)) =
        probe_exhausted_ancestor_caller(machine, input, source, &stack, keep, at, work)?
    else {
        return Ok(None);
    };
    let mut trim_top = 0usize;
    if cand_idx + 1 == keep {
        for &(_, slot) in stack[keep + 1..].iter().rev() {
            let Some(bytes) = source.get(slot.span.0 as usize..slot.span.1 as usize) else {
                break;
            };
            work.require(pos as usize, bytes.len())?;
            if slot.visible_weight != 0
                || !bytes.iter().all(|&b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                break;
            }
            trim_top += 1;
        }
    }
    Ok(Some(ExhaustedOutcome::WrapAndResume {
        reductions: Vec::new(),
        keep_non_extra: prior_depth,
        trim_top,
        cursor: at,
    }))
}

fn probe_exhausted_ancestor_caller(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    stack: &[(StackId, StackValue)],
    upper: usize,
    at: ProbeCursor,
    work: Work<'_>,
) -> Result<Option<(usize, usize)>, Refusal> {
    let language = machine.language();
    let pos = at.pos;
    let has_next_line = has_next_non_ws_line(source, pos);
    for cand_idx in (1..upper).rev().take(SUMMARY_DEPTH) {
        work.require(pos as usize, 1)?;
        let (prior_id, prior) = stack[cand_idx];
        if prior.flags & FLAG_EXTRA != 0 || prior.contained_err {
            break;
        }
        let prior_depth = machine.arena.stack(prior_id).depth_non_extra;
        let Some(first) = input.recovery_token(prior.state, at) else {
            work.require_checkpoint(pos as usize)?;
            continue;
        };
        work.require_checkpoint(pos as usize)?;
        if !layout_probe_action_ok(language, prior.state, first.token) {
            continue;
        }
        let zero_width_layout = first.token.start == first.token.end
            && language.scanner.is_layout(first.token.symbol);
        if zero_width_layout
            && !has_next_line
            && cand_idx > 0
            && discarded_crosses_newline(language, source, prior, &stack[cand_idx + 1..])
                == Some(false)
        {
            continue;
        }
        if clean_trial_completes(
            machine,
            input,
            prior_id,
            at,
            first,
            CleanTrialMode::AcceptCompleteOrSettle,
            work,
        )? {
            return Ok(Some((cand_idx, prior_depth)));
        }
    }
    Ok(None)
}

fn complete_sole_prefix(
    machine: &mut Machine<'_>,
    mut head: Head,
    work: Work<'_>,
) -> Result<Vec<Action>, Refusal> {
    let language = machine.language();
    let pos = head.cursor.pos;
    let mut reductions = Vec::new();
    for _ in 0..32 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(head.stack).value.state;
        let sole = crate::parse::actions::only_reduction(
            language,
            st,
            pos,
            work.control(),
            Phase::Recover,
            |a, b| crate::parse::actions::same_node(language, a, b),
        );
        work.require_checkpoint(pos as usize)?;
        let Some(act) = sole else { break };
        let Some(next) = machine.apply_potential_reduce(head, act)? else {
            break;
        };
        reductions.push(act);
        head = next;
    }
    Ok(reductions)
}

/// When an error island skipped a single grouping closer immediately adjacent to the stack top
/// and observed the next token across a line break of pure separators, advance the cursor past
/// the hidden padding terminal if no captured past shifts it as syntax.
pub(in crate::parse::recovery) fn closer_padding_cursor(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    frontier: &Frontier,
    look: Observation,
    work: Work<'_>,
) -> Result<Option<ProbeCursor>, Refusal> {
    let cursor = frontier.head.cursor;
    let start = look.token.start;
    let active_island = match frontier.head.phase {
        HeadPhase::ErrorMode(island) => island,
        _ => return Ok(None),
    };
    if start <= cursor.pos
        || look.at_end()
        || look.after.snapshot != cursor.snapshot
        || frontier.island_skips != 1
    {
        return Ok(None);
    }
    let skipped = match frontier.head.journal {
        Some(jid) => match machine.arena.journal(jid).step {
            Step::Skip {
                look: sk,
                island,
                extra: false,
            } if island == active_island
                && sk.after == cursor
                && sk.after.snapshot == frontier.island_origin.snapshot
                && sk.token.end == cursor.pos
                && sk.token.start < sk.token.end
                && machine.is_closer_symbol(sk.token.symbol) =>
            {
                sk
            }
            _ => return Ok(None),
        },
        None => return Ok(None),
    };
    let top = machine.arena.stack(frontier.head.stack).value;
    let is_trivia = top.span.1 == skipped.token.start
        && input.shifted_line_break(cursor.pos, start)
        && input.separator_span(cursor.pos, start);
    work.require_checkpoint(cursor.pos as usize)?;
    if !is_trivia {
        return Ok(None);
    }
    let padding = input.recovery_token(top.state, cursor);
    work.require_checkpoint(cursor.pos as usize)?;
    let Some(padding) = padding else {
        return Ok(None);
    };
    let token = padding.token;
    let language = machine.language();
    if padding.after.snapshot != cursor.snapshot
        || token.start != cursor.pos
        || token.end <= cursor.pos
        || token.end > start
        || language.is_visible(token.symbol)
        || !language
            .symbol(token.symbol)
            .is_some_and(|info| info.role == SymbolRole::Terminal)
    {
        return Ok(None);
    }
    for past in &frontier.pasts {
        work.require(cursor.pos as usize, 1)?;
        let st = machine.arena.stack(past.stack).value.state;
        if language
            .table
            .actions(st, token.symbol)
            .iter()
            .any(|action| matches!(action, Action::Shift { extra: false, .. }))
        {
            return Ok(None);
        }
    }
    Ok(Some(ProbeCursor {
        pos: start,
        ..cursor
    }))
}

/// After skipping a layout close (`crossed_layout`), prefer the unprojected raw document root
/// (`empty_end_return`) ahead of deeper or projected callers.
pub(in crate::parse::recovery) fn rotate_crossed_layout_root(
    machine: &Machine<'_>,
    frontier: &Frontier,
    targets: &mut [ReturnTarget],
    work: Work<'_>,
) -> Result<(), Refusal> {
    if !frontier.island_crossings.layout || frontier.head.in_extra() {
        return Ok(());
    }
    work.require(frontier.head.cursor.pos as usize, targets.len())?;
    let language = machine.language();
    if let Some(raw) = targets.iter().position(|target| {
        target.is_empty_root
            && is_empty_end_return(machine, target.state)
            && frontier.pasts.get(target.past_idx).is_some_and(|past| {
                let top_state = machine.arena.stack(past.stack).value.state;
                let projected_doc = language.table.actions(top_state, END) == [Action::Accept]
                    && past.stack != frontier.head.stack;
                past.cursor == frontier.head.cursor && !projected_doc
            })
    }) {
        targets[..=raw].rotate_right(1);
    }
    Ok(())
}

type UnprojectedReturn = (Head, u32, u32, u32, PastTag);

/// Prefer an unprojected sibling past with strictly higher dynamic precedence when a unary-projected
/// EOF return reaches the same caller at the exact same repair cost.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn prefer_unprojected_eof_past(
    machine: &mut Machine<'_>,
    source: &[u8],
    work: Work<'_>,
    frontier: &Frontier,
    pasts_slice: &[Head],
    target: ReturnTarget,
    base_past: Head,
    base_tag: PastTag,
    candidate_cost: u32,
) -> Result<Option<UnprojectedReturn>, Refusal> {
    if frontier.head.in_extra() || target.past_idx >= frontier.pasts.len() || pasts_slice.len() < 2
    {
        return Ok(None);
    }
    let pos = frontier.head.cursor.pos;
    let active_island = match frontier.head.phase {
        HeadPhase::ErrorMode(id) => Some(id),
        _ => None,
    };
    let strip_skips =
        |arena: &Arena<'_, Step>, mut jid: Option<JournalId>| -> Result<Option<JournalId>, Refusal> {
            while let Some(id) = jid {
                work.require(pos as usize, 1)?;
                let node = arena.journal(id);
                if matches!(node.step, Step::Skip { island, .. } if Some(island) == active_island)
                {
                    jid = node.parent;
                } else {
                    break;
                }
            }
            Ok(jid)
        };
    let proj_tail = strip_skips(&machine.arena, base_past.journal)?;
    let mut unary_ancestors: Vec<Option<JournalId>> = Vec::new();
    let mut cur = proj_tail;
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(id);
        if matches!(
            node.step,
            Step::Reduce {
                action: Action::Reduce { child_count: 1, .. },
                ..
            }
        ) {
            unary_ancestors.push(node.parent);
            cur = node.parent;
        } else {
            break;
        }
    }
    if unary_ancestors.is_empty() {
        return Ok(None);
    }
    let proj_height = machine.arena.stack(base_past.stack).height;
    let caller_height = machine.arena.stack(target.caller).height;
    if caller_height >= proj_height {
        return Ok(None);
    }
    for (orig_idx, &orig) in pasts_slice.iter().enumerate() {
        work.require(pos as usize, 1)?;
        if orig_idx == target.past_idx {
            continue;
        }
        let Some(&orig_tag) = frontier.past_tags.get(orig_idx) else {
            continue;
        };
        if orig_tag.owner != base_tag.owner
            || orig.dynamic <= base_past.dynamic
            || machine.arena.stack(orig.stack).height != proj_height
        {
            continue;
        }
        let orig_tail = strip_skips(&machine.arena, orig.journal)?;
        if !unary_ancestors.contains(&orig_tail) {
            continue;
        }
        let mut scan = Some(orig.stack);
        let mut orig_caller = None;
        while let Some(id) = scan {
            work.require(pos as usize, 1)?;
            let node = machine.arena.stack(id);
            if node.height == caller_height {
                orig_caller = Some(id);
                break;
            }
            scan = node.parent;
        }
        let Some(orig_caller) = orig_caller else {
            continue;
        };
        if machine.arena.stack(orig_caller).depth_non_extra < orig_tag.floor_depth {
            continue;
        }
        if !stacks_match(
            machine,
            Some(orig_caller),
            Some(target.caller),
            true,
            pos,
            work,
        )? {
            continue;
        }
        if let Some((orig_ret, orig_cost, orig_pop, orig_start)) = machine
            .return_with_island_unchecked(
                source,
                orig,
                orig_caller,
                frontier.cost,
                frontier.island_span,
                frontier.island_trees,
            )?
            && orig_cost == candidate_cost
        {
            return Ok(Some((orig_ret, orig_cost, orig_pop, orig_start, orig_tag)));
        }
    }
    Ok(None)
}

pub(in crate::parse::recovery) fn receives_layout_boundary(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    target_state: StateId,
    cursor: ProbeCursor,
    look: Observation,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let observed = input.observe_at(target_state, cursor, Phase::Recover);
    machine.work().require_checkpoint(cursor.pos as usize)?;
    let Some((token, after)) = observed else {
        return Ok(false);
    };
    let closes_scope = token.start == cursor.pos
        && token.end == cursor.pos
        && after.pos == cursor.pos
        && language.scanner.is_layout_continuation(token.symbol)
        && input.closes_scanner_scope(cursor, after);
    Ok(((token, after) == (look.token, look.after) || closes_scope)
        && matches!(
            language.table.actions(target_state, token.symbol),
            [Action::Shift { extra: false, .. }]
        ))
}

/// An optional paired group at EOF can be discarded when its caller already owns a complete
/// EOF continuation.
pub(in crate::parse::recovery) fn eof_return_from_optional_group(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    base_past: Head,
    caller: StackId,
    cursor: ProbeCursor,
    look: Observation,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let operand = machine.arena.stack(caller).value;
    if operand.flags & FLAG_EXTRA != 0
        || operand.contained_err
        || operand.span.0 >= operand.span.1
    {
        return Ok(false);
    }
    let Some(suffix) = extract_stack_until(machine, base_past.stack, caller, cursor.pos, work)?
    else {
        return Ok(false);
    };
    let Some((open, tail)) = suffix.split_first() else {
        return Ok(false);
    };
    let Some(last) = tail.last() else {
        return Ok(false);
    };
    let language = machine.language();
    let facts = language.recovery_facts();
    let Some(closer) = clean_shifted_opener(machine, operand.state, *open, true, true)
        .filter(|_| facts.is_opener(open.symbol) && last.span.1 == cursor.pos)
    else {
        return Ok(false);
    };
    if tail.iter().any(|v| {
        v.flags & FLAG_EXTRA != 0
            || v.contained_err
            || v.span.0 >= v.span.1
            || v.symbol == closer
    }) {
        return Ok(false);
    }
    if !observes_held(input, operand.state, cursor, (look.token, look.after), work)? {
        return Ok(false);
    }
    let caller_head = Head {
        stack: caller,
        ..base_past
    };
    stack_accepts_end(machine, caller_head, work)
}

pub(in crate::parse::recovery) fn retain_physical_end(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &Frontier,
    live: &[Frontier],
    head: &mut Head,
) -> Result<(), Refusal> {
    let Some(look) = source.head.look else {
        return Ok(());
    };
    let work = machine.work();
    let cursor = source.head.cursor;
    let token = look.token;
    let after = look.after;
    if token.symbol != END
        || cursor.pos >= after.pos
        || head.cursor != cursor
        || head.look.is_some()
        || head.in_extra()
        || token.start != after.pos
        || token.end != after.pos
        || after.pos != input.end_byte()
        || after.snapshot != cursor.snapshot
        || !input.separator_span(cursor.pos, after.pos)
    {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(());
    }
    work.require_checkpoint(cursor.pos as usize)?;
    let top = machine.arena.stack(head.stack).value;
    let state = top.state;
    let padding = input.recovery_token(state, cursor);
    work.require_checkpoint(cursor.pos as usize)?;
    if !padding.is_some_and(|probe| {
        probe.token.symbol != END
            && probe.token.start < probe.token.end
            && probe.token.end <= token.end
            && probe.after.snapshot == cursor.snapshot
    }) {
        return Ok(());
    }
    if source.island_skips > 0 {
        work.require(cursor.pos as usize, live.len())?;
        if live.iter().any(|peer| {
            peer.owner == source.owner
                && matches!(peer.head.phase, HeadPhase::Normal)
                && peer.head.cursor == source.island_origin
        }) {
            return Ok(());
        }
    }
    let confirmed = input.recovery_token(state, after);
    work.require_checkpoint(cursor.pos as usize)?;
    if !confirmed.is_some_and(|probe| (probe.token, probe.after) == (token, after)) {
        return Ok(());
    }
    if stack_accepts_end(machine, *head, work)? {
        let lex_mode = machine.language().table.modes(state).map_or(0, |(m, _)| m);
        head.cursor = after;
        head.look = Some(Observation {
            token,
            after,
            provenance: ObsOrigin::StateLexer(lex_mode),
            receiver: state,
            origin: top.public,
            keyword_fallback: None,
        });
    }
    Ok(())
}

struct LineCompetitorProbe {
    cursor: ProbeCursor,
    target_state: StateId,
    held: (crate::lexer::Token, ProbeCursor),
    reduction: Action,
}

fn line_boundary_insertion_competitor(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    ins: &Frontier,
    probe: LineCompetitorProbe,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = probe.cursor.pos;
    let language = machine.language();
    let next_st = machine.arena.stack(ins.head.stack).value.state;
    let obs_next = input.observe_at(next_st, probe.cursor, Phase::Recover);
    work.require_checkpoint(pos as usize)?;
    let Some((boundary, after)) = obs_next else {
        return Ok(false);
    };
    if after != probe.cursor
        || (boundary.start, boundary.end) != (pos, pos)
        || !language.scanner.is_line_boundary(boundary.symbol, pos, work)
        || crate::parse::actions::action(language, next_st, boundary.symbol)
            != Some(probe.reduction)
    {
        return Ok(false);
    }
    work.require_checkpoint(pos as usize)?;
    Ok(observes_held(input, probe.target_state, probe.cursor, probe.held, work)?
        && machine.apply_potential_reduce(ins.head, probe.reduction)?.is_some())
}

struct AliasedCompetitorProbe {
    base_past: Head,
    target: ReturnTarget,
    production: u32,
    child_count: u16,
    held: (crate::lexer::Token, ProbeCursor),
}

fn aliased_handle_insertion_competitor(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    ins: Head,
    probe: AliasedCompetitorProbe,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let next_st = machine.arena.stack(ins.stack).value.state;
    let Some(rule) = language.productions.get(probe.production as usize) else {
        return Ok(false);
    };
    let Some((_, popped_caller, slice)) =
        machine.reduce_handle_summary(ins, probe.child_count)?
    else {
        return Ok(false);
    };
    let popped_depth = machine.arena.stack(popped_caller).depth_non_extra;
    let caller_depth = machine.arena.stack(probe.target.caller).depth_non_extra;
    if popped_depth < caller_depth {
        return Ok(false);
    }
    let non_extra: Vec<StackValue> = slice
        .iter()
        .copied()
        .filter(|v| v.flags & FLAG_EXTRA == 0)
        .collect();
    if !rule
        .rhs
        .iter()
        .copied()
        .eq(non_extra.iter().map(|v| v.symbol))
        || !rule.children.iter().zip(non_extra.iter()).any(|(step, v)| {
            v.span.0 < v.span.1
                && step.alias.is_some_and(|alias| {
                    language.public_symbol(alias) != language.public_symbol(v.symbol)
                })
        })
    {
        return Ok(false);
    }
    if !observes_held(
        input,
        probe.target.state,
        probe.base_past.cursor,
        probe.held,
        work,
    )? || !observes_held(input, next_st, probe.base_past.cursor, probe.held, work)?
    {
        return Ok(false);
    }
    let caller_head = Head {
        stack: probe.target.caller,
        ..probe.base_past
    };
    Ok(stack_accepts_end(machine, caller_head, work)?
        && !stack_accepts_end(machine, ins, work)?)
}

/// EOF insertion competitor: handles (1) a scanner zero-width line boundary that advances the
/// newly inserted EOF head by one reduction at the same cursor, and (2) an aliased non-empty
/// handle reduction whose returned caller accepts `END` while the inserted head does not.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn eof_insertion_competitor(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    peer: InsertedPeer,
    live: &[Frontier],
    error_idx: usize,
    base_past: Head,
    target: ReturnTarget,
    empty_end: bool,
    look: Observation,
    work: Work<'_>,
) -> Result<Option<(usize, u32, u32)>, Refusal> {
    let Some(raw) = live.get(error_idx) else {
        return Ok(None);
    };
    let Some(ins) = live.get(peer.host_idx) else {
        return Ok(None);
    };
    if ins.in_error()
        || ins.head.cursor != raw.head.cursor
        || raw.head.journal.is_some()
        || raw.island_skips != 0
        || base_past.stack != peer.pre_stack
        || base_past.cursor != raw.head.cursor
    {
        return Ok(None);
    }
    let Some(jid) = ins.head.journal else {
        return Ok(None);
    };
    let jnode = machine.arena.journal(jid);
    if !matches!(jnode.step, Step::Missing { .. }) || jnode.parent.is_some() {
        return Ok(None);
    }
    let pos = raw.head.cursor.pos;
    if !extract_stack_until(machine, base_past.stack, target.caller, pos, work)?
        .is_some_and(|slots| slots.iter().all(|v| !v.contained_err))
    {
        return Ok(None);
    }
    let language = machine.language();
    let next_st = machine.arena.stack(ins.head.stack).value.state;
    let reds = machine.potential_reductions(next_st)?;
    let [
        reduction @ Action::Reduce {
            production,
            child_count,
        },
    ] = reds
    else {
        return Ok(None);
    };
    let held = (look.token, look.after);
    if *child_count == 1
        && empty_end
        && look.token.start > pos
        && language.table.actions(next_st, END).is_empty()
        && line_boundary_insertion_competitor(
            machine,
            input,
            ins,
            LineCompetitorProbe {
                cursor: raw.head.cursor,
                target_state: target.state,
                held,
                reduction: *reduction,
            },
            work,
        )?
    {
        return Ok(Some((peer.host_idx, ins.nodes.saturating_add(1), 0)));
    }
    if machine.state_has_shift(next_st)? || *child_count < 2 {
        return Ok(None);
    }
    if aliased_handle_insertion_competitor(
        machine,
        input,
        ins.head,
        AliasedCompetitorProbe {
            base_past,
            target,
            production: *production,
            child_count: *child_count,
            held,
        },
        work,
    )? {
        return Ok(Some((peer.host_idx, 0, 0)));
    }
    Ok(None)
}

fn extract_enclosed_chain(
    machine: &Machine<'_>,
    start: Option<JournalId>,
    root: Option<JournalId>,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Vec<Action>, usize)>, Refusal> {
    let (reached, chain) = journal_reduce_actions(machine, start, root, 32, false, pos, work)?;
    if !reached || chain.len() < 2 {
        return Ok(None);
    }
    let Some(closed) = chain
        .iter()
        .position(|a| matches!(a, Action::Reduce { child_count: 2.., .. }))
    else {
        return Ok(None);
    };
    let all_unary = |s: &[Action]| {
        s.iter()
            .all(|a| matches!(a, Action::Reduce { child_count: 1, .. }))
    };
    if closed == 0 || !all_unary(&chain[..closed]) || !all_unary(&chain[closed + 1..]) {
        return Ok(None);
    }
    Ok(Some((chain, closed)))
}

fn replay_twin_enclosed_chain(
    machine: &mut Machine<'_>,
    primary_head: Head,
    twin_head: Head,
    chain: &[Action],
) -> Result<Option<(Head, Head)>, Refusal> {
    let mut left = primary_head;
    let mut right = twin_head;
    right.look = primary_head.look;
    for &action in chain {
        let Action::Reduce { child_count, .. } = action else {
            return Ok(None);
        };
        if machine.arena.stack(left.stack).value.state
            != machine.arena.stack(right.stack).value.state
        {
            return Ok(None);
        }
        let (Some((_, _, ls)), Some((_, _, rs))) = (
            machine.reduce_handle_summary(left, child_count)?,
            machine.reduce_handle_summary(right, child_count)?,
        ) else {
            return Ok(None);
        };
        let same = ls.len() == rs.len() && ls.iter().zip(&rs).all(|(&a, &b)| same_stack_slot(a, b));
        if (child_count == 1) != same {
            return Ok(None);
        }
        let (Some(nl), Some(nr)) = (
            machine.apply_potential_reduce(left, action)?,
            machine.apply_potential_reduce(right, action)?,
        ) else {
            return Ok(None);
        };
        left = nl;
        right = nr;
    }
    Ok(Some((left, right)))
}

/// When an equal-cost merged twin shares the same paused frontier as `primary`, any potential
/// reduction past whose multi-child reduction encloses their diverged handles to identical
/// reduced stacks inherits the twin's persistent journal.
pub(in crate::parse::recovery) fn bind_completed_pasts(
    machine: &mut Machine<'_>,
    primary: &Frontier,
    twin: &Frontier,
    pasts: &mut [Head],
    work: Work<'_>,
) -> Result<(), Refusal> {
    if primary.owner != twin.owner
        || primary.swapped_at_merge
        || primary.head.cursor != twin.head.cursor
        || primary.head.in_extra()
        || twin.head.in_extra()
        || primary.cost != twin.cost
        || primary.head.dynamic != twin.head.dynamic
    {
        return Ok(());
    }
    let pos = primary.head.cursor.pos;
    let prim_vals = extract_stack_values(machine, primary.head.stack, pos, work)?;
    let twin_vals = extract_stack_values(machine, twin.head.stack, pos, work)?;
    for past in pasts.iter_mut() {
        let Some((chain, closed)) =
            extract_enclosed_chain(machine, past.journal, primary.head.journal, pos, work)?
        else {
            continue;
        };
        let Some((left, mut right)) =
            replay_twin_enclosed_chain(machine, primary.head, twin.head, &chain)?
        else {
            continue;
        };
        let lv = extract_stack_values(machine, left.stack, pos, work)?;
        let rv = extract_stack_values(machine, right.stack, pos, work)?;
        let pv = extract_stack_values(machine, past.stack, pos, work)?;
        let stacks_equal = lv.len() == rv.len()
            && lv.len() == pv.len()
            && lv.iter().zip(&rv).all(|(&a, &b)| same_stack_slot(a, b))
            && lv.iter().zip(&pv).all(|(&a, &b)| same_stack_slot(a, b));
        if !stacks_equal {
            continue;
        }
        let tail = &chain[closed + 1..];
        let owns_return = tail.is_empty()
            || lv.split_last().is_some_and(|(top, below)| {
                top.flags & FLAG_EXTRA == 0
                    && top.contained_err
                    && below.iter().enumerate().all(|(i, slot)| {
                        !slot.contained_err
                            || (slot.span.1 <= top.span.0
                                && prim_vals.get(i).is_some_and(|&p| same_stack_slot(p, *slot))
                                && twin_vals.get(i).is_some_and(|&t| same_stack_slot(t, *slot)))
                    })
            });
        if owns_return {
            right.phase = past.phase;
            *past = right;
        }
    }
    Ok(())
}
