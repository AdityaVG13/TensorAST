//! Universal EOF terminator, hidden-unit owner, witness, and closer-replacement gates.
//! Layer 2 of `eof/*` above `primitives` and `gates`.

use super::super::machine::{
    Head, Machine, ObsOrigin, Observation, Operator, RecoveryOutcome, StackId, StackValue,
};
use super::gates::{
    EofMissingCtx, EofSlotKind, after_inner_terminator, enclosing_unmatched_closer,
    has_self_nested_caller_chain, resolve_materialized_end_cell,
};
use super::primitives::{
    ReduceStop, apply_reduce_or_potential, completes_accepting_document, extract_stack_entries,
    observes_held, reduce_until_symbol, stack_accepts_end, stacks_match, top_non_extra,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, SymbolId, SymbolRole};
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

struct CloserSlotCheck<'a> {
    after: Head,
    alt_lhs: SymbolId,
    alt_rhs: &'a [SymbolId],
    observed_end: u32,
    alt_pre_reduces: &'a [Action],
    scanner_closes: bool,
}

struct CloserExtrasProbe {
    alt_terminal: SymbolId,
    observed_end: u32,
    scanner_changed: bool,
    scanner_closes: bool,
}

struct ListExtensionProbe<'a> {
    tail: StackValue,
    probe: Head,
    closed: Head,
    closed_rhs: &'a [SymbolId],
    word: SymbolId,
    pos: u32,
}

/// True when `lhs -> [operand, _]` is merely a postfix extension of the already-valid top symbol.
fn postfix_extension(
    machine: &Machine<'_>,
    initial: Head,
    lhs: SymbolId,
    rhs: &[SymbolId],
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some((_, [operand])) = rhs.split_last() else {
        return Ok(false);
    };
    let pos = initial.cursor.pos;
    let Some((_, _, top_val)) = top_non_extra(machine, initial.stack, pos, work)? else {
        return Ok(false);
    };
    let orig_sym = top_val.symbol;
    let mut reaches_lhs = false;
    let mut reaches_orig = false;
    let mut pending = vec![*operand];
    let mut seen = Vec::new();
    while let Some(sym) = pending.pop() {
        work.require(pos as usize, seen.len().saturating_add(1))?;
        reaches_lhs |= sym == lhs;
        reaches_orig |= sym == orig_sym;
        if reaches_lhs && reaches_orig {
            return Ok(true);
        }
        if seen.contains(&sym) {
            continue;
        }
        seen.push(sym);
        for prod in machine.productions_of(sym) {
            work.require(pos as usize, 1)?;
            if let [child] = prod.rhs.as_ref() {
                pending.push(*child);
            }
        }
    }
    Ok(false)
}

/// A shiftless completion-only closer state coalesced by `PublicState` cannot borrow an outer
/// `END` reduction when it sits inside an unclosed outer group of the same closer, has no valid
/// external scanner tokens, and closing that outer group reduces the exact same nonterminal.
fn self_nested_shiftless_caller(
    machine: &mut Machine<'_>,
    probe: Head,
    reduced: Head,
    reduction: Action,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let top_val = machine.arena.stack(probe.stack).value;
    let closer = top_val.symbol;
    if machine.state_has_shift(top_val.state)? {
        return Ok(false);
    }
    let table = &machine.language().table;
    if let Some(valid) = table
        .modes(top_val.state)
        .and_then(|(_, ext_mode)| table.valid_externals(ext_mode))
    {
        work.require(pos as usize, valid.len())?;
        if valid.iter().any(|&is_valid| is_valid) {
            return Ok(false);
        }
    }
    let Action::Reduce { production, .. } = reduction else {
        return Ok(false);
    };
    let Some(donor_lhs) = machine
        .language()
        .productions
        .get(production as usize)
        .map(|rule| rule.lhs)
    else {
        return Ok(false);
    };
    if enclosing_unmatched_closer(machine, Some(reduced.stack), true, false, pos, work)?
        != Some(closer)
    {
        return Ok(false);
    }
    let Some((
        _,
        ReduceStop::Shift {
            state: outer_close,
            extra: false,
        },
        _,
    )) = reduce_until_symbol(machine, reduced, closer, 32, true, work)?
    else {
        return Ok(false);
    };
    let language = machine.language();
    Ok(machine.potential_reductions(outer_close)?.iter().any(|act| {
        matches!(act, Action::Reduce { production, .. } if language
            .productions
            .get(*production as usize)
            .is_some_and(|rule| rule.lhs == donor_lhs))
    }))
}

/// A borrowed closer can reduce its own group without taking the held EOF. In that case an
/// earlier caller that finishes before the enclosing opener owns the boundary, provided it
/// acquires the same scanner observation.
pub(super) fn earlier_eof_caller_accepts(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    probe: Head,
    reduction: Action,
    from: ProbeCursor,
    failed: Observation,
) -> Result<bool, Refusal> {
    let pos = from.pos;
    let Some(reduced) = machine.apply_potential_reduce(probe, reduction)? else {
        return Ok(false);
    };
    if stack_accepts_end(machine, reduced, work)? {
        return Ok(false);
    }
    if self_nested_shiftless_caller(machine, probe, reduced, reduction, pos, work)? {
        return Ok(true);
    }
    let closer = machine.arena.stack(probe.stack).value.symbol;
    if enclosing_unmatched_closer(machine, Some(reduced.stack), true, false, pos, work)?
        != Some(closer)
        && has_self_nested_caller_chain(machine, reduced, pos, work)?
    {
        return Ok(true);
    }
    let entries = extract_stack_entries(machine, reduced.stack, false, pos, work)?;
    if entries.len() <= 3 {
        return Ok(false);
    }
    let held = Some((failed.token, failed.after));
    for at in (2..entries.len() - 1).rev() {
        work.require(pos as usize, 1)?;
        let open = entries[at].1;
        let (caller_id, caller) = entries[at - 1];
        let language = machine.language();
        let end_action = crate::parse::actions::action(language, caller.state, END);
        if open.flags & FLAG_EXTRA != 0
            || open.span.0 >= open.span.1
            || !machine.is_paired_opener(open.symbol)
            || !language.table.actions(caller.state, open.symbol).contains(
                &Action::Shift {
                    state: open.state,
                    extra: false,
                },
            )
        {
            continue;
        }
        let Some(Action::Reduce {
            production,
            child_count: 1..,
        }) = end_action
        else {
            continue;
        };
        let Some(initial_lhs) = language
            .productions
            .get(production as usize)
            .map(|rule| rule.lhs)
        else {
            continue;
        };
        if !language.grammar_is_visible(initial_lhs)
            || !stack_accepts_end(
                machine,
                Head {
                    stack: caller_id,
                    ..reduced
                },
                work,
            )?
        {
            continue;
        }
        let observed = input.observe_at(caller.state, from, Phase::Recover);
        work.require_checkpoint(pos as usize)?;
        let Some((seen, after)) = observed else {
            continue;
        };
        if Some((seen, after)) == held {
            return Ok(true);
        }
        if seen.start >= pos
            && after.pos == seen.end
            && after.pos <= failed.token.start
            && after.snapshot == from.snapshot
            && machine.language().table.actions(caller.state, seen.symbol)
                == end_action.as_slice()
            && input.shifted_line_break(seen.start, seen.end)
        {
            let second = input.observe_at(caller.state, after, Phase::Recover);
            work.require_checkpoint(after.pos as usize)?;
            if second == held {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Walk transparent hidden 1-child unit states from `probe` to `owner` and verify `owner`
/// reduces. Returns `Some((walked_unit, owner_state))` when admitted, or `None` when rejected.
pub(super) fn walk_hidden_unit_owner(
    machine: &mut Machine<'_>,
    mut probe: Head,
    slot_kind: EofSlotKind,
    work: Work<'_>,
) -> Result<Option<(bool, StateId)>, Refusal> {
    let mut walked = false;
    for _ in 0..32 {
        work.require(probe.cursor.pos as usize, 1)?;
        let st = machine.arena.stack(probe.stack).value.state;
        let language = machine.language();
        let mut found: Option<Action> = None;
        let mut valid_hidden = true;
        for (_, cell) in language.table.action_cells(st) {
            for &action in cell {
                work.require(probe.cursor.pos as usize, 1)?;
                match action {
                    Action::Shift { extra: true, .. } => {}
                    Action::Reduce { child_count: 1, .. }
                        if found.is_none_or(|prev| {
                            crate::parse::actions::same_node(language, prev, action)
                        }) =>
                    {
                        found = Some(action);
                    }
                    _ => {
                        valid_hidden = false;
                        break;
                    }
                }
            }
            if !valid_hidden {
                break;
            }
        }
        let Some(only @ Action::Reduce { production, .. }) = found.filter(|_| valid_hidden) else {
            break;
        };
        let is_hidden_unit = language.productions.get(production as usize).is_some_and(|rule| {
            !language.grammar_is_visible(rule.lhs)
                && !language.is_supertype(rule.lhs)
                && rule.plain_step(0)
                && !machine.is_aliased_step(rule.lhs)
        });
        if !is_hidden_unit {
            break;
        }
        let Some(next) = machine.apply_potential_reduce(probe, only)? else {
            return Ok(None);
        };
        probe = next;
        walked = true;
    }
    let owner = machine.arena.stack(probe.stack).value.state;
    if !walked {
        return Ok(Some((false, owner)));
    }
    let look_sym = match slot_kind {
        EofSlotKind::ScannerBoundary(sym, _) => sym,
        _ => END,
    };
    let owner_reduces = matches!(
        crate::parse::actions::action(machine.language(), owner, look_sym),
        Some(Action::Reduce { .. })
    ) || (slot_kind.is_end_slot() && machine.potential_reductions(owner)?.len() == 1);
    work.require_checkpoint(probe.cursor.pos as usize)?;
    Ok(owner_reduces.then_some((true, owner)))
}

/// Verify that a scanner-changing or scanner-boundary continuation reaches `Accept`
/// strictly via compiled table actions / `caller_end_reduction`.
pub(super) fn scanner_continuation_accepts(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    mut probe: Head,
    slot_kind: EofSlotKind,
) -> Result<bool, Refusal> {
    let mut first_hint = match slot_kind {
        EofSlotKind::ScannerBoundary(_, red)
        | EofSlotKind::Caller(red)
        | EofSlotKind::Shared(red) => Some(red),
        _ => None,
    };
    for _ in 0..24 {
        work.require(probe.cursor.pos as usize, 1)?;
        let top = machine.arena.stack(probe.stack).value;
        let st = top.state;
        let act = match machine.actions(st, probe.look) {
            [only] => {
                first_hint = None;
                Some(*only)
            }
            _ => {
                if let Some(a) = first_hint.take() {
                    Some(a)
                } else {
                    resolve_materialized_end_cell(
                        machine,
                        st,
                        top.public,
                        probe,
                        probe.cursor.pos,
                        work,
                    )?
                }
            }
        };
        match act {
            Some(Action::Accept) => return Ok(true),
            Some(a @ Action::Reduce { .. }) => {
                let Some(next) = apply_reduce_or_potential(machine, input, probe, a)? else {
                    return Ok(false);
                };
                if completes_accepting_document(machine, next.stack)? {
                    return Ok(true);
                }
                probe = next;
            }
            Some(Action::Deferred { .. }) => {
                if let Some(alts) = machine.deferred_actions(st, probe.look, probe.cursor.pos)? {
                    let alts: Vec<Action> = alts.to_vec();
                    if alts.iter().any(|a| matches!(a, Action::Accept)) {
                        return Ok(true);
                    }
                    let mut stepped = None;
                    for alt in alts {
                        if let Action::Reduce { child_count: 1.., .. } = alt
                            && let Some(next) = machine.apply_potential_reduce(probe, alt)?
                        {
                            stepped = Some(next);
                            break;
                        }
                    }
                    if let Some(next) = stepped {
                        probe = next;
                        continue;
                    }
                }
                return Ok(false);
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// Check whether a speculative EOF word insertion only repeats the failed LR stack while
/// keeping cursor and scanner checkpoint fixed.
pub(super) fn returns_to_failed_end(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    probe: Head,
    past: Head,
    failed: Observation,
) -> Result<bool, Refusal> {
    let cursor = past.cursor;
    let pos = cursor.pos;
    let past_node = machine.arena.stack(past.stack);
    let leaf = past_node.value;
    if leaf.flags & FLAG_EXTRA != 0 || leaf.span != (pos, pos) {
        return Ok(false);
    }
    let target = machine.arena.stack(probe.stack).value.state;
    let seen = input.recovery_token(target, cursor);
    work.require_checkpoint(pos as usize)?;
    let Some(seen) = seen else {
        return Ok(false);
    };
    if seen.after != cursor
        || seen.token.symbol != leaf.symbol
        || seen.token.symbol == END
        || seen.token.start != pos
        || seen.token.end != pos
    {
        return Ok(false);
    }
    let Some(prefix_id) = past_node.parent else {
        return Ok(false);
    };
    let prefix_depth = machine.arena.stack(prefix_id).depth_non_extra;
    let prefix_state = machine.arena.stack(prefix_id).value.state;
    let Some((
        cur,
        ReduceStop::Shift {
            state: shifted,
            extra: false,
        },
        _,
    )) = reduce_until_symbol(machine, probe, seen.token.symbol, 32, true, work)?
    else {
        return Ok(false);
    };
    if shifted != leaf.state {
        return Ok(false);
    }
    let cur_node = machine.arena.stack(cur.stack);
    if cur_node.depth_non_extra != prefix_depth
        || cur_node.value.state != prefix_state
        || !machine.language().table.actions(shifted, END).is_empty()
    {
        return Ok(false);
    }
    let re_end = input
        .recovery_token(shifted, cursor)
        .or_else(|| input.recovery_error(cursor, true, Some(shifted)));
    work.require_checkpoint(pos as usize)?;
    Ok(re_end.is_some_and(|e| (e.token, e.after) == (failed.token, failed.after)))
}

/// Lexer-mode EOF witness gate: when `target` is in a different lexer mode than `origin`,
/// verify that `target` can actually witness `END` (or qualifies for closer / lexical-unit fallback).
pub(super) fn eof_witness_valid(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    slot_kind: EofSlotKind,
    failed: Observation,
) -> Result<Option<Option<Observation>>, Refusal> {
    let language = machine.language();
    let origin = machine.arena.stack(ctx.past.stack).value.state;
    let top_val = machine.arena.stack(probe.stack).value;
    let target = top_val.state;
    if language.table.modes(target) == language.table.modes(origin) {
        return Ok(Some(None));
    }
    let pos = ctx.pre_shift.cursor.pos;
    let witnessed = input.recovery_token(target, probe.cursor);
    work.require_checkpoint(pos as usize)?;
    if let Some(tok) = witnessed {
        if tok.token.symbol != END
            && tok.token.symbol != ERROR
            && matches!(
                machine
                    .language()
                    .table
                    .actions(target, tok.token.symbol)
                    .first(),
                Some(Action::Shift { .. })
            )
        {
            let lex_mode = machine.language().table.modes(target).map_or(0, |(m, _)| m);
            let obs = Observation {
                token: tok.token,
                after: tok.after,
                provenance: ObsOrigin::StateLexer(lex_mode),
                receiver: target,
                origin: top_val.public,
                keyword_fallback: None,
            };
            return Ok(Some(Some(obs)));
        }
        return Ok(Some(None));
    }
    if ctx.scanner_changed {
        return Ok(None);
    }
    if machine.is_closer_symbol(ctx.symbol) {
        return Ok(Some(None));
    }
    let end_byte = input.end_byte();
    let sep_end = input.separator_end(pos);
    work.require_checkpoint(pos as usize)?;
    if sep_end != end_byte || failed.token.start != end_byte {
        return Ok(None);
    }
    let pre_top = machine.arena.stack(ctx.pre_shift.stack).value;
    let completed_prefix = ctx
        .pre_shift_reduces
        .iter()
        .any(|a| matches!(a, Action::Reduce { child_count: 2.., .. }));
    let sole_at_target = crate::parse::actions::only_reduction(
        machine.language(),
        target,
        pos,
        work.control(),
        Phase::Recover,
        |a, b| crate::parse::actions::same_node(machine.language(), a, b),
    );
    work.require_checkpoint(pos as usize)?;
    let lexical_unit = pre_top.state == origin
        && pre_top.flags & FLAG_EXTRA == 0
        && pre_top.span.1 == pos
        && language.grammar_is_visible(pre_top.symbol)
        && !machine.is_nonterminal_or_aux(pre_top.symbol)
        && input.eof_after_observed_syntax(pre_top.span.0, pre_top.span.1)
        && matches!(
            sole_at_target,
            Some(Action::Reduce {
                production,
                child_count: 1,
            }) if language.productions.get(production as usize).is_some_and(|r| {
                language.grammar_is_visible(r.lhs) || language.is_supertype(r.lhs)
            })
        );
    let shared_unit = completed_prefix
        && slot_kind.is_shared()
        && sole_at_target
            .is_some_and(|step| crate::parse::actions::transparent_unit(machine.language(), step))
        && pre_top.flags & FLAG_EXTRA == 0
        && !pre_top.contained_err
        && pre_top.span.0 < pre_top.span.1
        && pre_top.span.1 == pos
        && (machine.language().grammar_is_visible(pre_top.symbol)
            || machine.language().is_supertype(pre_top.symbol))
        && input.eof_after_observed_syntax(pre_top.span.0, pre_top.span.1);
    work.require_checkpoint(pos as usize)?;
    if !lexical_unit && !shared_unit {
        return Ok(None);
    }
    let err_obs = input.recovery_error(probe.cursor, true, Some(target));
    work.require_checkpoint(pos as usize)?;
    Ok(err_obs
        .is_some_and(|p| (p.token, p.after) == (failed.token, failed.after))
        .then_some(None))
}

/// Both paths retain the same clean trailing extras; return `(observed, receiver)` stripped of
/// those matching extras so `same_closer_slot_simple` compares the parser-only terminator at
/// `observed_end`.
fn closer_body_before_extras(
    machine: &Machine<'_>,
    initial: Head,
    expected: Head,
    probe: CloserExtrasProbe,
    work: Work<'_>,
) -> Result<Option<(Head, Head)>, Refusal> {
    if (probe.scanner_changed && !probe.scanner_closes)
        || machine
            .language()
            .symbol(probe.alt_terminal)
            .is_none_or(|s| s.role == SymbolRole::External)
    {
        return Ok(None);
    }
    let pos = initial.cursor.pos;
    let mut extras = Vec::new();
    let mut obs_id = initial.stack;
    loop {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(obs_id);
        if node.value.flags & FLAG_EXTRA == 0 {
            break;
        }
        extras.push(node.value);
        let Some(p) = node.parent else {
            return Ok(None);
        };
        obs_id = p;
    }
    if extras.is_empty() {
        return Ok(None);
    }
    let mut retained = Vec::with_capacity(extras.len());
    let mut rec_id = expected.stack;
    for _ in 0..extras.len() {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(rec_id);
        retained.push(node.value);
        let Some(p) = node.parent else {
            return Ok(None);
        };
        rec_id = p;
    }
    let before = machine.arena.stack(obs_id).value;
    let after = machine.arena.stack(rec_id).value;
    if after.flags & FLAG_EXTRA != 0
        || before.span.1 != probe.observed_end
        || !extras.iter().zip(&retained).all(|(prior, kept)| {
            prior.span.0 >= probe.observed_end
                && prior.span.0 < prior.span.1
                && !prior.contained_err
                && prior.state == before.state
                && kept.state == after.state
                && prior.symbol == kept.symbol
                && prior.span == kept.span
                && (prior.flags & FLAG_EXTRA) == (kept.flags & FLAG_EXTRA)
                && prior.contained_err == kept.contained_err
        })
    {
        return Ok(None);
    }
    let mut observed = initial;
    observed.stack = obs_id;
    observed.cursor.pos = probe.observed_end;
    let mut receiver = expected;
    receiver.stack = rec_id;
    Ok(Some((observed, receiver)))
}

/// True when `check.after` reduces on `ctx.symbol` back to the exact same `(state, symbol, span)`
/// and caller depth as `ctx.pre_shift`.
fn same_closer_slot_simple(
    machine: &mut Machine<'_>,
    ctx: &EofMissingCtx<'_>,
    check: &CloserSlotCheck<'_>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut after = check.after;
    let mut expected_head = ctx.pre_shift;
    let mut projected_reduces: Option<Vec<Action>> = None;
    if machine.arena.stack(expected_head.stack).value.flags & FLAG_EXTRA != 0 {
        let [_, alt_terminal] = *check.alt_rhs else {
            return Ok(false);
        };
        let Some((observed, receiver)) = closer_body_before_extras(
            machine,
            ctx.past,
            expected_head,
            CloserExtrasProbe {
                alt_terminal,
                observed_end: check.observed_end,
                scanner_changed: ctx.scanner_changed,
                scanner_closes: check.scanner_closes,
            },
            work,
        )?
        else {
            return Ok(false);
        };
        let Some((proj_after, proj_lhs, proj_rhs, _, proj_pre)) =
            after_inner_terminator(machine, observed, alt_terminal, work)?
        else {
            return Ok(false);
        };
        if proj_lhs != check.alt_lhs || proj_rhs.as_slice() != check.alt_rhs {
            return Ok(false);
        }
        after = proj_after;
        expected_head = receiver;
        projected_reduces = Some(proj_pre);
    }
    let eff_alt_pre = projected_reduces.as_deref().unwrap_or(check.alt_pre_reduces);
    let language = machine.language();
    let chosen = ctx.symbol;
    let goal_node = machine.arena.stack(expected_head.stack);
    let goal = goal_node.value;
    let goal_depth = goal_node.depth_non_extra;
    let after_node = machine.arena.stack(after.stack);
    let body = after_node.value;
    let Some(&last_before) = ctx.pre_shift_reduces.last() else {
        return Ok(false);
    };
    let wider = after_node.depth_non_extra > goal_depth
        || !matches!(last_before, Action::Reduce { child_count: 1, .. });
    if wider && body.span.0 == body.span.1 {
        return Ok(false);
    }
    let transparent = !language.is_visible(chosen) && !language.grammar_is_visible(chosen);
    let hides_roles =
        !transparent && !check.scanner_closes && !language.grammar_is_visible(goal.symbol);
    let adds_roles = |action: Action| -> bool {
        let Action::Reduce {
            production,
            child_count: 2..,
        } = action
        else {
            return false;
        };
        let Some(rule) = language.productions.get(production as usize) else {
            return false;
        };
        language.grammar_is_visible(rule.lhs) && rule.children.iter().any(|c| c.field != 0)
    };
    let common = if projected_reduces.is_some() {
        ctx.pre_shift_reduces
            .iter()
            .zip(
                eff_alt_pre
                    .iter()
                    .filter(|a| matches!(a, Action::Reduce { child_count: 1.., .. })),
            )
            .take_while(|(a, b)| a == b)
            .count()
    } else {
        0
    };
    let differing_prefix = &ctx.pre_shift_reduces[common..];
    if wider && hides_roles {
        work.require(after.cursor.pos as usize, differing_prefix.len())?;
        if differing_prefix.iter().copied().any(adds_roles) {
            return Ok(false);
        }
    }
    let mut cur = after;
    for _ in 0..32 {
        work.require(cur.cursor.pos as usize, 1)?;
        let node = machine.arena.stack(cur.stack);
        if node.depth_non_extra < goal_depth {
            return Ok(false);
        }
        if node.depth_non_extra == goal_depth
            && node.value.state == goal.state
            && node.value.symbol == goal.symbol
            && node.value.span == goal.span
        {
            return Ok(true);
        }
        let st = node.value.state;
        let Some(step @ Action::Reduce { child_count, .. }) =
            crate::parse::actions::action(machine.language(), st, chosen)
        else {
            return Ok(false);
        };
        if !transparent
            && child_count != 1
            && (node.depth_non_extra == goal_depth || (hides_roles && adds_roles(step)))
        {
            return Ok(false);
        }
        let Some(next) = machine.apply_potential_reduce(cur, step)? else {
            return Ok(false);
        };
        cur = next;
    }
    Ok(false)
}

/// True when `chosen` already reaches a sibling reduction over the same observed handle without
/// inserting the competing terminator.
fn completes_handle_without_terminator(
    machine: &mut Machine<'_>,
    past: Head,
    chosen: SymbolId,
    rhs: &[SymbolId],
    after_depth: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some((_, handle)) = rhs.split_last() else {
        return Ok(false);
    };
    if handle.len() < 2 {
        return Ok(false);
    }
    let mut cur = past;
    for _ in 0..32 {
        work.require(cur.cursor.pos as usize, 1)?;
        let st = machine.arena.stack(cur.stack).value.state;
        let Some(
            step @ Action::Reduce {
                production,
                child_count,
            },
        ) = crate::parse::actions::action(machine.language(), st, chosen)
        else {
            return Ok(false);
        };
        let Some(next) = machine.apply_potential_reduce(cur, step)? else {
            return Ok(false);
        };
        let next_depth = machine.arena.stack(next.stack).depth_non_extra;
        if usize::from(child_count) == handle.len()
            && next_depth == after_depth
            && machine
                .language()
                .productions
                .get(production as usize)
                .is_some_and(|rule| rule.rhs.as_ref() == handle)
        {
            return Ok(true);
        }
        if next_depth < after_depth {
            return Ok(false);
        }
        cur = next;
    }
    Ok(false)
}

/// Extract `(operand_slot, owner_lhs)` when `probe` completes a 2-child production on `END`.
fn binary_completion_operand(
    machine: &Machine<'_>,
    probe: Head,
    work: Work<'_>,
) -> Result<Option<(StackValue, SymbolId)>, Refusal> {
    let language = machine.language();
    let pos = probe.cursor.pos;
    let target = machine.arena.stack(probe.stack).value.state;
    let Some(Action::Reduce {
        production,
        child_count: 2,
    }) = crate::parse::actions::action(language, target, END)
    else {
        return Ok(None);
    };
    let Some(owner) = language.productions.get(production as usize).map(|r| r.lhs) else {
        return Ok(None);
    };
    let mut cur = Some(probe.stack);
    let mut seen = 0usize;
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            seen += 1;
            if seen == 2 {
                return Ok((node.value.span.0 < node.value.span.1).then_some((node.value, owner)));
            }
        }
        cur = node.parent;
    }
    Ok(None)
}

/// Check if another visible terminal finishes an already-started non-optional inner production
/// before `ctx.symbol` can close or resume.
pub(super) fn required_terminator(
    machine: &mut Machine<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    slot_kind: EofSlotKind,
    work: Work<'_>,
) -> Result<Option<SymbolId>, Refusal> {
    let chosen = ctx.symbol;
    let pos = ctx.past.cursor.pos;
    let operand = binary_completion_operand(machine, probe, work)?;
    let direct_closed = match slot_kind.first_reduction() {
        Some(red @ Action::Reduce { child_count: 2.., .. }) => {
            machine.apply_potential_reduce(probe, red)?.map(|h| {
                let n = machine.arena.stack(h.stack);
                (n.value.symbol, n.depth_non_extra, n.value.span.0)
            })
        }
        _ => None,
    };
    let past_top = machine.arena.stack(ctx.past.stack).value;
    let mut symbols = Vec::new();
    for (sym, _) in machine.language().table.action_cells(past_top.state) {
        work.require(pos as usize, 1)?;
        if sym != chosen
            && sym != END
            && !machine.language().scanner.is_suppress(sym)
            && (machine.language().is_visible(sym) || machine.language().grammar_is_visible(sym))
        {
            symbols.push(sym);
        }
    }
    for sym in symbols {
        work.require(pos as usize, 1)?;
        let Some((after, lhs, rhs, observed_end, alt_pre_reduces)) =
            after_inner_terminator(machine, ctx.past, sym, work)?
        else {
            continue;
        };
        if let Some((direct_sym, direct_depth, direct_start)) = direct_closed {
            let after_node = machine.arena.stack(after.stack);
            if after_node.value.symbol == direct_sym
                && after_node.depth_non_extra == direct_depth
                && after_node.value.span.0 == direct_start
            {
                continue;
            }
        }
        if rhs.as_slice() == [past_top.symbol, sym]
            && past_top.span == (pos, pos)
            && !past_top.contained_err
            && past_top.flags & FLAG_EXTRA == 0
            && ctx.pre_shift_reduces.is_empty()
            && !ctx.scanner_changed
            && stack_accepts_end(machine, probe, work)?
        {
            continue;
        }
        if let Some((op_val, owner)) = operand
            && rhs.len() == 2
        {
            let top_non_extra = top_non_extra(machine, after.stack, pos, work)?.map(|(_, _, v)| v);
            if top_non_extra.is_some_and(|s| s.span == (op_val.span.0, pos))
                && after_inner_terminator(machine, after, chosen, work)?
                    .is_some_and(|(_, next_lhs, next_rhs, _, _)| {
                        next_lhs == owner && next_rhs.len() == 2
                    })
            {
                continue;
            }
        }
        if rhs.len() == 2 {
            let scanner_closes = ctx.scanner_changed && stack_accepts_end(machine, probe, work)?;
            let check = CloserSlotCheck {
                after,
                alt_lhs: lhs,
                alt_rhs: &rhs,
                observed_end,
                alt_pre_reduces: &alt_pre_reduces,
                scanner_closes,
            };
            if same_closer_slot_simple(machine, ctx, &check, work)? {
                continue;
            }
        }
        let is_opt = {
            let language = machine.language();
            let prefix = &rhs[..rhs.len() - 1];
            (prefix == [lhs] && !language.grammar_is_visible(lhs))
                || machine
                    .productions_of(lhs)
                    .any(|o| o.rhs.as_ref() == prefix || o.rhs.is_empty())
        };
        if is_opt || postfix_extension(machine, ctx.past, lhs, &rhs, work)? {
            continue;
        }
        let after_node = machine.arena.stack(after.stack);
        let after_st = after_node.value.state;
        let chosen_still_expected = matches!(
            crate::parse::actions::action(machine.language(), after_st, chosen),
            Some(Action::Shift { extra: false, .. } | Action::Reduce { .. })
        );
        if chosen_still_expected
            && !completes_handle_without_terminator(
                machine,
                ctx.past,
                chosen,
                &rhs,
                after_node.depth_non_extra,
                work,
            )?
            && !extends_same_list(
                machine,
                &ListExtensionProbe {
                    tail: past_top,
                    probe,
                    closed: after,
                    closed_rhs: &rhs,
                    word: chosen,
                    pos,
                },
                work,
            )?
        {
            return Ok(Some(sym));
        }
    }
    Ok(None)
}

/// A word may extend a list of plain lexical items after its observed separator when closing
/// either reading reaches the same group and caller.
fn extends_same_list(
    machine: &mut Machine<'_>,
    req: &ListExtensionProbe<'_>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let [.., previous, separator, end_token] = req.closed_rhs else {
        return Ok(false);
    };
    let language = machine.language();
    if language.lexer.word != Some(req.word)
        || req.tail.flags & FLAG_EXTRA != 0
        || req.tail.span.0 >= req.tail.span.1
        || req.tail.symbol != *separator
    {
        return Ok(false);
    }
    let plain_word = |lhs: SymbolId| -> bool {
        language.productions.iter().any(|rule| {
            rule.lhs == lhs && rule.rhs.as_ref() == [req.word] && rule.plain_step(0)
        })
    };
    let repeated_word = || -> bool {
        language
            .symbol(*previous)
            .is_some_and(|info| info.role == SymbolRole::Auxiliary)
            && language.productions.iter().any(|rule| {
                let [split, item] = rule.rhs.as_ref() else {
                    return false;
                };
                *split == *separator
                    && rule.plain_step(0)
                    && rule.plain_step(1)
                    && plain_word(*item)
            })
    };
    work.require(req.pos as usize, language.productions.len().min(64))?;
    if !plain_word(*previous) && !repeated_word() {
        return Ok(false);
    }
    let Some((extended, _, _, _, _)) =
        after_inner_terminator(machine, req.probe, *end_token, work)?
    else {
        return Ok(false);
    };
    let c_node = machine.arena.stack(req.closed.stack);
    let e_node = machine.arena.stack(extended.stack);
    if (c_node.value.state, c_node.value.symbol, c_node.value.span)
        != (e_node.value.state, e_node.value.symbol, e_node.value.span)
        || c_node.depth_non_extra != e_node.depth_non_extra
    {
        return Ok(false);
    }
    stacks_match(machine, c_node.parent, e_node.parent, false, req.pos, work)
}

/// Close a group whose lone observed leaf can be the body or start a header, when both
/// paths return the same visible group to the same caller and only the body path accepts
/// held EOF with one closer insertion.
pub(in crate::parse::recovery) fn leaf_body_closer(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    past: Head,
    failed: Observation,
    work: Work<'_>,
) -> Result<Option<(SymbolId, Head)>, Refusal> {
    if failed.token.symbol != END {
        return Ok(None);
    }
    let pos = past.cursor.pos;
    let leaf_node = machine.arena.stack(past.stack);
    let Some(open_id) = leaf_node.parent else {
        return Ok(None);
    };
    let open_node = machine.arena.stack(open_id);
    if open_node.parent.is_none() {
        return Ok(None);
    }
    let (open, leaf) = (open_node.value, leaf_node.value);
    let language = machine.language();
    if open.flags & FLAG_EXTRA != 0
        || leaf.flags & FLAG_EXTRA != 0
        || open.contained_err
        || leaf.contained_err
        || open.span.1 <= open.span.0
        || leaf.span.1 <= leaf.span.0
        || leaf.span.1 != pos
        || !machine.is_paired_opener(open.symbol)
        || machine.is_nonterminal_or_aux(leaf.symbol)
        || !language.table.actions(open.state, leaf.symbol).contains(
            &Action::Shift {
                state: leaf.state,
                extra: false,
            },
        )
    {
        return Ok(None);
    }
    let Some(closer) = machine.paired_closer(open.symbol) else {
        return Ok(None);
    };
    let mut pre = past;
    for _ in 0..16 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(pre.stack).value.state;
        match crate::parse::actions::action(machine.language(), st, closer) {
            Some(act @ Action::Reduce { child_count: 1, .. }) => {
                let Some(next) = machine.apply_potential_reduce(pre, act)? else {
                    return Ok(None);
                };
                pre = next;
            }
            Some(Action::Shift {
                state: target,
                extra: false,
            }) if target != st => break,
            _ => return Ok(None),
        }
    }
    let RecoveryOutcome::Continue(inserted) =
        machine.apply(input, pre, Operator::InsertMissing(closer))?
    else {
        return Ok(None);
    };
    if inserted.cursor != past.cursor
        || machine.arena.stack(inserted.stack).depth_non_extra
            != machine.arena.stack(past.stack).depth_non_extra + 1
    {
        return Ok(None);
    }
    let target = machine.arena.stack(inserted.stack).value.state;
    if !observes_held(input, target, past.cursor, (failed.token, failed.after), work)? {
        return Ok(None);
    }
    let Some(finish @ Action::Reduce { child_count: 3, .. }) =
        crate::parse::actions::action(machine.language(), target, END)
    else {
        return Ok(None);
    };
    let Some(completed) = machine.apply_potential_reduce(inserted, finish)? else {
        return Ok(None);
    };
    let body_node = machine.arena.stack(completed.stack);
    let body = body_node.value;
    let body_parent = body_node.parent;
    if body.span != (open.span.0, pos)
        || !machine.language().grammar_is_visible(body.symbol)
        || !stack_accepts_end(machine, completed, work)?
    {
        return Ok(None);
    }
    let mut leaf_syms = Vec::new();
    for (sym, _) in machine.language().table.action_cells(leaf.state) {
        work.require(pos as usize, 1)?;
        if sym != closer
            && sym != END
            && !machine.language().scanner.is_suppress(sym)
            && machine.language().is_visible(sym)
        {
            leaf_syms.push(sym);
        }
    }
    for sym in leaf_syms {
        work.require(pos as usize, 1)?;
        let Some((header, header_lhs, header_rhs, header_obs_end, _)) =
            after_inner_terminator(machine, past, sym, work)?
        else {
            continue;
        };
        let header_val = machine.arena.stack(header.stack).value;
        if header_rhs.len() != 2
            || machine.language().grammar_is_visible(header_lhs)
            || header_obs_end != leaf.span.1
            || header_val.span.0 != leaf.span.0
        {
            continue;
        }
        let Some((alternate, _, _, _, _)) = after_inner_terminator(machine, header, closer, work)?
        else {
            continue;
        };
        let alt_node = machine.arena.stack(alternate.stack);
        if (alt_node.value.state, alt_node.value.symbol, alt_node.value.span)
            == (body.state, body.symbol, body.span)
            && alt_node.parent == body_parent
        {
            return Ok(Some((closer, inserted)));
        }
    }
    Ok(None)
}

fn trailing_clean_state(
    machine: &Machine<'_>,
    stack: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<StateId>, Refusal> {
    let head_val = machine.arena.stack(stack).value;
    let mut scan = Some(stack);
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        let v = n.value;
        if v.state != head_val.state || v.contained_err || v.span.0 >= v.span.1 {
            return Ok(None);
        }
        if v.flags & FLAG_EXTRA == 0 {
            return Ok(Some(head_val.state));
        }
        scan = n.parent;
    }
    Ok(Some(head_val.state))
}

fn probe_long_word_closer(
    machine: &mut Machine<'_>,
    word_probe: Head,
    closer: SymbolId,
    short_id: u32,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut cur = word_probe;
    for _ in 0..16 {
        work.require(cur.cursor.pos as usize, 1)?;
        let top = machine.arena.stack(cur.stack).value;
        if top.flags & FLAG_EXTRA != 0 || top.span != (pos, pos) {
            break;
        }
        let Some(
            long @ Action::Reduce {
                production: long_id,
                child_count: long_count,
            },
        ) = crate::parse::actions::action(machine.language(), top.state, closer)
        else {
            break;
        };
        let language = machine.language();
        let short_rule = &language.productions[short_id as usize];
        let long_rule = &language.productions[long_id as usize];
        if short_rule.lhs == long_rule.lhs
            && short_rule.dynamic_precedence == long_rule.dynamic_precedence
            && usize::from(long_count) == short_rule.children.len() + 1
            && long_rule.children.starts_with(&short_rule.children)
        {
            return Ok(true);
        }
        if crate::parse::actions::transparent_unit(language, long)
            && let Some(next) = machine.apply_potential_reduce(cur, long)?
        {
            cur = next;
            continue;
        }
        break;
    }
    Ok(false)
}

fn shift_word_closer_after_short(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    past: Head,
    closer: SymbolId,
    short: Action,
    work: Work<'_>,
) -> Result<Option<Head>, Refusal> {
    let Some((
        pre,
        ReduceStop::Shift {
            state: target,
            extra: false,
        },
        first_pre,
    )) = reduce_until_symbol(machine, past, closer, 24, true, work)?
    else {
        return Ok(None);
    };
    if first_pre != Some(short) || target == machine.arena.stack(pre.stack).value.state {
        return Ok(None);
    }
    if let RecoveryOutcome::Continue(ins) =
        machine.apply(input, pre, Operator::InsertMissing(closer))?
    {
        return Ok(Some(ins));
    }
    Ok(None)
}

/// The word would extend a production whose shorter form can already reduce on a closer
/// (either grouping closer or external closer). Directly prove and return the replacement
/// closer head (including `close_before_outer_terminal`), regardless of `SymbolId` order.
pub(super) fn try_optional_word_closer(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    past: Head,
    word_probe: Head,
    failed: Observation,
    work: Work<'_>,
) -> Result<Option<(SymbolId, Head, Option<Head>)>, Refusal> {
    if failed.token.symbol != END || failed.after.pos != input.end_byte() {
        return Ok(None);
    }
    let pos = past.cursor.pos;
    let Some(past_st) = trailing_clean_state(machine, past.stack, pos, work)? else {
        return Ok(None);
    };
    let mut closers: Vec<(SymbolId, Action, bool)> = Vec::new();
    for (sym, actions) in machine.language().table.action_cells(past_st) {
        work.require(pos as usize, 1)?;
        let external = machine
            .language()
            .symbol(sym)
            .is_some_and(|info| info.role == SymbolRole::External);
        if (external || machine.is_closer_symbol(sym))
            && let [short @ Action::Reduce { child_count: 2.., .. }] = actions
        {
            closers.push((sym, *short, external));
        }
    }
    if closers.is_empty() {
        return Ok(None);
    }
    let held = (failed.token, failed.after);
    for (closer, short, external) in closers {
        work.require(pos as usize, 1)?;
        let Action::Reduce {
            production: short_id,
            ..
        } = short
        else {
            continue;
        };
        if !probe_long_word_closer(machine, word_probe, closer, short_id, pos, work)? {
            continue;
        }
        let Some(mut ins) =
            shift_word_closer_after_short(machine, input, past, closer, short, work)?
        else {
            continue;
        };
        ins.look = Some(failed);
        let target = machine.arena.stack(ins.stack).value.state;
        let scanner_close = ins.cursor != past.cursor
            && input.closes_scanner_scope(past.cursor, ins.cursor)
            && scanner_continuation_accepts(
                machine,
                input,
                work,
                ins,
                EofSlotKind::DirectEnd(None),
            )?;
        if scanner_close {
            return Ok(Some((closer, ins, None)));
        }
        if ins.cursor == past.cursor {
            if observes_held(input, target, past.cursor, held, work)?
                && stack_accepts_end(machine, ins, work)?
            {
                return Ok(Some((closer, ins, None)));
            }
            if !external
                && let Some((_, outer_head)) =
                    close_before_outer_terminal(machine, input, ins, closer, failed, work)?
            {
                return Ok(Some((closer, ins, Some(outer_head))));
            }
        }
    }
    Ok(None)
}

fn outer_group_opener_matches(
    machine: &Machine<'_>,
    stack: StackId,
    child_count: u16,
    closer: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if child_count < 2 {
        return Ok(false);
    }
    let mut scan = Some(stack);
    let mut remaining = usize::from(child_count);
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.value.flags & FLAG_EXTRA == 0 {
            remaining -= 1;
            if remaining == 0 {
                let open = n.value;
                return Ok(open.span.0 < open.span.1
                    && !open.contained_err
                    && machine.paired_closer(open.symbol) == Some(closer));
            }
        }
        scan = n.parent;
    }
    Ok(false)
}

fn follow_outer_terminal(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe: Head,
    closer: SymbolId,
    outer_sym: SymbolId,
    work: Work<'_>,
) -> Result<Option<(Action, Head)>, Refusal> {
    let pos = probe.cursor.pos;
    let mut cur = probe;
    let mut first_red: Option<Action> = None;
    let mut projected = false;
    for _ in 0..24 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(cur.stack).value.state;
        match machine.language().table.actions(st, outer_sym) {
            [
                act @ Action::Reduce {
                    production,
                    child_count,
                },
            ] => {
                let act = *act;
                let language = machine.language();
                if first_red.is_none() {
                    if !outer_group_opener_matches(
                        machine,
                        cur.stack,
                        *child_count,
                        closer,
                        pos,
                        work,
                    )? {
                        return Ok(None);
                    }
                    first_red = Some(act);
                } else if projected
                    && *child_count > 1
                    && language
                        .productions
                        .get(*production as usize)
                        .is_some_and(|r| language.grammar_is_visible(r.lhs))
                {
                    return Ok(None);
                }
                projected |= crate::parse::actions::transparent_unit(language, act);
                let Some(next) = machine.apply_potential_reduce(cur, act)? else {
                    return Ok(None);
                };
                cur = next;
            }
            [
                Action::Shift {
                    state: outer_target,
                    extra: false,
                },
            ] if *outer_target != st => {
                if let RecoveryOutcome::Continue(ins) =
                    machine.apply(input, cur, Operator::InsertMissing(outer_sym))?
                    && ins.cursor == cur.cursor
                {
                    return Ok(first_red.map(|red| (red, ins)));
                }
                return Ok(None);
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Prove an inner grouping closer (`probe` just shifted `closer`) on a unique outer literal
/// terminal whose own shift accepts held `END`.
pub(super) fn close_before_outer_terminal(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe: Head,
    closer: SymbolId,
    failed: Observation,
    work: Work<'_>,
) -> Result<Option<(Action, Head)>, Refusal> {
    let target = machine.arena.stack(probe.stack).value.state;
    let pos = probe.cursor.pos;
    let held = (failed.token, failed.after);
    let obs = input.observe_at(target, probe.cursor, Phase::Recover);
    work.require_checkpoint(pos as usize)?;
    if obs.is_some_and(|seen| seen != held) {
        return Ok(None);
    }
    let mut outers: Vec<SymbolId> = Vec::new();
    for (sym, _) in machine.language().table.action_cells(target) {
        work.require(pos as usize, 1)?;
        if sym != END
            && !machine.language().is_named(sym)
            && machine.language().lexer.string_token(sym)
        {
            outers.push(sym);
        }
    }
    let mut selected: Option<(Action, Head)> = None;
    for outer_sym in outers {
        work.require(pos as usize, 1)?;
        let Some((first_red, outer_head)) =
            follow_outer_terminal(machine, input, probe, closer, outer_sym, work)?
        else {
            continue;
        };
        let outer_target = machine.arena.stack(outer_head.stack).value.state;
        if !observes_held(input, outer_target, probe.cursor, held, work)?
            || !stack_accepts_end(machine, outer_head, work)?
        {
            continue;
        }
        if selected.is_some() {
            return Ok(None);
        }
        selected = Some((first_red, outer_head));
    }
    Ok(selected)
}

pub(super) fn has_enclosing_quote_closer(
    machine: &Machine<'_>,
    start: Option<StackId>,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<SymbolId>, Refusal> {
    enclosing_unmatched_closer(machine, start, false, true, pos, work)
}
