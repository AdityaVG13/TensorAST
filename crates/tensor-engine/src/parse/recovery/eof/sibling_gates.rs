//! Sibling EOF caller arbitration, terminator completion, and unfinished-suffix gates.
//! Layer 2 of `eof/*` above `primitives` and `gates`.

use super::super::facts::{MISSING, RECOVERY_COST, State, TREE, span_price};
use super::super::frontier::{Frontier, progress_dominates};
use super::super::machine::{Head, Machine, Observation, ReturnTarget, StackId, StackValue, Step};
use super::cost::eof_suffix_price;
use super::gates::empty_group_end;
use super::primitives::{
    CloserSimSpec, EofComparison, ReduceStop, extract_head_steps, extract_states, observes_held,
    push_zero_width_head, reduce_sim_states, reduce_until_symbol, sim_reduces_to_shift_closer,
    stack_accepts_end, stack_value_to_state, states_accept_end,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, Language, ProductionInfo, SymbolId};
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SiblingEof {
    Halt,
    Return(usize),
}

struct SiblingEofArgs<'a> {
    raw_stack: StackId,
    halted: &'a Frontier,
    accepted: &'a Frontier,
    halted_steps: &'a [Step],
    accepted_steps: &'a [Step],
}

struct SiblingValidation<'a> {
    projected: &'a [Step],
    continuation: &'a [Step],
    raw_slots: Vec<State>,
    inner_start: State,
    outer_act: Action,
    ins_sym: SymbolId,
    ins_target: StateId,
    rule_lhs: SymbolId,
    repeat_lhs: SymbolId,
}

pub(super) struct CloserReturnSpec {
    pub base_past: Head,
    pub caller: StackId,
    pub current_cost: u32,
    pub island_span: Option<(u32, u32)>,
    pub island_trees: u32,
    pub is_raw_past: bool,
}

fn missing_starts_at(
    language: &Language,
    state: StateId,
    symbol: SymbolId,
    target: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    match crate::parse::actions::action(language, state, symbol) {
        Some(Action::Shift {
            state: to,
            extra: false,
        }) => Ok(to == target),
        Some(Action::Deferred { decision }) => {
            let found = crate::parse::deferred::plan(
                &language.deferred.plans,
                decision,
                work.control(),
                pos,
            )
            .is_some_and(|plan| {
                plan.actions.contains(&Action::Shift {
                    state: target,
                    extra: false,
                })
            });
            work.require_checkpoint(pos as usize)?;
            Ok(found)
        }
        _ => Ok(false),
    }
}

fn validate_sibling_raw_slots<'a>(
    machine: &Machine<'_>,
    source: &[u8],
    args: &'a SiblingEofArgs<'a>,
) -> Result<Option<SiblingValidation<'a>>, Refusal> {
    let language = machine.language();
    let work = machine.work();
    let cursor = args.halted.head.cursor;
    let pos = cursor.pos;
    if args.halted.owner != args.accepted.owner
        || args.halted.head.cursor != args.accepted.head.cursor
        || args.halted.head.dynamic != args.accepted.head.dynamic
        || args.halted.origin.is_some()
        || args.accepted.origin.is_some()
        || args.halted.head.in_extra()
        || args.accepted.head.in_extra()
        || pos as usize != source.len()
        || args.accepted.cost != RECOVERY_COST.saturating_add(MISSING)
    {
        return Ok(None);
    }
    let Some((projected, continuation)) = args
        .accepted_steps
        .split_at_checked(args.halted_steps.len())
    else {
        return Ok(None);
    };
    let [
        Step::Missing {
            symbol: ins_sym,
            target: ins_target,
            after: ins_after,
            ..
        },
        Step::Reduce {
            action: outer_act, ..
        },
        rest @ ..,
    ] = continuation
    else {
        return Ok(None);
    };
    let [
        Step::Reduce {
            action: inner_act, ..
        },
        ..,
        Step::Reduce {
            action: join_act, ..
        },
    ] = projected
    else {
        return Ok(None);
    };
    if *ins_after != cursor || !rest.iter().all(|s| matches!(s, Step::Reduce { .. })) {
        return Ok(None);
    }
    let raw_slots = extract_states(machine, args.raw_stack, false, pos, work)?;
    let mut seen_non_extra = false;
    let invalid_slot = raw_slots.len() <= 1
        || raw_slots[1..].iter().any(|slot| {
            if slot.has_error {
                return true;
            }
            if !slot.extra {
                seen_non_extra = true;
                false
            } else {
                seen_non_extra
            }
        });
    if invalid_slot {
        return Ok(None);
    }
    let Action::Reduce {
        production: inner_prod,
        child_count: inner_count,
    } = *inner_act
    else {
        return Ok(None);
    };
    let Some(rule) = language.productions.get(inner_prod as usize) else {
        return Ok(None);
    };
    let Some(first) = raw_slots.len().checked_sub(usize::from(inner_count)) else {
        return Ok(None);
    };
    if first < 1 {
        return Ok(None);
    }
    let inner_start = raw_slots[first];
    let Some(&last) = raw_slots.last() else {
        return Ok(None);
    };
    if last.start >= last.end
        || last.end != pos
        || inner_start.start >= inner_start.end
        || last.symbol != *ins_sym
        || machine.paired_closer(inner_start.symbol) != Some(last.symbol)
        || !rule
            .rhs
            .iter()
            .copied()
            .eq(raw_slots[first..].iter().map(|s| s.symbol))
    {
        return Ok(None);
    }
    let Action::Reduce {
        production: join_prod,
        child_count: 2,
    } = *join_act
    else {
        return Ok(None);
    };
    let Some(repeat_rule) = language.productions.get(join_prod as usize) else {
        return Ok(None);
    };
    if language.grammar_is_visible(repeat_rule.lhs)
        || repeat_rule.rhs.as_ref() != [repeat_rule.lhs, repeat_rule.lhs]
    {
        return Ok(None);
    }
    Ok(Some(SiblingValidation {
        projected,
        continuation,
        raw_slots,
        inner_start,
        outer_act: *outer_act,
        ins_sym: *ins_sym,
        ins_target: *ins_target,
        rule_lhs: rule.lhs,
        repeat_lhs: repeat_rule.lhs,
    }))
}

fn replay_sibling_projection(
    machine: &Machine<'_>,
    mut stack: Vec<State>,
    val: &SiblingValidation<'_>,
    pos: u32,
) -> Result<Option<Vec<State>>, Refusal> {
    let language = machine.language();
    let work = machine.work();
    for (idx, step) in val.projected.iter().enumerate() {
        work.require(pos as usize, 1)?;
        let Step::Reduce { action, .. } = *step else {
            return Ok(None);
        };
        let Some(&top) = stack.last() else {
            return Ok(None);
        };
        let summary = machine.summary(top.state)?;
        let has_shift = summary.has_shift;
        let has_extra_entry = summary.has_extra;
        let reds = machine.potential_reductions(top.state)?;
        let matches_action = if idx == 0 {
            reds.iter()
                .any(|&r| crate::parse::actions::same_node(language, r, action))
        } else {
            reds.len() == 1 && crate::parse::actions::same_node(language, reds[0], action)
        };
        if (idx == 0 && has_shift)
            || !has_extra_entry
            || !matches_action
            || !language.table.actions(top.state, END).is_empty()
        {
            return Ok(None);
        }
        if idx + 1 == val.projected.len() {
            let [.., sibling, member] = stack.as_slice() else {
                return Ok(None);
            };
            if sibling.start >= sibling.end
                || sibling.end > val.inner_start.start
                || member.start >= member.end
                || member.end != pos
                || sibling.symbol != val.repeat_lhs
                || member.symbol != val.repeat_lhs
            {
                return Ok(None);
            }
        }
        if !reduce_sim_states(language, &mut stack, 0, pos, action, true, work)? {
            return Ok(None);
        }
    }
    Ok(Some(stack))
}

fn eval_sibling_continuation(
    machine: &Machine<'_>,
    source: &[u8],
    mut stack: Vec<State>,
    val: &SiblingValidation<'_>,
    accepted_cost: u32,
    pos: u32,
) -> Result<Option<SiblingEof>, Refusal> {
    let language = machine.language();
    let work = machine.work();
    let [prefix @ .., _, _] = stack.as_slice() else {
        return Ok(None);
    };
    let mut keep = None;
    for k in (1..prefix.len()).rev() {
        let mut trial = prefix[..k].to_vec();
        if states_accept_end(language, &mut trial, 192, pos, true, work)? {
            keep = Some(k);
            break;
        }
    }
    let Some(keep) = keep else {
        return Ok(None);
    };
    let caller = prefix[keep - 1];
    let Some(span) = span_price(source, caller.end, pos, pos, work) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    let depth = u32::try_from(stack.len() - keep + 2).unwrap_or(u32::MAX);
    let price = RECOVERY_COST
        .saturating_add(TREE.saturating_mul(depth))
        .saturating_add(span);
    stack.push(State {
        state: val.ins_target,
        symbol: val.ins_sym,
        extra: false,
        start: pos,
        end: pos,
        cost: u32::from(language.is_visible(val.ins_sym)),
        has_error: true,
        empty_end: Some(pos),
    });
    let mut nodes: u32 = 0;
    for step in &val.continuation[1..] {
        work.require(pos as usize, 1)?;
        let Step::Reduce { action, .. } = *step else {
            return Ok(None);
        };
        if !reduce_sim_states(language, &mut stack, 0, pos, action, true, work)? {
            return Ok(None);
        }
        nodes = nodes.saturating_add(machine.visible_nodes_for(action));
        let reached = if keep >= 2 {
            let Some(top) = stack.last() else {
                return Ok(None);
            };
            top.state == caller.state
        } else {
            stack.len() == 2
                && states_accept_end(language, &mut stack.clone(), 192, pos, true, work)?
        };
        if reached {
            return Ok(Some(if progress_dominates(accepted_cost, nodes, price) {
                SiblingEof::Halt
            } else {
                SiblingEof::Return(keep)
            }));
        }
    }
    Ok(None)
}

fn sibling_eof_caller(
    machine: &Machine<'_>,
    source: &[u8],
    args: &SiblingEofArgs<'_>,
    binds_projection: impl FnOnce(&[State]) -> bool,
) -> Result<Option<SiblingEof>, Refusal> {
    let Some(val) = validate_sibling_raw_slots(machine, source, args)? else {
        return Ok(None);
    };
    let pos = args.halted.head.cursor.pos;
    let Some(stack) = replay_sibling_projection(machine, val.raw_slots.clone(), &val, pos)? else {
        return Ok(None);
    };
    let [.., open, body] = stack.as_slice() else {
        return Ok(None);
    };
    let language = machine.language();
    let work = machine.work();
    let Action::Reduce {
        production: outer_prod,
        ..
    } = val.outer_act
    else {
        return Ok(None);
    };
    let Some(outer) = language.productions.get(outer_prod as usize) else {
        return Ok(None);
    };
    if outer.lhs != val.rule_lhs
        || open.start >= open.end
        || open.symbol != val.inner_start.symbol
        || outer.rhs.as_ref() != [open.symbol, body.symbol, val.ins_sym]
        || !binds_projection(&stack)
        || !missing_starts_at(language, body.state, val.ins_sym, val.ins_target, pos, work)?
    {
        return Ok(None);
    }
    eval_sibling_continuation(machine, source, stack, &val, args.accepted.cost, pos)
}

/// Keep the halted EOF forest over an equal-cursor `MISSING` acceptance when the real closer
/// already completed a sibling member and `progress_dominates` selects `SiblingEof::Halt`.
pub(super) fn unfinished_sibling_caller(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
    halted: &Frontier,
    accepted: &Frontier,
) -> Result<bool, Refusal> {
    let Some(raw_stack) = halted.halted_raw else {
        return Ok(false);
    };
    if cmp.halted_steps.len() < 2
        || !cmp
            .halted_steps
            .iter()
            .all(|s| matches!(s, Step::Reduce { .. }))
        || !EofComparison::reduces_match_prefix(&cmp.halted_steps, &cmp.accepted_steps)
    {
        return Ok(false);
    }
    let halted_reduced =
        extract_states(machine, halted.head.stack, false, cmp.pos, machine.work())?;
    let args = SiblingEofArgs {
        raw_stack,
        halted,
        accepted,
        halted_steps: &cmp.halted_steps,
        accepted_steps: &cmp.accepted_steps,
    };
    Ok(sibling_eof_caller(machine, source, &args, |stack| {
        stack.len() == halted_reduced.len()
            && stack.last().map(|s| s.state) == halted_reduced.last().map(|s| s.state)
    })? == Some(SiblingEof::Halt))
}

/// An EOF `MISSING` insertion that already reached the document caller state can share that
/// state with a return discarding the unfinished sibling caller.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn return_to_sibling_caller(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    work: Work<'_>,
    raw: &Frontier,
    insertion: &Frontier,
    base_past: Head,
    target: ReturnTarget,
    unowned_alias: bool,
    cursor: ProbeCursor,
    look: Observation,
) -> Result<Option<(Head, u32, u32, u32)>, Refusal> {
    if raw.head.journal.is_some()
        || raw.island_skips != 0
        || unowned_alias
        || base_past.cursor != cursor
        || base_past.dynamic != raw.head.dynamic
    {
        return Ok(None);
    }
    let Some(past_steps) = extract_head_steps(machine, base_past, 512)? else {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    };
    if past_steps.len() < 2 || !past_steps.iter().all(|s| matches!(s, Step::Reduce { .. })) {
        return Ok(None);
    }
    let Some(ins_steps) = extract_head_steps(machine, insertion.head, 512)? else {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    };
    if !EofComparison::reduces_match_prefix(&past_steps, &ins_steps) {
        return Ok(None);
    }
    let past_slots = extract_states(machine, base_past.stack, false, cursor.pos, work)?;
    let keep = machine.arena.stack(target.caller).height;
    let args = SiblingEofArgs {
        raw_stack: raw.head.stack,
        halted: raw,
        accepted: insertion,
        halted_steps: &past_steps,
        accepted_steps: &ins_steps,
    };
    let choice = sibling_eof_caller(machine, source, &args, |stack| {
        stack.len() == past_slots.len()
            && stack.iter().zip(&past_slots).all(|(a, b)| {
                (
                    a.state,
                    a.symbol,
                    a.start,
                    a.end,
                    a.extra,
                    a.cost,
                    a.has_error,
                ) == (
                    b.state,
                    b.symbol,
                    b.start,
                    b.end,
                    b.extra,
                    b.cost,
                    b.has_error,
                )
            })
    })?;
    work.require_checkpoint(cursor.pos as usize)?;
    if choice != Some(SiblingEof::Return(keep)) {
        return Ok(None);
    }
    if !observes_held(input, target.state, cursor, (look.token, look.after), work)? {
        return Ok(None);
    }
    let Some((returned, cost, popped, ret_start)) = machine.return_with_island_unchecked(
        source,
        base_past,
        target.caller,
        raw.cost,
        raw.island_span,
        raw.island_trees,
    )?
    else {
        return Ok(None);
    };
    if machine.arena.stack(returned.stack).value.state != target.state {
        return Ok(None);
    }
    Ok(Some((returned, cost, popped, ret_start)))
}

/// A borrowed close can protect an observed body while its continuation still competes with
/// an extra-entry branch.
pub(super) fn keeps_body_before_repeated_eof_closers(
    machine: &Machine<'_>,
    cmp: &EofComparison,
) -> Result<bool, Refusal> {
    let cursor = cmp.cursor;
    let pos = cmp.pos;
    let work = machine.work();
    let language = machine.language();
    let Some(first_idx) = cmp.accepted_steps.iter().position(|s| {
        matches!(
            s,
            Step::Missing {
                symbol,
                at,
                after,
                target,
                ..
            } if *at == pos
                && *after == cursor
                && machine.is_closer_symbol(*symbol)
                && language.table.actions(*target, END).is_empty()
        )
    }) else {
        return Ok(false);
    };
    let [
        Step::Missing {
            symbol: first_sym,
            target: first_target,
            ..
        },
        Step::Reduce {
            action:
                Action::Reduce {
                    production,
                    child_count: child_count @ 3..,
                },
            ..
        },
        tail @ ..,
    ] = &cmp.accepted_steps[first_idx..]
    else {
        return Ok(false);
    };
    let Some(rule) = language.productions.get(*production as usize) else {
        return Ok(false);
    };
    let [open, .., closer] = rule.rhs.as_ref() else {
        return Ok(false);
    };
    if closer != first_sym || machine.paired_closer(*open) != Some(*closer) {
        return Ok(false);
    }
    if cmp.slots[1..].iter().any(|s| s.contained_err) {
        return Ok(false);
    }
    let mut observed = cmp.slots.iter().rev().filter(|s| s.flags & FLAG_EXTRA == 0);
    if !rule.rhs[..rule.rhs.len() - 1].iter().rev().all(|&sym| {
        observed
            .next()
            .is_some_and(|s| s.symbol == sym && s.span.0 < s.span.1)
    }) {
        return Ok(false);
    }
    let mut stack: Vec<State> = cmp
        .slots
        .iter()
        .filter(|s| s.flags & FLAG_EXTRA == 0)
        .copied()
        .map(stack_value_to_state)
        .collect();
    stack.push(State {
        state: *first_target,
        symbol: *first_sym,
        extra: false,
        start: pos,
        end: pos,
        cost: 0,
        has_error: false,
        empty_end: None,
    });
    if !reduce_sim_states(
        language,
        &mut stack,
        0,
        pos,
        Action::Reduce {
            production: *production,
            child_count: *child_count,
        },
        false,
        work,
    )? {
        return Ok(false);
    }
    let mut extra_only = false;
    let mut iter = tail.iter();
    while let Some(step) = iter.next() {
        if !extra_only
            && let Some(top) = stack.last()
            && language.table.actions(top.state, END).is_empty()
            && !machine.state_has_shift(top.state)?
        {
            extra_only = machine.summary(top.state)?.has_extra;
        }
        match step {
            Step::Reduce { action, .. } => {
                if !reduce_sim_states(language, &mut stack, 0, pos, *action, false, work)? {
                    return Ok(false);
                }
            }
            Step::Missing {
                symbol, at, after, ..
            } => {
                return Ok(extra_only
                    && *at == pos
                    && *after == cursor
                    && machine.is_closer_symbol(*symbol)
                    && iter.all(|s| matches!(s, Step::Reduce { .. })));
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

fn collect_terminator_candidates(
    language: &Language,
    state: StateId,
    rule: &ProductionInfo,
    child_count: u16,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<Action>, Refusal> {
    let mut candidates: Vec<Action> = Vec::new();
    for (_, cell) in language.table.action_cells(state) {
        work.require(pos as usize, cell.len() + 1)?;
        for &action in cell {
            let Action::Reduce {
                production: cand_prod,
                child_count: count,
            } = action
            else {
                continue;
            };
            let candidate = &language.productions[cand_prod as usize];
            if count != child_count
                || candidate.lhs == rule.lhs
                || candidate.dynamic_precedence != rule.dynamic_precedence
                || !language.grammar_is_visible(candidate.lhs)
                || candidates.contains(&action)
                || candidate.rhs != rule.rhs
                || candidate.children != rule.children
            {
                continue;
            }
            candidates.push(action);
        }
    }
    Ok(candidates)
}

/// At EOF after inserting a missing grouping closer, a zero-width scanner terminator (such as
/// automatic semicolon insertion) may extend a visible production into an optional-terminator
/// variant while a sibling production with identical RHS and dynamic precedence also completes
/// cleanly on that terminator.
pub(in crate::parse::recovery) fn eof_terminator_completion(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    frontier: &Frontier,
    look: Observation,
    selected: Action,
    work: Work<'_>,
) -> Result<Option<Action>, Refusal> {
    let Action::Shift {
        state: shifted,
        extra: false,
    } = selected
    else {
        return Ok(None);
    };
    let language = machine.language();
    let token = look.token;
    let cursor = frontier.head.cursor;
    let pos = cursor.pos;
    if frontier.cost == 0
        || frontier.alt.is_some()
        || frontier.head.in_extra()
        || token.start != pos
        || token.end != pos
        || !language.scanner.is_terminator(token.symbol)
    {
        return Ok(None);
    }
    let sep_end = input.separator_end(pos);
    work.require_checkpoint(pos as usize)?;
    if sep_end != input.end_byte() {
        return Ok(None);
    }
    let mut j = frontier.head.journal;
    let mut missing_step = None;
    while let Some(id) = j {
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(id);
        match node.step {
            Step::Reduce { .. } => {}
            Step::Shift {
                look: shifted_look,
                extra: false,
                ..
            } if shifted_look.token == token => {}
            Step::Missing { symbol, after, .. } => {
                missing_step = Some((symbol, after));
                break;
            }
            _ => break,
        }
        j = node.parent;
    }
    let Some((missing_sym, missing_after)) = missing_step else {
        return Ok(None);
    };
    let top = machine.arena.stack(frontier.head.stack).value;
    if missing_after != cursor
        || !machine.is_closer_symbol(missing_sym)
        || !top.contained_err
        || top.span.1 != pos
    {
        return Ok(None);
    }
    let state = top.state;
    let (outer, end_action) = if let Some(action) =
        crate::parse::actions::action(language, state, END)
    {
        (None, action)
    } else if let Some(action) = empty_group_end(machine, frontier.head, missing_sym, pos, work)? {
        (Some(missing_sym), action)
    } else {
        return Ok(None);
    };
    let Action::Reduce {
        production,
        child_count,
    } = end_action
    else {
        return Ok(None);
    };
    let rule = &language.productions[production as usize];
    let Some(Action::Reduce {
        production: long_prod,
        child_count: extended,
    }) = crate::parse::actions::action(language, shifted, outer.unwrap_or(END))
    else {
        return Ok(None);
    };
    let longer = &language.productions[long_prod as usize];
    let lhs = rule.lhs;
    if longer.lhs != lhs
        || !language.grammar_is_visible(lhs)
        || child_count < 2
        || extended.checked_sub(1) != Some(child_count)
    {
        return Ok(None);
    }
    work.require(pos as usize, usize::from(extended))?;
    let owns_terminator = longer.rhs.strip_suffix(&[token.symbol]) == Some(&rule.rhs[..])
        && longer.children.starts_with(&rule.children);
    let empty_group = matches!(
        (&rule.rhs[..], &longer.rhs[..]),
        ([open, close], [same_open, body, same_close])
            if open == same_open
                && close == same_close
                && *close == missing_sym
                && !language.is_visible(*body)
                && longer.children.first() == rule.children.first()
                && longer.children.last() == rule.children.last()
                && machine.paired_closer(*open) == Some(*close)
    );
    if !owns_terminator && !empty_group {
        return Ok(None);
    }
    let mut handle_syms = Vec::with_capacity(usize::from(child_count));
    let mut cur = Some(frontier.head.stack);
    while handle_syms.len() < usize::from(child_count) {
        let Some(id) = cur else {
            return Ok(None);
        };
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.parent.is_none() {
            return Ok(None);
        }
        if n.value.flags & FLAG_EXTRA == 0 {
            handle_syms.push(n.value.symbol);
        }
        cur = n.parent;
    }
    handle_syms.reverse();
    if handle_syms != rule.rhs.as_ref() {
        return Ok(None);
    }
    let candidates = collect_terminator_candidates(language, state, rule, child_count, pos, work)?;
    let mut completion = None;
    for action in candidates {
        if accepts_terminator_completion(
            machine,
            input,
            frontier.head,
            look,
            action,
            outer.map(|c| (c, shifted)),
            work,
        )? && completion.replace(action).is_some()
        {
            return Ok(None);
        }
    }
    Ok(completion)
}

fn accepts_terminator_completion(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    head: Head,
    look: Observation,
    reduction: Action,
    outer: Option<(SymbolId, StateId)>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let cursor = head.cursor;
    let pos = cursor.pos;
    let Some(mut probe) = machine.apply_potential_reduce(head, reduction)? else {
        return Ok(false);
    };
    let target = machine.arena.stack(probe.stack).value.state;
    if !observes_held(input, target, cursor, (look.token, look.after), work)? {
        return Ok(false);
    }
    let language = machine.language();
    for _ in 0..32 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(probe.stack).value.state;
        match crate::parse::actions::action(language, st, look.token.symbol) {
            Some(Action::Shift {
                state: term_st,
                extra: false,
            }) => {
                let observed = input.observe_at(term_st, look.after, Phase::Recover);
                work.require_checkpoint(pos as usize)?;
                let Some(end_obs) =
                    observed.filter(|&(tok, _)| tok.symbol == END && tok.start == input.end_byte())
                else {
                    return Ok(false);
                };
                let shifted_head = push_zero_width_head(
                    machine,
                    probe,
                    look.after,
                    term_st,
                    look.token.symbol,
                    0,
                    None,
                    None,
                )?;
                if let Some((closer, orig_shifted)) = outer {
                    if !observes_held(input, orig_shifted, look.after, end_obs, work)? {
                        return Ok(false);
                    }
                    let orig_head = push_zero_width_head(
                        machine,
                        head,
                        look.after,
                        orig_shifted,
                        look.token.symbol,
                        0,
                        None,
                        None,
                    )?;
                    let close_states =
                        |m: &mut Machine<'_>, h: Head| -> Result<Option<Vec<StateId>>, Refusal> {
                            let Some((
                                cur,
                                ReduceStop::Shift {
                                    state: t,
                                    extra: false,
                                },
                                _,
                            )) = reduce_until_symbol(m, h, closer, 32, true, work)?
                            else {
                                return Ok(None);
                            };
                            let mut states: Vec<StateId> =
                                extract_states(m, cur.stack, true, pos, work)?
                                    .into_iter()
                                    .map(|s| s.state)
                                    .collect();
                            states.push(t);
                            Ok(Some(states))
                        };
                    let a = close_states(machine, shifted_head)?;
                    let b = close_states(machine, orig_head)?;
                    return Ok(a.is_some() && a == b);
                }
                return stack_accepts_end(machine, shifted_head, work);
            }
            Some(act) if crate::parse::actions::transparent_unit(language, act) => {
                let Some(next) = machine.apply_potential_reduce(probe, act)? else {
                    return Ok(false);
                };
                probe = next;
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

fn is_visible_rule(language: &Language, production: u32) -> bool {
    language
        .productions
        .get(production as usize)
        .is_some_and(|rule| {
            language.grammar_is_visible(rule.lhs)
                || language.is_visible(language.public_symbol(rule.lhs))
                || rule
                    .children
                    .iter()
                    .any(|c| c.alias.is_some_and(|a| language.is_visible(a)))
        })
}

fn eof_suffix_prefix_matches_return(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
    forest_price: u32,
    return_price: u32,
) -> Result<Option<(usize, usize)>, Refusal> {
    let pos = cmp.pos;
    let work = machine.work();
    let Some((
        shared,
        popped,
        keep,
        caller_state,
        [
            Step::Reduce {
                action: Action::Reduce { child_count, .. },
                ..
            },
        ],
    )) = cmp.return_split()
    else {
        return Ok(None);
    };
    if popped == 0 || keep <= 1 {
        return Ok(None);
    }
    let Some((prefix, suffix)) = cmp.slots.split_at_checked(keep) else {
        return Ok(None);
    };
    let (Some(caller), Some(top)) = (prefix.last(), suffix.last()) else {
        return Ok(None);
    };
    if caller.state != caller_state || top.span.1 != pos {
        return Ok(None);
    }
    if prefix[1..].iter().any(|v| v.contained_err)
        || prefix[1..]
            .iter()
            .filter(|v| v.flags & FLAG_EXTRA == 0)
            .count()
            != usize::from(*child_count)
    {
        return Ok(None);
    }
    let expected_return = eof_suffix_price(source, &cmp.slots, keep, forest_price, pos, work)?;
    Ok((expected_return == Some(return_price)).then_some((keep, shared.len())))
}

struct ClosedEofHandle {
    span: Option<(u32, u32)>,
    public_completion: bool,
}

fn trace_closed_eof_handle(
    machine: &Machine<'_>,
    halted: &Frontier,
    h_steps: &[Step],
    shared_len: usize,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<ClosedEofHandle>, Refusal> {
    let language = machine.language();
    let mut raw_states = match halted.halted_raw {
        Some(raw_stack) => extract_states(machine, raw_stack, false, pos, work)?,
        None => {
            let public_completion = h_steps[shared_len..].iter().any(|s| {
                matches!(
                    s,
                    Step::Reduce { action: Action::Reduce { production, .. }, .. }
                        if is_visible_rule(language, *production)
                )
            });
            return Ok(Some(ClosedEofHandle {
                span: None,
                public_completion,
            }));
        }
    };
    let mut closed_handle: Option<(u32, u32)> = None;
    let mut public_completion = false;
    for (idx, step) in h_steps.iter().enumerate() {
        work.require(pos as usize, 1)?;
        let Step::Reduce {
            action:
                act @ Action::Reduce {
                    production,
                    child_count,
                },
            ..
        } = *step
        else {
            return Ok(None);
        };
        let visible = is_visible_rule(language, production);
        public_completion |= visible && idx >= shared_len;
        let count = usize::from(child_count);
        if visible && count >= 2 {
            let mut rhs = Vec::with_capacity(count);
            let mut k = raw_states.len();
            while k > 0 && rhs.len() < count {
                k -= 1;
                if !raw_states[k].extra {
                    rhs.push(raw_states[k]);
                }
            }
            rhs.reverse();
            closed_handle = match rhs.as_slice() {
                [first, .., last]
                    if first.start < first.end
                        && last.start < last.end
                        && machine.paired_closer(first.symbol) == Some(last.symbol) =>
                {
                    Some((first.start, last.end))
                }
                _ => None,
            };
        } else if visible {
            closed_handle = None;
        }
        if !reduce_sim_states(language, &mut raw_states, 0, pos, act, true, work)? {
            return Ok(None);
        }
    }
    Ok(Some(ClosedEofHandle {
        span: closed_handle,
        public_completion,
    }))
}

fn innermost_open_suffix_group(
    machine: &Machine<'_>,
    slots: &[StackValue],
    suffix: &[StackValue],
    keep: usize,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(usize, SymbolId)>, Refusal> {
    let language = machine.language();
    let mut opens: Vec<(usize, SymbolId)> = Vec::new();
    for (offset, slot) in suffix.iter().enumerate() {
        work.require(pos as usize, 1)?;
        if slot.flags & FLAG_EXTRA != 0 || slot.contained_err {
            return Ok(None);
        }
        let idx = keep + offset;
        if opens.last().is_some_and(|&(_, c)| c == slot.symbol) {
            opens.pop();
        } else if slot.span.0 < slot.span.1
            && matches!(
                crate::parse::actions::action(language, slots[idx - 1].state, slot.symbol),
                Some(Action::Shift { state, extra: false }) if state == slot.state
            )
            && let Some(closer) = machine.paired_closer(slot.symbol)
        {
            opens.push((idx, closer));
        }
    }
    Ok(opens.pop())
}

fn closer_reduces_before_shift(
    language: &Language,
    slots: &[StackValue],
    open: usize,
    closer: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut trial: Vec<State> = slots[open..]
        .iter()
        .copied()
        .map(stack_value_to_state)
        .collect();
    Ok(!sim_reduces_to_shift_closer(
        language,
        &mut trial,
        CloserSimSpec {
            base: 0,
            closer,
            max_steps: 32,
            pos,
            skip_extras: false,
        },
        work,
    )?)
}

/// Keep a halted EOF forest over an equal-suffix-price return when the halted stack still owns
/// an unclosed paired group whose suffix ends with either a closed handle after a sibling +
/// separator or a raw terminal / supertype boundary whose group cannot close.
pub(super) fn owns_unfinished_eof_suffix(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
    halted: &Frontier,
    forest_price: u32,
    return_price: u32,
) -> Result<bool, Refusal> {
    let pos = cmp.pos;
    let work = machine.work();
    let Some((keep, shared_len)) =
        eof_suffix_prefix_matches_return(machine, source, cmp, forest_price, return_price)?
    else {
        return Ok(false);
    };
    let Some(ClosedEofHandle {
        span: closed_handle,
        public_completion,
    }) = trace_closed_eof_handle(machine, halted, &cmp.halted_steps, shared_len, pos, work)?
    else {
        return Ok(false);
    };
    let slots = &cmp.slots;
    let suffix = &slots[keep..];
    let Some(top) = suffix.last() else {
        return Ok(false);
    };
    let Some((open, closer)) =
        innermost_open_suffix_group(machine, slots, suffix, keep, pos, work)?
    else {
        return Ok(false);
    };
    let language = machine.language();
    if closed_handle == Some(top.span)
        && let Some([.., sibling, separator]) = slots.get(open + 1..slots.len() - 1)
        && sibling.span.0 < sibling.span.1
        && machine.is_nonterminal_or_aux(sibling.symbol)
        && separator.span.0 < separator.span.1
        && !machine.is_nonterminal_or_aux(separator.symbol)
        && !language.is_named(separator.symbol)
        && matches!(
            crate::parse::actions::action(language, sibling.state, separator.symbol),
            Some(Action::Shift { state, extra: false }) if state == separator.state
        )
    {
        return Ok(true);
    }
    let unary_tail = cmp.halted_steps.iter().enumerate().all(|(i, s)| {
        i == 0
            || matches!(
                s,
                Step::Reduce {
                    action: Action::Reduce { child_count: 1, .. },
                    ..
                }
            )
    });
    let boundary = (cmp.halted_steps.is_empty()
        && top.visible_weight == 0
        && !machine.is_nonterminal_or_aux(top.symbol))
        || (public_completion && language.is_supertype(top.symbol) && unary_tail);
    if !boundary {
        return Ok(false);
    }
    closer_reduces_before_shift(language, slots, open, closer, pos, work)
}

/// Before inserting a competing EOF token, allow a depth-1 pop of one clean visible slot
/// immediately inside an open paired group whose closer reduces the group's hidden inner
/// sequence and directly shifts + reduces the enclosing group on `END`.
pub(super) fn eof_return_before_closer(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    work: Work<'_>,
    spec: CloserReturnSpec,
) -> Result<Option<(Head, u32, u32, u32)>, Refusal> {
    let base_past = spec.base_past;
    let Some(look) = base_past.look else {
        return Ok(None);
    };
    if !spec.is_raw_past || base_past.in_extra() {
        return Ok(None);
    }
    let top_node = machine.arena.stack(base_past.stack);
    if top_node.parent != Some(spec.caller) {
        return Ok(None);
    }
    let cursor = base_past.cursor;
    let pos = cursor.pos;
    let discarded = top_node.value;
    let operand = machine.arena.stack(spec.caller).value;
    if discarded.flags & FLAG_EXTRA != 0
        || discarded.visible_weight != 1
        || discarded.contained_err
        || discarded.span.0 >= discarded.span.1
        || discarded.span.1 != pos
        || operand.flags & FLAG_EXTRA != 0
        || operand.contained_err
        || operand.span.0 >= operand.span.1
        || operand.span.1 > discarded.span.0
    {
        return Ok(None);
    }
    let language = machine.language();
    let facts = language.recovery_facts();
    let mut scan = Some(spec.caller);
    let mut found_open = None;
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.parent.is_none() {
            break;
        }
        let v = node.value;
        if v.flags & FLAG_EXTRA == 0
            && (facts.is_opener(v.symbol) || machine.is_closer_symbol(v.symbol))
        {
            found_open = Some((id, node.depth_non_extra, v));
            break;
        }
        scan = node.parent;
    }
    let Some((open_id, open_depth, opener)) = found_open else {
        return Ok(None);
    };
    if open_depth <= 1 || !facts.is_opener(opener.symbol) || opener.span.0 >= opener.span.1 {
        return Ok(None);
    }
    let Some(closer) = machine.paired_closer(opener.symbol) else {
        return Ok(None);
    };
    if machine.is_nonterminal_or_aux(closer) {
        return Ok(None);
    }
    let caller_state = operand.state;
    let reduces_hidden_inner = matches!(
        crate::parse::actions::action(language, caller_state, closer),
        Some(Action::Reduce { production, child_count: 2.. })
            if language.productions.get(production as usize).is_some_and(|r| !language.grammar_is_visible(r.lhs))
    );
    if !reduces_hidden_inner {
        return Ok(None);
    }
    let obs = (look.token, look.after);
    if !observes_held(input, caller_state, cursor, obs, work)? {
        return Ok(None);
    }
    let Some((mut returned, cost, popped, rstart)) = machine.return_with_island_unchecked(
        source,
        base_past,
        spec.caller,
        spec.current_cost,
        spec.island_span,
        spec.island_trees,
    )?
    else {
        return Ok(None);
    };
    for _ in 0..32 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(returned.stack).value.state;
        match crate::parse::actions::action(machine.language(), st, closer) {
            Some(act @ Action::Reduce { child_count, .. }) if child_count > 0 => {
                let top_depth = machine.arena.stack(returned.stack).depth_non_extra;
                if top_depth.saturating_sub(usize::from(child_count)) < open_depth {
                    return Ok(None);
                }
                let Some(next) = machine.apply_potential_reduce(returned, act)? else {
                    return Ok(None);
                };
                returned = next;
            }
            Some(Action::Shift {
                state,
                extra: false,
            }) => {
                let &[Action::Reduce { child_count, .. }] =
                    machine.language().table.actions(state, END)
                else {
                    return Ok(None);
                };
                let Some(need) = usize::from(child_count).checked_sub(1) else {
                    return Ok(None);
                };
                let mut left = need;
                let mut walk = Some(returned.stack);
                let mut first_id = None;
                while let Some(id) = walk {
                    work.require(pos as usize, 1)?;
                    let n = machine.arena.stack(id);
                    if n.value.flags & FLAG_EXTRA == 0 {
                        left = left.saturating_sub(1);
                        if left == 0 {
                            first_id = Some(id);
                            break;
                        }
                    }
                    walk = n.parent;
                }
                let ok =
                    first_id == Some(open_id) && observes_held(input, state, cursor, obs, work)?;
                return Ok(ok.then_some((returned, cost, popped, rstart)));
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}
