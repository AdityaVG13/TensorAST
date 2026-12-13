//! EOF finished-vs-halted tie arbitration and pending-extra EOF pricing.
//! Layer 3 of `eof/*` above `primitives`, `gates`, and `sibling_gates` (strictly acyclic).

use super::super::facts::{LINE, MISSING, RECOVERY_COST, TREE, count_lines};
use super::super::frontier::{Frontier, progress_dominates};
use super::super::machine::{Head, Machine, StackId, StackValue, Step, kept_bare_terminal};
use super::super::trace::{self, LawId, RecoveryEvent};
use super::gates::{
    keeps_unfinished_inner_group, materialized_end_cell_for, stack_states_accept_end,
};
use super::primitives::{
    EofComparison, can_close_inner_eof_group, clean_shifted_opener, insertion_versions,
    is_hidden_end_projection, unmatched_closer_at_slots,
};
use super::sibling_gates::{
    keeps_body_before_repeated_eof_closers, owns_unfinished_eof_suffix, unfinished_sibling_caller,
};
use crate::control::{Refusal, Work};
use crate::language::{END, Language};
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;
use std::cmp::Reverse;

/// A required root group `[base, open, hidden_leaf]` halted at EOF obtains its visible
/// operand weight through unary reductions in an accepted single-closer `MISSING` completion.
fn required_group_operand(
    machine: &Machine<'_>,
    cmp: &EofComparison,
    halted: &Frontier,
    accepted: &Frontier,
) -> Option<u32> {
    if accepted.cost != RECOVERY_COST.saturating_add(MISSING) {
        return None;
    }
    let leaf_node = machine.arena.stack(halted.head.stack);
    let open_id = leaf_node.parent?;
    let open_node = machine.arena.stack(open_id);
    let base_id = open_node.parent?;
    let base_node = machine.arena.stack(base_id);
    if base_node.parent.is_some() {
        return None;
    }
    let (base, open, leaf) = (base_node.value, open_node.value, leaf_node.value);
    let language = machine.language();
    let pos = cmp.pos;
    if leaf.flags & FLAG_EXTRA != 0
        || leaf.visible_weight != 0
        || leaf.contained_err
        || leaf.span.0 >= leaf.span.1
        || leaf.span.1 != pos
        || machine.is_nonterminal_or_aux(leaf.symbol)
        || !language.table.actions(base.state, END).is_empty()
    {
        return None;
    }
    let expected_closer = clean_shifted_opener(machine, base.state, open, false, true)?;
    let miss_idx = cmp
        .accepted_steps
        .iter()
        .position(|s| matches!(s, Step::Missing { .. }))?;
    let (prefix, completion) = cmp.accepted_steps.split_at(miss_idx);
    let [
        Step::Missing {
            symbol: miss_sym,
            after,
            ..
        },
        Step::Reduce {
            action:
                Action::Reduce {
                    production: gprod,
                    child_count: 3,
                },
            ..
        },
        rest @ ..,
    ] = completion
    else {
        return None;
    };
    if *miss_sym != expected_closer
        || *after != cmp.cursor
        || !rest.iter().all(|s| matches!(s, Step::Reduce { .. }))
    {
        return None;
    }
    let mut sym = leaf.symbol;
    let mut weight = 0u32;
    for step in prefix {
        let Step::Reduce {
            action:
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            ..
        } = step
        else {
            return None;
        };
        let rule = language.productions.get(*production as usize)?;
        let aliased = rule.children.first().is_some_and(|c| c.alias.is_some());
        if aliased || language.is_visible(rule.lhs) {
            weight = 1;
        }
        sym = rule.lhs;
    }
    let group_rule = language.productions.get(*gprod as usize)?;
    (weight > 0 && group_rule.rhs.as_ref() == [open.symbol, sym, *miss_sym]).then_some(weight)
}

/// If an accepting EOF return's journal inserted a non-closer `MISSING` at `pos` that was
/// immediately discarded by a subsequent EOF `Return` (only reducing ancestors afterwards),
/// the halted forest has no worse observation.
fn discards_stalled_eof_insertion(machine: &Machine<'_>, cmp: &EofComparison) -> bool {
    let pos = cmp.pos;
    let Some(miss_idx) = cmp.accepted_steps.iter().position(|s| {
        matches!(
            s,
            Step::Missing { symbol, at, after, .. }
                if *at == pos && *after == cmp.cursor && !machine.is_closer_symbol(*symbol)
        )
    }) else {
        return false;
    };
    let rest = &cmp.accepted_steps[miss_idx + 1..];
    let Some(ret_idx) = rest
        .iter()
        .position(|s| matches!(s, Step::Return { popped, .. } if *popped > 0))
    else {
        return false;
    };
    let (between, after_ret) = rest.split_at(ret_idx);
    let ancestors = &after_ret[1..];
    if let Step::Missing { symbol, from, .. } = cmp.accepted_steps[miss_idx]
        && machine.is_word_symbol(symbol)
        && from == cmp.cursor
        && matches!(after_ret[0], Step::Return { keep: 2.., span: (start, end), .. } if start < pos && end == pos)
        && between.iter().all(|s| {
            matches!(
                s,
                Step::Reduce {
                    action: Action::Reduce { child_count: 1, .. },
                    ..
                }
            )
        })
        && between.iter().any(|step| {
            let Step::Reduce {
                before,
                action: Action::Reduce { production, .. },
                ..
            } = *step
            else {
                return false;
            };
            let value = machine.arena.stack(before).value;
            value.span == (pos, pos)
                && value.contained_err
                && !machine.is_visible_symbol(value.symbol)
                && machine
                    .language()
                    .grammar_is_visible(machine.language().productions[production as usize].lhs)
                && materialized_end_cell_for(machine.language(), value.state, value.public)
                    .is_some_and(|cell| cell.arity == 1 && cell.prod_id != production)
        })
    {
        return false;
    }
    !ancestors.is_empty()
        && between.iter().all(|s| {
            matches!(
                s,
                Step::Reduce {
                    action: Action::Reduce {
                        child_count: 1..,
                        ..
                    },
                    ..
                }
            )
        })
        && ancestors.iter().all(|s| matches!(s, Step::Reduce { .. }))
}

/// A document return discarding a zero-width folded error tail pays the same EOF tree weight
/// as the halted forest.
fn folded_tail_discount(cmp: &EofComparison) -> Option<u32> {
    let [
        Step::Return { popped, keep, .. },
        Step::Reduce {
            action: Action::Reduce { child_count, .. },
            ..
        },
    ] = cmp.accepted_steps.as_slice()
    else {
        return None;
    };
    if *popped == 0 {
        return None;
    }
    let [_, clean @ .., tail] = cmp.slots.as_slice() else {
        return None;
    };
    let pos = cmp.pos;
    if tail.flags & FLAG_EXTRA != 0 {
        return None;
    }
    let weight = if tail.contained_err && tail.empty_end.is_some_and(|e| e >= pos) {
        u32::from(tail.visible_weight > 0)
    } else {
        tail.visible_weight
    };
    if weight >= tail.visible_weight || clean.iter().any(|s| s.contained_err) {
        return None;
    }
    let keep = *keep;
    let prefix = cmp.slots.get(1..keep)?;
    if prefix.iter().filter(|s| s.flags & FLAG_EXTRA == 0).count() != usize::from(*child_count)
        || !prefix
            .iter()
            .any(|s| s.flags & FLAG_EXTRA == 0 && s.span.0 < s.span.1)
    {
        return None;
    }
    Some(TREE.saturating_mul(tail.visible_weight - weight))
}

/// Compare a wholly inserted operand + closer against the unfinished suffix alone.
fn keeps_unfinished_insertion_suffix(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
    forest_price: u32,
    accepted_price: u32,
) -> Result<bool, Refusal> {
    let [
        Step::Missing {
            symbol: _,
            after: op_after,
            ..
        },
        Step::Reduce {
            action: Action::Reduce { child_count: 1, .. },
            ..
        },
        completion @ ..,
    ] = cmp.accepted_steps.as_slice()
    else {
        return Ok(false);
    };
    let Some(last) = cmp.slots.last().copied() else {
        return Ok(false);
    };
    let language = machine.language();
    let cursor = cmp.cursor;
    let pos = cmp.pos;
    if last.flags & FLAG_EXTRA != 0
        || last.contained_err
        || last.visible_weight != 1
        || last.span.0 >= last.span.1
        || last.span.1 != pos
        || machine.is_nonterminal_or_aux(last.symbol)
        || language.is_named(last.symbol)
        || *op_after != cursor
        || !cmp.trailing_closer_at_eof(machine, source, completion, None)?
    {
        return Ok(false);
    }
    let clean = cmp
        .slots
        .iter()
        .position(|slot| slot.contained_err)
        .unwrap_or(cmp.slots.len());
    for keep in (2..cmp.slots.len().min(clean.saturating_add(1))).rev() {
        if cmp.slots[keep].flags & FLAG_EXTRA != 0
            || language
                .table
                .actions(cmp.slots[keep - 1].state, END)
                .is_empty()
        {
            continue;
        }
        if !stack_states_accept_end(language, &cmp.slots[..keep], pos, machine.work())? {
            continue;
        }
        if eof_suffix_price(source, &cmp.slots, keep, forest_price, pos, machine.work())?
            .is_some_and(|price| price < accepted_price)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn eof_suffix_price(
    source: &[u8],
    slots: &[StackValue],
    keep: usize,
    forest_price: u32,
    at: u32,
    work: Work<'_>,
) -> Result<Option<u32>, Refusal> {
    let Some(end_slot) = slots.get(keep) else {
        return Ok(None);
    };
    let end = end_slot.span.0;
    let mut start = None;
    let mut trees = 0u32;
    let Some(slice) = slots.get(1..keep) else {
        return Ok(None);
    };
    for slot in slice {
        work.require(at as usize, 1)?;
        if slot.flags & FLAG_EXTRA == 0 {
            start.get_or_insert(slot.span.0);
            trees = trees.saturating_add(slot.visible_weight);
        }
    }
    let Some(start) = start else {
        return Ok(None);
    };
    let Some(lines) = count_lines(source, start, end, at, work) else {
        work.require_checkpoint(at as usize)?;
        return Ok(None);
    };
    let span = end
        .saturating_sub(start)
        .saturating_add(LINE.saturating_mul(lines));
    let retained = TREE.saturating_mul(trees).saturating_add(span);
    Ok(forest_price.checked_sub(retained))
}

/// The two readings share a real closed group at EOF; an acceptance that invents a
/// non-closer postfix terminal and then requires a second EOF insertion has no observed
/// syntax justifying extending that group.
fn keeps_closed_group(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
) -> Result<bool, Refusal> {
    let [
        Step::Reduce {
            action:
                Action::Reduce {
                    production: gprod,
                    child_count,
                },
            ..
        },
        units @ ..,
    ] = cmp.halted_steps.as_slice()
    else {
        return Ok(false);
    };
    if *child_count < 3 {
        return Ok(false);
    }
    let Some((shared, continuation)) = cmp.accepted_steps.split_at_checked(cmp.halted_steps.len())
    else {
        return Ok(false);
    };
    if !EofComparison::reduces_match_prefix(shared, &cmp.halted_steps) {
        return Ok(false);
    }
    let [
        Step::Missing {
            symbol: postfix,
            after: post_after,
            ..
        },
        Step::Reduce {
            action:
                Action::Reduce {
                    production: wprod,
                    child_count: 2,
                },
            ..
        },
        completion @ ..,
    ] = continuation
    else {
        return Ok(false);
    };
    let language = machine.language();
    let cursor = cmp.cursor;
    let pos = cmp.pos;
    if *post_after != cursor
        || machine.is_nonterminal_or_aux(*postfix)
        || language.is_named(*postfix)
        || machine.is_closer_symbol(*postfix)
        || !cmp.trailing_closer_at_eof(machine, source, completion, Some(*postfix))?
    {
        return Ok(false);
    }
    let Some(grule) = language.productions.get(*gprod as usize) else {
        return Ok(false);
    };
    let Some(wrule) = language.productions.get(*wprod as usize) else {
        return Ok(false);
    };
    if cmp.slots.len() <= 1 || cmp.slots[1..].iter().any(|s| s.contained_err) {
        return Ok(false);
    }
    let Some(top) = cmp
        .slots
        .iter()
        .rev()
        .find(|s| s.flags & FLAG_EXTRA == 0)
        .copied()
    else {
        return Ok(false);
    };
    let Some(&open_sym) = grule.rhs.first() else {
        return Ok(false);
    };
    let Some(&close_sym) = grule.rhs.last() else {
        return Ok(false);
    };
    if machine.paired_closer(open_sym) != Some(close_sym)
        || !units.iter().all(|s| {
            matches!(
                s,
                Step::Reduce {
                    action: Action::Reduce { child_count: 1, .. },
                    ..
                }
            )
        })
    {
        return Ok(false);
    }
    Ok(top.span.1 == pos
        && language.grammar_is_visible(wrule.lhs)
        && wrule.rhs.as_ref() == [top.symbol, *postfix]
        && wrule.plain_step(1))
}

fn has_unmatched_paired_opener(machine: &Machine<'_>, slots: &[StackValue]) -> bool {
    unmatched_closer_at_slots(machine, slots, 0, true).is_some()
}

/// A return that only wraps an empty document (or unary document wrapper) prices the rewound
/// suffix; keep the halted forest when it preserves a visible completion the return loses.
fn keeps_eof_completion(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
    halted: &Frontier,
    forest_price: u32,
    returned: &Frontier,
    return_price: u32,
) -> Result<bool, Refusal> {
    if halted.head.dynamic != returned.head.dynamic {
        return Ok(false);
    }
    let Some((shared, popped, keep, caller_state, document)) = cmp.return_split() else {
        return Ok(false);
    };
    if keep == 0 || document.is_empty() {
        return Ok(false);
    }
    let language = machine.language();
    let Some((prefix_all, suffix_all)) = cmp.slots.split_at_checked(keep) else {
        return Ok(false);
    };
    let (Some(caller), Some(top)) = (prefix_all.last(), suffix_all.last()) else {
        return Ok(false);
    };
    let root_keep = prefix_all[1..].iter().all(|s| s.flags & FLAG_EXTRA != 0);
    let empty_document = root_keep
        && matches!(
            document,
            [Step::Reduce {
                action: Action::Reduce { child_count: 0, .. },
                ..
            }]
        );
    if !empty_document
        && (root_keep
            || !document.iter().all(|step| {
                matches!(
                    step,
                    Step::Reduce {
                        action: Action::Reduce { child_count: 1, .. },
                        ..
                    }
                )
            }))
    {
        return Ok(false);
    }
    if caller.state != caller_state
        || suffix_all
            .iter()
            .any(|s| s.flags & FLAG_EXTRA != 0 || s.contained_err)
    {
        return Ok(false);
    }
    let pos = cmp.pos;
    if is_hidden_end_projection(machine, halted, cmp.halted_steps.first(), pos)? {
        return Ok(false);
    }
    if top.span.1 != pos || top.visible_weight != 1 || !machine.is_nonterminal_or_aux(top.symbol) {
        return Ok(false);
    }
    let has_visible_reduce = |steps: &[Step]| {
        steps.iter().any(|step| {
            matches!(step, Step::Reduce { action: Action::Reduce { production, .. }, .. }
                if language.productions.get(*production as usize)
                    .is_some_and(|r| language.grammar_is_visible(r.lhs)))
        })
    };
    let local_completion = has_visible_reduce(&cmp.halted_steps[shared.len()..]);
    let prefix = &suffix_all[..suffix_all.len() - 1];
    if empty_document {
        if forest_price != return_price || popped == 0 {
            return Ok(false);
        }
        if shared.len() == cmp.halted_steps.len()
            && can_close_inner_eof_group(machine, &cmp.slots, keep, pos)?
        {
            return Ok(false);
        }
        let completed_prefix = prefix
            .iter()
            .rev()
            .take_while(|s| !machine.is_paired_opener(s.symbol))
            .any(|s| s.span.0 < s.span.1 && machine.is_nonterminal_or_aux(s.symbol));
        let has_unmatched_interior_opener =
            prefix.len() > 1 && has_unmatched_paired_opener(machine, &prefix[1..]);
        let multi_or_aliased_last = matches!(
            cmp.halted_steps.last(),
            Some(Step::Reduce { action: Action::Reduce { production, child_count }, .. })
                if *child_count > 1 || language.productions.get(*production as usize).is_some_and(|r| {
                    r.children.iter().any(|c| c.field != 0 || c.alias.is_some())
                })
        );
        return Ok((local_completion && completed_prefix)
            || (language.grammar_is_visible(top.symbol)
                && multi_or_aliased_last
                && has_unmatched_interior_opener));
    }
    let has_unmatched_opener = has_unmatched_paired_opener(machine, prefix);
    let visible_top =
        language.grammar_is_visible(top.symbol) || has_visible_reduce(&cmp.halted_steps);
    if !local_completion || !visible_top || !has_unmatched_opener {
        return Ok(false);
    }
    Ok(
        eof_suffix_price(source, &cmp.slots, keep, forest_price, pos, machine.work())?
            == Some(return_price),
    )
}

fn eof_halt_arbitration(
    machine: &Machine<'_>,
    source: &[u8],
    cmp: &EofComparison,
    (cand, cand_cost): (&Frontier, u32),
    (prev, prev_cost): (&Frontier, u32),
    eof_halt: bool,
    default_replace: bool,
) -> Result<(bool, LawId), Refusal> {
    let (halted, halted_cost, accepted, accepted_cost) = if eof_halt {
        (cand, cand_cost, prev, prev_cost)
    } else {
        (prev, prev_cost, cand, cand_cost)
    };
    let equal_price = cand_cost == prev_cost;
    let winning_law = if keeps_body_before_repeated_eof_closers(machine, cmp)? {
        Some(LawId::KeepsBodyBeforeRepeatedEofClosers)
    } else if unfinished_sibling_caller(machine, source, cmp, halted, accepted)? {
        Some(LawId::UnfinishedSiblingCaller)
    } else if keeps_closed_group(machine, source, cmp)? {
        Some(LawId::KeepsClosedGroup)
    } else if keeps_eof_completion(
        machine,
        source,
        cmp,
        halted,
        halted_cost,
        accepted,
        accepted_cost,
    )? {
        Some(LawId::KeepsEofCompletion)
    } else if keeps_unfinished_insertion_suffix(machine, source, cmp, halted_cost, accepted_cost)? {
        Some(LawId::KeepsUnfinishedInsertionSuffix)
    } else if owns_unfinished_eof_suffix(machine, source, cmp, halted, halted_cost, accepted_cost)?
    {
        Some(LawId::OwnsUnfinishedEofSuffix)
    } else if equal_price && keeps_unfinished_inner_group(machine, cmp)? {
        Some(LawId::KeepsUnfinishedInnerGroup)
    } else {
        None
    };
    Ok(match winning_law {
        Some(law) => (eof_halt, law),
        None => (default_replace, LawId::DefaultEofCost),
    })
}

fn discarded_repeat_prefix(
    machine: &Machine<'_>,
    cmp: &EofComparison,
    halted: &Frontier,
    accepted: &Frontier,
) -> Option<Head> {
    let (_, popped, keep, _, document) = cmp.return_split()?;
    let [prefix @ .., open, first, repeat] = cmp.slots.as_slice() else {
        return None;
    };
    if popped == 0
        || halted.head.dynamic != accepted.head.dynamic
        || document.is_empty()
        || !document.iter().all(|s| matches!(s, Step::Reduce { .. }))
        || [first, repeat]
            .iter()
            .any(|s| s.flags != 0 || s.contained_err || s.span.0 >= s.span.1)
    {
        return None;
    }
    let fold = machine.arena.journal(halted.head.journal?);
    let wrap = machine.arena.journal(fold.parent?);
    let Step::Reduce {
        action: Action::Reduce {
            production: pair,
            child_count: 2,
        },
        before: member,
        provisional: true,
        ..
    } = fold.step
    else {
        return None;
    };
    let Step::Reduce {
        action: Action::Reduce {
            production: unit,
            child_count: 1,
        },
        before: operand,
        provisional: true,
        ..
    } = wrap.step
    else {
        return None;
    };
    let language = machine.language();
    let pair = language.productions.get(pair as usize)?;
    let unit = language.productions.get(unit as usize)?;
    let raw = machine.arena.stack(halted.halted_raw?);
    let projected = machine.arena.stack(operand);
    let separator = machine.arena.stack(raw.parent?).value;
    let wrapped = machine.arena.stack(member);
    if projected.parent != raw.parent
        || wrapped.parent != raw.parent
        || raw.value.span.1 != cmp.pos
        || raw.value.span.0 >= cmp.pos
        || raw.value.span != projected.value.span
        || projected.value.visible_weight != 1
        || wrapped.value.visible_weight != 1
        || repeat.visible_weight != separator.visible_weight.saturating_add(1)
        || machine.is_nonterminal_or_aux(raw.value.symbol)
        || machine.is_nonterminal_or_aux(separator.symbol)
        || language.is_named(separator.symbol)
        || !language
            .lexer
            .string_token_at(separator.symbol, cmp.pos as usize, machine.work())
        || !language.grammar_is_visible(first.symbol)
        || pair.lhs != repeat.symbol
        || unit.lhs != first.symbol
        || unit.rhs.as_ref() != [projected.value.symbol]
        || !unit.plain_step(0)
        || unit.dynamic_precedence != 0
        || pair.dynamic_precedence != 0
        || language.is_visible(repeat.symbol)
        || pair.rhs.as_ref() != [separator.symbol, first.symbol]
        || !pair.plain_step(0)
        || !pair.plain_step(1)
    {
        return None;
    }
    let caller = prefix.last()?;
    let close = clean_shifted_opener(machine, caller.state, *open, true, true)?;
    let table = &language.table;
    let [
        Action::Shift {
            state,
            extra: false,
        },
    ] = table.actions(repeat.state, close)
    else {
        return None;
    };
    let public = language.public_states.transition(repeat.public, close);
    let cell = materialized_end_cell_for(language, *state, public)?;
    let group = language.productions.get(cell.prod_id as usize)?;
    if table.actions(separator.state, close) != table.actions(repeat.state, close)
        || !table.actions(*state, END).is_empty()
        || group.rhs.as_ref() != [open.symbol, first.symbol, repeat.symbol, close]
        || table.goto(caller.state, group.lhs).is_none()
        || !has_unmatched_paired_opener(machine, prefix.get(keep..)?)
    {
        return None;
    }
    Some(Head {
        stack: operand,
        journal: wrap.parent,
        ..halted.head
    })
}

fn arbitrate_eof_halt_vs_accept(
    machine: &Machine<'_>,
    source: &[u8],
    cand: &mut Frontier,
    prev: &mut Frontier,
    eof_halt: bool,
    separate_owners: bool,
) -> Result<bool, Refusal> {
    let (halted, accepted) = if eof_halt {
        (&*cand, &*prev)
    } else {
        (&*prev, &*cand)
    };
    let cmp = EofComparison::new(machine, halted, accepted)?;
    let prefix = cmp
        .as_ref()
        .and_then(|c| discarded_repeat_prefix(machine, c, halted, accepted));
    machine
        .work()
        .require_checkpoint(halted.head.cursor.pos as usize)?;
    if let Some(prefix) = prefix {
        trace::emit(|| RecoveryEvent::EofArbitration {
            pos: halted.head.cursor.pos,
            halted_cost: halted.cost,
            accepted_cost: accepted.cost,
            equal_price: halted.cost == accepted.cost,
            winner_halt: true,
            law: LawId::KeepsEofCompletion,
        });
        if eof_halt {
            cand.head = prefix;
        } else {
            prev.head = prefix;
        }
        return Ok(eof_halt);
    }
    if cmp
        .as_ref()
        .is_some_and(|c| discards_stalled_eof_insertion(machine, c))
    {
        trace::emit(|| RecoveryEvent::EofArbitration {
            pos: halted.head.cursor.pos,
            halted_cost: halted.cost,
            accepted_cost: accepted.cost,
            equal_price: halted.cost == accepted.cost,
            winner_halt: true,
            law: LawId::DiscardsStalledEofInsertion,
        });
        return Ok(eof_halt);
    }
    let (halted_cost, accepted_cost) = if let Some(c) = cmp.as_ref() {
        if let Some(disc) = folded_tail_discount(c) {
            (halted.cost, accepted.cost.saturating_sub(disc))
        } else {
            let bump = required_group_operand(machine, c, halted, accepted)
                .map_or(0, |w| TREE.saturating_mul(w));
            (halted.cost.saturating_add(bump), accepted.cost)
        }
    } else {
        (halted.cost, accepted.cost)
    };
    let (cand_cost, prev_cost) = if eof_halt {
        (halted_cost, accepted_cost)
    } else {
        (accepted_cost, halted_cost)
    };
    let cand_key = (cand_cost, Reverse(cand.head.dynamic));
    let prev_key = (prev_cost, Reverse(prev.head.dynamic));
    let default_replace = if cand_key != prev_key {
        cand_key < prev_key
    } else {
        cand.cost > 0 && (!separate_owners || cand.owner <= prev.owner)
    };
    let (winner_replace, law) = if default_replace != eof_halt
        && let Some(c) = cmp.as_ref()
    {
        eof_halt_arbitration(
            machine,
            source,
            c,
            (cand, cand_cost),
            (prev, prev_cost),
            eof_halt,
            default_replace,
        )?
    } else {
        (default_replace, LawId::DefaultEofCost)
    };
    trace::emit(|| RecoveryEvent::EofArbitration {
        pos: halted.head.cursor.pos,
        halted_cost,
        accepted_cost,
        equal_price: halted_cost == accepted_cost,
        winner_halt: winner_replace == eof_halt,
        law,
    });
    Ok(winner_replace)
}

/// Record the best finished candidate at EOF (`Accept` vs `Halt`), aligning hidden leaf operand
/// weight and enforcing the grammar-pure EOF arbitration laws.
pub(in crate::parse::recovery) fn record_finished(
    machine: &Machine<'_>,
    source: &[u8],
    finished: &mut Option<(Frontier, bool)>,
    mut cand: Frontier,
    eof_halt: bool,
    separate_owners: bool,
) -> Result<(), Refusal> {
    let replace = match finished {
        None => true,
        Some((prev, prev_halt)) if eof_halt == *prev_halt => {
            let cand_key = (cand.cost, Reverse(cand.head.dynamic));
            let prev_key = (prev.cost, Reverse(prev.head.dynamic));
            if cand_key != prev_key {
                cand_key < prev_key
            } else {
                cand.cost > 0 && (!separate_owners || cand.owner <= prev.owner)
            }
        }
        Some((prev, _)) => arbitrate_eof_halt_vs_accept(
            machine,
            source,
            &mut cand,
            prev,
            eof_halt,
            separate_owners,
        )?,
    };
    if replace {
        *finished = Some((cand, eof_halt));
    }
    Ok(())
}

fn state_has_unit_nonterminal_extra(
    language: &Language,
    state: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for (symbol, cell) in language.table.action_cells(state) {
        work.require(pos as usize, cell.len() + 1)?;
        for &action in cell {
            let Action::Shift {
                state: extra,
                extra: true,
            } = action
            else {
                continue;
            };
            if extra == state {
                continue;
            }
            let [
                Action::Shift {
                    state: consumed,
                    extra: false,
                },
            ] = language.table.actions(extra, symbol)
            else {
                continue;
            };
            let [
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            ] = language.table.actions(*consumed, END)
            else {
                continue;
            };
            if language
                .table
                .goto(extra, language.productions[*production as usize].lhs)
                .is_some_and(|target| language.table.actions(target, END) == [Action::Accept])
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Price a pending 1-child nonterminal extra at physical EOF, evaluated both in `raw_head`'s
/// state and across lookahead-free potential-reduction versions.
pub(in crate::parse::recovery) fn extra_end_prices_out(
    machine: &mut Machine<'_>,
    raw_head: Head,
    caller: StackId,
    estimate: u32,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let cheaper = RECOVERY_COST.saturating_add(MISSING);
    let cost = estimate.saturating_add(TREE);
    if cost <= cheaper {
        return Ok(false);
    }
    if kept_bare_terminal(machine, caller) {
        return Ok(false);
    }
    // Only a genuinely fresh error (`err_cost == 0` along the stack) may be priced out by a
    // pending nonterminal extra; stacks already carrying in-session inner errors are exempt.
    let mut scan = Some(raw_head.stack);
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.err_cost > 0 {
            return Ok(false);
        }
        scan = node.parent;
    }
    let raw_state = machine.arena.stack(raw_head.stack).value.state;
    if progress_dominates(cheaper, 1, cost)
        && state_has_unit_nonterminal_extra(machine.language(), raw_state, pos, work)?
    {
        return Ok(true);
    }
    let versions = insertion_versions(machine, raw_head, 0, true, work)?;
    for (v_head, v_chain) in versions {
        let vis_count = v_chain
            .iter()
            .filter(|act| match act {
                Action::Reduce { production, .. } => machine
                    .language()
                    .productions
                    .get(*production as usize)
                    .is_some_and(|p| machine.language().is_visible(p.lhs)),
                _ => false,
            })
            .count();
        let vis_reduces = u32::try_from(vis_count).unwrap_or(u32::MAX);
        let nodes = vis_reduces.saturating_add(1);
        let v_state = machine.arena.stack(v_head.stack).value.state;
        if progress_dominates(cheaper, nodes, cost)
            && state_has_unit_nonterminal_extra(machine.language(), v_state, pos, work)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}
