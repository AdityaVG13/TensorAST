//! Shared-pool execution of transferable field bodies, and list budgeting
//! for recursive assignments that cannot transfer their entry owner.
use super::super::super::types::{CaptureQuantifier, Expr, Sequence, Step};
use super::super::model::{Matcher, effective_top};
use super::admit::fork_optional;
use super::lists::{copy_choices, find_waiter, pending_lists, reserve_list};
use super::model::{
    BodyReturn, Continuation, NullableChoice, Pending, ScanList, SkipSite, Waiter,
};

enum BodyEntry<'a, 'q> {
    Done(bool),
    Enter {
        step: &'q Step,
        children: &'q Sequence,
        can_search: bool,
        later: &'a [usize],
    },
}

struct BodyReturnCtx<'a> {
    pattern: usize,
    origin: usize,
    parent: usize,
    next_step: usize,
    source_global: usize,
    pos: usize,
    fork: bool,
    later: &'a [usize],
}

enum BodyUnwind<'q> {
    Completed,
    Pushed(Waiter<'q>),
}

// An exclusive field can enter a required body by moving its waiter. The
// body's own forks then run at the same traversal entries as competing roots.
pub(super) fn advance_body(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &mut Vec<Pending>,
    current: usize,
    pos: usize,
    covered: &mut std::collections::BTreeSet<(usize, usize)>,
) -> Option<bool> {
    let source = &active[current];
    let (step, children, can_search, later) = match check_body_entry(matcher, source, pos) {
        BodyEntry::Done(done) => return Some(done),
        BodyEntry::Enter {
            step,
            children,
            can_search,
            later,
        } => (step, children, can_search, later),
    };
    let entry = &matcher.nodes[pos];
    let pattern = source.pattern;
    let origin = source
        .body
        .as_ref()
        .map_or(source.parent, |body| body.origin);
    mark_covered_choices(matcher, &source.choices, source.parent, source.step, pos, covered)?;
    let optional = step.quant == CaptureQuantifier::ZeroOrOne;
    let captures = matcher.step_captures(pos, step);
    if optional && !captures && has_confirmed_optional_duplicate(matcher, active, source, pos, entry.position)
    {
        // A confirmed earlier take already searches this suffix with the
        // same captures. The capture-free retry cannot create a new owner.
        matcher.remove(pos, active, current)?;
        return Some(true);
    }
    let source_global = source.global;
    let source_owns = source.owns;
    let parent = source.parent;
    let next_step = source.step + 1;
    let confirming = optional && source_owns;
    let fork = optional || can_search && (!step.anchor || !entry.node.is_named()) && captures;
    let mut advanced = build_body_waiter(
        matcher,
        active,
        current,
        pos,
        (step, optional, fork),
        (pattern, entry.position),
    )?;
    if optional
        && source_owns
        && !children.steps.is_empty()
        && !maybe_fork_optional_skip(matcher, active, ready, source_global, pos)
    {
        return Some(true);
    }
    if advanced.owns
        && (fork || !source_owns)
        && !reserve_body_waiter_list(
            matcher,
            active,
            ready,
            pos,
            optional
                || captures
                    && advanced
                        .choices
                        .iter()
                        .any(|choice| choice.skipped && choice.at_suffix(parent, next_step - 1)),
        )?
    {
        return Some(true);
    }
    if !children.steps.is_empty() {
        advanced.body = Some(std::rc::Rc::new(BodyReturn {
            origin,
            parent: advanced.parent,
            seq: advanced.seq,
            step: advanced.step,
            next: advanced.found.next,
            confirming: confirming.then_some(source_global),
            outer: advanced.body,
        }));
        advanced.parent = pos;
        advanced.seq = children;
        advanced.step = 0;
        advanced.found.next = 0;
    }
    let ctx = BodyReturnCtx {
        pattern,
        origin,
        parent,
        next_step,
        source_global,
        pos,
        fork,
        later,
    };
    match unwind_completed_bodies(matcher, active, ready, advanced, &ctx)? {
        BodyUnwind::Completed => Some(true),
        BodyUnwind::Pushed(waiter) => {
            active.push(waiter);
            Some(true)
        }
    }
}

fn build_body_waiter<'q>(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'q>>,
    current: usize,
    pos: usize,
    (step, optional, fork): (&Step, bool, bool),
    (pattern, entry_position): (usize, usize),
) -> Option<Waiter<'q>> {
    let source = &active[current];
    let mut choices = copy_choices(matcher, source)?;
    if optional {
        choices.push(NullableChoice {
            owner: source.global,
            parent: source.parent,
            step: source.step,
            skipped: false,
        });
    }
    let owns = source.owns || !step.captures.is_empty();
    let (parent, seq, next_step, body) = (
        source.parent,
        source.seq,
        source.step + 1,
        source.body.clone(),
    );
    let (global, mut found) = if fork {
        (matcher.alloc(), matcher.copy(pos, &source.found)?)
    } else {
        let source = matcher.remove(pos, active, current)?;
        (source.global, source.found)
    };
    if !matcher.charge(pos, step.captures.len()) {
        return None;
    }
    found
        .captures
        .extend(step.captures.iter().map(|&id| (pos, id)));
    found.finish = pos * 2;
    found.next = entry_position + 1;
    Some(Waiter {
        pattern,
        parent,
        seq,
        step: next_step,
        continuation: Continuation::Search,
        found,
        owns,
        scan_list: ScanList::Absent,
        global,
        choices,
        body,
    })
}

fn check_body_entry<'a, 'q>(
    matcher: &'a Matcher<'_, '_, '_>,
    source: &Waiter<'q>,
    pos: usize,
) -> BodyEntry<'a, 'q> {
    let step = effective_top(&source.seq.steps[source.step]);
    let Expr::Node(selector, children, negated) = &step.expr else {
        return BodyEntry::Done(false);
    };
    let entry = &matcher.nodes[pos];
    let field = entry.node.field_id();
    if step.field.is_some_and(|required| required != field) {
        return BodyEntry::Done(source.body.is_some() && step.quant != CaptureQuantifier::ZeroOrOne);
    }
    let later = &matcher.nodes[source.parent].children[entry.position + 1..];
    let can_search = step.field.map_or(!later.is_empty(), |required| {
        matcher.any(pos, later, |&sibling| {
            matcher.nodes[sibling].node.field_id() == required
        })
    });
    if source.body.is_none()
        && (children.steps.is_empty()
            || step.quant != CaptureQuantifier::One
            || step.field.is_none()
            || can_search
            || source.scan_list != ScanList::Absent
            || !source.choices.is_empty()
            || source.seq.trailing_anchor
            || !transferable_body(matcher, children, pos))
    {
        return BodyEntry::Done(false);
    }
    if !matcher.accepts_node(pos, selector, negated) {
        return BodyEntry::Done(step.quant != CaptureQuantifier::ZeroOrOne);
    }
    BodyEntry::Enter {
        step,
        children,
        can_search,
        later,
    }
}

fn mark_covered_choices(
    matcher: &Matcher<'_, '_, '_>,
    choices: &[NullableChoice],
    parent: usize,
    step: usize,
    pos: usize,
    covered: &mut std::collections::BTreeSet<(usize, usize)>,
) -> Option<()> {
    for choice in choices {
        if !matcher.charge(pos, 1) {
            return None;
        }
        if !choice.skipped && choice.at_suffix(parent, step) {
            covered.insert((choice.owner, pos));
        }
    }
    Some(())
}

fn has_confirmed_optional_duplicate(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    source: &Waiter<'_>,
    pos: usize,
    entry_position: usize,
) -> bool {
    matcher.any(pos, active.iter(), |waiter| {
        waiter.parent == source.parent
            && waiter.step == source.step + 1
            && waiter.found.next <= entry_position
            && waiter.choices.iter().any(|choice| {
                !choice.skipped && choice.owner == source.global && choice.step == source.step
            })
            && matcher.same_captures(pos, &waiter.found.captures, &source.found.captures)
    })
}

fn maybe_fork_optional_skip(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &[Pending],
    source_global: usize,
    pos: usize,
) -> bool {
    if let Some(skip) = fork_optional(
        matcher,
        active,
        ready,
        source_global,
        pos,
        SkipSite::EnteredBody,
    ) {
        active.push(skip);
    }
    find_waiter(active, source_global).is_some()
}

fn reserve_body_waiter_list(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    ready: &[Pending],
    pos: usize,
    retire_optional: bool,
) -> Option<bool> {
    // A moved captured prefix already has its list. A fork and a first
    // capture must acquire one even if the predecessor was uncaptured.
    if retire_optional {
        retire_failed_optional_bodies(matcher, active, pos)?;
    }
    let lists = pending_lists(matcher, active, ready);
    reserve_list(matcher, active, lists, pos)
}

fn unwind_completed_bodies<'q>(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'q>>,
    ready: &mut Vec<Pending>,
    mut advanced: Waiter<'q>,
    ctx: &BodyReturnCtx<'_>,
) -> Option<BodyUnwind<'q>> {
    while advanced.step == advanced.seq.steps.len() {
        if !matcher.charge(ctx.pos, 1) {
            return None;
        }
        let Some(body) = advanced.body.take() else {
            finish_top_level_body(matcher, active, ready, advanced, ctx);
            return Some(BodyUnwind::Completed);
        };
        if !reconcile_confirmed_body(matcher, active, &body, &advanced.found.captures, ctx.pos)? {
            return Some(BodyUnwind::Completed);
        }
        advanced.parent = body.parent;
        advanced.seq = body.seq;
        advanced.step = body.step;
        advanced.found.next = body.next;
        body.outer.clone_into(&mut advanced.body);
    }
    Some(BodyUnwind::Pushed(advanced))
}

fn finish_top_level_body(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut [Waiter<'_>],
    ready: &mut Vec<Pending>,
    advanced: Waiter<'_>,
    ctx: &BodyReturnCtx<'_>,
) {
    if matcher.capture_mode
        && ctx.fork
        && find_waiter(active, ctx.source_global).is_none()
        && matcher.any(ctx.pos, ready.iter(), |pending| {
            pending.pattern == ctx.pattern && pending.origin == ctx.origin
        })
    {
        // The earlier completion pins its list. An evicted source
        // cannot publish another terminal fork of that prefix.
        return;
    }
    if matcher.capture_mode {
        for choice in &advanced.choices {
            if choice.at_suffix(ctx.parent, ctx.next_step - 1)
                && let Some(index) = find_waiter(active, choice.owner)
                && active[index].parent == choice.parent
                && active[index].step == choice.step
                && !matcher.any(ctx.pos, ctx.later, |&node| {
                    admits_step(matcher, &active[index].seq.steps[active[index].step], node)
                })
            {
                // Its list still participates in this entry's pause.
                active[index].continuation = Continuation::Exhausted;
            }
        }
    }
    ready.push(Pending {
        pattern: ctx.pattern,
        origin: ctx.origin,
        found: advanced.found,
        borrowed_from: None,
        lineage: None,
        exposed: false,
        delivered: 0,
        before_pressure: 0,
    });
}

fn reconcile_confirmed_body(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    body: &BodyReturn<'_>,
    captures: &[(usize, u32)],
    pos: usize,
) -> Option<bool> {
    let Some(owner) = body.confirming else {
        return Some(true);
    };
    if find_waiter(active, owner).is_none() {
        // A speculative optional body cannot publish the copy of its
        // captured prefix if the source was reclaimed before confirmation.
        return Some(false);
    }
    if matcher.any(pos, active.iter(), |earlier| {
        earlier.parent == body.parent
            && earlier.step == body.step
            && earlier.found.next <= body.next
            && earlier.choices.iter().any(|choice| {
                choice.owner == owner && !choice.skipped && choice.at_suffix(body.parent, body.step)
            })
            && matcher.same_captures(pos, &earlier.found.captures, captures)
    }) {
        // Confirmed, capture-free takes with an identical live suffix
        // merge here, not while a speculative body might still fail.
        return Some(false);
    }
    // The skip and the confirmed take now have the same suffix and
    // captures. The pending take could not merge before confirmation.
    let mut index = 0;
    while index < active.len() {
        if !matcher.charge(pos, 1) {
            return None;
        }
        let waiter = &active[index];
        if waiter.parent == body.parent
            && waiter.step == body.step
            && waiter.found.next == body.next
            && waiter.choices.iter().any(|choice| {
                choice.skipped && choice.owner == owner && choice.at_suffix(body.parent, body.step)
            })
            && matcher.same_captures(pos, &waiter.found.captures, captures)
        {
            matcher.remove(pos, active, index)?;
        } else {
            index += 1;
        }
    }
    Some(true)
}

fn admits_step(matcher: &Matcher<'_, '_, '_>, step: &Step, pos: usize) -> bool {
    let step = effective_top(step);
    step.field
        .is_none_or(|field| matcher.nodes[pos].node.field_id() == field)
        && match &step.expr {
            Expr::Node(selector, _, negated) => matcher.accepts_node(pos, selector, negated),
            _ => true,
        }
}

fn retire_failed_optional_bodies(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    pos: usize,
) -> Option<()> {
    let entry = &matcher.nodes[pos];
    let parent = entry.parent?;
    let mut index = 0;
    while index < active.len() {
        if !matcher.charge(pos, 1) {
            return None;
        }
        let waiter = &active[index];
        if waiter.parent == parent && waiter.owns {
            let mut returns = waiter.body.as_deref();
            let optional = loop {
                let Some(body) = returns else { break false };
                if !matcher.charge(pos, 1) {
                    return None;
                }
                if body.confirming.is_some() {
                    break true;
                }
                returns = body.outer.as_deref();
            };
            if optional
                && !matcher.any(
                    pos,
                    &matcher.nodes[parent].children[entry.position..],
                    |&node| admits_step(matcher, &waiter.seq.steps[waiter.step], node),
                )
            {
                // The epsilon branch has already been admitted. A failed take
                // cannot contend with the suffix's subsequent capture.
                matcher.remove(pos, active, index)?;
                continue;
            }
        }
        index += 1;
    }
    Some(())
}

fn transferable_body(matcher: &Matcher<'_, '_, '_>, sequence: &Sequence, pos: usize) -> bool {
    !sequence.trailing_anchor
        && !matcher.any(pos, &sequence.steps, |step| {
            let step = effective_top(step);
            !matches!(
                step.quant,
                CaptureQuantifier::One | CaptureQuantifier::ZeroOrOne
            ) || match &step.expr {
                Expr::Node(_, children, _) => !transferable_body(matcher, children, pos),
                _ => true,
            }
        })
}

pub(super) fn required_body(
    matcher: &Matcher<'_, '_, '_>,
    sequence: &Sequence,
    pos: usize,
) -> bool {
    !sequence.trailing_anchor
        && !matcher.any(pos, &sequence.steps, |step| {
            let step = effective_top(step);
            step.anchor
                || step.quant != CaptureQuantifier::One
                || match &step.expr {
                    Expr::Node(_, children, _) => !required_body(matcher, children, pos),
                    _ => true,
                }
        })
}
