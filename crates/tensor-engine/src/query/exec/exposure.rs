//! Capture exposure: when each capture of the unlimited capture stream
//! becomes emittable. Derived only from black-box `ta-query-observer` probes.
//!
//! Rule. Traversal time is node entry (2·preorder) and exit. A match's capture
//! is *released* when the match finishes, or earlier when the match becomes
//! *definite*: on entering a node after which the grammar guarantees the rest
//! of the pattern (`structure::Plan::definite`: ordered unanchored steps, a top
//! alternation per arm, leaf-arm alternations below the root assumed; never
//! with text predicates). A
//! definite match releases each later capture as soon as it is captured. A
//! released capture is *emitted* at the first time no other state *holds* a
//! capture whose (start byte, pattern index) is <= its own; the stream is the
//! emitted captures ordered by (start byte, emission time, previous key).
//! A capture a definite match emitted before it finished and before a later
//! match of the same pattern and root forked off is shared: it streams once.
//! Every wait ends on entering the parent's last child (no later sibling).
//! Holders:
//! - every unreleased capture of a match, from its node's entry;
//! - a root state that never completes (`Symbol` root step), holding its root
//!   capture and the captures its leading child steps took: a waiting step
//!   until it meets a child after which the grammar cannot place it (or the
//!   last child), a fork that entered an accepted child and failed inside it
//!   until that child's exit;
//! - the waiting copy a completed match's state leaves when an unanchored
//!   step (at any level below a `Symbol` root) matches node `c` no later than
//!   the match's release: it holds the captures taken before `c` from `c`'s
//!   entry until the first later sibling after which the step cannot match
//!   (or the parent's exit). Julia `Vector{Dict{String,Int}}` with
//!   `(parametrized_type_expression [(identifier) @type ...] (curly_expression
//!   (_) @type))` holds the outer match behind the inner identifier. Only a match released while
//!   unfinished (definite) outranks holders of its own pattern and root; a
//!   finished match waits for its own copy (rust tags `self.as_slice().get(k)`
//!   streams the inner call first).
//!
//! Probes (rust `fn f(){ a.b().c().d(); }`):
//! - `(call_expression arguments: (arguments) @a) @c` streams the outer call
//!   first (definite at entry).
//! - `(call_expression function: (field_expression field: (field_identifier)
//!   @name)) @c` streams inner first (a field may be an `integer_literal`).
//! - Kotlin `fun f() { a.b().c().d().e() }`: `(call_expression .
//!   (navigation_expression (identifier) @name)) @c` streams every call before
//!   the names; unanchored, only the outermost call is early (its waiting copy
//!   lives until `value_arguments` and holds the inner calls back).
//! - Rust `fn f(){ g(a.b); }` + `(field_expression (identifier) @x)
//!   (field_expression) @y` streams y before x; a dead `(call_expression
//!   function: (identifier) arguments: (arguments (integer_literal))) @d` holds
//!   them in pattern order, a dead `function: (integer_literal)` one does not
//!   (it dies at the function child).
//! - Equal keys hold: `(call_expression function: (field_expression field:
//!   (field_identifier) @n)) @d (field_expression) @f` streams d, f, n; with
//!   the patterns swapped f, d, n.
//!
//! Unmodelled: captures taken inside a nested step that later fails, and
//! same-time ties between a finished match and an equal-key unfinished fork
//! (go structure `type_case` limit/anchor).
use super::super::types::{
    CaptureQuantifier, ChildStep, Expr, NodeRef, Pattern, Plan, Query, QueryCapture, Sequence,
    Step, charge, order,
};
use super::model::{Completed, Matcher, Region, effective_top};
use super::pool;
use crate::control::Control;
use crate::language::{FieldId, SymbolId};
use std::collections::{BTreeMap, BTreeSet};

struct Holder {
    key: (u32, usize),
    from: usize,
    to: usize,
    owner: (usize, usize),
}

struct ExposureCtx<'a, 'm, 't, 'l> {
    matcher: &'a Matcher<'m, 't, 'l>,
    entry_of: &'a BTreeMap<u32, usize>,
    depth: &'a [usize],
    byte: u32,
}

impl ExposureCtx<'_, '_, '_, '_> {
    fn query(&self) -> &Query {
        self.matcher.query
    }

    fn control(&self) -> Option<&dyn Control> {
        self.matcher.control
    }

    fn canon(&self, index: usize) -> SymbolId {
        let kind = self.matcher.nodes[index].node.kind_id();
        self.query()
            .canon
            .get(usize::from(kind))
            .copied()
            .unwrap_or(kind)
    }

    fn item(&self, index: usize) -> (SymbolId, FieldId) {
        (self.canon(index), self.matcher.nodes[index].node.field_id())
    }

    fn transparent(&self, index: usize) -> bool {
        let node = self.matcher.nodes[index].node;
        node.is_extra() || node.is_error()
    }

    fn inside(&self, origin: usize, index: usize) -> bool {
        index >= origin && 2 * index < self.matcher.nodes[origin].exit
    }

    // First sibling after `after` (exclusive) at which a waiting step dies.
    // The parent's last child ends every wait: no later sibling can be taken
    // (ocaml `let x = a * b + c` with a dead `(value_definition
    // (let_and_operator) @n) @v` dies entering the let_binding and does not
    // hold the infix captures inside it; with `... and y = 2` it does).
    fn step_death(
        &self,
        step: &ChildStep,
        parent: usize,
        after: Option<usize>,
    ) -> usize {
        let children = self.matcher.children(parent);
        let start = after.map_or(0, |position| position + 1);
        let final_child = children.last().copied();
        for &child in children.get(start..).unwrap_or(&[]) {
            if self.transparent(child) {
                continue;
            }
            let last = Some(child) == final_child;
            if step.accepts(self.item(child)) {
                // Its advancing fork is modelled by the caller.
                if last {
                    return 2 * child;
                }
                continue;
            }
            if last
                || (step.anchor && self.matcher.nodes[child].node.is_named())
                || !step.live_after(self.item(child))
            {
                return 2 * child;
            }
        }
        self.matcher.nodes[parent].exit
    }
}

fn insert(merged: &mut BTreeMap<usize, usize>, mut from: usize, mut to: usize) {
    if from >= to {
        return;
    }
    if let Some((&f, &t)) = merged.range(..=from).next_back()
        && t >= from
    {
        if t >= to {
            return;
        }
        merged.remove(&f);
        from = f;
        to = to.max(t);
    }
    while let Some((&f, &t)) = merged.range(from..).next() {
        if f > to {
            break;
        }
        merged.remove(&f);
        to = to.max(t);
    }
    merged.insert(from, to);
}

pub(super) struct Exposures<'t, 'l> {
    pub(super) times: Vec<Vec<usize>>,
    pub(super) dead: Vec<Dead<'t, 'l>>,
    pub(super) entries: BTreeMap<u32, usize>,
}

/// Per-capture delivery times, dead releases, and the entries that supply their snapshots.
pub(super) fn times<'t, 'l>(
    query: &Query,
    region: Region<'_, 't, 'l>,
    matches: &[Completed<'t, 'l>],
    control: Option<&dyn Control>,
    live_ends: Option<&pool::LiveEnds>,
) -> Option<Exposures<'t, 'l>> {
    let byte = region.root.start_byte();
    let engine = Matcher::new(query, control, region.nodes, region.children, None, true);
    if engine.nodes.is_empty() {
        return None;
    }
    let (entry_of, depth) = build_entry_index(&engine, control, byte)?;
    let cx = ExposureCtx {
        matcher: &engine,
        entry_of: &entry_of,
        depth: &depth,
        byte,
    };
    let mut holders = Vec::new();
    let mut stepped = vec![usize::MAX; matches.len()];
    let mut dead = Vec::new();
    definite_states(&engine, matches, &entry_of, &mut stepped, &mut dead)?;
    let (release, completed) = collect_match_holders(&cx, matches, &stepped, &mut holders)?;
    collect_dead_root_holders(&cx, &completed, live_ends, &mut holders)?;
    let mut out = resolve_emission_times(&cx, matches, &release, &mut holders)?;
    drop_shared_fork_captures(&cx, matches, &mut out)?;
    Some(Exposures {
        times: out,
        dead,
        entries: entry_of,
    })
}

fn build_entry_index(
    matcher: &Matcher<'_, '_, '_>,
    control: Option<&dyn Control>,
    byte: u32,
) -> Option<(BTreeMap<u32, usize>, Vec<usize>)> {
    let mut entry_of = BTreeMap::new();
    let mut depth = vec![0usize; matcher.nodes.len()];
    for (index, entry) in matcher.nodes.iter().enumerate() {
        if !charge(control, byte, 1) {
            return None;
        }
        entry_of.insert(entry.node.index(), index);
        if let Some(parent) = entry.parent {
            depth[index] = depth[parent] + 1;
        }
    }
    Some((entry_of, depth))
}

type MatchHolders = (Vec<usize>, BTreeSet<(usize, usize)>);

fn collect_match_holders(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    matches: &[Completed<'_, '_>],
    stepped: &[usize],
    holders: &mut Vec<Holder>,
) -> Option<MatchHolders> {
    let query = cx.query();
    let mut release = Vec::with_capacity(matches.len());
    let mut completed = BTreeSet::new();
    for (serial, matched) in matches.iter().enumerate() {
        if !charge(cx.control(), cx.byte, matched.matched.captures.len() + 1) {
            return None;
        }
        let pattern_index = matched.matched.pattern_index;
        let plan = &query.patterns[pattern_index].exposure;
        let origin = matched.origin;
        let finish = matched.finish;
        let owner = (pattern_index, origin);
        completed.insert(owner);
        let definite = definite_release_time(cx, matched, plan, stepped[serial]);
        release.push(definite);
        for capture in &matched.matched.captures {
            if query.disabled_captures[capture.index as usize] {
                continue;
            }
            let Some(&index) = cx.entry_of.get(&capture.node.index()) else {
                continue;
            };
            let from = 2 * index;
            let to = if definite < finish {
                definite.max(from)
            } else {
                finish
            };
            if from < to {
                holders.push(Holder {
                    key: (capture.node.start_byte(), pattern_index),
                    from,
                    to,
                    owner,
                });
            }
        }
        if plan.top == Some(cx.canon(origin)) {
            collect_waiting_copy_holders(cx, matched, plan, definite, holders)?;
        }
    }
    Some((release, completed))
}

fn definite_release_time(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    matched: &Completed<'_, '_>,
    plan: &Plan,
    stepped_time: usize,
) -> usize {
    let origin = matched.origin;
    let finish = matched.finish;
    let mut last = origin;
    for capture in &matched.matched.captures {
        if let Some(&index) = cx.entry_of.get(&capture.node.index())
            && cx.inside(origin, index)
            && index > last
        {
            last = index;
        }
    }
    if finish.is_multiple_of(2) && cx.inside(origin, finish / 2) && finish / 2 > last {
        last = finish / 2;
    }
    let mut path = Vec::new();
    let mut at = last;
    while at != origin {
        path.push(at);
        match cx.matcher.nodes[at].parent {
            Some(parent) => at = parent,
            None => break,
        }
    }
    path.reverse();
    let mut definite = finish.min(stepped_time);
    for (level, kinds) in plan.definite.iter().enumerate() {
        let node = if level == 0 {
            origin
        } else if let Some(&node) = path.get(level - 1) {
            node
        } else {
            break;
        };
        if kinds.binary_search(&cx.canon(node)).is_ok() {
            definite = definite.min(2 * node);
            break;
        }
    }
    definite
}

fn collect_waiting_copy_holders(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    matched: &Completed<'_, '_>,
    plan: &Plan,
    definite: usize,
    holders: &mut Vec<Holder>,
) -> Option<()> {
    // Waiting copies: every matched node on a path to a capture or the
    // finish node, taken by an unanchored step, forks one holding the
    // captures taken before it.
    let origin = matched.origin;
    let finish = matched.finish;
    let pattern_index = matched.matched.pattern_index;
    let mut forks = BTreeSet::new();
    let targets = matched
        .matched
        .captures
        .iter()
        .filter_map(|capture| cx.entry_of.get(&capture.node.index()).copied())
        .chain(finish.is_multiple_of(2).then_some(finish / 2));
    for target in targets {
        if !cx.inside(origin, target) {
            continue;
        }
        let mut at = target;
        while at != origin && forks.insert(at) {
            match cx.matcher.nodes[at].parent {
                Some(parent) => at = parent,
                None => break,
            }
        }
    }
    for &child in &forks {
        if 2 * child > definite {
            break;
        }
        if !charge(cx.control(), cx.byte, cx.depth[child] - cx.depth[origin]) {
            return None;
        }
        let Some(step) = find_waiting_child_step(cx, plan, origin, child) else {
            continue;
        };
        let held = matched
            .matched
            .captures
            .iter()
            .filter(|capture| !cx.query().disabled_captures[capture.index as usize])
            .filter(|capture| {
                cx.entry_of
                    .get(&capture.node.index())
                    .is_some_and(|&index| index < child)
            })
            .map(|capture| capture.node.start_byte())
            .min();
        let (Some(start), Some(parent)) = (held, cx.matcher.nodes[child].parent) else {
            continue;
        };
        // A copy left behind at the parent's last child dies there, and so
        // does a field step's copy when no later sibling can carry the
        // field: dart `a.b(1).c(2).d(3)` with `(call_expression function:
        // (member_expression property: (identifier) @n)) @c` streams the
        // calls outermost first, as the anchored `(call_expression .
        // (member_expression ...))` does; without the field, innermost
        // first after the outermost.
        let to = if cx.matcher.children(parent).last() == Some(&child)
            || (step.field && !step.live_after(cx.item(child)))
        {
            2 * child
        } else {
            cx.step_death(step, parent, Some(cx.matcher.nodes[child].position))
        };
        if 2 * child < to {
            holders.push(Holder {
                key: (start, pattern_index),
                from: 2 * child,
                to,
                owner: (pattern_index, origin),
            });
        }
    }
    Some(())
}

fn find_waiting_child_step<'a>(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    plan: &'a Plan,
    origin: usize,
    child: usize,
) -> Option<&'a ChildStep> {
    let mut chain = Vec::new();
    let mut at = child;
    while at != origin {
        chain.push(at);
        at = cx.matcher.nodes[at].parent.unwrap_or(origin);
    }
    let mut steps: &[ChildStep] = &plan.steps;
    let mut found = None;
    while let Some(node) = chain.pop() {
        let step = steps.iter().find(|step| step.accepts(cx.item(node)))?;
        if chain.is_empty() {
            found = Some(step);
        } else {
            steps = step.arm(cx.canon(node))?;
        }
    }
    found.filter(|step| step.waits)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct RootProbeState {
    step: usize,
    position: usize,
    held: Option<(u32, usize)>,
    last: Option<usize>,
}

fn collect_dead_root_holders(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    completed: &BTreeSet<(usize, usize)>,
    live_ends: Option<&pool::LiveEnds>,
    holders: &mut Vec<Holder>,
) -> Option<()> {
    // Dead root states: a root state that never completes holds its root
    // capture and the captures its leading child steps took until every fork
    // dies: a waiting step by `step_death`, a fork that entered an accepted child
    // and failed inside it by that child's exit.
    let mut rooted: BTreeMap<SymbolId, Vec<usize>> = BTreeMap::new();
    for (index, pattern) in cx.query().patterns.iter().enumerate() {
        if let (Some(kind), false, false) = (
            pattern.exposure.top,
            pattern.disabled,
            pattern.exposure.steps.is_empty(),
        ) {
            rooted.entry(kind).or_default().push(index);
        }
    }
    for origin in 0..cx.matcher.nodes.len() {
        if !charge(cx.control(), cx.byte, 1) {
            return None;
        }
        let Some(patterns) = rooted.get(&cx.canon(origin)) else {
            continue;
        };
        for &pattern_index in patterns {
            if completed.contains(&(pattern_index, origin)) {
                continue;
            }
            simulate_dead_root(cx, pattern_index, origin, live_ends, holders)?;
        }
    }
    Some(())
}

fn simulate_dead_root(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    pattern_index: usize,
    origin: usize,
    live_ends: Option<&pool::LiveEnds>,
    holders: &mut Vec<Holder>,
) -> Option<()> {
    let query = cx.query();
    let nodes = cx.matcher.nodes;
    let pattern = &query.patterns[pattern_index];
    let plan = &pattern.exposure;
    let top = effective_top(&pattern.step);
    let Expr::Node(selector, sequence, negated) = &top.expr else {
        return Some(());
    };
    if !negated.is_empty() || !cx.matcher.selector(selector, nodes[origin].node) {
        return Some(());
    }
    let children = cx.matcher.children(origin);
    let steps = &sequence.steps;
    let mut push = |held: (u32, usize), to: usize| {
        // In the finite pool, a hypothetical match cannot keep its
        // prefix after the last real owner was retired.
        let to = live_ends.map_or(to, |ends| {
            to.min(
                ends.get(&(pattern_index, origin))
                    .copied()
                    .unwrap_or(2 * origin),
            )
        });
        if held.1 < to {
            holders.push(Holder {
                key: (held.0, pattern_index),
                from: held.1,
                to,
                owner: (pattern_index, origin),
            });
        }
    };
    let mut states = vec![RootProbeState {
        step: 0,
        position: 0,
        held: plan
            .root
            .is_some()
            .then(|| (nodes[origin].node.start_byte(), 2 * origin)),
        last: None,
    }];
    let mut seen = BTreeSet::new();
    while let Some(state) = states.pop() {
        if !charge(cx.control(), cx.byte, 1) {
            return None;
        }
        if state.step >= steps.len() || !seen.insert(state) {
            continue;
        }
        let step = &steps[state.step];
        let child_step = plan.steps.get(state.step);
        if matches!(
            step.quant,
            CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
        ) {
            states.push(RootProbeState {
                step: state.step + 1,
                ..state
            });
        }
        if let Some(held) = state.held {
            push(
                held,
                child_step.map_or(nodes[origin].exit, |s| {
                    cx.step_death(s, origin, state.last)
                }),
            );
        }
        step_dead_root_children(
            cx,
            (step, child_step),
            children,
            state,
            &mut states,
            &mut push,
        );
    }
    Some(())
}

fn step_dead_root_children(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    (step, child_step): (&Step, Option<&ChildStep>),
    children: &[usize],
    state: RootProbeState,
    states: &mut Vec<RootProbeState>,
    push: &mut impl FnMut((u32, usize), usize),
) {
    let query = cx.query();
    let nodes = cx.matcher.nodes;
    for at in state.position..children.len() {
        if step.anchor
            && children[state.position..at]
                .iter()
                .any(|&child| nodes[child].node.is_named())
        {
            break;
        }
        let found = cx.matcher.one(step, children, at);
        if found.is_empty() {
            // Entered an accepted child and failed inside it.
            if let (Some(held), Some(child_step)) = (state.held, child_step)
                && child_step.accepts(cx.item(children[at]))
            {
                push(held, nodes[children[at]].exit);
            }
        }
        for found in found {
            let mut next = state.held;
            for &(node, capture) in &found.captures {
                if query.disabled_captures[capture as usize] {
                    continue;
                }
                let taken = (nodes[node].node.start_byte(), 2 * node);
                next = Some(next.map_or(taken, |h: (u32, usize)| h.min(taken)));
            }
            let matched = found.next.saturating_sub(1).max(at);
            states.push(RootProbeState {
                step: state.step + 1,
                position: found.next,
                held: next,
                last: Some(matched),
            });
        }
    }
}

fn resolve_emission_times(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    matches: &[Completed<'_, '_>],
    release: &[usize],
    holders: &mut [Holder],
) -> Option<Vec<Vec<usize>>> {
    if !order(holders, |h| h.key, cx.control(), cx.byte) {
        return None;
    }
    let mut requests = Vec::new();
    let mut out = Vec::with_capacity(matches.len());
    for (serial, matched) in matches.iter().enumerate() {
        let mut row = Vec::with_capacity(matched.matched.captures.len());
        for (index, capture) in matched.matched.captures.iter().enumerate() {
            if !charge(cx.control(), cx.byte, 1) {
                return None;
            }
            let entry = cx.entry_of.get(&capture.node.index()).copied().unwrap_or(0);
            let released = if release[serial] < matched.finish {
                release[serial].max(2 * entry)
            } else {
                matched.finish
            };
            row.push(released);
            requests.push((
                (capture.node.start_byte(), matched.matched.pattern_index),
                serial,
                index,
            ));
        }
        out.push(row);
    }
    if !order(&mut requests, |r| r.0, cx.control(), cx.byte) {
        return None;
    }
    let mut merged = BTreeMap::new();
    let mut next = 0;
    let mut group = 0;
    while group < requests.len() {
        let key = requests[group].0;
        while next < holders.len() && holders[next].key < key {
            insert(&mut merged, holders[next].from, holders[next].to);
            next += 1;
        }
        let mut equal = next;
        while equal < holders.len() && holders[equal].key == key {
            equal += 1;
        }
        while group < requests.len() && requests[group].0 == key {
            let (_, serial, index) = requests[group];
            let owner = (
                matches[serial].matched.pattern_index,
                matches[serial].origin,
            );
            // Only an unfinished definite state outranks its own waiting
            // copy; a finished match waits for the copy like any other.
            let exempt = release[serial] < matches[serial].finish;
            out[serial][index] = advance_request_time(
                cx.control(),
                cx.byte,
                &merged,
                &holders[next..equal],
                (exempt, owner),
                out[serial][index],
            )?;
            group += 1;
        }
    }
    Some(out)
}

fn advance_request_time(
    control: Option<&dyn Control>,
    byte: u32,
    merged: &BTreeMap<usize, usize>,
    equal_holders: &[Holder],
    (exempt, owner): (bool, (usize, usize)),
    mut time: usize,
) -> Option<usize> {
    loop {
        if !charge(control, byte, 1) {
            return None;
        }
        let before = time;
        if let Some((_, &to)) = merged.range(..=time).next_back() {
            time = time.max(to);
        }
        for holder in equal_holders {
            if (!exempt || holder.owner != owner) && holder.from <= time && time < holder.to {
                time = holder.to;
            }
        }
        if time == before {
            return Some(time);
        }
    }
}

fn drop_shared_fork_captures(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    matches: &[Completed<'_, '_>],
    out: &mut [Vec<usize>],
) -> Option<()> {
    // Forks share consumed captures: a capture emitted before a later match of
    // the same pattern and root forked off (at the entry of its first
    // differing capture) streams once, marked `DROPPED` for the later match.
    // Dart `Point.origin()` with `(constructor_signature name: (identifier)
    // @name) @m` streams m once and both names.
    let mut families: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for (serial, matched) in matches.iter().enumerate() {
        if !charge(cx.control(), cx.byte, 1) {
            return None;
        }
        if matched.provisional
            || !cx.query().patterns[matched.matched.pattern_index]
                .predicates
                .is_empty()
        {
            continue;
        }
        let family = families
            .entry((matched.matched.pattern_index, matched.origin))
            .or_default();
        let captures = &matched.matched.captures;
        for &earlier in family.iter() {
            let previous = &matches[earlier].matched.captures;
            let mut shared = 0;
            while shared < captures.len()
                && previous.get(shared).is_some_and(|p| {
                    p.index == captures[shared].index
                        && p.node.index() == captures[shared].node.index()
                })
            {
                if !charge(cx.control(), cx.byte, 1) {
                    return None;
                }
                shared += 1;
            }
            let fork = fork_split_time(
                cx,
                previous.get(shared),
                captures.get(shared),
                matches[earlier].finish,
            )?;
            // Only a capture consumed from the unfinished (definite) state is
            // shared; once finished, the match's list is its own (swift tags
            // stream a class `definition.method` once per method).
            let consumed = fork.min(matches[earlier].finish);
            let earlier_out = out[earlier].clone();
            for (index, &emitted) in earlier_out.iter().enumerate().take(shared) {
                if emitted != DROPPED && emitted < consumed {
                    out[serial][index] = DROPPED;
                }
            }
        }
        family.push(serial);
    }
    Some(())
}

fn fork_split_time(
    cx: &ExposureCtx<'_, '_, '_, '_>,
    prev_capture: Option<&QueryCapture<'_, '_>>,
    curr_capture: Option<&QueryCapture<'_, '_>>,
    earlier_finish: usize,
) -> Option<usize> {
    // The later lineage split off where the earlier one entered the
    // child (of the two differing captures' common ancestor) holding
    // its differing capture: swift tags `(class_declaration
    // (class_body [(function_declaration name: ...) ...])) @m` becomes
    // definite only inside each method, after the split, and streams m
    // once per method.
    let entry = |c: Option<&QueryCapture<'_, '_>>| {
        c.and_then(|c| cx.entry_of.get(&c.node.index()).copied())
    };
    match (entry(prev_capture), entry(curr_capture)) {
        (Some(mut a), Some(b)) => {
            let mut ancestors = BTreeSet::new();
            let mut at = Some(b);
            while let Some(node) = at {
                if !charge(cx.control(), cx.byte, 1) {
                    return None;
                }
                ancestors.insert(node);
                at = cx.matcher.nodes[node].parent;
            }
            let mut split = a;
            while !ancestors.contains(&a) {
                split = a;
                match cx.matcher.nodes[a].parent {
                    Some(parent) => a = parent,
                    None => break,
                }
            }
            Some(2 * split)
        }
        (Some(a), None) => Some(2 * a),
        _ => Some(earlier_finish),
    }
}

/// Captures a state released while sitting on a definite step and then lost
/// on failing a later step; the reference streams them without a match, and
/// the root of such a state need never complete at all.
pub(super) struct Dead<'t, 'l> {
    pub(super) pattern: usize,
    pub(super) root: NodeRef<'t, 'l>,
    /// Each capture with its emission time.
    pub(super) captures: Vec<(QueryCapture<'t, 'l>, usize)>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DefiniteState {
    step: usize,
    position: usize,
    time: usize,
    released: Option<usize>,
    captures: Vec<(usize, u32)>,
}

struct CaptureOutcome {
    captures: Vec<(usize, u32)>,
    released: Option<usize>,
}

/// Step-level definiteness (`Query::is_pattern_guaranteed_at_step`) of a
/// rooted pattern's child steps. A state is released from the moment it sits
/// on a definite step, whether or not it later completes, except while it sits
/// on an anchored step (`release_on`). Json `(pair
/// [(string) @s (number) @n]? (_) @v)` on `{"a":1}` (every child step
/// definite): the `@s` arm is released on entering the key, ahead of the
/// same-byte finished `@v`; the `@n` arm waiting past the key takes the value,
/// sits on the definite `(_)` step and dies at the pair's end, yet `@n`
/// streams. On `{"a":"b"}` the waiting `@s` arm streams `@s` at the value.
/// Only a state whose captures are not already in a completed match of that
/// root streams from `dead`; every origin of the pattern's top kind is
/// simulated, because a state released on a definite step and then lost
/// streams its captures whether or not the pattern ever completes there
/// (swift tags `(protocol_declaration (protocol_body [... (init_declaration
/// "init" @name)])) @definition.method` on a body without a matching member).
fn definite_states<'t, 'l>(
    matcher: &Matcher<'_, 't, 'l>,
    rows: &[Completed<'t, 'l>],
    entry_of: &BTreeMap<u32, usize>,
    stepped: &mut [usize],
    dead: &mut Vec<Dead<'t, 'l>>,
) -> Option<()> {
    let query = matcher.query;
    let control = matcher.control;
    let nodes = &matcher.nodes;
    let byte = nodes[0].node.start_byte();
    let (families, whole) = group_match_families(query, rows, control, byte)?;
    for (pattern_index, pattern) in query.patterns.iter().enumerate() {
        if pattern.disabled || pattern.directive || !pattern.predicates.is_empty() {
            continue;
        }
        let top = effective_top(&pattern.step);
        let Expr::Node(selector, sequence, negated) = &top.expr else {
            continue;
        };
        if !negated.is_empty() || !has_any_definite_step(pattern, &sequence.steps) {
            continue;
        }
        for origin in 0..nodes.len() {
            if !charge(control, byte, 1) {
                return None;
            }
            if !matcher.selector(selector, nodes[origin].node) {
                continue;
            }
            let (completions, died) =
                explore_definite_origin(matcher, pattern, top, sequence, origin)?;
            let serials = families
                .get(&(pattern_index, origin))
                .map_or(&[][..], Vec::as_slice);
            let whole_serials = whole
                .get(&(pattern_index, origin))
                .map_or(&[][..], Vec::as_slice);
            update_stepped_times(
                matcher,
                entry_of,
                rows,
                serials,
                &completions,
                stepped,
            )?;
            push_dead_captures(
                matcher,
                entry_of,
                (pattern_index, origin),
                rows,
                whole_serials,
                died,
                dead,
            )?;
        }
    }
    Some(())
}

type MatchFamilyMap = BTreeMap<(usize, usize), Vec<usize>>;

fn group_match_families(
    query: &Query,
    matches: &[Completed<'_, '_>],
    control: Option<&dyn Control>,
    byte: u32,
) -> Option<(MatchFamilyMap, MatchFamilyMap)> {
    let mut families: MatchFamilyMap = BTreeMap::new();
    let mut whole: MatchFamilyMap = BTreeMap::new();
    for (serial, matched) in matches.iter().enumerate() {
        if !charge(control, byte, 1) {
            return None;
        }
        let pattern = &query.patterns[matched.matched.pattern_index];
        let key = (matched.matched.pattern_index, matched.origin);
        whole.entry(key).or_default().push(serial);
        if !matched.provisional && pattern.predicates.is_empty() && !pattern.directive {
            families.entry(key).or_default().push(serial);
        }
    }
    Some((families, whole))
}

fn is_step_definite(pattern: &Pattern, steps: &[Step], k: usize) -> bool {
    steps.get(k).is_some_and(|step| {
        pattern
            .definite_steps
            .iter()
            .any(|range| range.contains(&step.offset))
    })
}

fn has_any_definite_step(pattern: &Pattern, steps: &[Step]) -> bool {
    (0..steps.len()).any(|k| is_step_definite(pattern, steps, k))
}

/// Release of a state that moves onto step `k`. A state sitting on a step
/// anchored to the previous sibling is not released, even if it was released
/// before; it is released again on a later definite step or when it finishes.
/// Probe: `(p (a) @c . "b")`, where the grammar always places `"b"` right
/// after the first `a`, streams only the first `a`; without the anchor a
/// later `a` streams too, though it never completes.
fn release_on(
    pattern: &Pattern,
    steps: &[Step],
    k: usize,
    released: Option<usize>,
    time: usize,
) -> Option<usize> {
    if steps.get(k).is_some_and(|step| step.anchor) {
        return None;
    }
    released.or_else(|| is_step_definite(pattern, steps, k).then_some(time))
}

fn explore_definite_origin(
    matcher: &Matcher<'_, '_, '_>,
    pattern: &Pattern,
    top: &Step,
    sequence: &Sequence,
    origin: usize,
) -> Option<(Vec<CaptureOutcome>, Vec<CaptureOutcome>)> {
    let query = matcher.query;
    let control = matcher.control;
    let nodes = &matcher.nodes;
    let byte = nodes[0].node.start_byte();
    let steps = &sequence.steps;
    let enter = |k: usize, time: usize, released: Option<usize>| {
        release_on(pattern, steps, k, released, time)
    };
    let children = matcher.children(origin);
    // The pattern's own capture on its root node is taken on entry, so a
    // simulated completion carries it like any child-step capture.
    let root_captures: Vec<(usize, u32)> = top
        .captures
        .iter()
        .filter(|capture| !query.disabled_captures[**capture as usize])
        .map(|&capture| (origin, capture))
        .collect();
    let mut states = vec![DefiniteState {
        step: 0,
        position: 0,
        time: 2 * origin,
        released: enter(0, 2 * origin, None),
        captures: root_captures,
    }];
    let mut seen = BTreeSet::new();
    let mut completions = Vec::new();
    let mut died = Vec::new();
    while let Some(state) = states.pop() {
        if !charge(control, byte, state.captures.len() + 1) {
            return None;
        }
        if !seen.insert(state.clone()) {
            continue;
        }
        let DefiniteState {
            step: k,
            position,
            time,
            released,
            captures,
        } = state;
        if k == steps.len() {
            completions.push(CaptureOutcome { captures, released });
            continue;
        }
        let step = &steps[k];
        let before = states.len();
        if matches!(
            step.quant,
            CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
        ) {
            states.push(DefiniteState {
                step: k + 1,
                position,
                time,
                released: enter(k + 1, time, released),
                captures: captures.clone(),
            });
        }
        advance_definite_children(
            matcher,
            pattern,
            steps,
            children,
            (k, position, released),
            &captures,
            &mut states,
        );
        if states.len() == before {
            died.push(CaptureOutcome { captures, released });
        }
    }
    Some((completions, died))
}

fn advance_definite_children(
    matcher: &Matcher<'_, '_, '_>,
    pattern: &Pattern,
    steps: &[Step],
    children: &[usize],
    (k, position, released): (usize, usize, Option<usize>),
    captures: &[(usize, u32)],
    states: &mut Vec<DefiniteState>,
) {
    let query = matcher.query;
    let nodes = &matcher.nodes;
    let step = &steps[k];
    for at in position..children.len() {
        if step.anchor
            && children[position..at]
                .iter()
                .any(|&child| nodes[child].node.is_named())
        {
            break;
        }
        for found in matcher.one(step, children, at) {
            let mut last = children
                .get(found.next.saturating_sub(1))
                .copied()
                .unwrap_or(children[at])
                .max(children[at]);
            let mut next = captures.to_vec();
            for &(node, capture) in &found.captures {
                if !query.disabled_captures[capture as usize] {
                    last = last.max(node);
                    next.push((node, capture));
                }
            }
            let now = 2 * last;
            let next_released = release_on(pattern, steps, k + 1, released, now);
            states.push(DefiniteState {
                step: k + 1,
                position: found.next,
                time: now,
                released: next_released,
                captures: next,
            });
        }
    }
}

fn update_stepped_times(
    matcher: &Matcher<'_, '_, '_>,
    entry_of: &BTreeMap<u32, usize>,
    rows: &[Completed<'_, '_>],
    serials: &[usize],
    completions: &[CaptureOutcome],
    stepped: &mut [usize],
) -> Option<()> {
    let query = matcher.query;
    let control = matcher.control;
    let byte = matcher.nodes[0].node.start_byte();
    for &serial in serials {
        let mut own: Vec<(usize, u32)> = rows[serial]
            .matched
            .captures
            .iter()
            .filter(|capture| !query.disabled_captures[capture.index as usize])
            .filter_map(|capture| {
                entry_of
                    .get(&capture.node.index())
                    .map(|&index| (index, capture.index))
            })
            .collect();
        own.sort_unstable();
        for outcome in completions {
            if !charge(control, byte, outcome.captures.len() + 1) {
                return None;
            }
            let mut path = outcome.captures.clone();
            path.sort_unstable();
            if let Some(time) = outcome.released
                && path == own
            {
                stepped[serial] = stepped[serial].min(time);
            }
        }
    }
    Some(())
}

fn push_dead_captures<'t, 'l>(
    matcher: &Matcher<'_, 't, 'l>,
    entry_of: &BTreeMap<u32, usize>,
    (pattern_index, origin): (usize, usize),
    rows: &[Completed<'t, 'l>],
    whole_serials: &[usize],
    died: Vec<CaptureOutcome>,
    dead: &mut Vec<Dead<'t, 'l>>,
) -> Option<()> {
    let nodes = &matcher.nodes;
    let control = matcher.control;
    let byte = nodes[0].node.start_byte();
    let mut taken = BTreeSet::new();
    // Captures any match at this root already streamed, provisional ones
    // included: a released state that dies must not repeat them.
    for &serial in whole_serials {
        for capture in &rows[serial].matched.captures {
            if !charge(control, byte, 1) {
                return None;
            }
            if let Some(&index) = entry_of.get(&capture.node.index()) {
                taken.insert((index, capture.index));
            }
        }
    }
    for outcome in died {
        let Some(released) = outcome.released else {
            continue;
        };
        let mut out = Vec::new();
        for (node, capture) in outcome.captures {
            if taken.insert((node, capture)) {
                out.push((
                    QueryCapture {
                        node: nodes[node].node,
                        index: capture,
                    },
                    released.max(2 * node),
                ));
            }
        }
        if !out.is_empty() {
            dead.push(Dead {
                pattern: pattern_index,
                root: nodes[origin].node,
                captures: out,
            });
        }
    }
    Some(())
}

/// Emission time of a capture streamed once by an earlier fork.
pub(super) const DROPPED: usize = usize::MAX;
