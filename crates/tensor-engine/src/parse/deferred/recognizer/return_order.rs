//! A shared reduction can return to several distinct LR callers. Its first
//! return keeps the active slot; additional returns are appended after all
//! parked slots. A later split by the active return appends behind those peers.
use super::super::{
    DecisionCache, MAX_DECISION_REGISTERS, Probe, ProbeCursor, ProbeToken, ProofUse,
    RepairWitness, choose_with_control, permit, plan,
    version_law::{self, Slot},
};
use super::model::{
    Cache, Candidate, Outcome, PENDING, Step, Work, compare_rec_handles, ends_after_separators,
};
use super::returns::Returns;
use crate::control::{Control, Phase};
use crate::language::{END, Language};
use crate::table::Action;

impl Candidate {
    fn record_nested_shift(&mut self, plan: &super::super::DecisionPlan, look: super::Held) {
        if self.slot.len() == self.returned_spawns + 2 {
            self.nested_shift = match (plan.actions.first(), look.token) {
                (
                    Some(Action::Shift {
                        state,
                        extra: false,
                    }),
                    Some(token),
                ) if plan
                    .recognizer
                    .as_ref()
                    .is_some_and(|r| r.ranks.first() == Some(&None))
                    && token.start < token.end
                    && look.extras == 0 =>
                {
                    let fork = ProbeToken {
                        token,
                        after: look.after,
                        extras: 0,
                    };
                    let born = (self.kept || self.returned_spawns != 0)
                        .then(|| self.cursor.pos.saturating_add(1));
                    Some((fork, *state, born))
                }
                _ => None,
            };
        }
    }

    pub(super) fn exhausted_order(&self, other: &Self) -> Option<bool> {
        match (self.repair, other.repair) {
            // A halted forest with the same complete price yields to the
            // later history. An accepting caller keeps ordinary ordering.
            (Some(a), Some(b)) if a.eof && b.eof && a.cost == b.cost && a.dynamic == b.dynamic => {
                Some(self.slot > other.slot)
            }
            (None, None) => {
                compare_rec_handles(self.order.iter().rev(), other.order.iter().rev())
                    .filter(|order| order.is_lt())
                    .map(|_| true)
            }
            _ => None,
        }
    }
}

impl DecisionCache {
    pub(super) fn certify_returns(
        &mut self,
        language: &Language,
        probe: &mut impl Probe,
        start: ProbeCursor,
        ordinary: Action,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let states = probe.returns_context()?;
        if !permit(control, Phase::Recognize, start.pos, states.len())
            || states.iter().any(|s| s.has_error)
        {
            return None;
        }
        let states = states.to_vec();
        let look = ProbeToken {
            token: probe.initial()?,
            after: start,
            extras: 0,
        };
        self.explore_cohort(
            language,
            probe,
            look,
            &[(&states, start, 0, 0, false, None)],
            control,
            (None, Some(ordinary)),
        )?;
        Some(())
    }
}

impl Work {
    /// At a shared receiver, lexical exhaustion identifies the end without
    /// supplying an END token the receiver could reduce on. If the histories
    /// took the same last transition path, keep their established order.
    pub(super) fn witness_exhausted_returns(
        &mut self,
        candidate: &mut Candidate,
        cache: &Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> bool {
        let Some(previous) = &mut self.failed else {
            return false;
        };
        if candidate.look.is_some()
            || candidate.forest.is_none()
            || candidate.forest != previous.forest
            || !probe.repair_available()
            || !probe.at_input_end(candidate.cursor)
        {
            return false;
        }
        let (a, a_nodes, a_entry) = candidate.round();
        let (b, b_nodes, b_entry) = previous.round();
        if !permit(
            control,
            Phase::Recognize,
            candidate.cursor.pos,
            1 + a.len().min(b.len()) + a_nodes.len().min(b_nodes.len()),
        ) || (a, a_nodes, a_entry) == (b, b_nodes, b_entry)
        {
            return false;
        }
        // The recovery result depends on whole caller stacks and their spans.
        self.floor = 0;
        candidate.witness(cache, probe, control);
        previous.witness(cache, probe, control);
        true
    }

    fn after_advance(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        from: ProbeCursor,
    ) -> Option<()> {
        let candidate = self.candidates.get(self.index)?;
        let empty_shift = candidate.empty_shift && candidate.look.is_none();
        // Closing a scanner frame finishes the current byte's syntax in
        // this slot. Reobserve it before giving the next slot its turn.
        let closed_frame = empty_shift
            && candidate.cursor.pos == from.pos
            && candidate.cursor.snapshot != from.snapshot
            && candidate
                .node
                .is_some_and(|(symbol, _)| language.scanner.closes_scanner_frame(symbol));
        if self.failed.as_ref().is_none_or(|failed| {
            candidate.accepted
                || candidate.cursor.pos > failed.cursor.pos
                || empty_shift
                    && candidate.cursor == failed.cursor
                    && failed.look.is_some_and(|look| {
                        look.symbol == END
                            || closed_frame
                                && candidate.joined == failed.joined
                                && look.token.is_some_and(|token| token.start < token.end)
                    })
        }) {
            self.clear_failed(cache);
        }
        self.index += usize::from(!closed_frame);
        Some(())
    }

    /// Retain the proved root order when the two histories need a joined repair.
    pub(super) fn order_repaired_pair(
        language: &Language,
        group: &mut [(usize, &Candidate)],
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let [(_, left), (_, right)] = group else {
            return Some(());
        };
        if let (Some(a), Some(b)) = (left.repair, right.repair)
            && left.joined == right.joined
            && left.cursor == right.cursor
            && left.look == right.look
            && a.cost == b.cost
            && i128::from(left.score) + i128::from(a.dynamic)
                == i128::from(right.score) + i128::from(b.dynamic)
            && Self::compare_finished_prefixes(language, b, a) == Some(std::cmp::Ordering::Greater)
        {
            let round = left.round();
            if !permit(
                control,
                Phase::Recognize,
                left.cursor.pos,
                round.0.len() + round.1.len() + 1,
            ) {
                return None;
            }
            if round == right.round() {
                group.swap(0, 1);
            }
        }
        Some(())
    }

    /// A shared rejection can leave two equally priced accepted documents
    /// with different root arities. Compare the completed root productions
    /// when both repairs enclose the same retained prefix.
    pub(super) fn compare_finished_prefixes(
        language: &Language,
        left: RepairWitness,
        right: RepairWitness,
    ) -> Option<std::cmp::Ordering> {
        let (left_root, right_root) = left.selected.zip(right.selected)?;
        if left.eof
            || right.eof
            || (left_root.state, left_root.start, left_root.end)
                != (right_root.state, right_root.start, right_root.end)
            || language.table.actions(left_root.state, END) != [Action::Accept]
        {
            return None;
        }
        let a = language.productions.get(left_root.production as usize)?;
        let b = language.productions.get(right_root.production as usize)?;
        (a.lhs == b.lhs).then(|| b.rhs.len().cmp(&a.rhs.len()))
    }

    #[allow(clippy::option_option)]
    pub(super) fn finished_winner(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> Option<Option<usize>> {
        if let [left, right] = self.candidates.as_mut_slice() {
            Candidate::certify_split_return(left, right, language, cache, probe);
        }
        if self.shares_rejected_end(language, cache, probe, control) {
            return None;
        }
        if !self.finish_tie {
            self.finish_tie = self.shares_accepting_end(language, cache, probe, control);
        }
        if self.finish_tie && self.candidates.iter().any(|candidate| !candidate.accepted) {
            return None;
        }
        self.winner(None, control)
    }

    // At a joined punctuation boundary, let the common rejection reach
    // recovery before dynamic precedence can select an inner reading. The
    // lexer must observe EOF across separators without changing its snapshot.
    fn shares_rejected_end(
        &self,
        language: &Language,
        cache: &Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> bool {
        let Some((first, peers)) = self.candidates.split_first() else {
            return false;
        };
        if peers.is_empty()
            || first.accepted
            || first.look.is_some()
            || first.forced.is_some()
            || first.repair.is_some()
            || first.empty_shift
            || !peers.iter().any(|peer| peer.score != first.score)
            || !permit(
                control,
                Phase::Recognize,
                first.cursor.pos,
                self.candidates.len(),
            )
        {
            return false;
        }
        let Some(state) = cache.top(first.head) else {
            return false;
        };
        language.table.actions(state, END).is_empty()
            && peers.iter().all(|peer| {
                !peer.accepted
                    && peer.look.is_none()
                    && peer.forced.is_none()
                    && peer.repair.is_none()
                    && peer.head == first.head
                    && peer.cursor == first.cursor
                    && first.shares_shifted_punctuation(peer, language, cache)
            })
            && probe
                .token(state, first.cursor)
                .is_some_and(|look| ends_after_separators(first.cursor, look))
    }

    // A zero-width shift can put both readings at one head without advancing
    // the input. If that exact head observes END and can finish on it, let both
    // reach accept so the finished-subtree order resolves the tie.
    fn shares_accepting_end(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> bool {
        let Some((first, rest)) = self.candidates.split_first() else {
            return false;
        };
        if rest.is_empty()
            || !self.candidates.iter().all(|c| {
                c.empty_shift
                    && !c.accepted
                    && c.look.is_none()
                    && c.forced.is_none()
                    && c.repair.is_none()
                    && c.head == first.head
                    && c.cursor == first.cursor
                    && c.score == first.score
            })
        {
            return false;
        }
        let mut head = first.head;
        let Some(state) = cache.top(head) else {
            return false;
        };
        let cursor = first.cursor;
        if probe
            .token(state, cursor)
            .is_none_or(|look| look.token.symbol != END)
        {
            return false;
        }
        for _ in 0..crate::parse::facts::STEPS {
            if !permit(control, Phase::Recognize, cursor.pos, 1) {
                return false;
            }
            let Some(state) = cache.top(head) else {
                return false;
            };
            match cache.single(language, state, END) {
                Some(Action::Accept) => return true,
                Some(Action::Reduce {
                    production,
                    child_count,
                }) => {
                    let Some(parent) = cache.pop(head, child_count, control, cursor.pos) else {
                        self.floor = 0;
                        return false;
                    };
                    let next = (|| {
                        self.floor = self.floor.min(cache.nodes.get(parent as usize)?.depth);
                        let state = cache.top(parent)?;
                        let lhs = language.productions.get(production as usize)?.lhs;
                        let target = cache.goto(language, state, lhs)?;
                        cache.push(parent, target)
                    })();
                    let Some(next) = next else { return false };
                    head = next;
                }
                _ => return false,
            }
        }
        false
    }

    /// A paused version competes by its best score and earliest slot. The
    /// repair price that selected a path *within* it does not rank its peers.
    pub(super) fn precedes_paused_family(
        &self,
        dead: &Candidate,
        cache: &Cache,
        control: Option<&dyn Control>,
    ) -> Option<bool> {
        let kept = self.failed.as_ref()?;
        let (left, right) = (dead.look?, kept.look?);
        if self.pasts.is_empty()
            // A past merge does not keep two subsequently split LR heads in one slot.
            || dead.joined == kept.joined && cache.top(dead.head) == cache.top(kept.head)
            || dead.cursor != kept.cursor
            || left.token.is_none()
            || left.symbol == crate::language::END
            || left.symbol != right.symbol
            || left.token != right.token
            || left.after != right.after
            || left.extras != right.extras
        {
            return None;
        }
        let mut score = kept.score;
        let mut first = &kept.slot;
        for peer in &self.pasts {
            if !permit(
                control,
                Phase::Recognize,
                dead.cursor.pos,
                peer.slot.len() + 1,
            ) || peer.joined != kept.joined
                || cache.top(peer.head) != cache.top(kept.head)
            {
                return None;
            }
            score = score.max(peer.score);
            first = first.min(&peer.slot);
        }
        Some(dead.score > score || dead.score == score && &dead.slot < first)
    }

    pub(super) fn order_returns(&mut self, control: Option<&dyn Control>) -> Option<bool> {
        let cs = &mut self.candidates;
        if cs.len() < 3 {
            return Some(false);
        }
        let first = &cs[0];
        let Some(held) = first.look else {
            return Some(false);
        };
        let (walk, _, entry) = first.round();
        if entry.is_none()
            || first.split_at == Some(held.after)
            || cs.iter().any(|c| {
                c.cursor != first.cursor
                    || c.joined != first.joined
                    || c.round().2 != entry
                    || c.look != Some(held)
                    || c.accepted
            })
        {
            return Some(false);
        }
        let n = cs.len();
        let length = cs.iter().map(|c| c.round().0.len()).max()?;
        if !permit(
            control,
            Phase::Recognize,
            first.cursor.pos,
            n.saturating_mul(n).saturating_mul(length + 1),
        ) {
            return None;
        }
        let depth = (0..walk.len())
            .find(|&depth| cs.iter().any(|c| c.round().0.get(depth) != walk.get(depth)));
        let Some(depth) = depth else {
            return Some(false);
        };
        let mut order: Vec<_> = (0..n).collect();
        order.sort_by_key(|&i| &cs[i].slot);
        let split = |ids: &[usize], depth: usize| -> Option<Vec<Vec<usize>>> {
            let node = cs[*ids.first()?].round().1.get(depth)?.as_ref()?;
            let mut groups: Vec<Vec<usize>> = Vec::new();
            for &i in ids {
                let (walk, nodes, _) = cs[i].round();
                if nodes.get(depth)?.as_ref()? != node {
                    return None;
                }
                let state = walk.get(depth)?;
                if let Some(group) = groups
                    .iter_mut()
                    .find(|g| cs[g[0]].round().0.get(depth) == Some(state))
                {
                    group.push(i);
                } else {
                    groups.push(vec![i]);
                }
            }
            Some(groups)
        };
        let Some(mut groups) = split(&order, depth) else {
            return Some(false);
        };
        if groups.len() < 2 || groups.len() == n {
            return Some(false);
        }
        let mut index = 0;
        while index < groups.len() {
            let mut depth = depth + 1;
            while groups[index].len() > 1 {
                let Some(mut next) = split(&groups[index], depth) else {
                    return Some(false);
                };
                depth += 1;
                if next.len() > 1 {
                    groups[index] = next.remove(0);
                    groups.extend(next);
                }
            }
            index += 1;
        }
        let ordered = groups.iter().flatten().copied();
        if ordered.clone().eq(order) {
            return Some(false);
        }
        for (rank, i) in ordered.enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            let rank_slot = rank as Slot;
            cs[i].slot.clear();
            cs[i].slot.extend_from_slice(&[0, rank_slot]);
            cs[i].split_at = Some(held.after);
            cs[i].kept = rank == 0;
        }
        Some(true)
    }

    // A nested choice can meet an enclosing peer while a third reading is
    // still distinct. Settle that normal meeting before a later failure
    // erases it, using the same completed-handle law as a whole-frame merge.
    pub(super) fn merge_normal(
        &mut self,
        cache: &mut Cache,
        preserve_links: bool,
        control: Option<&dyn Control>,
    ) -> Option<bool> {
        let mut changed = false;
        let mut inline_indices = [0usize; 32];
        let mut overflow_indices = Vec::new();
        let mut i = 0;
        while i < self.candidates.len() {
            let first = &self.candidates[i];
            let n = self.candidates.len();
            if !permit(control, Phase::Recognize, first.cursor.pos, n) {
                return None;
            }
            let matches_first = |other: &Candidate| {
                first.origin == other.origin
                    && first.forced.is_none()
                    && other.forced.is_none()
                    && first.head == other.head
                    && (!preserve_links || !Returns::distinct(cache, first, other, control))
                    && first.cursor == other.cursor
                    && first.look == other.look
                    && first.accepted == other.accepted
            };
            let Some(second) = (i + 1..n).find(|&j| matches_first(&self.candidates[j])) else {
                i += 1;
                continue;
            };
            let mut inline_len = 2usize;
            inline_indices[0] = i;
            inline_indices[1] = second;
            overflow_indices.clear();
            for (offset, candidate) in self.candidates[second + 1..n].iter().enumerate() {
                if matches_first(candidate) {
                    let j = second + 1 + offset;
                    if overflow_indices.is_empty() && inline_len < inline_indices.len() {
                        inline_indices[inline_len] = j;
                        inline_len += 1;
                    } else {
                        if overflow_indices.is_empty() {
                            overflow_indices.extend_from_slice(&inline_indices[..inline_len]);
                        }
                        overflow_indices.push(j);
                    }
                }
            }
            let indices: &[usize] = if overflow_indices.is_empty() {
                &inline_indices[..inline_len]
            } else {
                &overflow_indices
            };
            let storage = indices
                .iter()
                .map(|&j| self.candidates[j].copy_work() + 1)
                .sum();
            if !permit(control, Phase::Recognize, first.cursor.pos, storage) {
                return None;
            }
            let Some(winner) = self.winner_with(|idx, _| indices.contains(&idx), control) else {
                i += 1;
                continue;
            };
            let selected = if first.split_at == Some(first.cursor)
                && first.look.is_none()
                && indices.iter().all(|&j| {
                    let c = &self.candidates[j];
                    c.split_at == first.split_at
                        && c.score == first.score
                        && c.round().1.last() == first.round().1.last()
                }) {
                *indices.iter().min_by_key(|&&j| &self.candidates[j].slot)?
            } else {
                winner
            };
            let min_j = *indices.iter().min_by_key(|&&j| &self.candidates[j].slot)?;
            let kept = indices.iter().any(|&j| self.candidates[j].kept);
            changed |= indices.len() < n;
            if min_j != selected {
                let (lo, hi) = if min_j < selected {
                    let (left, right) = self.candidates.split_at_mut(selected);
                    (&mut left[min_j], &mut right[0])
                } else {
                    let (left, right) = self.candidates.split_at_mut(min_j);
                    (&mut right[0], &mut left[selected])
                };
                std::mem::swap(&mut hi.slot, &mut lo.slot);
            }
            self.candidates[selected].kept = kept;
            for &j in indices.iter().rev() {
                if j != selected {
                    let dead = self.candidates.remove(j);
                    self.floor = self.floor.min(dead.floor);
                    cache.recycle(dead);
                }
            }
            i = 0;
        }
        Some(changed)
    }
}

impl Work {
    // A projected merge can come from another caller. Validate the parked
    // reduction's goto against the walks on the conflict token, before the
    // next round reuses them. No extra lexing or stack traversal.
    fn settle_seed_order(
        &mut self,
        language: &Language,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let Some(n) = self.seed_width else {
            return Some(());
        };
        let cs = &mut self.candidates;
        if n != cs.len() || self.failed.is_some() || cs.iter().any(|c| c.accepted) {
            self.seed_width = None;
            return Some(());
        }
        if cs.iter().any(|c| c.look.is_some()) {
            return Some(());
        }
        self.seed_width = None;
        if cs.iter().enumerate().any(|(i, c)| {
            #[allow(clippy::cast_possible_truncation)]
            let idx = i as Slot;
            c.cursor != self.key.cursor || c.slot.as_slice() != [0, idx] || c.last.is_empty()
        }) {
            return Some(());
        }
        let mut indices = [0; MAX_DECISION_REGISTERS];
        let processing = &mut indices[..n];
        for (i, index) in processing.iter_mut().enumerate() {
            *index = i;
        }
        processing.sort_unstable_by_key(|&i| match cs[i].initial {
            Action::Reduce {
                production,
                child_count,
            } => (
                child_count,
                language.productions[production as usize].lhs,
                production,
            ),
            _ => unreachable!("seed order is for reduction forks"),
        });
        processing.rotate_right(1);
        if processing.iter().copied().eq(0..n) {
            return Some(());
        }
        let work = cs.iter().fold(n, |v, c| v.saturating_add(c.last.len()));
        if !permit(
            control,
            Phase::Recognize,
            self.key.cursor.pos,
            work.saturating_mul(n),
        ) {
            return None;
        }
        let mut slots = [0; MAX_DECISION_REGISTERS];
        let order = &mut slots[..n];
        version_law::place_after_hosts(processing, order, |active, parked| {
            cs[active].last.contains(&cs[parked].last[0])
        });
        for (rank, &index) in order.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            { cs[index].slot[1] = rank as Slot; }
            cs[index].kept = rank == 0;
        }
        Some(())
    }

    pub(super) fn finish_round(
        &mut self,
        language: &Language,
        cache: &mut Cache,
        byte: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        self.settle_seed_order(language, control)?;
        self.index = 0;
        for c in &mut self.candidates {
            c.begin_round();
        }
        // Shared stack top = one version (the finite product's
        // `join_shared_tops`): readings that just shifted into one state
        // at one position with different stacks join one group for good.
        let n = self.candidates.len() + usize::from(self.failed.is_some()) + self.pasts.len();
        if !permit(control, Phase::Recognize, byte, n.saturating_mul(n)) {
            return None;
        }
        self.join_shared_tops(cache);
        self.condense_round_slots(cache, control)
    }

    fn join_shared_tops(&mut self, cache: &Cache) {
        loop {
            let shared = |x: &Candidate, y: &Candidate| {
                x.joined < y.joined
                    && !x.accepted
                    && !y.accepted
                    && x.look.is_none()
                    && y.look.is_none()
                    && x.forced.is_none()
                    && y.forced.is_none()
                    && x.cursor == y.cursor
                    && x.head != y.head
                    && cache.top(x.head).is_some()
                    && cache.top(x.head) == cache.top(y.head)
            };
            let pair = self.candidates.iter().find_map(|x| {
                self.candidates
                    .iter()
                    .find(|y| shared(x, y))
                    .map(|y| (y.joined, x.joined))
            });
            let Some((from, to)) = pair else {
                break;
            };
            for c in self
                .candidates
                .iter_mut()
                .chain(self.failed.iter_mut())
                .chain(self.pasts.iter_mut())
            {
                if c.joined == from {
                    c.joined = to;
                }
            }
        }
    }

    fn condense_round_slots(
        &mut self,
        cache: &mut Cache,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        // Bound slot growth: densifying to ranks keeps their order. Once
        // every live reading shifted the token (a condense), a higher
        // accumulated dynamic precedence moves a version first, as in the
        // finite product's `canonicalize` (Swift `n.r(0) { p }`).
        let condensed = self
            .candidates
            .iter()
            .all(|c| c.accepted || (c.look.is_none() && c.forced.is_none()));
        let scored = condensed
            && self
                .candidates
                .iter()
                .any(|c| Some(c.score) != self.candidates.first().map(|f| f.score));
        if !(scored
            || condensed && self.candidates.len() > version_law::MAX_VERSIONS
            || self.candidates.iter().any(|c| c.slot.len() > 64))
        {
            return Some(());
        }
        // One merged stack top is one version: it moves by its best
        // score and keeps its members' order (`canonicalize`, Swift
        // statement `r(0) { a }`). A joined group stays one version
        // while an inner fork leaves its members out of phase: Swift
        // `G() { f(1) }` keeps the flat call_suffix.
        let merged = |a: &Candidate, b: &Candidate| {
            !a.accepted
                && !b.accepted
                && (a.joined == b.joined
                    || a.cursor == b.cursor
                        && cache.top(a.head).is_some()
                        && cache.top(a.head) == cache.top(b.head))
        };
        let keys = self
            .candidates
            .iter()
            .chain(self.failed.iter())
            .chain(self.pasts.iter())
            .map(|c| {
                let best = self
                    .candidates
                    .iter()
                    .chain(self.failed.iter())
                    .filter(|o| merged(c, o))
                    .map(|o| o.score)
                    .fold(c.score, i64::max);
                (
                    std::cmp::Reverse(if scored { best } else { 0 }),
                    c.slot.as_slice(),
                )
            })
            .collect::<Vec<_>>();
        let ranks = version_law::densify_refs(&keys)?;
        for (c, rank) in self
            .candidates
            .iter_mut()
            .chain(self.failed.iter_mut())
            .chain(self.pasts.iter_mut())
            .zip(ranks)
        {
            c.nested_shift = None;
            c.returned_spawns = 0;
            c.slot.clear();
            c.slot.extend_from_slice(&[0, rank]);
        }
        if condensed {
            self.condense_capacity(cache, control)?;
        }
        Some(())
    }

    pub(super) fn step_work(
        work: &mut Vec<Work>,
        language: &Language,
        cache: &mut DecisionCache,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        // Readings advance token-synchronously, like the reference's GLR
        // versions: one that already shifted waits while another live reading
        // still holds an earlier token. Readings that converge then meet at a
        // round boundary and are merged by score/order (`winner`) before a
        // later syntax error can kill only the shorter-reduction-chain leader.
        // PHP oracle: `function f(): void { $c = ; }` keeps `primitive_type`
        // (not `union_type`), as in the error-free parse. The least-advanced
        // live reading never waits, so a round always makes progress.
        let frame = work.last_mut()?;
        let current = frame.candidates.get(frame.index)?;
        let behind = |other: &Candidate| {
            other.phase.is_some_and(|(pos, held)| {
                pos < current.cursor.pos || pos == current.cursor.pos && held
            })
        };
        if current.look.is_none() && !current.accepted && frame.candidates.iter().any(behind) {
            frame.index += 1;
            return Some(());
        }
        let peer = frame.literal_peer(current, control);
        let candidate = frame.candidates.get_mut(frame.index)?;
        let from = candidate.cursor;
        match candidate.step(language, &mut cache.recognizers, probe, control, peer) {
            step @ (Step::Advanced | Step::SharedLiteral(_)) => {
                if let Step::SharedLiteral(held) = step {
                    frame.literal_frontier = Some(held);
                    frame.floor = 0;
                }
                frame.after_advance(language, &mut cache.recognizers, from)?;
            }
            Step::Blocked => {
                frame.block_current(language, &mut cache.recognizers, probe, control);
            }
            Step::Dead => {
                frame.drop_current(usize::MAX, &mut cache.recognizers);
            }
            Step::Decision(decision, look) => {
                Self::handle_work_decision(work, language, cache, probe, decision, look, control)?;
            }
        }
        Some(())
    }

    fn handle_work_decision(
        work: &mut Vec<Work>,
        language: &Language,
        cache: &mut DecisionCache,
        probe: &mut impl Probe,
        decision: u32,
        look: super::Held,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let frame = work.last_mut()?;
        // A nested fork may already have moved a reading to another slot.
        frame.seed_width = None;
        let plan = plan(&language.deferred.plans, decision, control, look.after.pos)?;
        let current = frame.candidates.get_mut(frame.index)?;
        current.record_nested_shift(plan, look);
        if plan.recognizer.is_none() {
            // Plans list actions in version order (`resolve` emission):
            // any other proved survivor took a spawned slot. A tie
            // merge may have kept the original slot, so it moves none.
            let first = plan.actions.first().copied();
            let merged = plan.summary.rule_order_ties || plan.summary.dynamic_ties;
            let result = choose_with_control(
                &language.deferred,
                decision,
                cache,
                |state, from| probe.token(state, from),
                look.after,
                control,
            );
            let frame = work.last_mut()?;
            if let Some(action) = result {
                let candidate = frame.candidates.get_mut(frame.index)?;
                if !merged && first != Some(action) {
                    candidate.spawn();
                }
                candidate.forced = Some(action);
            } else {
                frame.drop_current(usize::MAX, &mut cache.recognizers);
            }
            return Some(());
        }
        let candidate = frame.candidates.get(frame.index)?;
        let (head, shape) = (candidate.head, candidate.shape);
        if !frame.shared_fork {
            if !permit(
                control,
                Phase::Recognize,
                look.after.pos,
                frame.candidates.len(),
            ) {
                return None;
            }
            frame.shared_fork = frame.candidates.iter().any(|peer| {
                peer.head != head
                    && Some(peer.cursor) == look.before
                    && cache.recognizers.top(head) == cache.recognizers.top(peer.head)
                    && peer.joined == frame.candidates[frame.index].joined
            });
        }
        let candidate = frame.candidates.get_mut(frame.index)?;
        let key = super::Key {
            decision,
            cursor: look.after,
            caller: head,
        };
        let geometry = shape.is_some();
        if let Some(outcome) = cache.recognizers.recall(key, geometry, control) {
            if let Some((action, spawned)) = outcome.result {
                candidate.floor = candidate.floor.min(outcome.floor);
                if spawned {
                    candidate.spawn();
                }
                candidate.forced = Some(action);
            } else {
                frame.drop_current(outcome.floor, &mut cache.recognizers);
            }
        } else if let Some(nested) = Work::new(
            language,
            decision,
            head,
            look.after,
            look.before,
            shape,
            look.token,
            &mut cache.recognizers,
        ) {
            cache.recognizers.outcomes.insert((key, geometry), PENDING);
            work.push(nested);
        } else {
            frame.drop_current(usize::MAX, &mut cache.recognizers);
        }
        Some(())
    }
}

pub(super) enum FrameOutcome {
    Continue,
    Done(Outcome),
}

impl DecisionCache {
    pub(super) fn finish_work_frame(
        &mut self,
        language: &Language,
        work: &mut Vec<Work>,
        winner: Option<usize>,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
    ) -> Option<FrameOutcome> {
        let mut frame = work.pop()?;
        if winner.is_none() {
            // Only the outer decision can commit an action to its caller. A
            // nested witness selects an action but never owns a replay slot.
            let usage = if work.is_empty() {
                ProofUse::Replay
            } else {
                ProofUse::Select
            };
            frame.repair_joined(language, &mut self.recognizers, probe, control, usage);
        }
        let shared_fork = frame.shared_fork && winner.is_some();
        let floor = if shared_fork { 0 } else { frame.floor() };
        let return_end = Returns::horizon(language, &self.recognizers, &frame, winner, control);
        // Merged readings keep the lowest slot: the original one if any
        // reading still holding it took part in the merge.
        let kept = frame.candidates.iter().any(|c| c.kept);
        let Work {
            key: frame_key,
            geometry,
            mut candidates,
            failed,
            pasts,
            ..
        } = frame;
        if !permit(
            control,
            Phase::Recognize,
            frame_key.cursor.pos,
            pasts.len() + 1,
        ) {
            return None;
        }
        let result = if let Some(candidate) = winner.and_then(|index| candidates.get_mut(index)) {
            self.recognizers.commit(&mut candidate.covers, control)?;
            Some((candidate.initial, !kept))
        } else {
            failed.as_ref().map(|candidate| {
                // A selected repair history does not move the enclosing version
                // if its paused head also contained the original slot.
                let kept = candidate.kept
                    || pasts.iter().any(|peer| {
                        peer.kept
                            && peer.joined == candidate.joined
                            && peer.cursor == candidate.cursor
                            && peer.look == candidate.look
                            && self.recognizers.top(peer.head)
                                == self.recognizers.top(candidate.head)
                    });
                (candidate.initial, !kept)
            })
        };
        let recognizers = &mut self.recognizers;
        if let Some(failed) = failed {
            recognizers.recycle(failed);
        }
        recognizers.recycle_list(pasts);
        recognizers.recycle_list(candidates);
        let outcome = Outcome {
            rejected: winner.is_none(),
            shared_fork,
            return_end,
            result,
            floor,
        };
        self.recognizers
            .remember(frame_key, geometry, outcome, control);
        let Some(parent) = work.last_mut() else {
            return Some(FrameOutcome::Done(outcome));
        };
        if let Some((action, spawned)) = result {
            let candidate = parent.candidates.get_mut(parent.index)?;
            candidate.floor = candidate.floor.min(floor);
            if spawned {
                candidate.spawn();
            }
            candidate.forced = Some(action);
        } else {
            parent.drop_current(floor, &mut self.recognizers);
        }
        Some(FrameOutcome::Continue)
    }
}
