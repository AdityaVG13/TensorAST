//! Reference-table EOF missing-token viability proofs and EOF target/root filters.
//! Layer 3 of `eof/*` above `primitives`, `gates`, and `terminator_gates`.

use super::super::facts::has_longer_suffix;
use super::super::machine::{
    EofOwners, Head, JournalId, Machine, Observation, PreShiftInsert, ReturnTarget, StackId,
    StackValue, try_insert_with_pre_shift,
};
use super::super::trace::{self, RecoveryEvent};
use super::gates::{
    EofMissingCtx, EofMissingOutcome, EofReduceMode, EofSlotKind, after_inner_terminator,
    caller_end_reduction, empty_group_end, legacy_shadow_active, materialized_end_cell_for,
    resolve_materialized_end_cell,
};
use super::primitives::{
    insertion_versions, observes_held, reduce_to_group_close, stack_accepts_end, stacks_match,
    top_non_extra, walk_hidden_units,
};
use super::terminator_gates::{
    close_before_outer_terminal, earlier_eof_caller_accepts, eof_witness_valid,
    has_enclosing_quote_closer, required_terminator, returns_to_failed_end,
    scanner_continuation_accepts, try_optional_word_closer, walk_hidden_unit_owner,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, Language, SymbolId, SymbolRole};
use crate::parse::deferred::{ProbeCursor, ProbeToken};
use crate::parse::input::Input;
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

/// Lookahead-free reachability check for `Shared` pre-shift slots at EOF, using
/// `insertion_versions(..., merge_stacks=true)`.
fn eof_slot_reachable(
    machine: &mut Machine<'_>,
    seed: Head,
    goal_stack: StackId,
    stored: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = seed.cursor.pos;
    let goal_state = machine.arena.stack(goal_stack).value.state;
    let goal_len = machine.arena.stack(goal_stack).height;
    let versions = insertion_versions(machine, seed, stored, true, work)?;
    for (head, _) in &versions {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(head.stack);
        if node.value.state == goal_state && node.height == goal_len {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when `action` reduces a production `L -> prefix sym` that also has an optional-terminator
/// sibling production `L -> prefix` without `sym`, checking actual popped stack symbols.
fn is_optional_terminator_reduce(
    machine: &Machine<'_>,
    stack: StackId,
    action: Action,
    symbol: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Action::Reduce {
        production,
        child_count,
    } = action
    else {
        return Ok(false);
    };
    if child_count < 2 {
        return Ok(false);
    }
    let language = machine.language();
    let Some(rule) = language.productions.get(production as usize) else {
        return Ok(false);
    };
    let popped: Vec<SymbolId> =
        match extract_handle(machine, stack, usize::from(child_count), pos, work)? {
            Some((handle, _, _)) => handle.into_iter().map(|v| v.symbol).collect(),
            None => rule.rhs.to_vec(),
        };
    if popped.last() != Some(&symbol) || popped.len() < 2 {
        return Ok(false);
    }
    let prefix = &popped[..popped.len() - 1];
    if prefix == [rule.lhs] && !language.grammar_is_visible(rule.lhs) {
        return Ok(true);
    }
    Ok(machine
        .productions_of(rule.lhs, pos)?
        .any(|other| other.rhs.as_ref() == prefix || other.rhs.is_empty()))
}

/// True when `lhs` is an auxiliary left-recursive repetition symbol.
fn started_repetition(
    machine: &Machine<'_>,
    lhs: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if !machine
        .language()
        .symbol(lhs)
        .is_some_and(|info| info.role == SymbolRole::Auxiliary)
    {
        return Ok(false);
    }
    for prod in machine.productions_of(lhs, pos)? {
        work.require(pos as usize, 1)?;
        if prod.rhs.len() >= 2 && prod.rhs.first() == Some(&lhs) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when some LR state in the table executes the same reduction node on `END`
/// under an identical external-scanner validity set.
fn matching_end_mode(
    machine: &Machine<'_>,
    reduction: Action,
    target_mode: u16,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let table = &language.table;
    let Some(target_externals) = table.valid_externals(target_mode) else {
        return Ok(false);
    };
    for row in machine.end_states(pos)? {
        if !row.reduces_to(language, reduction, work, pos as usize)? {
            continue;
        }
        let state = row.state;
        let Some((_, other_mode)) = table.modes(state) else {
            continue;
        };
        if other_mode == target_mode {
            return Ok(true);
        }
        let Some(valid) = table.valid_externals(other_mode) else {
            continue;
        };
        work.require(pos as usize, valid.len())?;
        if valid == target_externals {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Extract the `count` non-extra stack items at the top of `stack` in left-to-right order,
/// plus the `StackId` of the first (oldest) handle node and whether any extra `ERROR` island
/// sits within that handle.
fn extract_handle(
    machine: &Machine<'_>,
    stack: StackId,
    count: usize,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Vec<StackValue>, StackId, bool)>, Refusal> {
    let mut cur = Some(stack);
    let mut has_island = false;
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            break;
        }
        if node.value.is_error_node || node.value.symbol == ERROR {
            has_island = true;
        }
        cur = node.parent;
    }
    let mut handle = Vec::with_capacity(count);
    let mut first_id = stack;
    while handle.len() < count {
        let Some(id) = cur else {
            return Ok(None);
        };
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.parent.is_none() {
            return Ok(None);
        }
        if node.value.flags & FLAG_EXTRA != 0 {
            if node.value.is_error_node || node.value.symbol == ERROR {
                has_island = true;
            }
        } else {
            first_id = id;
            handle.push(node.value);
        }
        cur = node.parent;
    }
    handle.reverse();
    Ok(Some((handle, first_id, has_island)))
}

/// Collect all non-extra `(state, symbol)` pairs from `stack` downwards (newest-first, fuel-metered).
fn non_extra_prefix(
    machine: &Machine<'_>,
    stack: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<(StateId, SymbolId)>, Refusal> {
    let mut out = Vec::new();
    let mut cur = Some(stack);
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            out.push((node.value.state, node.value.symbol));
        }
        cur = node.parent;
    }
    Ok(out)
}

/// A quote closer can occupy a MISSING slot even if EOF cannot yet finish its caller,
/// when the observed quote + content form one handle and the resulting stack reaches the
/// enclosing group's closer.
fn nested_quote_continuation(
    machine: &mut Machine<'_>,
    pre_shift: Head,
    first_id: StackId,
    symbol: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let open_node = machine.arena.stack(first_id);
    let open = open_node.value;
    let open_depth = open_node.depth_non_extra;
    let open_parent = open_node.parent;
    let tail = machine.arena.stack(pre_shift.stack).value;
    if open.flags & FLAG_EXTRA != 0
        || open.contained_err
        || tail.flags & FLAG_EXTRA != 0
        || tail.contained_err
        || open.symbol != symbol
        || !machine.is_quote_terminal(symbol)
        || open.span.0 >= open.span.1
        || open.span.1 > tail.span.0
        || tail.span.0 >= tail.span.1
        || tail.span.1 != pos
    {
        return Ok(false);
    }
    let Some(outer) = has_enclosing_quote_closer(machine, open_parent, pos, work)? else {
        return Ok(false);
    };
    let Some((after, _, rhs, _, _)) = after_inner_terminator(machine, pre_shift, symbol, work)?
    else {
        return Ok(false);
    };
    let after_node = machine.arena.stack(after.stack);
    if rhs.first() != Some(&symbol)
        || rhs.last() != Some(&symbol)
        || after_node.depth_non_extra != open_depth
        || after_node.value.span.0 != open.span.0
    {
        return Ok(false);
    }
    reduce_to_group_close(machine, after, outer, work)
}

fn completes_repaired_handle(
    language: &Language,
    reduction: Action,
    handle: &[StackValue],
    terminal: SymbolId,
) -> bool {
    let Action::Reduce { production, .. } = reduction else {
        return false;
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return false;
    };
    let Some((&close, prefix)) = rule.rhs.split_last() else {
        return false;
    };
    prefix.len() >= 2
        && close == terminal
        && !language.is_named(terminal)
        && language.grammar_is_visible(rule.lhs)
        && rule.plain_step(prefix.len())
        && handle
            .iter()
            .map(|v| (v.symbol, v.span.0 < v.span.1))
            .eq(prefix.iter().map(|&s| (s, true)))
}

fn completes_bound_field(
    language: &Language,
    reduction: Action,
    handle: &[StackValue],
    terminal: SymbolId,
) -> bool {
    let Action::Reduce { production, .. } = reduction else {
        return false;
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return false;
    };
    let [prefix @ .., field, close] = rule.rhs.as_ref() else {
        return false;
    };
    !prefix.is_empty()
        && *close == terminal
        && !language.is_named(terminal)
        && language.grammar_is_visible(rule.lhs)
        && rule
            .children
            .get(prefix.len())
            .is_some_and(|step| step.field != 0)
        && rule.plain_step(prefix.len() + 1)
        && handle
            .iter()
            .map(|v| (v.symbol, v.span.0 < v.span.1 && !v.contained_err))
            .eq(prefix.iter().chain([field]).map(|&s| (s, true)))
}

fn repeats_operand(language: &Language, symbol: SymbolId, actions: &[Action]) -> bool {
    actions.split_last().is_some_and(|(_, earlier)| {
        earlier.iter().any(|&action| {
            matches!(action, Action::Reduce { production, .. }
                if language.productions.get(production as usize).is_some_and(|r| r.lhs == symbol))
        })
    })
}

struct CompletedOperandCheck<'a> {
    reduction: Action,
    handle: &'a [StackValue],
    first_id: StackId,
    before: &'a [Action],
    terminal: SymbolId,
    pos: u32,
}

fn completed_operand(
    machine: &Machine<'_>,
    check: &CompletedOperandCheck<'_>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let Action::Reduce {
        production,
        child_count: 2,
    } = check.reduction
    else {
        return Ok(false);
    };
    let [slot] = check.handle else {
        return Ok(false);
    };
    let Some(owner) = language.productions.get(production as usize) else {
        return Ok(false);
    };
    let Some((last, earlier)) = check.before.split_last() else {
        return Ok(false);
    };
    let last_lhs = match *last {
        Action::Reduce { production, .. } => {
            language.productions.get(production as usize).map(|r| r.lhs)
        }
        _ => None,
    };
    if slot.contained_err
        || slot.span.0 == slot.span.1
        || !language.grammar_is_visible(owner.lhs)
        || owner.rhs.as_ref() != [slot.symbol, check.terminal]
        || !owner.plain_step(0)
        || last_lhs != Some(slot.symbol)
    {
        return Ok(false);
    }
    let mut completed = matches!(
        last,
        Action::Reduce {
            child_count: 2..,
            ..
        }
    ) && language.grammar_is_visible(slot.symbol);
    let mut preserved_leaf =
        slot.visible_weight == 1 && crate::parse::actions::transparent_unit(language, *last);
    for &action in earlier {
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            return Ok(false);
        };
        let Some(rule) = language.productions.get(production as usize) else {
            return Ok(false);
        };
        if rule.lhs == slot.symbol {
            return Ok(false);
        }
        preserved_leaf &= crate::parse::actions::transparent_unit(language, action);
        completed |= child_count >= 2 && language.grammar_is_visible(rule.lhs);
    }
    if completed || preserved_leaf {
        return Ok(true);
    }
    let Some(parent_id) = machine.arena.stack(check.first_id).parent else {
        return Ok(false);
    };
    let prefix = non_extra_prefix(machine, parent_id, check.pos, work)?;
    let projected = crate::parse::actions::projected_eof_unit_owner(
        language,
        owner.lhs,
        prefix.iter().copied(),
        false,
        check.pos,
        work.control(),
    );
    work.require_checkpoint(check.pos as usize)?;
    Ok(projected == Some(true))
}

fn optional_suffix_before_close(
    machine: &Machine<'_>,
    state: StateId,
    suffix: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let table = &language.table;
    let Some(extended) = table.goto(state, suffix) else {
        return Ok(false);
    };
    for (symbol, cell) in table.action_cells(state) {
        work.require(pos as usize, 1)?;
        let [
            Action::Reduce {
                production: short, ..
            },
        ] = cell
        else {
            continue;
        };
        if !machine.is_closer_symbol(symbol) {
            continue;
        }
        let [
            Action::Reduce {
                production: long, ..
            },
        ] = table.actions(extended, symbol)
        else {
            continue;
        };
        let short = &language.productions[*short as usize];
        let long = &language.productions[*long as usize];
        work.require(pos as usize, short.rhs.len())?;
        if short.lhs == long.lhs
            && long.rhs.split_last() == Some((&suffix, short.rhs.as_ref()))
            && long.children.starts_with(&short.children)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reference-table EOF reduction slot: when `target` has no direct `END` action, every
/// non-extra action in `target` agrees on one non-empty reduction `R`, the handle satisfies the
/// structural ownership proof, and some state with identical `valid_externals` (or dual EOF
/// witness) reduces `R` on `END`.
fn reference_end_slot(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    ctx: &EofMissingCtx<'_>,
    target: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Action>, Refusal> {
    let language = machine.language();
    let table = &language.table;
    if !table.actions(target, END).is_empty() {
        return Ok(None);
    }
    let Some((_, target_mode)) = table.modes(target) else {
        return Ok(None);
    };
    let Some(target_externals) = table.valid_externals(target_mode) else {
        return Ok(None);
    };
    let Some(
        reduction @ Action::Reduce {
            production,
            child_count,
        },
    ) = machine.summary(target)?.single_reduction
    else {
        return Ok(None);
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return Ok(None);
    };
    let lhs = rule.lhs;
    let top_pre = machine.arena.stack(ctx.pre_shift.stack).value;
    if child_count >= 2 {
        let Some((handle, first_id, has_island)) = extract_handle(
            machine,
            ctx.pre_shift.stack,
            usize::from(child_count) - 1,
            pos,
            work,
        )?
        else {
            return Ok(None);
        };
        if nested_quote_continuation(machine, ctx.pre_shift, first_id, ctx.symbol, pos, work)? {
            return Ok(Some(reduction));
        }
        let repaired = ctx.recent_missing.is_some()
            && ctx.pre_shift_reduces.is_empty()
            && top_pre.span.1 == pos
            && top_pre.contained_err
            && top_pre.visible_weight == 1
            && completes_repaired_handle(machine.language(), reduction, &handle, ctx.symbol);
        let bound = completes_bound_field(machine.language(), reduction, &handle, ctx.symbol)
            && !repeats_operand(machine.language(), top_pre.symbol, ctx.pre_shift_reduces);
        let operand = ctx.prefix.operand
            && completed_operand(
                machine,
                &CompletedOperandCheck {
                    reduction,
                    handle: &handle,
                    first_id,
                    before: ctx.pre_shift_reduces,
                    terminal: ctx.symbol,
                    pos,
                },
                work,
            )?;
        if (has_island || repaired || bound || operand)
            && matching_end_mode(machine, reduction, target_mode, pos, work)?
        {
            return Ok(Some(reduction));
        }
        return Ok(None);
    }
    let mut repeated = false;
    for prod in machine.productions_of(lhs, pos)? {
        work.require(pos as usize, 1)?;
        if prod.rhs.len() != 1 {
            if language.grammar_is_visible(lhs)
                || (prod.rhs.as_ref() != [lhs, ctx.symbol] && prod.rhs.as_ref() != [lhs, lhs])
                || prod.dynamic_precedence != 0
                || prod
                    .children
                    .iter()
                    .any(|c| c.alias.is_some() || c.field != 0)
            {
                return Ok(None);
            }
            repeated = true;
        }
    }
    if repeated && top_pre.symbol == lhs && shared_end_permitted(machine, ctx) != Some(true) {
        return Ok(None);
    }
    let owned = if !ctx.prefix.eager
        && !repeated
        && (language.grammar_is_visible(lhs)
            || crate::parse::actions::transparent_unit(language, reduction))
        && !language.is_named(ctx.symbol)
    {
        let prefix = non_extra_prefix(machine, ctx.pre_shift.stack, pos, work)?;
        let unary_prefix = (top_pre.span.0 < top_pre.span.1
            || ctx.recent_missing == Some(ctx.symbol))
            && ctx
                .pre_shift_reduces
                .iter()
                .all(|a| matches!(a, Action::Reduce { child_count: 1, .. }));
        let res = crate::parse::actions::projected_eof_unit_owner(
            language,
            lhs,
            prefix.iter().copied(),
            unary_prefix,
            pos,
            work.control(),
        );
        work.require_checkpoint(pos as usize)?;
        res == Some(true)
    } else {
        false
    };
    if !ctx.prefix.eager && !repeated && !owned {
        return Ok(None);
    }
    if !repeated {
        return Ok(
            (matching_end_mode(machine, reduction, target_mode, pos, work)?
                && !optional_suffix_before_close(machine, top_pre.state, lhs, pos, work)?)
            .then_some(reduction),
        );
    }
    for row in machine.end_states(pos)? {
        if !row.reduces_to(language, reduction, work, pos as usize)? {
            continue;
        }
        let state = row.state;
        let Some((_, mode)) = table.modes(state) else {
            continue;
        };
        let Some(externals) = table.valid_externals(mode) else {
            continue;
        };
        work.require(pos as usize, externals.len())?;
        if externals == target_externals {
            return Ok(Some(reduction));
        }
        let from = ctx.pre_shift.cursor;
        let is_eof = |p: ProbeToken| p.token.symbol == END && p.after.snapshot == from.snapshot;
        let t_ok = input.recovery_token(target, from).is_some_and(is_eof);
        work.require_checkpoint(pos as usize)?;
        if t_ok {
            let s_ok = input.recovery_token(state, from).is_some_and(is_eof);
            work.require_checkpoint(pos as usize)?;
            if s_ok {
                return Ok(Some(reduction));
            }
        }
    }
    Ok(None)
}

fn shared_eof_slot_reachable(
    machine: &mut Machine<'_>,
    ctx: &EofMissingCtx<'_>,
    slot_red: Action,
    required_closer: bool,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if ctx.pre_shift_reduces.is_empty()
        || eof_slot_reachable(machine, ctx.past, ctx.pre_shift.stack, ctx.stored, work)?
    {
        return Ok(true);
    }
    let pos = ctx.pre_shift.cursor.pos;
    let pre_depth = machine.arena.stack(ctx.pre_shift.stack).depth_non_extra;
    let past_depth = machine.arena.stack(ctx.past.stack).depth_non_extra;
    if pre_depth >= past_depth || required_closer {
        return Ok(false);
    }
    let Some(
        &last @ Action::Reduce {
            child_count: 2.., ..
        },
    ) = ctx.pre_shift_reduces.last()
    else {
        return Ok(false);
    };
    let is_rep = |act: Action| -> Result<bool, Refusal> {
        let Action::Reduce { production, .. } = act else {
            return Ok(false);
        };
        let Some(rule) = machine.language().productions.get(production as usize) else {
            return Ok(false);
        };
        started_repetition(machine, rule.lhs, pos, work)
    };
    Ok(is_rep(last)? && is_rep(slot_red)?)
}

fn shared_eof_end_denied(
    machine: &Machine<'_>,
    ctx: &EofMissingCtx<'_>,
    slot_red: Action,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Action::Reduce { production, .. } = slot_red else {
        return Ok(false);
    };
    let pos = ctx.pre_shift.cursor.pos;
    let language = machine.language();
    if shared_end_permitted(machine, ctx) != Some(false) {
        return Ok(false);
    }
    let transparent = |action| crate::parse::actions::transparent_unit(language, action);
    let projected = transparent(slot_red)
        || ctx
            .pre_shift_reduces
            .last()
            .copied()
            .is_some_and(transparent);
    let before = machine.arena.stack(ctx.pre_shift.stack).value.symbol;
    let after = language.productions[production as usize].lhs;
    Ok(!projected
        || started_repetition(machine, before, pos, work)?
        || started_repetition(machine, after, pos, work)?)
}

fn shared_end_permitted(machine: &Machine<'_>, ctx: &EofMissingCtx<'_>) -> Option<bool> {
    let public = &machine.language().public_states;
    let before = machine.arena.stack(ctx.pre_shift.stack).value.public;
    let shifted = public.transition(before, ctx.symbol);
    if shifted == PublicState::INVALID || shifted == PublicState::ERROR {
        return None;
    }
    Some(public.transition(shifted, END) != PublicState::INVALID)
}

/// Public wrapper for `closer::select_eof_return_closer` without exposing `EofMissingCtx`.
pub(super) fn eof_closer_reaches_goal(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    past: Head,
    closer: SymbolId,
    site: &PreShiftInsert,
    probe: Head,
) -> Result<bool, Refusal> {
    let ctx = EofMissingCtx {
        past,
        pre_shift: site.pre_shift,
        symbol: closer,
        pre_shift_reduces: &site.pre_reduces,
        pre_reduce_states: &site.pre_reduce_states,
        prefix: site.prefix,
        recent_missing: None,
        scanner_changed: false,
        enclosing_closer: false,
        allow_caller: false,
        stored: 1,
    };
    let mut denied_shared = false;
    Ok(matches!(
        eof_missing_reaches_goal_ctx(machine, input, work, &ctx, probe, &mut denied_shared)?,
        EofMissingOutcome::Accept(..) | EofMissingOutcome::AcceptCompleted(_)
    ))
}

/// Unified EOF missing-token viability proof grounded strictly in the LR table and `public_states`:
/// 1. `DirectEnd`: direct LR table `END` column (`Accept`, `Reduce`, or `Deferred` reduce),
/// 2. `WordEof`: grammar word EOF slot (`word_can_end` + sole reduction),
/// 3. `Caller`: `caller_end_reduction` (guarded by `!earlier_eof_caller_accepts`),
/// 4. `EnclosingGroup`: `empty_group_end` / `close_before_outer_terminal`,
/// 5. `Shared`: `reference_end_slot` (guarded by sticky `denied_shared_end`),
/// 6. `ScannerBoundary`: inserted closer lets scanner emit a zero-width closing boundary that reduces.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn eof_missing_reaches_goal(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    past: Head,
    psi: &PreShiftInsert,
    symbol: SymbolId,
    recent_missing: Option<SymbolId>,
    enclosing_closer: bool,
    stored: usize,
    denied_shared_end: &mut bool,
) -> Result<EofMissingOutcome, Refusal> {
    let mut probe = psi.inserted;
    probe.look = past.look;
    let ctx = EofMissingCtx {
        past,
        pre_shift: psi.pre_shift,
        symbol,
        pre_shift_reduces: &psi.pre_reduces,
        pre_reduce_states: &psi.pre_reduce_states,
        prefix: psi.prefix,
        recent_missing,
        scanner_changed: psi.inserted.cursor != psi.pre_shift.cursor,
        enclosing_closer,
        allow_caller: true,
        stored,
    };
    eof_missing_reaches_goal_ctx(machine, input, work, &ctx, probe, denied_shared_end)
}

fn emit_eof_probe(ctx: &EofMissingCtx<'_>, slot: &'static str, verdict: &'static str) {
    trace::emit(|| RecoveryEvent::EofMissingProbe {
        pos: ctx.past.cursor.pos,
        symbol: ctx.symbol,
        pre_reduces: ctx.pre_shift_reduces.len(),
        slot,
        verdict,
    });
}

fn paired_repeat_completion(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    ctx: &EofMissingCtx<'_>,
    failed: Observation,
    work: Work<'_>,
) -> Result<Option<EofMissingOutcome>, Refusal> {
    let cursor = ctx.past.cursor;
    let pos = cursor.pos;
    let tail = machine.arena.stack(ctx.past.stack);
    let Some(previous) = tail.parent else {
        return Ok(None);
    };
    let separator = tail.value;
    let repeat = machine.arena.stack(previous).value;
    let language = machine.language();
    if failed.token.symbol != END
        || failed.after != cursor
        || pos != input.end_byte()
        || separator.span.1 != pos
        || separator.span.0 >= pos
        || separator.flags != 0
        || separator.contained_err
        || repeat.contained_err
        || language.is_visible(separator.symbol)
        || language.is_visible(ctx.symbol)
        || shared_end_permitted(machine, ctx) != Some(false)
        || !started_repetition(machine, repeat.symbol, pos, work)?
        || !input.shifted_line_break(separator.span.0, pos)
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(pos as usize)?;
    let mut closers = Vec::new();
    let mut siblings = Vec::new();
    for (sym, cell) in language.table.action_cells(separator.state) {
        work.require(pos as usize, 1)?;
        match cell {
            [
                Action::Reduce {
                    child_count: 2.., ..
                },
            ] if language.grammar_is_visible(sym) && !language.is_named(sym) => {
                closers.push(sym);
            }
            [
                Action::Shift {
                    state,
                    extra: false,
                },
            ] if sym != ctx.symbol
                && !language.is_visible(sym)
                && language
                    .symbol(sym)
                    .is_some_and(|s| s.role == SymbolRole::Terminal)
                && !machine.state_reaches_end(*state) =>
            {
                siblings.push((sym, *state));
            }
            _ => {}
        }
    }
    let mut completion = None;
    for closer in closers {
        let Some(short) = try_insert_with_pre_shift(machine, input, work, ctx.past, closer, true)?
        else {
            continue;
        };
        let owner = machine.arena.stack(short.pre_shift.stack).value;
        let closed = machine.arena.stack(short.inserted.stack).value;
        let &[
            Action::Reduce {
                production,
                child_count: 2..,
            },
        ] = language.table.actions(closed.state, END)
        else {
            continue;
        };
        let rule = &language.productions[production as usize];
        if short.inserted.cursor != cursor
            || !language.grammar_is_visible(owner.symbol)
            || !rule.rhs.ends_with(&[owner.symbol, closer])
            || !stack_accepts_end(machine, short.inserted, work)?
            || !observes_held(
                input,
                closed.state,
                cursor,
                (failed.token, failed.after),
                work,
            )?
        {
            continue;
        }
        for &(sym, target) in &siblings {
            work.require(pos as usize, 1)?;
            let Some(
                unit @ Action::Reduce {
                    production,
                    child_count: 1,
                },
            ) = machine.summary_at(target, pos)?.single_reduction
            else {
                continue;
            };
            let lexical = &language.productions[production as usize];
            if lexical.rhs.as_ref() != [sym] || !language.grammar_is_visible(lexical.lhs) {
                continue;
            }
            let Some(first) = machine.try_insert_head_at_end(input, work, ctx.past, sym)? else {
                continue;
            };
            if first.cursor != cursor {
                continue;
            }
            let Some(long) = try_insert_with_pre_shift(machine, input, work, first, closer, true)?
            else {
                continue;
            };
            let [
                initial,
                Action::Reduce {
                    production: project,
                    child_count: 1,
                },
                Action::Reduce {
                    production: join,
                    child_count: 2,
                },
                ..,
            ] = long.pre_reduces.as_slice()
            else {
                continue;
            };
            let item = language.productions[*project as usize].lhs;
            let joined = &language.productions[*join as usize];
            if *initial == unit
                && long
                    .pre_reduce_states
                    .get(1)
                    .is_some_and(|&(state, _)| language.table.actions(state, ctx.symbol).is_empty())
                && joined.lhs == repeat.symbol
                && joined.rhs.as_ref() == [separator.symbol, item]
                && long.inserted.cursor == cursor
                && long.inserted.dynamic == short.inserted.dynamic
                && stacks_match(
                    machine,
                    Some(short.inserted.stack),
                    Some(long.inserted.stack),
                    false,
                    pos,
                    work,
                )?
                && let Some((_, mode)) = language.table.modes(target)
                && matching_end_mode(machine, unit, mode, pos, work)?
                && stack_accepts_end(machine, long.inserted, work)?
            {
                if completion.is_some() {
                    return Ok(None);
                }
                completion = Some(EofMissingOutcome::AcceptReplacement(
                    sym,
                    first,
                    Some(long.inserted),
                ));
            }
        }
    }
    Ok(completion)
}

fn hidden_word_caller(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    failed: Observation,
    work: Work<'_>,
) -> Result<Option<Head>, Refusal> {
    let pos = probe.cursor.pos;
    let prior = machine.arena.stack(ctx.past.stack).value;
    if prior.flags != 0
        || prior.contained_err
        || prior.span.0 >= pos
        || prior.span.1 != pos
        || machine.is_nonterminal_or_aux(prior.symbol)
        || failed.token.symbol != END
        || failed.after.pos != input.end_byte()
        || failed.after.snapshot != probe.cursor.snapshot
    {
        return Ok(None);
    }
    let Some((owner, true)) = walk_hidden_units(machine, probe, 32, work)? else {
        return Ok(None);
    };
    let top = machine.arena.stack(owner.stack).value;
    let Some(donor @ Action::Reduce { child_count: 1, .. }) =
        resolve_materialized_end_cell(machine, top.state, top.public, owner, pos, work)?
    else {
        return Ok(None);
    };
    if machine.summary(top.state)?.can_shift()
        || machine.potential_reductions(top.state)?.len() < 2
        || machine.apply_potential_reduce(owner, donor)?.is_none()
    {
        return Ok(None);
    }
    let versions = insertion_versions(machine, owner, ctx.stored, true, work)?;
    let Some((first, chain)) = versions.first() else {
        return Ok(None);
    };
    let target = machine.arena.stack(first.stack).value;
    work.require(pos as usize, chain.len())?;
    if chain.is_empty()
        || chain[0] == donor
        || !chain
            .iter()
            .all(|a| matches!(a, Action::Reduce { child_count: 1, .. }))
        || !machine.language().grammar_is_visible(target.symbol)
        || !machine.state_has_shift(target.state)?
        || !machine.potential_reductions(target.state)?.is_empty()
        || machine.state_reaches_end(target.state)
    {
        return Ok(None);
    }
    let end = input
        .recovery_token(target.state, probe.cursor)
        .or_else(|| input.recovery_error(probe.cursor, true, Some(target.state)));
    work.require_checkpoint(pos as usize)?;
    Ok(end
        .is_some_and(|e| (e.token, e.after) == (failed.token, failed.after))
        .then_some(*first))
}

fn check_word_eof_guards(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    slot_kind: EofSlotKind,
    failed: Observation,
) -> Result<Option<EofMissingOutcome>, Refusal> {
    if !machine.is_word_symbol(ctx.symbol) {
        return Ok(None);
    }
    let slot_label = slot_kind.label();
    if ctx.recent_missing.is_none()
        && !ctx.enclosing_closer
        && ctx.pre_shift_reduces.is_empty()
        && let Some((closer, ins, outer)) =
            try_optional_word_closer(machine, input, ctx.past, probe, failed, work)?
    {
        emit_eof_probe(ctx, slot_label, "optional_word_closer");
        return Ok(Some(EofMissingOutcome::AcceptReplacement(
            closer, ins, outer,
        )));
    }
    if matches!(slot_kind, EofSlotKind::WordEof(_)) {
        if ctx.allow_caller
            && !ctx.scanner_changed
            && !ctx.enclosing_closer
            && ctx.recent_missing.is_none()
            && ctx.pre_shift_reduces.is_empty()
            && !ctx.past.in_extra()
        {
            if let Some(outcome) = paired_repeat_completion(machine, input, ctx, failed, work)? {
                emit_eof_probe(ctx, slot_label, "paired_repeat");
                return Ok(Some(outcome));
            }
            if let Some(head) = hidden_word_caller(machine, input, ctx, probe, failed, work)? {
                emit_eof_probe(ctx, slot_label, "hidden_caller");
                return Ok(Some(EofMissingOutcome::AcceptReplacement(
                    ctx.symbol, head, None,
                )));
            }
        }
        if let Some(first_red) = slot_kind.first_reduction()
            && !ctx.prefix.word
            && crate::parse::actions::hidden_unit_projection(machine.language(), first_red)
        {
            emit_eof_probe(ctx, slot_label, "word_hidden");
            return Ok(Some(EofMissingOutcome::Reject));
        }
        if !ctx.scanner_changed
            && returns_to_failed_end(machine, input, work, probe, ctx.past, failed)?
        {
            emit_eof_probe(ctx, slot_label, "word_failed_end");
            return Ok(Some(EofMissingOutcome::Reject));
        }
    }
    Ok(None)
}

fn check_scanner_continuation_gate(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    slot_kind: EofSlotKind,
    failed: Observation,
) -> Result<bool, Refusal> {
    if !ctx.scanner_changed && !slot_kind.is_scanner_boundary() {
        return Ok(true);
    }
    let end_byte = input.end_byte();
    let closes_scope_at_end = ctx.scanner_changed
        && ctx.pre_shift.cursor.pos == end_byte
        && probe.cursor.pos == end_byte
        && failed.token.symbol == END
        && failed.token.start == end_byte
        && failed.token.end == end_byte
        && input.closes_scanner_scope(ctx.pre_shift.cursor, probe.cursor);
    let reaches_accept = scanner_continuation_accepts(machine, input, work, probe, slot_kind)?;
    Ok(reaches_accept || closes_scope_at_end)
}

fn check_required_terminator_gate(
    machine: &mut Machine<'_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    slot_kind: EofSlotKind,
) -> Result<Option<EofMissingOutcome>, Refusal> {
    let is_word = machine.is_word_symbol(ctx.symbol);
    if !ctx.allow_caller
        || slot_kind.is_shared()
        || slot_kind.is_scanner_boundary()
        || machine.is_quote_terminal(ctx.symbol)
    {
        return Ok(None);
    }
    let Some(required) = required_terminator(machine, ctx, probe, slot_kind, work)? else {
        return Ok(None);
    };
    let slot_label = slot_kind.label();
    if is_word
        && !matches!(slot_kind, EofSlotKind::Caller(_))
        && !ctx.enclosing_closer
        && machine.is_closer_symbol(required)
        && ctx
            .pre_shift_reduces
            .iter()
            .all(|a| matches!(a, Action::Reduce { child_count: 1, .. }))
    {
        emit_eof_probe(ctx, slot_label, "gate_e_redirect");
        return Ok(Some(EofMissingOutcome::RedirectCloser(required)));
    }
    emit_eof_probe(ctx, slot_label, "gate_e_req_term");
    Ok(Some(EofMissingOutcome::StopHead))
}

fn check_eof_witness_gate(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    slot_kind: EofSlotKind,
    failed: Observation,
) -> Result<Result<Option<Observation>, EofMissingOutcome>, Refusal> {
    if slot_kind.is_scanner_boundary() {
        return Ok(Ok(None));
    }
    let Some(switched) = eof_witness_valid(machine, input, work, ctx, probe, slot_kind, failed)?
    else {
        let slot_label = slot_kind.label();
        if failed.token.start == ctx.past.cursor.pos || ctx.scanner_changed {
            emit_eof_probe(ctx, slot_label, "gate_f_witness");
            return Ok(Err(EofMissingOutcome::Reject));
        }
        emit_eof_probe(ctx, slot_label, "gate_f_abort");
        return Ok(Err(EofMissingOutcome::AbortSession));
    };
    Ok(Ok(switched))
}

fn eof_missing_reaches_goal_ctx(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    denied_shared_end: &mut bool,
) -> Result<EofMissingOutcome, Refusal> {
    let Some(failed) = probe.look else {
        return Ok(EofMissingOutcome::Reject);
    };
    let symbol = ctx.symbol;
    let Some(slot_kind) = resolve_eof_slot_kind(machine, input, work, ctx, probe, failed)? else {
        emit_eof_probe(ctx, "none", "no_slot");
        return Ok(EofMissingOutcome::Reject);
    };
    let slot_label = slot_kind.label();

    if let Some(outcome) =
        check_word_eof_guards(machine, input, work, ctx, probe, slot_kind, failed)?
    {
        return Ok(outcome);
    }

    if !walk_hidden_unit_owner(machine, probe, slot_kind, work)? {
        emit_eof_probe(ctx, slot_label, "gate_a_unit");
        return Ok(EofMissingOutcome::Reject);
    }

    let required_closer = match slot_kind.first_reduction() {
        Some(
            red @ Action::Reduce {
                child_count: 2.., ..
            },
        ) => !is_optional_terminator_reduce(
            machine,
            probe.stack,
            red,
            symbol,
            ctx.pre_shift.cursor.pos,
            work,
        )?,
        _ => false,
    };
    if ctx.enclosing_closer && !required_closer {
        emit_eof_probe(ctx, slot_label, "enclosing_stop");
        return Ok(EofMissingOutcome::StopHead);
    }
    if let EofSlotKind::Caller(donor) = slot_kind
        && !ctx.scanner_changed
        && machine.is_closer_symbol(symbol)
        && earlier_eof_caller_accepts(
            machine,
            input,
            work,
            probe,
            donor,
            ctx.pre_shift.cursor,
            failed,
        )?
    {
        emit_eof_probe(ctx, slot_label, "gate_c_earlier");
        return Ok(EofMissingOutcome::Reject);
    }

    if !check_scanner_continuation_gate(machine, input, work, ctx, probe, slot_kind, failed)? {
        emit_eof_probe(ctx, slot_label, "gate_d_scanner");
        return Ok(EofMissingOutcome::Reject);
    }

    if let EofSlotKind::Shared(slot_red) = slot_kind
        && !shared_eof_slot_reachable(machine, ctx, slot_red, required_closer, work)?
    {
        emit_eof_probe(ctx, slot_label, "gate_7b_shared_reach");
        return Ok(EofMissingOutcome::Reject);
    }

    if let Some(outcome) = check_required_terminator_gate(machine, work, ctx, probe, slot_kind)? {
        return Ok(outcome);
    }

    if let EofSlotKind::Shared(slot_red) = slot_kind {
        *denied_shared_end |= shared_eof_end_denied(machine, ctx, slot_red, work)?;
        if *denied_shared_end {
            emit_eof_probe(ctx, slot_label, "gate_8b_denied_shared");
            return Ok(EofMissingOutcome::Reject);
        }
    }

    let witnessed_look =
        match check_eof_witness_gate(machine, input, work, ctx, probe, slot_kind, failed)? {
            Ok(switched) => switched,
            Err(outcome) => return Ok(outcome),
        };

    if let EofSlotKind::EnclosingGroup(_, Some(outer_head)) = slot_kind {
        emit_eof_probe(ctx, slot_label, "accept_completed");
        return Ok(EofMissingOutcome::AcceptCompleted(outer_head));
    }

    let first_hint = match slot_kind {
        EofSlotKind::Caller(action) => Some(action),
        _ => None,
    };
    let reduce_mode = match slot_kind {
        EofSlotKind::Caller(_) => EofReduceMode::Caller,
        EofSlotKind::Shared(_) => EofReduceMode::Shared,
        EofSlotKind::DirectEnd(_)
        | EofSlotKind::WordEof(_)
        | EofSlotKind::EnclosingGroup(_, _)
        | EofSlotKind::ScannerBoundary(_, _) => EofReduceMode::None,
    };
    emit_eof_probe(ctx, slot_label, "accept");
    Ok(EofMissingOutcome::Accept(
        first_hint,
        reduce_mode,
        witnessed_look,
        slot_kind.is_end_slot(),
    ))
}

enum DirectEndOutcome {
    Found(EofSlotKind),
    Stop,
    Continue,
}

fn resolve_direct_end_slot(
    machine: &mut Machine<'_>,
    probe: Head,
    target: StateId,
    failed: Observation,
    pos: u32,
) -> Result<DirectEndOutcome, Refusal> {
    match crate::parse::actions::action(machine.language(), target, END) {
        Some(red @ Action::Reduce { .. }) => {
            Ok(DirectEndOutcome::Found(EofSlotKind::DirectEnd(Some(red))))
        }
        Some(Action::Deferred { .. }) => {
            if let Some(alts) = machine.deferred_actions(target, Some(failed), pos)? {
                let alts: Vec<Action> = alts.to_vec();
                for alt in alts {
                    if matches!(
                        alt,
                        Action::Reduce {
                            child_count: 1..,
                            ..
                        }
                    ) && let Some(next) = machine.apply_potential_reduce(probe, alt)?
                    {
                        let next_st = machine.arena.stack(next.stack).value.state;
                        if machine.state_reaches_end(next_st) {
                            return Ok(DirectEndOutcome::Found(EofSlotKind::DirectEnd(Some(alt))));
                        }
                    }
                }
            }
            Ok(DirectEndOutcome::Stop)
        }
        Some(_) => Ok(DirectEndOutcome::Stop),
        None => Ok(DirectEndOutcome::Continue),
    }
}

fn resolve_scanner_boundary_slot(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe: Head,
    target: StateId,
    symbol: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<EofSlotKind>, Refusal> {
    let end_byte = input.end_byte();
    if machine.language().scanner.is_empty()
        || !machine.is_closer_symbol(symbol)
        || input.separator_end(pos) != end_byte
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(pos as usize)?;
    let Some(boundary) = input.recovery_token(target, probe.cursor) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    work.require_checkpoint(pos as usize)?;
    if boundary.token.symbol != END
        && boundary.token.start == end_byte
        && boundary.token.end == end_byte
        && boundary.after.pos == end_byte
        && input.closes_scanner_scope(probe.cursor, boundary.after)
        && let Some(red @ Action::Reduce { .. }) =
            crate::parse::actions::action(machine.language(), target, boundary.token.symbol)
    {
        return Ok(Some(EofSlotKind::ScannerBoundary(
            boundary.token.symbol,
            red,
        )));
    }
    Ok(None)
}

/// A pre-shift reduction prefix is compatible with an LALR(1) `Caller` EOF slot iff
/// every reduced state either reduces directly on `END`, carries the same `PublicState` donor
/// `END` reduction, or is shift-free with a unique default reduction.
fn caller_pre_reduces_sound(
    machine: &Machine<'_>,
    ctx: &EofMissingCtx<'_>,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    for (&action, &(st, public)) in ctx
        .pre_shift_reduces
        .iter()
        .zip(ctx.pre_reduce_states.iter())
    {
        work.require(pos as usize, 1)?;
        if matches!(
            action,
            Action::Reduce {
                child_count: 2..,
                ..
            }
        ) {
            continue;
        }
        if crate::parse::actions::action(language, st, END) == Some(action) {
            continue;
        }
        let caller_ok = if language.table.has_v11_end_policy() && !legacy_shadow_active() {
            materialized_end_cell_for(language, st, public).is_some_and(|cell| {
                action
                    == Action::Reduce {
                        production: cell.prod_id,
                        child_count: cell.arity,
                    }
            })
        } else {
            caller_end_reduction(machine, st, public, pos, work)? == Some(action)
        };
        if caller_ok {
            continue;
        }
        let default_only = !machine.state_has_shift(st)?
            && crate::parse::actions::only_reduction(
                language,
                st,
                pos,
                work.control(),
                Phase::Recover,
                |a, b| crate::parse::actions::same_node(language, a, b),
            )
            .is_some();
        work.require_checkpoint(pos as usize)?;
        if !default_only {
            return Ok(false);
        }
    }
    Ok(true)
}

fn resolve_eof_slot_kind(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &EofMissingCtx<'_>,
    probe: Head,
    failed: Observation,
) -> Result<Option<EofSlotKind>, Refusal> {
    let top_val = machine.arena.stack(probe.stack).value;
    let target = top_val.state;
    let public = top_val.public;
    let pos = ctx.pre_shift.cursor.pos;
    let symbol = ctx.symbol;
    let is_word = machine.is_word_symbol(symbol);
    let is_ext = machine
        .language()
        .symbol(symbol)
        .is_some_and(|s| s.role == SymbolRole::External);

    // Path 1: Direct LR table `END` column (requires a real `Reduce` right after insertion).
    match resolve_direct_end_slot(machine, probe, target, failed, pos)? {
        DirectEndOutcome::Found(kind) => return Ok(Some(kind)),
        DirectEndOutcome::Stop => return Ok(None),
        DirectEndOutcome::Continue => {}
    }

    let pre = machine.arena.stack(ctx.pre_shift.stack).value;
    let observed = pre.span.0 < pre.span.1 && !pre.contained_err;
    let fresh = ctx.allow_caller
        && observed
        && ctx.pre_shift_reduces.is_empty()
        && ctx.recent_missing.is_none();
    let starts_group =
        fresh && machine.is_paired_opener(pre.symbol) && machine.summary(target)?.can_shift();
    if is_word && !starts_group && machine.word_can_end()? {
        let sole = crate::parse::actions::only_reduction(
            machine.language(),
            target,
            pos,
            work.control(),
            Phase::Recover,
            |a, b| crate::parse::actions::same_node(machine.language(), a, b),
        );
        work.require_checkpoint(pos as usize)?;
        return Ok(sole
            .filter(|a| {
                matches!(
                    a,
                    Action::Reduce {
                        child_count: 1..,
                        ..
                    }
                )
            })
            .map(EofSlotKind::WordEof));
    }

    if ctx.allow_caller {
        let closer = machine.is_closer_symbol(symbol);
        let group_end = closer || is_ext;
        let in_list = fresh && started_repetition(machine, pre.symbol, pos, work)?;
        let named =
            machine.language().grammar_is_visible(symbol) && machine.language().is_named(symbol);
        let leaf = !machine.is_nonterminal_or_aux(symbol)
            && (in_list || named)
            && (observed || ctx.pre_shift_reduces.is_empty());
        if (group_end || leaf)
            && (!closer || caller_pre_reduces_sound(machine, ctx, pos, work)?)
            && let Some(donor @ Action::Reduce { child_count, .. }) =
                resolve_materialized_end_cell(machine, target, public, probe, pos, work)?
        {
            let owns_unit =
                !in_list || !crate::parse::actions::transparent_unit(machine.language(), donor);
            if (group_end && child_count >= 2) || (!group_end && child_count == 1 && owns_unit) {
                return Ok(Some(EofSlotKind::Caller(donor)));
            }
        }
    }

    // Path 4: `empty_group_end` / `close_before_outer_terminal` (`EndSlot::EnclosingGroup`).
    if machine.is_closer_symbol(symbol) && input.separator_end(pos) == input.end_byte() {
        work.require_checkpoint(pos as usize)?;
        if let Some(primary) = empty_group_end(machine, probe, symbol, pos, work)? {
            return Ok(Some(EofSlotKind::EnclosingGroup(primary, None)));
        }
        if ctx.enclosing_closer
            && let Some((outer_red, outer_head)) =
                close_before_outer_terminal(machine, input, probe, symbol, failed, work)?
        {
            return Ok(Some(EofSlotKind::EnclosingGroup(
                outer_red,
                Some(outer_head),
            )));
        }
    } else {
        work.require_checkpoint(pos as usize)?;
    }

    // Path 5: `reference_end_slot` (`EndSlot::Shared`).
    if let Some(slot_red) = reference_end_slot(machine, input, ctx, target, pos, work)? {
        return Ok(Some(EofSlotKind::Shared(slot_red)));
    }

    // Path 6: `scanner_boundary`.
    resolve_scanner_boundary_slot(machine, input, probe, target, symbol, pos, work)
}

/// True when a hidden EOF unit projection has a real owner.
pub(in crate::parse::recovery) fn eof_alias_has_owner(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    base: Head,
    chain: &[Action],
    look: Observation,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some((_, _, slot)) = top_non_extra(machine, base.stack, base.cursor.pos, work)? else {
        return Ok(false);
    };
    let language = machine.language();
    if slot.visible_weight == 1
        || (!machine.is_nonterminal_or_aux(slot.symbol)
            && !input.ordinary_token(slot.symbol, slot.span.0, slot.span.1))
    {
        work.require_checkpoint(base.cursor.pos as usize)?;
        return Ok(true);
    }
    work.require_checkpoint(base.cursor.pos as usize)?;
    if slot.contained_err
        || slot.span.0 >= slot.span.1
        || slot.span.1 > look.token.start
        || look.after.snapshot != base.cursor.snapshot
    {
        return Ok(false);
    }
    let [
        ..,
        Action::Reduce {
            production: suffix,
            child_count: 1,
        },
        Action::Reduce {
            production: owner,
            child_count: 2..,
        },
    ] = chain
    else {
        return Ok(false);
    };
    let suffix = &language.productions[*suffix as usize];
    let owner = &language.productions[*owner as usize];
    let has_longer = owner.lhs == slot.symbol
        && owner.rhs.last() == Some(&suffix.lhs)
        && has_longer_suffix(language, suffix, base.cursor.pos, input.control());
    work.require_checkpoint(base.cursor.pos as usize)?;
    Ok(has_longer)
}

/// Filter out EOF return targets whose caller was already completed on the same prefix and
/// observation by this round's `MISSING` insertion.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn filter_eof_owners_targets(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    owners: &EofOwners,
    pasts: &[Head],
    raw_journal: Option<JournalId>,
    current_cursor: ProbeCursor,
    look: Observation,
    targets: Vec<ReturnTarget>,
    work: Work<'_>,
) -> Result<Vec<ReturnTarget>, Refusal> {
    let held = (look.token, look.after);
    if !observes_held(input, owners.accepts, current_cursor, held, work)? {
        return Ok(targets);
    }
    let mut filtered = Vec::with_capacity(targets.len());
    for target in targets {
        work.require(current_cursor.pos as usize, 1)?;
        let kept_node = machine.arena.stack(target.caller);
        let kept = kept_node.value;
        let is_raw_past = pasts
            .get(target.past_idx)
            .is_some_and(|p| p.journal == raw_journal);
        let completed_by_missing = is_raw_past
            && target.depth > 0
            && kept.flags & FLAG_EXTRA == 0
            && !kept.contained_err
            && owners.heads.iter().any(|&(len, h)| {
                len == kept_node.depth_non_extra
                    && (h.symbol, h.state, h.public, h.span.0)
                        == (kept.symbol, kept.state, kept.public, kept.span.0)
                    && h.span.1 > kept.span.1
            })
            && observes_held(input, target.state, current_cursor, held, work)?;
        if !completed_by_missing {
            filtered.push(target);
        }
    }
    Ok(filtered)
}

/// Complete an unreduced hidden ordinary word leaf at EOF before a required closing literal.
pub(in crate::parse::recovery) fn complete_word_before_eof_literal(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    work: Work<'_>,
    head: &mut Head,
) -> Result<bool, Refusal> {
    let Some(look) = head.look else {
        return Ok(false);
    };
    let end_byte = input.end_byte();
    let pos = head.cursor.pos;
    if !look.at_end()
        || (look.token.start, look.token.end, look.after.pos) != (end_byte, end_byte, end_byte)
        || pos > end_byte
        || look.after.snapshot != head.cursor.snapshot
        || (pos < end_byte && !input.separator_span(pos, end_byte))
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(false);
    }
    let top_node = machine.arena.stack(head.stack);
    let Some(below_id) = top_node.parent else {
        return Ok(false);
    };
    let leaf = top_node.value;
    let below = machine.arena.stack(below_id).value;
    let language = machine.language();
    if below.flags & FLAG_EXTRA != 0
        || leaf.flags & FLAG_EXTRA != 0
        || leaf.contained_err
        || leaf.span.1 != pos
        || language.is_visible(leaf.symbol)
        || !input.ordinary_token(leaf.symbol, leaf.span.0, leaf.span.1)
        || !matches!(
            language.table.actions(below.state, leaf.symbol),
            [Action::Shift { state, extra: false }] if *state == leaf.state
        )
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(false);
    }
    let Some(chain) = crate::parse::actions::word_before_required_literal(
        language,
        below.state,
        leaf.state,
        leaf.symbol,
        pos,
        input.control(),
    ) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(false);
    };
    work.require_checkpoint(pos as usize)?;
    let mut completed = *head;
    for action in chain {
        work.require(pos as usize, 1)?;
        let state = machine.arena.stack(completed.stack).value.state;
        let Some(next) = machine.apply_potential_reduce(completed, action)? else {
            return Ok(false);
        };
        if machine.summary(state)?.has_extra
            && !machine.lhs_can_end(machine.arena.stack(next.stack).value.symbol, pos)?
        {
            return Ok(false);
        }
        completed = next;
    }
    *head = completed;
    Ok(true)
}

pub(in crate::parse::recovery) fn completes_document_root(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    stack: StackId,
    allow_trailing_extras: bool,
    competing_unit: bool,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let top_node = machine.arena.stack(stack);
    let pos = top_node.value.span.1;
    if top_node.depth_non_extra != 2 {
        return Ok(false);
    }
    if !allow_trailing_extras && top_node.value.flags & FLAG_EXTRA != 0 {
        return Ok(false);
    }
    let mut root_slot = None;
    let mut base_state = None;
    let mut cur = Some(stack);
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        let v = node.value;
        if node.parent.is_none() {
            base_state = Some(v.state);
            break;
        }
        if v.flags & FLAG_EXTRA == 0 {
            if root_slot.replace(v).is_some() {
                return Ok(false);
            }
        } else if root_slot.is_some() && v.symbol == ERROR && v.is_error_node && v.err_cost > 0 {
            return Ok(false);
        }
        cur = node.parent;
    }
    let (Some(slot), Some(caller)) = (root_slot, base_state) else {
        return Ok(false);
    };
    let mut state = slot.state;
    let mut body = slot.symbol;
    for _ in 0..language.table.state_count() {
        work.require(pos as usize, 1)?;
        match language.table.actions(state, END) {
            [Action::Accept] => return Ok(true),
            [
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            ] => {
                let rule = &language.productions[*production as usize];
                let wrapped_item = body != slot.symbol;
                if (!slot.contained_err || wrapped_item) && machine.state_has_shift(state)? {
                    if !slot.contained_err {
                        let open = has_longer_suffix(language, rule, pos, work.control());
                        work.require_checkpoint(pos as usize)?;
                        if open {
                            return Ok(false);
                        }
                    }
                    if !competing_unit
                        && !input.in_repair_proof()
                        && rule.rhs.as_ref() == [body]
                        && started_repetition(machine, body, pos, work)?
                    {
                        return Ok(false);
                    }
                }
                let Some(next) = language.table.goto(caller, rule.lhs) else {
                    return Ok(false);
                };
                if next == state {
                    return Ok(false);
                }
                body = rule.lhs;
                state = next;
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}
