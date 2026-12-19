//! General region execution driver for matches and directive emission.

use super::super::text;
use super::super::types::{
    CaptureQuantifier, Expr, Pattern, Query, QueryCapture, QueryCursor, QueryMatch, QueryText,
    Selector, Step, charge, order,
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
    run_with_filters(
        cursor,
        query,
        region,
        (source, text),
        (capture_mode, control),
        capture_trace,
        None,
    )
}

pub(super) fn run_with_filters<'q, 't, 'l>(
    cursor: &mut QueryCursor,
    query: &'q Query,
    region: Region<'_, 't, 'l>,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    (capture_mode, control): (bool, Option<&dyn Control>),
    capture_trace: Option<&mut pool::CaptureTrace>,
    cached_filters: Option<&[RootFilter<'q>]>,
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
    let matcher = Matcher::new(
        query,
        control,
        region.nodes,
        region.children,
        cursor.budget(),
        capture_mode,
    );
    let mut kept: Vec<Vec<(usize, u32)>> = Vec::new();
    if !fixed
        && !run_general_roots(
            cursor,
            &matcher,
            region,
            (source, text),
            &mut completed,
            &mut kept,
            cached_filters,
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

pub(super) enum RootFilter<'a> {
    Any,
    Selectors(Vec<&'a Selector>),
    AnchoredPrefix {
        prefix: &'a Selector,
        repeatable: bool,
        prefix_has_captures: bool,
        targets: Vec<&'a Selector>,
    },
}

pub(super) fn build_fixed_root_filters(query: &Query) -> Vec<RootFilter<'_>> {
    query
        .patterns
        .iter()
        .map(|pattern| {
            if pattern.disabled || !pattern.rooted {
                RootFilter::Any
            } else {
                build_root_filter(&pattern.step)
            }
        })
        .collect()
}

fn collect_expr_selectors<'a>(expr: &'a Expr, out: &mut Vec<&'a Selector>) -> bool {
    match expr {
        Expr::Node(selector, _, _) => {
            if matches!(selector, Selector::Any | Selector::Named) {
                return false;
            }
            out.push(selector);
            true
        }
        Expr::Alternation(arms) => arms
            .iter()
            .all(|arm| collect_root_step_selectors(arm, out)),
        Expr::Group(sequence) => {
            let mut saw_required = false;
            for step in &sequence.steps {
                if !collect_expr_selectors(&step.expr, out) {
                    return false;
                }
                if !matches!(
                    step.quant,
                    CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
                ) {
                    saw_required = true;
                    break;
                }
            }
            saw_required
        }
    }
}

fn collect_root_step_selectors<'a>(step: &'a Step, out: &mut Vec<&'a Selector>) -> bool {
    if matches!(
        step.quant,
        CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
    ) {
        return false;
    }
    collect_expr_selectors(&step.expr, out)
}

fn build_root_filter(step: &Step) -> RootFilter<'_> {
    if step.quant == CaptureQuantifier::One
        && step.field.is_none()
        && step.captures.is_empty()
        && let Expr::Group(sequence) = &step.expr
        && let [first, second, ..] = sequence.steps.as_slice()
        && matches!(
            first.quant,
            CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
        )
        && first.field.is_none()
        && let Expr::Node(prefix, children, negated) = &first.expr
        && children.steps.is_empty()
        && negated.is_empty()
        && !matches!(prefix, Selector::Any | Selector::Named)
        && second.anchor
    {
        let mut targets = Vec::new();
        if collect_root_step_selectors(second, &mut targets) {
            return RootFilter::AnchoredPrefix {
                prefix,
                repeatable: first.quant == CaptureQuantifier::ZeroOrMore,
                prefix_has_captures: !first.captures.is_empty(),
                targets,
            };
        }
    }
    let mut selectors = Vec::new();
    if collect_root_step_selectors(step, &mut selectors) {
        RootFilter::Selectors(selectors)
    } else {
        RootFilter::Any
    }
}

fn root_filter_matches(
    matcher: &Matcher<'_, '_, '_>,
    filter: &RootFilter<'_>,
    origin: usize,
    skip_non_initial_prefix: bool,
) -> bool {
    let origin_node = matcher.nodes[origin].node;
    match filter {
        RootFilter::Any => true,
        RootFilter::Selectors(selectors) => selectors
            .iter()
            .any(|sel| matcher.selector(sel, origin_node)),
        RootFilter::AnchoredPrefix {
            prefix,
            repeatable,
            prefix_has_captures,
            targets,
        } => {
            if targets.iter().any(|sel| matcher.selector(sel, origin_node)) {
                return true;
            }
            if !matcher.selector(prefix, origin_node) {
                return false;
            }
            let Some(parent) = matcher.nodes[origin].parent else {
                return false;
            };
            let siblings = matcher.children(parent);
            let pos = matcher.nodes[origin].position;
            if *repeatable
                && *prefix_has_captures
                && skip_non_initial_prefix
                && pos > 0
                && matcher.selector(prefix, matcher.nodes[siblings[pos - 1]].node)
            {
                return false;
            }
            let mut cursor = pos + 1;
            if *repeatable {
                while let Some(&sib_idx) = siblings.get(cursor) {
                    let sib = matcher.nodes[sib_idx].node;
                    if targets.iter().any(|sel| matcher.selector(sel, sib)) {
                        return true;
                    }
                    if !matcher.selector(prefix, sib) {
                        break;
                    }
                    cursor += 1;
                }
            }
            while let Some(&sib_idx) = siblings.get(cursor) {
                let sib = matcher.nodes[sib_idx].node;
                if targets.iter().any(|sel| matcher.selector(sel, sib)) {
                    return true;
                }
                if sib.is_named() {
                    return false;
                }
                cursor += 1;
            }
            false
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run_general_roots<'q, 't, 'l>(
    cursor: &mut QueryCursor,
    matcher: &Matcher<'q, 't, 'l>,
    region: Region<'_, 't, 'l>,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    completed: &mut Vec<Completed<'t, 'l>>,
    kept: &mut Vec<Vec<(usize, u32)>>,
    cached_filters: Option<&[RootFilter<'q>]>,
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
    let owned_filters: Vec<RootFilter<'_>>;
    let root_filters: &[RootFilter<'_>] = if control.is_none() {
        if let Some(cached) = cached_filters
            && region.fixed_roots
        {
            cached
        } else {
            owned_filters = query
                .patterns
                .iter()
                .enumerate()
                .map(|(pattern_index, pattern)| {
                    if pattern.disabled || !pattern.rooted {
                        return RootFilter::Any;
                    }
                    match plans.get(pattern_index).and_then(|(root, _)| root.as_ref()) {
                        Some(Some(step)) => build_root_filter(step),
                        Some(None) => RootFilter::Selectors(Vec::new()),
                        None => build_root_filter(&pattern.step),
                    }
                })
                .collect();
            &owned_filters
        }
    } else {
        &[]
    };
    let skip_non_initial_prefix = control.is_none()
        && !matcher.capture_mode
        && matcher.budget.is_none()
        && cursor.bytes == (0..u32::MAX)
        && cursor.points == ((0, 0)..(u32::MAX, u32::MAX))
        && cursor.containing_bytes.is_none()
        && cursor.containing_points.is_none()
        && cursor.max_start_depth.is_none();
    let dispatch = if control.is_none() && matcher.nodes.len() > 16 && !query.canon.is_empty() {
        Some(build_symbol_dispatch(query, root_filters))
    } else {
        None
    };
    for origin in 0..matcher.nodes.len() {
        if let Some(dispatch) = &dispatch {
            let node = matcher.nodes[origin].node;
            if !node.is_error()
                && let Some((expected_name, expected_named)) =
                    query.kinds.get(usize::from(node.kind_id()))
                && *expected_named == node.is_named()
                && expected_name.as_bytes() == node.kind().as_bytes()
                && let Some(&canon_id) = query.canon.get(usize::from(node.kind_id()))
            {
                let sym_pats = &dispatch.by_canon[usize::from(canon_id)];
                let wild = &dispatch.wildcards;
                if sym_pats.is_empty() && wild.is_empty() {
                    continue;
                }
                let mut si = 0;
                let mut wi = 0;
                while si < sym_pats.len() || wi < wild.len() {
                    let pattern_index = match (sym_pats.get(si), wild.get(wi)) {
                        (Some(&sp), Some(&wp)) => {
                            if sp < wp {
                                si += 1;
                                sp
                            } else {
                                wi += 1;
                                if sp == wp {
                                    si += 1;
                                }
                                wp
                            }
                        }
                        (Some(&sp), None) => {
                            si += 1;
                            sp
                        }
                        (None, Some(&wp)) => {
                            wi += 1;
                            wp
                        }
                        (None, None) => break,
                    };
                    let pattern = &query.patterns[pattern_index];
                    if let Some(filter) = root_filters.get(pattern_index)
                        && !root_filter_matches(matcher, filter, origin, skip_non_initial_prefix)
                    {
                        continue;
                    }
                    if !run_pattern_at_origin(
                        cursor,
                        matcher,
                        &plans,
                        pattern_index,
                        pattern,
                        origin,
                        (source, text),
                        completed,
                        kept,
                    ) {
                        return false;
                    }
                }
                continue;
            }
        }
        for (pattern_index, pattern) in query.patterns.iter().enumerate() {
            if !matcher.charge(origin, 1) {
                return false;
            }
            if pattern.disabled || !pattern.rooted {
                continue;
            }
            if let Some(filter) = root_filters.get(pattern_index)
                && !root_filter_matches(matcher, filter, origin, skip_non_initial_prefix)
            {
                continue;
            }
            if !run_pattern_at_origin(
                cursor,
                matcher,
                &plans,
                pattern_index,
                pattern,
                origin,
                (source, text),
                completed,
                kept,
            ) {
                return false;
            }
        }
    }
    cursor.exceeded |= matcher.first_pressure.get().is_some();
    true
}

struct SymbolDispatch {
    by_canon: Vec<Vec<usize>>,
    wildcards: Vec<usize>,
}

fn build_symbol_dispatch(query: &Query, root_filters: &[RootFilter<'_>]) -> SymbolDispatch {
    let mut by_canon: Vec<Vec<usize>> = vec![Vec::new(); query.canon.len()];
    let mut wildcards = Vec::new();
    let mut syms = Vec::new();
    for (pattern_index, pattern) in query.patterns.iter().enumerate() {
        if pattern.disabled || !pattern.rooted {
            continue;
        }
        let Some(filter) = root_filters.get(pattern_index) else {
            wildcards.push(pattern_index);
            continue;
        };
        syms.clear();
        let all_symbols = match filter {
            RootFilter::Any => false,
            RootFilter::Selectors(sels) => collect_canon_symbols(query, sels, &mut syms),
            RootFilter::AnchoredPrefix {
                prefix, targets, ..
            } => {
                collect_canon_symbols(query, std::slice::from_ref(prefix), &mut syms)
                    && collect_canon_symbols(query, targets, &mut syms)
            }
        };
        if !all_symbols {
            wildcards.push(pattern_index);
            continue;
        }
        syms.sort_unstable();
        syms.dedup();
        for &c in &syms {
            by_canon[usize::from(c)].push(pattern_index);
        }
    }
    SymbolDispatch {
        by_canon,
        wildcards,
    }
}

fn collect_canon_symbols(
    query: &Query,
    selectors: &[&Selector],
    out: &mut Vec<crate::language::SymbolId>,
) -> bool {
    for &sel in selectors {
        match sel {
            Selector::Symbol(id) if *id != crate::language::ERROR => {
                let Some(&c) = query.canon.get(usize::from(*id)) else {
                    return false;
                };
                out.push(c);
            }
            _ => return false,
        }
    }
    true
}

#[allow(clippy::too_many_arguments, clippy::option_option)]
fn run_pattern_at_origin<'t, 'l>(
    cursor: &QueryCursor,
    matcher: &Matcher<'_, 't, 'l>,
    plans: &[(Option<Option<Step>>, bool)],
    pattern_index: usize,
    pattern: &Pattern,
    origin: usize,
    (source, text): (&[u8], &mut QueryText<'_, 't, 'l>),
    completed: &mut Vec<Completed<'t, 'l>>,
    kept: &mut Vec<Vec<(usize, u32)>>,
) -> bool {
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
    collect_origin_matches(
        cursor,
        matcher,
        pattern,
        (pattern_index, origin),
        (source, text),
        found,
        &mut MatchSink { completed, kept },
    )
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
        let mut captures: Vec<_> = matched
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
        if control.is_some() {
            captures = captures
                .into_iter()
                .take_while(|_| charge(control, byte, 1))
                .filter(|c| matcher.capture_mode || !query.disabled_captures[c.index as usize])
                .collect();
        } else if !matcher.capture_mode {
            captures.retain(|c| !query.disabled_captures[c.index as usize]);
        }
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
    if matcher.control.is_none() && completed.len() <= 1 {
        if let Some(matched) = completed.first_mut() {
            matched.matched.id = 0;
        }
        return true;
    }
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
