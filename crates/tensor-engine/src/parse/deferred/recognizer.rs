//! Tree-free recognizers, explicitly authorized by the W3 orchestrator exception.
//! There are <=16 initial readings per cell. Each carries only a private compiled
//! LR-state stack head, an exact scanner cursor and span-boundary bookkeeping;
//! no nodes/builders/trees are created. Nested decisions use the same cache and
//! an iterative work stack, never native recursion or another fork at that head.
//!
//! Memo keys include the exact cursor AND the complete interned caller stack.
//! Completed nonterminals also memoize their cursor/score/held-lookahead effect,
//! letting another suspended recognizer apply one goto instead of replaying it.
//! Without a complete-span summary, overlapping unresolved heads can still cost
//! O(n * unresolved nesting depth), Theta(n^2) at linearly growing nesting depth.
//! No linear/sub-ms claim is made for that shape. Runtime work shares the
//! explicit invocation allowance, including reductions with held lookahead.
//!
//! REACH LAW (sharing without changing results): an exploration consults its
//! caller stack only through the states of the entries it reads (actions at
//! heads, gotos after pops), relative depths, and identity comparisons among
//! its own readings, which all start on one stack. An outcome whose readings,
//! covers and nested decisions never read below depth `floor` is therefore
//! the outcome of every caller stack carrying the same states from the head
//! down to `floor` (`Cache::remember` / `Cache::recall`). Popping past the
//! bottom or meeting a pending ancestor (floor 0) is never shared. Evidence
//! (pre-change engine): moonbit `let c = p0 >= q0 - 8 && p1 <= q1 - 8 ...`
//! ran one nested exploration per distinct FULL stack, each new head id a
//! fresh key: 30 explorations at 2 terms, 1878 at 4, 165 ms at 6; that shape
//! is 58 of `perf_40k`'s 64 ms. The oracle keeps 2-6 versions there.
//!
//! ROUND LAW (token-synchronous readings): like the reference's versions,
//! every live reading shifts one token per round, and the round boundary is
//! where versions in one state join and identical readings meet (`winner`).
//! Whether a reading waits is judged against the others' round-START phase
//! (`Candidate::phase`). Judged against their current phase, the later-index
//! reading stepped in the very round an earlier one caught up, so a pair could
//! stay one token out of phase forever: it never joined at a shared state and
//! never met, and both walked to the end of input. Kotlin `perf_40k`: the
//! decision at `<` in `assertFailsWith<E> {` did 107k of the file's 108k
//! recognizer applies (Spark gdb counts), and `g<E>(1) { a }` never joined at
//! `{`, so it kept `binary_expression` where the oracle merges both versions in
//! state 16 and keeps the paused `call_expression`.

use super::super::facts::{State, visible_nodes};
use super::memo::{Static, roots, unit_state};
use super::{Control, DecisionCache, Phase, Probe, ProbeCursor, permit};
use crate::language::{Language, ProductionInfo, SymbolId};
use crate::table::{Action, StateId};

mod model;
mod rejected;
mod return_order;
mod returns;

pub(super) use model::Cache;
use model::{Candidate, Cover, Held, Key, Mark, PENDING, Step, Work};

struct ReduceInfo<'a> {
    production: &'a ProductionInfo,
    child_count: u16,
    from: u32,
    parent: u32,
    unit: bool,
    state: StateId,
    held: Held,
}

enum TrailingExtras {
    Empty,
    Inline { len: u8, items: [State; 4] },
    Heap(Vec<State>),
}

impl TrailingExtras {
    fn push(&mut self, state: State) {
        match self {
            Self::Empty => {
                *self = Self::Inline {
                    len: 1,
                    items: [state; 4],
                };
            }
            Self::Inline { len, items } => {
                let idx = usize::from(*len);
                if idx < items.len() {
                    items[idx] = state;
                    *len += 1;
                } else {
                    let mut v = Vec::with_capacity(8);
                    v.extend_from_slice(items);
                    v.push(state);
                    *self = Self::Heap(v);
                }
            }
            Self::Heap(v) => v.push(state),
        }
    }

    fn as_slice(&self) -> &[State] {
        match self {
            Self::Empty => &[],
            Self::Inline { len, items } => &items[..usize::from(*len)],
            Self::Heap(v) => v,
        }
    }
}

impl Candidate {
    fn apply(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        action: Action,
        contested: bool,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if !permit(control, Phase::Recognize, self.cursor.pos, 1) {
            return None;
        }
        let held = self.look?;
        if let Some(nodes) = self.progress {
            let work = crate::control::Work::new(control, Phase::Recognize);
            let added = match action {
                Action::Shift { extra: false, .. } => u32::from(language.is_visible(held.symbol)),
                _ => visible_nodes(language, action, work, self.cursor.pos)?,
            };
            self.progress = Some(nodes.saturating_add(added));
        }
        match action {
            Action::Shift {
                state,
                extra: false,
            } => {
                self.apply_shift(language, cache, held, state)?;
            }
            Action::Reduce {
                production,
                child_count,
            } => {
                self.apply_reduce(
                    language,
                    cache,
                    held,
                    (production, child_count),
                    contested,
                    control,
                )?;
            }
            // END completes the document; any other lookahead completes the
            // nonterminal extra this probe started in. Either reading is done.
            Action::Accept => {
                self.accepted = true;
                return Some(());
            }
            _ => return None,
        }
        self.tick().then_some(())
    }

    fn apply_shift(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        held: Held,
        state: StateId,
    ) -> Option<()> {
        self.head = cache.push(self.head, state)?;
        std::mem::swap(&mut self.last, &mut self.walk);
        self.walk.clear();
        std::mem::swap(&mut self.made_last, &mut self.made);
        self.made.clear();
        self.entry_last = Some(self.entry);
        self.entry = state;
        self.node = Some((held.symbol, 0));
        let roots = roots(language, held.symbol);
        self.shape = self
            .shape
            .zip(held.token)
            .zip(roots)
            .and_then(|((parent, token), cost)| {
                cache.shapes.push(
                    Some(parent),
                    State {
                        state,
                        symbol: held.symbol,
                        extra: false,
                        start: token.start,
                        end: token.end,
                        cost,
                        has_error: false,
                        empty_end: (token.start == token.end).then_some(token.end),
                    },
                )
            });
        self.forest = self
            .forest
            .zip(roots)
            .and_then(|(forest, roots)| forest.checked_add(i64::from(roots)));
        self.mark(held.before, self.score, held.extras, roots);
        self.cursor = held.after;
        self.look = None;
        self.empty_shift = held.token.is_some_and(|token| token.start == token.end);
        Some(())
    }

    fn apply_reduce(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        held: Held,
        (production, child_count): (u32, u16),
        contested: bool,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let production = language.productions.get(production as usize)?;
        let facts = language
            .deferred
            .facts
            .get_or_init(|| Static::new(language));
        let eliminable = |s: SymbolId| facts.eliminable(s);
        let from = cache.top(self.head)?;
        let Some(parent) = cache.pop(self.head, child_count, control, self.cursor.pos) else {
            // Popping past the bottom consults the whole caller stack.
            self.floor = 0;
            return None;
        };
        let depth = cache.nodes.get(parent as usize)?.depth;
        self.floor = self.floor.min(depth);
        // An uncontested, unscored hidden unit after retained ERROR
        // preserves the owner's comparison node, not a new wrapper.
        let unit = !contested
            && child_count == 1
            && eliminable(production.lhs)
            && production.plain_step(0)
            && (facts.unit(from, || unit_state(language, from, production.lhs))
                || production.dynamic_precedence == 0
                    && cache.shapes.get(self.shape).is_some_and(|(_, state)| {
                        state.extra && state.symbol == crate::language::ERROR
                    }));
        // A repeat helper's append `R -> R c..` is the reference's
        // element node `R -> c..` joined by a 2-child `R -> R R`
        // (`resolve::continuation` `append`, same law).
        let append = child_count >= 2
            && !(child_count == 2 && production.rhs.get(1) == Some(&production.lhs))
            && production.rhs.first() == Some(&production.lhs)
            && facts.auxiliary(production.lhs);
        let (inner, tail) = self.reduce_extra_counts(child_count);
        if !unit {
            self.node = Some((
                production.lhs,
                if append {
                    2u16.saturating_add(inner - tail)
                } else {
                    child_count.saturating_add(inner)
                },
            ));
        }
        self.enclose(
            production,
            child_count,
            depth,
            (unit, append),
            (inner, tail),
            eliminable,
            control,
        )?;
        let below = cache.top(parent)?;
        let state = cache.goto(language, below, production.lhs)?;
        let info = ReduceInfo {
            production,
            child_count,
            from,
            parent,
            unit,
            state,
            held,
        };
        self.finish_reduce(language, cache, &info, control)
    }

    fn reduce_extra_counts(&self, child_count: u16) -> (u16, u16) {
        // Extras before children after the first (`Mark::extras`):
        // `inner` over all of them, `tail` past the second.
        let (mut inner, mut tail, mut id) = (0u16, 0u16, self.mark);
        for index in (0..child_count).rev() {
            let Some(mark) = id.and_then(|id| self.marks.get(id)) else {
                break;
            };
            if index >= 1 {
                inner = inner.saturating_add(mark.extras);
            }
            if index >= 2 {
                tail = tail.saturating_add(mark.extras);
            }
            id = mark.parent;
        }
        (inner, tail)
    }

    fn finish_reduce(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        info: &ReduceInfo<'_>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let (mut shape, trailing) =
            self.pop_trailing_extras(cache, control)?;
        let mut first = None;
        let (mut removed, mut payload) = (Some(0u32), Some(0u32));
        let (mut begin, mut end) = (None, None);
        let mut has_error = false;
        let mut empty_end = (info.child_count == 0).then_some(self.cursor.pos);
        for index in (0..usize::from(info.child_count)).rev() {
            if !permit(control, Phase::Recognize, self.cursor.pos, 1) {
                return None;
            }
            first = self.mark.and_then(|id| self.marks.get(id)).copied();
            let data = cache.shapes.pop(&mut shape, control, self.cursor.pos);
            has_error |= data.is_some_and(|s| s.0.has_error);
            if index + 1 == usize::from(info.child_count) {
                empty_end = data.and_then(|s| s.0.empty_end);
            }
            let extras = data.map_or(0, |s| s.1);
            begin = data.map(|s| s.0.start);
            if end.is_none() {
                end = data.map(|s| s.2);
            }
            let child = first.map_or_else(
                || {
                    data.map(|s| s.0.cost)
                        .or_else(|| roots(language, info.production.rhs[index]))
                },
                |m| m.roots,
            );
            removed = removed
                .zip(child)
                .and_then(|(a, b)| a.checked_add(b)?.checked_add(extras));
            let aliased = if info.production.children[index].alias.is_some() {
                Some(1)
            } else {
                child
            };
            payload = payload
                .zip(aliased)
                .and_then(|(a, b)| a.checked_add(b)?.checked_add(extras));
            self.mark = first.and_then(|m| m.parent);
        }
        if info.child_count == 0 {
            begin = Some(self.cursor.pos);
            end = begin;
            first = Some(Mark {
                parent: self.mark,
                start: info.held.before,
                score: self.score,
                roots: Some(0),
                extras: 0,
            });
        }
        self.score = self.score.checked_add(if info.unit {
            0
        } else {
            i64::from(info.production.dynamic_precedence)
        })?;
        let roots = if language.grammar_is_visible(info.production.lhs) {
            Some(1)
        } else {
            payload
        };
        self.forest = self
            .forest
            .zip(removed)
            .zip(roots)
            .and_then(|((forest, removed), roots)| {
                forest.checked_add(i64::from(roots) - i64::from(removed))
            });
        let start = first.and_then(|m| m.start);
        let lead = first.map_or(0, |m| m.extras);
        let before_score = first.map_or(self.score, |m| m.score);
        self.head = cache.push(info.parent, info.state)?;
        self.shape =
            shape
                .zip(begin)
                .zip(end)
                .zip(roots)
                .and_then(|(((parent, start), end), cost)| {
                    cache.shapes.push(
                        Some(parent),
                        State {
                            state: info.state,
                            symbol: info.production.lhs,
                            extra: false,
                            start,
                            end,
                            cost,
                            has_error,
                            empty_end: empty_end.filter(|_| {
                                start == end || !language.is_visible(info.production.lhs)
                            }),
                        },
                    )
                });
        self.record_reduce_walk(language, info);
        self.mark(start, before_score, lead, roots);
        self.record_reduce_cover(cache, info, start, before_score, roots, lead)?;
        self.push_trailing_extras(cache, trailing.as_slice(), info.state, control)
    }

    fn record_reduce_cover(
        &mut self,
        cache: &Cache,
        info: &ReduceInfo<'_>,
        start: Option<ProbeCursor>,
        before_score: i64,
        roots: Option<u32>,
        lead: u16,
    ) -> Option<()> {
        if let Some(start) = start.filter(|s| !info.unit && *s != self.cursor) {
            let score = self.score.checked_sub(before_score)?;
            self.covers.push((
                (info.parent, start),
                Cover {
                    end: self.cursor,
                    symbol: info.production.lhs,
                    look: self.look,
                    score,
                    roots,
                    shape: cache.shapes.get(self.shape).map(|s| s.1),
                    floor: self.floor,
                    node: self.node,
                    lead,
                },
            ));
        }
        Some(())
    }

    fn pop_trailing_extras(
        &self,
        cache: &Cache,
        control: Option<&dyn Control>,
    ) -> Option<(Option<u32>, TrailingExtras)> {
        let mut shape = self.shape;
        // Trailing extras stay outside the real reduction's handle.
        let mut trailing = TrailingExtras::Empty;
        while let Some((parent, extra)) = cache.shapes.get(shape) {
            if !extra.extra {
                break;
            }
            if !permit(control, Phase::Recognize, self.cursor.pos, 1) {
                return None;
            }
            trailing.push(extra);
            shape = parent;
        }
        Some((shape, trailing))
    }

    fn push_trailing_extras(
        &mut self,
        cache: &mut Cache,
        trailing: &[State],
        state: StateId,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        for &(mut extra) in trailing.iter().rev() {
            if !permit(control, Phase::Recognize, self.cursor.pos, 1) {
                return None;
            }
            extra.state = state;
            self.shape = self
                .shape
                .and_then(|parent| cache.shapes.push(Some(parent), extra));
        }
        Some(())
    }

    fn record_reduce_walk(&mut self, language: &Language, info: &ReduceInfo<'_>) {
        if info.unit
            && language.public_states.origin(info.from) == crate::states::PublicState::INVALID
            && !language.public_states.is_empty()
        {
            // This state is absent from the public graph. The preceding
            // shift or reduction lands directly on the caller's goto;
            // it keeps its node but meets peers at the redirected state.
            if let Some(last) = self.walk.last_mut() {
                *last = info.state;
            } else {
                self.entry = info.state;
            }
        } else {
            self.walk.push(info.state);
            self.made.push(self.node);
        }
    }

    pub(super) fn step(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
        peer: Option<Held>,
    ) -> Step {
        if !permit(control, Phase::Recognize, self.cursor.pos, 1) {
            return Step::Dead;
        }
        if self.accepted {
            return Step::Advanced;
        }
        if let Some(action) = self.forced.take() {
            return if self.apply(language, cache, action, true, control).is_some() {
                Step::Advanced
            } else {
                Step::Dead
            };
        }
        if self.look.is_none() {
            if let Some(step) = self.try_cover_step(language, cache) {
                return step;
            }
            if let Some(step) = self.advance_token_step(language, cache, probe, control, peer) {
                return step;
            }
        }
        let Some(held) = self.look else {
            return Step::Dead;
        };
        let Some(state) = cache.top(self.head) else {
            return Step::Dead;
        };
        let Some((action, held)) = self.continuation(language, cache, probe, state, held) else {
            return if language.table.actions(state, held.symbol).is_empty() {
                Step::Blocked
            } else {
                Step::Dead
            };
        };
        if let Action::Deferred { decision } = action {
            return Step::Decision(decision, held);
        }
        if self
            .apply(language, cache, action, false, control)
            .is_some()
        {
            Step::Advanced
        } else {
            Step::Dead
        }
    }

    fn try_cover_step(&mut self, language: &Language, cache: &mut Cache) -> Option<Step> {
        let cover = cache
            .covers
            .get(&(self.head, self.cursor))
            .copied()
            .filter(|c| {
                (c.lead == 0 || self.shape.is_none()) && (c.shape.is_some() || self.shape.is_none())
            })?;
        self.floor = self.floor.min(cover.floor);
        let Some(state) = cache
            .top(self.head)
            .and_then(|s| cache.goto(language, s, cover.symbol))
        else {
            return Some(Step::Dead);
        };
        let start = self.cursor;
        let before_score = self.score;
        let Some(score) = self.score.checked_add(cover.score) else {
            return Some(Step::Dead);
        };
        let Some(head) = cache.push(self.head, state) else {
            return Some(Step::Dead);
        };
        self.head = head;
        self.progress = None;
        self.shape = self
            .shape
            .zip(cover.shape)
            .filter(|_| cover.lead == 0)
            .and_then(|(parent, mut data)| {
                data.state = state;
                cache.shapes.push(Some(parent), data)
            });
        self.walk.push(state);
        self.node = cover.node;
        self.made.push(self.node);
        self.score = score;
        self.forest = self
            .forest
            .zip(cover.roots)
            .filter(|_| cover.lead == 0)
            .and_then(|(forest, roots)| forest.checked_add(i64::from(roots)));
        self.cursor = cover.end;
        self.look = cover.look;
        self.empty_shift = false;
        self.mark(Some(start), before_score, cover.lead, cover.roots);
        Some(if self.tick() {
            Step::Advanced
        } else {
            Step::Dead
        })
    }

    fn advance_token_step(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
        peer: Option<Held>,
    ) -> Option<Step> {
        let Some(state) = cache.top(self.head) else {
            return Some(Step::Dead);
        };
        let Some(token) = probe.token(state, self.cursor) else {
            return Some(Step::Blocked);
        };
        if token.token.start < self.cursor.pos
            || token.token.end < token.token.start
            || token.after.pos != token.token.end
        {
            return Some(Step::Dead);
        }
        if let Some((held, action)) = peer
            .and_then(|held| self.literal_reduction(language, cache, state, token, held, control))
        {
            let covers = self.covers.len();
            self.look = Some(held);
            if self
                .apply(language, cache, action, false, control)
                .is_none()
            {
                return Some(Step::Dead);
            }
            self.covers.truncate(covers);
            return Some(Step::SharedLiteral(held));
        }
        if token.extras > 0 {
            self.progress = None;
            let geometry = probe.extras(state, self.cursor, token).and_then(|extras| {
                cache
                    .shapes
                    .extend(self.shape, &extras, control, self.cursor.pos)
            });
            self.shape = geometry.and_then(|g| g.0);
            self.forest = self
                .forest
                .zip(geometry)
                .and_then(|(forest, (_, cost))| forest.checked_add(i64::from(cost)));
        }
        self.look = Some(Held {
            symbol: token.token.symbol,
            lexed_in: state,
            after: token.after,
            before: Some(self.cursor),
            extras: token.extras,
            token: Some(token.token),
        });
        None
    }
}

pub(super) fn choose(
    language: &Language,
    decision: u32,
    cache: &mut DecisionCache,
    probe: &mut impl Probe,
    start: ProbeCursor,
    caller: &[StateId],
    control: Option<&dyn Control>,
) -> Option<Action> {
    if !language.deferred.bound {
        return None;
    }
    if let Some(action) = cache.normal_action(language, decision, probe, start, control) {
        return Some(action);
    }
    let head = cache
        .recognizers
        .intern_caller(caller, start.pos, control)?;
    let key = Key {
        decision,
        cursor: start,
        caller: head,
    };
    let has_valid = validate_context(probe.context(), caller.len(), start.pos, control)?;
    let mut outcome = if let Some(cached) = cache.recognizers.recall(key, has_valid, control) {
        cached
    } else {
        if control.is_some_and(|c| c.failure().is_some()) {
            return None;
        }
        let shape = if has_valid {
            let states = probe.context()?;
            cache
                .recognizers
                .build_validated_shape(states, start.pos, control)
                .ok()?
        } else {
            None
        };
        recognize_miss(language, cache, probe, key, shape, control)?
    };
    if outcome.rejected && probe.failed_context().is_some() {
        if !probe.certain() || !crate::control::checkpoint(control, Phase::Recognize, start.pos) {
            return None;
        }
        if validate_context(probe.failed_context(), caller.len(), start.pos, control)? {
            if let Some(cached) = cache.recognizers.recall(key, true, control) {
                outcome = cached;
            } else {
                if control.is_some_and(|c| c.failure().is_some()) {
                    return None;
                }
                let states = probe.failed_context()?;
                if let Some(shape) = cache
                    .recognizers
                    .build_validated_shape(states, start.pos, control)
                    .ok()?
                {
                    outcome = recognize_miss(language, cache, probe, key, Some(shape), control)?;
                }
            }
        }
    }
    cache.apply_returns(language, probe, start, outcome, control)
}

fn validate_context(
    ctx: Option<&[State]>,
    caller_len: usize,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<bool> {
    let Some(s) = ctx else {
        return Some(false);
    };
    if s.is_empty() {
        return Some(false);
    }
    if !permit(control, Phase::Recognize, pos, s.len()) {
        return None;
    }
    Some(s.iter().filter(|s| !s.extra).count() == caller_len)
}

fn recognize_miss(
    language: &Language,
    cache: &mut DecisionCache,
    probe: &mut impl Probe,
    key: Key,
    shape: Option<u32>,
    control: Option<&dyn Control>,
) -> Option<model::Outcome> {
    let Key {
        decision,
        cursor: start,
        caller: head,
    } = key;
    let geometry = shape.is_some();
    let root = Work::new(
        language,
        decision,
        head,
        start,
        None,
        shape,
        probe.initial(),
        &mut cache.recognizers,
    )?;
    cache.recognizers.outcomes.insert((key, geometry), PENDING);
    let mut work = std::mem::take(&mut cache.recognizers.work_stack);
    work.clear();
    work.push(root);
    let result = loop {
        let Some(last) = work.last() else {
            break None;
        };
        let byte = last
            .candidates
            .get(last.index)
            .map_or(start.pos, |candidate| candidate.cursor.pos);
        if !probe.certain() || !permit(control, Phase::Recognize, byte, 1) {
            break None;
        }
        let Some(frame) = work.last_mut() else {
            break None;
        };
        let finished = if frame.candidates.is_empty() {
            Some(None)
        } else if frame.index == 0 && frame.failed.is_none() {
            frame.finished_winner(language, &mut cache.recognizers, probe, control)
        } else {
            None
        };
        if control.is_some_and(|c| c.failure().is_some()) {
            break None;
        }
        if let Some(winner) = finished {
            let Some(outcome) = cache.finish_work_frame(language, &mut work, winner, probe, control)
            else {
                break None;
            };
            match outcome {
                return_order::FrameOutcome::Continue => continue,
                return_order::FrameOutcome::Done(outcome) => break Some(outcome),
            }
        }
        if frame.index == frame.candidates.len() {
            if frame
                .finish_round(language, &mut cache.recognizers, byte, control)
                .is_none()
            {
                break None;
            }
            continue;
        }
        if Work::step_work(&mut work, language, cache, probe, control).is_none() {
            break None;
        }
    };
    work.clear();
    cache.recognizers.work_stack = work;
    result
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::panic, clippy::too_many_lines)]
mod tests {
    use super::*;
    use crate::control::{Invocation, RefusalKind};
    use crate::lexer::{self, Token};
    use crate::parse::deferred::{ProbeToken, choose_with_probe};

    struct SliceProbe<'a> {
        language: &'a Language,
        source: &'a [u8],
        context: &'a [State],
        initial: Token,
    }

    impl Probe for SliceProbe<'_> {
        fn token(&mut self, state: StateId, from: ProbeCursor) -> Option<ProbeToken> {
            let (mode, _) = self.language.table.modes(state)?;
            let token = lexer::next_token(&self.language.lexer, mode, self.source, from.pos)?;
            Some(ProbeToken {
                token,
                after: ProbeCursor {
                    pos: token.end,
                    snapshot: from.snapshot,
                },
                extras: 0,
            })
        }

        fn context(&self) -> Option<&[State]> {
            Some(self.context)
        }

        fn initial(&self) -> Option<Token> {
            Some(self.initial)
        }
    }

    fn make_state(state: StateId, symbol: SymbolId, extra: bool) -> State {
        State {
            state,
            symbol,
            extra,
            start: 0,
            end: 1,
            cost: u32::from(!extra),
            has_error: false,
            empty_end: None,
        }
    }

    #[test]
    fn recognizer_miss_and_hit_charge_once_under_finite_fuel() {
        // Recursive nested prefix after a reduce/reduce conflict forces a
        // runtime Recognizers decision (`plan.recognizer.is_some()`).
        let grammar = r#"{
            "name": "recognizer_fuel_parity",
            "extras": [{ "type": "PATTERN", "value": "[ \\t\\n]+" }],
            "conflicts": [["left_head", "right_head"]],
            "rules": {
                "root": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "left_head" },
                                { "type": "SYMBOL", "name": "mid_a" },
                                { "type": "STRING", "value": "a" }
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "right_head" },
                                { "type": "SYMBOL", "name": "mid_b" },
                                { "type": "STRING", "value": "b" }
                            ]
                        }
                    ]
                },
                "left_head": { "type": "STRING", "value": "x" },
                "right_head": { "type": "STRING", "value": "x" },
                "mid_a": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "STRING", "value": "y" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "(" },
                                { "type": "SYMBOL", "name": "mid_a" },
                                { "type": "STRING", "value": ")" }
                            ]
                        }
                    ]
                },
                "mid_b": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "STRING", "value": "y" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "(" },
                                { "type": "SYMBOL", "name": "mid_b" },
                                { "type": "STRING", "value": ")" }
                            ]
                        }
                    ]
                }
            }
        }"#;
        let language = crate::compile::compile_grammar_json(grammar, None).expect("compile");
        let source = b"x ( ( y ) ) a";

        // Shift the opening "x" from the start state to reach the conflict state.
        let start_state = language.table.start();
        let (start_mode, _) = language.table.modes(start_state).expect("start mode");
        let x_tok = lexer::next_token(&language.lexer, start_mode, source, 0).expect("lex x");
        let &[Action::Shift {
            state: after_x,
            extra: false,
        }] = language.table.actions(start_state, x_tok.symbol)
        else {
            panic!("expected shift on x");
        };
        let (after_x_mode, _) = language.table.modes(after_x).expect("after_x mode");
        let look = lexer::next_token(&language.lexer, after_x_mode, source, x_tok.end)
            .expect("lex lookahead");
        let &[Action::Deferred { decision }] = language.table.actions(after_x, look.symbol) else {
            panic!("expected deferred action after x");
        };
        assert!(
            language
                .deferred
                .plans
                .get(decision as usize)
                .expect("plan")
                .recognizer
                .is_some(),
            "expected Mechanism::Recognizers plan"
        );

        let caller = [start_state, after_x];
        let start = ProbeCursor {
            pos: x_tok.end,
            snapshot: 0,
        };
        let base_context = vec![
            make_state(start_state, crate::language::END, false),
            make_state(after_x, x_tok.symbol, false),
        ];

        // 1. Cold miss: measure exact fuel and verify exact boundary (succeeds at N, refuses at N-1).
        let mut cache = DecisionCache::default();
        let inv_miss = Invocation::unlimited();
        let probe = SliceProbe {
            language: &language,
            source,
            context: &base_context,
            initial: look,
        };
        let expected = choose_with_probe(
            &language,
            decision,
            &mut cache,
            probe,
            start,
            &caller,
            Some(&inv_miss),
        )
        .expect("cold miss succeeds");
        let miss_work = inv_miss.work();
        assert!(miss_work > 0);

        let mut exact_cache = DecisionCache::default();
        let exact_inv = Invocation::new(miss_work);
        let exact_probe = SliceProbe {
            language: &language,
            source,
            context: &base_context,
            initial: look,
        };
        assert_eq!(
            choose_with_probe(
                &language,
                decision,
                &mut exact_cache,
                exact_probe,
                start,
                &caller,
                Some(&exact_inv),
            ),
            Some(expected)
        );
        assert!(exact_inv.failure().is_none());

        let mut short_cache = DecisionCache::default();
        let short_inv = Invocation::new(miss_work - 1);
        let short_probe = SliceProbe {
            language: &language,
            source,
            context: &base_context,
            initial: look,
        };
        assert!(
            choose_with_probe(
                &language,
                decision,
                &mut short_cache,
                short_probe,
                start,
                &caller,
                Some(&short_inv),
            )
            .is_none()
        );
        assert_eq!(
            short_inv.failure().expect("fuel refusal").kind,
            RefusalKind::Fuel
        );

        // 2. Warm cache hit on the populated `cache`: single lookup, exact fuel boundary,
        //    and strictly cheaper than the cold miss.
        let inv_hit = Invocation::unlimited();
        let hit_probe = SliceProbe {
            language: &language,
            source,
            context: &base_context,
            initial: look,
        };
        assert_eq!(
            choose_with_probe(
                &language,
                decision,
                &mut cache,
                hit_probe,
                start,
                &caller,
                Some(&inv_hit),
            ),
            Some(expected)
        );
        let hit_work = inv_hit.work();
        assert!(hit_work < miss_work);
        assert_eq!(hit_work, 1 + base_context.len() as u64);

        let exact_hit = Invocation::new(hit_work);
        let exact_hit_probe = SliceProbe {
            language: &language,
            source,
            context: &base_context,
            initial: look,
        };
        assert_eq!(
            choose_with_probe(
                &language,
                decision,
                &mut cache,
                exact_hit_probe,
                start,
                &caller,
                Some(&exact_hit),
            ),
            Some(expected)
        );
        assert!(exact_hit.failure().is_none());

        let short_hit = Invocation::new(hit_work - 1);
        let short_hit_probe = SliceProbe {
            language: &language,
            source,
            context: &base_context,
            initial: look,
        };
        assert!(
            choose_with_probe(
                &language,
                decision,
                &mut cache,
                short_hit_probe,
                start,
                &caller,
                Some(&short_hit),
            )
            .is_none()
        );
        assert_eq!(
            short_hit.failure().expect("hit fuel refusal").kind,
            RefusalKind::Fuel
        );

        // 3. No double-charge on cold miss: adding K extra entries to `context` adds
        //    exactly 2*K work (K in `validate_context` + K in `build_validated_shape`),
        //    not 3*K.
        let extra_count = 10usize;
        let mut padded_context = Vec::with_capacity(base_context.len() + extra_count);
        padded_context.push(base_context[0]);
        for _ in 0..extra_count {
            padded_context.push(make_state(start_state, x_tok.symbol, true));
        }
        padded_context.push(base_context[1]);
        let mut padded_cache = DecisionCache::default();
        let padded_inv = Invocation::unlimited();
        let padded_probe = SliceProbe {
            language: &language,
            source,
            context: &padded_context,
            initial: look,
        };
        assert_eq!(
            choose_with_probe(
                &language,
                decision,
                &mut padded_cache,
                padded_probe,
                start,
                &caller,
                Some(&padded_inv),
            ),
            Some(expected)
        );
        assert_eq!(padded_inv.work() - miss_work, (extra_count * 2) as u64);
    }
}
