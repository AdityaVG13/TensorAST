//! Shared return proofs and bounded incoming links at merged grammar handles.
use super::super::{
    CohortDecision, CohortSeed, DecisionCache, FailedFrontier, MAX_DECISION_REGISTERS, Probe,
    ProbeCursor, ProbeToken, normal, permit, plan, version_law,
};
use super::model::{
    Cache, Candidate, CandidateInit, EMPTY, Held, Key, Outcome, Scope, Step, Work,
};
use crate::control::{Control, Phase};
use crate::fasthash::FastMap as HashMap;
use crate::language::{Language, SymbolId};
use crate::lexer::Token;
use crate::parse::facts::State;
use crate::table::{Action, StateId};
use std::collections::BTreeMap;

impl Work {
    pub(super) fn literal_peer(
        &self,
        current: &Candidate,
        control: Option<&dyn Control>,
    ) -> Option<Held> {
        if current.look.is_some()
            || !current.empty_shift
            || !permit(
                control,
                Phase::Recognize,
                current.cursor.pos,
                self.candidates.len(),
            )
        {
            return None;
        }
        self.candidates.iter().find_map(|peer| {
            (peer.cursor == current.cursor && peer.empty_shift)
                .then_some(peer.look)
                .flatten()
        })
    }

    /// Only a proved co-reduction exposes a shared literal failure. Equal
    /// cursors alone do not authorize sharing failures from different states.
    pub(super) fn shares_literal_frontier(&self, a: &Candidate, b: &Candidate) -> bool {
        let Some(frontier) = self.literal_frontier else {
            return false;
        };
        [a, b].into_iter().all(|candidate| {
            candidate.empty_shift
                && frontier.before == Some(candidate.cursor)
                && candidate.look.is_some_and(|look| {
                    look.before == frontier.before
                        && look.token == frontier.token
                        && look.after == frontier.after
                        && look.extras == 0
                })
        })
    }

    // A removed reading still shaped the outcome by its absence.
    pub(super) fn drop_current(&mut self, floor: usize, cache: &mut Cache) {
        if self.index < self.candidates.len() {
            let dead = self.candidates.remove(self.index);
            self.floor = self.floor.min(dead.floor).min(floor);
            cache.recycle(dead);
        }
    }
}

impl Candidate {
    /// Both scanner histories select the same reduction. Borrow the peer's
    /// spelling for that reduction only when the receiving stack then fails
    /// on the whole token. No ordinary shift or span memo uses the loan.
    pub(super) fn literal_reduction(
        &self,
        language: &Language,
        cache: &Cache,
        state: StateId,
        short: ProbeToken,
        held: Held,
        control: Option<&dyn Control>,
    ) -> Option<(Held, Action)> {
        let long = held.token?;
        if held.before != Some(self.cursor)
            || held.extras != 0
            || short.extras != 0
            || held.after.snapshot != self.cursor.snapshot
            || short.after.snapshot != self.cursor.snapshot
            || short.token.start != long.start
            || short.token.start >= short.token.end
            || short.token.end >= long.end
            || !language.table.actions(state, long.symbol).is_empty()
        {
            return None;
        }
        let [
            action @ Action::Reduce {
                production,
                child_count: count @ 1..,
            },
        ] = language.table.actions(state, short.token.symbol)
        else {
            return None;
        };
        if language.table.actions(held.lexed_in, long.symbol) != [*action] {
            return None;
        }
        let below = cache.top(cache.pop(self.head, *count, control, self.cursor.pos)?)?;
        let rule = language.productions.get(*production as usize)?;
        let reduced = language.table.goto(below, rule.lhs)?;
        let work = crate::control::Work::new(control, Phase::Recognize);
        (language.table.actions(reduced, long.symbol).is_empty()
            && language
                .lexer
                .string_token_at(long.symbol, long.start as usize, work)
            && language
                .lexer
                .string_token_at(short.token.symbol, long.start as usize, work))
        .then_some((held, *action))
    }
}

/// Where the shared shift walk may start when both heads still hold the
/// initial token of this decision.
fn shared_initial_start(
    cache: &Cache,
    initial: Option<Token>,
    candidates: [&Candidate; 2],
    fork: u32,
) -> Option<u32> {
    let token = initial.filter(|token| token.start < token.end && token.end == fork)?;
    candidates
        .into_iter()
        .all(|candidate| {
            cache.shapes.get(candidate.shape).is_some_and(|(_, top)| {
                (top.symbol, top.start, top.end) == (token.symbol, token.start, token.end)
            })
        })
        .then_some(token.start)
}

impl Candidate {
    /// Test whether histories from one merged version can return together at
    /// the same failed observation.
    pub(super) fn shared_return(
        &self,
        other: &Self,
        cache: &Cache,
        probe: &impl Probe,
        control: Option<&dyn Control>,
        fork: u32,
    ) -> bool {
        let Some(held) = self.look else { return false };
        let Some(peer) = other.look else { return false };
        if self.joined != other.joined
            || self.head == other.head
            || self.cursor != other.cursor
            || held.token != peer.token
            || held.after != peer.after
            || held.extras != peer.extras
            || held.symbol == crate::language::END
            || held.token.is_none()
        {
            return false;
        }
        let (a, nodes_a, from) = self.round();
        let (b, nodes_b, peer_from) = other.round();
        let same_return = a.len() == b.len()
            && !a.is_empty()
            && from.is_some()
            && from == peer_from
            && nodes_a
                .first()
                .copied()
                .flatten()
                .is_some_and(|node| nodes_b.first() == Some(&Some(node)));
        let send_a = a.last().copied().or(from);
        let send_b = b.last().copied().or(peer_from);
        let same_receiver = cache.top(self.head) == cache.top(other.head);
        if same_receiver
            && (a.is_empty() && b.is_empty() || same_return)
            && send_a.zip(send_b).is_some_and(|(a, b)| a != b)
        {
            return true;
        }
        let initial = shared_initial_start(cache, probe.initial(), [self, other], fork);
        if same_receiver
            && (initial.is_some()
                || held.token.is_some_and(|t| t.start == self.cursor.pos)
                    && a.is_empty()
                    && b.is_empty())
        {
            let path = |mut shape| {
                std::iter::from_fn(move || {
                    let (parent, state) = cache.shapes.get(shape)?;
                    shape = parent;
                    Some(state)
                })
                .peekable()
            };
            if crate::parse::facts::shared_shift_suffix(
                &mut [path(self.shape), path(other.shape)],
                initial.unwrap_or(fork),
                |state, symbol| probe.admits_resume(state, symbol),
                |n| permit(control, Phase::Recognize, self.cursor.pos, n),
            ) {
                return true;
            }
        }
        // A single common unit reduction can finish in distinct callers.
        // Keep those returns separate when only an older ancestor would agree.
        if !same_receiver
            && same_return
            && a.len() == 1
            && matches!(nodes_a.first(), Some(Some((_, 1))))
        {
            return false;
        }
        let resume = |mut shape| {
            for _ in 0..=crate::parse::facts::WINDOW {
                if !permit(control, Phase::Recognize, self.cursor.pos, 1) {
                    return None;
                }
                let (parent, state) = cache.shapes.get(shape)?;
                if !state.extra
                    && state.end < self.cursor.pos
                    && probe.admits_resume(state.state, held.symbol)
                {
                    return Some((state.state, state.end));
                }
                shape = parent;
            }
            None
        };
        resume(self.shape)
            .zip(resume(other.shape))
            .is_some_and(|(a, b)| a == b)
    }
}

const LINKS: usize = 8;

#[derive(Default)]
struct Newer {
    starts: [u32; LINKS],
    len: usize,
}
impl Newer {
    fn add(&mut self, start: u32) {
        if self.len < LINKS && !self.starts[..self.len].contains(&start) {
            self.starts[self.len] = start;
            self.len += 1;
        }
    }
}

pub(super) struct Returns {
    start: u32,
    snapshot: usize,
    stop: u32,
    later: BTreeMap<(StateId, SymbolId, u32), Newer>,
    displaced: bool,
}

impl Returns {
    /// A cheap necessary condition, not a decision. All eligibility below is
    /// rechecked against concrete caller geometry and the exact scanner cursor.
    pub(super) fn horizon(
        language: &Language,
        cache: &Cache,
        frame: &Work,
        winner: Option<usize>,
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        let c = frame.candidates.get(winner?)?;
        if frame.candidates.len() != 2
            || !matches!(c.initial, Action::Shift { extra: false, .. })
            || !frame
                .candidates
                .iter()
                .any(|c| matches!(c.initial, Action::Reduce { .. }))
            || c.covers.is_empty()
        {
            return None;
        }
        let mut previous = None;
        let mut count = 0;
        for ((parent, from), span) in &c.covers {
            if !permit(control, Phase::Recognize, from.pos, 1) {
                return None;
            }
            if language
                .symbol(span.symbol)
                .is_some_and(|s| s.role == crate::language::SymbolRole::Auxiliary)
                && span.end.pos > from.pos
            {
                count = if previous == Some((span.symbol, *from)) {
                    count + 1
                } else {
                    1
                };
                if count >= LINKS {
                    return Some(c.cursor.pos);
                }
                previous = Some((span.symbol, span.end));
                // Nested decisions may already have memoized the remaining
                // handles. Follow only this exact caller and consecutive cursor.
                let mut end = span.end;
                let mut linked = count;
                while let Some(next) = cache.covers.get(&(*parent, end)) {
                    if !permit(control, Phase::Recognize, end.pos, 1) {
                        return None;
                    }
                    if next.symbol != span.symbol
                        || next.end.snapshot != from.snapshot
                        || next.end.pos <= end.pos
                    {
                        break;
                    }
                    linked += 1;
                    end = next.end;
                }
                if linked >= LINKS {
                    return Some(c.cursor.pos.max(end.pos.saturating_add(1)));
                }
            }
        }
        None
    }
    #[allow(clippy::many_single_char_names)]
    pub(super) fn distinct(
        cache: &Cache,
        a: &Candidate,
        b: &Candidate,
        control: Option<&dyn Control>,
    ) -> bool {
        let (mut x, mut y) = (a.shape, b.shape);
        while x != y {
            if !permit(control, Phase::Recognize, a.cursor.pos, 1) {
                return true;
            }
            match (cache.shapes.get(x), cache.shapes.get(y)) {
                (Some((xp, u)), Some((yp, v))) if u == v => {
                    x = xp;
                    y = yp;
                }
                _ => return true,
            }
        }
        false
    }
    #[allow(clippy::option_option)]
    pub(super) fn advance(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        work: &mut Work,
        control: Option<&dyn Control>,
    ) -> Option<Option<Action>> {
        if work.candidates.is_empty()
            || work
                .candidates
                .iter()
                .all(|c| c.accepted || c.cursor.pos >= self.stop && c.look.is_none())
        {
            return None;
        }
        for c in &work.candidates {
            if c.cursor.snapshot != self.snapshot
                || c.look.is_some_and(|l| l.after.snapshot != self.snapshot)
            {
                return None;
            }
            if !permit(control, Phase::Recognize, c.cursor.pos, LINKS + 1) {
                return None;
            }
            if let Some((_, s)) = cache.shapes.get(c.shape)
                && s.start > self.start
                && s.end > s.start
                && !s.extra
                && language
                    .symbol(s.symbol)
                    .is_some_and(|v| v.role == crate::language::SymbolRole::Auxiliary)
            {
                self.later
                    .entry((s.state, s.symbol, s.end))
                    .or_default()
                    .add(s.start);
            }
        }
        let lost = |s: State| {
            s.start == self.start
                && self
                    .later
                    .get(&(s.state, s.symbol, s.end))
                    .is_some_and(|v| v.len == LINKS)
        };
        let mut i = 0;
        while i < work.candidates.len() {
            let c = &work.candidates[i];
            let mut shape = c.shape;
            let mut dead = false;
            while let Some((parent, s)) = cache.shapes.get(shape) {
                if !permit(control, Phase::Recognize, c.cursor.pos, 1) {
                    return None;
                }
                if lost(s) {
                    dead = true;
                    break;
                }
                shape = parent;
            }
            if !dead {
                if !permit(control, Phase::Recognize, c.cursor.pos, c.covers.len() + 1) {
                    return None;
                }
                dead = c.covers.iter().filter_map(|(_, v)| v.shape).any(lost);
            }
            if dead {
                self.displaced = true;
                cache.recycle(work.candidates.remove(i));
            } else {
                i += 1;
            }
        }
        let chosen = work.candidates.first()?.initial;
        Some(
            (self.displaced
                && matches!(chosen, Action::Reduce { .. })
                && work.candidates.iter().all(|c| c.initial == chosen))
            .then_some(chosen),
        )
    }
}
impl DecisionCache {
    /// A token round has one capacity, even when its normal histories carry
    /// different repair debt. The debt is not part of a parser-head identity.
    /// Keep each history's ordinary action separate from final repair selection.
    pub(in crate::parse) fn choose_cohort(
        &mut self,
        language: &Language,
        probe: &mut impl Probe,
        look: ProbeToken,
        seeds: &[super::super::CohortSeed<'_>],
        control: Option<&dyn Control>,
    ) -> Option<super::super::CohortDecision> {
        self.explore_cohort(language, probe, look, seeds, control, (None, None))
    }

    pub(super) fn explore_cohort(
        &mut self,
        language: &Language,
        probe: &mut impl Probe,
        look: ProbeToken,
        seeds: &[CohortSeed<'_>],
        control: Option<&dyn Control>,
        (mut returns, ordinary): (Option<&mut Returns>, Option<Action>),
    ) -> Option<CohortDecision> {
        let ctx = CohortCtx {
            language,
            look,
            seeds,
            ordinary,
            control,
        };
        let mut cohort = Cohort::init(&ctx, &mut self.recognizers)?;
        let outcome = loop {
            let n = cohort.work.candidates.len();
            if !probe.certain() || !permit(control, Phase::Recognize, look.after.pos, n + 1) {
                break None;
            }
            if cohort.work.index == 0 {
                match cohort.try_certify_round(
                    &ctx,
                    &mut self.recognizers,
                    probe,
                    returns.as_deref_mut(),
                ) {
                    CohortRound::Continue => {}
                    CohortRound::Done(decision) => break Some(decision),
                    CohortRound::Abort => break None,
                }
            }
            if cohort.work.index == n {
                if cohort.finish_round(&ctx, &mut self.recognizers, probe).is_none() {
                    break None;
                }
                continue;
            }
            if cohort
                .step_current(&ctx, &mut self.recognizers, probe, returns.is_some())
                .is_none()
            {
                break None;
            }
        };
        cohort.recycle_into(&mut self.recognizers);
        outcome
    }
    pub(super) fn apply_returns(
        &mut self,
        language: &Language,
        probe: &mut impl Probe,
        start: ProbeCursor,
        outcome: Outcome,
        control: Option<&dyn Control>,
    ) -> Option<Action> {
        let ordinary = outcome.result?.0;
        if outcome.shared_fork && probe.repair_available() && probe.normal_path().is_some() {
            let _ = self.certify_returns(language, probe, start, ordinary, control);
            if !probe.certain() || !permit(control, Phase::Recognize, start.pos, 1) {
                return None;
            }
        }
        if !matches!(ordinary, Action::Shift { extra: false, .. }) {
            return Some(ordinary);
        }
        let token = probe.initial();
        let stop = outcome.return_end.or_else(|| {
            probe
                .normal_path()?
                .repeat
                .filter(|(until, sym)| {
                    *until > start.pos && token.is_some_and(|t| t.symbol == *sym)
                })
                .map(|p| p.0)
        });
        let (Some(stop), Some(token), Some(states)) = (stop, token, probe.returns_context()) else {
            return Some(ordinary);
        };
        if !permit(control, Phase::Recognize, start.pos, states.len()) {
            return None;
        }
        let states = states.to_vec();
        let mut returns = Returns {
            start: token.start,
            snapshot: start.snapshot,
            stop,
            later: BTreeMap::new(),
            displaced: false,
        };
        let picked = self.explore_cohort(
            language,
            probe,
            ProbeToken {
                token,
                after: start,
                extras: 0,
            },
            &[(&states, start, 0, 0, false, None)],
            control,
            (Some(&mut returns), None),
        );
        if !probe.certain() || !permit(control, Phase::Recognize, start.pos, 1) {
            return None;
        }
        if let Some(chosen) = picked.and_then(|(a, _)| a?.first().copied().flatten()) {
            if let Some(path) = probe.normal_path() {
                path.repeat = Some((stop, token.symbol));
            }
            Some(chosen)
        } else {
            Some(ordinary)
        }
    }
}

pub(super) struct CohortCtx<'a> {
    pub(super) language: &'a Language,
    pub(super) look: ProbeToken,
    pub(super) seeds: &'a [CohortSeed<'a>],
    pub(super) ordinary: Option<Action>,
    pub(super) control: Option<&'a dyn Control>,
}

pub(super) enum CohortRound {
    Continue,
    Done(CohortDecision),
    Abort,
}

#[derive(Clone, Copy)]
struct CohortFlags(u16);

impl CohortFlags {
    const PRESSURED: u16 = 1 << 0;
    const PROJECTED: u16 = 1 << 1;
    const BIRTHS: u16 = 1 << 2;
    const SUPPLIED: u16 = 1 << 3;
    const NORMAL_MEETING: u16 = 1 << 4;
    const SPLIT_SEEN: u16 = 1 << 5;
    const CONTESTED_FAILURE: u16 = 1 << 6;
    const UNOBSERVED: u16 = 1 << 7;
    const PROGRESS_PRUNED: u16 = 1 << 8;

    fn has(self, flag: u16) -> bool {
        self.0 & flag != 0
    }

    fn set(&mut self, flag: u16, on: bool) {
        if on {
            self.0 |= flag;
        } else {
            self.0 &= !flag;
        }
    }
}

type CertifiedActions = HashMap<(Key, u32, i64, Vec<State>), Action>;

pub(super) struct Cohort {
    pub(super) work: Work,
    failed: Vec<Option<Candidate>>,
    next_joined: usize,
    frontier: FailedFrontier,
    failed_initial: Option<Action>,
    flags: CohortFlags,
}

impl Cohort {
    fn recycle_into(self, cache: &mut Cache) {
        let Self {
            work, failed, ..
        } = self;
        cache.recycle_list(work.candidates);
        cache.recycle_list(work.pasts);
        if let Some(failed) = work.failed {
            cache.recycle(failed);
        }
        for candidate in failed.into_iter().flatten() {
            cache.recycle(candidate);
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn init(ctx: &CohortCtx<'_>, cache: &mut Cache) -> Option<Self> {
        cache.covers.clear();
        let mut candidates = cache.lists.pop().unwrap_or_default();
        candidates.clear();
        for (origin, &(states, cursor, _, dynamic, born, nodes)) in ctx.seeds.iter().enumerate() {
            if !permit(ctx.control, Phase::Recognize, cursor.pos, states.len()) {
                cache.recycle_list(candidates);
                return None;
            }
            let (mut head, mut shape) = (EMPTY, None);
            for &state in states {
                shape = cache.shapes.push(shape, state);
                if !state.extra {
                    let Some(next) = cache.push(head, state.state) else {
                        cache.recycle_list(candidates);
                        return None;
                    };
                    head = next;
                }
            }
            let Some(top) = cache.top(head) else {
                cache.recycle_list(candidates);
                return None;
            };
            let Some(initial) = cache.single(ctx.language, top, ctx.look.token.symbol) else {
                cache.recycle_list(candidates);
                return None;
            };
            let pending = Held {
                symbol: ctx.look.token.symbol,
                lexed_in: top,
                after: ctx.look.after,
                before: Some(cursor),
                extras: ctx.look.extras,
                token: Some(ctx.look.token),
            };
            let Some(low) = cache.nodes.get(head as usize).map(|n| n.depth + 1) else {
                cache.recycle_list(candidates);
                return None;
            };
            let mut candidate = Candidate::new(
                CandidateInit {
                    initial,
                    version: origin as u16,
                    joined: origin,
                    head,
                    entry: top,
                    low,
                    cursor,
                    look: pending,
                },
                cache.spares.pop().unwrap_or_default(),
            );
            candidate.origin = origin;
            candidate.forced = None;
            candidate.shape = shape;
            candidate.score = i64::from(dynamic);
            candidate.progress = nodes;
            candidate.floor = 0;
            if born {
                candidate.spawn();
            }
            candidates.push(candidate);
        }
        let mut pasts = cache.lists.pop().unwrap_or_default();
        pasts.clear();
        let work = Work {
            shared_fork: false,
            finish_tie: false,
            key: Key {
                decision: EMPTY,
                cursor: ctx.look.after,
                caller: EMPTY,
            },
            seed_width: None,
            geometry: true,
            candidates,
            failed: None,
            pasts,
            pasts_refused: false,
            literal_frontier: None,
            index: 0,
            floor: 0,
        };
        let mut flags = CohortFlags(0);
        flags.set(CohortFlags::BIRTHS, ctx.seeds.iter().any(|s| s.4));
        Some(Self {
            work,
            failed: (0..ctx.seeds.len()).map(|_| None).collect(),
            next_joined: ctx.seeds.len(),
            frontier: FailedFrontier::default(),
            failed_initial: None,
            flags,
        })
    }

    pub(super) fn try_certify_round(
        &mut self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        probe: &mut impl Probe,
        returns: Option<&mut Returns>,
    ) -> CohortRound {
        let has_returns = returns.is_some();
        if let Some(proof) = returns {
            match proof.advance(ctx.language, cache, &mut self.work, ctx.control) {
                None => return CohortRound::Abort,
                Some(Some(action)) => return CohortRound::Done((Some(vec![Some(action)]), None)),
                Some(None) => {}
            }
        }
        let Some(meeting) = self.work.merge_normal(cache, has_returns, ctx.control) else {
            return CohortRound::Abort;
        };
        let normal_meeting = self.flags.has(CohortFlags::NORMAL_MEETING) | meeting;
        self.flags.set(CohortFlags::NORMAL_MEETING, normal_meeting);
        let Some((actions, certified)) = self.collect_round_actions(ctx, cache, has_returns) else {
            return CohortRound::Abort;
        };
        if actions.len() != ctx.seeds.len() {
            return CohortRound::Continue;
        }
        match self.finish_certified(ctx, cache, probe, actions, certified) {
            Some(decision) => CohortRound::Done(decision),
            None => CohortRound::Abort,
        }
    }

    fn collect_round_actions(
        &self,
        ctx: &CohortCtx<'_>,
        cache: &Cache,
        has_returns: bool,
    ) -> Option<(Vec<Option<Action>>, CertifiedActions)> {
        let mut actions = Vec::new();
        let mut certified = HashMap::default();
        let unobserved = self.flags.has(CohortFlags::UNOBSERVED);
        for origin in 0..ctx.seeds.len() {
            let group = self.work.candidates.iter().filter(|c| c.origin == origin);
            if !permit(
                ctx.control,
                Phase::Recognize,
                ctx.look.after.pos,
                self.work.candidates.len() + 1,
            ) {
                return None;
            }
            if has_returns {
                break;
            }
            if group
                .clone()
                .any(|c| matches!(c.initial, Action::Deferred { .. }))
            {
                break;
            }
            let winner = if group.clone().next().is_none() {
                self.failed[origin].as_ref()
            } else {
                if self.failed[origin].is_some() {
                    break;
                }
                let Some(Some(i)) = self.work.winner(Some(origin), ctx.control) else {
                    break;
                };
                self.work.candidates.get(i)
            };
            actions.push(winner.map(|c| c.initial));
            let Some(winner) = winner else { continue };
            if unobserved {
                continue;
            }
            for &(key, action, shape, dynamic, _) in &winner.choices {
                let Some(states) = cache
                    .shapes
                    .snapshot(shape, ctx.control, ctx.look.after.pos)
                else {
                    continue;
                };
                if !permit(
                    ctx.control,
                    Phase::Recognize,
                    ctx.look.after.pos,
                    states.len() + 1,
                ) || certified
                    .insert((key, ctx.seeds[origin].2, dynamic, states), action)
                    .is_some_and(|prior| prior != action)
                {
                    return None;
                }
            }
        }
        Some((actions, certified))
    }

    fn pending_width_for(
        &self,
        ctx: &CohortCtx<'_>,
        cache: &Cache,
        probe: &mut impl Probe,
    ) -> Option<(ProbeCursor, Token, ProbeCursor, usize)> {
        self.frontier.pending_width(
            ctx.language,
            probe,
            ctx.control,
            self.work.candidates.iter().map(|c| {
                (
                    c.origin,
                    c.cursor,
                    cache.top(c.head),
                    !c.accepted && c.look.is_none() && c.forced.is_none(),
                )
            }),
        )
    }

    fn finish_certified(
        &self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        probe: &mut impl Probe,
        actions: Vec<Option<Action>>,
        mut certified: CertifiedActions,
    ) -> Option<CohortDecision> {
        let normal_meeting = self.flags.has(CohortFlags::NORMAL_MEETING);
        if let Some(expected) = ctx.ordinary {
            if !self.flags.has(CohortFlags::SPLIT_SEEN)
                || !normal_meeting
                || actions.as_slice() != [Some(expected)]
            {
                return None;
            }
            cache.cohort.extend(certified);
            return Some((Some(actions), None));
        }
        let unobserved = self.flags.has(CohortFlags::UNOBSERVED);
        let progress_pruned = self.flags.has(CohortFlags::PROGRESS_PRUNED);
        let mut width = self
            .frontier
            .width(self.work.candidates.is_empty() && !unobserved);
        // A contained repair alone cannot evict a live peer. At an identical
        // failed observation every head has finished its ordinary work.
        if normal_meeting
            && !progress_pruned
            && let Some((_, _, _, n)) = &mut width
        {
            let remaining = self.frontier.survivors(
                ctx.seeds,
                certified.len(),
                ctx.control,
                ctx.look.after.pos,
            )?;
            if remaining < *n {
                *n = remaining;
                certified.retain(|(_, debt, _, _), _| !self.frontier.dominated(*debt, ctx.seeds));
                cache.cohort.extend(certified);
                return Some((None, width));
            }
        }
        if progress_pruned {
            return width.map(|width| (None, Some(width)));
        }
        let pressured = self.flags.has(CohortFlags::PRESSURED);
        let projected = self.flags.has(CohortFlags::PROJECTED);
        let supplied = self.flags.has(CohortFlags::SUPPLIED);
        if !(pressured && (projected || supplied) || ctx.seeds.len() == 1 && normal_meeting) {
            // A common, observed later failure is a capacity fact even
            // when it did not displace an ordinary action, including when
            // one remaining candidate has not yet been polled at that cursor.
            if width.is_none() && !unobserved {
                width = self.pending_width_for(ctx, cache, probe);
            }
            return width.map(|w| (None, Some(w)));
        }
        if ctx.seeds.len() == 1 && self.flags.has(CohortFlags::CONTESTED_FAILURE) {
            return None;
        }
        if width.is_none() && supplied && !unobserved {
            width = self.pending_width_for(ctx, cache, probe);
        }
        if unobserved {
            let winner = self.failed.first()?.as_ref()?;
            let steps = winner
                .choices
                .iter()
                .skip(1)
                .map(|&(key, action, shape, _, token)| {
                    (key.decision, key.cursor, token, action, shape)
                });
            *probe.normal_path()? = normal::Path::capture(
                steps,
                |shape| cache.shapes.snapshot(shape, ctx.control, ctx.look.after.pos),
                ctx.control,
                ctx.look.after.pos,
            )?;
        } else {
            cache.cohort.extend(certified);
        }
        Some((Some(actions), width))
    }

    pub(super) fn finish_round(
        &mut self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        probe: &mut impl Probe,
    ) -> Option<()> {
        let n = self.work.candidates.len();
        if !permit(
            ctx.control,
            Phase::Recognize,
            ctx.look.after.pos,
            n.saturating_mul(n),
        ) {
            return None;
        }
        if ctx.ordinary.is_some() {
            let split = self.work.order_returns(ctx.control)?;
            let seen = self.flags.has(CohortFlags::SPLIT_SEEN) | split;
            self.flags.set(CohortFlags::SPLIT_SEEN, seen);
        }
        if self
            .work
            .candidates
            .iter()
            .all(|c| c.accepted || (c.look.is_none() && c.forced.is_none()))
        {
            let pruned = self
                .work
                .prune_repair_cost(cache, ctx.seeds, ctx.control)?;
            let was_pruned = self.flags.has(CohortFlags::PROGRESS_PRUNED) | pruned;
            self.flags.set(CohortFlags::PROGRESS_PRUNED, was_pruned);
            self.join_origin_pairs(cache);
            self.condense_cohort_capacity(ctx, cache, probe)?;
        }
        self.work.index = 0;
        for candidate in &mut self.work.candidates {
            candidate.begin_round();
        }
        Some(())
    }

    fn join_origin_pairs(&mut self, cache: &Cache) {
        loop {
            let pair = self.work.candidates.iter().find_map(|a| {
                self.work
                    .candidates
                    .iter()
                    .find(|b| {
                        a.origin == b.origin
                            && a.joined < b.joined
                            && !a.accepted
                            && !b.accepted
                            && a.cursor == b.cursor
                            && cache.top(a.head) == cache.top(b.head)
                    })
                    .map(|b| (b.joined, a.joined))
            });
            let Some((from, to)) = pair else { break };
            for candidate in self
                .work
                .candidates
                .iter_mut()
                .chain(self.failed.iter_mut().flatten())
            {
                if candidate.joined == from {
                    candidate.joined = to;
                }
            }
        }
    }

    fn condense_cohort_capacity(
        &mut self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        probe: &mut impl Probe,
    ) -> Option<()> {
        let births = self.flags.has(CohortFlags::BIRTHS);
        let keys: Vec<_> = self
            .work
            .candidates
            .iter()
            .map(|c| {
                (
                    if births { ctx.seeds[c.origin].2 } else { 0 },
                    std::cmp::Reverse(c.score),
                    c.slot.as_slice(),
                )
            })
            .collect();
        let ranks = version_law::densify_refs(&keys)?;
        for (candidate, rank) in self.work.candidates.iter_mut().zip(ranks) {
            candidate.slot.clear();
            candidate.slot.extend_from_slice(&[0, rank]);
        }
        let mut groups = Vec::new();
        for candidate in &self.work.candidates {
            groups.push((
                candidate.slot[1],
                (
                    candidate.origin,
                    candidate.cursor,
                    candidate.capacity_head(ctx.language, cache, probe, ctx.control)?,
                    candidate.accepted,
                ),
            ));
        }
        let kept = version_law::retained_groups(groups.iter().copied());
        let raw: Vec<_> = self
            .work
            .candidates
            .iter()
            .map(|c| {
                (
                    c.slot[1],
                    (c.origin, c.cursor, cache.top(c.head), c.accepted),
                )
            })
            .collect();
        let direct = version_law::retained_groups(raw.iter().copied());
        let projected = (0..self.work.candidates.len()).any(|index| {
            kept.iter().flatten().any(|v| v.1 == groups[index].1)
                && !direct.iter().flatten().any(|v| v.1 == raw[index].1)
        });
        let was_projected = self.flags.has(CohortFlags::PROJECTED) | projected;
        self.flags.set(CohortFlags::PROJECTED, was_projected);
        let born_kept = (0..self.work.candidates.len()).any(|index| {
            ctx.seeds[self.work.candidates[index].origin].4
                && kept.iter().flatten().any(|v| v.1 == groups[index].1)
        });
        let supplied = born_kept
            && (0..self.work.candidates.len()).any(|index| {
                !ctx.seeds[self.work.candidates[index].origin].4
                    && !kept.iter().flatten().any(|v| v.1 == groups[index].1)
            });
        let was_supplied = self.flags.has(CohortFlags::SUPPLIED) | supplied;
        self.flags.set(CohortFlags::SUPPLIED, was_supplied);
        for index in (0..self.work.candidates.len()).rev() {
            if !kept
                .iter()
                .flatten()
                .any(|entry| entry.1 == groups[index].1)
            {
                self.flags.set(CohortFlags::PRESSURED, true);
                cache.recycle(self.work.candidates.remove(index));
            }
        }
        Some(())
    }

    pub(super) fn step_current(
        &mut self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        probe: &mut impl Probe,
        has_returns: bool,
    ) -> Option<()> {
        let current = &self.work.candidates[self.work.index];
        let behind = |other: &Candidate| {
            other.phase.is_some_and(|(pos, held)| {
                pos < current.cursor.pos || pos == current.cursor.pos && held
            })
        };
        if current.look.is_none() && !current.accepted && self.work.candidates.iter().any(behind) {
            self.work.index += 1;
            return Some(());
        }
        let origin = current.origin;
        match self.work.candidates[self.work.index].step(
            ctx.language,
            cache,
            probe,
            ctx.control,
            None,
        ) {
            Step::Advanced | Step::SharedLiteral(_) => {
                let candidate = &self.work.candidates[self.work.index];
                if self.failed[origin].as_ref().is_none_or(|dead| {
                    candidate.accepted || candidate.cursor.pos > dead.cursor.pos
                }) && let Some(dead) = self.failed[origin].take()
                {
                    self.failed_initial = None;
                    self.flags.set(CohortFlags::CONTESTED_FAILURE, false);
                    cache.recycle(dead);
                }
                self.work.index += 1;
            }
            Step::Dead => {
                if ctx.ordinary.is_some() {
                    return None;
                }
                self.work.drop_current(0, cache);
            }
            Step::Blocked => {
                if has_returns || ctx.ordinary.is_some() {
                    return None;
                }
                self.handle_blocked(ctx, cache, probe, origin)?;
            }
            Step::Decision(decision, held) => {
                self.fork_decision(ctx, cache, decision, held)?;
            }
        }
        Some(())
    }

    fn handle_blocked(
        &mut self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        probe: &mut impl Probe,
        origin: usize,
    ) -> Option<()> {
        let candidate = &self.work.candidates[self.work.index];
        if ctx.seeds.len() == 1 {
            let contested = *self.failed_initial.get_or_insert(candidate.initial)
                != candidate.initial;
            let was_contested = self.flags.has(CohortFlags::CONTESTED_FAILURE) | contested;
            self.flags.set(CohortFlags::CONTESTED_FAILURE, was_contested);
        }
        if candidate.look.is_none()
            && ctx.seeds.len() == 1
            && self.flags.has(CohortFlags::NORMAL_MEETING)
            && probe.normal_path().is_some()
        {
            // This failure has no classified token. It can select the ordinary
            // path after a real merge but cannot contribute a capacity head.
            self.flags.set(CohortFlags::UNOBSERVED, true);
            self.work.failed = self.failed[origin].take();
            self.work.block_current(ctx.language, cache, probe, ctx.control);
            self.failed[origin] = self.work.failed.take();
            return Some(());
        }
        let held = candidate.look?;
        let stamp = (candidate.cursor, held.token?, held.after);
        if !permit(
            ctx.control,
            Phase::Recognize,
            stamp.0.pos,
            self.frontier.heads.len() + 1,
        ) {
            return None;
        }
        self.frontier.observe(
            stamp,
            (origin, cache.top(candidate.head)?),
            candidate.progress,
        )?;
        self.work.failed = self.failed[origin].take();
        self.work.block_current(ctx.language, cache, probe, ctx.control);
        self.failed[origin] = self.work.failed.take();
        Some(())
    }

    #[allow(clippy::cast_possible_truncation)]
    fn fork_decision(
        &mut self,
        ctx: &CohortCtx<'_>,
        cache: &mut Cache,
        decision: u32,
        held: Held,
    ) -> Option<()> {
        let n = self.work.candidates.len();
        let plan = plan(
            &ctx.language.deferred.plans,
            decision,
            ctx.control,
            ctx.look.after.pos,
        )?;
        if plan.actions.is_empty()
            || ctx.ordinary.is_some() && n + plan.actions.len() - 1 > version_law::MAX_VERSIONS
            || n + plan.actions.len() - 1
                > version_law::MAX_VERSIONS * MAX_DECISION_REGISTERS
        {
            return None;
        }
        let mut parent = self.work.candidates.remove(self.work.index);
        let Some((&last_action, prefix_actions)) = plan.actions.split_last() else {
            cache.recycle(parent);
            return Some(());
        };
        let parent_copy_work = parent.copy_work() + 1;
        let parent_depth = cache.nodes.get(parent.head as usize)?.depth;
        let rank_for = |index: usize| {
            plan.recognizer
                .as_ref()
                .and_then(|r| r.ranks.get(index))
                .copied()
                .flatten()
                .map_or_else(
                    || {
                        if plan.recognizer.is_none() {
                            index as u32
                        } else {
                            0
                        }
                    },
                    |r| u32::from(r.0),
                )
        };
        let mut finish_child = |child: &mut Candidate, action: Action, rank: u32| {
            if rank != 0 {
                child.joined = self.next_joined;
                self.next_joined += 1;
            }
            child.choices.push((
                Key {
                    decision,
                    cursor: held.after,
                    caller: child.head,
                },
                action,
                child.shape,
                child.score,
                held.token,
            ));
            child.forks.push(Scope {
                key: Key {
                    decision,
                    cursor: held.after,
                    caller: child.head,
                },
                low: parent_depth + 1,
                top: None,
                order: super::model::ScopeOrder::Empty,
            });
            if matches!(child.initial, Action::Deferred { .. }) {
                child.initial = action;
            }
            child.kept &= rank == 0;
            child.forced = Some(action);
        };
        for (index, &action) in prefix_actions.iter().enumerate() {
            if !permit(ctx.control, Phase::Recognize, parent.cursor.pos, parent_copy_work) {
                cache.recycle(parent);
                return None;
            }
            let rank = rank_for(index);
            let mut child = parent.clone_with_spare(cache.spares.pop().unwrap_or_default(), false);
            version_law::spawn_into(&parent.slot, rank, &mut child.slot);
            finish_child(&mut child, action, rank);
            self.work.candidates.insert(self.work.index + index, child);
        }
        let last_index = prefix_actions.len();
        if !permit(ctx.control, Phase::Recognize, parent.cursor.pos, parent_copy_work) {
            cache.recycle(parent);
            return None;
        }
        let last_rank = rank_for(last_index);
        if last_rank != 0 {
            let first = parent.slot.first().copied().unwrap_or(0).saturating_add(1);
            parent.slot.insert(0, first);
            parent.slot.push(last_rank);
        }
        finish_child(&mut parent, last_action, last_rank);
        self.work
            .candidates
            .insert(self.work.index + last_index, parent);
        Some(())
    }
}
