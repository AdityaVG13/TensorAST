//! List-budget accounting for the shared pool: which owners hold a capture
//! list, the victim key used when the pool is full, ancestor snapshots across
//! nested assignments, and the release of completed lists.

use super::super::super::types::{CaptureQuantifier, Expr};
use super::super::model::{AncestorClaim, Matcher, effective_top};
use super::model::{
    Continuation, NullableChoice, Pending, PoolResult, ScanList, VictimKey, Waiter,
};

pub(super) fn copy_choices(
    matcher: &Matcher<'_, '_, '_>,
    waiter: &Waiter<'_>,
) -> Option<Vec<NullableChoice>> {
    let mut choices = Vec::new();
    for &choice in &waiter.choices {
        if !matcher.charge(waiter.parent, 1) {
            return None;
        }
        choices.push(choice);
    }
    Some(choices)
}

fn active_owns(active: &[Waiter<'_>]) -> usize {
    let mut n = 0;
    for w in active {
        if w.owns {
            n += 1;
        }
    }
    n
}

// Empty source lists are acquired by actual first-capture forks, not by
// admitting roots that might capture later. They have no captured victim key.
fn empty_lists(active: &[Waiter<'_>]) -> usize {
    active
        .iter()
        .filter(|waiter| waiter.scan_list != ScanList::Absent)
        .count()
}

// Captured results and empty waiting instructions can name the same list.
// Only a still-live source with a real list permits this borrowed completion.
pub(super) fn pending_lists(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready: &[Pending],
) -> usize {
    let mut owned = 0;
    for pending in ready {
        if !matcher.charge(pending.origin, 1) {
            break;
        }
        let borrowed = pending.borrowed_from.is_some_and(|owner| {
            matcher.any(pending.origin, active.iter(), |waiter| {
                waiter.global == owner
                    && (waiter.scan_list != ScanList::Absent || waiter.is_loop())
            })
        });
        owned += usize::from(!pending.found.captures.is_empty() && !borrowed);
    }
    owned
}

pub(super) fn occupied(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready: usize,
) -> usize {
    active_owns(active) + empty_lists(active) + ready + global_valid(matcher)
}

// A capture pause keeps the suffix result. Before a later admission can
// reuse its source, separate the two owners. Matches drain at the event pause
// and therefore never need this fork. A source with no available copy ends;
// its completed suffix takes the existing list instead of inventing capacity.
pub(super) fn settle_pending(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &mut [Pending],
    position: usize,
) -> Option<()> {
    for index in 0..ready.len() {
        let Some(owner) = ready[index].borrowed_from else {
            continue;
        };
        if ready[index].found.finish >= position * 2 {
            continue;
        }
        let origin = ready[index].origin;
        let lists = pending_lists(matcher, active, ready);
        if !reserve_list(matcher, active, lists, origin)? {
            active.retain(|waiter| {
                waiter.global != owner && !waiter.choices.iter().any(|choice| choice.owner == owner)
            });
        }
        ready[index].borrowed_from = None;
    }
    Some(())
}

fn global_valid(matcher: &Matcher<'_, '_, '_>) -> usize {
    let mut n = 0;
    for c in matcher.ancestors.borrow().iter() {
        if c.valid {
            n += 1;
        }
    }
    n
}

pub(super) fn waiter_key(w: &Waiter<'_>) -> VictimKey {
    let first = w.found.captures.iter().map(|&(node, _)| node).min();
    (
        first.unwrap_or(usize::MAX),
        w.pattern,
        (w.continuation != Continuation::Spent).then(|| {
            std::cmp::Reverse(
                w.step + usize::from(w.continuation == Continuation::Repeat && !w.is_loop()),
            )
        }),
        w.global,
    )
}

fn ancestor_key(c: &AncestorClaim) -> VictimKey {
    (
        c.first,
        c.pattern,
        Some(std::cmp::Reverse(c.step)),
        c.global,
    )
}

pub(super) fn push_top_snapshot(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready_len: usize,
) -> usize {
    let guard = matcher.ancestors.borrow().len();
    {
        let mut pool = matcher.ancestors.borrow_mut();
        for w in active {
            if !w.owns {
                continue;
            }
            pool.push(AncestorClaim {
                pattern: w.pattern,
                first: waiter_key(w).0,
                step: w.step + usize::from(w.continuation == Continuation::Repeat),
                global: w.global,
                valid: true,
            });
        }
        for _ in 0..ready_len + empty_lists(active) {
            pool.push(AncestorClaim {
                pattern: usize::MAX,
                first: usize::MAX,
                step: usize::MAX,
                global: usize::MAX,
                valid: true,
            });
        }
    }
    guard
}

pub(super) fn pop_top_snapshot(
    matcher: &Matcher<'_, '_, '_>,
    guard: usize,
    active: &mut Vec<Waiter<'_>>,
) {
    let invalid: Vec<usize> = {
        let pool = matcher.ancestors.borrow();
        let mut out = Vec::new();
        for c in &pool[guard..] {
            if !c.valid && c.global != usize::MAX {
                out.push(c.global);
            }
        }
        out
    };
    if !invalid.is_empty() {
        active.retain(|w| !invalid.contains(&w.global));
    }
    matcher.ancestors.borrow_mut().truncate(guard);
}

pub(super) fn find_waiter(active: &[Waiter<'_>], global: usize) -> Option<usize> {
    active.iter().position(|w| w.global == global)
}

// Reserve one list, retiring a captured owner only when the pool is full.
// None denotes exhausted invocation fuel; false denotes no disposable owner.
pub(super) fn reserve_list(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: usize,
    origin: usize,
) -> Option<bool> {
    reserve_list_for(matcher, active, ready, origin, None, false, |_| true)
}

pub(super) fn reserve_list_for(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: usize,
    origin: usize,
    source: Option<usize>,
    preserve_loop: bool,
    disposable: impl Fn(&Waiter<'_>) -> bool,
) -> Option<bool> {
    if occupied(matcher, active, ready) < matcher.lists() {
        return Some(true);
    }

    matcher.note_pressure();
    let mut local = None;
    let mut alternative = None;
    let starting = source.filter(|_| preserve_loop).and_then(|global| {
        let waiter = &active[find_waiter(active, global)?];
        (waiter.continuation != Continuation::Repeat).then_some((
            waiter.pattern,
            waiter.parent,
            waiter.step,
        ))
    });
    for (index, waiter) in active.iter().enumerate() {
        if !matcher.charge(origin, 1) {
            return None;
        }
        if !waiter.owns || !disposable(waiter) {
            continue;
        }
        let key = waiter_key(waiter);
        if local.is_none_or(|(_, old)| key < old) {
            local = Some((index, key));
        }
        // A fresh start cannot fund itself by killing its own greedy line.
        // Other patterns/contexts still compete under the shared victim key.
        if source.is_some_and(|owner| waiter.global != owner)
            && !(waiter.is_loop() && starting == Some((waiter.pattern, waiter.parent, waiter.step)))
            && alternative.is_none_or(|(_, old)| key < old)
        {
            alternative = Some((index, key));
        }
    }
    let mut ancestor = None;
    {
        let pool = matcher.ancestors.borrow();
        for (index, claim) in pool.iter().enumerate() {
            if !matcher.charge(origin, 1) {
                return None;
            }
            if claim.valid
                && claim.global != usize::MAX
                && ancestor.is_none_or(|old: usize| ancestor_key(claim) < ancestor_key(&pool[old]))
            {
                ancestor = Some(index);
            }
        }
    }
    let take_ancestor = match (local, ancestor) {
        (None, Some(_)) => true,
        (Some((_, key)), Some(ancestor)) => {
            ancestor_key(&matcher.ancestors.borrow()[ancestor]) < key
        }
        _ => false,
    };
    // A terminal loop may fund its copy from a competing captured owner.
    // With no alternative, retain the ordinary self-replacement behavior.
    if !take_ancestor
        && local.is_some_and(|(index, _)| Some(active[index].global) == source)
        && let Some((index, _)) = alternative
    {
        matcher.remove(origin, active, index)?;
        return Some(true);
    }
    if take_ancestor {
        matcher.ancestors.borrow_mut()[ancestor?].valid = false;
    } else if let Some((index, _)) = local {
        matcher.remove(origin, active, index)?;
    } else {
        return Some(false);
    }
    Some(true)
}

// A competing leaf encountered inside a live body is a separate result, not
// a successor of its prefix. Keep it pending until traversal reaches the
// body's next consuming entry and the competing lists actually meet.
pub(super) fn intervening_leaf(
    matcher: &Matcher<'_, '_, '_>,
    waiter: &Waiter<'_>,
    pending: &Pending,
) -> bool {
    waiter.body.is_some()
        && waiter.pattern != pending.pattern
        && matcher.nodes[pending.origin].parent == Some(waiter.parent)
        && pending.found.finish == 2 * pending.origin
        && waiter.step + 1 == waiter.seq.steps.len()
        && waiter.seq.steps.get(waiter.step).is_some_and(|step| {
            let step = effective_top(step);
            step.quant == CaptureQuantifier::One
                && step.captures.is_empty()
                && matches!(&step.expr, Expr::Node(selector, body, negated)
                    if body.steps.is_empty()
                        && !matcher.accepts_node(pending.origin, selector, negated)
                        && matcher.any(pending.origin,
                            &matcher.nodes[waiter.parent].children[matcher.nodes[pending.origin].position + 1..],
                            |&sibling| step.field.is_none_or(|field| matcher.nodes[sibling].node.field_id() == field)
                                && matcher.accepts_node(sibling, selector, negated)))
        })
}

fn defer_blocked_pause(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready: &mut [Pending],
    pos: usize,
) -> Option<bool> {
    if !matcher.any(pos, ready.iter(), |pending| {
        matcher.nodes[pending.origin].exit < pos * 2
    }) {
        return Some(false);
    }
    let key = |node: usize, pattern| (matcher.nodes[node].node.start_byte(), pattern, node);
    let mut frontier = None;
    for pending in ready.iter().filter(|p| p.found.finish == pos * 2) {
        if !matcher.charge(pos, 1) {
            return None;
        }
        let (Some(&(first, _)), Some(&(last, _))) = (
            pending.found.captures.first(),
            pending.found.captures.last(),
        ) else {
            return Some(false);
        };
        let first = key(first, pending.pattern);
        let last = key(last, pending.pattern);
        let mut barrier = None;
        for other in active {
            if !matcher.charge(pos, 1) {
                return None;
            }
            if other.owns
                && other.pattern != pending.pattern
                && !other.definite(matcher.query)
                && let Some(&(node, _)) = other.found.captures.first()
            {
                let candidate = key(node, other.pattern);
                if candidate.0 == first.0 && candidate < last {
                    barrier = Some(barrier.map_or(candidate, |old| candidate.min(old)));
                }
            }
        }
        let Some(barrier) = barrier else {
            return Some(false);
        };
        frontier = Some(frontier.map_or(barrier, |old| barrier.min(old)));
    }
    let Some(frontier) = frontier else {
        return Some(false);
    };
    // The visible frontier can advance while the finished queue remains
    // pinned. Record all earlier captures, not just the newly finished list.
    for pending in ready {
        while let Some(&(node, _)) = pending.found.captures.get(pending.delivered) {
            if !matcher.charge(pos, 1) {
                return None;
            }
            if key(node, pending.pattern) >= frontier {
                break;
            }
            pending.deliver_one(matcher);
        }
    }
    Some(true)
}

// At a capture pause, an earlier indefinite list can block a finished
// capture. When there is no room to keep advancing, abandon that list before
// resuming traversal. This is not an allocation failure.
pub(super) fn capture_pause(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &mut Vec<Pending>,
    log: &mut Vec<PoolResult>,
    pos: usize,
) -> Option<()> {
    if occupied(matcher, active, pending_lists(matcher, active, ready)) < matcher.lists()
        && defer_blocked_pause(matcher, active, ready, pos)?
    {
        return Some(());
    }
    if !drain_guaranteed(matcher, active, ready, log) {
        return None;
    }
    if ready.is_empty()
        || occupied(matcher, active, pending_lists(matcher, active, ready)) < matcher.lists()
    {
        return Some(());
    }
    let mut finished = None;
    for pending in ready.iter() {
        if !matcher.charge(pos, 1) {
            return None;
        }
        if let Some(&(node, _)) = pending.found.captures.get(pending.delivered) {
            let key = (node, pending.pattern);
            if finished.is_none_or(|(other, _)| key < other) {
                finished = Some((key, pending));
            }
        }
    }
    let mut first = None;
    for (index, waiter) in active.iter().enumerate().filter(|(_, waiter)| waiter.owns) {
        if !matcher.charge(pos, 1) {
            return None;
        }
        let key = waiter_key(waiter);
        if first.is_none_or(|(_, other)| key < other) {
            first = Some((index, key));
        }
    }
    if let (Some((finished, pending)), Some((index, (node, pattern, _, _)))) = (finished, first)
        && (node, pattern) <= finished
        && !active[index].definite(matcher.query)
    {
        let waiter = &active[index];
        if (node, pattern) == finished {
            let retiring_source = matcher.any(pos, &waiter.choices, |choice| {
                choice.at_suffix(waiter.parent, waiter.step)
                    && find_waiter(active, choice.owner)
                        .is_some_and(|owner| active[owner].continuation == Continuation::Exhausted)
            });
            if !retiring_source
                && waiter.step != 0
                && waiter
                    .body
                    .as_ref()
                    .is_some_and(|body| body.origin == pending.origin)
            {
                // The completed sibling owns this prefix. Retiring its scan
                // permits traversal to resume, but is not itself a new pause.
                matcher.remove(pos, active, index)?;
            }
            return Some(());
        }
        if matcher.any(pos, active.iter(), |other| {
            other.owns
                && other.found.finish == pos * 2
                && other.definite(matcher.query)
                && other
                    .found
                    .captures
                    .first()
                    .is_some_and(|&(first, _)| (first, other.pattern) < finished)
        }) || matcher.any(pos, ready.iter(), |result| {
            intervening_leaf(matcher, waiter, result)
        }) {
            return Some(());
        }
        // A sibling suffix that already consumed part of its body still
        // shares the delivered prefix. Keep it until an actual allocation
        // tests the capacity. A first-step scan has no such progress to keep.
        if waiter.step != 0
            && waiter
                .body
                .as_ref()
                .is_some_and(|body| body.origin == pending.origin)
            && pattern == pending.pattern
            && let Some(prefix) = pending.found.captures.get(..pending.delivered)
            && !prefix.is_empty()
        {
            if !matcher.charge(pos, prefix.len()) {
                return None;
            }
            if waiter.found.captures.starts_with(prefix) {
                return Some(());
            }
        }

        matcher.remove(pos, active, index)?;
        if !drain_guaranteed(matcher, active, ready, log) {
            return None;
        }
    }
    Some(())
}

// Yield a completed list only when no incomplete captured prefix can precede
// it. Returned leaf captures release their list; blocked root captures do not.
pub(super) fn drain_guaranteed(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready: &mut Vec<Pending>,
    log: &mut Vec<PoolResult>,
) -> bool {
    // Capture order breaks a same-byte tie by pattern, even when one
    // capture is an ancestor of the other. Traversal indices alone would
    // keep the downstream capture waiting behind the wrong pattern.
    let capture_key =
        |node: usize, pattern, body| (matcher.nodes[node].node.start_byte(), pattern, node, body);
    let mut base_barrier = None;
    for waiter in active.iter().filter(|waiter| waiter.owns) {
        if !matcher.charge(waiter.parent, 1) {
            return false;
        }
        if let Some(first) = waiter.found.captures.iter().map(|&(node, _)| node).min() {
            // At body entry a finished sibling can precede a fresh scan.
            // A progressed suffix still owns the matching capture prefix.
            let key = capture_key(
                first,
                waiter.pattern,
                waiter.body.is_some() && waiter.step == 0,
            );
            base_barrier = Some(base_barrier.map_or(key, |previous| key.min(previous)));
        }
    }
    let mut index = 0;
    while index < ready.len() {
        let pending = &ready[index];
        let Pending {
            pattern,
            origin,
            found,
            ..
        } = pending;
        if !matcher.charge(*origin, 1) {
            return false;
        }
        // A list is reusable only after its final capture can be delivered.
        // Yielding its first root capture leaves descendant captures pending.
        // Every other live prefix (active owners and other pending tails)
        // forms a barrier; a completed list releases only ahead of all of them.
        let last = found.captures.iter().map(|&(node, _)| node).max();
        let (pattern, origin, last) = (*pattern, *origin, last);
        let mut barrier = base_barrier;
        for (other_index, other) in ready.iter().enumerate() {
            if other_index == index {
                continue;
            }
            if !matcher.charge(origin, 1) {
                return false;
            }
            if other.found.captures.is_empty() {
                continue;
            }
            // Fully delivered lists impose no live-prefix barrier.
            if let Some(&(node, _)) = other.found.captures.get(other.delivered) {
                let key = capture_key(node, other.pattern, false);
                barrier = Some(barrier.map_or(key, |previous| previous.min(key)));
            }
        }
        if last.is_none_or(|last| {
            barrier.is_none_or(|barrier| capture_key(last, pattern, false) < barrier)
        }) {
            let Some(completed) = matcher.remove(origin, ready, index) else {
                return false;
            };
            log.push(completed.release(matcher));
            index = 0;
        } else if pending.lineage.is_none()
            && let Some(&(next, _)) = found.captures.get(pending.delivered)
            && barrier.is_none_or(|key| capture_key(next, pattern, false) < key)
        {
            // A completed list may straddle another list. Deliver its safe
            // prefix without releasing capacity until its last capture.
            ready[index].deliver_one(matcher);
            index = 0;
        } else {
            index += 1;
        }
    }
    true
}
