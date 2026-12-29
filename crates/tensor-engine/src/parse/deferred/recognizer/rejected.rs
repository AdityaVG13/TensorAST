//! Failed ordinary prefixes do not yet have ERROR costs. Only the shared
//! recovery planner can witness their complete costs, including normal repair.
use super::super::{
    CapacityHead, CohortSeed, DecisionCache, MAX_DECISION_REGISTERS, Probe, ProbeCursor,
    ProbeToken, ProofUse, RepairWitness, permit, version_law,
};
use super::model::{
    Cache, Candidate, CandidateInit, EMPTY, HandlePrefix, Held, Key, RecHandle, Work,
    compare_rec_handles, ends_after_separators, same_rec_meeting,
};
use crate::control::{Control, Phase};
use crate::language::{Language, SymbolId};
use crate::lexer::Token;
use crate::parse::facts::State;
use crate::table::{Action, StateId};

impl Candidate {
    /// Verify the shared punctuation shift that joined these readings.
    /// Compare the actual spans when recovery geometry is available, or the
    /// shift's source cursor when the recognizer only kept state history.
    pub(super) fn shares_shifted_punctuation(
        &self,
        peer: &Self,
        language: &Language,
        cache: &Cache,
    ) -> bool {
        let Some((symbol, 0)) = self.node else {
            return false;
        };
        if self.node != peer.node
            || self.empty_shift
            || peer.empty_shift
            || !crate::parse::facts::is_terminal(language, symbol)
            || !language.is_visible(symbol)
            || language.is_named(symbol)
        {
            return false;
        }
        if let (Some((_, a)), Some((_, b))) = (cache.shapes.get(self.shape), cache.shapes.get(peer.shape)) {
            a == b
                && a.symbol == symbol
                && !a.extra
                && a.start < a.end
                && a.end == self.cursor.pos
        } else {
            let start = |candidate: &Self| candidate.marks.get(candidate.mark?)?.start;
            start(self)
                .zip(start(peer))
                .is_some_and(|(a, b)| a == b && a.pos < self.cursor.pos)
        }
    }

    fn ends_after_separators(&self) -> bool {
        self.look.is_some_and(|look| {
            look.token.is_some_and(|token| {
                ends_after_separators(
                    self.cursor,
                    ProbeToken {
                        token,
                        after: look.after,
                        extras: look.extras,
                    },
                )
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn enclose(
        &mut self,
        production: &crate::language::ProductionInfo,
        child_count: u16,
        depth: usize,
        (unit, append): (bool, bool),
        (inner, tail): (u16, u16),
        eliminable: impl Fn(SymbolId) -> bool,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if !permit(
            control,
            Phase::Recognize,
            self.cursor.pos,
            self.forks
                .len()
                .saturating_mul(usize::from(child_count) + 1),
        ) {
            return None;
        }
        let note = |low: &mut usize, top: &mut Option<u16>, push: &mut dyn FnMut(RecHandle)| {
            if depth < *low {
                let older = *low - 1 - depth;
                let item = |s: SymbolId| (!eliminable(s)).then_some(s);
                if unit {
                    // No reference node: the child stands in its place.
                    if older > 0 {
                        *top = None;
                    }
                } else if append {
                    let lhs = production.lhs;
                    if older >= 1 {
                        let prefix = production.rhs.get(1..older)?.iter();
                        push(RecHandle {
                            symbol: lhs,
                            children: (child_count - 1).saturating_add(tail),
                            prefix: HandlePrefix::from_exact_iter(prefix.map(|&s| item(s))),
                            spine: production.rhs.get(older).map(|&s| item(s)),
                        });
                    }
                    push(RecHandle {
                        symbol: lhs,
                        children: 2u16.saturating_add(inner - tail),
                        prefix: if older >= 1 {
                            HandlePrefix::single(item(lhs))
                        } else {
                            HandlePrefix::empty()
                        },
                        spine: Some(item(lhs)),
                    });
                    *top = Some(2u16.saturating_add(inner - tail));
                } else {
                    let prefix = production.rhs.get(..older)?.iter();
                    push(RecHandle {
                        symbol: production.lhs,
                        children: child_count.saturating_add(inner),
                        prefix: HandlePrefix::from_exact_iter(prefix.map(|&s| item(s))),
                        spine: production.rhs.get(older).map(|&s| item(s)),
                    });
                    *top = Some(child_count.saturating_add(inner));
                }
                *low = depth + 1;
            }
            Some(())
        };
        note(&mut self.low, &mut self.top, &mut |h| self.order.push(h))?;
        for scope in &mut self.forks {
            note(&mut scope.low, &mut scope.top, &mut |h| scope.order.push(h))?;
        }
        Some(())
    }

    fn inner_order(&self, other: &Self) -> Option<std::cmp::Ordering> {
        for ((left, a), (right, b)) in self
            .forks
            .iter()
            .zip(&self.choices)
            .zip(other.forks.iter().zip(&other.choices))
        {
            if left.key != right.key {
                return None;
            }
            if a.1 != b.1 {
                return compare_rec_handles(
                    left.order.as_slice().iter().rev(),
                    right.order.as_slice().iter().rev(),
                );
            }
        }
        None
    }

    // A nested fork moved this reading to a version appended after every
    // existing one: `[round + 1, old slot..]` orders spawns by round, then
    // by parent slot (prefix-free, so lexicographic order is list order).
    pub(super) fn spawn(&mut self) {
        self.slot.insert(0, self.cursor.pos.saturating_add(1));
        self.kept = false;
    }

    pub(super) fn copy_work(&self) -> usize {
        let handles = |order: &[RecHandle]| {
            order
                .iter()
                .map(|handle| handle.prefix.len() + 1)
                .sum::<usize>()
        };
        self.choices.len()
            + self
                .forks
                .iter()
                .map(|scope| handles(scope.order.as_slice()) + 1)
                .sum::<usize>()
            + self.slot.len()
            + self.walk.len()
            + self.last.len()
            + self.made.len()
            + self.made_last.len()
            + handles(&self.order)
            + self.marks.len()
            + self.covers.len()
    }

    fn direct_shift(
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        state: StateId,
        cursor: ProbeCursor,
    ) -> Option<(ProbeToken, StateId)> {
        let next = probe.token(state, cursor)?;
        if next.extras != 0 || next.token.end <= next.token.start {
            return None;
        }
        match cache.single(language, state, next.token.symbol)? {
            Action::Shift {
                state,
                extra: false,
            } => Some((next, state)),
            _ => None,
        }
    }

    // At the first shift after the common pop, its second return is appended
    // behind the parked alternative. Only failure order inherits the old slot.
    pub(super) fn certify_split_return(
        left: &mut Self,
        right: &mut Self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
    ) {
        let (Some((fork, lhs_state, first)), Some((peer, rhs_state, second))) =
            (left.nested_shift, right.nested_shift)
        else {
            return;
        };
        if fork != peer
            || lhs_state == rhs_state
            || left.look.is_some()
            || right.look.is_some()
            || left.score != right.score
            || left.cursor != right.cursor
        {
            return;
        }
        let (early, late, born) = match (first, second) {
            (Some(born), None) => (left, right, born),
            (None, Some(born)) => (right, left, born),
            _ => return,
        };
        let Some((symbol, 0)) = early.node else {
            return;
        };
        let before = |c: &Self| {
            let mark = c.marks.get(c.mark?)?;
            mark.start.filter(|_| mark.extras == 0)
        };
        if early.slot.first() != Some(&born)
            || early.slot.len() != early.returned_spawns + 3
            || late.slot.len() != 2
            || early.slot[early.returned_spawns + 1..] >= late.slot[..]
            || early.kept
            || early.node != late.node
            || early.empty_shift
            || late.empty_shift
            || before(early).is_none_or(|start| start.pos <= fork.after.pos)
        {
            return;
        }
        early.nested_shift = None;
        late.nested_shift = None;
        let Some((next, target)) =
            Self::direct_shift(language, cache, probe, lhs_state, fork.after)
        else {
            return;
        };
        if before(early) != Some(next.after)
            || before(late) != Some(next.after)
            || Self::direct_shift(language, cache, probe, rhs_state, fork.after)
                != Some((next, target))
            || !probe.token(target, next.after).is_some_and(|last| {
                last.extras == 0 && last.token.symbol == symbol && last.after == early.cursor
            })
        {
            return;
        }
        let Some(Action::Reduce {
            production,
            child_count: 1,
        }) = cache.single(language, target, symbol)
        else {
            return;
        };
        let lhs = language.productions[production as usize].lhs;
        if let (Some(u), Some(v)) = (
            cache.goto(language, lhs_state, lhs),
            cache.goto(language, rhs_state, lhs),
        ) && u != v
        {
            early.returned_spawns += 1;
        }
    }

    fn order_split_end(left: &mut Self, right: &mut Self) {
        let (early, late) = match (left.returned_spawns, right.returned_spawns) {
            (1.., 0) => (left, right),
            (0, 1..) => (right, left),
            _ => return,
        };
        if early.slot.len() != early.returned_spawns + 2
            || late.slot.len() != 2
            || early.score != late.score
            || early.cursor != late.cursor
            || !matches!(early.node, Some((_, 0)))
            || early.node != late.node
            || early.empty_shift
            || late.empty_shift
            || !early.look.zip(late.look).is_some_and(|(l, r)| {
                l.symbol == crate::language::END
                    && r.symbol == l.symbol
                    && l.after == r.after
                    && l.extras == 0
                    && r.extras == 0
            })
        {
            return;
        }
        early.slot.drain(..early.returned_spawns);
        early.returned_spawns = 0;
        early.kept = true;
    }

    pub(super) fn capacity_head(
        &self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> Option<CapacityHead> {
        let state = cache.top(self.head)?;
        let fallback = (None, self.cursor, state);
        if self.accepted || self.look.is_some() || self.forced.is_some() {
            return Some(fallback);
        }
        let Some((next, target)) = Self::direct_shift(language, cache, probe, state, self.cursor)
        else {
            return Some(fallback);
        };
        let Some(after) = probe.token(target, next.after) else {
            return Some(fallback);
        };
        let Some(
            action @ Action::Reduce {
                production,
                child_count: 1,
            },
        ) = cache.single(language, target, after.token.symbol)
        else {
            return Some(fallback);
        };
        if crate::parse::actions::only_reduction(
            language,
            target,
            next.after.pos,
            control,
            Phase::Recognize,
            |a, b| a == b,
        ) != Some(action)
        {
            return Some(fallback);
        }
        let lhs = language.productions.get(production as usize)?.lhs;
        let Some(completed) = language.table.goto(state, lhs) else {
            return Some(fallback);
        };
        Some((
            Some((next.token, after.token, after.after, after.extras, action)),
            next.after,
            completed,
        ))
    }

    /// A held keyword may become a word only after leaving the state that
    /// admitted it. Share the driver's certificate instead of re-lexing.
    pub(super) fn continuation(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &impl Probe,
        state: StateId,
        held: Held,
    ) -> Option<(Action, Held)> {
        if let Some(action) = cache.single(language, state, held.symbol) {
            return Some((action, held));
        }
        if !language.table.actions(state, held.symbol).is_empty() {
            return None;
        }
        let token = probe.keyword_as_word(held.lexed_in, state, held.token?)?;
        let word = Held {
            symbol: token.symbol,
            token: Some(token),
            ..held
        };
        self.look = Some(word);
        cache
            .single(language, state, word.symbol)
            .map(|action| (action, word))
    }

    pub(super) fn witness(
        &mut self,
        cache: &Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> Option<RepairWitness> {
        if let Some(result) = self.repair {
            return Some(result);
        }
        let result = probe.repair(
            cache.shapes.snapshot(self.shape, control, self.cursor.pos),
            self.low,
            self.cursor,
            self.look.and_then(|held| {
                Some(ProbeToken {
                    token: held.token?,
                    after: held.after,
                    extras: held.extras,
                })
            }),
        );
        self.repair = result;
        result
    }

    // A cheaper private proof that never closes the peer's ordinary region
    // cannot settle its owner. Preserve both prefixes for one shared repair.
    fn displaced_owner(&self, other: &Self) -> bool {
        if self.round() != other.round()
            || self.forest.zip(other.forest).is_none_or(|(a, b)| a != b)
        {
            return false;
        }
        match (self.repair, other.repair) {
            (Some(a), Some(b)) if a.closed.is_none() && b.closed.is_some() => a.cost < b.cost,
            (Some(a), Some(b)) if a.closed.is_some() && b.closed.is_none() => b.cost < a.cost,
            _ => false,
        }
    }
}

impl DecisionCache {
    pub(in crate::parse) fn invalidate_cohort(&mut self) {
        self.recognizers.cohort.clear();
    }

    pub(in crate::parse) fn has_cohort(&self) -> bool {
        !self.recognizers.cohort.is_empty()
    }

    pub(in crate::parse) fn cohort_action(
        &mut self,
        decision: u32,
        cursor: ProbeCursor,
        states: &[State],
        debt: u32,
        dynamic: i64,
        control: Option<&dyn Control>,
    ) -> Option<Action> {
        let cache = &mut self.recognizers;
        if cache.cohort.is_empty() {
            return None;
        }
        let mut head = EMPTY;
        for state in states.iter().filter(|s| !s.extra) {
            head = cache.push(head, state.state)?;
        }
        permit(control, Phase::Recognize, cursor.pos, states.len() + 1).then(|| {
            cache
                .cohort
                .get(&(
                    Key {
                        decision,
                        cursor,
                        caller: head,
                    },
                    debt,
                    dynamic,
                    states.to_vec(),
                ))
                .copied()
        })?
    }
}

impl Work {
    // The selection law (`Handle`): later versions (by `slot`) merge into the
    // earliest in turn; a merge keeps the earlier reading unless both are finished,
    // their meeting nodes (`top`) differ in child count, or one merged version
    // (`joined`) split in-round meets its paused path at a node of another
    // symbol, when the strictly smaller subtree wins; at a node of the same
    // symbol the paused path stays (`merge`). A converged round always selects.
    #[allow(clippy::option_option)]
    pub(super) fn winner(
        &self,
        origin: Option<usize>,
        control: Option<&dyn Control>,
    ) -> Option<Option<usize>> {
        self.winner_with(
            |_, c| origin.is_none_or(|origin| c.origin == origin),
            control,
        )
        .map(Some)
    }

    pub(super) fn winner_with(
        &self,
        keep: impl Fn(usize, &Candidate) -> bool + Copy,
        control: Option<&dyn Control>,
    ) -> Option<usize> {
        let candidates = || {
            self.candidates
                .iter()
                .enumerate()
                .filter(|&(i, c)| keep(i, c))
        };
        let (first_index, first) = candidates().next()?;
        if candidates().nth(1).is_none() {
            return Some(first_index);
        }
        let equivalent = candidates().all(|(_, c)| {
            c.forced.is_none()
                && c.head == first.head
                && c.cursor == first.cursor
                && c.look == first.look
                && c.accepted == first.accepted
        });
        if !equivalent && !candidates().all(|(_, c)| c.accepted) {
            return None;
        }
        if !first.accepted && self.unresolved_cost_with(keep, control)? {
            return None;
        }
        let score = candidates().map(|(_, c)| c.score).max()?;
        let mut best = candidates()
            .filter_map(|(i, candidate)| (candidate.score == score).then_some(i))
            .collect::<Vec<_>>();
        best.sort_by(|&a, &b| (&self.candidates[a].slot, a).cmp(&(&self.candidates[b].slot, b)));
        let mut winner = *best.first()?;
        for &i in &best[1..] {
            let (kept, other) = (&self.candidates[winner], &self.candidates[i]);
            let work = 1 + kept.order.len().min(other.order.len());
            if !permit(control, Phase::Recognize, kept.cursor.pos, work) {
                return None;
            }
            let mut merged_in_round = false;
            if kept.joined == other.joined && !kept.accepted && !other.accepted {
                let steps = 1 + kept.walk.len().max(kept.last.len());
                if !permit(control, Phase::Recognize, kept.cursor.pos, steps) {
                    return None;
                }
                let ((a, made_a, from_a), (b, made_b, from_b)) = (other.round(), kept.round());
                // The in-round laws need one merged version at the round's
                // start: both entered one state with this token. Readings that
                // split earlier are separate versions; they merge only after
                // their shifts. Go `x := B[c.D](v)` keeps the
                // type_conversion_expression reading (version 0), whose walk
                // merely is shorter than call_expression's.
                if from_a.is_none() || from_a != from_b {
                } else if !a.is_empty() && a == b {
                    // One merged version's pop reached a single node over both
                    // paths: the reference compares the children (`select`).
                    merged_in_round = true;
                } else if let Some((x, y)) = version_law::meeting(a, b) {
                    // The nodes the two reductions into the meeting state
                    // left on top: the reference merges their links.
                    let same = match (
                        made_a.get(x).copied().flatten(),
                        made_b.get(y).copied().flatten(),
                    ) {
                        (Some(p), Some(q)) => p == q,
                        _ => same_rec_meeting(
                            other.order.iter().rev(),
                            kept.order.iter().rev(),
                        ),
                    };
                    if same {
                        winner = i;
                        continue;
                    }
                    merged_in_round = true;
                }
            }
            if !merged_in_round && kept.look.is_some() && !kept.accepted {
                // Separate versions merge only once both shifted (condense):
                // the identical reductions still due may enclose the fork in
                // one node of one symbol and child count, which keeps the
                // earlier version. Dart `{super.key, required this.title}`
                // keeps the `required` keyword: `_default_named_parameter`
                // differs in child count, `optional_formal_parameters_repeat2`
                // above it does not.
                return None;
            }
            let compared = kept.accepted
                || merged_in_round
                || matches!((kept.top, other.top), (Some(a), Some(b)) if a != b);
            let inner = other.inner_order(kept);
            if (compared || inner.is_some())
                && compare_rec_handles(other.order.iter().rev(), kept.order.iter().rev()).or(inner)
                    == Some(std::cmp::Ordering::Less)
            {
                winner = i;
            }
        }
        Some(winner)
    }
}

impl Work {
    // Occupied width follows the same progress-weighted debt law as recovery.
    // Unknown progress or a repaired ordinary value cannot eliminate a caller.
    pub(super) fn prune_repair_cost(
        &mut self,
        cache: &mut Cache,
        seeds: &[CohortSeed<'_>],
        control: Option<&dyn Control>,
    ) -> Option<bool> {
        if self.candidates.iter().all(|c| c.progress.is_none()) {
            return Some(false);
        }
        let mut changed = false;
        let mut i = 0;
        while i < self.candidates.len() {
            let current = &self.candidates[i];
            let mut remove = false;
            for other in &self.candidates {
                if !permit(control, Phase::Recognize, current.cursor.pos, 1) {
                    return None;
                }
                if current.origin == other.origin
                    || current.cursor != other.cursor
                    || current.accepted
                    || other.accepted
                    || !other.progress.is_some_and(|nodes| {
                        crate::parse::recovery::progress_dominates(
                            seeds[other.origin].2,
                            nodes,
                            seeds[current.origin].2,
                        )
                    })
                {
                    continue;
                }
                let Some(states) = cache
                    .shapes
                    .snapshot(other.shape, control, other.cursor.pos)
                else {
                    continue;
                };
                if !permit(control, Phase::Recognize, current.cursor.pos, states.len()) {
                    return None;
                }
                if !states.iter().any(|s| !s.extra && s.has_error) {
                    remove = true;
                    break;
                }
            }
            if remove {
                cache.recycle(self.candidates.remove(i));
                changed = true;
            } else {
                i += 1;
            }
        }
        Some(changed)
    }

    #[allow(clippy::too_many_arguments, clippy::cast_possible_truncation)]
    pub(super) fn new(
        language: &Language,
        decision: u32,
        head: u32,
        start: ProbeCursor,
        before: Option<ProbeCursor>,
        shape: Option<u32>,
        token: Option<Token>,
        cache: &mut Cache,
    ) -> Option<Self> {
        let plan = language.deferred.plans.get(decision as usize).ok()?;
        let entry = plan.recognizer.as_ref();
        let symbol = entry.map(|e| e.token).or_else(|| token.map(|t| t.symbol))?;
        // A minimized plan can be shared by several states; the actual cell
        // witnesses the head when it differs from the stored start state.
        let top = cache.top(head)?;
        let holds = || {
            language
                .table
                .actions(top, symbol)
                .iter()
                .any(|a| matches!(*a, Action::Deferred { decision: d } if d == decision))
        };
        if entry.is_none_or(|e| top != e.state) && !holds() {
            return None;
        }
        if plan.actions.is_empty()
            || plan.actions.len() > MAX_DECISION_REGISTERS
            || entry.is_some_and(|e| e.ranks.len() != plan.actions.len())
        {
            return None;
        }
        let key = Key {
            decision,
            cursor: start,
            caller: head,
        };
        let pending = Held {
            symbol,
            lexed_in: top,
            after: start,
            before,
            extras: 0,
            token,
        };
        let depth = cache.nodes.get(head as usize)?.depth;
        let mut candidates = cache.lists.pop().unwrap_or_default();
        candidates.clear();
        for (index, &a) in plan.actions.iter().enumerate() {
            let version = entry.map_or(index as u16, |e| e.ranks[index].map_or(0, |r| r.0));
            let cursor = before.unwrap_or(start);
            let spare = cache.spares.pop().unwrap_or_default();
            let mut candidate = Candidate::new(
                CandidateInit {
                    initial: a,
                    version,
                    joined: index,
                    head,
                    entry: top,
                    low: depth + 1,
                    cursor,
                    look: pending,
                },
                spare,
            );
            candidate.shape = shape;
            candidates.push(candidate);
        }
        let mut pasts = cache.lists.pop().unwrap_or_default();
        pasts.clear();
        Some(Self {
            key,
            geometry: shape.is_some(),
            shared_fork: false,
            finish_tie: false,
            seed_width: (entry.is_some()
                && plan
                    .actions
                    .iter()
                    .all(|a| matches!(a, Action::Reduce { .. })))
            .then_some(candidates.len()),
            candidates,
            failed: None,
            pasts,
            pasts_refused: false,
            literal_frontier: None,
            index: 0,
            floor: depth,
        })
    }

    pub(super) fn repair_joined(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
        usage: ProofUse,
    ) {
        if self.pasts.is_empty() {
            return;
        }
        let Some(preferred) = &self.failed else {
            return;
        };
        let look = preferred.look.and_then(|held| {
            Some(ProbeToken {
                token: held.token?,
                after: held.after,
                extras: held.extras,
            })
        });
        let n = self.pasts.len() + 1;
        let width = self
            .pasts
            .iter()
            .chain([preferred])
            .map(|c| c.slot.len())
            .max()
            .unwrap_or(0);
        if !permit(
            control,
            Phase::Recognize,
            preferred.cursor.pos,
            n.saturating_mul(1 + n.saturating_mul(width)),
        ) {
            return;
        }
        let mut group: Vec<_> = self
            .pasts
            .iter()
            .enumerate()
            .chain([(self.pasts.len(), preferred)])
            .collect();
        // Precedence orders versions, not the individual histories of a version
        // that already merged. Later reductions can equalize their scores.
        group.sort_by_cached_key(|&(_, c)| {
            let score = self
                .pasts
                .iter()
                .chain([preferred])
                .filter(|peer| peer.joined == c.joined)
                .map(|peer| peer.score)
                .fold(c.score, i64::max);
            (std::cmp::Reverse(score), c.slot.as_slice())
        });
        if Self::order_repaired_pair(language, &mut group, control).is_none() {
            return;
        }
        let states = group
            .iter()
            .map(|(_, c)| {
                Some((
                    cache.shapes.snapshot(c.shape, control, c.cursor.pos)?,
                    c.score,
                ))
            })
            .collect::<Option<Vec<_>>>();
        let Some(states) = states else { return };
        let displaced_owner = self.pasts.iter().any(|past| {
            past.displaced_owner(preferred)
                || self.shares_literal_frontier(past, preferred)
                || past.shared_return(preferred, cache, probe, control, self.key.cursor.pos)
        });
        let Some(winner) =
            probe.repair_joined(states, preferred.cursor, look, displaced_owner, usage)
        else {
            return;
        };
        let Some(selected) = group.get(winner).map(|(index, _)| *index) else {
            return;
        };
        if selected < self.pasts.len() {
            let winner = self.pasts.swap_remove(selected);
            if let Some(previous) = self.failed.replace(winner) {
                self.pasts.push(previous);
            }
        }
        self.floor = 0;
    }

    pub(super) fn floor(&self) -> usize {
        self.candidates
            .iter()
            .fold(self.floor, |f, c| f.min(c.floor))
    }
    pub(super) fn clear_failed(&mut self, cache: &mut Cache) {
        self.pasts_refused = false;
        if let Some(dead) = self.failed.take() {
            cache.recycle(dead);
        }
        for past in self.pasts.drain(..) {
            cache.recycle(past);
        }
    }
    pub(super) fn condense_capacity(
        &mut self,
        cache: &mut Cache,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let n = self.candidates.len();
        if n <= version_law::MAX_VERSIONS {
            return Some(());
        }
        if !permit(
            control,
            Phase::Recognize,
            self.key.cursor.pos,
            n.saturating_mul(5 * version_law::MAX_VERSIONS),
        ) {
            return None;
        }
        let kept = version_law::retained_groups(
            self.candidates
                .iter()
                .map(|c| (c.slot[1], (c.cursor, cache.top(c.head), c.accepted))),
        );
        for index in (0..n).rev() {
            let c = &self.candidates[index];
            let group = (c.cursor, cache.top(c.head), c.accepted);
            if !kept.iter().flatten().any(|v| v.1 == group) {
                let dead = self.candidates.remove(index);
                self.floor = self.floor.min(dead.floor);
                cache.recycle(dead);
            }
        }
        Some(())
    }
    fn unresolved_cost_with(
        &self,
        keep: impl Fn(usize, &Candidate) -> bool + Copy,
        control: Option<&dyn Control>,
    ) -> Option<bool> {
        let candidates = self
            .candidates
            .iter()
            .enumerate()
            .filter(|&(i, c)| keep(i, c))
            .map(|(_, c)| c);
        let first = candidates.clone().next()?;
        let n = candidates.clone().count();
        if !permit(
            control,
            Phase::Recognize,
            first.cursor.pos,
            n.saturating_mul(n),
        ) {
            return None;
        }
        Some(candidates.clone().any(|higher| {
            candidates.clone().any(|lower| {
                higher.score > lower.score
                    && higher.forest.zip(lower.forest).is_some_and(|(a, b)| a > b)
            })
        }))
    }

    fn compare_joined_repair(
        &mut self,
        language: &Language,
        cache: &Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
        dead: &mut Candidate,
        joined_prefix: bool,
    ) -> (std::cmp::Ordering, bool, bool) {
        let Some(previous) = &mut self.failed else {
            return (std::cmp::Ordering::Equal, false, false);
        };
        let needs_witness = dead
            .forest
            .zip(previous.forest)
            .is_some_and(|(a, b)| a != b)
            || probe.repair_available()
                && dead.round() == previous.round()
                && (joined_prefix
                    || dead
                        .look
                        .is_none_or(|look| look.symbol != crate::language::END));
        if !needs_witness {
            return (std::cmp::Ordering::Equal, false, false);
        }
        // The result depends on spans and the caller's public forest.
        // Prevent state-only exact/suffix/cover memoization up the call.
        // Missing geometry cannot produce a witness. Keep that state-only
        // result in its own memo namespace; private refusal still propagates.
        if dead.shape.is_some() || previous.shape.is_some() || !probe.repair_available() {
            self.floor = 0;
        }
        let (Some(a), Some(b)) = (
            dead.witness(cache, probe, control),
            previous.witness(cache, probe, control),
        ) else {
            return (std::cmp::Ordering::Equal, false, false);
        };
        // Equal observed forests have not selected an enclosing owner.
        // A private repair that completes one cannot price that owner
        // against a peer that never reached the same ordinary region.
        let displaced = dead.round() == previous.round()
            && dead
                .forest
                .zip(previous.forest)
                .is_some_and(|(a, b)| a == b)
            && a.closed.is_some() != b.closed.is_some();
        let mut cost = std::cmp::Ordering::Equal;
        if !displaced {
            cost = b.cost.cmp(&a.cost);
            // Both plans accepted a document: compare the complete
            // scores, including reductions that followed the repair.
            if !a.eof && !b.eof {
                cost = cost.then(
                    (i128::from(dead.score) + i128::from(a.dynamic))
                        .cmp(&(i128::from(previous.score) + i128::from(b.dynamic))),
                );
            }
        }
        let same_leaf_close =
            a.leaf_body_closer.is_some() && a.leaf_body_closer == b.leaf_body_closer;
        // A shared closer leaves the earned prefix precedence intact.
        let settled = !displaced
            && cost.is_eq()
            && !same_leaf_close
            && dead.joined == previous.joined
            && dead.score != previous.score
            && a.selected
                .zip(b.selected)
                .and_then(|(a, b)| a.compare(b, dead.score, previous.score))
                .is_some_and(std::cmp::Ordering::is_eq);
        let meeting = a
            .closed
            .zip(b.closed)
            .and_then(|(a, b)| a.compare(b, dead.score, previous.score))
            .filter(|order| *order != std::cmp::Ordering::Equal);
        if cost == std::cmp::Ordering::Equal
            && let Some(order) = meeting.or_else(|| {
                (joined_prefix && dead.round() == previous.round())
                    .then(|| Self::compare_finished_prefixes(language, a, b))
                    .flatten()
            })
        {
            cost = order;
        }
        // A strict normal enclosing winner settles the prefix; a later ERROR
        // cannot compare its discarded inner wrapper.
        let enclosed = a.eof
            && b.eof
            && meeting.is_none()
            && dead
                .look
                .is_none_or(|look| look.symbol != crate::language::END);
        (cost, enclosed, settled)
    }

    fn is_compatible_failure(
        &self,
        cache: &Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
        dead: &Candidate,
        joined: bool,
        checkpoint: bool,
    ) -> bool {
        if checkpoint || self.key.caller == EMPTY {
            return checkpoint;
        }
        let Some(previous) = self.failed.as_ref() else {
            return false;
        };
        if self.shares_literal_frontier(dead, previous) {
            return true;
        }
        let common_return = (probe.repair_available() || dead.cursor.pos > self.key.cursor.pos)
            && dead.shared_return(previous, cache, probe, control, self.key.cursor.pos);
        common_return || (joined && probe.repair_available() && dead.displaced_owner(previous))
    }

    #[allow(clippy::too_many_arguments)]
    fn prefers_dead_over_failed(
        &self,
        language: &Language,
        cache: &Cache,
        control: Option<&dyn Control>,
        dead: &Candidate,
        (joined, compatible, exhausted, cost, enclosed, settled): (
            bool,
            bool,
            bool,
            std::cmp::Ordering,
            bool,
            bool,
        ),
    ) -> bool {
        let work = 3
            + dead.slot.len()
            + self.failed.as_ref().map_or(0, |previous| {
                let (a, am, _) = dead.round();
                let (b, bm, _) = previous.round();
                2 + previous.slot.len()
                    + dead.order.len().min(previous.order.len())
                    + a.len().min(b.len())
                    + am.len().min(bm.len())
            });
        if !permit(control, Phase::Recognize, dead.cursor.pos, work) {
            return false;
        }
        let Some(previous) = self.failed.as_ref() else {
            return true;
        };
        if !compatible
            && let Some(before) = self.precedes_paused_family(dead, cache, control)
        {
            return before;
        }
        let shared_eof_shift = joined
            && dead
                .look
                .is_some_and(|look| look.symbol == crate::language::END)
            && dead.shares_shifted_punctuation(previous, language, cache);
        let ordering = dead
            .cursor
            .pos
            .cmp(&previous.cursor.pos)
            .then(cost)
            .then_with(|| {
                if settled
                    || shared_eof_shift
                        && dead.head == previous.head
                        && dead.ends_after_separators()
                {
                    previous.slot.cmp(&dead.slot)
                } else {
                    dead.score.cmp(&previous.score)
                }
            });
        match ordering {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => {
                if exhausted && let Some(order) = dead.exhausted_order(previous) {
                    return order;
                }
                if joined
                    && dead.look.is_some()
                    && (dead.round() != previous.round() || enclosed)
                    && !(shared_eof_shift && dead.joined == previous.joined)
                {
                    match compare_rec_handles(dead.order.iter().rev(), previous.order.iter().rev())
                        .or_else(|| dead.inner_order(previous))
                    {
                        Some(std::cmp::Ordering::Less) => return true,
                        Some(std::cmp::Ordering::Greater) => return false,
                        _ => {}
                    }
                }
                dead.slot < previous.slot
            }
        }
    }

    pub(super) fn block_current(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) {
        let mut dead = self.candidates.remove(self.index);
        self.floor = self.floor.min(dead.floor);
        let joined = self.failed.as_ref().is_some_and(|previous| {
            dead.cursor == previous.cursor
                && dead.look == previous.look
                && cache
                    .top(dead.head)
                    .zip(cache.top(previous.head))
                    .is_some_and(|(a, b)| a == b)
        });
        let checkpoint = joined
            && self.key.caller != EMPTY
            && dead
                .look
                .and_then(|held| {
                    Some(ProbeToken {
                        token: held.token?,
                        after: held.after,
                        extras: held.extras,
                    })
                })
                .is_some_and(|look| probe.repair_joined_available(dead.cursor, look))
            && self.failed.as_ref().is_some_and(|p| p.joined == dead.joined);
        let joined_prefix = joined
            && self
                .failed
                .as_ref()
                .is_some_and(|peer| dead.head != peer.head && dead.joined == peer.joined);
        let (cost, enclosed, settled) = if joined {
            self.compare_joined_repair(language, cache, probe, control, &mut dead, joined_prefix)
        } else {
            (std::cmp::Ordering::Equal, false, false)
        };
        let compatible =
            self.is_compatible_failure(cache, probe, control, &dead, joined, checkpoint);
        if !joined
            && !compatible
            && let Some(previous) = &mut self.failed
        {
            Candidate::order_split_end(&mut dead, previous);
        }
        // A partial group is not a proof. Refusal stays sticky until a new
        // frontier replaces the preferred failure or ordinary parsing advances.
        let shared = compatible
            && !self.pasts_refused
            && self.pasts.len() + 2 <= crate::parse::facts::BASES;
        if compatible && !shared {
            self.pasts_refused = true;
            for past in self.pasts.drain(..) {
                cache.recycle(past);
            }
        }
        let exhausted = joined_prefix
            && !compatible
            && self.witness_exhausted_returns(&mut dead, cache, probe, control);
        let better = self.prefers_dead_over_failed(
            language,
            cache,
            control,
            &dead,
            (joined, compatible, exhausted, cost, enclosed, settled),
        );
        if better {
            if !compatible {
                self.pasts_refused = false;
            }
            if let Some(previous) = self.failed.replace(dead) {
                if shared {
                    self.pasts.push(previous);
                } else {
                    cache.recycle(previous);
                    for past in self.pasts.drain(..) {
                        cache.recycle(past);
                    }
                }
            }
        } else if shared {
            self.pasts.push(dead);
        } else {
            cache.recycle(dead);
        }
    }
}
