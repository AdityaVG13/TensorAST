//! Shared finite live-list scheduler for fixed node steps.
//!
//! Tree-event-ordered resumable pool shared across simultaneous patterns and
//! nested fixed assignments. Reuses selector/field/negated checks via
//! `Matcher::one`, shared controls, and the established Completed/captures
//! ordering. `OneOrMore` node units keep live loop and completion owners.
//! Terminal candidates commit at unit exit. `ZeroOrMore`, multi-step groups
//! and alternation paths use the general matcher.
//!
//! Bounds (explicit limitation): fixed means every step has quantifier One
//! or `ZeroOrOne`, or a `OneOrMore` whose unit is fixed without
//! further repetition, no Alternation, groups only as single-child wrappers
//! without their own captures/fields/anchors, and top anchors/fields absent.
//! Predicate acceptance is separate from list admission. Anything outside these
//! fixed structures uses the general matcher. Leaf completions
//! admit after array advancements at the same position; container root
//! waiters admit before advancements so inner confirmations observe outer
//! pressure. Victims are real captured claims ordered by first captured node,
//! pattern, descending progress and age. Empty fork sources cannot be stolen.

use super::super::text;
use super::super::types::{Query, QueryCapture, QueryCursor, QueryMatch, QueryText, charge, order};
use super::completion;
use super::model::{Completed, Matcher, Region};
use crate::control::Control;

mod admit;
mod lists;
mod live;
mod model;
mod step;
mod terminal;

pub(super) use model::{CaptureTrace, LiveEnds, selected};
use model::{FixedRoot, PoolResult};
use step::{PoolState, run_event_pause};

pub(super) fn run_fixed_shared<'t, 'l>(
    cursor: &mut QueryCursor,
    query: &Query,
    region: Region<'_, 't, 'l>,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    (capture_mode, control): (bool, Option<&dyn Control>),
    mut capture_trace: Option<&mut CaptureTrace>,
) -> Vec<Completed<'t, 'l>> {
    cursor.exceeded = false;
    let matcher = Matcher::new(
        query,
        control,
        region.nodes,
        region.children,
        cursor.budget(),
        capture_mode,
    );
    if matcher.nodes.is_empty() {
        return Vec::new();
    }
    let limit = matcher.lists();
    let (leaves, containers): (Vec<_>, Vec<_>) = query
        .patterns
        .iter()
        .enumerate()
        .filter_map(|(index, row)| FixedRoot::from_pattern(index, row))
        .partition(|root| root.seq.steps.is_empty());
    let mut state = PoolState {
        active: Vec::new(),
        ready: Vec::new(),
        log: Vec::new(),
        capture_pauses: terminal::CapturePauses::default(),
        linear: std::collections::BTreeSet::new(),
    };
    let n = matcher.nodes.len();
    for pos in 0..n {
        if run_event_pause(
            &matcher,
            &mut state,
            (&leaves, &containers),
            pos,
            limit,
            &mut capture_trace,
        )
        .is_none()
        {
            return Vec::new();
        }
    }
    if terminal::commit(
        &matcher,
        &mut state.active,
        &mut state.ready,
        &mut state.log,
        n * 2,
    )
    .is_none()
    {
        return Vec::new();
    }
    if capture_mode {
        for pending in state.ready {
            state.log.push(pending.release(&matcher));
        }
    }
    finalize_pool_results(
        cursor,
        &matcher,
        state.log,
        (source, text),
        capture_trace,
        region.root.start_byte(),
    )
}

fn finalize_pool_results<'t, 'l>(
    cursor: &mut QueryCursor,
    matcher: &Matcher<'_, 't, 'l>,
    log: Vec<PoolResult>,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    capture_trace: Option<&mut CaptureTrace>,
    region_start_byte: u32,
) -> Vec<Completed<'t, 'l>> {
    let query = matcher.query;
    let control = matcher.control;
    let capture_mode = matcher.capture_mode;
    let mut grouped: std::collections::BTreeMap<_, Vec<_>> = std::collections::BTreeMap::new();
    for row in log {
        grouped
            .entry((row.origin, row.pattern))
            .or_default()
            .push((row.found, row.held_from));
    }
    let mut completed: Vec<Completed> = Vec::new();
    for ((origin, pi), list) in grouped {
        let mut seen = completion::CaptureLists::default();
        let mut rows = list.into_iter();
        while let Some((matched, held_from)) = rows.next() {
            let byte = matcher.nodes[origin].node.start_byte();
            let mut caps = matched.captures;
            match seen.first(matcher, origin, &mut caps, rows.len() != 0) {
                Some(true) => (),
                Some(false)
                    if capture_mode
                        && !caps.is_empty()
                        && caps.iter().all(|&(node, _)| node == origin) => {}
                Some(false) => continue,
                None => return Vec::new(),
            }
            if !matcher.admits_origin(cursor, origin) {
                continue;
            }
            let captures: Vec<_> = caps
                .iter()
                .take_while(|_| charge(control, byte, 1))
                .map(|&(index, capture)| QueryCapture {
                    node: matcher.nodes[index].node,
                    index: capture,
                })
                .collect();
            let accepted = capture_mode
                || text::satisfies(
                    &query.patterns[pi],
                    &captures,
                    source,
                    cursor.text_mode,
                    text,
                    control,
                );
            let captures = captures
                .into_iter()
                .take_while(|_| charge(control, byte, 1))
                .filter(|c| capture_mode || !query.disabled_captures[c.index as usize])
                .collect();
            completed.push(Completed {
                matched: QueryMatch {
                    id: 0,
                    pattern_index: pi,
                    captures,
                    root: matcher.nodes[origin].node,
                },
                origin,
                finish: matched.finish,
                serial: completed.len(),
                provisional: matched.provisional,
                accepted,
                held_from,
            });
        }
    }
    let first_pressure = matcher.first_pressure.get();
    if let Some(trace) = capture_trace {
        trace.first_pressure = first_pressure;
    } else {
        cursor.exceeded |= first_pressure.is_some();
    }
    if !order(
        &mut completed,
        |m| (m.finish, m.origin, m.matched.pattern_index, m.serial),
        control,
        region_start_byte,
    ) {
        return Vec::new();
    }
    for (id, matched) in completed.iter_mut().enumerate() {
        matched.matched.id = u32::try_from(id).unwrap_or(u32::MAX);
    }
    completed
}
