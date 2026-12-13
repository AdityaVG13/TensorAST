//! Shared EOF group gates, optional-body return checks, and slot viability primitives.
//! Layer 1 of `eof/*` above `primitives`; imported by `sibling_gates`, `terminator_gates`,
//! `slot_viability`, `exhausted`, and `arbitration` (strictly acyclic).

use super::super::facts::{RECOVERY_COST, SUMMARY_DEPTH, State};
use super::super::frontier::Frontier;
use super::super::machine::{
    Head, Machine, Observation, PreShiftPrefix, StackId, StackValue, Step,
};
use super::primitives::{
    EofComparison, clean_shifted_opener, extract_stack_entries, observes_held,
    push_zero_width_head, reduce_sim_states, reduce_to_group_close, stack_accepts_end,
    stack_contains, stack_value_to_state, states_accept_end, top_non_extra,
};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, Language, SymbolId};
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::states::PublicState;
use crate::table::{Action, EndBorrowClass, MaterializedEndCell, StateId};
use crate::tree::FLAG_EXTRA;

type OptionalBodyReturn = (Head, u32, u32, u32, usize);
type InnerTerminatorResult = (Head, SymbolId, Vec<SymbolId>, u32, Vec<Action>);

/// Shared context for EOF missing-token viability checks.
pub(super) struct EofMissingCtx<'a> {
    pub past: Head,
    pub pre_shift: Head,
    pub symbol: SymbolId,
    pub pre_shift_reduces: &'a [Action],
    pub pre_reduce_states: &'a [(StateId, PublicState)],
    pub prefix: PreShiftPrefix,
    pub recent_missing: Option<SymbolId>,
    pub scanner_changed: bool,
    pub enclosing_closer: bool,
    pub allow_caller: bool,
    pub stored: usize,
}

/// How `finish_missing_head` may continue reducing at EOF after shifting an inserted terminal.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::parse::recovery) enum EofReduceMode {
    None,
    Caller,
    Shared,
}

/// Result of EOF missing-token viability proof for one candidate symbol on a paused head.
pub(in crate::parse::recovery) enum EofMissingOutcome {
    /// Admit this candidate, with `(first_reduction_hint, reduce_mode, witnessed_look, is_end_slot)`.
    Accept(Option<Action>, EofReduceMode, Option<Observation>, bool),
    /// Admit a proved paired inner+outer completion, carrying the already-shifted outer head.
    AcceptCompleted(Head),
    /// Immediately replace a word candidate with a proved closer (`(closer, inner, optional_outer)`).
    AcceptReplacement(SymbolId, Head, Option<Head>),
    /// Reject this candidate and continue scanning remaining symbols on this head.
    Reject,
    /// Stop nominating on this head (e.g. a required inner terminator blocked this slot).
    StopHead,
    /// Abort the versioned recovery session (padded EOF witness failure).
    AbortSession,
    /// Redirect nomination on this head to an enclosing grouping closer.
    RedirectCloser(SymbolId),
}

#[derive(Clone, Copy)]
pub(super) enum EofSlotKind {
    DirectEnd(Option<Action>),
    ScannerBoundary(SymbolId, Action),
    Caller(Action),
    EnclosingGroup(Action, Option<Head>),
    Shared(Action),
    WordEof(Action),
}

impl EofSlotKind {
    pub(super) fn first_reduction(self) -> Option<Action> {
        match self {
            Self::DirectEnd(red) => red,
            Self::ScannerBoundary(_, red)
            | Self::Caller(red)
            | Self::EnclosingGroup(red, _)
            | Self::Shared(red)
            | Self::WordEof(red) => Some(red),
        }
    }

    pub(super) fn is_end_slot(self) -> bool {
        matches!(
            self,
            Self::Caller(_) | Self::EnclosingGroup(_, _) | Self::Shared(_)
        )
    }

    pub(super) fn is_shared(self) -> bool {
        matches!(self, Self::Shared(_))
    }

    pub(super) fn is_scanner_boundary(self) -> bool {
        matches!(self, Self::ScannerBoundary(_, _))
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::DirectEnd(_) => "direct",
            Self::ScannerBoundary(_, _) => "scanner",
            Self::Caller(_) => "caller",
            Self::EnclosingGroup(_, _) => "enclosing",
            Self::Shared(_) => "shared",
            Self::WordEof(_) => "word",
        }
    }
}

pub(super) fn stack_states_accept_end(
    language: &Language,
    slots: &[StackValue],
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut stack: Vec<State> = slots
        .iter()
        .enumerate()
        .filter(|(idx, s)| *idx == 0 || s.flags & FLAG_EXTRA == 0)
        .map(|(_, s)| stack_value_to_state(*s))
        .collect();
    states_accept_end(language, &mut stack, 32, pos, false, work)
}

fn shared_projected_reductions(machine: &Machine<'_>, cmp: &EofComparison) -> Option<bool> {
    let language = machine.language();
    let last_j = cmp.accepted_steps.last()?;
    let Step::Reduce {
        action: Action::Reduce { child_count: 0, .. },
        ..
    } = *last_j
    else {
        return None;
    };
    let prev_j = cmp
        .accepted_steps
        .get(cmp.accepted_steps.len().checked_sub(2)?)?;
    if !matches!(prev_j, Step::Return { .. }) {
        return None;
    }
    let shared = cmp
        .accepted_steps
        .get(..cmp.accepted_steps.len().saturating_sub(2))?;
    if !EofComparison::reduces_match_prefix(shared, &cmp.halted_steps) {
        return None;
    }
    let mut shared_handle = false;
    for (idx, step) in cmp.halted_steps.iter().enumerate() {
        let Step::Reduce { action, .. } = *step else {
            return None;
        };
        let transparent = crate::parse::actions::transparent_unit(language, action);
        shared_handle |= !transparent;
        if idx >= shared.len() && !transparent {
            return None;
        }
    }
    if cmp.slots.len() <= 2 || cmp.slots[0].state != language.table.start {
        return None;
    }
    if cmp.slots[1..]
        .iter()
        .any(|s| s.flags & FLAG_EXTRA != 0 || s.contained_err)
    {
        return None;
    }
    Some(shared_handle)
}

fn close_inner_group_on_states(
    language: &Language,
    slots: &[StackValue],
    index: usize,
    opener: StackValue,
    closer: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Vec<State>>, Refusal> {
    let mut closed: Vec<State> = slots.iter().copied().map(stack_value_to_state).collect();
    let mut shifted_closer = false;
    for _ in 0..32 {
        work.require(pos as usize, 1)?;
        let Some(top) = closed.last() else {
            return Ok(None);
        };
        let st = top.state;
        match language.table.actions(st, closer) {
            [act @ Action::Reduce { .. }] => {
                if !reduce_sim_states(language, &mut closed, 0, pos, *act, false, work)? {
                    return Ok(None);
                }
            }
            [
                Action::Shift {
                    state: target,
                    extra: false,
                },
            ] => {
                closed.push(State {
                    state: *target,
                    symbol: closer,
                    extra: false,
                    start: pos,
                    end: pos,
                    cost: 0,
                    has_error: false,
                    empty_end: None,
                });
                shifted_closer = true;
                break;
            }
            _ => return Ok(None),
        }
    }
    if !shifted_closer {
        return Ok(None);
    }
    let Some(target_top) = closed.last() else {
        return Ok(None);
    };
    let target_st = target_top.state;
    let mut found_act = None;
    for (_, cell) in language.table.action_cells(target_st) {
        work.require(pos as usize, 1)?;
        if let Some(a) = cell.iter().copied().find(|a| {
            matches!(
                a,
                Action::Reduce {
                    child_count: 2..,
                    ..
                }
            )
        }) {
            found_act = Some(a);
            break;
        }
    }
    let Some(act @ Action::Reduce { production, .. }) = found_act else {
        return Ok(None);
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return Ok(None);
    };
    if rule.rhs.first() != Some(&opener.symbol) || rule.rhs.last() != Some(&closer) {
        return Ok(None);
    }
    if !reduce_sim_states(language, &mut closed, 0, pos, act, false, work)?
        || closed.len() != index + 1
    {
        return Ok(None);
    }
    Ok(Some(closed))
}

fn closed_group_blocks_return(
    machine: &Machine<'_>,
    mut closed: Vec<State>,
    observed_body: bool,
    shared_handle: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let mut needs_extra = shared_handle;
    let mut extra_unit = false;
    for _ in 0..16 {
        work.require(pos as usize, 1)?;
        let Some(top) = closed.last() else {
            return Ok(false);
        };
        let st = top.state;
        let [completion @ Action::Reduce { child_count, .. }] = machine.potential_reductions(st)?
        else {
            return Ok(false);
        };
        let summary = machine.summary(st)?;
        let has_shift = summary.has_shift;
        let has_extra_entry = summary.has_extra;
        if *child_count >= 2 {
            let blocks_return = if needs_extra {
                observed_body && (extra_unit || (has_shift && has_extra_entry))
            } else {
                has_shift
            };
            if !blocks_return
                || states_accept_end(language, &mut closed.clone(), 32, pos, false, work)?
            {
                return Ok(false);
            }
            return reduce_sim_states(language, &mut closed, 0, pos, *completion, false, work);
        }
        if !observed_body
            || has_shift
            || !crate::parse::actions::transparent_unit(language, *completion)
            || !reduce_sim_states(language, &mut closed, 0, pos, *completion, false, work)?
        {
            return Ok(false);
        }
        extra_unit |= has_extra_entry;
        needs_extra = true;
    }
    Ok(false)
}

/// An empty document return may publish the very same error forest as halting at EOF.
/// Keep the active halted frontier on an exact tie when its inner paired group can close
/// and its resulting caller still has a shiftable multi-child completion.
pub(super) fn keeps_unfinished_inner_group(
    machine: &Machine<'_>,
    cmp: &EofComparison,
) -> Result<bool, Refusal> {
    let Some(shared_handle) = shared_projected_reductions(machine, cmp) else {
        return Ok(false);
    };
    let language = machine.language();
    let pos = cmp.pos;
    let work = machine.work();
    let slots = &cmp.slots;
    for index in (2..slots.len()).rev() {
        let opener = slots[index];
        if machine.is_closer_symbol(opener.symbol) {
            return Ok(false);
        }
        let caller = slots[index - 1];
        let Some(closer) = clean_shifted_opener(machine, caller.state, opener, false, false) else {
            if machine.paired_closer(opener.symbol).is_some() {
                return Ok(false);
            }
            continue;
        };
        if stack_states_accept_end(language, &slots[..index], pos, work)? {
            return Ok(false);
        }
        let Some(closed) =
            close_inner_group_on_states(language, slots, index, opener, closer, pos, work)?
        else {
            return Ok(false);
        };
        let observed_body = slots[index + 1..]
            .iter()
            .any(|s| s.flags & FLAG_EXTRA == 0 && s.span.0 < s.span.1);
        return closed_group_blocks_return(
            machine,
            closed,
            observed_body,
            shared_handle,
            pos,
            work,
        );
    }
    Ok(false)
}

struct OptionalBodyProbe {
    cursor: ProbeCursor,
    look: Observation,
    layout: bool,
    terminator: Option<SymbolId>,
}

struct OptionalBodySpec {
    production: u32,
    below_state: StateId,
    open_symbol: SymbolId,
    closer: SymbolId,
    held: SymbolId,
    pos: u32,
}

struct OptionalBodyAccept {
    raw: Head,
    below_id: StackId,
    below_state: StateId,
    open_symbol: SymbolId,
    closer: SymbolId,
    held: SymbolId,
    look: Observation,
}

struct OptionalPastWindow {
    raw: Head,
    raw_idx: usize,
    raw_top_depth: usize,
    open_id: StackId,
    caller_depth: usize,
    pos: u32,
}

fn optional_body_terminator(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    cursor: ProbeCursor,
    head_stack: StackId,
    look: Observation,
    padded: bool,
    work: Work<'_>,
) -> Result<Option<SymbolId>, Refusal> {
    let pos = cursor.pos;
    let language = machine.language();
    let failed = machine.arena.stack(head_stack).value;
    let term = if padded
        && failed.flags & FLAG_EXTRA == 0
        && failed.span.1 == pos
        && failed.span.0 < failed.span.1
        && !machine.is_nonterminal_or_aux(failed.symbol)
        && language
            .lexer
            .string_token_at(failed.symbol, pos as usize, work)
    {
        let retry = input.recovery_error(cursor, true, Some(failed.state));
        work.require_checkpoint(pos as usize)?;
        retry
            .filter(|r| {
                r.token.start == pos
                    && r.token.end == look.token.start
                    && r.after == look.after
                    && language.scanner.is_terminator(r.token.symbol)
                    && input.separator_span(pos, look.token.start)
            })
            .map(|r| r.token.symbol)
    } else {
        None
    };
    work.require_checkpoint(pos as usize)?;
    Ok(term)
}

fn find_optional_body_held(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    probe: &OptionalBodyProbe,
    below: StackValue,
    open: StackValue,
    work: Work<'_>,
) -> Result<Option<(SymbolId, SymbolId)>, Refusal> {
    let language = machine.language();
    let pos = probe.cursor.pos;
    let direct = probe.layout && !language.table.actions(below.state, END).is_empty();
    if !direct && probe.terminator.is_none() {
        return Ok(None);
    }
    let Some(closer) = machine.paired_closer(open.symbol) else {
        return Ok(None);
    };
    let observed = input.observe_at(below.state, probe.cursor, Phase::Recover);
    work.require_checkpoint(pos as usize)?;
    let held = if direct && observed == Some((probe.look.token, probe.look.after)) {
        END
    } else if let Some((tok, after)) = observed
        && probe.terminator == Some(tok.symbol)
        && tok.start == pos
        && tok.end == pos
        && after == probe.cursor
    {
        tok.symbol
    } else {
        return Ok(None);
    };
    Ok(Some((closer, held)))
}

fn admits_optional_body_prefix(
    machine: &Machine<'_>,
    spec: &OptionalBodySpec,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let rule = &language.productions[spec.production as usize];
    for sibling in machine.productions_of(rule.lhs, spec.pos)? {
        work.require(spec.pos as usize, sibling.rhs.len() + 1)?;
        if let Some((&body, prefix)) = sibling.rhs.split_last()
            && prefix == rule.rhs.as_ref()
            && sibling.children.starts_with(&rule.children)
            && language.table.goto(spec.below_state, body).is_some()
            && (spec.held == END
                || machine.productions_of(body, spec.pos)?.any(|bp| {
                    bp.rhs.first() == Some(&spec.open_symbol) && bp.rhs.last() == Some(&spec.closer)
                }))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn optional_body_accepts(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    req: &OptionalBodyAccept,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = req.raw.cursor.pos;
    let mut trial = Head {
        stack: req.below_id,
        ..req.raw
    };
    let mut optional_body = false;
    for _ in 0..64 {
        work.require(pos as usize, 1)?;
        let language = machine.language();
        let top_st = machine.arena.stack(trial.stack).value.state;
        match language.table.actions(top_st, req.held) {
            [act @ Action::Reduce { production, .. }] => {
                if !optional_body {
                    let spec = OptionalBodySpec {
                        production: *production,
                        below_state: req.below_state,
                        open_symbol: req.open_symbol,
                        closer: req.closer,
                        held: req.held,
                        pos,
                    };
                    optional_body = admits_optional_body_prefix(machine, &spec, work)?;
                }
                let Some(next) = machine.apply_potential_reduce(trial, *act)? else {
                    return Ok(false);
                };
                trial = next;
            }
            [Action::Accept] => return Ok(req.held == END && optional_body),
            [
                Action::Shift {
                    state,
                    extra: false,
                },
            ] if req.held != END && optional_body => {
                let target_state = *state;
                let pushed_head = push_zero_width_head(
                    machine,
                    trial,
                    trial.cursor,
                    target_state,
                    req.held,
                    u32::from(language.is_visible(req.held)),
                    None,
                    Some(pos),
                )?;
                return Ok(observes_held(
                    input,
                    target_state,
                    req.raw.cursor,
                    (req.look.token, req.look.after),
                    work,
                )? && stack_accepts_end(machine, pushed_head, work)?);
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

fn bounded_optional_body_past(
    machine: &Machine<'_>,
    pasts_slice: &[Head],
    window: OptionalPastWindow,
    work: Work<'_>,
) -> Result<Option<(Head, usize)>, Refusal> {
    if window.raw_top_depth.saturating_sub(window.caller_depth) < SUMMARY_DEPTH {
        return Ok(Some((window.raw, window.raw_idx)));
    }
    for (idx, &past) in pasts_slice.iter().enumerate().rev() {
        work.require(window.pos as usize, 1)?;
        let ptop = machine.arena.stack(past.stack).depth_non_extra;
        if ptop.saturating_sub(window.caller_depth) < SUMMARY_DEPTH
            && stack_contains(machine, past.stack, window.open_id, window.pos, work)?
        {
            return Ok(Some((past, idx)));
        }
    }
    Ok(None)
}

/// A fresh EOF failure can leave a complete header before an explicit optional body
/// (e.g. a function/declaration header `fn f() { ...` or a layout grammar header before an open
/// group). Offer that caller only if it owns the observed opener, admits the longer production,
/// and accepts the same EOF.
pub(in crate::parse::recovery) fn return_before_optional_body(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    work: Work<'_>,
    frontier: &Frontier,
    look: Observation,
    pasts_slice: &[Head],
) -> Result<Option<OptionalBodyReturn>, Refusal> {
    let language = machine.language();
    let head = frontier.head;
    let cursor = head.cursor;
    let pos = cursor.pos;
    let layout = language.scanner.has_layout();
    let padded = look.token.start > pos && !language.scanner.is_empty();
    if frontier.cost != RECOVERY_COST
        || head.in_extra()
        || frontier.island_skips != 0
        || !(layout || padded)
        || look.after.pos != input.end_byte()
        || look.after.snapshot != cursor.snapshot
    {
        return Ok(None);
    }
    let terminator =
        optional_body_terminator(machine, input, cursor, head.stack, look, padded, work)?;
    if !layout && terminator.is_none() {
        return Ok(None);
    }
    let Some((raw_idx, &raw)) = pasts_slice
        .iter()
        .enumerate()
        .find(|(_, p)| p.cursor == cursor && p.journal == head.journal)
    else {
        return Ok(None);
    };
    let probe = OptionalBodyProbe {
        cursor,
        look,
        layout,
        terminator,
    };
    let raw_entries = extract_stack_entries(machine, raw.stack, false, pos, work)?;
    let raw_top_depth = machine.arena.stack(raw.stack).depth_non_extra;
    for keep in 3..raw_entries.len() {
        work.require(pos as usize, 1)?;
        let (below_id, below) = raw_entries[keep - 1];
        let (open_id, open) = raw_entries[keep];
        if below.flags & FLAG_EXTRA != 0
            || below.contained_err
            || below.span.0 >= below.span.1
            || open.flags & FLAG_EXTRA != 0
            || open.contained_err
            || open.span.0 >= open.span.1
            || machine.language().scanner.is_layout(open.symbol)
            || machine.language().table.actions(below.state, open.symbol)
                != [Action::Shift {
                    state: open.state,
                    extra: false,
                }]
        {
            continue;
        }
        let Some((closer, held)) =
            find_optional_body_held(machine, input, &probe, below, open, work)?
        else {
            continue;
        };
        let accept_req = OptionalBodyAccept {
            raw,
            below_id,
            below_state: below.state,
            open_symbol: open.symbol,
            closer,
            held,
            look,
        };
        if !optional_body_accepts(machine, input, &accept_req, work)? {
            continue;
        }
        let caller_depth = machine.arena.stack(below_id).depth_non_extra;
        let window = OptionalPastWindow {
            raw,
            raw_idx,
            raw_top_depth,
            open_id,
            caller_depth,
            pos,
        };
        let Some((chosen_past, chosen_idx)) =
            bounded_optional_body_past(machine, pasts_slice, window, work)?
        else {
            continue;
        };
        if let Some((returned, cost, popped, ret_start)) = machine.return_with_island_unchecked(
            source,
            chosen_past,
            below_id,
            frontier.cost,
            frontier.island_span,
            frontier.island_trees,
        )? {
            return Ok(Some((returned, cost, popped, ret_start, chosen_idx)));
        }
        break;
    }
    Ok(None)
}

/// Exact reference-table `END` reduction shared across all LR states that originate from
/// the same `PublicState` and external-scanner validity mask.
pub(in crate::parse::recovery) fn caller_end_reduction(
    machine: &Machine<'_>,
    state: StateId,
    public: PublicState,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Action>, Refusal> {
    let language = machine.language();
    let table = &language.table;
    if !table.actions(state, END).is_empty()
        || public == PublicState::ERROR
        || language.public_states.transition(public, END) != PublicState::ERROR
        || machine.potential_reductions(state)?.is_empty()
    {
        return Ok(None);
    }
    let Some((_, mode)) = table.modes(state) else {
        return Ok(None);
    };
    let Some(externals) = table.valid_externals(mode) else {
        return Ok(None);
    };
    let origins = &language.public_states.origins;
    let end_states = machine.end_states(pos)?;
    work.require(pos as usize, end_states.len().max(1))?;
    let mut reduction = None;
    for row in end_states {
        let donor = row.state;
        if origins.get(donor as usize) != Some(&public) {
            continue;
        }
        let actions = table.actions(donor, END);
        let Some((_, donor_mode)) = table.modes(donor) else {
            return Ok(None);
        };
        if donor_mode != mode {
            work.require(pos as usize, externals.len())?;
            if table.valid_externals(donor_mode) != Some(externals) {
                continue;
            }
        }
        let &[
            action @ Action::Reduce {
                child_count: 1.., ..
            },
        ] = actions
        else {
            return Ok(None);
        };
        if reduction.is_some_and(|previous| previous != action) {
            return Ok(None);
        }
        reduction = Some(action);
    }
    let Some(reduction) = reduction else {
        return Ok(None);
    };
    for (_, actions) in table.action_cells(state) {
        work.require(pos as usize, actions.len().saturating_add(1))?;
        if actions.contains(&reduction) {
            return Ok(Some(reduction));
        }
    }
    Ok(None)
}

/// Bounded O(arity + extras) `END` borrow resolution backed by pre-minimization
fn resolve_candidate_end_cell(
    machine: &mut Machine<'_>,
    state: StateId,
    head: Head,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Action, bool)>, Refusal> {
    let table = &machine.language().table;
    if !table.actions(state, END).is_empty() {
        return Ok(None);
    }
    let EndBorrowClass::MaterializedCell(cell_id) = table.end_borrow_class(state) else {
        return Ok(None);
    };
    let Some(cell) = table.end_cell(cell_id) else {
        return Ok(None);
    };
    let floor = machine.floor_of(head);
    let mut cur = Some(head.stack);
    let mut remaining = cell.arity;
    while remaining > 0 {
        work.require(pos as usize, 1)?;
        let Some(id) = cur else {
            return Ok(None);
        };
        if floor.is_some_and(|f| id == f) {
            return Ok(None);
        }
        let entry = machine.arena.stack(id);
        if entry.value.flags & FLAG_EXTRA == 0 {
            remaining -= 1;
        }
        cur = entry.parent;
    }
    let Some(caller_id) = cur else {
        return Ok(None);
    };
    let caller_node = machine.arena.stack(caller_id).value;
    if cell.requires_goto_match() && table.goto(caller_node.state, cell.lhs).is_none() {
        return Ok(None);
    }
    let action = Action::Reduce {
        production: cell.prod_id,
        child_count: cell.arity,
    };
    let self_nested = cell.forbid_self_nested()
        && has_self_nested_call_enclosure(machine, head, caller_id, floor, cell, pos, work)?;
    Ok(Some((action, self_nested)))
}

/// Public-state + `EndBorrowClass::MaterializedCell` gate shared by v11 END-borrow resolution
/// and pre-reduce soundness checks.
pub(super) fn materialized_end_cell_for(
    language: &Language,
    state: StateId,
    public: PublicState,
) -> Option<MaterializedEndCell> {
    if public == PublicState::ERROR
        || public == PublicState::INVALID
        || language.public_states.transition(public, END) != PublicState::ERROR
    {
        return None;
    }
    let EndBorrowClass::MaterializedCell(cell_id) = language.table.end_borrow_class(state) else {
        return None;
    };
    language.table.end_cell(cell_id)
}

/// Whether `ShadowMode::EndCell` forces the legacy `caller_end_reduction` path.
pub(super) fn legacy_shadow_active() -> bool {
    #[cfg(feature = "shadow_audit")]
    {
        super::super::shadow::legacy_end_cell_active()
    }
    #[cfg(not(feature = "shadow_audit"))]
    {
        false
    }
}

/// `EndBorrowClass` + deduplicated `MaterializedEndCell` metadata (v11 tables).
/// Falls back cleanly to legacy `caller_end_reduction` on `v6..=v10` tables or when
/// `ShadowMode::EndCell` evaluates legacy parity.
pub(in crate::parse::recovery) fn resolve_materialized_end_cell(
    machine: &mut Machine<'_>,
    state: StateId,
    public: PublicState,
    head: Head,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Action>, Refusal> {
    let language = machine.language();
    let table = &language.table;
    if !table.actions(state, END).is_empty() {
        return Ok(None);
    }
    if legacy_shadow_active() || !table.has_v11_end_policy() {
        return caller_end_reduction(machine, state, public, pos, work);
    }
    if materialized_end_cell_for(language, state, public).is_none() {
        return Ok(None);
    }
    match resolve_candidate_end_cell(machine, state, head, pos, work)? {
        Some((action, false)) => Ok(Some(action)),
        _ => Ok(None),
    }
}

pub(super) fn has_self_nested_caller_chain(
    machine: &mut Machine<'_>,
    mut head: Head,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let table = &machine.language().table;
    if !table.has_v11_end_policy() || legacy_shadow_active() {
        return Ok(false);
    }
    for _ in 0..8 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(head.stack).value.state;
        let Some((action, self_nested)) = resolve_candidate_end_cell(machine, st, head, pos, work)?
        else {
            return Ok(false);
        };
        if self_nested {
            return Ok(true);
        }
        let Some(next) = machine.apply_potential_reduce(head, action)? else {
            return Ok(false);
        };
        head = next;
    }
    Ok(false)
}

fn has_self_nested_call_enclosure(
    machine: &mut Machine<'_>,
    head: Head,
    caller_id: StackId,
    floor: Option<StackId>,
    cell: MaterializedEndCell,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    const MAX_ENCLOSURE_WALK: usize = 64;
    let action = Action::Reduce {
        production: cell.prod_id,
        child_count: cell.arity,
    };
    let Some(first_rhs) = machine
        .language()
        .productions
        .get(cell.prod_id as usize)
        .and_then(|prod| prod.rhs.first().copied())
    else {
        return Ok(false);
    };
    if machine.is_paired_opener(first_rhs) {
        return Ok(false);
    }
    let first_public = machine.language().public_symbol(first_rhs);
    let mut cur = Some(caller_id);
    let mut steps = 0usize;
    let mut found_ancestor = false;
    while let Some(child_id) = cur
        && steps < MAX_ENCLOSURE_WALK
    {
        work.require(pos as usize, 1)?;
        if floor.is_some_and(|f| child_id == f) {
            break;
        }
        let child_entry = machine.arena.stack(child_id);
        let child = child_entry.value;
        let Some(anc_id) = child_entry.parent else {
            break;
        };
        if steps >= 2
            && child.flags & FLAG_EXTRA == 0
            && machine.language().public_symbol(child.symbol) == first_public
        {
            let anc = machine.arena.stack(anc_id).value;
            if machine.language().table.goto(anc.state, cell.lhs).is_some() {
                found_ancestor = true;
                break;
            }
        }
        cur = Some(anc_id);
        steps += 1;
    }
    if !found_ancestor {
        return Ok(false);
    }
    let Some(reduced) = machine.apply_potential_reduce(head, action)? else {
        return Ok(false);
    };
    Ok(!stack_accepts_end(machine, reduced, work)?)
}

pub(super) fn enclosing_unmatched_closer(
    machine: &Machine<'_>,
    start: Option<StackId>,
    match_closers: bool,
    require_non_empty: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<SymbolId>, Refusal> {
    let mut unmatched = Vec::new();
    let mut scan = start;
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.parent.is_none() {
            break;
        }
        let v = n.value;
        if v.flags & FLAG_EXTRA == 0 && (!require_non_empty || v.span.0 < v.span.1) {
            if let Some(mate) = machine.paired_closer(v.symbol) {
                if !match_closers {
                    return Ok(Some(mate));
                }
                match unmatched.pop() {
                    None => return Ok(Some(mate)),
                    Some(c) if c == mate => {}
                    Some(_) => return Ok(None),
                }
            } else if match_closers && machine.is_closer_symbol(v.symbol) {
                unmatched.push(v.symbol);
            }
        }
        scan = n.parent;
    }
    Ok(None)
}

/// A two-terminal empty group `[open, closer]` can complete before its caller's still-open fence.
pub(super) fn empty_group_end(
    machine: &mut Machine<'_>,
    probe: Head,
    closer: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Action>, Refusal> {
    let close_node = machine.arena.stack(probe.stack);
    let close = close_node.value;
    let language = machine.language();
    if close.flags & FLAG_EXTRA != 0
        || close.symbol != closer
        || !close.contained_err
        || close.span != (pos, pos)
        || !language.table.actions(close.state, END).is_empty()
    {
        return Ok(None);
    }
    let Some(parent) = close_node.parent else {
        return Ok(None);
    };
    let Some((_open_id, open_parent, open)) = top_non_extra(machine, parent, pos, work)? else {
        return Ok(None);
    };
    if open_parent.is_none()
        || open.span.0 >= open.span.1
        || !machine.is_paired_opener(open.symbol)
        || machine.paired_closer(open.symbol) != Some(closer)
    {
        return Ok(None);
    }
    let Some(outer) = enclosing_unmatched_closer(machine, open_parent, true, false, pos, work)?
    else {
        return Ok(None);
    };
    let Some(
        primary @ Action::Reduce {
            production,
            child_count: 2,
        },
    ) = crate::parse::actions::action(language, close.state, outer)
    else {
        return Ok(None);
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return Ok(None);
    };
    if rule.rhs.as_ref() != [open.symbol, closer] || !language.grammar_is_visible(rule.lhs) {
        return Ok(None);
    }
    let mut terminator = false;
    let mut alternative = false;
    for (sym, row) in language.table.action_cells(close.state) {
        work.require(pos as usize, row.len() + 1)?;
        for &action in row {
            match action {
                Action::Shift { extra: false, .. } => {
                    terminator |= language.scanner.is_terminator(sym);
                }
                Action::Reduce {
                    production: alt_prod,
                    child_count: 2,
                } => {
                    if let Some(cand) = language.productions.get(alt_prod as usize) {
                        alternative |= cand.lhs != rule.lhs
                            && cand.rhs == rule.rhs
                            && cand.children == rule.children
                            && language.grammar_is_visible(cand.lhs);
                    }
                }
                _ => {}
            }
        }
    }
    if !terminator || !alternative {
        return Ok(None);
    }
    if reduce_to_group_close(machine, probe, outer, work)? {
        Ok(Some(primary))
    } else {
        Ok(None)
    }
}

/// Simulate shifting an inner terminator `terminal` on `initial` (after deterministic reductions
/// on `terminal`) and applying its first multi-child finishing reduction.
pub(super) fn after_inner_terminator(
    machine: &mut Machine<'_>,
    initial: Head,
    terminal: SymbolId,
    work: Work<'_>,
) -> Result<Option<InnerTerminatorResult>, Refusal> {
    let pos = initial.cursor.pos;
    let mut cur = initial;
    let mut pre_reduces = Vec::new();
    for _ in 0..32 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(cur.stack).value.state;
        match crate::parse::actions::action(machine.language(), st, terminal) {
            Some(act @ Action::Reduce { .. }) => {
                let Some(next) = machine.apply_potential_reduce(cur, act)? else {
                    return Ok(None);
                };
                pre_reduces.push(act);
                cur = next;
            }
            Some(Action::Shift {
                state: target,
                extra: false,
            }) => {
                let mut finishing = None;
                for (_, cell) in machine.language().table.action_cells(target) {
                    work.require(pos as usize, 1)?;
                    for &act in cell {
                        work.require(pos as usize, 1)?;
                        if matches!(
                            act,
                            Action::Reduce {
                                child_count: 2..,
                                ..
                            }
                        ) {
                            finishing = Some(act);
                            break;
                        }
                    }
                    if finishing.is_some() {
                        break;
                    }
                }
                let Some(fin @ Action::Reduce { production, .. }) = finishing else {
                    return Ok(None);
                };
                let observed_end =
                    top_non_extra(machine, cur.stack, pos, work)?.map_or(pos, |(_, _, v)| v.span.1);
                let parent_pub = machine.arena.stack(cur.stack).value.public;
                let pushed_pub = machine
                    .language()
                    .public_states
                    .transition(parent_pub, terminal);
                let pushed_stack = machine.arena.push_stack(
                    Some(cur.stack),
                    StackValue {
                        state: target,
                        public: pushed_pub,
                        symbol: terminal,
                        span: (pos, pos),
                        flags: crate::tree::FLAG_MISSING | crate::tree::FLAG_HAS_ERROR,
                        visible_weight: 1,
                        contained_err: true,
                        err_cost: 0,
                        is_error_node: false,
                        empty_end: Some(pos),
                    },
                )?;
                let shifted = Head {
                    stack: pushed_stack,
                    ..cur
                };
                let Some(rule) = machine.language().productions.get(production as usize) else {
                    return Ok(None);
                };
                let lhs = rule.lhs;
                let Action::Reduce { child_count, .. } = fin else {
                    return Ok(None);
                };
                let mut rhs = Vec::with_capacity(usize::from(child_count));
                let mut walk = Some(shifted.stack);
                while rhs.len() < usize::from(child_count) {
                    let Some(id) = walk else {
                        break;
                    };
                    work.require(pos as usize, 1)?;
                    let n = machine.arena.stack(id);
                    if n.value.flags & FLAG_EXTRA == 0 {
                        rhs.push(n.value.symbol);
                    }
                    walk = n.parent;
                }
                if rhs.len() == usize::from(child_count) {
                    rhs.reverse();
                } else {
                    rhs = rule.rhs.to_vec();
                }
                let Some(after) = machine.apply_potential_reduce(shifted, fin)? else {
                    return Ok(None);
                };
                return Ok(Some((after, lhs, rhs, observed_end, pre_reduces)));
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}
