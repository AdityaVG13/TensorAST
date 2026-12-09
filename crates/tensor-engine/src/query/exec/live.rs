//! Finite-budget list admission and live sibling-sequence scheduling for the
//! general query matcher.

use super::super::types::{Sequence, Step, order};
use super::model::{AncestorClaim, Found, Matcher, OneStepFn, retained_width};

type LiveKey = (usize, std::cmp::Reverse<usize>, usize);
type LiveVictim = Option<(usize, LiveKey)>;

// A first-capture fork retains an empty waiting source as well as the
// captured continuation. Merely admitting an uncaptured root owns neither.
struct Live {
    id: usize,
    step: usize,
    found: Found,
    owns_list: bool,
    scan_list: bool,
    global: usize,
}

impl Live {
    fn priority(&self, root: Option<usize>) -> (usize, std::cmp::Reverse<usize>, usize) {
        (
            root.or_else(|| self.found.captures.iter().map(|&(node, _)| node).min())
                .unwrap_or(usize::MAX),
            std::cmp::Reverse(self.step),
            self.id,
        )
    }
}

struct LivePause {
    position: usize,
    previous_ready: usize,
    progressed: bool,
}

struct LiveSeqCtx<'a> {
    sequence: &'a Sequence,
    siblings: &'a [usize],
    origin: usize,
    captured_root: bool,
}

struct LivePool {
    active: Vec<Live>,
    ready: Vec<Live>,
    out: Vec<Found>,
    serial: usize,
}

struct LiveStateInfo {
    step_index: usize,
    id: usize,
    owns_list: bool,
    previous_ready: usize,
}

impl Matcher<'_, '_, '_> {
    fn ancestor_owns(&self, origin: usize) -> usize {
        let mut n = 0;
        for c in self.ancestors.borrow().iter() {
            if !c.valid {
                continue;
            }
            if !self.charge(origin, 1) {
                return n;
            }
            n += 1;
        }
        n
    }

    /// Admit what one pattern found at `origin` under a finite list budget,
    /// for queries the shared pool does not schedule.
    pub(super) fn admit(
        &self,
        pattern_index: usize,
        origin: usize,
        found: &mut Vec<Found>,
        at: &dyn Fn(&Step, usize) -> Vec<Found>,
    ) {
        let Some(budget) = self.budget else {
            return;
        };
        let query = self.query;
        let pattern = &query.patterns[pattern_index];
        let byte = self.nodes[origin].node.start_byte();
        // The limit counts retained capture lists. No-capture scanning states
        // don't consume a list. A one-list cursor can emit a completed leaf,
        // but cannot clone a partially captured sibling sequence.
        if budget == 0 && self.any(origin, &*found, |m| !m.captures.is_empty()) {
            self.note_pressure();
            found.clear();
        } else if budget == 1 {
            let waiting = retained_width(&pattern.step, self.control, byte);
            if waiting > 1 && !found.is_empty() {
                self.note_pressure();
                let captured_root = self.any(origin, &*found, |m| {
                    self.any(origin, &m.captures, |&(node, _)| node == origin)
                });
                let finish = found
                    .iter()
                    .take_while(|_| self.charge(origin, 1))
                    .map(|m| m.finish)
                    .min()
                    .unwrap_or(0);
                let competes = self.any(
                    origin,
                    query.patterns.iter().enumerate(),
                    |(index, other)| {
                        index != pattern_index
                            && !other.disabled
                            && self.any(
                                origin,
                                (origin..self.nodes.len()).take_while(|index| index * 2 <= finish),
                                |index| {
                                    self.any(origin, at(&other.step, index), |m| {
                                        !m.captures.is_empty()
                                    })
                                },
                            )
                    },
                );
                if captured_root && !competes {
                    found.truncate(1);
                } else {
                    found.clear();
                }
            } else if found
                .first()
                .is_some_and(|m| self.any(origin, &m.captures, |&(node, _)| node == origin))
                && found.len() > 1
            {
                self.note_pressure();
                found.truncate(1);
            }
        } else if self.capture_mode
            && retained_width(&pattern.step, self.control, byte) <= 1
            && found
                .first()
                .is_some_and(|m| self.any(origin, &m.captures, |&(node, _)| node == origin))
        {
            // Capture iteration retains completed lists until all captures
            // are yielded; unlike matches(), the scanning list cannot reuse
            // them. The reference keeps limit-1 such root-capture results.
            found.truncate(budget.saturating_sub(1).max(1));
        }
    }

    /// Advance fixed sibling assignments in tree order, not assignment order.
    /// A successful step leaves a waiting copy for later siblings. Both that
    /// copy and the advancing state need their own captured prefix. Exhaustion
    /// steals the earliest incomplete list, including the waiting source of
    /// the copy itself; it never truncates an already returned result vector.
    pub(super) fn live_sequence(
        &self,
        sequence: &Sequence,
        origin: usize,
        captured_root: bool,
        one: OneStepFn<'_>,
    ) -> Vec<Found> {
        if !self.charge(origin, 1) {
            return Vec::new();
        }
        let cx = LiveSeqCtx {
            sequence,
            siblings: &self.nodes[origin].children,
            origin,
            captured_root,
        };
        let mut pool = LivePool {
            active: vec![Live {
                id: 0,
                step: 0,
                found: Found {
                    captures: Vec::new(),
                    first: origin,
                    next: 0,
                    finish: origin * 2,
                    provisional: false,
                },
                owns_list: captured_root,
                scan_list: false,
                global: self.alloc(),
            }],
            ready: Vec::new(),
            out: Vec::new(),
            serial: 1,
        };
        for position in 0..cx.siblings.len() {
            if !self.charge(origin, 1) {
                return Vec::new();
            }
            let mut pause = LivePause {
                position,
                previous_ready: pool.ready.len(),
                progressed: false,
            };
            let Some(ordered) = self.order_live_states(&cx, &pool.active) else {
                return Vec::new();
            };
            for id in ordered {
                if !self.charge(origin, 1) {
                    return Vec::new();
                }
                let Some(index) = pool
                    .active
                    .iter()
                    .take_while(|_| self.charge(origin, 1))
                    .position(|s| s.id == id)
                else {
                    // Another assignment stole this state's list earlier in
                    // the same traversal pause. It must not be resurrected.
                    continue;
                };
                if self
                    .advance_live_state(&cx, &mut pool, index, id, &mut pause, one)
                    .is_none()
                {
                    return Vec::new();
                }
            }
            if self.settle_live_position(&cx, &mut pool, &pause).is_none() {
                return Vec::new();
            }
        }
        for state in pool.ready {
            if !self.charge(origin, 1) {
                return Vec::new();
            }
            pool.out.push(state.found);
        }
        pool.out
    }

    fn order_live_states(&self, cx: &LiveSeqCtx<'_>, active: &[Live]) -> Option<Vec<usize>> {
        let mut ordered: Vec<_> = active
            .iter()
            .take_while(|_| self.charge(cx.origin, 1))
            .map(|s| (s.priority(cx.captured_root.then_some(cx.origin)), s.id))
            .collect();
        if !order(
            &mut ordered,
            |s| *s,
            self.control,
            self.nodes[cx.origin].node.start_byte(),
        ) {
            return None;
        }
        Some(ordered.into_iter().map(|(_, id)| id).collect())
    }

    fn advance_live_state(
        &self,
        cx: &LiveSeqCtx<'_>,
        pool: &mut LivePool,
        index: usize,
        id: usize,
        pause: &mut LivePause,
        one: OneStepFn<'_>,
    ) -> Option<()> {
        let state = &pool.active[index];
        if pause.position < state.found.next {
            return Some(());
        }
        let step_index = state.step;
        let step = &cx.sequence.steps[step_index];
        if step.anchor
            && self.any(
                cx.origin,
                &cx.siblings[state.found.next..pause.position],
                |&i| self.nodes[i].node.is_named(),
            )
        {
            self.remove(cx.origin, &mut pool.active, index)?;
            return Some(());
        }
        let prefix = self.copy(cx.origin, &state.found)?;
        let owns_list = state.owns_list;
        let heads = self.probe_live_heads(cx, pool, step, pause.position, one)?;
        // If a nested confirmation evicted this source, skip it.
        if pool.active.iter().all(|s| s.id != id) {
            return Some(());
        }
        for head in heads {
            if !self.charge(cx.origin, 1) {
                return None;
            }
            pause.progressed = true;
            let state_ctx = LiveStateInfo {
                step_index,
                id,
                owns_list,
                previous_ready: pause.previous_ready,
            };
            self.process_live_head(cx, pool, &state_ctx, head, &prefix)?;
        }
        Some(())
    }

    fn probe_live_heads(
        &self,
        cx: &LiveSeqCtx<'_>,
        pool: &mut LivePool,
        step: &Step,
        position: usize,
        one: OneStepFn<'_>,
    ) -> Option<Vec<Found>> {
        let guard = {
            let mut claims = self.ancestors.borrow_mut();
            let g = claims.len();
            for s in &pool.active {
                if !s.owns_list && !s.scan_list {
                    continue;
                }
                claims.push(AncestorClaim {
                    pattern: 0,
                    first: s.priority(cx.captured_root.then_some(cx.origin)).0,
                    step: s.step,
                    global: if s.scan_list { usize::MAX } else { s.global },
                    valid: true,
                });
            }
            for s in &pool.ready {
                if !s.owns_list {
                    continue;
                }
                claims.push(AncestorClaim {
                    pattern: 0,
                    first: s.priority(cx.captured_root.then_some(cx.origin)).0,
                    step: s.step,
                    global: s.global,
                    valid: true,
                });
            }
            g
        };
        let heads = one(step, cx.siblings, position);
        let invalid: Vec<usize> = {
            let claims = self.ancestors.borrow();
            claims[guard..]
                .iter()
                .filter(|c| !c.valid)
                .map(|c| c.global)
                .collect()
        };
        if !invalid.is_empty() {
            let mut i = 0;
            while i < pool.active.len() {
                if invalid.contains(&pool.active[i].global) {
                    if self.remove(cx.origin, &mut pool.active, i).is_none() {
                        self.ancestors.borrow_mut().truncate(guard);
                        return None;
                    }
                } else {
                    i += 1;
                }
            }
            pool.ready.retain(|s| !invalid.contains(&s.global));
        }
        self.ancestors.borrow_mut().truncate(guard);
        Some(heads)
    }

    fn process_live_head(
        &self,
        cx: &LiveSeqCtx<'_>,
        pool: &mut LivePool,
        state_ctx: &LiveStateInfo,
        head: Found,
        prefix: &Found,
    ) -> Option<()> {
        let step_index = state_ctx.step_index;
        let id = state_ctx.id;
        let done = step_index + 1 == cx.sequence.steps.len();
        if done
            && cx.sequence.trailing_anchor
            && self.any(cx.origin, &cx.siblings[head.next..], |&i| {
                self.nodes[i].node.is_named()
            })
        {
            return Some(());
        }
        let transfer = done && state_ctx.owns_list && head.captures.is_empty();
        let reserve_scan = !state_ctx.owns_list
            && !done
            && !head.captures.is_empty()
            && pool.active.iter().any(|s| s.id == id && !s.scan_list);
        let owns_list = state_ctx.owns_list || !head.captures.is_empty();
        if !owns_list
            && !done
            && !cx.sequence.steps[step_index + 1].anchor
            && pool
                .active
                .iter()
                .any(|s| !s.owns_list && s.step == step_index + 1 && s.found.next <= head.next)
        {
            return Some(());
        }
        if transfer
            && let Some(index) = pool.active.iter().position(|s| s.id == id)
        {
            self.remove(cx.origin, &mut pool.active, index)?;
        }
        if owns_list
            && !transfer
            && !self.allocate_live_lists(cx, pool, state_ctx, reserve_scan, done)?
        {
            return Some(());
        }
        let mut found = self.copy(cx.origin, prefix)?;
        for capture in head.captures {
            if !self.charge(cx.origin, 1) {
                return None;
            }
            found.captures.push(capture);
        }
        if step_index == 0 {
            found.first = head.first;
        }
        found.next = head.next;
        found.finish = found.finish.max(head.finish);
        found.provisional |= head.provisional;
        let advanced = Live {
            id: pool.serial,
            step: step_index + 1,
            found,
            owns_list,
            scan_list: false,
            global: self.alloc(),
        };
        pool.serial += 1;
        if done {
            pool.ready.push(advanced);
        } else {
            pool.active.push(advanced);
        }
        Some(())
    }

    fn allocate_live_lists(
        &self,
        cx: &LiveSeqCtx<'_>,
        pool: &mut LivePool,
        state_ctx: &LiveStateInfo,
        reserve_scan: bool,
        done: bool,
    ) -> Option<bool> {
        for allocation in 0..=usize::from(reserve_scan) {
            let occupied = self.count(cx.origin, &pool.active, |s| s.owns_list)
                + self.count(cx.origin, &pool.active, |s| s.scan_list)
                + self.count(cx.origin, &pool.ready, |s| s.owns_list)
                + self.ancestor_owns(cx.origin);
            if occupied >= self.lists() {
                self.note_pressure();
                if !self.evict_live_victim(cx, pool, state_ctx, (reserve_scan, allocation, done))?
                {
                    return Some(false);
                }
            }
            if reserve_scan
                && allocation == 0
                && let Some(source) = pool.active.iter_mut().find(|s| s.id == state_ctx.id)
            {
                source.scan_list = true;
            }
        }
        Some(true)
    }

    fn evict_live_victim(
        &self,
        cx: &LiveSeqCtx<'_>,
        pool: &mut LivePool,
        state_ctx: &LiveStateInfo,
        (reserve_scan, allocation, done): (bool, usize, bool),
    ) -> Option<bool> {
        let mut best_local: LiveVictim = None;
        for (i, s) in pool.active.iter().enumerate() {
            if !self.charge(cx.origin, 1) {
                return None;
            }
            if !s.owns_list {
                continue;
            }
            let first = s.priority(cx.captured_root.then_some(cx.origin)).0;
            let key = (first, std::cmp::Reverse(s.step), s.global);
            if best_local.is_none_or(|(_, k)| key < k) {
                best_local = Some((i, key));
            }
        }
        let mut best_global: LiveVictim = None;
        {
            let claims = self.ancestors.borrow();
            for (i, c) in claims.iter().enumerate() {
                if !self.charge(cx.origin, 1) {
                    break;
                }
                if !c.valid || c.global == usize::MAX {
                    continue;
                }
                let key = (c.first, std::cmp::Reverse(c.step), c.global);
                if best_global.is_none_or(|(_, k)| key < k) {
                    best_global = Some((i, key));
                }
            }
        }
        let take_global = match (&best_local, &best_global) {
            (None, Some(_)) => true,
            (Some((_, kl)), Some((_, kg))) => kg < kl,
            _ => false,
        };
        if take_global {
            let Some((gi, _)) = best_global else {
                return Some(false);
            };
            self.ancestors.borrow_mut()[gi].valid = false;
            return Some(true);
        }
        if let Some((li, _)) = best_local {
            let victim = self.remove(cx.origin, &mut pool.active, li)?;
            if self.capture_mode
                && state_ctx.previous_ready > 0
                && victim.id == state_ctx.id
                && done
            {
                // A pending earlier capture owns its snapshot.
                // Stealing the source of this completion kills
                // it before publication, not after filtering.
                return Some(false);
            }
            return Some(true);
        }
        // The second half of a failed first-capture
        // fork cannot leave a phantom empty owner.
        if reserve_scan
            && allocation == 1
            && let Some(source) = pool.active.iter_mut().find(|s| s.id == state_ctx.id)
        {
            source.scan_list = false;
        }
        // Every remaining list is held by delivery.
        Some(false)
    }

    fn settle_live_position(
        &self,
        cx: &LiveSeqCtx<'_>,
        pool: &mut LivePool,
        pause: &LivePause,
    ) -> Option<()> {
        if !self.capture_mode {
            // matches() releases completed lists at the traversal pause.
            // captures() cannot: an unfinished root capture can precede
            // the next capture in every completed list.
            for state in pool.ready.drain(..) {
                if !self.charge(cx.origin, 1) {
                    return None;
                }
                pool.out.push(state.found);
            }
        } else if pause.progressed
            && pause.previous_ready > 0
            && pool.ready.len() == pause.previous_ready
            && self.count(cx.origin, &pool.active, |s| s.owns_list)
                + pool.ready.len()
                + self.ancestor_owns(cx.origin)
                >= self.lists()
        {
            // Capture-order backpressure: no newly guaranteed completion
            // advanced this pause. Retire the least advanced blocking scan
            // instead of allowing it to reclaim a delivered snapshot.
            let retired = self.retire_blocker(
                cx.origin,
                &mut pool.active,
                |s| s.owns_list.then_some((s.step, s.global)),
                |c| (c.step, c.global),
            )?;
            if retired {
                self.note_pressure();
            }
        }
        Some(())
    }
}
