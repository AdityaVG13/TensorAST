//! Root admission, dispatch ordering, and epsilon/repeat forks for the shared pool.

use super::super::super::types::{CaptureQuantifier, Expr, Sequence, order};
use super::super::model::{Found, Matcher, effective_top};
use super::lists::{
    copy_choices, find_waiter, pending_lists, reserve_list, waiter_key,
};
use super::model::{
    Continuation, FixedRoot, NullableChoice, Pending, ScanList, SkipSite, Waiter,
};

// A zero-take continuation is an independent instruction owner. A fallible
// body keeps both alternatives until it returns. Empty prefixes need no list.
pub(super) fn fork_optional<'q>(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'q>>,
    ready: &[Pending],
    source: usize,
    position: usize,
    site: SkipSite,
) -> Option<Waiter<'q>> {
    let waiter = active.get(find_waiter(active, source)?)?;
    if waiter.seq.steps[waiter.step].quant != CaptureQuantifier::ZeroOrOne {
        return None;
    }
    let next_position = match site {
        SkipSite::SuffixEntry => {
            if !suffix_can_start(matcher, waiter.seq, waiter.step + 1, position) {
                return None;
            }
            matcher.nodes[position].position
        }
        SkipSite::EnteredBody => matcher.nodes[position].position + 1,
    };
    let mut choices = copy_choices(matcher, waiter)?;
    choices.push(NullableChoice {
        owner: source,
        parent: waiter.parent,
        step: waiter.step,
        skipped: true,
    });
    let step = waiter.step + 1;
    if matcher.any(waiter.parent, active.iter(), |other| {
        other.pattern == waiter.pattern
            && other.parent == waiter.parent
            && other.step == step
            && other.found.next <= next_position
            && other.choices == choices
            && matcher.same_captures(waiter.parent, &other.found.captures, &waiter.found.captures)
    }) {
        return None;
    }
    let next = Waiter {
        pattern: waiter.pattern,
        parent: waiter.parent,
        seq: waiter.seq,
        step,
        continuation: Continuation::Search,
        found: Found {
            next: next_position,
            ..matcher.copy(waiter.parent, &waiter.found)?
        },
        owns: waiter.owns,
        scan_list: ScanList::Absent,
        global: matcher.alloc(),
        choices,
        body: waiter.body.clone(),
    };
    let ready_lists = pending_lists(matcher, active, ready);
    if next.owns && !reserve_list(matcher, active, ready_lists, next.parent)? {
        return None;
    }
    // Reservation may retire this very nullable instruction. Its copied
    // prefix is not a surviving epsilon fork when the source has gone.
    find_waiter(active, source)?;
    Some(next)
}

// Epsilon instructions do not allocate on unrelated punctuation. Only the
// next concrete suffix entry can materialize its independent waiting owner.
fn suffix_can_start(
    matcher: &Matcher<'_, '_, '_>,
    seq: &Sequence,
    from: usize,
    pos: usize,
) -> bool {
    for step in &seq.steps[from..] {
        if !matcher.charge(pos, 1) {
            return false;
        }
        let node = matcher.nodes[pos].node;
        let mut atom = step;
        while let Expr::Group(group) = &atom.expr {
            if group.steps.len() != 1 {
                return false;
            }
            atom = &group.steps[0];
        }
        if atom.field.is_none_or(|field| node.field_id() == field)
            && matches!(&atom.expr, Expr::Node(selector, _, _) if matcher.selector(selector, node))
        {
            return true;
        }
        if step.quant != CaptureQuantifier::ZeroOrOne {
            break;
        }
    }
    false
}

// Exiting a repeat clones its consumed prefix, not the original unmatched
// start. Reserve while the loop still owns that prefix: stealing the loop's
// own list is legal, and the copied exit then takes its place.
pub(super) fn fork_repeat_exit(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &[Pending],
    source: usize,
    siblings: &[usize],
) -> Option<()> {
    let waiter = active.get(find_waiter(active, source)?)?;
    let next = Waiter {
        pattern: waiter.pattern,
        parent: waiter.parent,
        seq: waiter.seq,
        step: waiter.step + 1,
        continuation: if matcher
            .atom(&waiter.seq.steps[waiter.step], siblings, waiter.found.next)
            .is_empty()
        {
            Continuation::Search
        } else {
            Continuation::AdjacentSuffix
        },
        found: matcher.copy(waiter.parent, &waiter.found)?,
        owns: waiter.owns,
        scan_list: ScanList::Absent,
        global: matcher.alloc(),
        choices: copy_choices(matcher, waiter)?,
        body: None,
    };
    let lists = pending_lists(matcher, active, ready);
    if !next.owns || reserve_list(matcher, active, lists, next.parent)? {
        active.push(next);
    }
    Some(())
}

fn linear_children(matcher: &Matcher<'_, '_, '_>, parent: usize, seq: &Sequence) -> bool {
    let mut previous = None;
    for step in &seq.steps {
        let step = effective_top(step);
        let Expr::Node(selector, children, negated) = &step.expr else {
            return false;
        };
        if step.quant != CaptureQuantifier::One || !children.steps.is_empty() {
            return false;
        }
        let mut found = None;
        for &pos in &matcher.nodes[parent].children {
            if !matcher.charge(pos, 1) {
                return false;
            }
            if step
                .field
                .is_none_or(|f| matcher.nodes[pos].node.field_id() == f)
                && matcher.accepts_node(pos, selector, negated)
                && found.replace(pos).is_some()
            {
                return false;
            }
        }
        if found.is_none() || found <= previous {
            return false;
        }
        previous = found;
    }
    true
}

pub(super) fn dispatch_order(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    position: usize,
    paused: bool,
) -> Option<std::collections::VecDeque<usize>> {
    let entry = &matcher.nodes[position];
    let mut keys = Vec::new();
    for w in active {
        if !matcher.charge(position, 1) {
            return None;
        }
        if w.continuation == Continuation::Spent
            || entry.parent != Some(w.parent)
            || w.step >= w.seq.steps.len()
            || entry.position < w.found.next
        {
            continue;
        }
        let key = waiter_key(w);
        let looping = w.continuation == Continuation::Repeat;
        let skipped = w
            .choices
            .iter()
            .any(|choice| choice.skipped && choice.at_suffix(w.parent, w.step));
        // A pause pins completed lists: new contenders run before greedy continuations.
        // Dispatch priority is not the priority for stealing a list.
        let resumed = matcher.capture_mode
            && paused
            && (looping
                || matcher.any(w.parent, &w.seq.steps[..w.step], |step| {
                    step.quant == CaptureQuantifier::OneOrMore
                }));
        keys.push((
            key.0,
            key.1,
            resumed,
            std::cmp::Reverse(w.step + usize::from(looping)),
            (looping, skipped),
            key.3,
        ));
    }
    order(
        &mut keys,
        |key| *key,
        matcher.control,
        entry.node.start_byte(),
    )
    .then(|| keys.into_iter().map(|key| key.5).collect())
}

pub(super) fn admit_roots<'q>(
    matcher: &Matcher<'_, '_, '_>,
    roots: &[FixedRoot<'q>],
    active: &mut Vec<Waiter<'q>>,
    ready: &[Pending],
    linear: &mut std::collections::BTreeSet<(usize, usize)>,
    pos: usize,
) -> Option<()> {
    for root in roots {
        if !root.matches(matcher, pos) {
            continue;
        }
        let owns = !root.step.captures.is_empty();
        if owns && !reserve_list(matcher, active, pending_lists(matcher, active, ready), pos)? {
            continue;
        }
        if linear_children(matcher, pos, root.seq) {
            linear.insert((root.pattern, pos));
        }
        active.push(Waiter {
            pattern: root.pattern,
            parent: pos,
            seq: root.seq,
            step: 0,
            continuation: Continuation::Search,
            found: Found {
                captures: root.captures(pos),
                first: pos,
                next: 0,
                finish: pos * 2,
                provisional: false,
            },
            owns,
            scan_list: ScanList::Absent,
            global: matcher.alloc(),
            choices: Vec::new(),
            body: None,
        });
    }
    Some(())
}
