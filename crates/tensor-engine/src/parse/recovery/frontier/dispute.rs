use super::dominance::Frontier;
use crate::control::{Refusal, Work};
use crate::language::{ERROR, SymbolId};
use crate::parse::input::Input;
use crate::parse::recovery::machine::{
    Head, HeadPhase, JournalId, Machine, Observation, StackValue, Step,
};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;
use std::cmp::Ordering;

pub(super) struct Exchange<'a> {
    original: &'a StackValue,
    skipped: &'a StackValue,
    popped: &'a StackValue,
    replacement: &'a StackValue,
}

impl<'a> Exchange<'a> {
    pub(super) fn between(
        kept: &'a [StackValue],
        other: &'a [StackValue],
        outside: Option<&'a StackValue>,
    ) -> Option<Self> {
        let ([original, rest @ ..], [popped, replacement]) = (kept, other) else {
            return None;
        };
        let skipped = match rest {
            [error] => error,
            [] => outside?,
            _ => return None,
        };
        let damage =
            |s: &StackValue| s.flags & FLAG_EXTRA != 0 && s.symbol == ERROR && s.is_error_node;
        let operand =
            |s: &StackValue| s.flags & FLAG_EXTRA == 0 && !s.contained_err && s.span.0 < s.span.1;
        (damage(skipped)
            && damage(popped)
            && operand(original)
            && operand(replacement)
            && original.state == replacement.state
            && original.span.1 <= replacement.span.0
            && original.span.0 == popped.span.0
            && replacement.span.1 == skipped.span.1
            && ((original.span.1 == popped.span.1 && replacement.span.0 == skipped.span.0)
                || (original.span.1 <= skipped.span.0
                    && skipped.span.0 < popped.span.1
                    && popped.span.1 <= replacement.span.0)))
            .then_some(Self {
                original,
                skipped,
                popped,
                replacement,
            })
    }

    pub(super) fn can_rank_exchange(
        &self,
        machine: &Machine<'_>,
        prefix: &[StackValue],
        head: Head,
        work: Work<'_>,
        unfinished: bool,
    ) -> Result<bool, Refusal> {
        if machine.is_nonterminal_or_aux(self.original.symbol) {
            return Ok(true);
        }
        let [_, previous @ ..] = prefix else {
            return Ok(false);
        };
        if previous.is_empty() && !unfinished {
            return Ok(false);
        }
        let pos = head.cursor.pos as usize;
        for value in previous.iter().rev() {
            work.require(pos, 1)?;
            if value.flags & FLAG_EXTRA == 0 {
                return Ok(true);
            }
        }
        let state = machine.arena.stack(head.stack).value.state;
        if machine.state_reaches_end(state) {
            return Ok(false);
        }
        for (_, actions) in machine.language().table.action_cells(state) {
            work.require(pos, 1)?;
            if matches!(actions, [Action::Shift { state, extra: false }] if machine.state_reaches_end(*state))
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn overlaps(&self) -> bool {
        self.skipped.span.0 < self.popped.span.1
    }

    pub(super) fn shared_suffix(
        &self,
        machine: &Machine<'_>,
        suffix: &[StackValue],
    ) -> Result<bool, Refusal> {
        let table = &machine.language().table;
        let mut from = self.original;
        for slot in suffix {
            machine.work().require(slot.span.0 as usize, 1)?;
            if slot.contained_err
                || slot.flags & FLAG_EXTRA != 0
                || slot.span.0 >= slot.span.1
                || table.goto_cells(from.state).next().is_some()
                || !shift_matches(machine, from, slot, slot.symbol)
            {
                return Ok(false);
            }
            from = slot;
        }
        Ok(true)
    }

    pub(super) fn direct(&self, machine: &Machine<'_>) -> bool {
        self.original.span.1 == self.replacement.span.0
            && !machine.is_nonterminal_or_aux(self.original.symbol)
            && (self.original.symbol == self.replacement.symbol || self.equivalent_shift(machine))
    }

    pub(super) fn equivalent_shift(&self, machine: &Machine<'_>) -> bool {
        self.original.public == self.replacement.public
            && self.skipped.err_cost == self.popped.err_cost
            && same_shift(machine, self.popped, self.original, self.replacement.symbol)
    }

    pub(super) fn retains_original(&self, machine: &Machine<'_>, pair: &Dispute) -> Option<bool> {
        let token = pair.skipped.token;
        if (!pair.extended() && pair.popped != 1)
            || pair.caller != self.popped.state
            || pair.span != self.popped.span
            || pair.kept_error != self.skipped.span
            || self.replacement.span != (token.start, token.end)
            || self.skipped.err_cost != self.popped.err_cost
            || self.original.public != self.replacement.public
            || matches!(
                self.original.public,
                PublicState::INVALID | PublicState::ERROR
            )
        {
            return None;
        }
        if machine.is_nonterminal_or_aux(self.original.symbol) {
            if self.original.symbol != self.replacement.symbol {
                return None;
            }
            let states = &machine.language().public_states;
            Some(
                pair.resume != self.original.state
                    || states.transition(self.popped.public, token.symbol) == self.original.public,
            )
        } else {
            same_shift(machine, self.popped, self.original, token.symbol).then_some(true)
        }
    }
}

fn same_shift(
    machine: &Machine<'_>,
    from: &StackValue,
    slot: &StackValue,
    other: SymbolId,
) -> bool {
    shift_matches(machine, from, slot, slot.symbol)
        && (other == slot.symbol || shift_matches(machine, from, slot, other))
}

fn shift_matches(
    machine: &Machine<'_>,
    from: &StackValue,
    slot: &StackValue,
    symbol: SymbolId,
) -> bool {
    let language = machine.language();
    !matches!(slot.public, PublicState::INVALID | PublicState::ERROR)
        && language.table.actions(from.state, symbol)
            == [Action::Shift {
                state: slot.state,
                extra: false,
            }]
        && language.public_states.transition(from.public, symbol) == slot.public
}

struct ReturnPath {
    id: JournalId,
    span: (u32, u32),
    popped: usize,
    state: StateId,
    shift: Option<Observation>,
    direct: bool,
    uninterrupted: bool,
}

fn previous_return(
    machine: &Machine<'_>,
    steps: &mut Option<JournalId>,
    pos: usize,
    work: Work<'_>,
) -> Result<Option<ReturnPath>, Refusal> {
    let mut shift = None;
    let mut direct = false;
    let mut uninterrupted = true;
    while let Some(id) = *steps {
        work.require(pos, 1)?;
        let node = machine.arena.journal(id);
        *steps = node.parent;
        match node.step {
            Step::Return {
                span,
                popped,
                caller_state,
                ..
            } => {
                return Ok(Some(ReturnPath {
                    id,
                    span,
                    popped,
                    state: caller_state,
                    shift,
                    direct,
                    uninterrupted,
                }));
            }
            Step::Shift {
                look, extra: false, ..
            } => {
                direct = look.token.start < look.token.end;
                if direct {
                    shift = Some(look);
                }
            }
            Step::Reduce { .. } => direct = false,
            _ => {
                direct = false;
                uninterrupted = false;
            }
        }
    }
    Ok(None)
}

pub(super) struct Dispute {
    pub(super) popped: usize,
    pub(super) span: (u32, u32),
    kept_error: (u32, u32),
    returns: [JournalId; 2],
    caller: StateId,
    pub(super) skipped: Observation,
    pub(super) resume: StateId,
    pub(super) isolated: bool,
    before_skip: Option<JournalId>,
    left_retained: bool,
}

impl Dispute {
    pub(super) fn between(
        machine: &Machine<'_>,
        left: Head,
        right: Head,
        work: Work<'_>,
    ) -> Result<Option<Self>, Refusal> {
        let pos = left.cursor.pos as usize;
        let mut a = left.journal;
        let mut b = right.journal;
        let mut first = true;
        let mut latest: Option<Self> = None;
        let extends = |a: &ReturnPath, b: &ReturnPath| {
            a.span.0 < b.span.0 && b.span.0 < a.span.1 && a.span.1 < b.span.1
        };
        while a != b {
            let Some(x) = previous_return(machine, &mut a, pos, work)? else {
                return Ok(None);
            };
            let Some(y) = previous_return(machine, &mut b, pos, work)? else {
                return Ok(None);
            };
            if latest.is_none() && (x.span, x.popped) == (y.span, y.popped) {
                first = false;
                continue;
            }
            let (pop, keep, prior, skipped, left_retained) = match (x.popped, y.popped) {
                (1.., 0) => (x, y, a, b, false),
                (0, 1..) => (y, x, b, a, true),
                (1.., 1..) if extends(&x, &y) => (x, y, a, b, false),
                (1.., 1..) if extends(&y, &x) => (y, x, b, a, true),
                _ => return Ok(None),
            };
            let (Some(shifted), Some(skip)) = (pop.shift, skipped) else {
                return Ok(None);
            };
            work.require(pos, 1)?;
            let node = machine.arena.journal(skip);
            let Step::Skip {
                look, extra: false, ..
            } = node.step
            else {
                return Ok(None);
            };
            if pop.span.1 > look.token.start
                || shifted.token != look.token
                || look.after != shifted.after
                || keep.span.1 != look.token.end
                || (keep.popped == 0 && keep.span.0 != look.token.start)
                || precedes_skip(machine, prior, pos, work)?
                || precedes_skip(machine, node.parent, pos, work)?
            {
                return Ok(None);
            }
            let returns = [pop.id, keep.id];
            if let Some(pair) = &latest {
                if pair.left_retained != left_retained
                    || pair.span.0 != pop.span.0
                    || pair.kept_error.0 != keep.span.0
                    || pair.resume != keep.state
                    || pair.caller != pop.state
                    || pair.skipped.after.snapshot != look.after.snapshot
                    || (keep.popped == 0 && pop.popped != 1)
                {
                    return Ok(None);
                }
            } else {
                latest = Some(Self {
                    returns,
                    popped: pop.popped,
                    caller: pop.state,
                    span: pop.span,
                    kept_error: keep.span,
                    skipped: look,
                    resume: keep.state,
                    isolated: first
                        && keep.popped == 0
                        && prior.is_none()
                        && node.parent.is_none()
                        && pop.direct
                        && pop.uninterrupted
                        && keep.uninterrupted,
                    before_skip: node.parent,
                    left_retained,
                });
            }
            let verified = keep.popped != 0 && machine.verified_returns.get() == Some(returns);
            #[cfg(all(test, feature = "compiler"))]
            super::super::experiment::record_pair(verified);
            if keep.popped == 0 || verified {
                if let Some(pair) = &latest
                    && pair.extended()
                {
                    machine.verified_returns.set(Some(pair.returns));
                }
                return Ok(latest);
            }
        }
        Ok(None)
    }

    pub(super) fn extended(&self) -> bool {
        self.kept_error.0 < self.span.1
    }

    pub(super) fn in_repair_order<T>(&self, left: T, right: T) -> (T, T, Ordering) {
        if self.left_retained {
            (left, right, Ordering::Greater)
        } else {
            (right, left, Ordering::Less)
        }
    }

    fn follows_unit(&self, machine: &Machine<'_>) -> bool {
        let Some(id) = self.before_skip else {
            return false;
        };
        let Step::Reduce {
            action:
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            before,
            ..
        } = machine.arena.journal(id).step
        else {
            return false;
        };
        let leaf = machine.arena.stack(before).value;
        leaf.symbol == self.skipped.token.symbol
            && leaf.span == self.span
            && machine.language().productions[production as usize].plain_step(0)
    }
}

fn precedes_skip(
    machine: &Machine<'_>,
    mut step: Option<JournalId>,
    pos: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    while let Some(id) = step {
        work.require(pos, 1)?;
        let node = machine.arena.journal(id);
        match node.step {
            Step::Skip { .. } => return Ok(true),
            Step::Return { .. } | Step::Shift { .. } | Step::Missing { .. } => break,
            _ => step = node.parent,
        }
    }
    Ok(false)
}

pub(in crate::parse::recovery) fn meets_recovered_duplicate(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    live: &[Frontier],
    index: usize,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let current = &live[index];
    let peers = &live[index + 1..];
    let cursor = current.head.cursor;
    if peers.is_empty()
        || current.cost == 0
        || current.in_error()
        || current.head.in_extra()
        || !input.local_bracket_frame(cursor)
    {
        return Ok(false);
    }
    work.require(cursor.pos as usize, peers.len())?;
    for peer in peers {
        if peer.in_error()
            || matches!(
                peer.head.phase,
                HeadPhase::Halted | HeadPhase::Finished { .. }
            )
            || peer.head.in_extra()
            || peer.owner != current.owner
            || peer.head.cursor != cursor
            || peer.cost != current.cost
            || peer.head.dynamic != current.head.dynamic
        {
            continue;
        }
        if matches!((current.pops, peer.pops), (1, 0) | (0, 1))
            && let Some(pair) = Dispute::between(machine, current.head, peer.head, work)?
            && pair.popped == 1
            && !pair.extended()
            && pair.skipped.after.snapshot == cursor.snapshot
            && pair.follows_unit(machine)
        {
            return Ok(true);
        }
    }
    Ok(false)
}
