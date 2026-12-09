//! General region execution driver for matches and directive emission.

use super::super::text;
use super::super::types::{
    Pattern, Query, QueryCapture, QueryCursor, QueryMatch, QueryText, charge, order,
};
use super::completion::{drop_contained, supertype_root};
use super::model::{Completed, Found, Matcher, Region};
use super::{pool, stream};
use crate::control::Control;

pub(super) fn run<'t, 'l>(
    cursor: &mut QueryCursor,
    query: &Query,
    region: Region<'_, 't, 'l>,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    (capture_mode, control): (bool, Option<&dyn Control>),
    capture_trace: Option<&mut pool::CaptureTrace>,
) -> Vec<Completed<'t, 'l>> {
    let root = region.root;
    cursor.exceeded = false;
    let fixed = pool::selected(cursor, query);
    let mut completed = if fixed {
        pool::run_fixed_shared(
            cursor,
            query,
            region,
            (source, text),
            (capture_mode, control),
            capture_trace,
        )
    } else {
        Vec::new()
    };
    if fixed && !query.patterns.iter().any(|p| p.directive && !p.disabled) {
        return completed;
    }
    let matcher = Matcher::new(query, control, region.nodes, cursor.budget(), capture_mode);
    let mut kept: Vec<Vec<(usize, u32)>> = Vec::new();
    if !fixed
        && !run_general_roots(
            cursor,
            &matcher,
            region,
            (source, text),
            &mut completed,
            &mut kept,
        )
    {
        return Vec::new();
    }
    if !emit_directives(cursor, &matcher, &mut completed, &mut kept) {
        return Vec::new();
    }
    if !fixed && !drop_contained(&matcher, &mut completed, &kept, root.start_byte()) {
        return Vec::new();
    }
    if !finalize_match_order(query, &matcher, &mut completed, root.start_byte()) {
        return Vec::new();
    }
    completed
}

fn run_general_roots<'t, 'l>(
    cursor: &mut QueryCursor,
    matcher: &Matcher<'_, 't, 'l>,
    region: Region<'_, 't, 'l>,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    completed: &mut Vec<Completed<'t, 'l>>,
    kept: &mut Vec<Vec<(usize, u32)>>,
) -> bool {
    let query = matcher.query;
    let control = matcher.control;
    let root_byte = region.root.start_byte();
    let mut plans = Vec::new();
    if !region.fixed_roots {
        for pattern in &query.patterns {
            if !charge(control, root_byte, 1) {
                return false;
            }
            plans.push((
                supertype_root(&pattern.step),
                !stream::has_repetition(&pattern.step, control, root_byte),
            ));
        }
    }
    for origin in 0..matcher.nodes.len() {
        for (pattern_index, pattern) in query.patterns.iter().enumerate() {
            if !matcher.charge(origin, 1) {
                return false;
            }
            if pattern.disabled || !pattern.rooted {
                continue;
            }
            // A repeat forks its captured prefix before consuming another unit.
            // Capture iteration sees those snapshots plus the final greedy list.
            // Finite cursors require pool-backed snapshots instead.
            let (replacement, plain) = plans
                .get(pattern_index)
                .map_or((None, true), |(root, plain)| (root.as_ref(), *plain));
            matcher.prefixes.set(
                matcher.capture_mode
                    && (!pattern.predicates.is_empty() || (matcher.budget.is_none() && !plain)),
            );
            let mut found = match replacement {
                None => matcher.at(&pattern.step, origin),
                Some(Some(step)) => matcher.at(step, origin),
                Some(None) => Vec::new(),
            };
            if plain && found.iter().all(|matched| matched.provisional) {
                // Provisional arm entries stream only beside a completed arm
                // of the same pattern at the same origin; incomplete-only
                // input stays silent in both modes.
                found.clear();
            }
            if !matcher.charge(origin, 0) {
                return false;
            }
            matcher.admit(pattern_index, origin, &mut found, &|step, index| {
                matcher.at(step, index)
            });
            if !collect_origin_matches(
                cursor,
                matcher,
                pattern,
                (pattern_index, origin),
                (source, text),
                found,
                &mut MatchSink { completed, kept },
            ) {
                return false;
            }
        }
    }
    cursor.exceeded |= matcher.first_pressure.get().is_some();
    true
}

struct MatchSink<'a, 't, 'l> {
    completed: &'a mut Vec<Completed<'t, 'l>>,
    kept: &'a mut Vec<Vec<(usize, u32)>>,
}

fn collect_origin_matches<'t, 'l>(
    cursor: &QueryCursor,
    matcher: &Matcher<'_, 't, 'l>,
    pattern: &Pattern,
    (pattern_index, origin): (usize, usize),
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    found: Vec<Found>,
    sink: &mut MatchSink<'_, 't, 'l>,
) -> bool {
    let query = matcher.query;
    let control = matcher.control;
    let mut seen = super::completion::CaptureLists::default();
    let mut found = found.into_iter();
    while let Some(mut matched) = found.next() {
        let byte = matcher.nodes[origin].node.start_byte();
        match seen.first(matcher, origin, &mut matched.captures, found.len() != 0) {
            Some(true) => (),
            Some(false) => continue,
            None => return false,
        }
        if !matcher.admits_origin(cursor, origin) {
            continue;
        }
        let captures: Vec<_> = matched
            .captures
            .iter()
            .take_while(|_| charge(control, byte, 1))
            .map(|&(index, capture)| QueryCapture {
                node: matcher.nodes[index].node,
                index: capture,
            })
            .collect();
        let passes = matcher.capture_mode
            || text::satisfies(
                pattern,
                &captures,
                source,
                cursor.text_mode,
                text,
                control,
            );
        let captures = captures
            .into_iter()
            .take_while(|_| charge(control, byte, 1))
            .filter(|c| matcher.capture_mode || !query.disabled_captures[c.index as usize])
            .collect();
        sink.completed.push(Completed {
            matched: QueryMatch {
                id: 0,
                pattern_index,
                captures,
                root: matcher.nodes[origin].node,
            },
            origin,
            finish: matched.finish,
            serial: sink.completed.len(),
            provisional: matcher.prefixes.get() && matched.provisional,
            accepted: passes,
            held_from: None,
        });
        sink.kept.push(matched.captures);
    }
    true
}

fn emit_directives<'t, 'l>(
    cursor: &QueryCursor,
    matcher: &Matcher<'_, 't, 'l>,
    completed: &mut Vec<Completed<'t, 'l>>,
    kept: &mut Vec<Vec<(usize, u32)>>,
) -> bool {
    // A pattern whose entire body is a predicate or directive still executes.
    // The reference emits one capture-free match per visited node, in node
    // order and after that node's rooted matches; ERROR nodes and their
    // descendants are skipped. A cursor window controls descent into a parent,
    // not admission of the directive at each child already visited. Frozen probe: corpora/engine-query-v1/lane06.tsv
    // (`lane06-json-standalone-*`, `lane06-json-set-property-*`).
    let directives: Vec<usize> = matcher
        .query
        .patterns
        .iter()
        .enumerate()
        .filter(|(_, pattern)| pattern.directive && !pattern.disabled)
        .map(|(index, _)| index)
        .collect();
    if directives.is_empty() {
        return true;
    }
    let mut descend = Vec::with_capacity(matcher.nodes.len());
    for origin in 0..matcher.nodes.len() {
        if !matcher.charge(origin, 1) {
            return false;
        }
        let entry = &matcher.nodes[origin];
        let visited = !entry.node.is_error()
            && entry.parent.is_none_or(|parent| {
                descend[parent]
                    && entry.node.query_parent_range().is_none_or(|r| {
                        cursor.intersects_span(
                            r.start_byte,
                            r.end_byte,
                            r.start_point,
                            r.end_point,
                        )
                    })
            });
        descend.push(visited && cursor.intersects(entry.node));
        if !visited {
            continue;
        }
        for &pattern_index in &directives {
            completed.push(Completed {
                matched: QueryMatch {
                    id: 0,
                    pattern_index,
                    captures: Vec::new(),
                    root: matcher.nodes[origin].node,
                },
                origin,
                finish: origin * 2,
                serial: completed.len(),
                provisional: false,
                accepted: true,
                held_from: None,
            });
            kept.push(Vec::new());
        }
    }
    true
}

fn finalize_match_order(
    query: &Query,
    matcher: &Matcher<'_, '_, '_>,
    completed: &mut [Completed<'_, '_>],
    root_byte: u32,
) -> bool {
    // Matches completing at one traversal point follow their root depth, then
    // the pattern index; a sibling sequence's root depth is its first node's.
    // Oracle (zig): `_ @all (variable_declaration "=") @p` gives p before the
    // `=` match; `"=" @all ((identifier) @p . "=")` gives the `=` match first.
    let mut depth = vec![0usize; matcher.nodes.len()];
    for index in 0..depth.len() {
        if !charge(matcher.control, root_byte, 1) {
            return false;
        }
        if let Some(parent) = matcher.nodes[index].parent {
            depth[index] = depth[parent] + 1;
        }
    }
    if !order(
        completed,
        |m| {
            (
                m.finish,
                depth[m.origin],
                usize::from(query.patterns[m.matched.pattern_index].directive),
                m.matched.pattern_index,
                m.origin,
                m.serial,
            )
        },
        matcher.control,
        root_byte,
    ) {
        return false;
    }
    // Text predicates are deferred to capture scheduling, where their argument
    // list can be a provisional snapshot rather than the final greedy match.
    for (id, matched) in completed.iter_mut().enumerate() {
        matched.matched.id = u32::try_from(id).unwrap_or(u32::MAX);
    }
    true
}
