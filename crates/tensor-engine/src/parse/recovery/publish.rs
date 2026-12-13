//! Materialize the winning recovery history or fallback error structure into the
//! driver's tree builder. This is the only module in `recovery/` that touches
//! `Builder`, `Entry`, and `frames::StackOps`.

mod attach;

pub(in crate::parse) use attach::{attach, hold_repeated_entry, tail};

use super::eof::{ExhaustedOutcome, resolve_exhausted_layout};
use super::facts::{State, Unit, error_leaf_symbol, summarize};
use super::machine::{
    Head, HeadPhase, IslandId, Machine, ObsOrigin, Observation, StackValue, Step, extract_steps,
};
use super::session::PreparedPlan;
use crate::control::{Control, Phase, Refusal, Work};
use crate::language::{END, ERROR, Language, SymbolId};
use crate::lexer::Token;
use crate::parse::builder::{Builder, NONE};
use crate::parse::deferred::{ProbeCursor, ProbeToken, normal};
use crate::parse::frames::StackOps;
use crate::parse::input::Input;
use crate::parse::provenance::{self, ObservedToken, Reduction};
use crate::parse::{Building, Entry, Stepped, build_reduction};
use crate::table::{Action, StateId};
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR, FLAG_MISSING};
use attach::{apply_abort_reductions, tick_recovery};

enum IslandItem {
    Unit(Unit),
    Parsed(Entry),
}

#[derive(Default)]
struct IslandReplay {
    pending: Option<(IslandId, Vec<IslandItem>)>,
    stack: Vec<Option<(IslandId, Vec<IslandItem>)>>,
}

pub(in crate::parse) struct Publication<'a, 's, 'l, 'i, 'c> {
    pub(in crate::parse) language: &'l Language,
    pub(in crate::parse) builder: &'a mut Builder,
    pub(in crate::parse) stack: &'a mut Vec<Entry>,
    pub(in crate::parse) frames: &'a mut Vec<usize>,
    pub(in crate::parse) input: &'a mut Input<'s, 'i, 'c>,
    pub(in crate::parse) pos: &'a mut u32,
}

impl<'l, 'c> Publication<'_, '_, 'l, '_, 'c> {
    pub(super) fn replay(
        self,
        machine: &Machine<'_>,
        winner: Head,
        normal_path: normal::Path,
    ) -> Result<bool, Refusal> {
        let control = self.input.control();
        let work = Work::new(control, Phase::Recover);
        let at = winner.cursor.pos;
        let steps = extract_steps(machine, winner, work)?;
        let eof_halt = match winner.phase {
            HeadPhase::Finished { eof_halt } => Some(eof_halt),
            _ => None,
        };
        let final_end = if eof_halt == Some(true) {
            winner
                .look
                .map_or_else(|| self.input.end_byte(), |look| look.token.end)
                .max(at)
        } else {
            winner.look.map_or(at, |look| look.token.end).max(at)
        };
        self.replay_steps_slice(&steps, winner.cursor, final_end, eof_halt, normal_path)
    }

    pub(super) fn replay_prepared(self, plan: PreparedPlan) -> Result<bool, Refusal> {
        self.replay_steps_slice(
            &plan.steps,
            plan.final_cursor,
            plan.final_end,
            plan.eof_halt,
            plan.normal_path,
        )
    }

    /// Apply post-abort lexical reductions and exhausted-layout fallback when
    /// recovery either failed to seed or finished without a surviving plan.
    pub(super) fn recover_on_abort(
        mut self,
        source: &[u8],
        actual: Option<ObservedToken>,
        at_end: bool,
    ) -> bool {
        if !apply_abort_reductions(
            self.language,
            self.builder,
            self.stack,
            self.frames,
            self.input,
            *self.pos,
            at_end,
        ) {
            return false;
        }
        if actual.is_none()
            && self.frames.is_empty()
            && let Ok(Some(resumed)) = self.try_exhausted_layout(source)
        {
            return resumed;
        }
        false
    }

    fn flush_pending_island(
        &mut self,
        pending_island: &mut Option<(IslandId, Vec<IslandItem>)>,
    ) -> bool {
        match pending_island.take() {
            Some((_, items)) => self.wrap_island_items(self.stack.len(), &items),
            None => true,
        }
    }

    fn run_steps(
        &mut self,
        steps: &[Step],
        mut islands: Option<&mut IslandReplay>,
        work: Work<'_>,
    ) -> Result<bool, Refusal> {
        let mut frames = self.frames.to_vec();
        for &step in steps {
            work.require(*self.pos as usize, 1)?;
            if !self.apply_step(step, &mut frames, islands.as_deref_mut(), work)? {
                return Ok(false);
            }
        }
        *self.frames = frames;
        Ok(true)
    }

    fn replay_steps_slice(
        mut self,
        steps: &[Step],
        final_cursor: ProbeCursor,
        final_end: u32,
        eof_halt: Option<bool>,
        normal_path: normal::Path,
    ) -> Result<bool, Refusal> {
        let control = self.input.control();
        let work = Work::new(control, Phase::Recover);
        let at = final_cursor.pos;
        work.require(at as usize, self.frames.len())?;
        let mut islands = IslandReplay::default();
        if !self.run_steps(steps, Some(&mut islands), work)? {
            return Ok(false);
        }
        if let Some((_, items)) = islands.pending.take() {
            if !self.wrap_island_items(self.stack.len(), &items) {
                return Ok(false);
            }
            if eof_halt == Some(true) {
                self.builder.open_error = self
                    .stack
                    .last()
                    .filter(|entry| self.builder.node(entry.node).symbol == ERROR)
                    .map(|entry| entry.node);
            }
        }
        self.input.recovery_commit(final_cursor);
        self.input.normal_path = normal_path;
        *self.pos = at;
        if let Some(eof_halt) = eof_halt {
            if !eof_halt {
                self.input.recovery_accepted = true;
            } else {
                self.input.recovery_final_at = Some(at);
                *self.pos = final_end.max(*self.pos).max(at);
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn summarize_states(&self) -> Option<Vec<State>> {
        summarize(
            self.language,
            self.builder,
            self.stack,
            self.input.control(),
        )
    }

    fn wrap_island_items(&mut self, keep: usize, items: &[IslandItem]) -> bool {
        self.wrap_island(keep, items, None)
    }

    fn wrap_island(
        &mut self,
        keep: usize,
        items: &[IslandItem],
        return_span: Option<(u32, u32)>,
    ) -> bool {
        let Some(top) = keep.checked_sub(1).and_then(|index| self.stack.get(index)) else {
            return false;
        };
        let state = top.state;
        let height = self.stack.len();
        if !self
            .input
            .charge(Phase::Recover, *self.pos, height.saturating_sub(keep))
        {
            return false;
        }
        enum Resolved {
            Leaf(SymbolId, Unit),
            Node(Entry),
        }
        let mut resolved = Vec::with_capacity(items.len());
        for item in items {
            match *item {
                IslandItem::Unit(unit) => {
                    if !self.input.charge(Phase::Recover, unit.token.start, 1) {
                        return false;
                    }
                    let symbol = error_leaf_symbol(self.language, self.input, state, &unit);
                    if self.input.refused() {
                        return false;
                    }
                    resolved.push(Resolved::Leaf(symbol, unit));
                }
                IslandItem::Parsed(entry) => resolved.push(Resolved::Node(entry)),
            }
        }
        let control = self.input.control();
        if !discard_trailing_prefix(self.language, self.builder, self.stack, keep, control) {
            return false;
        }
        let mut nodes: Vec<_> = self
            .stack
            .drain(keep..)
            .map(|e| (e.node, e.extra))
            .collect();
        for item in resolved {
            match item {
                Resolved::Leaf(symbol, unit) => {
                    nodes.push(build_unit_leaf(self.language, self.builder, symbol, unit));
                }
                Resolved::Node(entry) => nodes.push((entry.node, entry.extra)),
            }
        }
        attach::attach_island(
            self.language,
            self.builder,
            self.stack,
            state,
            nodes,
            self.input,
            return_span,
        )
        .is_some()
    }

    fn apply_skip_step(
        &mut self,
        look: Observation,
        island: IslandId,
        extra: bool,
        islands: Option<&mut IslandReplay>,
        work: Work<'_>,
    ) -> Result<bool, Refusal> {
        let unit = Unit {
            token: look.token,
            after: look.after,
            extra,
            origin: look.origin,
        };
        if let Some(islands) = islands {
            if let Some((active, items)) = islands.pending.as_mut()
                && *active == island
            {
                items.push(IslandItem::Unit(unit));
            } else {
                if !self.flush_pending_island(&mut islands.pending) {
                    return Ok(false);
                }
                islands.pending = Some((island, vec![IslandItem::Unit(unit)]));
            }
            *self.pos = (*self.pos).max(look.token.end);
            return Ok(tick_recovery(self.input.control(), *self.pos));
        }
        let applied = self.wrap_island_items(self.stack.len(), &[IslandItem::Unit(unit)]);
        if applied {
            *self.pos = look.after.pos;
            if !tick_recovery(self.input.control(), *self.pos) {
                return Ok(false);
            }
        }
        work.require_checkpoint(*self.pos as usize)?;
        Ok(applied)
    }

    fn apply_builder_step(&mut self, step: Step, frames: &mut Vec<usize>) -> Result<bool, Refusal> {
        let control = self.input.control();
        let origin = provenance::current(self.stack);
        let mut building = Building {
            language: self.language,
            builder: self.builder,
            stack: self.stack,
            frames,
            pos: *self.pos,
            lookahead_origin: origin,
            control,
        };
        Ok(match step {
            Step::Shift {
                look,
                target,
                extra,
            } => {
                let Some(caller) = building.stack.last() else {
                    return Ok(false);
                };
                if !tick_recovery(control, *self.pos) {
                    return Ok(false);
                }
                building.shift(
                    caller.state,
                    target,
                    extra,
                    ObservedToken {
                        token: look.token,
                        origin: look.origin,
                    },
                );
                *self.pos = look.token.end;
                true
            }
            Step::Reduce {
                action,
                at,
                origin,
                provisional,
                contested,
                ..
            } => {
                build_reduction(
                    self.language,
                    building.builder,
                    building.stack,
                    building.frames,
                    at,
                    Reduction {
                        action,
                        contested,
                        provisional,
                        completion: origin,
                    },
                    control,
                ) && tick_recovery(control, at)
            }
            Step::EnterExtra(target) => {
                let base = building.depth();
                building.frames().push(base);
                building.enter(target);
                true
            }
            Step::LeaveExtra => {
                let Some(base) = building.frames().pop() else {
                    return Ok(false);
                };
                building.root(base).is_ok() && matches!(building.leave(base), Stepped::Left)
            }
            Step::DissolveExtras(count) => {
                for _ in 0..count {
                    if control
                        .is_some_and(|c| !c.charge(Phase::Recover, *self.pos, building.stack.len()))
                    {
                        return Ok(false);
                    }
                    let Some(base) = building.frames().pop() else {
                        return Ok(false);
                    };
                    if base >= building.stack.len() {
                        return Ok(false);
                    }
                    building.stack.remove(base);
                }
                true
            }
            Step::Missing {
                symbol, at, target, ..
            } => {
                if !tick_recovery(control, at) {
                    return Ok(false);
                }
                let Some(source) = building.stack.last().map(|top| top.state) else {
                    return Ok(false);
                };
                let node = building.builder.missing(symbol, at);
                building.builder.states(node, source, target);
                let public_state = provenance::record(
                    self.language,
                    building.builder,
                    building.stack,
                    node,
                    symbol,
                );
                building.stack.push(Entry {
                    state: target,
                    public_state,
                    node,
                    extra: false,
                });
                true
            }
            Step::Skip { .. } | Step::Return { .. } => {
                unreachable!(
                    "Step::Skip and Step::Return return early in apply_step before builder execution"
                )
            }
        })
    }

    fn apply_step(
        &mut self,
        step: Step,
        frames: &mut Vec<usize>,
        mut islands: Option<&mut IslandReplay>,
        work: Work<'_>,
    ) -> Result<bool, Refusal> {
        let mut leave_base = None;
        match step {
            Step::Skip {
                look,
                island,
                extra,
            } => return self.apply_skip_step(look, island, extra, islands, work),
            Step::Return { popped, span, .. } => {
                let items = islands
                    .and_then(|i| i.pending.take())
                    .map_or_else(Vec::new, |(_, u)| u);
                let Some(keep) = self.stack.len().checked_sub(popped) else {
                    return Ok(false);
                };
                let applied = self.wrap_island(keep, &items, items.is_empty().then_some(span))
                    && tick_recovery(self.input.control(), *self.pos);
                work.require_checkpoint(*self.pos as usize)?;
                return Ok(applied);
            }
            Step::EnterExtra(_)
                if islands
                    .as_deref()
                    .is_some_and(|i| i.pending.is_some() || !i.stack.is_empty()) =>
            {
                if let Some(islands) = islands.as_deref_mut() {
                    islands.stack.push(islands.pending.take());
                }
            }
            Step::LeaveExtra if islands.as_deref().is_some_and(|i| !i.stack.is_empty()) => {
                if let Some(islands) = islands.as_deref_mut()
                    && !self.flush_pending_island(&mut islands.pending)
                {
                    return Ok(false);
                }
                leave_base = frames.last().copied();
            }
            Step::DissolveExtras(_) if islands.as_deref().is_some_and(|i| !i.stack.is_empty()) => {
                if let Some(islands) = islands.as_deref_mut() {
                    if !self.flush_pending_island(&mut islands.pending) {
                        return Ok(false);
                    }
                    for saved in islands.stack.drain(..).flatten() {
                        if !self.wrap_island_items(self.stack.len(), &saved.1) {
                            return Ok(false);
                        }
                    }
                }
            }
            _ => {
                if let Some(islands) = islands.as_deref_mut()
                    && !self.flush_pending_island(&mut islands.pending)
                {
                    return Ok(false);
                }
            }
        }
        let applied = self.apply_builder_step(step, frames)?;
        work.require_checkpoint(*self.pos as usize)?;
        if applied
            && matches!(step, Step::LeaveExtra)
            && let Some(islands) = islands
            && !islands.stack.is_empty()
        {
            islands.pending = islands.stack.pop().flatten();
            if islands.stack.is_empty()
                && let (Some(base), Some((_, items))) = (leave_base, islands.pending.as_mut())
                && base <= self.stack.len()
            {
                for entry in self.stack.drain(base..) {
                    items.push(IslandItem::Parsed(entry));
                }
            }
        }
        Ok(applied)
    }

    fn is_exhausted_layout_top(&self, top: StackValue, cursor: ProbeCursor) -> bool {
        self.input.is_exhausted_layout_end(
            top.state,
            top.symbol,
            top.flags & FLAG_EXTRA != 0,
            top.contained_err,
            top.span,
            cursor,
        )
    }

    fn probe_error_observation(
        &mut self,
        top: StackValue,
        cursor: ProbeCursor,
        scanner_exhausted: Option<bool>,
        work: Work<'_>,
    ) -> Result<(Option<Observation>, bool), Refusal> {
        let observed = self.input.symbolic_observation(
            top.state,
            cursor,
            (top.symbol != END).then_some(top.symbol),
            top.public,
            true,
        )?;
        let layout_error_exhausted = is_layout_error_exhausted(
            self.language,
            self.input,
            top.state,
            cursor,
            observed,
            scanner_exhausted,
        );
        work.require_checkpoint(cursor.pos as usize)?;
        Ok((observed, layout_error_exhausted))
    }

    fn seed_end_probe(
        &mut self,
        top: StackValue,
        from: ProbeCursor,
        after: ProbeCursor,
    ) -> Result<Option<Observation>, Refusal> {
        self.input.seed_probe_observation(
            top.state,
            from,
            ProbeToken {
                token: Token {
                    symbol: END,
                    start: after.pos,
                    end: after.pos,
                },
                after,
                extras: 0,
            },
            top.public,
        )
    }

    fn seed_unobserved_lookahead(
        &mut self,
        machine: &Machine<'_>,
        head: &mut Head,
        top: StackValue,
        work: Work<'_>,
    ) -> Result<(), Refusal> {
        // Exact match to `recover_versions_look::{initial_look, unobserved}`: probe the
        // error-mode observation cascade first so scanner-owned unclosed quotes can observe
        // layout/line tokens (e.g. YAML `_bl` at line break), while rejecting layout `ERROR`
        // runs that cannot start a real atom and seeding `END` at EOF / scanner exhaustion.
        let scanner_exhausted = self.input.scanner_end_at(head.cursor).is_some();
        let (observed, layout_error_exhausted) =
            self.probe_error_observation(top, head.cursor, Some(scanner_exhausted), work)?;
        let preserve_raw_error = layout_error_exhausted
            && !scanner_exhausted
            && !self.input.scanner_owns_recovery()
            && observed.is_some_and(|look| {
                look.token.symbol == ERROR
                    && look.token.end > look.token.start
                    && look.token.end > head.cursor.pos
            });
        if is_usable_observation(
            self.input,
            head.cursor,
            observed,
            layout_error_exhausted && !preserve_raw_error,
        ) && let Some(look) = observed
        {
            set_head_look(machine, head, top.state, look);
        } else if layout_error_exhausted
            || self.input.separator_end(head.cursor.pos) >= self.input.end_byte()
            || self.input.scanner_owns_recovery()
        {
            let skipped = self.input.separator_end(head.cursor.pos);
            let at = if skipped >= self.input.end_byte() {
                self.input.end_byte()
            } else {
                head.cursor.pos
            };
            let after = ProbeCursor {
                pos: at,
                ..head.cursor
            };
            if let Some(look) = self.seed_end_probe(top, head.cursor, after)? {
                set_head_look(machine, head, top.state, look);
            }
        }
        Ok(())
    }

    pub(super) fn seed_with_lookahead<'m>(
        &mut self,
        actual: Option<ObservedToken>,
    ) -> Result<Option<(Machine<'m>, Head)>, Refusal>
    where
        'l: 'm,
        'c: 'm,
    {
        let Some((machine, mut head)) = self.seed()? else {
            return Ok(None);
        };
        let work = Work::new(self.input.control(), Phase::Recover);
        let top = machine.arena.stack(head.stack).value;
        if let Some(obs) = actual {
            if let Some(look) = self.input.seed_observation(top.state, head.cursor, obs)? {
                head.look = Some(look);
                // The driver already rejected `actual` (including `Deferred` and public-state
                // rejections), so recovery always begins paused at this failure (`recover_versions_entry.rs:180`).
                head.phase = HeadPhase::PausedAtError;
            }
        } else if self.is_exhausted_layout_top(top, head.cursor)
            && let Some(look) = self.seed_end_probe(top, head.cursor, head.cursor)?
        {
            head.look = Some(look);
            head.phase = HeadPhase::PausedAtError;
        } else {
            self.seed_unobserved_lookahead(&machine, &mut head, top, work)?;
        }
        Ok(Some((machine, head)))
    }

    fn apply_exhausted_outcome(
        &mut self,
        machine: &Machine<'_>,
        outcome: ExhaustedOutcome,
        work: Work<'_>,
    ) -> Result<bool, Refusal> {
        match outcome {
            ExhaustedOutcome::PrefixHalt { head: done, after } => {
                let steps = extract_steps(machine, done, work)?;
                if !self.run_steps(&steps, None, work)? {
                    return Ok(false);
                }
                self.input.recovery_commit(after);
                self.input.recovery_final_at = Some(*self.pos);
                Ok(true)
            }
            ExhaustedOutcome::WrapAndResume {
                reductions,
                keep_non_extra,
                trim_top,
                cursor,
            } => {
                if !self.apply_potential_reductions(reductions) {
                    return Ok(false);
                }
                if trim_top > 0 {
                    let new_len = self.stack.len().saturating_sub(trim_top);
                    self.stack.truncate(new_len);
                }
                let keep = keep_index_for_non_extra(self.stack, keep_non_extra);
                if !self.wrap_island_items(keep, &[]) {
                    return Ok(false);
                }
                self.input.recovery_commit(cursor);
                *self.pos = cursor.pos;
                Ok(true)
            }
            ExhaustedOutcome::ReduceAndHalt { reductions } => {
                if !self.apply_potential_reductions(reductions) {
                    return Ok(false);
                }
                self.input.recovery_final_at = Some(*self.pos);
                Ok(false)
            }
            ExhaustedOutcome::NormalizedHalt => {
                let _ = apply_abort_reductions(
                    self.language,
                    self.builder,
                    self.stack,
                    self.frames,
                    self.input,
                    *self.pos,
                    true,
                );
                Ok(false)
            }
            ExhaustedOutcome::NormalizedWrapAndResume { cursor } => {
                if !apply_abort_reductions(
                    self.language,
                    self.builder,
                    self.stack,
                    self.frames,
                    self.input,
                    *self.pos,
                    true,
                ) || !self.wrap_island_items(1, &[])
                {
                    return Ok(false);
                }
                self.input.recovery_commit(cursor);
                *self.pos = cursor.pos;
                Ok(true)
            }
        }
    }

    /// Native scanner/layout exhaustion handling (`exhausted_prefix`, `exhausted_document`,
    /// `exhausted_line_forest`, `exhausted_quote_caller`) when the driver observes `None`
    /// before EOF and error-mode observation yields an exhausted layout `ERROR` or `None`.
    pub(super) fn try_exhausted_layout(&mut self, source: &[u8]) -> Result<Option<bool>, Refusal> {
        let work = Work::new(self.input.control(), Phase::Recover);
        if !self.frames.is_empty() || *self.pos >= self.input.end_byte() {
            return Ok(None);
        }
        let Some((mut machine, head)) = self.seed()? else {
            return Ok(None);
        };
        let top = machine.arena.stack(head.stack).value;
        if self.is_exhausted_layout_top(top, head.cursor) {
            return Ok(None);
        }
        let (observed, layout_error_exhausted) =
            self.probe_error_observation(top, head.cursor, None, work)?;
        let scanner_eof_substituted = observed.is_some_and(|look| {
            look.token.symbol == END
                && matches!(
                    look.provenance,
                    ObsOrigin::ExternalScanner {
                        eof_substituted: true,
                        ..
                    }
                )
        });
        if !scanner_eof_substituted
            && is_usable_observation(self.input, head.cursor, observed, layout_error_exhausted)
        {
            return Ok(None);
        }
        let Some(outcome) =
            resolve_exhausted_layout(&mut machine, self.input, source, head, observed, work)?
        else {
            return Ok(None);
        };
        Ok(Some(self.apply_exhausted_outcome(&machine, outcome, work)?))
    }

    fn apply_potential_reductions(&mut self, reductions: Vec<Action>) -> bool {
        let control = self.input.control();
        for action in reductions {
            if !crate::parse::reduce(
                self.language,
                self.builder,
                self.stack,
                self.frames,
                *self.pos,
                Reduction::potential(action),
                control,
            ) {
                return false;
            }
        }
        true
    }

    pub(super) fn seed<'m>(&self) -> Result<Option<(Machine<'m>, Head)>, Refusal>
    where
        'l: 'm,
        'c: 'm,
    {
        let work = Work::new(self.input.control(), Phase::Recover);
        let cursor = self.input.recovery_start(*self.pos);
        let Some((base, entries)) = self.stack.split_first() else {
            return Ok(None);
        };
        let base = StackValue::base(base.state, base.public_state, 0);
        let (mut machine, mut head) = Machine::seed(self.language, work, cursor, base)?;
        let mut frame_iter = self.frames.iter().copied().peekable();
        for (offset, entry) in entries.iter().enumerate() {
            let stack_idx = offset + 1;
            work.require(cursor.pos as usize, 1)?;
            if frame_iter.peek() == Some(&stack_idx) {
                frame_iter.next();
                if entry.node != NONE {
                    return Ok(None);
                }
                machine.push_initial_frame(
                    &mut head,
                    entry.state,
                    entry.public_state,
                    cursor.pos,
                )?;
                continue;
            }
            if entry.node == NONE {
                return Ok(None);
            }
            let raw = self.builder.node(entry.node);
            let weight = self
                .builder
                .error_weight(self.language, entry.node, self.input.control());
            let empty_end = self
                .builder
                .empty_end(self.language, entry.node, self.input.control());
            work.require_checkpoint(cursor.pos as usize)?;
            head.stack = machine.arena.push_stack(
                Some(head.stack),
                StackValue {
                    state: entry.state,
                    public: entry.public_state,
                    symbol: raw.symbol,
                    span: (raw.start, raw.end),
                    flags: raw.flags | if entry.extra { FLAG_EXTRA } else { 0 },
                    visible_weight: weight,
                    contained_err: raw.symbol == ERROR
                        || raw.flags & (FLAG_HAS_ERROR | FLAG_MISSING) != 0,
                    err_cost: 0,
                    is_error_node: false,
                    empty_end,
                },
            )?;
        }
        if frame_iter.next().is_some() {
            return Ok(None);
        }
        Ok(Some((machine, head)))
    }
}

fn is_usable_observation(
    input: &Input<'_, '_, '_>,
    cursor: ProbeCursor,
    observed: Option<Observation>,
    layout_error_exhausted: bool,
) -> bool {
    !layout_error_exhausted
        && observed.is_some_and(|look| {
            look.token.symbol == END
                || look.token.end > cursor.pos
                || input.opens_heredoc(cursor, look.after)
        })
}

fn keep_index_for_non_extra(stack: &[Entry], keep_non_extra: usize) -> usize {
    let mut non_extra = 0usize;
    for (idx, entry) in stack.iter().enumerate() {
        if !entry.extra {
            non_extra += 1;
            if non_extra == keep_non_extra {
                return idx + 1;
            }
        }
    }
    1
}

fn set_head_look(machine: &Machine<'_>, head: &mut Head, top_state: StateId, look: Observation) {
    head.look = Some(look);
    head.phase = if machine.actions(top_state, head.look).is_empty() {
        HeadPhase::PausedAtError
    } else {
        machine.frame_phase_of(*head)
    };
}

fn is_layout_error_exhausted(
    language: &Language,
    input: &mut Input<'_, '_, '_>,
    top_state: StateId,
    cursor: ProbeCursor,
    observed: Option<Observation>,
    scanner_exhausted: Option<bool>,
) -> bool {
    observed.is_some_and(|look| {
        look.token.symbol == ERROR
            && language.scanner.has_layout()
            && (scanner_exhausted == Some(true)
                || !input.raw_atom(look.token.start)
                || input.separator_end(cursor.pos) != look.token.start
                || cursor.pos >= input.end_byte()
                || (scanner_exhausted.is_none() && input.scanner_end_at(cursor).is_some())
                || input
                    .recovery_token(top_state, cursor)
                    .is_some_and(|p| p.token.start == p.token.end))
    })
}

fn discard_trailing_prefix(
    language: &Language,
    builder: &mut Builder,
    stack: &[Entry],
    keep: usize,
    control: Option<&dyn Control>,
) -> bool {
    if keep < stack.len()
        && !language.public_states.is_empty()
        && let Some(error) = builder.trailing_error(language, stack[keep - 1].node, control)
    {
        builder
            .discard_unfinished_prefix(
                language,
                stack[keep..].iter().map(|entry| entry.node),
                builder.node(error).end,
                control,
            )
            .is_some()
    } else {
        true
    }
}

fn build_unit_leaf(
    language: &Language,
    builder: &mut Builder,
    symbol: SymbolId,
    unit: Unit,
) -> (u32, bool) {
    let node = builder.leaf(symbol, unit.token.start, unit.token.end, unit.extra);
    builder.states(node, 0, 0);
    provenance::discard(language, builder, node, symbol, unit.origin);
    if !unit.extra {
        builder.mark_skipped_unit(node);
    }
    (node, unit.extra)
}
