//! Closer-insertion EOF returns and enclosing-group completion proofs.
//! Layer 4 of `eof/*` above `primitives`, `sibling_gates`, and `slot_viability` (strictly acyclic).

use super::super::facts::{MISSING, RECOVERY_COST};
use super::super::machine::{
    Head, HeadPhase, Machine, Observation, Operator, RecoveryOutcome, StackId, StackValue,
    preferred_eof_unit, try_insert_with_pre_shift,
};
use super::primitives::{
    apply_reduce_or_potential, completes_accepting_document, observes_held, stack_accepts_end,
    stack_contains, top_non_extra,
};
use super::sibling_gates::{CloserReturnSpec, eof_return_before_closer};
use super::slot_viability::eof_closer_reaches_goal;
use crate::control::{Refusal, Work};
use crate::language::{END, SymbolId};
use crate::parse::input::Input;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

struct CloserSearch {
    clean_caller: Head,
    caller_state: StateId,
    look: Observation,
    expected_closer: Option<SymbolId>,
    open_depth: usize,
}

fn find_inner_closer_opener(
    machine: &Machine<'_>,
    caller: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Option<SymbolId>, usize)>, Refusal> {
    let mut scan = Some(caller);
    let mut non_extra_seen = 0usize;
    let mut expected_closer: Option<SymbolId> = None;
    let mut opener_depth: Option<usize> = None;
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        let v = node.value;
        if v.flags & FLAG_EXTRA == 0 && node.parent.is_some() {
            non_extra_seen += 1;
            if non_extra_seen >= 2 && v.span.1 > v.span.0 {
                if let Some(closer) = machine.paired_closer(v.symbol) {
                    if v.contained_err {
                        return Ok(None);
                    }
                    expected_closer = Some(closer);
                    opener_depth = Some(node.depth_non_extra);
                    break;
                }
                if machine.is_paired_opener(v.symbol) {
                    if v.contained_err {
                        return Ok(None);
                    }
                    opener_depth = Some(node.depth_non_extra);
                    break;
                }
                if machine.is_nonterminal_or_aux(v.symbol)
                    && let Some(closer) = opener_wrapper_closer(machine, v.symbol, pos)?
                {
                    if v.contained_err {
                        return Ok(None);
                    }
                    expected_closer = Some(closer);
                    opener_depth = Some(node.depth_non_extra);
                    break;
                }
            }
        }
        scan = node.parent;
    }
    // Must have an observed non-extra header strictly below the opener (`root = 1, header = 2, opener >= 3`).
    Ok(opener_depth.filter(|&d| d > 2).map(|d| (expected_closer, d)))
}

fn wrap_eof_leaf_tail(
    machine: &mut Machine<'_>,
    base_past: Head,
    caller: StackId,
    work: Work<'_>,
) -> Result<Head, Refusal> {
    let pos = base_past.cursor.pos;
    let caller_depth = machine.arena.stack(caller).depth_non_extra;
    let mut wrapped_past = base_past;
    let Some((leaf_id, _, leaf_val)) = top_non_extra(machine, wrapped_past.stack, pos, work)?
    else {
        return Ok(wrapped_past);
    };
    let leaf_depth = machine.arena.stack(leaf_id).depth_non_extra;
    if leaf_depth <= caller_depth
        || leaf_val.span.1 <= leaf_val.span.0
        || leaf_val.contained_err
        || !machine.is_visible_symbol(leaf_val.symbol)
    {
        return Ok(wrapped_past);
    }
    for _ in 0..8 {
        work.require(pos as usize, 1)?;
        let top_node = machine.arena.stack(wrapped_past.stack);
        let reds = machine.potential_reductions(top_node.value.state)?;
        let eligible: Vec<Action> = reds
            .iter()
            .copied()
            .filter(|a| {
                matches!(
                    a,
                    Action::Reduce { child_count, .. }
                        if *child_count > 0
                            && top_node.depth_non_extra.saturating_sub(usize::from(*child_count))
                                >= caller_depth
                )
            })
            .collect();
        let chosen = match eligible.as_slice() {
            [only] => Some(*only),
            [] => None,
            many => preferred_eof_unit(machine, wrapped_past.stack, many, work, pos)?,
        };
        let Some(only) = chosen else {
            break;
        };
        let Some(reduced) = machine.apply_potential_reduce(wrapped_past, only)? else {
            break;
        };
        if completes_accepting_document(machine, reduced.stack)? {
            break;
        }
        if !stack_contains(machine, reduced.stack, caller, pos, work)? {
            break;
        }
        wrapped_past = reduced;
    }
    Ok(wrapped_past)
}

fn select_eof_return_closer(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    search: &CloserSearch,
    work: Work<'_>,
) -> Result<Option<(SymbolId, Vec<Action>)>, Refusal> {
    let pos = search.clean_caller.cursor.pos;
    let candidates: Vec<SymbolId> = machine
        .language()
        .table
        .action_cells(search.caller_state)
        .map(|(sym, _)| sym)
        .filter(|&sym| {
            sym != END
                && !machine.is_nonterminal_or_aux(sym)
                && !machine.language().is_named(sym)
                && machine.is_closer_quote_or_terminator(sym)
                && search.expected_closer.is_none_or(|exp| {
                    machine.language().public_symbol(sym) == machine.language().public_symbol(exp)
                })
        })
        .collect();
    let mut selected: Option<(SymbolId, Vec<Action>)> = None;
    for closer in candidates {
        work.require(pos as usize, 1)?;
        if !literal_boundary(machine, closer, pos, work)? {
            continue;
        }
        let Some(site) = try_insert_with_pre_shift(
            machine,
            input,
            work,
            search.clean_caller,
            closer,
            true,
        )?
        else {
            continue;
        };
        if site.inserted.cursor != search.clean_caller.cursor {
            continue;
        }
        let mut probe = site.inserted;
        probe.look = Some(search.look);
        if !eof_closer_reaches_goal(
            machine,
            input,
            work,
            search.clean_caller,
            closer,
            &site,
            probe,
        )? {
            continue;
        }
        if eof_closer_owns_group_and_accepts(
            machine,
            input,
            work,
            probe,
            closer,
            search.open_depth,
        )? {
            if selected.is_some() {
                return Ok(None);
            }
            selected = Some((closer, site.pre_reduces));
        }
    }
    Ok(selected)
}

/// At exact physical EOF with zero padding, when an error island pops back to an enclosing
/// caller that owns a real header + clean paired opener + observed body and cannot accept `END`
/// directly, check whether reducing the caller prefix on a unique closing delimiter and
/// inserting that ONE closer reduces a handle owning both header and opener and reaches
/// `Action::Accept`.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn eof_return_with_closer(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    work: Work<'_>,
    base_past: Head,
    caller: StackId,
    current_cost: u32,
    island_span: Option<(u32, u32)>,
    island_trees: u32,
    competes_with_insertion: bool,
    is_raw_past: bool,
) -> Result<Option<(Head, u32, u32, u32)>, Refusal> {
    if competes_with_insertion
        && let Some(returned) = eof_return_before_closer(
            machine,
            input,
            source,
            work,
            CloserReturnSpec {
                base_past,
                caller,
                current_cost,
                island_span,
                island_trees,
                is_raw_past,
            },
        )?
    {
        return Ok(Some(returned));
    }
    let Some(look) = base_past.look else {
        return Ok(None);
    };
    let cursor = base_past.cursor;
    let end_byte = input.end_byte();
    if look.after.pos != end_byte
        || look.after.snapshot != cursor.snapshot
        || (cursor.pos < end_byte && !input.separator_span(cursor.pos, end_byte))
    {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(cursor.pos as usize)?;
    let caller_state = machine.arena.stack(caller).value.state;
    if cursor.pos == end_byte
        && !observes_held(input, caller_state, cursor, (look.token, look.after), work)?
    {
        return Ok(None);
    }
    work.require_checkpoint(cursor.pos as usize)?;

    let Some((expected_closer, open_depth)) =
        find_inner_closer_opener(machine, caller, cursor.pos, work)?
    else {
        return Ok(None);
    };

    let wrapped_past = wrap_eof_leaf_tail(machine, base_past, caller, work)?;
    let caller_state = machine.arena.stack(caller).value.state;
    let clean_caller = Head {
        stack: caller,
        cursor: base_past.cursor,
        look: Some(look),
        phase: HeadPhase::Normal,
        ..base_past
    };
    let search = CloserSearch {
        clean_caller,
        caller_state,
        look,
        expected_closer,
        open_depth,
    };
    let Some((closer, pre_reduces)) = select_eof_return_closer(machine, input, &search, work)?
    else {
        return Ok(None);
    };
    let Some((returned, return_cost, popped_count, ret_start)) = machine
        .return_with_island_unchecked(
            source,
            wrapped_past,
            caller,
            current_cost,
            island_span,
            island_trees,
        )?
    else {
        return Ok(None);
    };
    let mut pre = returned;
    pre.look = Some(look);
    for act in pre_reduces {
        let Some(next) = machine.apply_potential_reduce(pre, act)? else {
            return Ok(None);
        };
        pre = next;
    }
    let RecoveryOutcome::Continue(mut closed) =
        machine.apply(input, pre, Operator::InsertMissing(closer))?
    else {
        return Ok(None);
    };
    closed.phase = HeadPhase::Normal;
    let total_cost = return_cost
        .saturating_add(RECOVERY_COST)
        .saturating_add(MISSING);
    Ok(Some((closed, total_cost, popped_count, ret_start)))
}

/// Verify that reducing after inserting `closer` executes a multi-child visible reduction whose
/// handle starts strictly below `open_depth` (owning an observed header before a clean literal
/// opener and observed body after it), and then reaches `Action::Accept`.
fn eof_closer_owns_group_and_accepts(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    mut probe: Head,
    closer: SymbolId,
    open_depth: usize,
) -> Result<bool, Refusal> {
    let held = probe.look.map(|l| (l.token, l.after));
    let mut opener_initial: Option<StackValue> = None;
    let mut cur = Some(probe.stack);
    while let Some(id) = cur {
        work.require(probe.cursor.pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 && node.depth_non_extra == open_depth {
            opener_initial = Some(node.value);
            break;
        }
        cur = node.parent;
    }
    let Some(initial_open) = opener_initial else {
        return Ok(false);
    };
    for _ in 0..24 {
        work.require(probe.cursor.pos as usize, 1)?;
        let st = machine.arena.stack(probe.stack).value.state;
        if let Some(expected) = held
            && !observes_held(input, st, probe.cursor, expected, work)?
        {
            return Ok(false);
        }
        let act = crate::parse::actions::action(machine.language(), st, END).or_else(|| {
            crate::parse::actions::action(machine.language(), st, closer)
                .filter(|a| matches!(a, Action::Reduce { .. }))
        });
        match act {
            Some(a @ Action::Reduce { child_count, .. }) if child_count > 1 => {
                let top_depth = machine.arena.stack(probe.stack).depth_non_extra;
                let handle_start_depth = top_depth.saturating_sub(usize::from(child_count)) + 1;
                if handle_start_depth > open_depth {
                    let Some(next) = apply_reduce_or_potential(machine, input, probe, a)? else {
                        return Ok(false);
                    };
                    probe = next;
                    continue;
                }
                if handle_start_depth == open_depth || top_depth <= open_depth {
                    return Ok(false);
                }
                let Some((lhs, children)) = crate::parse::actions::node(machine.language(), a)
                else {
                    return Ok(false);
                };
                if !machine.language().grammar_is_visible(lhs) {
                    return Ok(false);
                }
                let Some((_, _, slice)) = machine.reduce_handle_summary(probe, child_count)?
                else {
                    return Ok(false);
                };
                let non_extra: Vec<StackValue> = slice
                    .iter()
                    .copied()
                    .filter(|v| v.flags & FLAG_EXTRA == 0)
                    .collect();
                let rhs: Vec<SymbolId> = non_extra.iter().map(|v| v.symbol).collect();
                if !matches_observed_rhs(machine, lhs, children, &rhs, probe.cursor.pos, work)? {
                    return Ok(false);
                }
                let open_pos = open_depth - handle_start_depth;
                let Some(&opener) = non_extra.get(open_pos) else {
                    return Ok(false);
                };
                let observed = |v: &StackValue| v.span.0 < v.span.1;
                if !non_extra[..open_pos].iter().any(observed)
                    || opener.contained_err
                    || !observed(&opener)
                    || (opener.state, opener.symbol, opener.span)
                        != (initial_open.state, initial_open.symbol, initial_open.span)
                    || !literal_boundary(machine, opener.symbol, probe.cursor.pos, work)?
                    || !non_extra[open_pos + 1..].iter().any(observed)
                {
                    return Ok(false);
                }
                if stack_accepts_end(machine, probe, work)? {
                    return Ok(true);
                }
                let reduced_probe = machine.apply_potential_reduce(probe, a)?.unwrap_or(probe);
                return nested_eof_close_accepts(machine, input, work, reduced_probe, closer);
            }
            Some(a @ Action::Reduce { child_count: 1, .. }) => {
                let Some(next) = apply_reduce_or_potential(machine, input, probe, a)? else {
                    return Ok(false);
                };
                probe = next;
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

fn matches_observed_rhs(
    machine: &Machine<'_>,
    lhs: SymbolId,
    children: &[crate::language::ChildInfo],
    rhs: &[SymbolId],
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for rule in machine.productions_of(lhs, pos)? {
        work.require(pos as usize, children.len() + 1)?;
        if &rule.children[..] == children && &rule.rhs[..] == rhs {
            return Ok(true);
        }
    }
    Ok(false)
}

fn literal_boundary(
    machine: &Machine<'_>,
    symbol: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    work.require(pos as usize, 1)?;
    let language = machine.language();
    let literal = if !machine.is_nonterminal_or_aux(symbol) {
        symbol
    } else {
        let mut wrappers = machine.productions_of(symbol, pos)?;
        let Some([literal]) = wrappers.next().map(|r| &r.rhs[..]) else {
            return Ok(false);
        };
        if wrappers.next().is_some() || machine.is_nonterminal_or_aux(*literal) {
            return Ok(false);
        }
        *literal
    };
    Ok(!language.is_named(literal) && language.lexer.string_token_at(literal, pos as usize, work))
}

fn nested_eof_close_accepts(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    mut probe: Head,
    closer: SymbolId,
) -> Result<bool, Refusal> {
    let start_cursor = probe.cursor;
    for _ in 0..16 {
        work.require(probe.cursor.pos as usize, 1)?;
        let st = machine.arena.stack(probe.stack).value.state;
        match crate::parse::actions::action(machine.language(), st, closer) {
            Some(a @ Action::Reduce { .. }) => {
                let Some(next) = machine.apply_potential_reduce(probe, a)? else {
                    return Ok(false);
                };
                probe = next;
            }
            _ => break,
        }
    }
    let RecoveryOutcome::Continue(inserted) =
        machine.apply(input, probe, Operator::InsertMissing(closer))?
    else {
        return Ok(false);
    };
    if inserted.cursor != start_cursor {
        return Ok(false);
    }
    let mut cur = inserted;
    let mut reduced = false;
    for _ in 0..24 {
        work.require(cur.cursor.pos as usize, 1)?;
        let st = machine.arena.stack(cur.stack).value.state;
        match crate::parse::actions::action(machine.language(), st, END) {
            Some(Action::Accept) => return Ok(reduced),
            Some(a @ Action::Reduce { .. }) => {
                let Some(next) = machine.apply_potential_reduce(cur, a)? else {
                    return Ok(false);
                };
                reduced = true;
                if completes_accepting_document(machine, next.stack)? {
                    return Ok(true);
                }
                cur = next;
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

fn opener_wrapper_closer(
    machine: &Machine<'_>,
    sym: SymbolId,
    pos: u32,
) -> Result<Option<SymbolId>, Refusal> {
    let mut found = None;
    for rule in machine.productions_of(sym, pos)? {
        if let [only] = *rule.rhs {
            let Some(closer) = machine.paired_closer(only) else {
                return Ok(None);
            };
            if found.is_some_and(|prior| prior != closer) {
                return Ok(None);
            }
            found = Some(closer);
        }
    }
    Ok(found)
}
