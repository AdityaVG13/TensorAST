//! Per-event waiter advancement, head admission, leaf admission, and pause
//! settlement for the shared finite pool.

use super::super::super::types::{CaptureQuantifier, Query, Sequence, charge};
use super::super::model::{Found, Matcher, effective_top};
use super::admit::{admit_roots, dispatch_order, fork_optional, fork_repeat_exit};
use super::lists::{
    capture_pause, copy_choices, drain_guaranteed, find_waiter, intervening_leaf, occupied,
    pending_lists, pop_top_snapshot, push_top_snapshot, reserve_list, reserve_list_for,
    settle_pending,
};
use super::model::{
    CaptureTrace, Continuation, FixedRoot, NullableChoice, Pending, PoolResult, ScanList,
    SkipSite, Waiter,
};
use super::{live, terminal};

pub(super) struct PoolState<'q> {
    pub(super) active: Vec<Waiter<'q>>,
    pub(super) ready: Vec<Pending>,
    pub(super) log: Vec<PoolResult>,
    pub(super) capture_pauses: terminal::CapturePauses,
    pub(super) linear: std::collections::BTreeSet<(usize, usize)>,
}

struct EventPause {
    pos: usize,
    guard: usize,
    previous_ready: usize,
    progressed: bool,
    fixed_progressed: bool,
    covered_entries: std::collections::BTreeSet<(usize, usize)>,
    blocked_scans: Vec<usize>,
}

pub(super) fn run_event_pause<'q>(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'q>,
    (leaves, containers): (&[FixedRoot<'q>], &[FixedRoot<'q>]),
    pos: usize,
    limit: usize,
    capture_trace: &mut Option<&mut CaptureTrace>,
) -> Option<()> {
    matcher.event.set(pos * 2);
    if !charge(matcher.control, matcher.nodes[pos].node.start_byte(), 1) {
        return None;
    }
    terminal::commit(
        matcher,
        &mut state.active,
        &mut state.ready,
        &mut state.log,
        pos * 2,
    )?;
    // A live body reaches this entry before new root admissions can
    // steal its enclosing list. Recursive confirmations still account for
    // all roots admitted at their entry.
    let body_first = should_defer_root_admission(matcher, state, pos, limit);
    if !body_first {
        admit_roots(
            matcher,
            containers,
            &mut state.active,
            &state.ready,
            &mut state.linear,
            pos,
        )?;
    }
    let mut pause = EventPause {
        pos,
        guard: matcher.ancestors.borrow().len(),
        previous_ready: state.ready.len(),
        progressed: false,
        fixed_progressed: false,
        covered_entries: std::collections::BTreeSet::new(),
        blocked_scans: Vec::new(),
    };
    advance_waiters_at_pos(matcher, state, &mut pause, limit)?;
    pop_top_snapshot(matcher, pause.guard, &mut state.active);
    if body_first {
        admit_roots(
            matcher,
            containers,
            &mut state.active,
            &state.ready,
            &mut state.linear,
            pos,
        )?;
    }
    admit_leaves_at_pos(matcher, leaves, state, pos)?;
    state
        .active
        .retain(|waiter| waiter.continuation != Continuation::Spent);
    terminal::commit(
        matcher,
        &mut state.active,
        &mut state.ready,
        &mut state.log,
        pos * 2,
    )?;
    settle_post_commit(matcher, state, &pause, limit)?;
    settle_capture_pause_and_trace(matcher, state, pos, capture_trace)
}

fn should_defer_root_admission(
    matcher: &Matcher<'_, '_, '_>,
    state: &PoolState<'_>,
    pos: usize,
    limit: usize,
) -> bool {
    matcher.capture_mode
        && matcher.any(pos, state.active.iter(), |waiter| {
            waiter.body.is_some()
                && matcher.nodes[pos].parent == Some(waiter.parent)
                && (!matcher.any(pos, &state.ready, |pending| {
                    intervening_leaf(matcher, waiter, pending)
                }) || occupied(
                    matcher,
                    &state.active,
                    pending_lists(matcher, &state.active, &state.ready),
                ) < limit)
        })
}

fn advance_waiters_at_pos(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &mut EventPause,
    limit: usize,
) -> Option<()> {
    // Step 2: advance waiters for which pos is a direct child. Optional
    // exits fork after their consuming head, not at root admission: an
    // eager skip can steal the sole list before the body ever advances.
    let child_pos = {
        let e = &matcher.nodes[pause.pos];
        (e.parent, e.position)
    };
    let mut order = dispatch_order(
        matcher,
        &state.active,
        pause.pos,
        pause.previous_ready != 0,
    )?;
    while let Some(wglobal) = order.pop_front() {
        advance_one_waiter(
            matcher,
            state,
            pause,
            &mut order,
            (wglobal, limit, child_pos),
        )?;
    }
    state.active.retain(|waiter| {
        !pause.blocked_scans.contains(&waiter.global)
            && !waiter
                .choices
                .iter()
                .any(|choice| pause.blocked_scans.contains(&choice.owner))
    });
    Some(())
}

fn advance_one_waiter(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &mut EventPause,
    order: &mut std::collections::VecDeque<usize>,
    (wglobal, limit, child_pos): (usize, usize, (Option<usize>, usize)),
) -> Option<()> {
    // Closed retired results release their lists before the next
    // instruction; open ancestor captures still pin their snapshots.
    terminal::retire(
        matcher,
        &state.active,
        &mut state.ready,
        &mut state.log,
        Some(pause.pos * 2),
    )?;
    let cur = match find_waiter(&state.active, wglobal) {
        Some(i) if state.active[i].continuation != Continuation::Exhausted => i,
        _ => return Some(()),
    };
    if is_evicted_since_guard(matcher, pause.guard, wglobal) {
        return Some(());
    }
    let siblings = match prepare_waiter_advance(matcher, state, pause, cur, child_pos)? {
        WaiterPrep::Skip => return Some(()),
        WaiterPrep::Ready(siblings) => siblings,
    };
    if is_subsumed_by_repeat_loop(matcher, &state.active, &state.active[cur], child_pos.1) {
        return Some(());
    }
    let choices = copy_choices(matcher, &state.active[cur])?;
    let (head_guard, heads) =
        match probe_step_heads(matcher, state, wglobal, siblings, child_pos.1)? {
            ProbeHeads::Evicted => return Some(()),
            ProbeHeads::Ready { guard, heads } => (guard, heads),
        };
    let (wpattern, wparent, wstep, wowns, looping, sequence) = {
        let Some(index) = find_waiter(&state.active, wglobal) else {
            if !pause.covered_entries.contains(&(wglobal, pause.pos)) {
                fork_optional_suffix(matcher, state, pause, order, wglobal);
            }
            return Some(());
        };
        let w = &state.active[index];
        (
            w.pattern,
            w.parent,
            w.step,
            w.owns,
            w.continuation == Continuation::Repeat,
            w.seq,
        )
    };
    let repeating = sequence.steps[wstep].quant == CaptureQuantifier::OneOrMore;
    let head_ctx = HeadStepCtx {
        wglobal,
        wpattern,
        wparent,
        wstep,
        wowns,
        looping,
        sequence,
        repeating,
        sole: heads.len() == 1 && state.linear.contains(&(wpattern, wparent)),
        field_commit: is_field_commit(
            matcher,
            sequence,
            wstep,
            wparent,
            (child_pos.1, pause.pos),
            &heads,
            siblings,
        ),
        head_guard,
        limit,
        siblings,
        choices: &choices,
    };
    for mut head in heads {
        process_step_head(matcher, state, pause, &head_ctx, &mut head)?;
    }
    // A consuming continuation already reached this suffix entry.
    // Do not recreate a dominated epsilon owner after an eviction.
    if !pause.covered_entries.contains(&(wglobal, pause.pos)) {
        fork_optional_suffix(matcher, state, pause, order, wglobal);
    }
    Some(())
}

fn is_evicted_since_guard(matcher: &Matcher<'_, '_, '_>, guard: usize, wglobal: usize) -> bool {
    let pool = matcher.ancestors.borrow();
    pool[guard..]
        .iter()
        .any(|c| !c.valid && c.global == wglobal)
}

enum WaiterPrep<'a> {
    Skip,
    Ready(&'a [usize]),
}

fn prepare_waiter_advance<'a>(
    matcher: &'a Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &mut EventPause,
    cur: usize,
    (pparent_opt, k): (Option<usize>, usize),
) -> Option<WaiterPrep<'a>> {
    let (wparent, wstep, wnext, immediate) = {
        let w = &state.active[cur];
        (
            w.parent,
            w.step,
            w.found.next,
            w.continuation != Continuation::Search,
        )
    };
    if k < wnext {
        return Some(WaiterPrep::Skip);
    }
    if immediate && k > wnext {
        matcher.remove(wparent, &mut state.active, cur)?;
        return Some(WaiterPrep::Skip);
    }
    let Some(pp) = pparent_opt else {
        return Some(WaiterPrep::Skip);
    };
    let siblings = matcher.nodes[pp].children.as_slice();
    if wstep >= state.active[cur].seq.steps.len() {
        return Some(WaiterPrep::Skip);
    }
    if state.active[cur].seq.steps[wstep].anchor
        && !check_waiter_anchor(matcher, &mut state.active, cur, siblings, k, pause.guard)?
    {
        return Some(WaiterPrep::Skip);
    }
    if matcher.any(wparent, &state.active[cur].choices, |choice| {
        choice.skipped
            && choice.at_suffix(wparent, wstep)
            && pause.covered_entries.contains(&(choice.owner, pause.pos))
    }) {
        return Some(WaiterPrep::Skip);
    }
    if live::advance_body(
        matcher,
        &mut state.active,
        &mut state.ready,
        cur,
        pause.pos,
        &mut pause.covered_entries,
    )? {
        return Some(WaiterPrep::Skip);
    }
    Some(WaiterPrep::Ready(siblings))
}

fn check_waiter_anchor(
    matcher: &Matcher<'_, '_, '_>,
    active: &mut Vec<Waiter<'_>>,
    cur: usize,
    siblings: &[usize],
    k: usize,
    guard: usize,
) -> Option<bool> {
    let from = active[cur].found.next;
    let lo = from.min(siblings.len());
    let hi = k.min(siblings.len());
    if lo < hi {
        for &ci in &siblings[lo..hi] {
            if !matcher.charge(ci, 1) {
                matcher.ancestors.borrow_mut().truncate(guard);
                return None;
            }
            if matcher.nodes[ci].node.is_named() {
                active.remove(cur);
                return Some(false);
            }
        }
    }
    Some(true)
}

fn is_subsumed_by_repeat_loop(
    matcher: &Matcher<'_, '_, '_>,
    active: &[Waiter<'_>],
    waiter: &Waiter<'_>,
    k: usize,
) -> bool {
    let sequence = waiter.seq;
    let repeating = sequence.steps[waiter.step].quant == CaptureQuantifier::OneOrMore;
    let looping = waiter.continuation == Continuation::Repeat;
    // A surviving greedy loop subsumes a new start only after that
    // loop actually consumes this event. An evicted loop cannot
    // suppress later starts merely because its unit would match.
    repeating
        && waiter.step + 1 < sequence.steps.len()
        && !looping
        && matcher.any(waiter.parent, active.iter(), |other| {
            other.continuation == Continuation::Repeat
                && other.pattern == waiter.pattern
                && other.parent == waiter.parent
                && other.step == waiter.step
                && other.found.next > k
        })
}

enum ProbeHeads {
    Evicted,
    Ready { guard: usize, heads: Vec<Found> },
}

fn probe_step_heads(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    wglobal: usize,
    siblings: &[usize],
    k: usize,
) -> Option<ProbeHeads> {
    let cur = find_waiter(&state.active, wglobal).unwrap_or(0);
    let (sequence, wstep, wparent, looping) = {
        let w = &state.active[cur];
        (
            w.seq,
            w.step,
            w.parent,
            w.continuation == Continuation::Repeat,
        )
    };
    let repeating = sequence.steps[wstep].quant == CaptureQuantifier::OneOrMore;
    // Nested confirmations borrow current owners, not duplicate lists.
    let guard = push_top_snapshot(
        matcher,
        &state.active,
        pending_lists(matcher, &state.active, &state.ready),
    );
    let heads = if repeating {
        matcher.atom(&sequence.steps[wstep], siblings, k)
    } else {
        matcher.one(&sequence.steps[wstep], siblings, k)
    };
    // Nested matching invalidates the snapshot before the top-level
    // waiter vector is reconciled. Never resume an evicted owner.
    let still_alive = matcher.ancestors.borrow()[guard..]
        .iter()
        .all(|claim| claim.global != wglobal || claim.valid);
    pop_top_snapshot(matcher, guard, &mut state.active);
    if !still_alive {
        return Some(ProbeHeads::Evicted);
    }
    if looping
        && heads.is_empty()
        && let Some(index) = find_waiter(&state.active, wglobal)
    {
        matcher.remove(wparent, &mut state.active, index)?;
    }
    Some(ProbeHeads::Ready { guard, heads })
}

fn is_field_commit(
    matcher: &Matcher<'_, '_, '_>,
    sequence: &Sequence,
    wstep: usize,
    wparent: usize,
    (k, pos): (usize, usize),
    heads: &[Found],
    siblings: &[usize],
) -> bool {
    // The captured source moves with a consuming field instruction when
    // there is no later sibling in that field to keep it searching.
    heads.len() == 1
        && sequence.steps[wstep].quant == CaptureQuantifier::One
        && effective_top(&sequence.steps[wstep])
            .field
            .is_some_and(|field| {
                !matcher.any(wparent, &siblings[k + 1..], |&node| {
                    matcher.nodes[node].node.field_id() == field
                })
            })
        && (matcher.capture_mode || live::required_body(matcher, sequence, pos))
}

#[allow(clippy::struct_excessive_bools)]
struct HeadStepCtx<'a, 'q> {
    wglobal: usize,
    wpattern: usize,
    wparent: usize,
    wstep: usize,
    wowns: bool,
    looping: bool,
    sequence: &'q Sequence,
    repeating: bool,
    sole: bool,
    field_commit: bool,
    head_guard: usize,
    limit: usize,
    siblings: &'a [usize],
    choices: &'a [NullableChoice],
}

enum HeadReserve {
    Proceed,
    DropRestoreProgress,
    DropKeepProgress,
}

struct JoinedHead {
    captures: Vec<(usize, u32)>,
    src_first: usize,
    src_finish: usize,
    owns: bool,
    done: bool,
    borrowed_from: Option<usize>,
}

fn process_step_head<'q>(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'q>,
    pause: &mut EventPause,
    ctx: &HeadStepCtx<'_, 'q>,
    head: &mut Found,
) -> Option<()> {
    if !matcher.charge(ctx.wparent, 1) {
        matcher.ancestors.borrow_mut().truncate(ctx.head_guard);
        return None;
    }
    for choice in ctx.choices {
        if !matcher.charge(ctx.wparent, 1) {
            return None;
        }
        if !choice.skipped && choice.at_suffix(ctx.wparent, ctx.wstep) {
            pause.covered_entries.insert((choice.owner, pause.pos));
        }
    }
    if ctx.repeating
        && let Some(&last) = ctx.siblings.get(head.next.saturating_sub(1))
    {
        head.finish = matcher.nodes[last].exit;
    }
    let previously_progressed = pause.progressed;
    let previously_fixed_progressed = pause.fixed_progressed;
    let done = ctx.wstep + 1 == ctx.sequence.steps.len();
    if ctx.repeating && done {
        pause.progressed = true;
        let taken_head = Found {
            captures: std::mem::take(&mut head.captures),
            first: head.first,
            next: head.next,
            finish: head.finish,
            provisional: head.provisional,
        };
        return terminal::advance(
            matcher,
            &mut state.active,
            &mut state.ready,
            ctx.wglobal,
            taken_head,
            pause.pos,
            pause.previous_ready,
            &mut state.capture_pauses,
        );
    }
    if done
        && ctx.sequence.trailing_anchor
        && matcher.any(
            ctx.wparent,
            ctx.siblings[head.next.min(ctx.siblings.len())..]
                .iter()
                .copied(),
            |ci| matcher.nodes[ci].node.is_named(),
        )
    {
        return Some(());
    }
    let joined = match join_head_captures(matcher, state, pause, ctx, head, done)? {
        JoinedStatus::Skip => return Some(()),
        JoinedStatus::Ready(joined) => joined,
    };
    pause.progressed = true;
    pause.fixed_progressed = true;
    if joined.owns && !joined.transfer && joined.borrowed_from.is_none() {
        match reserve_head_lists(matcher, state, pause, ctx, done)? {
            HeadReserve::Proceed => {}
            HeadReserve::DropRestoreProgress => {
                pause.progressed = previously_progressed;
                pause.fixed_progressed = previously_fixed_progressed;
                return Some(());
            }
            HeadReserve::DropKeepProgress => return Some(()),
        }
    }
    commit_or_push_head(matcher, state, pause, ctx, head, joined.into_committed(done))
}

struct JoinedHeadSource {
    captures: Vec<(usize, u32)>,
    src_first: usize,
    src_finish: usize,
    owns: bool,
    transfer: bool,
    borrowed_from: Option<usize>,
}

impl JoinedHeadSource {
    fn into_committed(self, done: bool) -> JoinedHead {
        JoinedHead {
            captures: self.captures,
            src_first: self.src_first,
            src_finish: self.src_finish,
            owns: self.owns,
            done,
            borrowed_from: self.borrowed_from,
        }
    }
}

enum JoinedStatus {
    Skip,
    Ready(JoinedHeadSource),
}

fn join_head_captures(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &EventPause,
    ctx: &HeadStepCtx<'_, '_>,
    head: &Found,
    done: bool,
) -> Option<JoinedStatus> {
    let transfer = ctx.wowns
        && (ctx.field_commit
            || done && head.captures.is_empty()
            || ctx.sole
                && effective_top(&matcher.query.patterns[ctx.wpattern].step)
                    .captures
                    .is_empty());
    let owns = ctx.wowns || !head.captures.is_empty();
    // An earlier unanchored Search waiter at the next instruction with identical
    // captures subsumes later starts when this step adds no new captures
    // (except capture_mode with owns == true, where finalize_pool_results
    // retains duplicate root-only capture matches).
    if !done
        && !ctx.repeating
        && (!owns || !matcher.capture_mode)
        && !ctx.sequence.steps[ctx.wstep + 1].anchor
        && head.captures.is_empty()
    {
        let src_captures = if owns {
            find_waiter(&state.active, ctx.wglobal)
                .map(|i| state.active[i].found.captures.as_slice())
        } else {
            None
        };
        let mut subsumed = false;
        for item in &state.active {
            if !matcher.charge(ctx.wparent, 1) {
                matcher.ancestors.borrow_mut().truncate(ctx.head_guard);
                return None;
            }
            if item.pattern == ctx.wpattern
                && item.parent == ctx.wparent
                && item.step == ctx.wstep + 1
                && item.continuation == Continuation::Search
                && item.body.is_none()
                && item.owns == owns
                && item.found.next <= head.next
                && !item
                    .choices
                    .iter()
                    .any(|c| c.skipped && c.at_suffix(ctx.wparent, ctx.wstep + 1))
                && (!owns
                    || src_captures.is_some_and(|caps| {
                        matcher.same_captures(ctx.wparent, &item.found.captures, caps)
                    }))
            {
                subsumed = true;
                break;
            }
        }
        if subsumed {
            if (ctx.field_commit || transfer)
                && let Some(index) = find_waiter(&state.active, ctx.wglobal)
            {
                matcher.remove(ctx.wparent, &mut state.active, index)?;
            }
            return Some(JoinedStatus::Skip);
        }
    }
    if matcher.capture_mode {
        settle_pending(matcher, &mut state.active, &mut state.ready, pause.pos)?;
    }
    let Some((_, src_found)) = find_waiter(&state.active, ctx.wglobal)
        .and_then(|i| matcher.copy(ctx.wparent, &state.active[i].found).map(|p| (i, p)))
    else {
        return Some(JoinedStatus::Skip);
    };
    let src_first = src_found.first;
    let src_finish = src_found.finish;
    let mut joined = src_found.captures;
    if (ctx.field_commit || transfer)
        && let Some(index) = find_waiter(&state.active, ctx.wglobal)
    {
        // No competing result needs the source list.
        matcher.remove(ctx.wparent, &mut state.active, index)?;
    }
    if ctx.sole
        && let Some(index) = find_waiter(&state.active, ctx.wglobal)
    {
        // At this event the old prefix can fund a competing list,
        // but it cannot displace its advancing successor.
        state.active[index].continuation = Continuation::Spent;
    }
    for &c in &head.captures {
        if !matcher.charge(ctx.wparent, 1) {
            matcher.ancestors.borrow_mut().truncate(ctx.head_guard);
            return None;
        }
        joined.push(c);
    }
    let borrowed_from = find_borrowed_source(matcher, state, ctx, owns, done);
    Some(JoinedStatus::Ready(JoinedHeadSource {
        captures: joined,
        src_first,
        src_finish,
        owns,
        transfer,
        borrowed_from,
    }))
}

fn find_borrowed_source(
    matcher: &Matcher<'_, '_, '_>,
    state: &PoolState<'_>,
    ctx: &HeadStepCtx<'_, '_>,
    owns: bool,
    done: bool,
) -> Option<usize> {
    if ctx.wowns || !owns || !done {
        return None;
    }
    ctx.choices.iter().rev().find_map(|choice| {
        if !choice.skipped || !choice.at_suffix(ctx.wparent, ctx.wstep) {
            return None;
        }
        let source = find_waiter(&state.active, choice.owner)?;
        (state.active[source].scan_list == ScanList::Available
            && !matcher.any(ctx.wparent, state.ready.iter(), |pending| {
                pending.borrowed_from == Some(choice.owner)
            }))
        .then_some(choice.owner)
    })
}

fn reserve_head_lists(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &mut EventPause,
    ctx: &HeadStepCtx<'_, '_>,
    done: bool,
) -> Option<HeadReserve> {
    if occupied(
        matcher,
        &state.active,
        pending_lists(matcher, &state.active, &state.ready),
    ) >= ctx.limit
        && matcher.capture_mode
        && done
        && ctx.sequence.steps.len() == 1
        && state
            .ready
            .iter()
            .any(|pending| pending.pattern == ctx.wpattern && pending.origin == ctx.wparent)
    {
        // The retained completion takes the captured prefix. The
        // scan cannot resume or charge a later leaf for its list.
        if let Some(index) = find_waiter(&state.active, ctx.wglobal) {
            matcher.remove(ctx.wparent, &mut state.active, index)?;
        }
        return Some(HeadReserve::DropRestoreProgress);
    }
    // A nonterminal first capture forks an empty waiting
    // source and a captured continuation. A terminal first
    // capture needs only its completed list.
    let source = find_waiter(&state.active, ctx.wglobal);
    let reserve_scan = !ctx.wowns
        && !ctx.sole
        && !done
        && source.is_some_and(|index| state.active[index].scan_list == ScanList::Absent);
    for allocation in 0..=usize::from(reserve_scan) {
        let ready_lists = pending_lists(matcher, &state.active, &state.ready);
        if !reserve_list(matcher, &mut state.active, ready_lists, ctx.wparent)? {
            if reserve_scan && allocation == 1 {
                // No captured continuation was admitted, so
                // the first-capture fork never acquired a
                // waiting source list either.
                if let Some(index) = find_waiter(&state.active, ctx.wglobal) {
                    state.active[index].scan_list = ScanList::Absent;
                }
            } else if matcher.capture_mode
                && !state.ready.is_empty()
                && find_waiter(&state.active, ctx.wglobal)
                    .is_some_and(|index| state.active[index].scan_list != ScanList::Absent)
            {
                pause.blocked_scans.push(ctx.wglobal);
            }
            return Some(HeadReserve::DropKeepProgress);
        }
        if reserve_scan
            && allocation == 0
            && let Some(index) = find_waiter(&state.active, ctx.wglobal)
        {
            state.active[index].scan_list = ScanList::Available;
        }
    }
    // An epsilon instruction can lose its private copy while
    // its original nullable owner still holds the same prefix.
    // Only that live owner can preserve this first suffix step.
    if matcher.capture_mode
        && pause.previous_ready > 0
        && done
        && !ctx.sole
        && find_waiter(&state.active, ctx.wglobal).is_none()
        && !matcher.any(ctx.wparent, ctx.choices, |choice| {
            choice.skipped
                && choice.at_suffix(ctx.wparent, ctx.wstep)
                && find_waiter(&state.active, choice.owner).is_some()
        })
    {
        return Some(HeadReserve::DropKeepProgress);
    }
    Some(HeadReserve::Proceed)
}

fn commit_or_push_head<'q>(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'q>,
    pause: &EventPause,
    ctx: &HeadStepCtx<'_, 'q>,
    head: &Found,
    joined: JoinedHead,
) -> Option<()> {
    if ctx.looping {
        // Reading another unit forks a prefix snapshot before the
        // old loop can be released. A stolen source cannot extend
        // from the copy prepared before that eviction.
        let Some(index) = find_waiter(&state.active, ctx.wglobal) else {
            return Some(());
        };
        matcher.remove(ctx.wparent, &mut state.active, index)?;
    }
    let found = Found {
        captures: joined.captures,
        first: if ctx.wstep == 0 && !ctx.looping {
            head.first
        } else {
            joined.src_first
        },
        next: head.next,
        finish: joined.src_finish.max(head.finish),
        provisional: head.provisional,
    };
    if joined.done {
        deliver_or_queue_ready(
            matcher,
            state,
            pause,
            ctx,
            joined.borrowed_from,
            joined.owns,
            found,
        )
    } else {
        push_continuing_waiter(matcher, state, ctx, joined.owns, found)
    }
}

fn deliver_or_queue_ready(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &EventPause,
    ctx: &HeadStepCtx<'_, '_>,
    borrowed_from: Option<usize>,
    owns: bool,
    found: Found,
) -> Option<()> {
    if let Some(owner) = borrowed_from
        && let Some(index) = find_waiter(&state.active, owner)
    {
        state.active[index].scan_list = ScanList::Lent;
    }
    // Captures that extend past this event still pin their
    // list through the traversal pause, even for matches().
    let pending_span = found
        .captures
        .iter()
        .any(|&(node, _)| matcher.nodes[node].exit > matcher.nodes[pause.pos].exit);
    let delivered_prefix = !pending_span
        && found
            .captures
            .iter()
            .all(|&(node, _)| node < pause.pos);
    // A terminal first capture still owns its newly acquired
    // list until this event's completions can be delivered.
    if matcher.capture_mode || pending_span || (!ctx.wowns && owns) {
        state.ready.push(Pending {
            pattern: ctx.wpattern,
            origin: ctx.wparent,
            found,
            borrowed_from,
            lineage: None,
            exposed: false,
            delivered: 0,
            before_pressure: 0,
        });
        if matcher.capture_mode
            && delivered_prefix
            && !drain_guaranteed(matcher, &state.active, &mut state.ready, &mut state.log)
        {
            return None;
        }
    } else {
        state.log.push(PoolResult {
            pattern: ctx.wpattern,
            origin: ctx.wparent,
            found,
            held_from: None,
        });
    }
    Some(())
}

fn push_continuing_waiter<'q>(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'q>,
    ctx: &HeadStepCtx<'_, 'q>,
    owns: bool,
    found: Found,
) -> Option<()> {
    let gnew = matcher.alloc();
    if !matcher.charge(ctx.wparent, ctx.choices.len()) {
        return None;
    }
    let mut choices = ctx.choices.to_vec();
    if ctx.sequence.steps[ctx.wstep].quant == CaptureQuantifier::ZeroOrOne {
        choices.push(NullableChoice {
            owner: ctx.wglobal,
            parent: ctx.wparent,
            step: ctx.wstep,
            skipped: false,
        });
    }
    state.active.push(Waiter {
        pattern: ctx.wpattern,
        parent: ctx.wparent,
        seq: ctx.sequence,
        step: if ctx.repeating {
            ctx.wstep
        } else {
            ctx.wstep + 1
        },
        continuation: if ctx.repeating {
            Continuation::Repeat
        } else {
            Continuation::Search
        },
        found,
        owns,
        scan_list: ScanList::Absent,
        global: gnew,
        choices,
        body: None,
    });
    if ctx.repeating {
        fork_repeat_exit(
            matcher,
            &mut state.active,
            &state.ready,
            gnew,
            ctx.siblings,
        )?;
    }
    Some(())
}

fn fork_optional_suffix(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &EventPause,
    order: &mut std::collections::VecDeque<usize>,
    wglobal: usize,
) {
    if let Some(skipped) = fork_optional(
        matcher,
        &mut state.active,
        &state.ready,
        wglobal,
        pause.pos,
        SkipSite::SuffixEntry,
    ) {
        let global = skipped.global;
        if skipped.step < skipped.seq.steps.len() {
            state.active.push(skipped);
            order.push_front(global);
        }
    }
}

fn is_disposable_waiter(
    w: &Waiter<'_>,
    linear: &std::collections::BTreeSet<(usize, usize)>,
    query: &Query,
    pos: usize,
) -> bool {
    // Same-entry pressure cannot retire an advancing linear continuation.
    w.continuation == Continuation::Spent
        || !linear.contains(&(w.pattern, w.parent))
        || w.found
            .captures
            .first()
            .is_none_or(|&(node, _)| node != pos)
            && !(w.found.finish == pos * 2 && w.definite(query))
}

fn admit_leaves_at_pos(
    matcher: &Matcher<'_, '_, '_>,
    leaves: &[FixedRoot<'_>],
    state: &mut PoolState<'_>,
    pos: usize,
) -> Option<()> {
    let disposable = |w: &Waiter<'_>| is_disposable_waiter(w, &state.linear, matcher.query, pos);
    // Leaf admission follows child advancement at the same event.
    for root in leaves {
        if !root.matches(matcher, pos) {
            continue;
        }
        if !root.step.captures.is_empty() {
            let lists = pending_lists(matcher, &state.active, &state.ready);
            if !reserve_list_for(
                matcher,
                &mut state.active,
                lists,
                pos,
                None,
                false,
                disposable,
            )? {
                continue;
            }
        }
        state.ready.push(Pending {
            pattern: root.pattern,
            origin: pos,
            found: Found {
                captures: root.captures(pos),
                first: pos,
                next: 0,
                finish: pos * 2,
                provisional: false,
            },
            borrowed_from: None,
            lineage: None,
            exposed: false,
            delivered: 0,
            before_pressure: 0,
        });
    }
    Some(())
}

fn settle_post_commit(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pause: &EventPause,
    limit: usize,
) -> Option<()> {
    if !matcher.capture_mode {
        let mut index = 0;
        while index < state.ready.len() {
            if !matcher.charge(state.ready[index].origin, 1) {
                return None;
            }
            if state.ready[index].lineage.is_some() {
                index += 1;
                continue;
            }
            let pending = matcher.remove(state.ready[index].origin, &mut state.ready, index)?;
            state.log.push(pending.release(matcher));
        }
    } else if pause.progressed
        && pause.previous_ready > 0
        && state.ready.len() == pause.previous_ready
    {
        let occupied_now = occupied(
            matcher,
            &state.active,
            pending_lists(matcher, &state.active, &state.ready),
        );
        if occupied_now >= limit {
            let linear = &state.linear;
            let retired = matcher.retire_blocker(
                pause.pos,
                &mut state.active,
                |w| {
                    (w.owns && is_disposable_waiter(w, linear, matcher.query, pause.pos))
                        .then_some((
                            false,
                            w.pattern,
                            w.step + usize::from(w.continuation == Continuation::Repeat),
                            w.global,
                        ))
                },
                |c| (true, c.pattern, c.step, c.global),
            )?;
            if retired && pause.fixed_progressed {
                matcher.note_pressure();
            }
        }
    }
    Some(())
}

fn settle_capture_pause_and_trace(
    matcher: &Matcher<'_, '_, '_>,
    state: &mut PoolState<'_>,
    pos: usize,
    capture_trace: &mut Option<&mut CaptureTrace>,
) -> Option<()> {
    if matcher.capture_mode && !state.ready.is_empty() {
        let pause = matcher.any(pos, &state.ready, |pending| pending.found.finish == pos * 2)
            || matcher.any(pos, &state.active, |waiter| {
                waiter.owns && waiter.found.finish == pos * 2 && waiter.definite(matcher.query)
            });
        if pause {
            capture_pause(
                matcher,
                &mut state.active,
                &mut state.ready,
                &mut state.log,
                pos,
            )?;
            state
                .active
                .retain(|waiter| waiter.continuation != Continuation::Exhausted);
        }
    }
    if matcher.capture_mode
        && let Some(trace) = capture_trace.as_deref_mut()
    {
        let ends = &mut trace.live_ends;
        for waiter in state.active.iter().filter(|waiter| waiter.owns) {
            if !matcher.charge(pos, ends.len().checked_ilog2().unwrap_or(0) as usize + 1) {
                return None;
            }
            let origin = waiter
                .body
                .as_ref()
                .map_or(waiter.parent, |body| body.origin);
            ends.insert((waiter.pattern, origin), (pos + 1) * 2);
        }
    }
    Some(())
}
