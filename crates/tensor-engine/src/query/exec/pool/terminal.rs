//! Terminal repeat candidates commit at unit exit, not at its entry.
//! A committed fallback borrows its still-live loop's list. Extending the loop
//! separates that fallback; it remains a charged snapshot until the greedy line
//! ends. A continuation stolen before unit exit cannot publish that new prefix.
use super::super::super::types::Sequence;
use super::super::model::{Found, Matcher};
use super::lists::{
    copy_choices, find_waiter, occupied, pending_lists, reserve_list_for, settle_pending,
};
use super::model::{Continuation, NullableChoice, Pending, PoolResult, ScanList, Waiter};

#[derive(Default)]
pub(super) struct CapturePauses {
    first: std::collections::BTreeMap<(usize, usize), Vec<(usize, u32)>>,
}

impl CapturePauses {
    fn expose(&mut self, matcher: &Matcher<'_, '_, '_>, pending: &mut Pending) -> Option<()> {
        let key = (pending.origin, pending.pattern);
        if !matcher.charge(
            pending.origin,
            self.first.len().checked_ilog2().unwrap_or(0) as usize + 1,
        ) {
            return None;
        }
        if let std::collections::btree_map::Entry::Vacant(e) = self.first.entry(key) {
            e.insert(matcher.copy(pending.origin, &pending.found)?.captures);
        }
        let first = &self.first[&key];
        // Later forks can replay the first pause's captured identities, but an
        // unreturned tail still competes with earlier incomplete prefixes.
        while let Some(&capture) = pending.found.captures.get(pending.delivered) {
            if !matcher.charge(pending.origin, 1) {
                return None;
            }
            if !matcher.any(pending.origin, first.iter(), |other| *other == capture) {
                break;
            }
            pending.deliver_one(matcher);
        }
        pending.exposed = true;
        Some(())
    }
}

fn is_step(waiter: &Waiter<'_>) -> bool {
    waiter.is_step()
}

fn is_loop(waiter: &Waiter<'_>) -> bool {
    waiter.is_loop()
}

struct TerminalSite {
    pattern: usize,
    parent: usize,
    step: usize,
    source: usize,
    looping: bool,
    competing: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn advance(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &mut Vec<Pending>,
    source: usize,
    head: Found,
    position: usize,
    previous_ready: usize,
    capture_pauses: &mut CapturePauses,
) -> Option<()> {
    let Some(index) = find_waiter(active, source) else {
        return Some(());
    };
    let (pattern, parent, starting) = (
        active[index].pattern,
        active[index].parent,
        active[index].continuation != Continuation::Repeat,
    );
    // Completed owners still contend until their capture lists are delivered.
    let competing = matcher.any(parent, active.iter(), |other| {
        other.pattern != pattern && other.parent == parent && other.owns
    }) || matcher.any(parent, ready.iter(), |pending| {
        pending.pattern != pattern && pending.origin == parent && !pending.found.captures.is_empty()
    });
    if matcher.capture_mode {
        settle_terminal_pause(
            matcher,
            active,
            ready,
            (pattern, parent, starting),
            (position, competing),
            capture_pauses,
        )?;
    }
    let Some(index) = find_waiter(active, source) else {
        return Some(());
    };
    let waiter = &active[index];
    let site = TerminalSite {
        pattern: waiter.pattern,
        parent: waiter.parent,
        step: waiter.step,
        source,
        looping: waiter.continuation == Continuation::Repeat,
        competing,
    };
    let seq = waiter.seq;
    let owns = waiter.owns || !head.captures.is_empty();
    let found = matcher.copy(site.parent, &waiter.found)?;
    let choices = copy_choices(matcher, waiter)?;
    let named = count_named_children(matcher, site.parent)?;
    if should_subsume_fresh_start(
        matcher,
        active,
        ready,
        &site,
        head.next,
        named,
        !found.captures.is_empty(),
    ) {
        return Some(());
    }
    let reuse = can_reuse_private_pending(matcher, ready, &site, &found);
    if owns
        && !reuse
        && !reserve_list_for(
            matcher,
            active,
            pending_lists(matcher, active, ready),
            site.parent,
            Some(source),
            competing,
            |_| true,
        )?
    {
        return Some(());
    }
    let surviving_or_fresh =
        match check_terminal_survival(matcher, active, &site, &found, previous_ready, named) {
            Survival::Continue(surviving) => surviving,
            Survival::Stop => return Some(()),
        };
    commit_terminal_step(
        matcher,
        active,
        ready,
        &site,
        (seq, owns, surviving_or_fresh),
        (head, found, choices),
    )
}

fn settle_terminal_pause(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &mut [Pending],
    (pattern, parent, starting): (usize, usize, bool),
    (position, competing): (usize, bool),
    capture_pauses: &mut CapturePauses,
) -> Option<()> {
    let mut earliest = None;
    for (index, pending) in ready.iter().enumerate() {
        if !matcher.charge(pending.origin, 1) {
            return None;
        }
        // A dead competing line pins capacity, but cannot monopolize the
        // other pattern's next capture pause. Same-pattern fallbacks keep
        // their established private-list frontier.
        if pending.lineage.is_none()
            || pending.found.provisional
            || (competing
                && !matcher.any(pending.origin, active.iter(), |waiter| {
                    is_loop(waiter) && pending.lineage == Some(waiter.global)
                }))
        {
            continue;
        }
        let first = pending.found.captures.iter().map(|&(node, _)| node).min();
        if let Some(first) = first {
            let key = (first, pending.pattern, pending.found.first, index);
            if earliest.is_none_or(|old| key < old) {
                earliest = Some(key);
            }
        }
    }
    if let Some((_, _, _, index)) = earliest {
        capture_pauses.expose(matcher, &mut ready[index])?;
    }
    settle_pending(matcher, active, ready, position)?;
    // A selected result already owns a private list. Its redundant working
    // continuation can transfer a full pause's slot to a fresh same-line
    // start, or yield once every captured span has closed. Neither needs
    // another allocation or an exceeded-limit receipt.
    if !competing
        && occupied(matcher, active, pending_lists(matcher, active, ready)) >= matcher.lists()
    {
        for index in 0..active.len() {
            let waiter = &active[index];
            if !matcher.charge(parent, 1) {
                return None;
            }
            if is_loop(waiter)
                && waiter.pattern == pattern
                && waiter.parent == parent
                && matcher.any(parent, ready.iter(), |pending| {
                    pending.lineage == Some(waiter.global)
                        && pending.borrowed_from.is_none()
                        && pending.exposed
                        && !pending.found.provisional
                        && pending.found.next == waiter.found.next
                        && (starting
                            || !matcher.any(
                                parent,
                                pending.found.captures.iter(),
                                |&(node, _)| matcher.nodes[node].exit >= position * 2,
                            ))
                })
            {
                matcher.remove(parent, active, index)?;
                break;
            }
        }
    }
    Some(())
}

fn count_named_children(matcher: &Matcher<'_, '_, '_>, parent: usize) -> Option<usize> {
    let mut named = 0usize;
    for &node in &matcher.nodes[parent].children {
        if !matcher.charge(parent, 1) {
            return None;
        }
        if matcher.nodes[node].node.is_named() {
            named += 1;
        }
    }
    Some(named)
}

fn can_reuse_private_pending(
    matcher: &Matcher<'_, '_, '_>,
    ready: &[Pending],
    site: &TerminalSite,
    found: &Found,
) -> bool {
    // An unexposed fallback is still private. After its list loan is settled,
    // its working continuation can extend in place without a second clone.
    matcher.capture_mode
        && site.looping
        && matcher.any(site.parent, ready.iter(), |pending| {
            pending.lineage == Some(site.source)
                && pending.borrowed_from.is_none()
                && !pending.exposed
                && !pending.found.provisional
                && pending.found.next == found.next
        })
}

fn should_subsume_fresh_start(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready: &[Pending],
    site: &TerminalSite,
    head_next: usize,
    named: usize,
    has_captures: bool,
) -> bool {
    // An advanced captured prefix subsumes a fresh admission when another
    // pattern contends, or no independent list remains for that prefix. A
    // capture-free start has no shared prefix: it still competes independently
    // unless a spare slot already lets a rootless loop take the rest greedily.
    let full = occupied(matcher, active, pending_lists(matcher, active, ready)) >= matcher.lists();
    let spare = matcher.lists() > named;
    let looping_rootless = matcher.any(site.parent, active.iter(), |other| {
        is_loop(other)
            && other.pattern == site.pattern
            && other.parent == site.parent
            && other.step == site.step
            && other.found.next >= head_next
            && other
                .found
                .captures
                .iter()
                .all(|&(node, _)| node != site.parent)
    });
    if !site.looping
        && (site.competing || (full && has_captures) || (spare && looping_rootless))
        && matcher.any(site.parent, active.iter(), |other| {
            is_loop(other)
                && other.pattern == site.pattern
                && other.parent == site.parent
                && other.step == site.step
                && other.found.next >= head_next
        })
    {
        if full || (spare && looping_rootless && matcher.budget.is_some()) {
            matcher.note_pressure();
        }
        return true;
    }
    false
}

enum Survival {
    Stop,
    Continue(Option<usize>),
}

fn check_terminal_survival(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    site: &TerminalSite,
    found: &Found,
    previous_ready: usize,
    named: usize,
) -> Survival {
    let surviving = find_waiter(active, site.source);
    // Only a first admission can take its source's list. An extension cannot
    // resurrect the loop that reservation just retired.
    if surviving.is_none() && (site.looping || (matcher.capture_mode && previous_ready > 0)) {
        return Survival::Stop;
    }
    // Without a captured ancestor, each sibling is its own owner until the
    // budget strictly exceeds the live named children. A spare slot is what
    // lets one owner take the rest greedily.
    if site.looping {
        let has_ancestor = found.captures.iter().any(|&(node, _)| node == site.parent);
        if !has_ancestor && matcher.lists() <= named {
            if !matcher.capture_mode || matcher.lists() == named {
                matcher.note_pressure();
            }
            return Survival::Stop;
        }
    }
    // A match limit bounds simultaneous live owners, not returned captures.
    // A quantified continuation retains its taken units and its structural
    // start on one shared list. Taking another sibling past a full budget
    // exceeds the limit even when that sharing keeps raw occupancy below it.
    // Capture iteration records the receipt without touching any owner.
    if matcher.capture_mode
        && site.looping
        && let Some(index) = surviving
    {
        let current = &active[index];
        let structural = current
            .found
            .captures
            .iter()
            .any(|&(node, _)| node == current.parent);
        if current.found.next + usize::from(structural) > matcher.lists() {
            matcher.note_pressure();
        }
    }
    Survival::Continue(surviving)
}

fn commit_terminal_step<'q>(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'q>>,
    ready: &mut Vec<Pending>,
    site: &TerminalSite,
    (seq, owns, surviving): (&'q Sequence, bool, Option<usize>),
    (head, mut found, choices): (Found, Found, Vec<NullableChoice>),
) -> Option<()> {
    for capture in head.captures {
        if !matcher.charge(site.parent, 1) {
            return None;
        }
        found.captures.push(capture);
    }
    if !site.looping && site.step == 0 {
        found.first = head.first;
    }
    found.next = head.next;
    found.finish = found.finish.max(head.finish);
    if site.looping {
        for pending in ready.iter_mut() {
            if !matcher.charge(site.parent, 1) {
                return None;
            }
            if pending.borrowed_from == Some(site.source) {
                pending.borrowed_from = None;
            }
        }
        matcher.remove(site.parent, active, surviving?)?;
    }
    let global = if site.looping {
        site.source
    } else {
        matcher.alloc()
    };
    let ancestor: Vec<_> = found
        .captures
        .iter()
        .copied()
        .filter(|&(node, _)| node == site.parent)
        .collect();
    let bodies = found.captures.len() - ancestor.len();
    // A second lineage that takes a third body still has an open ancestor.
    // 2+2 never reaches that take; a single greedy line has no foreign pause.
    let retain = matcher.capture_mode
        && site.looping
        && bodies >= 3
        && !ancestor.is_empty()
        && ready
            .iter()
            .any(|pending| pending.lineage.is_some_and(|lineage| lineage != site.source));
    let retained_finish = ready
        .iter()
        .filter(|pending| pending.origin == site.parent)
        .map(|pending| pending.found.finish)
        .max();
    active.push(Waiter {
        pattern: site.pattern,
        parent: site.parent,
        seq,
        step: site.step,
        continuation: Continuation::Repeat,
        found,
        owns,
        scan_list: ScanList::Absent,
        global,
        choices,
        body: None,
    });
    if retain {
        if !matcher.charge(site.parent, 1) {
            return None;
        }
        ready.push(Pending {
            pattern: site.pattern,
            origin: site.parent,
            found: Found {
                captures: ancestor,
                first: site.parent,
                next: 0,
                finish: retained_finish.unwrap_or(0),
                provisional: true,
            },
            borrowed_from: Some(global),
            lineage: Some(global),
            exposed: false,
            delivered: 0,
            before_pressure: 0,
        });
    }
    Some(())
}

pub(super) fn commit(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &mut Vec<Pending>,
    log: &mut Vec<PoolResult>,
    through: usize,
) -> Option<()> {
    for waiter in active.iter().filter(|waiter| is_loop(waiter)) {
        if !matcher.charge(waiter.parent, 1) {
            return None;
        }
        if waiter.found.finish >= through
            || matcher.any(waiter.parent, ready.iter(), |pending| {
                pending.lineage == Some(waiter.global) && pending.found.next == waiter.found.next
            })
        {
            continue;
        }
        if waiter.seq.trailing_anchor
            && matcher.any(
                waiter.parent,
                matcher.nodes[waiter.parent].children[waiter.found.next..].iter(),
                |&node| matcher.nodes[node].node.is_named(),
            )
        {
            continue;
        }
        if matcher.capture_mode && try_reuse_private_pending(matcher, waiter, ready)? {
            continue;
        }
        supersede_prior_fallbacks(matcher, waiter, ready)?;
        ready.push(Pending {
            pattern: waiter.pattern,
            origin: waiter.parent,
            found: matcher.copy(waiter.parent, &waiter.found)?,
            borrowed_from: Some(waiter.global),
            lineage: Some(waiter.global),
            exposed: false,
            delivered: 0,
            before_pressure: 0,
        });
    }
    prune_exited_waiters(matcher, active, through)?;
    retire(matcher, active, ready, log, None)
}

fn try_reuse_private_pending(
    matcher: &Matcher<'_, '_, '_>,
    waiter: &Waiter<'_>,
    ready: &mut [Pending],
) -> Option<bool> {
    for pending in ready.iter_mut() {
        if !matcher.charge(waiter.parent, 1) {
            return None;
        }
        if pending.lineage == Some(waiter.global)
            && !pending.exposed
            && !pending.found.provisional
        {
            // Transfer a captured prefix when terminal confirmation
            // adds no new captures rather than cloning a duplicate
            // captured result. Keep the original pause frontier.
            if matcher.same_captures(
                waiter.parent,
                &pending.found.captures,
                &waiter.found.captures,
            ) {
                pending.borrowed_from = Some(waiter.global);
                return Some(true);
            }
            // Reusing a private list does not create a new capture
            // pause; keep the receipt at its original frontier.
            let pause = pending.found.finish;
            pending.found = matcher.copy(waiter.parent, &waiter.found)?;
            pending.found.finish = pause;
            pending.borrowed_from = Some(waiter.global);
            return Some(true);
        }
    }
    // A terminal confirmation that adds no new captures transfers its
    // prefix instead of cloning a duplicate fallback list. The
    // surviving entry keeps the live list for its descendants.
    Some(matcher.any(waiter.parent, ready.iter(), |pending: &Pending| {
        pending.lineage == Some(waiter.global)
            && matcher.same_captures(
                waiter.parent,
                &pending.found.captures,
                &waiter.found.captures,
            )
    }))
}

fn supersede_prior_fallbacks(
    matcher: &Matcher<'_, '_, '_>,
    waiter: &Waiter<'_>,
    ready: &mut Vec<Pending>,
) -> Option<()> {
    let mut index = 0;
    while index < ready.len() {
        if !matcher.charge(waiter.parent, 1) {
            return None;
        }
        let pending = &mut ready[index];
        if pending.lineage == Some(waiter.global) {
            // Once a newer fallback commits, an older superseded match
            // cannot be returned. Capture iteration keeps its receipts.
            if !matcher.capture_mode && pending.found.provisional {
                matcher.remove(waiter.parent, ready, index)?;
                continue;
            }
            pending.found.provisional = true;
        }
        index += 1;
    }
    Some(())
}

fn prune_exited_waiters(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    through: usize,
) -> Option<()> {
    let mut index = 0;
    while index < active.len() {
        let waiter = &active[index];
        if !matcher.charge(waiter.parent, 1) {
            return None;
        }
        if (waiter.body.is_some() || is_step(waiter)) && matcher.nodes[waiter.parent].exit < through
        {
            matcher.remove(waiter.parent, active, index)?;
        } else {
            index += 1;
        }
    }
    Some(())
}

// At an instruction boundary only closed capture spans can return capacity.
// Event-pause retirement retains its existing handling of open ancestors.
pub(super) fn retire(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    ready: &mut Vec<Pending>,
    log: &mut Vec<PoolResult>,
    closed_at: Option<usize>,
) -> Option<()> {
    let mut index = 0;
    while index < ready.len() {
        let pending = &ready[index];
        let Some(lineage) = pending.lineage else {
            index += 1;
            continue;
        };
        let open_capture = closed_at.is_some_and(|through| {
            matcher.any(
                pending.origin,
                pending.found.captures.iter(),
                |&(node, _)| matcher.nodes[node].exit >= through,
            )
        });
        let blocked_tail = matcher.capture_mode
            && pending
                .found
                .captures
                .get(pending.delivered)
                .is_some_and(|&(next, _)| {
                    matcher.any(pending.origin, active.iter(), |waiter| {
                        waiter.owns
                            && matcher.any(
                                pending.origin,
                                waiter.found.captures.iter(),
                                |&(node, _)| (node, waiter.pattern) < (next, pending.pattern),
                            )
                    })
                });
        if open_capture
            || blocked_tail
            || matcher.any(pending.origin, active.iter(), |waiter| {
                is_loop(waiter) && waiter.global == lineage
            })
        {
            index += 1;
            continue;
        }
        let completed = matcher.remove(pending.origin, ready, index)?;
        // Provisional snapshots are capture-iteration receipts, not matches.
        if matcher.capture_mode || !completed.found.provisional {
            log.push(completed.release(matcher));
        }
    }
    Some(())
}
