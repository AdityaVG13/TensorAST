//! Core symbolic recovery machine (`Machine`), head state, step operators, and
//! one-step tree-free transitions. Imports only `arena`, `super::Observation`, and `super::super::facts`.

use super::Observation;
use super::arena::{Arena, IslandId, JournalId, StackId, StackValue};
#[cfg(test)]
use crate::control::Control;
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, Language, ProductionInfo, SymbolId, SymbolRole};
use crate::lexer::Token;
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::parse::recovery::facts::{
    DEFERRED_CACHE_CAP, EndState, ErrorExtra, MISSING, RECOVERY_COST, RecoveryIndex, RowSummary,
    deferred_plan_actions,
};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR, FLAG_MISSING};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::parse::recovery) enum HeadPhase {
    Normal,
    PausedAtError,
    ErrorMode(IslandId),
    InExtraFrame {
        frame_base: StackId,
        saved_island: Option<IslandId>,
    },
    Finished {
        eof_halt: bool,
    },
    Halted,
}

#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct Head {
    pub(in crate::parse::recovery) cursor: ProbeCursor,
    pub(in crate::parse::recovery) journal: Option<JournalId>,
    pub(in crate::parse::recovery) stack: StackId,
    pub(in crate::parse::recovery) phase: HeadPhase,
    pub(in crate::parse::recovery) look: Option<Observation>,
    pub(in crate::parse::recovery) dynamic: i32,
    pub(in crate::parse::recovery) frame: Option<usize>,
}

impl Head {
    pub(in crate::parse::recovery) fn in_extra(self) -> bool {
        self.frame.is_some()
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::parse::recovery) enum Operator {
    Observe,
    ReclassifyWord,
    Reduce(Action),
    Shift,
    Extra(Extra),
    InsertMissing(SymbolId),
    #[cfg(test)]
    ReturnToCaller(StackId),
    SkipUnit,
    Finish(Finish),
}

#[derive(Clone, Copy, Debug)]
pub(in crate::parse::recovery) enum Extra {
    Enter,
    EnterAt(StateId),
    Leave,
    Dissolve,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::parse::recovery) enum Finish {
    Accept,
    Halt,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::parse::recovery) enum Step {
    Shift {
        look: Observation,
        target: StateId,
        extra: bool,
    },
    Reduce {
        action: Action,
        at: u32,
        origin: PublicState,
        before: StackId,
        provisional: bool,
        contested: bool,
    },
    EnterExtra(StateId),
    LeaveExtra,
    DissolveExtras(usize),
    Missing {
        symbol: SymbolId,
        at: u32,
        source: StateId,
        target: StateId,
        from: ProbeCursor,
        after: ProbeCursor,
        leaf_body: bool,
    },
    Return {
        popped: usize,
        span: (u32, u32),
        weight: u32,
        keep: usize,
        caller_state: StateId,
    },
    Skip {
        look: Observation,
        island: IslandId,
        extra: bool,
    },
}

impl From<&Step> for super::arena::JournalEvent {
    fn from(step: &Step) -> Self {
        match step {
            Step::Shift { extra: false, .. } => Self::Shift,
            Step::Missing { .. } => Self::Missing,
            Step::Skip { .. } => Self::Skip,
            _ => Self::Other,
        }
    }
}

pub(in crate::parse::recovery) enum RecoveryOutcome {
    Continue(Head),
    Inadmissible,
    CompleteDocument(Head),
    HaltedForest(Head),
}

#[derive(Clone, Copy)]
struct Frame {
    base: StackId,
    previous: Option<usize>,
    saved_phase: HeadPhase,
    saved_nodes: u32,
}

struct ReducedHandle {
    caller_id: StackId,
    start: u32,
    end: u32,
    weight: u32,
    folded_extras: u32,
    error: bool,
    err_cost: u32,
    is_error_node: bool,
    empty_end: Option<u32>,
}

pub(in crate::parse::recovery) struct Machine<'a> {
    pub(in crate::parse::recovery) arena: Arena<'a, Step>,
    pub(in crate::parse::recovery) verified_returns: std::cell::Cell<Option<[JournalId; 2]>>,
    language: &'a Language,
    index: &'a RecoveryIndex,
    work: Work<'a>,
    frames: Vec<Frame>,
    tail: Vec<StackValue>,
    deferred_cache: crate::fasthash::FastMap<(StackId, ProbeCursor, SymbolId), Option<Action>>,
    error_obs_cache: Vec<(ProbeCursor, StateId, Option<Observation>)>,
    prefix_scratch: Vec<(StateId, SymbolId)>,
    cohort_width: Option<(ProbeCursor, Token, ProbeCursor, usize)>,
    contested: bool,
}

impl<'a> Machine<'a> {
    #[cfg(test)]
    pub(in crate::parse::recovery) fn start(
        language: &'a Language,
        control: Option<&'a dyn Control>,
        cursor: ProbeCursor,
    ) -> Result<(Self, Head), Refusal> {
        let work = Work::new(control, Phase::Recover);
        let state = language.table.start();
        Self::seed(
            language,
            work,
            cursor,
            base_value(state, language.public_states.origin(state), cursor.pos),
        )
    }

    pub(in crate::parse::recovery) fn seed(
        language: &'a Language,
        work: Work<'a>,
        cursor: ProbeCursor,
        base: StackValue,
    ) -> Result<(Self, Head), Refusal> {
        let index = language.recovery_index(work, cursor.pos as usize)?;
        let mut arena = Arena::new(work);
        let stack = arena.push_stack(None, base)?;
        let head = Head {
            cursor,
            journal: None,
            stack,
            phase: HeadPhase::Normal,
            look: None,
            dynamic: 0,
            frame: None,
        };
        Ok((
            Self {
                arena,
                verified_returns: std::cell::Cell::new(None),
                language,
                index,
                work,
                frames: Vec::new(),
                tail: Vec::new(),
                deferred_cache: crate::fasthash::FastMap::default(),
                error_obs_cache: Vec::new(),
                prefix_scratch: Vec::new(),
                cohort_width: None,
                contested: false,
            },
            head,
        ))
    }

    pub(in crate::parse::recovery) fn cohort_width(
        &self,
    ) -> Option<(ProbeCursor, Token, ProbeCursor, usize)> {
        self.cohort_width
    }

    pub(in crate::parse::recovery) fn record_cohort_width(
        &mut self,
        from: ProbeCursor,
        token: Token,
        after: ProbeCursor,
        width: usize,
    ) {
        let next = match self.cohort_width {
            Some((f, t, a, prev)) if (f, t, a) == (from, token, after) => prev.max(width),
            _ => width,
        };
        self.cohort_width = Some((from, token, after, next));
    }

    pub(in crate::parse::recovery) fn apply_known_shift(
        &mut self,
        mut head: Head,
        target: StateId,
        extra: bool,
    ) -> Result<RecoveryOutcome, Refusal> {
        let position = head.cursor.pos;
        self.work.require(position as usize, 1)?;
        if matches!(head.phase, HeadPhase::Finished { .. } | HeadPhase::Halted) {
            return Ok(RecoveryOutcome::Inadmissible);
        }
        let top = self.arena.stack(head.stack).value;
        let Some(look) = head.look else {
            return Ok(RecoveryOutcome::Inadmissible);
        };
        if look.at_end()
            || (look.after == head.cursor && target == top.state)
            || (extra && target != top.state)
        {
            return Ok(RecoveryOutcome::Inadmissible);
        }
        self.push_terminal(
            &mut head,
            look.token,
            target,
            if extra { FLAG_EXTRA } else { 0 },
            0,
        )?;
        self.record(
            &mut head,
            Step::Shift {
                look,
                target,
                extra,
            },
        )?;
        head.cursor = look.after;
        head.look = None;
        if !extra && look.after.pos > position {
            head.phase = self.frame_phase(head);
        }
        Ok(RecoveryOutcome::Continue(head))
    }

    /// Existential check: true when any LR state has a goto on `lhs` whose target accepts `END`.
    pub(in crate::parse::recovery) fn lhs_can_end(
        &self,
        lhs: SymbolId,
        pos: u32,
    ) -> Result<bool, Refusal> {
        self.index
            .lhs_can_end(self.language, lhs, self.work, pos as usize)
    }

    pub(in crate::parse::recovery) fn set_frame_nodes(
        &mut self,
        frame: Option<usize>,
        nodes: u32,
    ) {
        if let Some(id) = frame.and_then(|id| self.frames.get_mut(id)) {
            id.saved_nodes = nodes;
        }
    }

    /// Return `(saved_nodes, inner_err_cost)` for the active extra frame before `Extra::Leave`.
    pub(in crate::parse::recovery) fn extra_leave_info(
        &self,
        head: Head,
    ) -> Result<Option<(u32, u32)>, Refusal> {
        let Some(frame) = head.frame.map(|id| self.frames[id]) else {
            return Ok(None);
        };
        let mut err_cost = 0u32;
        let mut next = head.stack;
        while next != frame.base {
            self.work.require(head.cursor.pos as usize, 1)?;
            let node = self.arena.stack(next);
            err_cost = err_cost.saturating_add(node.value.err_cost);
            let Some(parent) = node.parent else {
                return Ok(None);
            };
            next = parent;
        }
        Ok(Some((frame.saved_nodes, err_cost)))
    }

    #[allow(clippy::option_option)]
    pub(in crate::parse::recovery) fn cached_deferred(
        &self,
        head: Head,
        sym: SymbolId,
    ) -> Option<Option<Action>> {
        self.deferred_cache.get(&(head.stack, head.cursor, sym)).copied()
    }

    pub(in crate::parse::recovery) fn cache_deferred(
        &mut self,
        head: Head,
        sym: SymbolId,
        action: Option<Action>,
    ) {
        if self.deferred_cache.len() >= DEFERRED_CACHE_CAP {
            self.deferred_cache.clear();
        }
        self.deferred_cache
            .insert((head.stack, head.cursor, sym), action);
    }

    #[cfg(test)]
    pub(in crate::parse::recovery) fn missing_candidates(
        &self,
        head: Head,
    ) -> Result<&'a [SymbolId], Refusal> {
        let st = self.arena.stack(head.stack).value.state;
        self.index
            .missing_candidates(self.language, st, self.work, head.cursor.pos as usize)
    }

    pub(in crate::parse::recovery) fn potential_reductions(
        &self,
        state: StateId,
    ) -> Result<&'a [Action], Refusal> {
        self.index
            .potential_reductions(self.language, state, self.work, None)
    }

    pub(in crate::parse::recovery) fn reductions_before(
        &self,
        head: Head,
    ) -> Result<&'a [Action], Refusal> {
        let state = self.arena.stack(head.stack).value.state;
        self.index.potential_reductions(
            self.language,
            state,
            self.work,
            head.look.map(|look| look.token),
        )
    }

    pub(in crate::parse::recovery) fn hidden_unit_action(
        &self,
        state: StateId,
    ) -> Result<Option<Action>, Refusal> {
        self.hidden_unit_at(state, 0)
    }

    pub(in crate::parse::recovery) fn hidden_unit_at(
        &self,
        state: StateId,
        pos: u32,
    ) -> Result<Option<Action>, Refusal> {
        self.index
            .hidden_unit_action(self.language, state, self.work, pos as usize)
    }

    pub(in crate::parse::recovery) fn productions_of(
        &self,
        lhs: SymbolId,
        pos: u32,
    ) -> Result<impl Iterator<Item = &'a crate::language::ProductionInfo> + use<'a>, Refusal> {
        self.index
            .productions_of(self.language, lhs, self.work, pos)
    }

    pub(in crate::parse::recovery) fn boundary_reduction(
        &self,
        top: StackValue,
        token: Token,
    ) -> Result<Option<Action>, Refusal> {
        let table = &self.language.table;
        let [
            step @ Action::Reduce {
                child_count: 1.., ..
            },
        ] = table.actions(top.state, END)
        else {
            return Ok(None);
        };
        let local = table.actions(top.state, token.symbol);
        if !local.is_empty() {
            return Ok((local == [*step]).then_some(*step));
        }
        let states = &self.language.public_states;
        if states.origin(top.state) != top.public
            || states.transition(top.public, token.symbol) != PublicState::ERROR
            || states.transition(top.public, END) != PublicState::ERROR
        {
            return Ok(None);
        }
        let pos = token.start as usize;
        let mut witnessed = false;
        let mode = table.modes(top.state).map(|m| m.1);
        for peer in self
            .index
            .peer_rows(self.language, top.state, self.work, pos)?
        {
            self.work.require(pos, 1)?;
            let cell = table.actions(peer, token.symbol);
            if cell.is_empty() {
                continue;
            }
            if cell != [*step] || table.modes(peer).map(|m| m.1) != mode {
                return Ok(None);
            }
            witnessed = true;
        }
        Ok(witnessed.then_some(*step))
    }

    pub(in crate::parse::recovery) fn end_states(
        &self,
        pos: u32,
    ) -> Result<&'a [EndState], Refusal> {
        self.index.end_states(self.language, self.work, pos)
    }

    /// Force a grammar-valid reduction independent of lookahead (for bounded potential-reduction pasts).
    pub(in crate::parse::recovery) fn apply_potential_reduce(
        &mut self,
        mut head: Head,
        action: Action,
    ) -> Result<Option<Head>, Refusal> {
        if self.apply_reduce_core(&mut head, action, true, true)? {
            Ok(Some(head))
        } else {
            Ok(None)
        }
    }

    pub(super) fn skip_trailing_extras(
        &self,
        mut next: StackId,
        floor: Option<StackId>,
        at: u32,
        mut on_extra: impl FnMut(StackValue),
    ) -> Result<Option<StackId>, Refusal> {
        while Some(next) != floor {
            self.work.require(at as usize, 1)?;
            let node = self.arena.stack(next);
            if node.value.flags & FLAG_EXTRA == 0 {
                return Ok(Some(next));
            }
            let Some(parent) = node.parent else {
                return Ok(None);
            };
            on_extra(node.value);
            next = parent;
        }
        Ok(Some(next))
    }

    pub(super) fn walk_handle_children(
        &self,
        mut next: StackId,
        floor: Option<StackId>,
        child_count: u16,
        at: u32,
        mut on_node: impl FnMut(StackValue, Option<usize>),
    ) -> Result<Option<StackId>, Refusal> {
        let mut left = child_count;
        let mut child_idx = usize::from(child_count);
        while left > 0 {
            self.work.require(at as usize, 1)?;
            let node = self.arena.stack(next);
            let Some(parent) = node.parent.filter(|_| Some(next) != floor) else {
                return Ok(None);
            };
            let slot = if node.value.flags & FLAG_EXTRA == 0 {
                left -= 1;
                child_idx -= 1;
                Some(child_idx)
            } else {
                None
            };
            on_node(node.value, slot);
            next = parent;
        }
        Ok(Some(next))
    }

    pub(in crate::parse::recovery) fn next_non_extra(
        &self,
        mut cur: Option<StackId>,
        floor: Option<StackId>,
        pos: u32,
    ) -> Result<Option<(StackId, StackValue)>, Refusal> {
        while let Some(id) = cur {
            self.work.require(pos as usize, 1)?;
            let node = self.arena.stack(id);
            if node.value.flags & FLAG_EXTRA == 0 {
                return Ok(Some((id, node.value)));
            }
            if Some(id) == floor {
                break;
            }
            cur = if floor.is_some() {
                node.parent
            } else {
                node.recovery_parent
            };
        }
        Ok(None)
    }

    fn collect_reduce_handle(
        &mut self,
        head: Head,
        rule: &ProductionInfo,
        child_count: u16,
        floor: Option<StackId>,
        at: u32,
    ) -> Result<Option<ReducedHandle>, Refusal> {
        let mut tail = std::mem::take(&mut self.tail);
        tail.clear();
        let skipped = self.skip_trailing_extras(head.stack, floor, at, |v| tail.push(v))?;
        self.tail = tail;
        let Some(next) = skipped else {
            return Ok(None);
        };
        let end = if child_count == 0 {
            at
        } else {
            self.arena.stack(next).value.span.1
        };
        let (mut start, mut weight, mut error, mut err_cost, mut is_error_node) =
            (at, 0u32, false, 0u32, false);
        let mut folded_extras = 0u32;
        let mut has_folded_error = false;
        let held = head.look.map(|look| look.token.symbol);
        let mut has_held_symbol = false;
        let mut empty_end = (child_count == 0).then_some(at);
        let mut saw_non_extra = false;
        let Some(caller_id) =
            self.walk_handle_children(next, floor, child_count, at, |v, slot| {
                start = v.span.0;
                err_cost = err_cost.saturating_add(v.err_cost);
                error |= v.contained_err;
                is_error_node |= v.is_error_node;
                if let Some(child_idx) = slot {
                    has_held_symbol |= held == Some(v.symbol);
                    if !saw_non_extra {
                        empty_end = v.empty_end;
                        saw_non_extra = true;
                    }
                    let aliased = rule
                        .children
                        .get(child_idx)
                        .is_some_and(|c| c.alias.is_some());
                    weight = weight.saturating_add(if aliased { 1 } else { v.visible_weight });
                } else if v.span.0 < v.span.1 && self.language.is_visible(v.symbol) {
                    has_folded_error |=
                        v.symbol == ERROR && v.flags == (FLAG_EXTRA | FLAG_HAS_ERROR);
                    folded_extras = folded_extras.saturating_add(1);
                }
            })?
        else {
            return Ok(None);
        };
        Ok(Some(ReducedHandle {
            caller_id,
            start,
            end,
            weight,
            folded_extras: if has_folded_error && !has_held_symbol {
                folded_extras
            } else {
                0
            },
            error,
            err_cost,
            is_error_node,
            empty_end,
        }))
    }

    fn wrapper_has_exit(&self, rhs: &[SymbolId], caller: StateId, held: SymbolId) -> bool {
        let [open, middle @ .., close] = rhs else {
            return false;
        };
        if self.paired_closer(*open) != Some(*close) {
            return false;
        }
        let [body] = middle else { return true };
        let table = &self.language.table;
        !table.actions(caller, held).is_empty()
            || table
                .goto(caller, *body)
                .is_some_and(|state| !table.actions(state, *close).is_empty())
    }

    fn apply_reduce_core(
        &mut self,
        head: &mut Head,
        action: Action,
        provisional: bool,
        contested: bool,
    ) -> Result<bool, Refusal> {
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            return Ok(false);
        };
        let language = self.language;
        let Some(rule) = language.productions.get(production as usize) else {
            return Ok(false);
        };
        if rule.children.len() != usize::from(child_count) {
            return Ok(false);
        }
        let at = head.cursor.pos;
        let floor = self.floor(*head);
        let before = head.stack;
        let top = self.arena.stack(before).value;
        let Some(handle) = self.collect_reduce_handle(*head, rule, child_count, floor, at)? else {
            return Ok(false);
        };
        let caller = self.arena.stack(handle.caller_id).value;
        let Some(target) = language.table.goto(caller.state, rule.lhs) else {
            return Ok(false);
        };
        let public = language.public_states.transition(caller.public, rule.lhs);
        let span = if child_count == 0 {
            (at, at)
        } else {
            (handle.start, handle.end)
        };
        let empty_end = if language.is_visible(rule.lhs) && span.1 > span.0 {
            None
        } else {
            handle.empty_end
        };
        let stack = self.arena.push_stack(
            Some(handle.caller_id),
            StackValue {
                state: target,
                public,
                symbol: rule.lhs,
                span,
                flags: if handle.error { FLAG_HAS_ERROR } else { 0 },
                visible_weight: if language.is_visible(rule.lhs) {
                    1
                } else if provisional
                    && handle.folded_extras != 0
                    && let Some(look) = head.look
                    && look.token.start < look.token.end
                    && !self.wrapper_has_exit(&rule.rhs, caller.state, look.token.symbol)
                    && language
                        .table
                        .actions(top.state, look.token.symbol)
                        .is_empty()
                    && language.table.actions(target, look.token.symbol).is_empty()
                {
                    handle.weight.saturating_add(handle.folded_extras)
                } else {
                    handle.weight
                },
                contained_err: handle.error,
                err_cost: handle.err_cost,
                is_error_node: handle.is_error_node,
                empty_end,
            },
        )?;
        head.stack = self.push_tail_onto(stack, Some((target, public, 0, false)))?;
        head.dynamic = head.dynamic.saturating_add(rule.dynamic_precedence);
        let origin = head.look.map_or(top.public, |look| look.origin);
        self.record(
            head,
            Step::Reduce {
                action,
                at,
                origin,
                before,
                provisional,
                contested,
            },
        )?;
        Ok(true)
    }

    pub(in crate::parse::recovery) fn mark_top_empty_end(
        &mut self,
        head: &mut Head,
        pos: u32,
    ) -> Result<(), Refusal> {
        let top = self.arena.stack(head.stack);
        let mut val = top.value;
        val.empty_end = Some(pos);
        head.stack = self.arena.push_stack(top.parent, val)?;
        Ok(())
    }

    pub(in crate::parse::recovery) fn set_contested(&mut self, contested: bool) {
        self.contested = contested;
    }

    pub(in crate::parse::recovery) fn is_contested(&self) -> bool {
        self.contested
    }

    pub(in crate::parse::recovery) fn is_visible_symbol(&self, symbol: SymbolId) -> bool {
        self.language.is_visible(symbol)
    }

    pub(in crate::parse::recovery) fn visible_nodes_for(&self, action: Action) -> u32 {
        let Action::Reduce { production, .. } = action else {
            return 0;
        };
        let Some(rule) = self.language.productions.get(production as usize) else {
            return 0;
        };
        let mut nodes = u32::from(self.language.is_visible(rule.lhs));
        for (step, child) in rule.children.iter().enumerate() {
            if child.alias.is_some()
                && rule
                    .rhs
                    .get(step)
                    .is_some_and(|&sym| !self.language.is_visible(sym))
            {
                nodes = nodes.saturating_add(1);
            }
        }
        nodes
    }

    pub(in crate::parse::recovery) fn is_extra_token(
        &self,
        state: StateId,
        symbol: SymbolId,
    ) -> bool {
        matches!(
            self.language.table.actions(state, symbol),
            [Action::Shift { extra: true, state: target }] if *target == state
        )
    }

    /// The extra action error mode takes for `symbol`: the stacked state's own
    /// extra shift, else the error row's, which ignores ordinary actions.
    pub(in crate::parse::recovery) fn error_extra(
        &self,
        state: StateId,
        symbol: SymbolId,
        pos: u32,
    ) -> Result<Option<ErrorExtra>, Refusal> {
        match self.language.table.actions(state, symbol) {
            [Action::Shift {
                extra: true,
                state: target,
            }] => Ok(Some(if *target == state {
                ErrorExtra::Token
            } else {
                ErrorExtra::Entry(*target)
            })),
            _ => self
                .index
                .error_extra(self.language, symbol, self.work, pos),
        }
    }

    /// Register an extra frame base onto `head.stack` and update `head.{frame, phase}`.
    pub(in crate::parse::recovery) fn push_initial_frame(
        &mut self,
        head: &mut Head,
        state: StateId,
        public: PublicState,
        at: u32,
    ) -> Result<(), Refusal> {
        let base = self
            .arena
            .push_stack(Some(head.stack), base_value(state, public, at))?;
        self.work.require(at as usize, 1)?;
        let frame = self.frames.len();
        self.frames.push(Frame {
            base,
            previous: head.frame,
            saved_phase: head.phase,
            saved_nodes: 0,
        });
        head.stack = base;
        head.frame = Some(frame);
        head.phase = self.frame_phase(*head);
        Ok(())
    }

    pub(in crate::parse::recovery) fn is_layout_boundary(&self, symbol: SymbolId) -> bool {
        self.language.scanner.is_layout(symbol)
    }

    pub(in crate::parse::recovery) fn is_closer_quote_or_terminator(
        &self,
        symbol: SymbolId,
    ) -> bool {
        self.index.is_closer_quote_or_terminator(symbol)
    }

    pub(in crate::parse::recovery) fn is_closer_symbol(&self, symbol: SymbolId) -> bool {
        self.index.is_closer_symbol(symbol)
    }

    pub(in crate::parse::recovery) fn is_quote_terminal(&self, symbol: SymbolId) -> bool {
        self.index.is_quote_terminal(symbol)
    }

    pub(in crate::parse::recovery) fn is_paired_opener(&self, symbol: SymbolId) -> bool {
        self.index.is_paired_opener(symbol)
    }

    pub(in crate::parse::recovery) fn paired_closer(&self, symbol: SymbolId) -> Option<SymbolId> {
        self.index.paired_closer(symbol)
    }

    pub(in crate::parse::recovery) fn state_reaches_end(&self, state: StateId) -> bool {
        RecoveryIndex::state_reaches_end(self.language, state)
    }

    pub(in crate::parse::recovery) fn state_has_shift(
        &self,
        state: StateId,
    ) -> Result<bool, Refusal> {
        Ok(self.summary(state)?.has_shift)
    }

    pub(in crate::parse::recovery) fn summary(
        &self,
        state: StateId,
    ) -> Result<RowSummary, Refusal> {
        self.summary_at(state, 0)
    }

    pub(in crate::parse::recovery) fn summary_at(
        &self,
        state: StateId,
        pos: u32,
    ) -> Result<RowSummary, Refusal> {
        self.index
            .summary(self.language, state, self.work, pos as usize)
    }

    /// Resolve a hypothetical zero-width `symbol` action in `head`'s current state,
    /// using the exact caller-sensitive `decide_from_states` proof when the cell is `Deferred`
    /// (`recover_insertion::insertion_action`).
    pub(in crate::parse::recovery) fn resolve_insertion_action(
        &self,
        input: &mut Input<'_, '_, '_>,
        head: Head,
        symbol: SymbolId,
    ) -> Result<Option<Action>, Refusal> {
        let pos = head.cursor.pos;
        let st = self.arena.stack(head.stack).value.state;
        let Some(step) = crate::parse::actions::action(self.language, st, symbol) else {
            return Ok(None);
        };
        let Action::Deferred { decision } = step else {
            return Ok(Some(step));
        };
        let states = self.stack_to_states_core(head)?;
        let Some(after) = input.recovery_missing(head.cursor, symbol) else {
            self.work.require_checkpoint(pos as usize)?;
            return Ok(None);
        };
        let resolved = input.decide_from_states(
            decision,
            crate::parse::deferred::ProbeToken {
                token: Token {
                    symbol,
                    start: pos,
                    end: pos,
                },
                after,
                extras: 0,
            },
            &states,
        );
        self.work.require_checkpoint(pos as usize)?;
        Ok(resolved)
    }

    pub(super) fn stack_to_states_core(
        &self,
        head: Head,
    ) -> Result<Vec<crate::parse::recovery::facts::State>, Refusal> {
        let floor = self.floor(head);
        let mut states = Vec::new();
        let mut cursor = Some(head.stack);
        while let Some(id) = cursor {
            self.work.require(head.cursor.pos as usize, 1)?;
            let node = self.arena.stack(id);
            let v = node.value;
            states.push(crate::parse::recovery::facts::State {
                state: v.state,
                symbol: v.symbol,
                extra: v.flags & FLAG_EXTRA != 0,
                start: v.span.0,
                end: v.span.1,
                cost: v.visible_weight,
                has_error: v.contained_err,
                empty_end: v.empty_end,
            });
            if Some(id) == floor {
                break;
            }
            cursor = node.parent;
        }
        states.reverse();
        Ok(states)
    }

    pub(in crate::parse::recovery) fn is_word_symbol(&self, symbol: SymbolId) -> bool {
        self.language.lexer.word == Some(symbol)
    }

    pub(in crate::parse::recovery) fn word_can_end(&self) -> Result<bool, Refusal> {
        self.index.word_can_end(self.language, self.work, 0)
    }

    pub(in crate::parse::recovery) fn is_nonterminal_or_aux(&self, symbol: SymbolId) -> bool {
        self.language.symbol(symbol).is_some_and(|info| {
            matches!(info.role, SymbolRole::NonTerminal | SymbolRole::Auxiliary)
        })
    }

    pub(in crate::parse::recovery) fn work(&self) -> Work<'a> {
        self.work
    }

    pub(in crate::parse::recovery) fn floor_of(&self, head: Head) -> Option<StackId> {
        self.floor(head)
    }

    pub(in crate::parse::recovery) fn record_step(
        &mut self,
        head: &mut Head,
        step: Step,
    ) -> Result<(), Refusal> {
        self.record(head, step)
    }

    fn keyword_as_word(
        &self,
        input: &Input<'_, '_, '_>,
        head: Head,
        look: Observation,
    ) -> Option<Token> {
        let floor = self.floor(head);
        let mut entries = std::iter::successors(Some(head.stack), |&id| {
            self.arena.stack(id).parent.filter(|_| Some(id) != floor)
        })
        .map(|id| {
            let value = self.arena.stack(id).value;
            (value.flags & FLAG_EXTRA == 0).then_some((value.state, value.public))
        });
        let live = crate::parse::input::KeywordStack {
            origin: look.origin,
            pos: head.cursor.pos,
            entries: &mut entries,
        };
        let state = self.arena.stack(head.stack).value.state;
        input.keyword_as_word(look.receiver, state, look.token, Some(live))
    }

    fn returned_unit(&self, head: Head, top: StackValue) -> Option<(StateId, SymbolId)> {
        if !top.is_error_node || top.flags & FLAG_EXTRA == 0 || head.in_extra() {
            return None;
        }
        let unit = self.arena.stack(self.arena.stack(head.stack).parent?);
        let value = unit.value;
        if value.state != top.state
            || value.flags & (FLAG_EXTRA | FLAG_MISSING) != 0
            || value.span.0 >= value.span.1
            || value.span.1 != top.span.0
            || top.span.1 != head.cursor.pos
        {
            return None;
        }
        let mut cursor = head.cursor;
        let mut journal = head.journal;
        let mut quote = None;
        loop {
            self.work.tick(head.cursor.pos as usize)?;
            let ret = self.arena.journal(journal?);
            let Step::Return {
                popped: 0,
                span,
                caller_state,
                ..
            } = ret.step
            else {
                return None;
            };
            let skip = self.arena.journal(ret.parent?);
            let Step::Skip {
                look, extra: false, ..
            } = skip.step
            else {
                return None;
            };
            if caller_state != top.state
                || span != (top.span.0, cursor.pos)
                || look.after != cursor
                || look.token.end != cursor.pos
                || look.token.start < span.0
                || look.token.start >= span.1
                || !self.is_quote_terminal(look.token.symbol)
                || quote.is_some_and(|prior| prior != look.token.symbol)
            {
                return None;
            }
            if look.token.start == span.0 {
                break;
            }
            cursor.pos = look.token.start;
            quote = Some(look.token.symbol);
            journal = skip.parent;
        }
        let caller = self.arena.stack(unit.parent?).value.state;
        Some((caller, value.symbol))
    }

    pub(in crate::parse::recovery) fn observe_with_origin(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
        origin_override: Option<PublicState>,
    ) -> Result<RecoveryOutcome, Refusal> {
        let position = head.cursor.pos;
        self.work.require(position as usize, 1)?;
        if matches!(head.phase, HeadPhase::Finished { .. } | HeadPhase::Halted)
            || head.look.is_some()
        {
            return Ok(RecoveryOutcome::Inadmissible);
        }
        let top = self.arena.stack(head.stack).value;
        let in_error = matches!(head.phase, HeadPhase::ErrorMode(_));
        let floor = self.floor(head);
        let head_sym = self
            .next_non_extra(Some(head.stack), floor, position)?
            .and_then(|(_, v)| (v.symbol != END).then_some(v.symbol));
        let origin = origin_override.unwrap_or(top.public);
        head.look = if in_error {
            if let Some(&(_, _, cached)) = self
                .error_obs_cache
                .iter()
                .rev()
                .find(|&&(c, s, _)| c == head.cursor && s == top.state)
            {
                cached
            } else {
                let obs =
                    input.symbolic_observation(top.state, head.cursor, head_sym, origin, true)?;
                if self.error_obs_cache.len() >= 64 {
                    self.error_obs_cache.clear();
                }
                self.error_obs_cache.push((head.cursor, top.state, obs));
                obs
            }
        } else {
            input.symbolic_observation(top.state, head.cursor, head_sym, origin, false)?
        };
        if matches!(head.phase, HeadPhase::Normal)
            && let Some(run) = head.look
            && run.substituted_tail(input.end_byte())
            && let Some((caller, unit)) = self.returned_unit(head, top)
        {
            let literal = input.completed_return_literal(head.cursor, run, caller, unit);
            self.work.require_checkpoint(position as usize)?;
            if let Some(look) = literal.filter(|look| self.is_closer_symbol(look.token.symbol)) {
                head.look = Some(look);
            }
        }
        if !matches!(
            head.phase,
            HeadPhase::ErrorMode(_) | HeadPhase::InExtraFrame { .. }
        ) {
            let has_action = !self.actions(top.state, head.look).is_empty()
                || head.look.is_some_and(|look| {
                    input
                        .action_for(top.state, top.public, look.token, Some(look.after))
                        .is_some()
                        || (look.at_end()
                            && crate::parse::actions::hidden_end_reduction(
                                self.language,
                                top.state,
                                head.cursor.pos,
                                input.control(),
                            )
                            .is_some())
                        || self.keyword_as_word(input, head, look).is_some()
                })
                || self.owned_error_unit_action(input, head)?.is_some();
            self.work.require_checkpoint(position as usize)?;
            head.phase = if has_action {
                HeadPhase::Normal
            } else {
                HeadPhase::PausedAtError
            };
        }
        Ok(RecoveryOutcome::Continue(head))
    }

    pub(in crate::parse::recovery) fn apply(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
        operator: Operator,
    ) -> Result<RecoveryOutcome, Refusal> {
        let position = head.cursor.pos;
        self.work.require(position as usize, 1)?;
        if matches!(head.phase, HeadPhase::Finished { .. } | HeadPhase::Halted) {
            return Ok(RecoveryOutcome::Inadmissible);
        }
        let top = self.arena.stack(head.stack).value;
        match operator {
            Operator::Observe => return self.observe_with_origin(input, head, None),
            Operator::ReclassifyWord => {
                let Some(look) = head.look else {
                    return Ok(RecoveryOutcome::Inadmissible);
                };
                let word = self.keyword_as_word(input, head, look);
                self.work.require_checkpoint(position as usize)?;
                let Some(word) = word else {
                    return Ok(RecoveryOutcome::Inadmissible);
                };
                head.look = Some(Observation {
                    token: word,
                    keyword_fallback: None,
                    ..look
                });
            }
            Operator::Reduce(action) => {
                if !self.reduce(input, &mut head, action)? {
                    return Ok(RecoveryOutcome::Inadmissible);
                }
            }
            Operator::Shift => {
                let Some(Action::Shift {
                    state: target,
                    extra,
                }) = self.resolved_action(input, head)?
                else {
                    return Ok(RecoveryOutcome::Inadmissible);
                };
                return self.apply_known_shift(head, target, extra);
            }
            Operator::Extra(extra) => {
                if !self.extra(input, &mut head, extra)? {
                    return Ok(RecoveryOutcome::Inadmissible);
                }
            }
            Operator::InsertMissing(symbol) => {
                if !self.apply_insert_missing(input, &mut head, top, symbol)? {
                    return Ok(RecoveryOutcome::Inadmissible);
                }
            }
            #[cfg(test)]
            Operator::ReturnToCaller(caller) => {
                if !self.return_to_caller_simple_core(&mut head, caller)? {
                    return Ok(RecoveryOutcome::Inadmissible);
                }
            }
            Operator::SkipUnit => {
                let Some(look) = head.look.filter(|look| !look.at_end()) else {
                    return Ok(RecoveryOutcome::Inadmissible);
                };
                let extra = matches!(
                    self.error_extra(top.state, look.token.symbol, look.token.start)?,
                    Some(ErrorExtra::Token)
                );
                let island = self.open_island(&mut head, look.token.start)?;
                self.record(&mut head, Step::Skip { look, island, extra })?;
                head.cursor = look.after;
                head.look = None;
            }
            Operator::Finish(finish) => return self.finish(input, head, finish),
        }
        Ok(RecoveryOutcome::Continue(head))
    }

    #[cfg(test)]
    fn return_to_caller_simple_core(
        &mut self,
        head: &mut Head,
        caller: StackId,
    ) -> Result<bool, Refusal> {
        let Some(look) = head.look else {
            return Ok(false);
        };
        let floor = self.floor_of(*head);
        let mut next = head.stack;
        let mut start = look.token.start;
        let mut pop_start = u32::MAX;
        let mut pop_end = 0u32;
        let mut weight = 0u32;
        let mut popped = 0;
        loop {
            self.work().require(head.cursor.pos as usize, 1)?;
            if Some(next) == floor {
                return Ok(false);
            }
            let node = self.arena.stack(next);
            let Some(parent) = node.parent else {
                return Ok(false);
            };
            popped += 1;
            start = start.min(node.value.span.0);
            if node.value.flags & FLAG_EXTRA == 0 {
                pop_start = pop_start.min(node.value.span.0);
                pop_end = pop_end.max(node.value.span.1);
                weight = weight.saturating_add(node.value.visible_weight);
            }
            if parent == caller {
                break;
            }
            next = parent;
        }
        if self
            .actions(self.arena.stack(caller).value.state, Some(look))
            .is_empty()
        {
            return Ok(false);
        }
        let span = if pop_start <= pop_end {
            (pop_start, pop_end)
        } else {
            (start, head.cursor.pos)
        };
        head.stack = caller;
        head.phase = self.frame_phase_of(*head);
        if !look.at_end() {
            head.look = None;
        }
        let caller_state = self.arena.stack(caller).value.state;
        let keep = self.arena.stack(caller).height;
        self.record_step(
            head,
            Step::Return {
                popped,
                span,
                weight,
                keep,
                caller_state,
            },
        )?;
        Ok(true)
    }

    fn apply_insert_missing(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: &mut Head,
        top: StackValue,
        symbol: SymbolId,
    ) -> Result<bool, Refusal> {
        let position = head.cursor.pos;
        let list = self.index.missing_candidates(
            self.language,
            top.state,
            self.work,
            position as usize,
        )?;
        self.work.require_checkpoint(position as usize)?;
        self.work.require(
            position as usize,
            list.len().checked_ilog2().map_or(1, |n| n as usize + 1),
        )?;
        if list.binary_search(&symbol).is_err() {
            return Ok(false);
        }
        let target = match crate::parse::actions::action(self.language, top.state, symbol) {
            Some(Action::Shift {
                state: target,
                extra: false,
            }) if target != top.state => Some(target),
            Some(Action::Deferred { decision }) => {
                let Some(actions) =
                    deferred_plan_actions(self.language, decision, position as usize, self.work)?
                else {
                    return Ok(false);
                };
                actions.iter().find_map(|&alt| match alt {
                    Action::Shift {
                        state: target,
                        extra: false,
                    } if target != top.state => Some(target),
                    _ => None,
                })
            }
            _ => None,
        };
        let Some(target) = target else {
            return Ok(false);
        };
        let at = position;
        let Some(after) = input.recovery_missing(head.cursor, symbol) else {
            self.work.require_checkpoint(at as usize)?;
            return Ok(false);
        };
        self.push_terminal(
            head,
            Token {
                symbol,
                start: at,
                end: at,
            },
            target,
            FLAG_MISSING | FLAG_HAS_ERROR,
            RECOVERY_COST.saturating_add(MISSING),
        )?;
        let from = head.cursor;
        self.record(
            head,
            Step::Missing {
                symbol,
                at,
                source: top.state,
                target,
                from,
                after,
                leaf_body: false,
            },
        )?;
        if head.cursor != after {
            head.look = None;
        }
        head.cursor = after;
        Ok(true)
    }

    pub(in crate::parse::recovery) fn actions(
        &self,
        state: StateId,
        look: Option<Observation>,
    ) -> &[Action] {
        look.map_or(&[], |look| {
            self.language.table.actions(state, look.token.symbol)
        })
    }

    pub(in crate::parse::recovery) fn deferred_actions(
        &self,
        state: StateId,
        look: Option<Observation>,
        at: u32,
    ) -> Result<Option<&'a [Action]>, Refusal> {
        let Some(look) = look else {
            return Ok(None);
        };
        let Some(Action::Deferred { decision }) =
            crate::parse::actions::action(self.language, state, look.token.symbol)
        else {
            return Ok(None);
        };
        deferred_plan_actions(self.language, decision, at as usize, self.work)
    }

    pub(in crate::parse::recovery) fn language(&self) -> &'a Language {
        self.language
    }

    /// Resolve the single action at `head`'s top state, including public-state keyword/alias
    /// dispatch (`input.action_for`) and `Action::Deferred` via `input.decide_owner`.
    /// Memoizes deferred decisions by immutable `(StackId, ProbeCursor, SymbolId)` so calling
    /// `resolved_action` before `apply` never triggers duplicate deferred recognitions.
    pub(in crate::parse::recovery) fn resolved_action(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: Head,
    ) -> Result<Option<Action>, Refusal> {
        self.resolved_action_with_path(input, head, None)
    }

    fn ends_in_insertion(&self, head: Head) -> Result<bool, Refusal> {
        let mut cursor = head.journal;
        while let Some(id) = cursor {
            self.work.require(head.cursor.pos as usize, 1)?;
            let entry = self.arena.journal(id);
            match entry.step {
                Step::Reduce { .. } => cursor = entry.parent,
                Step::Missing { at, .. } => return Ok(at == head.cursor.pos),
                _ => return Ok(false),
            }
        }
        Ok(false)
    }

    fn owned_error_unit_action(
        &mut self,
        input: &Input<'_, '_, '_>,
        head: Head,
    ) -> Result<Option<Action>, Refusal> {
        let Some(look) = head.look else {
            return Ok(None);
        };
        let top = self.arena.stack(head.stack).value;
        let floor = self.floor(head);
        let mut prefix = std::mem::take(&mut self.prefix_scratch);
        prefix.clear();
        let mut subject = None;
        let mut cur = Some(head.stack);
        while let Some(id) = cur {
            self.work.require(look.token.start as usize, 1)?;
            let node = self.arena.stack(id);
            if node.value.flags & FLAG_EXTRA == 0 {
                if subject.is_none() && Some(id) != floor {
                    subject = Some(node.value);
                }
                prefix.push((node.value.state, node.value.symbol));
            }
            if Some(id) == floor {
                break;
            }
            cur = node.parent;
        }
        let act = if let Some(subject) = subject {
            let act = crate::parse::actions::owned_error_unit(
                self.language,
                input,
                top.state,
                Token {
                    symbol: subject.symbol,
                    start: subject.span.0,
                    end: subject.span.1,
                },
                look.token,
                prefix.iter().copied(),
                input.control(),
                Phase::Recover,
            );
            self.work.require_checkpoint(head.cursor.pos as usize)?;
            act
        } else {
            None
        };
        self.prefix_scratch = prefix;
        Ok(act)
    }

    fn unit_reaches_caller(
        &self,
        input: &Input<'_, '_, '_>,
        head: Head,
        top: StackValue,
        look: Observation,
        action: Action,
    ) -> Result<bool, Refusal> {
        let floor = self.floor(head);
        let mut cur = Some(head.stack);
        let mut prefix = std::iter::from_fn(|| {
            let id = cur?;
            self.work.tick(look.token.start as usize)?;
            let node = self.arena.stack(id);
            cur = if Some(id) == floor { None } else { node.parent };
            Some(node.value)
        })
        .filter(|v| v.flags & FLAG_EXTRA == 0);
        let continues = match (prefix.next(), prefix.next()) {
            (Some(subject), Some(below)) => crate::parse::actions::caller_unit_continues(
                self.language,
                input,
                top.state,
                (below.state, below.public),
                action,
                Token {
                    symbol: subject.symbol,
                    start: subject.span.0,
                    end: subject.span.1,
                },
                look.token,
                prefix.map(|v| (v.state, v.public)),
                Phase::Recover,
            ),
            _ => true,
        };
        self.work.require_checkpoint(head.cursor.pos as usize)?;
        Ok(continues)
    }

    pub(in crate::parse::recovery) fn rejected_projection(
        &self,
        input: &Input<'_, '_, '_>,
        head: Head,
    ) -> Result<bool, Refusal> {
        let Some(look) = head.look else {
            return Ok(false);
        };
        let Some((_, top)) =
            self.next_non_extra(Some(head.stack), self.floor(head), look.token.start)?
        else {
            return Ok(false);
        };
        let &[action @ Action::Reduce { child_count: 1, .. }] = self.actions(top.state, Some(look))
        else {
            return Ok(false);
        };
        if !self
            .language
            .symbol(top.symbol)
            .is_some_and(|info| !info.visible && info.role == SymbolRole::NonTerminal)
            || !crate::parse::actions::transparent_unit(self.language, action)
        {
            return Ok(false);
        }
        Ok(!self.unit_reaches_caller(input, head, top, look, action)?)
    }

    fn check_unit_continuation(
        &mut self,
        input: &Input<'_, '_, '_>,
        head: Head,
        top: StackValue,
        look: Observation,
        action: Action,
    ) -> Result<Option<Action>, Refusal> {
        if !matches!(action, Action::Reduce { child_count: 1, .. }) {
            return Ok(Some(action));
        }
        if self.unit_reaches_caller(input, head, top, look, action)? {
            Ok(Some(action))
        } else {
            self.owned_error_unit_action(input, head)
        }
    }

    pub(in crate::parse::recovery) fn resolved_action_with_path(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: Head,
        path: Option<&mut crate::parse::deferred::normal::Path>,
    ) -> Result<Option<Action>, Refusal> {
        let Some(look) = head.look else {
            return Ok(None);
        };
        let top = self.arena.stack(head.stack).value;
        let raw_action = input.action_for(top.state, top.public, look.token, Some(look.after));
        self.work.require_checkpoint(head.cursor.pos as usize)?;
        let initial = match raw_action {
            Some(a) => a,
            None => match self.owned_error_unit_action(input, head)? {
                Some(a) => a,
                None => return Ok(None),
            },
        };
        if let Some(follow) = crate::parse::actions::ReductionFollow::direct(
            self.language,
            top.state,
            initial,
            look.token,
        ) {
            let mut prefix = std::mem::take(&mut self.prefix_scratch);
            prefix.clear();
            let caller = self.walk_handle_children(
                head.stack,
                self.floor(head),
                follow.count,
                head.cursor.pos,
                |v, slot| {
                    if slot.is_some() {
                        prefix.push((v.state, v.symbol));
                    }
                },
            )?;
            let lost = caller.is_some_and(|id| {
                follow.loses_nested_receiver(
                    input,
                    self.arena.stack(id).value.state,
                    prefix.iter().rev().copied(),
                    Phase::Recover,
                )
            });
            self.prefix_scratch = prefix;
            self.work.require_checkpoint(head.cursor.pos as usize)?;
            return Ok((!lost).then_some(initial));
        }
        let Some(action) = self.check_unit_continuation(input, head, top, look, initial)? else {
            return Ok(None);
        };
        let Action::Deferred { decision } = action else {
            return Ok(Some(action));
        };
        let key = (head.stack, head.cursor, look.token.symbol);
        if path.is_none()
            && let Some(&cached) = self.deferred_cache.get(&key)
        {
            return Ok(cached);
        }
        let states = self.stack_to_states_core(head)?;
        let after_insertion =
            look.token.symbol == END && top.contained_err && self.ends_in_insertion(head)?;
        let outer_width = std::mem::replace(&mut input.repair_width, self.cohort_width);
        let selected = input.decide_owner(
            decision,
            crate::parse::deferred::ProbeToken {
                token: look.token,
                after: look.after,
                extras: 0,
            },
            &states,
            path,
            after_insertion,
        );
        input.repair_width = outer_width;
        self.work.require_checkpoint(head.cursor.pos as usize)?;
        if self.deferred_cache.len() >= DEFERRED_CACHE_CAP {
            self.deferred_cache.clear();
        }
        self.deferred_cache.insert(key, selected);
        Ok(selected)
    }

    fn reduce(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: &mut Head,
        action: Action,
    ) -> Result<bool, Refusal> {
        if !matches!(action, Action::Reduce { .. }) {
            return Ok(false);
        }
        let top = self.arena.stack(head.stack).value;
        let at = head.cursor.pos;
        let actions = self.actions(top.state, head.look);
        self.work.require(at as usize, actions.len())?;
        if !actions.contains(&action) && self.resolved_action(input, *head)? != Some(action) {
            return Ok(false);
        }
        let contested = self.contested;
        self.apply_reduce_core(head, action, false, contested)
    }

    fn collect_frame_tail(
        &mut self,
        stack: StackId,
        base: StackId,
        at: u32,
    ) -> Result<Option<StackId>, Refusal> {
        self.tail.clear();
        let mut next = stack;
        while next != base {
            self.work.require(at as usize, 1)?;
            let node = self.arena.stack(next);
            let Some(parent) = node.parent else {
                return Ok(None);
            };
            self.tail.push(node.value);
            next = parent;
        }
        Ok(self.arena.stack(base).parent)
    }

    fn push_tail_onto(
        &mut self,
        mut stack: StackId,
        rebind: Option<(StateId, PublicState, u8, bool)>,
    ) -> Result<StackId, Refusal> {
        let tail = std::mem::take(&mut self.tail);
        let res = (|| {
            for &entry in tail.iter().rev() {
                let value = match rebind {
                    Some((state, public, extra_flag, zero_err)) => StackValue {
                        state,
                        public,
                        flags: entry.flags | extra_flag,
                        err_cost: if zero_err { 0 } else { entry.err_cost },
                        ..entry
                    },
                    None => entry,
                };
                stack = self.arena.push_stack(Some(stack), value)?;
            }
            Ok(stack)
        })();
        self.tail = tail;
        res
    }

    fn enter_extra(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: &mut Head,
        top: StackValue,
        at: u32,
        error_entry: Option<StateId>,
    ) -> Result<bool, Refusal> {
        let target = match self.resolved_action(input, *head)? {
            Some(Action::Shift {
                state: target,
                extra: true,
            }) => target,
            _ => match error_entry {
                Some(target) => target,
                None => return Ok(false),
            },
        };
        if target == top.state {
            return Ok(false);
        }
        self.push_initial_frame(head, target, top.public, at)?;
        self.record(head, Step::EnterExtra(target))?;
        Ok(true)
    }

    fn leave_extra(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: &mut Head,
        at: u32,
    ) -> Result<bool, Refusal> {
        let Some(frame) = head.frame.map(|id| self.frames[id]) else {
            return Ok(false);
        };
        if self.resolved_action(input, *head)? != Some(Action::Accept)
            || self.arena.stack(head.stack).depth_non_extra
                != self.arena.stack(frame.base).depth_non_extra + 1
        {
            return Ok(false);
        }
        let Some(caller) = self.collect_frame_tail(head.stack, frame.base, at)? else {
            return Ok(false);
        };
        let value = self.arena.stack(caller).value;
        head.stack =
            self.push_tail_onto(caller, Some((value.state, value.public, FLAG_EXTRA, true)))?;
        head.frame = frame.previous;
        head.phase = frame.saved_phase;
        self.record(head, Step::LeaveExtra)?;
        Ok(true)
    }

    fn dissolve_extras(&mut self, head: &mut Head, at: u32) -> Result<bool, Refusal> {
        if head.frame.is_none() {
            return Ok(false);
        }
        let mut count = 0usize;
        while let Some(frame_id) = head.frame {
            let frame = self.frames[frame_id];
            let Some(caller) = self.collect_frame_tail(head.stack, frame.base, at)? else {
                return Ok(false);
            };
            head.stack = self.push_tail_onto(caller, None)?;
            head.frame = frame.previous;
            count += 1;
        }
        // Keep `head.look` intact (typically END) so the outer stack immediately recovers on it.
        head.phase = HeadPhase::PausedAtError;
        self.record(head, Step::DissolveExtras(count))?;
        Ok(true)
    }

    fn extra(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        head: &mut Head,
        direction: Extra,
    ) -> Result<bool, Refusal> {
        let top = self.arena.stack(head.stack).value;
        let at = head.cursor.pos;
        let ok = match direction {
            Extra::Enter => self.enter_extra(input, head, top, at, None)?,
            Extra::EnterAt(entry) => self.enter_extra(input, head, top, at, Some(entry))?,
            Extra::Leave => self.leave_extra(input, head, at)?,
            Extra::Dissolve => return self.dissolve_extras(head, at),
        };
        if ok {
            head.look = None;
        }
        Ok(ok)
    }

    fn record(&mut self, head: &mut Head, step: Step) -> Result<(), Refusal> {
        head.journal = Some(
            self.arena
                .push_journal(head.journal, head.cursor.pos, step)?,
        );
        Ok(())
    }

    fn push_terminal(
        &mut self,
        head: &mut Head,
        token: Token,
        target: StateId,
        flags: u8,
        err_cost: u32,
    ) -> Result<(), Refusal> {
        let top = self.arena.stack(head.stack).value;
        let public = if flags & FLAG_EXTRA != 0 {
            top.public
        } else {
            self.language
                .public_states
                .transition(top.public, token.symbol)
        };
        head.stack = self.arena.push_stack(
            Some(head.stack),
            StackValue {
                state: target,
                public,
                symbol: token.symbol,
                span: (token.start, token.end),
                flags,
                visible_weight: if flags & FLAG_EXTRA != 0 {
                    0
                } else {
                    u32::from(self.language.is_visible(token.symbol))
                },
                contained_err: flags & FLAG_HAS_ERROR != 0,
                err_cost,
                is_error_node: false,
                empty_end: (flags & FLAG_MISSING == 0 && token.start == token.end)
                    .then_some(token.end),
            },
        )?;
        Ok(())
    }

    fn floor(&self, head: Head) -> Option<StackId> {
        match head.phase {
            HeadPhase::InExtraFrame { frame_base, .. } => Some(frame_base),
            _ => head.frame.map(|frame| self.frames[frame].base),
        }
    }

    pub(in crate::parse::recovery) fn frame_phase_of(&self, head: Head) -> HeadPhase {
        self.frame_phase(head)
    }

    fn frame_phase(&self, head: Head) -> HeadPhase {
        match head.frame.map(|index| self.frames[index]) {
            None => HeadPhase::Normal,
            Some(frame) => HeadPhase::InExtraFrame {
                frame_base: frame.base,
                saved_island: active_island(frame.saved_phase),
            },
        }
    }

    fn open_island(&mut self, head: &mut Head, at: u32) -> Result<IslandId, Refusal> {
        if let HeadPhase::ErrorMode(island) = head.phase {
            return Ok(island);
        }
        let enclosing = match head.phase {
            HeadPhase::InExtraFrame { saved_island, .. } => saved_island,
            _ => None,
        };
        let island = self.arena.push_island(enclosing, at)?;
        head.phase = HeadPhase::ErrorMode(island);
        Ok(island)
    }

    fn finish(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
        finish: Finish,
    ) -> Result<RecoveryOutcome, Refusal> {
        self.work.require_checkpoint(head.cursor.pos as usize)?;
        Ok(match finish {
            Finish::Accept
                if head.frame.is_none()
                    && head.look.is_some_and(Observation::at_end)
                    && self.resolved_action(input, head)? == Some(Action::Accept)
                    && self.arena.stack(head.stack).depth_non_extra == 2 =>
            {
                head.phase = HeadPhase::Finished { eof_halt: false };
                RecoveryOutcome::CompleteDocument(head)
            }
            Finish::Halt if head.look.is_some_and(Observation::at_end) => {
                head.phase = HeadPhase::Finished { eof_halt: true };
                RecoveryOutcome::HaltedForest(head)
            }
            _ => RecoveryOutcome::Inadmissible,
        })
    }
}

fn base_value(state: StateId, public: PublicState, at: u32) -> StackValue {
    StackValue::base(state, public, at)
}

fn active_island(phase: HeadPhase) -> Option<IslandId> {
    match phase {
        HeadPhase::ErrorMode(island) => Some(island),
        HeadPhase::InExtraFrame { saved_island, .. } => saved_island,
        _ => None,
    }
}
