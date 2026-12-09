//! Shared EOF stack, journal, simulation, and clean-trial primitives.
//! Bottom layer of `eof/*` (zero imports from sibling `eof` submodules or `super` facade).

use super::super::facts::{State, VERSION_INDEX_CAP, state_has_any_extra};
use super::super::frontier::Frontier;
use super::super::machine::{
    Extra, Head, HeadPhase, JournalId, Machine, Operator, RecoveryOutcome, StackId, StackValue,
    Step,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, Language, SymbolId};
use crate::lexer::Token;
use crate::parse::deferred::{ProbeCursor, ProbeToken};
use crate::parse::input::Input;
use crate::table::{Action, StateId};
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR, FLAG_MISSING};

type ReturnSplit<'a> = (&'a [Step], usize, usize, StateId, &'a [Step]);

pub(super) enum ReduceStop {
    Accept,
    Shift { state: StateId, extra: bool },
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::parse::recovery) enum TrialEnd {
    Accepted,
    CompletedEntry,
    Rejected,
    Unproved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CleanTrialMode {
    AcceptClean,
    AcceptOrCompleteEntry,
    AcceptCompleteOrSettle,
    ReturnEnd,
}

pub(super) struct CloserSimSpec {
    pub base: usize,
    pub closer: SymbolId,
    pub max_steps: usize,
    pub pos: u32,
    pub skip_extras: bool,
}

/// True when `caller_state` is the empty document root accepting `END` via a 0-child reduction.
pub(in crate::parse::recovery) fn is_empty_end_return(machine: &Machine<'_>, caller_state: StateId) -> bool {
    let language = machine.language();
    let [
        Action::Reduce {
            production,
            child_count: 0,
        },
    ] = language.table.actions(caller_state, END)
    else {
        return false;
    };
    let lhs = language.productions[*production as usize].lhs;
    language
        .table
        .goto(caller_state, lhs)
        .is_some_and(|target| language.table.actions(target, END) == [Action::Accept])
}

/// True when `stack` has already reduced to a single non-extra accepting document root
/// (skipping any trailing extra nodes above the reduced root).
pub(in crate::parse::recovery) fn completes_accepting_document(
    machine: &Machine<'_>,
    stack: StackId,
) -> Result<bool, Refusal> {
    let mut cursor = Some(stack);
    while let Some(id) = cursor {
        let node = machine.arena.stack(id);
        let pos = node.value.span.1 as usize;
        if node.value.flags & FLAG_EXTRA != 0 {
            machine.work().require(pos, 1)?;
            cursor = node.parent;
            continue;
        }
        if node.depth_non_extra != 2 {
            return Ok(false);
        }
        return match machine.language().table.actions(node.value.state, END) {
            actions if actions.contains(&Action::Accept) => Ok(true),
            [Action::Deferred { decision }] => {
                let plan = crate::parse::deferred::plan(
                    &machine.language().deferred.plans,
                    *decision,
                    machine.work().control(),
                    node.value.span.1,
                );
                machine.work().require_checkpoint(pos)?;
                Ok(plan.is_some_and(|p| p.actions.contains(&Action::Accept)))
            }
            _ => Ok(false),
        };
    }
    Ok(false)
}

fn same_full_stack_states(
    machine: &Machine<'_>,
    mut a: StackId,
    mut b: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    loop {
        if a == b {
            return Ok(true);
        }
        work.require(pos as usize, 1)?;
        let na = machine.arena.stack(a);
        let nb = machine.arena.stack(b);
        if na.value.state != nb.value.state {
            return Ok(false);
        }
        match (na.parent, nb.parent) {
            (None, None) => return Ok(true),
            (Some(pa), Some(pb)) => {
                a = pa;
                b = pb;
            }
            _ => return Ok(false),
        }
    }
}

fn is_contracted_return(
    machine: &Machine<'_>,
    opened_head: Head,
    opened_len: usize,
    next_head: Head,
    next_len: usize,
) -> bool {
    if next_len < 2 || next_len >= opened_len {
        return false;
    }
    let opened_top = machine.arena.stack(opened_head.stack);
    let Some(opened_below_id) = opened_top.parent else {
        return false;
    };
    let next_top = machine.arena.stack(next_head.stack);
    let Some(next_below_id) = next_top.parent else {
        return false;
    };
    let ob = machine.arena.stack(opened_below_id).value;
    let nb = machine.arena.stack(next_below_id).value;
    nb.state == ob.state && nb.symbol == ob.symbol && next_top.value.symbol == opened_top.value.symbol
}

/// Lookahead-free potential reductions in version-table order (`insertion_versions`).
/// When `merge_stacks` is true (EOF), diamond unary lattices sharing identical stack state
/// sequences collapse into one version slot.
pub(in crate::parse::recovery) fn insertion_versions(
    machine: &mut Machine<'_>,
    seed: Head,
    stored: usize,
    merge_stacks: bool,
    work: Work<'_>,
) -> Result<Vec<(Head, Vec<Action>)>, Refusal> {
    let pos = seed.cursor.pos;
    let seed_len = machine.arena.stack(seed.stack).height;
    let mut versions: Vec<(Head, usize, Vec<Action>)> = vec![(seed, seed_len, Vec::new())];
    let mut merged: Vec<bool> = vec![false];
    let mut version = 0usize;
    for _ in 0..192 {
        while merged.get(version) == Some(&true) {
            version += 1;
        }
        if version >= versions.len() {
            break;
        }
        work.require(pos as usize, versions.len().max(1))?;
        let base_head = versions[version].0;
        let base_chain = versions[version].2.clone();
        let state = machine.arena.stack(base_head.stack).value.state;
        let has_shift =
            machine.state_has_shift(state)? || state_has_any_extra(machine.language(), state);
        let mut ordered: Vec<Action> = machine.potential_reductions(state)?.to_vec();
        if !has_shift && ordered.len() > 1 {
            let lang = machine.language();
            ordered.sort_by_key(|&action| match action {
                Action::Reduce { production, .. } => lang
                    .productions
                    .get(production as usize)
                    .map_or(SymbolId::MAX, |p| p.lhs),
                _ => SymbolId::MAX,
            });
        }
        let count = versions.len();
        let mut last = false;
        for &action in ordered.iter().rev() {
            work.require(pos as usize, 1)?;
            last = false;
            if stored.saturating_add(versions.len()) > VERSION_INDEX_CAP + 1 {
                continue;
            }
            let Some(next) = machine.apply_potential_reduce(base_head, action)? else {
                continue;
            };
            let next_len = machine.arena.stack(next.stack).height;
            if merge_stacks {
                let mut dup = false;
                for &(ex_head, ex_len, _) in &versions {
                    if ex_len == next_len
                        && same_full_stack_states(machine, ex_head.stack, next.stack, pos, work)?
                    {
                        dup = true;
                        break;
                    }
                }
                if dup {
                    last = true;
                    continue;
                }
            }
            let (opened_head, opened_len, _) = versions[0];
            let opened_state = machine.arena.stack(opened_head.stack).value.state;
            let next_state = machine.arena.stack(next.stack).value.state;
            let joins = !is_contracted_return(machine, opened_head, opened_len, next, next_len)
                && next_state == opened_state;
            let mut next_chain = base_chain.clone();
            next_chain.push(action);
            versions.push((next, next_len, next_chain));
            merged.push(joins);
            last = true;
        }
        if !has_shift && last {
            versions.swap_remove(version);
            merged.swap_remove(version);
            merged[0] = false;
            continue;
        }
        version = if version == 0 { count } else { version + 1 };
    }
    Ok(versions.into_iter().map(|(h, _, c)| (h, c)).collect())
}

pub(in crate::parse::recovery) fn extract_journal_steps(
    machine: &Machine<'_>,
    start: Option<JournalId>,
    stop: Option<JournalId>,
    max_steps: usize,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Vec<Step>>, Refusal> {
    let mut steps = Vec::new();
    let mut cur = start;
    while let Some(id) = cur {
        if stop.is_some() && cur == stop {
            steps.reverse();
            return Ok(Some(steps));
        }
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(id);
        steps.push(node.step);
        if steps.len() > max_steps {
            return Ok(None);
        }
        cur = node.parent;
    }
    if stop.is_some() {
        return Ok(None);
    }
    steps.reverse();
    Ok(Some(steps))
}

/// Extract journal steps of `head` in chronological order up to `max_steps` (fuel-metered).
pub(super) fn extract_head_steps(
    machine: &Machine<'_>,
    head: Head,
    max_steps: usize,
) -> Result<Option<Vec<Step>>, Refusal> {
    extract_journal_steps(
        machine,
        head.journal,
        None,
        max_steps,
        head.cursor.pos,
        machine.work(),
    )
}

/// Extract the full stack of `frontier` bottom-to-top.
fn extract_stack(machine: &Machine<'_>, frontier: &Frontier) -> Result<Vec<StackValue>, Refusal> {
    extract_stack_values(
        machine,
        frontier.head.stack,
        frontier.head.cursor.pos,
        machine.work(),
    )
}

pub(super) fn stack_value_to_state(v: StackValue) -> State {
    State {
        state: v.state,
        symbol: v.symbol,
        extra: v.flags & FLAG_EXTRA != 0,
        start: v.span.0,
        end: v.span.1,
        cost: v.visible_weight,
        has_error: v.contained_err,
        empty_end: v.empty_end,
    }
}

fn collect_stack_map<T>(
    machine: &Machine<'_>,
    stack: StackId,
    skip_extra: bool,
    pos: u32,
    work: Work<'_>,
    map: impl Fn(StackId, StackValue) -> T,
) -> Result<Vec<T>, Refusal> {
    let mut out = Vec::new();
    let mut cur = Some(stack);
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if !skip_extra || node.value.flags & FLAG_EXTRA == 0 || node.parent.is_none() {
            out.push(map(id, node.value));
        }
        cur = node.parent;
    }
    out.reverse();
    Ok(out)
}

pub(in crate::parse::recovery) fn extract_stack_values(
    machine: &Machine<'_>,
    stack: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<StackValue>, Refusal> {
    collect_stack_map(machine, stack, false, pos, work, |_, v| v)
}

pub(in crate::parse::recovery) fn extract_stack_entries(
    machine: &Machine<'_>,
    stack: StackId,
    skip_extra: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<(StackId, StackValue)>, Refusal> {
    collect_stack_map(machine, stack, skip_extra, pos, work, |id, v| (id, v))
}

pub(in crate::parse::recovery) fn extract_states(
    machine: &Machine<'_>,
    stack: StackId,
    skip_extra: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<State>, Refusal> {
    collect_stack_map(machine, stack, skip_extra, pos, work, |_, v| {
        stack_value_to_state(v)
    })
}

pub(super) fn extract_stack_until(
    machine: &Machine<'_>,
    stack: StackId,
    stop: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Vec<StackValue>>, Refusal> {
    let mut out = Vec::new();
    let mut cur = stack;
    while cur != stop {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(cur);
        out.push(node.value);
        let Some(parent) = node.parent else {
            return Ok(None);
        };
        cur = parent;
    }
    out.reverse();
    Ok(Some(out))
}

pub(super) fn stacks_match(
    machine: &Machine<'_>,
    mut a: Option<StackId>,
    mut b: Option<StackId>,
    strict_value: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    while let (Some(aid), Some(bid)) = (a, b) {
        if aid == bid {
            return Ok(true);
        }
        work.require(pos as usize, 1)?;
        let (na, nb) = (machine.arena.stack(aid), machine.arena.stack(bid));
        let eq = if strict_value {
            na.value == nb.value
        } else {
            (na.value.state, na.value.symbol, na.value.span)
                == (nb.value.state, nb.value.symbol, nb.value.span)
        };
        if !eq {
            return Ok(false);
        }
        a = na.parent;
        b = nb.parent;
    }
    Ok(a.is_none() && b.is_none())
}

pub(super) fn normal_head(stack: StackId, cursor: ProbeCursor) -> Head {
    Head {
        stack,
        cursor,
        look: None,
        phase: HeadPhase::Normal,
        journal: None,
        dynamic: 0,
        frame: None,
    }
}

pub(in crate::parse::recovery) fn stack_contains(
    machine: &Machine<'_>,
    start: StackId,
    target: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut cur = Some(start);
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        if id == target {
            return Ok(true);
        }
        cur = machine.arena.stack(id).parent;
    }
    Ok(false)
}

pub(in crate::parse::recovery) fn observes_held(
    input: &mut Input<'_, '_, '_>,
    state: StateId,
    cursor: ProbeCursor,
    held: (Token, ProbeCursor),
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let obs = input.observe_at(state, cursor, Phase::Recover);
    work.require_checkpoint(cursor.pos as usize)?;
    Ok(obs == Some(held))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn push_zero_width_head(
    machine: &mut Machine<'_>,
    base: Head,
    cursor: ProbeCursor,
    state: StateId,
    symbol: SymbolId,
    visible_weight: u32,
    err_cost: Option<u32>,
    empty_end: Option<u32>,
) -> Result<Head, Refusal> {
    let pos = cursor.pos;
    let public = machine
        .language()
        .public_states
        .transition(machine.arena.stack(base.stack).value.public, symbol);
    let (flags, contained_err, err_cost) = match err_cost {
        Some(cost) => (FLAG_MISSING | FLAG_HAS_ERROR, true, cost),
        None => (0, false, 0),
    };
    let stack = machine.arena.push_stack(
        Some(base.stack),
        StackValue {
            state,
            public,
            symbol,
            span: (pos, pos),
            flags,
            visible_weight,
            contained_err,
            err_cost,
            is_error_node: false,
            empty_end,
        },
    )?;
    Ok(Head {
        cursor,
        stack,
        ..base
    })
}

pub(in crate::parse::recovery) fn clean_shifted_opener(
    machine: &Machine<'_>,
    caller_state: StateId,
    open: StackValue,
    exact_cell: bool,
    require_clean: bool,
) -> Option<SymbolId> {
    if (require_clean && (open.flags & FLAG_EXTRA != 0 || open.contained_err))
        || open.span.0 >= open.span.1
    {
        return None;
    }
    let closer = machine.paired_closer(open.symbol)?;
    let expected = Action::Shift {
        state: open.state,
        extra: false,
    };
    let cell = machine.language().table.actions(caller_state, open.symbol);
    let shifted = if exact_cell {
        cell == [expected]
    } else {
        cell.contains(&expected)
    };
    shifted.then_some(closer)
}

pub(super) fn is_unnamed_literal(machine: &Machine<'_>, symbol: SymbolId) -> bool {
    !machine.is_nonterminal_or_aux(symbol)
        && !machine.language().is_named(symbol)
        && machine.language().lexer.string_token(symbol)
}

pub(super) fn unmatched_closer_at_slots(
    machine: &Machine<'_>,
    slots: &[StackValue],
    start: usize,
    require_non_empty: bool,
) -> Option<(usize, SymbolId)> {
    let mut open = Vec::new();
    for (index, slot) in slots.iter().enumerate().skip(start) {
        if require_non_empty && slot.span.0 >= slot.span.1 {
            continue;
        }
        if open.last().is_some_and(|&(_, close)| close == slot.symbol) {
            open.pop();
        } else if let Some(close) = machine.paired_closer(slot.symbol) {
            open.push((index, close));
        }
    }
    open.pop()
}

pub(super) fn sim_reduces_to_shift_closer(
    language: &Language,
    stack: &mut Vec<State>,
    spec: CloserSimSpec,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for _ in 0..spec.max_steps {
        work.require(spec.pos as usize, 1)?;
        let Some(top) = stack.last() else {
            return Ok(false);
        };
        match crate::parse::actions::action(language, top.state, spec.closer) {
            Some(Action::Shift { extra: false, .. }) => return Ok(true),
            Some(act @ Action::Reduce { .. }) => {
                if !reduce_sim_states(
                    language,
                    stack,
                    spec.base,
                    spec.pos,
                    act,
                    spec.skip_extras,
                    work,
                )? {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

/// True when the innermost open paired group at or above `keep` can close on its paired closer.
pub(super) fn can_close_inner_eof_group(
    machine: &Machine<'_>,
    slots: &[StackValue],
    keep: usize,
    pos: u32,
) -> Result<bool, Refusal> {
    let Some((open_index, closer)) = unmatched_closer_at_slots(machine, slots, keep, false) else {
        return Ok(false);
    };
    let mut stack: Vec<State> = slots.iter().copied().map(stack_value_to_state).collect();
    sim_reduces_to_shift_closer(
        machine.language(),
        &mut stack,
        CloserSimSpec {
            base: open_index,
            closer,
            max_steps: super::super::facts::STEPS,
            pos,
            skip_extras: true,
        },
        machine.work(),
    )
}

/// Rejects `keeps_eof_completion` when the raw pre-projection head is not a non-empty terminal
/// ending at `pos` or its first reduction is a forced hidden EOF unit.
pub(super) fn is_hidden_end_projection(
    machine: &Machine<'_>,
    halted: &Frontier,
    first_step: Option<&Step>,
    pos: u32,
) -> Result<bool, Refusal> {
    let Some(scan) = halted.halted_raw else {
        return Ok(true);
    };
    let Some((_, _, initial)) = top_non_extra(machine, scan, pos, machine.work())? else {
        return Ok(true);
    };
    if initial.span.1 != pos
        || initial.span.0 == initial.span.1
        || machine.is_nonterminal_or_aux(initial.symbol)
    {
        return Ok(true);
    }
    let language = machine.language();
    let Some(Step::Reduce { action, .. }) = first_step else {
        return Ok(false);
    };
    if !crate::parse::actions::transparent_unit(language, *action) {
        return Ok(false);
    }
    let hidden = crate::parse::actions::hidden_end_reduction(
        language,
        initial.state,
        pos,
        machine.work().control(),
    );
    machine.work().require_checkpoint(pos as usize)?;
    Ok(hidden.is_some_and(|act| crate::parse::actions::same_node(language, act, *action)))
}

pub(in crate::parse::recovery) fn top_non_extra(
    machine: &Machine<'_>,
    stack: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(StackId, Option<StackId>, StackValue)>, Refusal> {
    let mut cur = Some(stack);
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            return Ok(Some((id, node.parent, node.value)));
        }
        cur = node.parent;
    }
    Ok(None)
}

pub(in crate::parse::recovery) fn same_stack_slot(a: StackValue, b: StackValue) -> bool {
    a.state == b.state
        && a.symbol == b.symbol
        && a.span == b.span
        && a.flags == b.flags
        && a.visible_weight == b.visible_weight
        && a.contained_err == b.contained_err
        && a.err_cost == b.err_cost
        && a.is_error_node == b.is_error_node
}

/// Walk `Step::Reduce` entries from `start` back toward `stop` (up to `max_steps`).
/// Returns `(reached_stop, actions_in_chronological_order)`.
pub(in crate::parse::recovery) fn journal_reduce_actions(
    machine: &Machine<'_>,
    start: Option<JournalId>,
    stop: Option<JournalId>,
    max_steps: usize,
    provisional_only: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<(bool, Vec<Action>), Refusal> {
    let mut chain = Vec::new();
    let mut cur = start;
    let mut reached = false;
    for _ in 0..max_steps {
        if cur == stop {
            reached = true;
            break;
        }
        let Some(jid) = cur else { break };
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        match node.step {
            Step::Reduce {
                action,
                provisional,
                ..
            } if !provisional_only || provisional => {
                chain.push(action);
                cur = node.parent;
            }
            _ => break,
        }
    }
    chain.reverse();
    Ok((reached, chain))
}

fn same_eof_frontier(halted: &Frontier, accepted: &Frontier) -> bool {
    halted.head.cursor == accepted.head.cursor
        && halted.owner == accepted.owner
        && halted.origin.is_none()
        && accepted.origin.is_none()
        && !halted.head.in_extra()
        && !accepted.head.in_extra()
}

/// Shared EOF halt-vs-accept comparison context extracted once per `(halted, accepted)` pair.
pub(super) struct EofComparison {
    pub cursor: ProbeCursor,
    pub pos: u32,
    pub halted_steps: Vec<Step>,
    pub accepted_steps: Vec<Step>,
    pub slots: Vec<StackValue>,
}

impl EofComparison {
    pub(super) fn new(
        machine: &Machine<'_>,
        halted: &Frontier,
        accepted: &Frontier,
    ) -> Result<Option<Self>, Refusal> {
        if !same_eof_frontier(halted, accepted) {
            return Ok(None);
        }
        let Some(halted_steps) = extract_head_steps(machine, halted.head, 512)? else {
            return Ok(None);
        };
        let Some(accepted_steps) = extract_head_steps(machine, accepted.head, 512)? else {
            return Ok(None);
        };
        let slots = extract_stack(machine, halted)?;
        Ok(Some(Self {
            cursor: halted.head.cursor,
            pos: halted.head.cursor.pos,
            halted_steps,
            accepted_steps,
            slots,
        }))
    }

    pub(super) fn reduces_match_prefix(a: &[Step], b: &[Step]) -> bool {
        a.len() <= b.len()
            && a.iter().zip(b).all(|(x, y)| {
                matches!(
                    (x, y),
                    (Step::Reduce { action: a1, .. }, Step::Reduce { action: a2, .. }) if a1 == a2
                )
            })
    }

    /// Split `accepted_steps` at its final `Step::Return`, verifying all prior steps are
    /// reductions matching a prefix of `halted_steps`.
    pub(super) fn return_split(&self) -> Option<ReturnSplit<'_>> {
        if !self
            .halted_steps
            .iter()
            .all(|s| matches!(s, Step::Reduce { .. }))
        {
            return None;
        }
        let ret_idx = self
            .accepted_steps
            .iter()
            .rposition(|s| matches!(s, Step::Return { .. }))?;
        let (shared, tail) = self.accepted_steps.split_at(ret_idx);
        let [
            Step::Return {
                popped,
                keep,
                caller_state,
                ..
            },
            rest @ ..,
        ] = tail
        else {
            return None;
        };
        if !Self::reduces_match_prefix(shared, &self.halted_steps) {
            return None;
        }
        Some((shared, *popped, *keep, *caller_state, rest))
    }

    /// True when `completion` has exactly one trailing `Step::Missing` (not `excluded_sym`) at
    /// `self.cursor`, only reductions otherwise, and trailing bytes in `source` are separators.
    pub(super) fn trailing_closer_at_eof(
        &self,
        machine: &Machine<'_>,
        source: &[u8],
        completion: &[Step],
        excluded_sym: Option<SymbolId>,
    ) -> Result<bool, Refusal> {
        let mut non_reduces = completion
            .iter()
            .filter(|step| !matches!(step, Step::Reduce { .. }));
        let ok_missing = match non_reduces.next() {
            Some(Step::Missing { symbol, after, .. }) if *after == self.cursor => {
                match excluded_sym {
                    Some(excluded) => *symbol != excluded,
                    None => machine.is_closer_symbol(*symbol),
                }
            }
            _ => false,
        };
        if !ok_missing || non_reduces.next().is_some() {
            return Ok(false);
        }
        let sep_end = crate::lexer::separator_end_with_control(
            &machine.language().lexer,
            source,
            self.pos,
            machine.work().control(),
        );
        machine.work().require_checkpoint(self.pos as usize)?;
        Ok(sep_end as usize == source.len())
    }
}

/// Unified speculative stack reducer over `State` summaries.
pub(in crate::parse::recovery) fn reduce_sim_states(
    language: &Language,
    stack: &mut Vec<State>,
    base: usize,
    pos: u32,
    action: Action,
    skip_extras: bool,
    work: Work<'_>,
) -> Result<bool, Refusal> {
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
    let count = usize::from(child_count);
    if rule.children.len() != count {
        return Ok(false);
    }
    let (first, end) = if skip_extras {
        let mut end = stack.len();
        while end > base + 1 && stack[end - 1].extra {
            work.require(pos as usize, 1)?;
            end -= 1;
        }
        let mut first = end;
        let mut left = count;
        while left > 0 {
            if first <= base + 1 {
                return Ok(false);
            }
            work.require(pos as usize, 1)?;
            first -= 1;
            if !stack[first].extra {
                left -= 1;
            }
        }
        (first, end)
    } else {
        if stack.len() <= base + count {
            return Ok(false);
        }
        (stack.len() - count, stack.len())
    };
    let Some(caller) = first.checked_sub(1).and_then(|i| stack.get(i)) else {
        return Ok(false);
    };
    let Some(target) = language.table.goto(caller.state, rule.lhs) else {
        return Ok(false);
    };
    let mut weight = 0u32;
    let mut has_error = false;
    let mut step_idx = 0usize;
    for slot in &stack[first..end] {
        work.require(pos as usize, 1)?;
        has_error |= slot.has_error;
        if !skip_extras || !slot.extra {
            let aliased = rule
                .children
                .get(step_idx)
                .is_some_and(|c| c.alias.is_some());
            weight = weight.saturating_add(if aliased { 1 } else { slot.cost });
            step_idx += 1;
        }
    }
    let (start, end_byte) = if count == 0 {
        if skip_extras {
            (pos, pos)
        } else {
            let p = stack.last().map_or(pos, |s| s.end);
            (p, p)
        }
    } else {
        (stack[first].start, stack[end - 1].end)
    };
    let reduced = State {
        state: target,
        symbol: rule.lhs,
        extra: false,
        start,
        end: end_byte,
        cost: if language.is_visible(rule.lhs) {
            1
        } else {
            weight
        },
        has_error,
        empty_end: (count == 0).then_some(pos),
    };
    stack.splice(first..end, [reduced]);
    for extra in &mut stack[first + 1..] {
        work.require(pos as usize, 1)?;
        extra.state = target;
    }
    Ok(true)
}

pub(super) fn states_accept_end(
    language: &Language,
    stack: &mut Vec<State>,
    max_steps: usize,
    pos: u32,
    skip_extras: bool,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    for _ in 0..max_steps {
        work.require(pos as usize, 1)?;
        let Some(top) = stack.last() else {
            return Ok(false);
        };
        match crate::parse::actions::action(language, top.state, END) {
            Some(Action::Accept) => return Ok(true),
            Some(act @ Action::Reduce { .. }) => {
                if !reduce_sim_states(language, stack, 0, pos, act, skip_extras, work)? {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

pub(super) fn apply_reduce_or_potential(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    head: Head,
    action: Action,
) -> Result<Option<Head>, Refusal> {
    match machine.apply(input, head, Operator::Reduce(action))? {
        RecoveryOutcome::Continue(next) => Ok(Some(next)),
        _ => machine.apply_potential_reduce(head, action),
    }
}

pub(super) fn reduce_until_symbol(
    machine: &mut Machine<'_>,
    mut head: Head,
    sym: SymbolId,
    max_steps: usize,
    allow_empty: bool,
    work: Work<'_>,
) -> Result<Option<(Head, ReduceStop, Option<Action>)>, Refusal> {
    let pos = head.cursor.pos;
    let mut first_reduce = None;
    for _ in 0..max_steps {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(head.stack).value.state;
        match crate::parse::actions::action(machine.language(), st, sym) {
            Some(act @ Action::Reduce { child_count, .. }) if allow_empty || child_count > 0 => {
                first_reduce.get_or_insert(act);
                let Some(next) = machine.apply_potential_reduce(head, act)? else {
                    return Ok(None);
                };
                head = next;
            }
            Some(Action::Accept) => return Ok(Some((head, ReduceStop::Accept, first_reduce))),
            Some(Action::Shift { state, extra }) => {
                return Ok(Some((
                    head,
                    ReduceStop::Shift { state, extra },
                    first_reduce,
                )));
            }
            _ => return Ok(Some((head, ReduceStop::Other, first_reduce))),
        }
    }
    Ok(None)
}

/// True when `head` accepts `END` solely via compiled table `END` reductions/`Accept`.
pub(in crate::parse::recovery) fn stack_accepts_end(
    machine: &mut Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    Ok(matches!(
        reduce_until_symbol(machine, head, END, 32, true, work)?,
        Some((_, ReduceStop::Accept, _))
    ))
}

/// Follow only reductions on `closer` until reaching a non-extra `Shift` on `closer`.
pub(super) fn reduce_to_group_close(
    machine: &mut Machine<'_>,
    head: Head,
    closer: SymbolId,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    Ok(matches!(
        reduce_until_symbol(machine, head, closer, 32, true, work)?,
        Some((_, ReduceStop::Shift { extra: false, .. }, _))
    ))
}

pub(in crate::parse::recovery) fn walk_hidden_units(
    machine: &mut Machine<'_>,
    mut head: Head,
    max_steps: usize,
    work: Work<'_>,
) -> Result<Option<(Head, bool)>, Refusal> {
    let mut walked = false;
    for _ in 0..max_steps {
        work.require(head.cursor.pos as usize, 1)?;
        let st = machine.arena.stack(head.stack).value.state;
        let Some(step) = machine.hidden_unit_action(st)? else {
            break;
        };
        let Some(next) = machine.apply_potential_reduce(head, step)? else {
            return Ok(None);
        };
        head = next;
        walked = true;
    }
    Ok(Some((head, walked)))
}

struct CleanTrialState {
    mode: CleanTrialMode,
    shifts: usize,
    first_shift: Option<u32>,
    completed_entry: bool,
    completed_prior: bool,
    settled: bool,
    steps: usize,
}

impl CleanTrialState {
    fn new(mode: CleanTrialMode) -> Self {
        Self {
            mode,
            shifts: 0,
            first_shift: None,
            completed_entry: false,
            completed_prior: false,
            settled: false,
            steps: 0,
        }
    }

    fn allow_completed_entry(&self) -> bool {
        matches!(
            self.mode,
            CleanTrialMode::AcceptOrCompleteEntry | CleanTrialMode::AcceptCompleteOrSettle
        )
    }

    fn cap_window(&self) -> bool {
        self.mode == CleanTrialMode::ReturnEnd
    }

    fn allow_settled(&self) -> bool {
        self.mode == CleanTrialMode::AcceptCompleteOrSettle
    }
}

#[derive(Clone, Copy)]
struct ProbeStep {
    head: Head,
    top: StackValue,
    cur_tok: ProbeToken,
}

enum TrialStep {
    Continue(Head, Option<ProbeToken>),
    Finish(TrialEnd, Option<ProbeCursor>),
}

fn trial_apply_probe(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    step: ProbeStep,
    op: Operator,
) -> Result<Option<Head>, Refusal> {
    let mut head = step.head;
    let Some(obs) = input.seed_probe_observation(
        step.top.state,
        head.cursor,
        step.cur_tok,
        step.top.public,
    )?
    else {
        return Ok(None);
    };
    head.look = Some(obs);
    match machine.apply(input, head, op)? {
        RecoveryOutcome::Continue(next) => Ok(Some(next)),
        _ => Ok(None),
    }
}

fn trial_missing_action_end(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    step: ProbeStep,
    state: &CleanTrialState,
    work: Work<'_>,
) -> Result<(TrialEnd, Option<ProbeCursor>), Refusal> {
    if state.settled {
        return Ok((TrialEnd::CompletedEntry, None));
    }
    let language = machine.language();
    let rejected = !state.allow_completed_entry()
        && !step.head.in_extra()
        && step.cur_tok.token.symbol == END
        && step.cur_tok.after.pos == input.end_byte()
        && language.table.actions(step.top.state, END).is_empty()
        && crate::parse::actions::hidden_end_reduction(
            language,
            step.top.state,
            step.head.cursor.pos,
            input.control(),
        )
        .is_none();
    work.require_checkpoint(step.head.cursor.pos as usize)?;
    Ok((
        if rejected {
            TrialEnd::Rejected
        } else {
            TrialEnd::Unproved
        },
        None,
    ))
}

fn step_clean_trial(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    step: ProbeStep,
    action: Action,
    state: &mut CleanTrialState,
) -> Result<TrialStep, Refusal> {
    let allow_completed_entry = state.allow_completed_entry();
    let cap_window = state.cap_window();
    let allow_settled = state.allow_settled();
    let language = machine.language();
    state.steps += 1;
    match action {
        Action::Shift {
            state: target,
            extra: true,
        } if target != step.top.state => {
            let Some(next) = trial_apply_probe(machine, input, step, Operator::Extra(Extra::Enter))?
            else {
                return Ok(TrialStep::Finish(TrialEnd::Unproved, None));
            };
            Ok(TrialStep::Continue(next, None))
        }
        Action::Shift { extra, .. } => {
            let Some(next) = trial_apply_probe(machine, input, step, Operator::Shift)? else {
                return Ok(TrialStep::Finish(TrialEnd::Unproved, None));
            };
            if !extra && !next.in_extra() {
                state.first_shift.get_or_insert(step.cur_tok.token.start);
                state.shifts += usize::from(language.is_visible(step.cur_tok.token.symbol));
                if cap_window && state.shifts >= 6 {
                    return Ok(TrialStep::Finish(TrialEnd::Unproved, None));
                }
                if allow_completed_entry
                    && state.shifts >= 6
                    && state.steps >= 192
                    && state.completed_entry
                {
                    return Ok(TrialStep::Finish(TrialEnd::CompletedEntry, None));
                }
            }
            Ok(TrialStep::Continue(next, None))
        }
        act @ Action::Reduce {
            production,
            child_count,
        } => {
            let Some(next) = machine.apply_potential_reduce(step.head, act)? else {
                return Ok(TrialStep::Finish(TrialEnd::Unproved, None));
            };
            if child_count > 1
                && !next.in_extra()
                && let Some(rule) = language.productions.get(production as usize)
                && (language.grammar_is_visible(rule.lhs) || language.is_named(rule.lhs))
            {
                if allow_settled && state.shifts == 0 {
                    state.completed_prior = true;
                }
                if allow_completed_entry
                    && !state.completed_entry
                    && state.shifts > 0
                    && machine.arena.stack(next.stack).value.span.0
                        == state.first_shift.unwrap_or(u32::MAX)
                {
                    state.completed_entry = true;
                }
            }
            Ok(TrialStep::Continue(next, Some(step.cur_tok)))
        }
        Action::Accept if step.head.in_extra() => {
            let Some(next) = trial_apply_probe(machine, input, step, Operator::Extra(Extra::Leave))?
            else {
                return Ok(TrialStep::Finish(TrialEnd::Unproved, None));
            };
            Ok(TrialStep::Continue(next, None))
        }
        Action::Accept => {
            let ok =
                step.cur_tok.token.symbol == END && step.cur_tok.after.pos == input.end_byte();
            Ok(TrialStep::Finish(
                if ok {
                    TrialEnd::Accepted
                } else {
                    TrialEnd::Unproved
                },
                None,
            ))
        }
        Action::Deferred { .. } => Ok(TrialStep::Finish(TrialEnd::Unproved, None)),
    }
}

pub(super) fn run_clean_trial(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    mut head: Head,
    mut token: Option<ProbeToken>,
    mode: CleanTrialMode,
    work: Work<'_>,
) -> Result<(TrialEnd, Option<ProbeCursor>), Refusal> {
    let start_pos = head.cursor.pos;
    let mut state = CleanTrialState::new(mode);
    let caller_accepts_end = state.allow_settled() && stack_accepts_end(machine, head, work)?;
    for _ in 0..if state.cap_window() { 192 } else { 384 } {
        work.require(head.cursor.pos as usize, 1)?;
        let top = machine.arena.stack(head.stack).value;
        let current = match token {
            Some(tok) => Some(tok),
            None => {
                let p = input.recovery_token(top.state, head.cursor);
                work.require_checkpoint(head.cursor.pos as usize)?;
                p
            }
        };
        let Some(cur_tok) = current else {
            let ok = state.settled
                || (state.allow_settled()
                    && state.completed_prior
                    && state.shifts > 0
                    && head.cursor.pos > start_pos
                    && input.scanner_end_at(head.cursor).is_some());
            return Ok((
                if ok {
                    TrialEnd::CompletedEntry
                } else {
                    TrialEnd::Unproved
                },
                Some(head.cursor),
            ));
        };
        let action = match crate::parse::actions::action(
            machine.language(),
            top.state,
            cur_tok.token.symbol,
        ) {
            Some(Action::Deferred { decision }) => {
                let states = machine.stack_to_states(head)?;
                let sel = input.decide_from_states(decision, cur_tok, &states);
                work.require_checkpoint(head.cursor.pos as usize)?;
                sel
            }
            other => other,
        };
        let step = ProbeStep { head, top, cur_tok };
        let Some(action) = action else {
            return trial_missing_action_end(machine, input, step, &state, work);
        };
        match step_clean_trial(machine, input, step, action, &mut state)? {
            TrialStep::Continue(next_head, next_tok) => {
                head = next_head;
                token = next_tok;
            }
            TrialStep::Finish(end, stop) => return Ok((end, stop)),
        }
        if caller_accepts_end
            && !state.settled
            && state.shifts > 0
            && !head.in_extra()
            && stack_accepts_end(machine, head, work)?
        {
            state.settled = true;
        }
    }
    Ok((TrialEnd::Unproved, None))
}

pub(in crate::parse::recovery) fn trial_return_end(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    start: Head,
    work: Work<'_>,
) -> Result<TrialEnd, Refusal> {
    Ok(run_clean_trial(machine, input, start, None, CleanTrialMode::ReturnEnd, work)?.0)
}

#[derive(Default)]
struct MidstreamState {
    shifts: u32,
    any_shift: bool,
    reduced: bool,
}

enum MidstreamStep {
    Continue(Head),
    Return(bool),
}

fn step_midstream_unobserved(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe: Head,
    cell_action: Option<Action>,
    reduced: &mut bool,
) -> Result<MidstreamStep, Refusal> {
    let st = machine.arena.stack(probe.stack).value.state;
    match cell_action {
        Some(Action::Deferred { .. }) => {
            if *reduced {
                return Ok(MidstreamStep::Return(true));
            }
            let Some(alts) = machine.deferred_actions(st, probe.look, probe.cursor.pos)? else {
                return Ok(MidstreamStep::Return(false));
            };
            let alts: Vec<Action> = alts.to_vec();
            for alt in alts {
                let Action::Reduce { child_count: 1.., .. } = alt else {
                    continue;
                };
                let Some(next) = machine.apply_potential_reduce(probe, alt)? else {
                    continue;
                };
                let next_st = machine.arena.stack(next.stack).value.state;
                if matches!(
                    machine.actions(next_st, next.look),
                    [Action::Shift { extra: false, .. }]
                ) {
                    return Ok(MidstreamStep::Return(true));
                }
            }
            Ok(MidstreamStep::Return(false))
        }
        Some(Action::Shift { extra: false, .. } | Action::Accept) => {
            Ok(MidstreamStep::Return(*reduced))
        }
        Some(a @ Action::Reduce { child_count, .. }) => {
            let RecoveryOutcome::Continue(next) =
                machine.apply(input, probe, Operator::Reduce(a))?
            else {
                return Ok(MidstreamStep::Return(false));
            };
            if child_count > 0 {
                *reduced = true;
            }
            Ok(MidstreamStep::Continue(next))
        }
        _ => Ok(MidstreamStep::Return(false)),
    }
}

fn step_midstream_observed(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe: Head,
    cell_action: Option<Action>,
    look_sym: Option<SymbolId>,
    state: &mut MidstreamState,
) -> Result<MidstreamStep, Refusal> {
    const TARGET_SHIFTS: u32 = 6;
    let st = machine.arena.stack(probe.stack).value.state;
    let op = match cell_action {
        Some(Action::Accept) if probe.in_extra() => Operator::Extra(Extra::Leave),
        Some(Action::Accept) => return Ok(MidstreamStep::Return(state.reduced || state.any_shift)),
        Some(Action::Shift {
            state: target,
            extra: true,
        }) if target != st => Operator::Extra(Extra::Enter),
        Some(Action::Shift { extra: true, .. }) => Operator::Shift,
        Some(Action::Shift { extra: false, .. }) => {
            if !state.any_shift && !state.reduced {
                return Ok(MidstreamStep::Return(false));
            }
            let RecoveryOutcome::Continue(next) =
                machine.apply(input, probe, Operator::Shift)?
            else {
                return Ok(MidstreamStep::Return(false));
            };
            state.any_shift = true;
            if look_sym.is_some_and(|s| machine.is_visible_symbol(s)) {
                state.shifts = state.shifts.saturating_add(1);
            }
            return Ok(if state.shifts >= TARGET_SHIFTS {
                MidstreamStep::Return(true)
            } else {
                MidstreamStep::Continue(next)
            });
        }
        Some(a @ Action::Reduce { child_count, .. }) => {
            let RecoveryOutcome::Continue(next) =
                machine.apply(input, probe, Operator::Reduce(a))?
            else {
                return Ok(MidstreamStep::Return(false));
            };
            if child_count > 0 {
                state.reduced = true;
            }
            return Ok(MidstreamStep::Continue(next));
        }
        Some(Action::Deferred { .. }) => {
            return Ok(MidstreamStep::Return(state.reduced && state.shifts >= 2));
        }
        None => Operator::ReclassifyWord,
    };
    match machine.apply(input, probe, op)? {
        RecoveryOutcome::Continue(next) => Ok(MidstreamStep::Continue(next)),
        _ => Ok(MidstreamStep::Return(false)),
    }
}

/// Shared clean-continuation driver for mid-stream `InsertMissing` proofs
/// (`observe = true, budget = 192` for full proof; `observe = false, budget = 24` for bounded).
pub(in crate::parse::recovery) fn run_midstream_trial(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    mut probe: Head,
    reduced: bool,
    observe: bool,
    budget: usize,
) -> Result<bool, Refusal> {
    if (!observe && probe.look.is_none()) || budget == 0 {
        return Ok(false);
    }
    let mut state = MidstreamState {
        reduced,
        ..MidstreamState::default()
    };
    for _ in 0..budget {
        work.require(probe.cursor.pos as usize, 1)?;
        if observe && probe.look.is_none() {
            match machine.apply(input, probe, Operator::Observe)? {
                RecoveryOutcome::Continue(next)
                    if !matches!(next.phase, HeadPhase::PausedAtError) =>
                {
                    probe = next;
                }
                _ => return Ok(false),
            }
        }
        let st = machine.arena.stack(probe.stack).value.state;
        let look_sym = probe.look.map(|l| l.token.symbol);
        let cell_action = if observe {
            if input.in_repair_proof()
                && look_sym.is_some_and(|s| {
                    matches!(
                        crate::parse::actions::action(machine.language(), st, s),
                        Some(Action::Deferred { .. })
                    )
                })
            {
                Some(Action::Deferred { decision: 0 })
            } else {
                machine.resolved_action(input, probe)?
            }
        } else {
            match machine.actions(st, probe.look) {
                [only] => Some(*only),
                _ => None,
            }
        };
        let step = if observe {
            step_midstream_observed(machine, input, probe, cell_action, look_sym, &mut state)?
        } else {
            step_midstream_unobserved(machine, input, probe, cell_action, &mut state.reduced)?
        };
        match step {
            MidstreamStep::Continue(next) => probe = next,
            MidstreamStep::Return(done) => return Ok(done),
        }
    }
    Ok(false)
}
