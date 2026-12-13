//! Missing-token nomination, viability proving, EOF owner tracking, and
//! shallow-first return-target collection. Leaf module in `nominate/` (zero sibling deps).

use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, SymbolId, SymbolRole};
use crate::parse::deferred::version_law::MAX_VERSIONS;
use crate::parse::input::Input;
use crate::parse::recovery::eof::{
    EofMissingOutcome, EofReduceMode, completes_accepting_document, eof_missing_reaches_goal,
    leaf_body_closer, push_zero_width_head, resolve_materialized_end_cell, run_midstream_trial,
    stack_accepts_end, walk_hidden_units,
};
use crate::parse::recovery::facts::{MISSING, RECOVERY_COST, SUMMARY_DEPTH};
use crate::parse::recovery::frontier::PastTag;
use crate::parse::recovery::machine::{
    EofOwners, Head, HeadPhase, Machine, Observation, Operator, PreShiftInsert, RecoveryOutcome,
    ReturnTarget, StackId, StackValue, Step, try_insert_with_pre_shift,
};
use crate::parse::recovery::trace::{self, RecoveryEvent};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

pub(in crate::parse::recovery) struct MissingCandidate {
    pub head: Head,
    pub raw_inserted: Head,
    pub pre_stack: StackId,
    pub symbol: SymbolId,
    pub past_idx: usize,
    pub cost_delta: u32,
    pub nodes: u32,
    pub root_progress: Option<u32>,
    pub eof_owners: Option<EofOwners>,
    pub completed_past: Option<Head>,
}

struct ViableMissing {
    symbol: SymbolId,
    inserted: Head,
    scanner_changed: bool,
    first_eof_reduce: Option<Action>,
    reduce_mode: EofReduceMode,
    witnessed_look: Option<Observation>,
    completed_outer: Option<Head>,
    completed_past: Option<Head>,
}

enum MissingViability {
    Viable(Box<ViableMissing>),
    Skip,
    StopHead,
    Abort,
}

struct MissingHeadState {
    at_end: bool,
    denied_shared_end: bool,
    enclosing_closer: Option<SymbolId>,
    symbols: Vec<SymbolId>,
    sym_i: usize,
}

struct PreShiftSummary {
    pre_reduces: Vec<Action>,
    observed_reductions: usize,
}

pub(super) struct FinishMissingSpec {
    pub symbol: SymbolId,
    pub scanner_changed: bool,
    pub at_end: bool,
    pub first_eof_reduce: Option<Action>,
    pub reduce_mode: EofReduceMode,
    pub eof_owner_origin: Option<StackId>,
}

struct MissingSearchCtx<'a, 'm, 's, 'i, 'c> {
    machine: &'a mut Machine<'m>,
    input: &'a mut Input<'s, 'i, 'c>,
    work: Work<'a>,
    recent_missing: Option<SymbolId>,
    forced_symbol: Option<SymbolId>,
    stored: usize,
    aborted: &'a mut bool,
}

impl MissingSearchCtx<'_, '_, '_, '_, '_> {
    fn finish_eof_closer_candidate(
        &mut self,
        past: Head,
        past_idx: usize,
        symbol: SymbolId,
        mut probe: Head,
        eof_owner_origin: Option<StackId>,
    ) -> Result<MissingCandidate, Refusal> {
        probe.look = past.look;
        let (mut head, reductions, visible, first_was_unit, eof_owners) = finish_missing_head(
            self.machine,
            self.input,
            self.work,
            probe,
            FinishMissingSpec {
                symbol,
                scanner_changed: false,
                at_end: true,
                first_eof_reduce: None,
                reduce_mode: EofReduceMode::None,
                eof_owner_origin,
            },
        )?;
        head.look = None;
        let nodes = if first_was_unit {
            visible
        } else {
            reductions.saturating_add(1)
        };
        let cost_delta = RECOVERY_COST.saturating_add(MISSING);
        trace::emit(|| RecoveryEvent::MissingNominated {
            pos: past.cursor.pos,
            symbol,
            pre_reduces: 0,
            cost_delta,
            at_end: true,
        });
        Ok(MissingCandidate {
            head,
            raw_inserted: probe,
            pre_stack: past.stack,
            symbol,
            past_idx,
            cost_delta,
            nodes,
            root_progress: None,
            eof_owners,
            completed_past: None,
        })
    }

    fn try_empty_body_closer(
        &mut self,
        past: Head,
        past_idx: usize,
    ) -> Result<Option<MissingCandidate>, Refusal> {
        if past.in_extra() {
            return Ok(None);
        }
        let Some(failed) = past.look else {
            return Ok(None);
        };
        if failed.token.symbol != END
            || failed.after.pos != self.input.end_byte()
            || failed.after.snapshot != past.cursor.snapshot
            || past.cursor.pos >= failed.after.pos
        {
            return Ok(None);
        }
        let pos = past.cursor.pos;
        let top = self.machine.arena.stack(past.stack).value;
        if top.symbol == END
            || top.flags & FLAG_EXTRA != 0
            || top.contained_err
            || top.visible_weight != 0
            || top.span != (pos, pos)
        {
            return Ok(None);
        }
        let empty_closers: Vec<(SymbolId, StateId)> = self
            .machine
            .language()
            .table
            .action_cells(top.state)
            .filter_map(|(sym, cell)| match cell {
                [
                    Action::Shift {
                        state,
                        extra: false,
                    },
                ] if *state != top.state
                    && !self.machine.is_nonterminal_or_aux(sym)
                    && !self.machine.language().is_named(sym)
                    && self.machine.language().lexer.string_token_at(
                        sym,
                        pos as usize,
                        self.work,
                    ) =>
                {
                    Some((sym, *state))
                }
                _ => None,
            })
            .collect();
        self.work.require_checkpoint(pos as usize)?;
        for (sym, target_st) in empty_closers {
            self.work.require(pos as usize, 1)?;
            let spec_head = push_zero_width_head(
                self.machine,
                past,
                past.cursor,
                target_st,
                sym,
                1,
                Some(RECOVERY_COST.saturating_add(MISSING)),
                Some(pos),
            )?;
            if stack_accepts_end(self.machine, spec_head, self.work)?
                && let RecoveryOutcome::Continue(inserted) =
                    self.machine
                        .apply(self.input, past, Operator::InsertMissing(sym))?
            {
                let scanner_changed = inserted.cursor != past.cursor;
                let cand = self.finish_eof_closer_candidate(
                    past,
                    past_idx,
                    sym,
                    inserted,
                    (!scanner_changed).then_some(past.stack),
                )?;
                return Ok(Some(cand));
            }
        }
        Ok(None)
    }

    fn try_leaf_body_closer(
        &mut self,
        past: Head,
        past_idx: usize,
    ) -> Result<Option<MissingCandidate>, Refusal> {
        let Some(failed) = past.look else {
            return Ok(None);
        };
        let Some((closer, mut inserted)) =
            leaf_body_closer(self.machine, self.input, past, failed, self.work)?
        else {
            return Ok(None);
        };
        self.machine.mark_leaf_body_closer(&mut inserted)?;
        let cand =
            self.finish_eof_closer_candidate(past, past_idx, closer, inserted, Some(past.stack))?;
        Ok(Some(cand))
    }

    fn insertion_prefix_fits(&self, head: Head) -> Result<bool, Refusal> {
        let mut cursor = head.journal;
        let mut occupied = self.stored.saturating_add(1);
        let mut forked = false;
        let mut reductions = 0;
        while let Some(id) = cursor {
            self.work.require(head.cursor.pos as usize, 1)?;
            let entry = self.machine.arena.journal(id);
            let Step::Reduce { before, provisional: true, at, .. } = entry.step else { break };
            if at != head.cursor.pos {
                break;
            }
            reductions += 1;
            let state = self.machine.arena.stack(before).value.state;
            let choices = self.machine.potential_reductions(state)?.len();
            forked |= choices > 1;
            let retained = usize::from(self.machine.summary(state)?.has_shift);
            occupied = occupied.saturating_add(choices.saturating_sub(1) + retained);
            if reductions >= MAX_VERSIONS && forked && occupied >= MAX_VERSIONS {
                return Ok(false);
            }
            cursor = entry.parent;
        }
        Ok(true)
    }

    fn evaluate_viability(
        &mut self,
        past: Head,
        mut symbol: SymbolId,
        psi: PreShiftInsert,
        state: &mut MissingHeadState,
    ) -> Result<MissingViability, Refusal> {
        let mut inserted = psi.inserted;
        let mut scanner_changed = inserted.cursor != psi.pre_shift.cursor;
        if !state.at_end {
            let viable = if scanner_changed {
                (!is_midstream_quote_closer(self.machine, self.input, &psi, symbol)
                    || midstream_quote_closer_allowed(
                        self.machine,
                        self.input,
                        self.work,
                        past,
                        &psi,
                        symbol,
                    )?)
                    && passes_hidden_unit_gate(
                        self.machine,
                        self.input,
                        self.work,
                        past,
                        inserted,
                        symbol,
                    )?
            } else {
                passes_held_gate(self.machine, self.work, inserted)?
            };
            if !viable
                || !self.insertion_prefix_fits(past)?
                || !run_midstream_trial(
                    self.machine,
                    self.input,
                    self.work,
                    psi.pre_shift,
                    inserted,
                )?
            {
                return Ok(MissingViability::Skip);
            }
            return Ok(MissingViability::Viable(Box::new(ViableMissing {
                symbol,
                inserted,
                scanner_changed,
                first_eof_reduce: None,
                reduce_mode: EofReduceMode::None,
                witnessed_look: None,
                completed_outer: None,
                completed_past: None,
            })));
        }
        // Never replace a failed EOF with a hypothetical scanner token before admission
        // (`recover_insertion::Insertion::witness`). Keep the original `END` observation
        // for local EOF slot proofs even when `scanner_changed` is true.
        let mut first_eof_reduce = None;
        let mut reduce_mode = EofReduceMode::None;
        let mut witnessed_look = None;
        let mut completed_outer = None;
        let mut completed_past = None;
        match eof_missing_reaches_goal(
            self.machine,
            self.input,
            self.work,
            past,
            &psi,
            symbol,
            self.recent_missing,
            state.enclosing_closer.is_some(),
            self.stored,
            &mut state.denied_shared_end,
        )? {
            EofMissingOutcome::Accept(first_red, mode, switched, is_end_slot) => {
                first_eof_reduce = first_red;
                reduce_mode = mode;
                witnessed_look = switched;
                if is_end_slot {
                    completed_past = Some(psi.pre_shift);
                } else if psi.hidden_boundary.is_some() {
                    completed_past = psi.hidden_boundary;
                }
            }
            EofMissingOutcome::AcceptCompleted(outer_head) => {
                completed_outer = Some(outer_head);
                completed_past = Some(psi.pre_shift);
            }
            EofMissingOutcome::AcceptReplacement(closer_sym, closer_head, outer_head) => {
                symbol = closer_sym;
                inserted = closer_head;
                scanner_changed = closer_head.cursor != past.cursor;
                completed_outer = outer_head;
            }
            EofMissingOutcome::Reject => return Ok(MissingViability::Skip),
            EofMissingOutcome::StopHead => return Ok(MissingViability::StopHead),
            EofMissingOutcome::AbortSession => return Ok(MissingViability::Abort),
            EofMissingOutcome::RedirectCloser(req) => {
                state.enclosing_closer = Some(req);
                if !state.symbols[state.sym_i..].contains(&req) {
                    state.symbols.push(req);
                }
                return Ok(MissingViability::Skip);
            }
        }
        Ok(MissingViability::Viable(Box::new(ViableMissing {
            symbol,
            inserted,
            scanner_changed,
            first_eof_reduce,
            reduce_mode,
            witnessed_look,
            completed_outer,
            completed_past,
        })))
    }

    fn admit_candidate(
        &mut self,
        past: Head,
        past_idx: usize,
        at_end: bool,
        pre_shift: &PreShiftSummary,
        v: ViableMissing,
    ) -> Result<Option<MissingCandidate>, Refusal> {
        let (mut base_head, cost_delta) = match v.completed_outer {
            Some(outer_head) => (
                outer_head,
                RECOVERY_COST.saturating_add(MISSING).saturating_mul(2),
            ),
            None => (v.inserted, RECOVERY_COST.saturating_add(MISSING)),
        };
        let switched_non_end = v.witnessed_look.is_some();
        let (first_eof_reduce, reduce_mode) = if let Some(obs) = v.witnessed_look {
            base_head.look = Some(obs);
            (None, EofReduceMode::None)
        } else {
            (v.first_eof_reduce, v.reduce_mode)
        };
        let (mut head, reductions, post_visible, first_was_unit, eof_owners) = finish_missing_head(
            self.machine,
            self.input,
            self.work,
            base_head,
            FinishMissingSpec {
                symbol: v.symbol,
                scanner_changed: v.scanner_changed && !at_end && !switched_non_end,
                at_end: at_end && !switched_non_end,
                first_eof_reduce,
                reduce_mode,
                eof_owner_origin: (at_end
                    && !switched_non_end
                    && !v.scanner_changed
                    && !past.in_extra())
                .then_some(past.stack),
            },
        )?;
        let pre_visible: u32 = pre_shift.pre_reduces[pre_shift.observed_reductions..]
            .iter()
            .map(|&a| self.machine.visible_nodes_for(a))
            .fold(0u32, u32::saturating_add);
        let visible = post_visible.saturating_add(pre_visible);
        // Mid-stream and non-END EOF witness insertions survive only when the reduced head
        // can shift the observed lookahead non-extra (`recover_versions_entry.rs:1028-1040`).
        if ((!at_end && !v.scanner_changed) || switched_non_end)
            && !matches!(
                self.machine.resolved_action(self.input, head)?,
                Some(Action::Shift { extra: false, .. })
            )
        {
            return Ok(None);
        }
        // Always clear cached lookahead on the nominated `MISSING` frontier (`recover_versions_entry.rs:1051`)
        // so the next round re-observes in the reduced state's lexer/scanner mode (or retains
        // verified padded physical EOF via `retain_physical_end`).
        head.look = None;
        let nodes = if at_end && (first_was_unit || is_opener_value(self.machine, past.stack)) {
            visible
        } else {
            reductions.saturating_add(1)
        };
        let root_progress = (!at_end
            && !past.in_extra()
            && !v.scanner_changed
            && v.witnessed_look.is_none()
            && past.look.is_some_and(|l| l.token.end > l.token.start))
        .then_some(post_visible);
        trace::emit(|| RecoveryEvent::MissingNominated {
            pos: past.cursor.pos,
            symbol: v.symbol,
            pre_reduces: pre_shift.pre_reduces.len(),
            cost_delta,
            at_end,
        });
        Ok(Some(MissingCandidate {
            head,
            raw_inserted: base_head,
            pre_stack: past.stack,
            symbol: v.symbol,
            past_idx,
            cost_delta,
            nodes,
            root_progress,
            eof_owners,
            completed_past: v.completed_past,
        }))
    }

    fn run_pass(
        &mut self,
        candidates: &[(Head, usize)],
        at_end: bool,
    ) -> Result<Option<MissingCandidate>, Refusal> {
        for &(past, past_idx) in candidates {
            // Preferred EOF `empty_body_close` (`recover_versions_nomination.rs:1034-1110`) and
            // `leaf_body_closer` (`recover_versions_entry.rs:681-690`) ahead of table symbol order.
            if at_end && self.recent_missing.is_none() {
                if let Some(cand) = self.try_empty_body_closer(past, past_idx)? {
                    return Ok(Some(cand));
                }
                if let Some(cand) = self.try_leaf_body_closer(past, past_idx)? {
                    return Ok(Some(cand));
                }
            }
            let past_state = self.machine.arena.stack(past.stack).value.state;
            let mut state = MissingHeadState {
                at_end,
                denied_shared_end: false,
                enclosing_closer: None,
                symbols: eligible_missing_symbols(
                    self.machine,
                    past_state,
                    at_end,
                    self.forced_symbol,
                ),
                sym_i: 0,
            };
            while state.sym_i < state.symbols.len() {
                let symbol = state.symbols[state.sym_i];
                state.sym_i += 1;
                self.work.require(past.cursor.pos as usize, 1)?;
                if state
                    .enclosing_closer
                    .is_some_and(|closer| closer != symbol)
                {
                    continue;
                }
                let Some(psi) = try_insert_with_pre_shift(
                    self.machine,
                    self.input,
                    self.work,
                    past,
                    symbol,
                    at_end,
                )?
                else {
                    continue;
                };
                let pre_shift = PreShiftSummary {
                    pre_reduces: psi.pre_reduces.clone(),
                    observed_reductions: psi.observed_reductions,
                };
                let viable = match self.evaluate_viability(past, symbol, psi, &mut state)? {
                    MissingViability::Viable(v) => *v,
                    MissingViability::Skip => continue,
                    MissingViability::StopHead => break,
                    MissingViability::Abort => {
                        *self.aborted = true;
                        return Ok(None);
                    }
                };
                if let Some(cand) =
                    self.admit_candidate(past, past_idx, at_end, &pre_shift, viable)?
                {
                    return Ok(Some(cand));
                }
            }
        }
        Ok(None)
    }
}

/// Nominate at most ONE viable `InsertMissing` across candidate pasts in exact
/// table `SymbolId` order (matching oracle `recover_with_missing`), including terminals
/// reached after deterministic pre-shift reductions on `symbol`.
/// At EOF, scans only the paused root head(s) (`eof_roots`) because `try_insert_with_pre_shift`
/// already walks deterministic pre-shift reductions on each candidate symbol.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn nominate_missing(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    paused: Head,
    pasts: &[Head],
    eof_roots: &[(Head, usize)],
    recent_missing: Option<SymbolId>,
    stored: usize,
    aborted: &mut bool,
) -> Result<Option<MissingCandidate>, Refusal> {
    let Some(look) = paused.look else {
        return Ok(None);
    };
    let at_end = look.at_end();
    // An empty document cannot justify an insertion at EOF or unrecognized run.
    let has_content = has_observed_content(machine, paused.stack, work, paused.cursor.pos)?;
    if !has_content && (at_end || look.token.symbol == ERROR) {
        return Ok(None);
    }

    let mut ctx = MissingSearchCtx {
        machine,
        input,
        work,
        recent_missing,
        forced_symbol: None,
        stored,
        aborted,
    };
    if at_end {
        ctx.run_pass(eof_roots, true)
    } else {
        let indexed: Vec<(Head, usize)> = pasts
            .iter()
            .copied()
            .enumerate()
            .map(|(i, h)| (h, i))
            .collect();
        ctx.run_pass(&indexed, false)
    }
}

pub(super) fn nominate_missing_for_symbol(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    pasts: &[Head],
    symbol: SymbolId,
) -> Result<Option<MissingCandidate>, Refusal> {
    let indexed: Vec<(Head, usize)> = pasts
        .iter()
        .copied()
        .enumerate()
        .map(|(i, h)| (h, i))
        .collect();
    let mut aborted = false;
    MissingSearchCtx {
        machine,
        input,
        work,
        recent_missing: None,
        forced_symbol: Some(symbol),
        stored: 1,
        aborted: &mut aborted,
    }
    .run_pass(&indexed, false)
}

fn eligible_missing_symbols(
    machine: &Machine<'_>,
    past_state: StateId,
    at_end: bool,
    forced_symbol: Option<SymbolId>,
) -> Vec<SymbolId> {
    machine
        .language()
        .table
        .action_cells(past_state)
        .filter_map(|(sym, actions)| {
            if sym == END || sym == ERROR || forced_symbol.is_some_and(|wanted| wanted != sym) {
                return None;
            }
            let eligible = actions.iter().any(|a| {
                matches!(
                    a,
                    Action::Shift { state: t, extra: false } if *t != past_state
                ) || matches!(a, Action::Deferred { .. })
                    || (at_end && matches!(a, Action::Reduce { .. }))
            });
            eligible.then_some(sym)
        })
        .collect()
}

fn passes_hidden_unit_gate(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    past: Head,
    inserted: Head,
    symbol: SymbolId,
) -> Result<bool, Refusal> {
    let Some(failed_sym) = past.look.map(|l| l.token.symbol) else {
        return Ok(true);
    };
    let Some((uprobe, walked)) = walk_hidden_units(machine, inserted, 8, work)? else {
        return Ok(false);
    };
    if !walked {
        return Ok(true);
    }
    let owner = machine.arena.stack(uprobe.stack).value.state;
    let is_ext = machine
        .language()
        .symbol(symbol)
        .is_some_and(|s| s.role == SymbolRole::External);
    let check_sym = if is_ext
        && crate::parse::actions::action(machine.language(), owner, failed_sym).is_none()
    {
        let p = input.recovery_token(owner, uprobe.cursor);
        work.require_checkpoint(uprobe.cursor.pos as usize)?;
        p.map(|tok| tok.token.symbol)
    } else {
        Some(failed_sym)
    };
    Ok(check_sym.is_some_and(|act_sym| {
        matches!(
            crate::parse::actions::action(machine.language(), owner, act_sym),
            Some(Action::Reduce { .. })
        )
    }))
}

fn is_opener_value(machine: &Machine<'_>, stack: StackId) -> bool {
    let top_node = machine.arena.stack(stack);
    let v = top_node.value;
    v.flags & FLAG_EXTRA == 0
        && !v.contained_err
        && !machine.is_closer_symbol(v.symbol)
        && top_node.parent.is_some_and(|pid| {
            let o = machine.arena.stack(pid).value;
            o.flags & FLAG_EXTRA == 0 && machine.is_paired_opener(o.symbol)
        })
}

struct EofOwnerTracker {
    origin: Option<StackId>,
    eligible: bool,
    collecting: bool,
    accepts: Option<StateId>,
    heads: Vec<(usize, StackValue)>,
}

impl EofOwnerTracker {
    fn new(origin: Option<StackId>) -> Self {
        let eligible = origin.is_some();
        Self {
            origin,
            eligible,
            collecting: eligible,
            accepts: None,
            heads: Vec::new(),
        }
    }

    fn shares_prefix(&self, machine: &Machine<'_>, rp: StackId) -> bool {
        let mut cur = self.origin;
        while let Some(id) = cur {
            if id == rp {
                return true;
            }
            cur = machine.arena.stack(id).parent;
        }
        false
    }

    fn observe(
        &mut self,
        machine: &Machine<'_>,
        top: &StackValue,
        action: Action,
        reduced_stack: StackId,
        completes_root: bool,
    ) {
        if !self.eligible {
            return;
        }
        if machine.language().table.actions(top.state, END) != [action] {
            self.eligible = false;
            return;
        }
        let red_node = machine.arena.stack(reduced_stack);
        let red_val = red_node.value;
        if completes_root {
            self.accepts = Some(red_val.state);
            return;
        }
        if !self.collecting {
            return;
        }
        let red_depth = red_node.depth_non_extra;
        if let Some(&(first_depth, first_val)) = self.heads.first() {
            if first_depth != red_depth
                || first_val.span != red_val.span
                || red_val.flags & FLAG_EXTRA != 0
                || !crate::parse::actions::transparent_unit(machine.language(), action)
            {
                self.collecting = false;
            } else {
                self.heads.push((red_depth, red_val));
            }
        } else if matches!(
            action,
            Action::Reduce {
                child_count: 2..,
                ..
            }
        ) {
            let joins_list = top.symbol == red_val.symbol
                && top.span.0 > red_val.span.0
                && machine
                    .language()
                    .symbol(top.symbol)
                    .is_some_and(|s| s.role == SymbolRole::Auxiliary);
            if !joins_list && !machine.language().grammar_is_visible(red_val.symbol) {
                return;
            }
            let shares_prefix = red_node
                .parent
                .is_some_and(|rp| self.shares_prefix(machine, rp));
            if red_val.flags & FLAG_EXTRA != 0 || red_val.span.0 >= red_val.span.1 || !shares_prefix
            {
                self.collecting = false;
            } else {
                self.heads.push((red_depth, red_val));
            }
        }
    }

    fn finish(self) -> Option<EofOwners> {
        self.accepts
            .filter(|_| self.eligible && !self.heads.is_empty())
            .map(|accepts| EofOwners {
                accepts,
                heads: self.heads,
            })
    }
}

struct EofReduceCursor {
    at_end: bool,
    first_eof_reduce: Option<Action>,
    reduce_mode: EofReduceMode,
}

fn next_missing_reduction(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    head: Head,
    top_val: StackValue,
    cursor: &mut EofReduceCursor,
) -> Result<Option<Action>, Refusal> {
    match machine.resolved_action(input, head)? {
        Some(a @ Action::Reduce { .. }) => {
            cursor.first_eof_reduce = None;
            Ok(Some(a))
        }
        None if cursor.at_end => {
            if let Some(a) = cursor.first_eof_reduce.take() {
                return Ok(Some(a));
            }
            match cursor.reduce_mode {
                EofReduceMode::Shared => {
                    let sole = crate::parse::actions::only_reduction(
                        machine.language(),
                        top_val.state,
                        head.cursor.pos,
                        work.control(),
                        Phase::Recover,
                        |a, b| crate::parse::actions::same_node(machine.language(), a, b),
                    );
                    work.require_checkpoint(head.cursor.pos as usize)?;
                    Ok(sole)
                }
                EofReduceMode::Caller => resolve_materialized_end_cell(
                    machine,
                    top_val.state,
                    top_val.public,
                    head,
                    head.cursor.pos,
                    work,
                ),
                EofReduceMode::None => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

/// Apply post-insertion deterministic reductions (stopping before root completion or shift),
/// and optionally record `EofOwners` (`recover_versions_nomination.rs:425-488`) for EOF
/// missing insertions that complete an enclosing visible handle through to `Accept`.
pub(super) fn finish_missing_head(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    inserted: Head,
    spec: FinishMissingSpec,
) -> Result<(Head, u32, u32, bool, Option<EofOwners>), Refusal> {
    let mut head = inserted;
    head.phase = HeadPhase::Normal;
    let mut reductions = 0u32;
    let mut visible = u32::from(machine.is_visible_symbol(spec.symbol));
    let mut first_was_unit = false;
    if spec.at_end && machine.is_word_symbol(spec.symbol) {
        let mut journal = inserted.journal;
        while let Some(id) = journal {
            let entry = machine.arena.journal(id);
            let Step::Reduce {
                action,
                provisional: true,
                ..
            } = entry.step
            else {
                break;
            };
            work.require(inserted.cursor.pos as usize, 1)?;
            first_was_unit = matches!(action, Action::Reduce { child_count: 1, .. });
            reductions = reductions.saturating_add(1);
            visible = visible.saturating_add(machine.visible_nodes_for(action));
            journal = entry.parent;
        }
    }
    let mut tracker = EofOwnerTracker::new(spec.eof_owner_origin);
    if spec.scanner_changed {
        head.look = None;
    } else {
        let prev_contested = machine.is_contested();
        machine.set_contested(true);
        let mut reduce_cursor = EofReduceCursor {
            at_end: spec.at_end,
            first_eof_reduce: spec.first_eof_reduce,
            reduce_mode: spec.reduce_mode,
        };
        for _ in 0..192 {
            let top_val = machine.arena.stack(head.stack).value;
            let Some(action) =
                next_missing_reduction(machine, input, work, head, top_val, &mut reduce_cursor)?
            else {
                break;
            };
            let next = match machine.apply(input, head, Operator::Reduce(action))? {
                RecoveryOutcome::Continue(reduced) => Some(reduced),
                _ if spec.at_end => machine.apply_potential_reduce(head, action)?,
                _ => None,
            };
            let Some(reduced) = next else {
                break;
            };
            let completes_root = completes_accepting_document(machine, reduced.stack)?;
            tracker.observe(machine, &top_val, action, reduced.stack, completes_root);
            if completes_root {
                break;
            }
            if reductions == 0 {
                first_was_unit = matches!(action, Action::Reduce { child_count: 1, .. });
            }
            reductions = reductions.saturating_add(1);
            visible = visible.saturating_add(machine.visible_nodes_for(action));
            head = reduced;
        }
        machine.set_contested(prev_contested);
    }
    Ok((head, reductions, visible, first_was_unit, tracker.finish()))
}

fn has_observed_content(
    machine: &Machine<'_>,
    stack: StackId,
    work: Work<'_>,
    pos: u32,
) -> Result<bool, Refusal> {
    let mut cursor = Some(stack);
    while let Some(id) = cursor {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        let Some(parent) = node.parent else {
            break;
        };
        let v = node.value;
        if v.flags & FLAG_EXTRA == 0 && v.visible_weight > 0 && v.span.1 > v.span.0 {
            return Ok(true);
        }
        cursor = Some(parent);
    }
    Ok(false)
}

fn is_clean_root_caller(
    machine: &Machine<'_>,
    caller: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut check = Some(caller);
    while let Some(cid) = check {
        work.require(pos as usize, 1)?;
        let cn = machine.arena.stack(cid);
        if cn.parent.is_some() && cn.value.is_error_node && cn.value.err_cost > 0 {
            return Ok(false);
        }
        check = cn.parent;
    }
    Ok(true)
}

struct ReturnTargetCollector<'a, 'm> {
    machine: &'a Machine<'m>,
    targets: Vec<ReturnTarget>,
    work: Work<'a>,
    pos: u32,
    allow_depth_zero: bool,
}

impl ReturnTargetCollector<'_, '_> {
    fn push_past(
        &mut self,
        past: Head,
        past_idx: usize,
        floor_depth: usize,
    ) -> Result<(), Refusal> {
        let top_node = self.machine.arena.stack(past.stack);
        let top_depth = top_node.depth_non_extra;
        if self.allow_depth_zero {
            self.targets.push(ReturnTarget {
                depth: 0,
                past_idx,
                caller: past.stack,
                state: top_node.value.state,
                end_pos: top_node.value.span.1,
                is_empty_root: top_node.parent.is_none(),
            });
        }
        if past_idx > 0 && completes_accepting_document(self.machine, past.stack)? {
            return Ok(());
        }
        let mut cursor = top_node.parent;
        while let Some(caller) = cursor {
            self.work.require(self.pos as usize, 1)?;
            let node = self.machine.arena.stack(caller);
            let depth = top_depth.saturating_sub(node.depth_non_extra);
            let is_root = if node.depth_non_extra == 1 {
                is_clean_root_caller(self.machine, caller, self.pos, self.work)?
            } else {
                false
            };
            if depth >= SUMMARY_DEPTH || node.depth_non_extra < floor_depth {
                break;
            }
            if depth > 0 {
                self.targets.push(ReturnTarget {
                    depth,
                    past_idx,
                    caller,
                    state: node.value.state,
                    end_pos: node.value.span.1,
                    is_empty_root: is_root,
                });
            }
            cursor = node.parent;
        }
        Ok(())
    }
}

fn dedup_return_targets(
    machine: &Machine<'_>,
    mut targets: Vec<ReturnTarget>,
    past_tags: &[PastTag],
    default_owner: usize,
    separate_owners: bool,
    public_leaf: Option<(usize, usize)>,
) -> Vec<ReturnTarget> {
    let owner = |t: &ReturnTarget| {
        if separate_owners {
            past_tags
                .get(t.past_idx)
                .map_or(default_owner, |tag| tag.owner)
        } else {
            0
        }
    };
    let mut begin = 0;
    let mut kept = 0;
    for index in 0..targets.len() {
        let target = targets[index];
        if kept > begin && targets[begin].depth != target.depth {
            begin = kept;
        }
        let prior = targets[begin..kept]
            .iter_mut()
            .find(|seen| seen.state == target.state && owner(seen) == owner(&target));
        if let Some(seen) = prior {
            if seen.past_idx == 0
                && public_leaf.is_some_and(|(depth, past)| {
                    target.past_idx == past
                        && machine.arena.stack(target.caller).depth_non_extra < depth
                })
            {
                *seen = target;
            }
        } else {
            targets[kept] = target;
            kept += 1;
        }
    }
    targets.truncate(kept);
    targets
}

/// Build shallow-first non-extra return summary across all pasts of an error frontier
/// strictly within the oracle `SUMMARY_DEPTH` (`0..16`) window.
/// When `separate_owners` is active (deferred multi-owner sessions), deduplicates by
/// `(state, owner)` so competing owners sharing an ancestor state are both preserved.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn collect_return_targets(
    machine: &Machine<'_>,
    pasts: &[Head],
    observed_head: Option<Head>,
    past_tags: &[PastTag],
    default_owner: usize,
    separate_owners: bool,
    allow_depth_zero: bool,
    _at_end: bool,
    public_leaf: Option<(usize, usize)>,
    work: Work<'_>,
    pos: u32,
) -> Result<Vec<ReturnTarget>, Refusal> {
    let mut collector = ReturnTargetCollector {
        machine,
        targets: Vec::new(),
        work,
        pos,
        allow_depth_zero,
    };
    if allow_depth_zero
        && let Some(obs) = observed_head
        && !pasts.iter().any(|p| p.stack == obs.stack)
    {
        let top_node = machine.arena.stack(obs.stack);
        collector.targets.push(ReturnTarget {
            depth: 0,
            past_idx: pasts.len(),
            caller: obs.stack,
            state: top_node.value.state,
            end_pos: top_node.value.span.1,
            is_empty_root: top_node.parent.is_none(),
        });
    }
    for (past_idx, &past) in pasts.iter().enumerate() {
        let floor_depth = past_tags.get(past_idx).map_or(0, |t| t.floor_depth);
        collector.push_past(past, past_idx, floor_depth)?;
    }
    collector.targets.sort_by_key(|t| (t.depth, t.past_idx));
    Ok(dedup_return_targets(
        machine,
        collector.targets,
        past_tags,
        default_owner,
        separate_owners,
        public_leaf,
    ))
}

fn deferred_reduces_to_shift(
    machine: &mut Machine<'_>,
    probe: Head,
    state: StateId,
    require_non_empty: bool,
) -> Result<bool, Refusal> {
    let Some(alts) = machine.deferred_actions(state, probe.look, probe.cursor.pos)? else {
        return Ok(false);
    };
    let alts: Vec<Action> = alts.to_vec();
    for alt in alts {
        let Action::Reduce { child_count, .. } = alt else {
            continue;
        };
        if require_non_empty && child_count == 0 {
            continue;
        }
        let Some(next) = machine.apply_potential_reduce(probe, alt)? else {
            continue;
        };
        let next_st = machine.arena.stack(next.stack).value.state;
        if matches!(
            machine.actions(next_st, next.look),
            [Action::Shift { extra: false, .. }]
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn passes_hidden_unit_owner(
    machine: &mut Machine<'_>,
    probe: Head,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some((owner_probe, walked_unit)) = walk_hidden_units(machine, probe, 32, work)? else {
        return Ok(false);
    };
    if !walked_unit {
        return Ok(true);
    }
    let owner = machine.arena.stack(owner_probe.stack).value;
    let cell = machine.actions(owner.state, owner_probe.look);
    if matches!(cell, [Action::Reduce { .. }]) {
        return Ok(true);
    }
    let (
        Some(look),
        [
            Action::Shift {
                state: target,
                extra: false,
            },
        ],
    ) = (probe.look, cell)
    else {
        return Ok(false);
    };
    let frame = machine.arena.stack(probe.stack);
    let Some(caller) = frame.parent else {
        return Ok(false);
    };
    let before = machine.arena.stack(caller).value;
    let inserted = frame.value;
    if look.token.start >= look.token.end || !machine.actions(before.state, probe.look).is_empty() {
        return Ok(false);
    }
    let [
        Action::Reduce {
            production,
            child_count: 1,
        },
    ] = machine.actions(inserted.state, probe.look)
    else {
        return Ok(false);
    };
    let lang = machine.language();
    let unit = &lang.productions[*production as usize];
    let public = &lang.public_states;
    let next = public.transition(owner.public, look.token.symbol);
    Ok(unit.lhs == owner.symbol
        && unit.rhs.as_ref() == [inserted.symbol]
        && unit.dynamic_precedence == 0
        && lang
            .symbol(owner.symbol)
            .is_some_and(|s| s.role == SymbolRole::Auxiliary)
        && public.origin(before.state) == before.public
        && public.transition(before.public, look.token.symbol) == PublicState::INVALID
        && public.origin(inserted.state) == inserted.public
        && public.origin(owner.state) == owner.public
        && public.transition(inserted.public, look.token.symbol) == PublicState::ERROR
        && !matches!(next, PublicState::ERROR | PublicState::INVALID)
        && public.origin(*target) == next)
}

fn passes_held_gate(
    machine: &mut Machine<'_>,
    work: Work<'_>,
    probe: Head,
) -> Result<bool, Refusal> {
    let target_st = machine.arena.stack(probe.stack).value.state;
    let observed_ok = match machine.actions(target_st, probe.look) {
        [Action::Reduce { .. }] => true,
        [Action::Deferred { .. }] => deferred_reduces_to_shift(machine, probe, target_st, false)?,
        _ => false,
    };
    Ok(observed_ok && passes_hidden_unit_owner(machine, probe, work)?)
}

fn is_midstream_quote_closer(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    psi: &PreShiftInsert,
    symbol: SymbolId,
) -> bool {
    if machine.is_quote_terminal(symbol) {
        return true;
    }
    let scanner = &machine.language().scanner;
    !machine.is_layout_boundary(symbol)
        && !scanner.closes_scanner_frame(symbol)
        && !scanner.quote_bytes().is_empty()
        && scanner.literal_bytes().all(|(_, lit)| lit != symbol)
        && input.quote_in_progress(psi.pre_shift.cursor)
        && (!input.quote_in_progress(psi.inserted.cursor)
            || input.closes_scanner_scope(psi.pre_shift.cursor, psi.inserted.cursor))
}

fn midstream_quote_closer_allowed(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    work: Work<'_>,
    past: Head,
    psi: &PreShiftInsert,
    symbol: SymbolId,
) -> Result<bool, Refusal> {
    work.require_checkpoint(psi.pre_shift.cursor.pos as usize)?;
    let Some(look) = past.look else {
        return Ok(false);
    };
    let tok = look.token;
    if tok.end <= tok.start {
        return Ok(false);
    }
    let sym = tok.symbol;
    let is_unnamed_visible_punct = sym != symbol
        && machine
            .language()
            .symbol(sym)
            .is_some_and(|info| info.role == SymbolRole::Terminal && info.visible && !info.named)
        && !machine.is_word_symbol(sym)
        && !machine.is_layout_boundary(sym);
    if !is_unnamed_visible_punct {
        return Ok(false);
    }
    if input.shifted_line_break(psi.pre_shift.cursor.pos, tok.start) {
        return Ok(false);
    }
    let quote_bytes = machine.language().scanner.quote_bytes();
    if let Some(src) = input.raw_source()
        && let Some(bytes) = src.get(tok.start as usize..tok.end as usize)
    {
        work.require(tok.end as usize, bytes.len())?;
        if bytes
            .iter()
            .any(|b| b.is_ascii_alphanumeric() || *b == b'_' || quote_bytes.contains(b))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(all(test, feature = "compiler"))]
mod tests {
    use crate::Language;
    use crate::control::{Invocation, Refusal, RefusalKind};
    use crate::dump::dump2;
    use crate::parse::{parse, parse_with_control};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    // 13-token synthetic grammar: word/literal/delimiter/layout/interpolated-quote.
    const QUOTED_AND_LAYOUT_GRAMMAR: &str = r#"{
        "name": "scoped_midstream_quote_closer",
        "word": "id",
        "externals": [
            {"type": "SYMBOL", "name": "_rise"},
            {"type": "SYMBOL", "name": "_fall"},
            {"type": "SYMBOL", "name": "q_open"},
            {"type": "SYMBOL", "name": "q_close"},
            {"type": "STRING", "value": "}"}
        ],
        "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
        "rules": {
            "doc": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "stmt"}},
            "stmt": {
                "type": "CHOICE",
                "members": [
                    {"type": "SYMBOL", "name": "block_stmt"},
                    {"type": "SYMBOL", "name": "bind_stmt"}
                ]
            },
            "block_stmt": {
                "type": "SEQ",
                "members": [
                    {"type": "STRING", "value": "k"},
                    {"type": "STRING", "value": ":"},
                    {"type": "SYMBOL", "name": "_rise"},
                    {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "stmt"}},
                    {"type": "SYMBOL", "name": "_fall"}
                ]
            },
            "bind_stmt": {
                "type": "SEQ",
                "members": [
                    {"type": "STRING", "value": "v"},
                    {"type": "SYMBOL", "name": "id"},
                    {"type": "STRING", "value": "="},
                    {"type": "SYMBOL", "name": "val"}
                ]
            },
            "val": {
                "type": "CHOICE",
                "members": [
                    {"type": "SYMBOL", "name": "qstr"},
                    {"type": "SYMBOL", "name": "box_val"},
                    {"type": "SYMBOL", "name": "pair_val"},
                    {"type": "SYMBOL", "name": "id"}
                ]
            },
            "box_val": {
                "type": "SEQ",
                "members": [
                    {"type": "STRING", "value": "["},
                    {"type": "SYMBOL", "name": "val"},
                    {"type": "STRING", "value": "]"}
                ]
            },
            "pair_val": {
                "type": "SEQ",
                "members": [
                    {"type": "SYMBOL", "name": "qstr"},
                    {"type": "STRING", "value": ":"},
                    {"type": "SYMBOL", "name": "val"}
                ]
            },
            "qstr": {
                "type": "SEQ",
                "members": [
                    {"type": "SYMBOL", "name": "q_open"},
                    {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "splice"}},
                    {"type": "SYMBOL", "name": "q_close"}
                ]
            },
            "splice": {
                "type": "SEQ",
                "members": [
                    {"type": "STRING", "value": "{"},
                    {"type": "SYMBOL", "name": "val"},
                    {"type": "STRING", "value": "}"}
                ]
            },
            "id": {"type": "PATTERN", "value": "[a-z]+"}
        }
    }"#;

    const QUOTED_AND_LAYOUT_SCANNER: &str = r#"{
        "version": 1,
        "selection": "first",
        "tab": 8,
        "quotes": {
            "prefixes": ["", "i"],
            "interpolate": "i",
            "quotes": "\"",
            "triple": "\"",
            "escape": "\\",
            "braces": "{}"
        },
        "tokens": [
            {"external": "_rise", "primitive": "layout", "action": "indent", "recovery": true},
            {"external": "_fall", "primitive": "layout", "action": "dedent", "recovery": true},
            {"external": "_fall", "primitive": "layout", "action": "dedent", "context": {"unconditional": true}, "skip": "space", "peek": true, "guard": {"not_valid": ["}"]}},
            {"external": "q_open", "primitive": "quoted", "phase": "open", "skip": "space", "recovery": true},
            {"external": "q_close", "primitive": "quoted", "phase": "close"},
            {"external": "}", "primitive": "never"}
        ]
    }"#;

    fn has_midstream_q_close(dump: &str, len: usize) -> bool {
        dump.lines().any(|line| {
            let mut cols = line.split('\t');
            let kind = cols.nth(1);
            let start = cols.next().and_then(|s| s.parse::<usize>().ok());
            kind == Some("q_close") && start.is_some_and(|pos| pos < len)
        })
    }

    #[test]
    fn midstream_quote_closer_allows_same_line_punct_and_rejects_word_line_and_layout() -> TestResult
    {
        let compiled = crate::compile_grammar_json(
            QUOTED_AND_LAYOUT_GRAMMAR,
            Some(QUOTED_AND_LAYOUT_SCANNER),
        )?;
        let bytes = compiled.to_bytes();
        let loaded = Language::from_bytes(&bytes)?;

        // Positive midstream controls: missing q_close before same-line delimiter punctuation
        // (including nested quote stack inside an interpolating triple quote).
        let pos_bracket = b"v a = [@\"]\n";
        let pos_colon = b"v a = \":b\n";
        let pos_nested_bracket = b"v a = i\"\"\"{[@\"]}\"\"\"\n";
        // Negative controls: reject spurious midstream q_close before newlines, words, or nested unclosed quotes.
        let neg_newline_word = b"v a = \"\nv b = c\nv d = e\n";
        let neg_nested_newline = b"v a = i\"\"\"{[@\"\"\"\nv b = c\n";
        let neg_nested_layout = b"k:\n  v a = i\"\"\"{[@\"\"\"\nv b = c\n";
        let eof_quote = b"v a = b\nv c = d\nv e = \"";
        let mid_dedent = b"k:\n  v a = b\n  v c = d\nv e = f\n";

        for src in [
            pos_bracket.as_slice(),
            pos_colon.as_slice(),
            pos_nested_bracket.as_slice(),
            neg_newline_word.as_slice(),
            neg_nested_newline.as_slice(),
            neg_nested_layout.as_slice(),
            eof_quote.as_slice(),
            mid_dedent.as_slice(),
        ] {
            assert_eq!(dump2(&parse(&compiled, src)), dump2(&parse(&loaded, src)));
        }

        let bracket_tree = parse(&loaded, pos_bracket);
        let bracket_dump = dump2(&bracket_tree);
        assert!(
            bracket_dump.contains("\tq_close\t") && bracket_dump.contains("\tbox_val\t"),
            "same-line closer delimiter must still admit midstream quote closer:\n{bracket_dump}"
        );

        let colon_tree = parse(&loaded, pos_colon);
        let colon_dump = dump2(&colon_tree);
        assert!(
            colon_dump.contains("\tq_close\t") && colon_dump.contains("\tpair_val\t"),
            "same-line separator delimiter must still admit midstream quote closer:\n{colon_dump}"
        );

        let nested_bracket_tree = parse(&loaded, pos_nested_bracket);
        let nested_bracket_dump = dump2(&nested_bracket_tree);
        assert!(
            has_midstream_q_close(&nested_bracket_dump, pos_nested_bracket.len())
                && nested_bracket_dump.contains("\tbox_val\t"),
            "nested quote before same-line delimiter must still admit midstream quote closer:\n{nested_bracket_dump}"
        );

        for (label, neg) in [
            ("newline_word", neg_newline_word.as_slice()),
            ("nested_newline", neg_nested_newline.as_slice()),
            ("nested_layout", neg_nested_layout.as_slice()),
        ] {
            let tree = parse(&loaded, neg);
            let dump = dump2(&tree);
            assert!(tree.root().to_sexp().contains("ERROR"), "{label}:\n{dump}");
            assert!(
                !has_midstream_q_close(&dump, neg.len()),
                "{label}: spurious midstream q_close must be rejected:\n{dump}"
            );
        }

        let eof_tree = parse(&loaded, eof_quote);
        let eof_dump = dump2(&eof_tree);
        assert!(
            eof_dump.contains("\tq_close\t") && !eof_tree.root().to_sexp().contains("ERROR"),
            "EOF quote closer must stay admissible:\n{eof_dump}"
        );

        let dedent_tree = parse(&loaded, mid_dedent);
        let dedent_dump = dump2(&dedent_tree);
        assert!(
            !dedent_tree.root().to_sexp().contains("ERROR"),
            "midstream layout dedent must stay admissible:\n{dedent_dump}"
        );

        let fuel = Invocation::new(1);
        assert!(matches!(
            parse_with_control(&loaded, pos_bracket, &[], None, &fuel),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        Ok(())
    }
}
