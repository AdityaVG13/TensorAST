//! EOF halted-forest pricing, layout discount, and best-past selection.
//! Layer 1 of `eof/*` above `primitives` (strictly acyclic).

use super::super::facts::{RECOVERY_COST, TREE, span_price};
use super::super::frontier::{Frontier, PastTag};
use super::super::machine::{Head, JournalId, Machine, StackId, StackValue, Step};
use super::primitives::{completes_accepting_document, journal_reduce_actions, top_non_extra};
use crate::control::{Refusal, Work};
use crate::language::SymbolRole;
use crate::table::Action;
use crate::tree::FLAG_EXTRA;
use std::cmp::Reverse;

/// Exact cost of halting an `ErrorMode` frontier at EOF (`Finish::Halt` / `recover_eof`),
/// accounting for remaining stack trees, already-contained inner error costs, island skips,
/// and span/line price through `upto` without double-counting `RECOVERY_COST`.
fn eof_forest_cost(
    machine: &Machine<'_>,
    source: &[u8],
    frontier: &Frontier,
    past_stack: StackId,
    upto: u32,
    work: Work<'_>,
) -> Result<u32, Refusal> {
    let mut cursor = Some(past_stack);
    let mut stack_trees = 0u32;
    let mut inner_err = 0u32;
    let (mut first, mut end) = match frontier.island_span {
        Some((lo, hi)) => (lo, hi),
        None => (u32::MAX, 0u32),
    };
    while let Some(id) = cursor {
        let node = machine.arena.stack(id);
        let Some(parent) = node.parent else {
            break;
        };
        let v = node.value;
        work.require(v.span.0 as usize, 1)?;
        inner_err = inner_err.saturating_add(v.err_cost);
        if v.flags & FLAG_EXTRA == 0 {
            let weight = if v.contained_err && v.empty_end.is_some_and(|e| e >= upto) {
                u32::from(v.visible_weight > 0)
            } else {
                v.visible_weight
            };
            stack_trees = stack_trees.saturating_add(weight);
        }
        first = first.min(v.span.0);
        end = end.max(v.span.1);
        cursor = Some(parent);
    }
    let span = if first == u32::MAX || end < first {
        0
    } else {
        let hi = end.max(upto);
        match span_price(source, first, hi, upto, work) {
            Some(price) => price,
            None => {
                work.require_checkpoint(first as usize)?;
                hi - first
            }
        }
    };
    Ok(RECOVERY_COST
        .saturating_add(TREE.saturating_mul(stack_trees.saturating_add(frontier.island_trees)))
        .saturating_add(inner_err)
        .saturating_add(span))
}

pub(super) fn eof_suffix_price(
    source: &[u8],
    slots: &[StackValue],
    keep: usize,
    forest_price: u32,
    at: u32,
    work: Work<'_>,
) -> Result<Option<u32>, Refusal> {
    let Some(([_, retained @ ..], [next, ..])) = slots.split_at_checked(keep) else {
        return Ok(None);
    };
    let mut first = u32::MAX;
    let mut trees = None;
    for slot in retained {
        work.require(at as usize, 1)?;
        first = first.min(slot.span.0);
        if slot.flags & FLAG_EXTRA == 0 {
            trees = Some(trees.unwrap_or(0u32).saturating_add(slot.visible_weight));
        }
    }
    let Some(trees) = trees else {
        return Ok(None);
    };
    let Some(span) = span_price(source, first, next.span.0, at, work) else {
        work.require_checkpoint(at as usize)?;
        return Ok(None);
    };
    let retained_price = TREE.saturating_mul(trees).saturating_add(span);
    Ok(forest_price.checked_sub(retained_price))
}

/// An invisible fold can lower the halted forest's price; apply only that discount to an empty
/// document return from the same past.
pub(in crate::parse::recovery) fn layout_return_price(
    machine: &Machine<'_>,
    source: &[u8],
    frontier: &Frontier,
    past_idx: usize,
    price: u32,
    upto: u32,
    work: Work<'_>,
) -> Result<u32, Refusal> {
    let (Some(&raw_past), Some(&raw_tag)) =
        (frontier.pasts.get(past_idx), frontier.past_tags.get(past_idx))
    else {
        return Ok(price);
    };
    let strip = |mut cur: Option<JournalId>| -> Result<Option<JournalId>, Refusal> {
        while let Some(jid) = cur {
            work.require(upto as usize, 1)?;
            let node = machine.arena.journal(jid);
            if matches!(node.step, Step::Skip { .. }) {
                cur = node.parent;
            } else {
                break;
            }
        }
        Ok(cur)
    };
    let is_fold = |from: Option<JournalId>, to: Option<JournalId>| -> Result<bool, Refusal> {
        let (from, mut cur) = (strip(from)?, strip(to)?);
        while let Some(jid) = cur {
            if cur == from {
                break;
            }
            work.require(upto as usize, 1)?;
            let node = machine.arena.journal(jid);
            let Step::Reduce {
                action: Action::Reduce { production, .. },
                ..
            } = node.step
            else {
                return Ok(false);
            };
            let rule = &machine.language().productions[production as usize];
            if machine.language().is_visible(rule.lhs)
                || rule
                    .children
                    .iter()
                    .any(|&c| c != crate::language::ChildInfo::default())
            {
                return Ok(false);
            }
            cur = node.parent;
            if cur == from {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let raw_cost = eof_forest_cost(machine, source, frontier, raw_past.stack, upto, work)?;
    let mut max_discount = 0u32;
    for (idx, &cand) in frontier.pasts.iter().enumerate() {
        work.require(upto as usize, 1)?;
        let Some(&tag) = (idx != past_idx).then(|| frontier.past_tags.get(idx)).flatten() else {
            continue;
        };
        if tag.unowned_alias
            || cand.cursor != raw_past.cursor
            || tag.owner != raw_tag.owner
            || cand.dynamic != raw_past.dynamic
        {
            continue;
        }
        if is_fold(raw_past.journal, cand.journal)? {
            max_discount = max_discount.max(
                raw_cost.saturating_sub(eof_forest_cost(
                    machine, source, frontier, cand.stack, upto, work,
                )?),
            );
        } else if is_fold(cand.journal, raw_past.journal)? {
            max_discount = max_discount.max(
                eof_forest_cost(machine, source, frontier, cand.stack, upto, work)?
                    .saturating_sub(raw_cost),
            );
        }
    }
    Ok(price.saturating_sub(max_discount))
}

/// True when `past` merely wraps a lone one-element repetition member via transparent unary
/// reductions and one plain visible unary rule.
fn wraps_a_lone_repeat_element(
    machine: &Machine<'_>,
    frontier: &Frontier,
    past_idx: usize,
    past: Head,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if past_idx == 0 || frontier.island_skips > 0 {
        return Ok(false);
    }
    let raw = frontier.pasts[0];
    let pos = frontier.head.cursor.pos;
    let raw_node = machine.arena.stack(raw.stack);
    let past_node = machine.arena.stack(past.stack);
    let (old, wrapped) = (raw_node.value, past_node.value);
    if past.dynamic != raw.dynamic
        || raw_node.parent != past_node.parent
        || old.contained_err
        || old.flags & FLAG_EXTRA != 0
        || old.visible_weight != 1
        || wrapped.visible_weight != 1
        || old.span.1 != pos
        || old.span.0 >= old.span.1
        || wrapped.span != old.span
    {
        return Ok(false);
    }
    let language = machine.language();
    let is_rep = language
        .symbol(old.symbol)
        .is_some_and(|i| i.role == SymbolRole::Auxiliary)
        && language
            .productions
            .iter()
            .any(|p| p.lhs == old.symbol && p.rhs.len() >= 2 && p.rhs.first() == Some(&old.symbol));
    if !is_rep || !language.grammar_is_visible(wrapped.symbol) {
        return Ok(false);
    }
    let (reached, chain) =
        journal_reduce_actions(machine, past.journal, raw.journal, 32, false, pos, work)?;
    if !reached || chain.is_empty() {
        return Ok(false);
    }
    let Some((&last, units)) = chain.split_last() else {
        return Ok(false);
    };
    Ok(units
        .iter()
        .all(|&u| crate::parse::actions::transparent_unit(language, u))
        && matches!(
            last,
            Action::Reduce {
                production,
                child_count: 1
            } if language
                .productions
                .get(production as usize)
                .is_some_and(|r| r.plain_step(0))
        ))
}

/// True when `next` is a speculative reduction lineage over `prior` that adds no new owner
/// to the halted EOF forest.
fn same_eof_lineage(
    machine: &Machine<'_>,
    prior_idx: usize,
    prior: Head,
    next: Head,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if prior.journal == next.journal {
        return Ok(true);
    }
    let (reached, suffix) =
        journal_reduce_actions(machine, next.journal, prior.journal, 64, false, pos, work)?;
    if !reached {
        return Ok(false);
    }
    if suffix.is_empty() {
        return Ok(true);
    }
    let language = machine.language();
    let prior_top = machine.arena.stack(prior.stack).value;
    let raw_hidden_leaf = prior_idx == 0
        && prior_top.visible_weight == 0
        && !prior_top.contained_err
        && prior_top.span.0 < prior_top.span.1
        && !machine.is_nonterminal_or_aux(prior_top.symbol);
    let mut transparent = true;
    for &step in &suffix {
        work.require(pos as usize, 1)?;
        if crate::parse::actions::transparent_unit(language, step) {
            continue;
        }
        transparent = false;
        if raw_hidden_leaf {
            break;
        }
        if machine.visible_nodes_for(step) != 0 {
            return Ok(false);
        }
    }
    if transparent {
        return Ok(false);
    }
    if let [alias @ Action::Reduce { child_count: 1, .. }] = suffix.as_slice()
        && prior_idx == 0
        && let Some((_, _, top_val)) = top_non_extra(machine, prior.stack, pos, work)?
    {
        return Ok(!crate::parse::actions::aliases_visible_leaf(
            language,
            *alias,
            top_val.symbol,
        ));
    }
    Ok(true)
}

/// Return the visible unit reduction of a raw EOF handle leaf when the reference would publish it:
/// `recover_eof` keeps the leaf beside its reduction inside one ERROR, and `select_tree` takes the
/// later (reduced) path at equal cost and dynamic precedence.
fn eof_unit_display(
    machine: &mut Machine<'_>,
    source: &[u8],
    frontier: &Frontier,
    raw: Head,
    raw_cost: u32,
    upto: u32,
    work: Work<'_>,
) -> Result<Option<Head>, Refusal> {
    let pos = frontier.head.cursor.pos;
    let Some((_, _, leaf)) = top_non_extra(machine, raw.stack, pos, work)? else {
        return Ok(None);
    };
    let state = machine.arena.stack(raw.stack).value.state;
    let mut non_empty = machine
        .potential_reductions(state)?
        .iter()
        .copied()
        .filter(|a| matches!(a, Action::Reduce { child_count, .. } if *child_count > 0));
    let (
        Some(
            unit @ Action::Reduce {
                production,
                child_count: 1,
            },
        ),
        None,
    ) = (non_empty.next(), non_empty.next())
    else {
        return Ok(None);
    };
    let language = machine.language();
    if !language
        .productions
        .get(production as usize)
        .is_some_and(|rule| language.is_visible(rule.lhs))
        || crate::parse::actions::aliases_visible_leaf(language, unit, leaf.symbol)
    {
        return Ok(None);
    }
    let Some(wrapped) = machine.apply_potential_reduce(raw, unit)? else {
        return Ok(None);
    };
    let wrapped_state = machine.arena.stack(wrapped.stack).value.state;
    if wrapped.dynamic < raw.dynamic
        || completes_accepting_document(machine, wrapped.stack)?
        || !machine.state_has_shift(wrapped_state)?
        || machine
            .potential_reductions(wrapped_state)?
            .iter()
            .any(|a| matches!(a, Action::Reduce { child_count, .. } if *child_count > 0))
    {
        return Ok(None);
    }
    let cost = eof_forest_cost(machine, source, frontier, wrapped.stack, upto, work)?;
    Ok((cost == raw_cost).then_some(wrapped))
}

/// Choose the lowest-cost completed past for `Finish::Halt` at EOF, returning `(head, tag, cost)`
/// and, for a raw `CompleteHandle` leaf, the equal-cost unit reduction to publish instead.
pub(in crate::parse::recovery) fn best_halted_past(
    machine: &mut Machine<'_>,
    source: &[u8],
    frontier: &Frontier,
    upto: u32,
    complete_handle: bool,
    work: Work<'_>,
) -> Result<(Head, PastTag, u32, Option<Head>), Refusal> {
    let default_tag = PastTag {
        owner: frontier.owner,
        origin: frontier.origin,
        is_twin: false,
        unowned_alias: false,
        floor_depth: 0,
    };
    if !frontier.pasts.is_empty() {
        let mut best: Option<(usize, Head, PastTag, u32)> = None;
        for (idx, &past) in frontier.pasts.iter().enumerate() {
            let tag = frontier.past_tags.get(idx).copied().unwrap_or(default_tag);
            if tag.unowned_alias
                || completes_accepting_document(machine, past.stack)?
                || wraps_a_lone_repeat_element(machine, frontier, idx, past, work)?
            {
                continue;
            }
            let mut cand = past;
            cand.cursor = frontier.head.cursor;
            cand.look = frontier.head.look;
            cand.phase = frontier.head.phase;
            let cost = eof_forest_cost(machine, source, frontier, cand.stack, upto, work)?;
            let take = match best {
                None => true,
                Some((best_idx, best_head, best_tag, best_cost)) => {
                    if (cost, Reverse(cand.dynamic)) != (best_cost, Reverse(best_head.dynamic)) {
                        (cost, Reverse(cand.dynamic)) < (best_cost, Reverse(best_head.dynamic))
                    } else if cost > 0 {
                        let same_lineage = tag.owner == best_tag.owner
                            && same_eof_lineage(
                                machine,
                                best_idx,
                                best_head,
                                cand,
                                frontier.head.cursor.pos,
                                work,
                            )?;
                        let paired = !same_lineage
                            && tag.is_twin
                            && !best_tag.is_twin
                            && tag.owner == best_tag.owner
                            && super::super::frontier::same_repair(machine, best_head, cand, work)?;
                        !(same_lineage || paired)
                    } else {
                        false
                    }
                }
            };
            if take {
                best = Some((idx, cand, tag, cost));
            }
        }
        if let Some((_, head, tag, cost)) = best {
            let display = if complete_handle && head.stack == frontier.head.stack {
                eof_unit_display(machine, source, frontier, head, cost, upto, work)?
            } else {
                None
            };
            return Ok((head, tag, cost, display));
        }
    }
    let best_head = frontier.head;
    let best_tag = default_tag;
    let mut cur = best_head;
    for _ in 0..8 {
        let st = machine.arena.stack(cur.stack).value.state;
        let reds = machine.potential_reductions(st)?;
        let mut non_empty = reds
            .iter()
            .copied()
            .filter(|a| matches!(a, Action::Reduce { child_count, .. } if *child_count > 0));
        let (Some(only), None) = (non_empty.next(), non_empty.next()) else {
            break;
        };
        let Some(reduced) = machine.apply_potential_reduce(cur, only)? else {
            break;
        };
        if completes_accepting_document(machine, reduced.stack)? {
            break;
        }
        cur = reduced;
    }
    let cost = eof_forest_cost(machine, source, frontier, cur.stack, upto, work)?;
    Ok((cur, best_tag, cost, None))
}
