//! Post-recovery error-island attachment, repeated-entry holding, fallback tail,
//! and abort-time prefix normalization over the driver's `Builder` and `Entry` stack.

use super::super::facts::{
    MAX_ABORT_DEPTH, STEPS, State, is_separator_fence, lexical_reduction, reduce, shown_named,
    summarize,
};
use crate::control::{Control, Phase};
use crate::language::{ChildInfo, END, ERROR, Language, SymbolId, SymbolRole};
use crate::lexer::Token;
use crate::parse::builder::{Builder, Edge, NONE};
use crate::parse::input::{Input, permit};
use crate::parse::provenance;
use crate::parse::{Entry, actions};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR, FLAG_MISSING};

pub(in crate::parse) fn hold_repeated_entry(
    builder: &Builder,
    stack: &[Entry],
    input: &mut Input<'_, '_, '_>,
    held: Token,
) -> Option<Token> {
    let top = stack.last().filter(|top| top.node != NONE)?;
    if held.start >= held.end {
        return None;
    }
    if let Some(word) = input.word_before_hidden_pattern(held) {
        let mut before = stack;
        while let [rest @ .., extra] = before
            && extra.extra
        {
            if extra.state != top.state
                || extra.node == NONE
                || builder.node(extra.node).flags & FLAG_HAS_ERROR != 0
                || !input.charge(Phase::Recover, held.start, 1)
            {
                break;
            }
            before = rest;
        }
        if let [.., caller, subject] = before
            && !subject.extra
            && subject.node != NONE
            && let leaf = builder.node(subject.node)
            && leaf.child_count == 0
            && leaf.start < leaf.end
            && leaf.flags & (FLAG_HAS_ERROR | FLAG_MISSING) == 0
            && leaf.grammar_symbol == word
            && leaf.parse_state == caller.state
            && leaf.next_parse_state == top.state
            && let Some(token) =
                input.caller_pattern(top.state, caller.state, builder.node(top.node).end, held)
        {
            return Some(token);
        }
    }
    let mut node = top.node;
    let mut leaf = builder.node(node);
    if top.extra {
        while leaf.child_count != 0 {
            if leaf.end > held.start
                || leaf.flags & FLAG_HAS_ERROR != 0
                || !input.charge(Phase::Recover, held.start, 1)
            {
                return None;
            }
            node = builder.child_edges(node).last()?.node;
            leaf = builder.node(node);
        }
    }
    if leaf.child_count != 0 || leaf.flags & (FLAG_HAS_ERROR | FLAG_MISSING) != 0 {
        return None;
    }
    let previous = Token {
        symbol: if leaf.grammar_symbol == 0 {
            leaf.symbol
        } else {
            leaf.grammar_symbol
        },
        start: leaf.start,
        end: leaf.end,
    };
    let caller = match stack {
        [.., before, _]
            if !top.extra
                && before.state == leaf.parse_state
                && top.state == leaf.next_parse_state =>
        {
            Some(before.state)
        }
        _ => None,
    };
    input.hold_repeated_entry(top.state, caller, previous, held)
}

fn recovered_error(builder: &Builder, node: u32) -> bool {
    let node = builder.node(node);
    node.symbol == ERROR && node.flags & FLAG_HAS_ERROR != 0
}

/// Keep leading lexical separator fences outside ERROR without erasing layout frames.
pub(in crate::parse::recovery) fn separator_fence(
    language: &Language,
    input: &Input<'_, '_, '_>,
    symbol: SymbolId,
    start: u32,
    end: u32,
    roots: u32,
) -> bool {
    is_separator_fence(language, symbol, start, end, roots, |s, e| {
        input.separator_span(s, e)
    })
}

fn control_failed(control: Option<&dyn Control>) -> bool {
    control.is_some_and(|c| c.failure().is_some())
}

fn plain_edges(nodes: &[(u32, bool)]) -> impl Iterator<Item = Edge> + '_ {
    nodes.iter().map(|&(node, _)| Edge {
        node,
        info: ChildInfo::default(),
    })
}

fn node_is_observable(
    language: &Language,
    builder: &Builder,
    input: &Input<'_, '_, '_>,
    control: Option<&dyn Control>,
    (node, extra): (u32, bool),
) -> bool {
    let entry = builder.node(node);
    if !permit(control, Phase::Recover, entry.start, 1) {
        return true;
    }
    !extra
        && (builder.error_weight(language, node, control) != 0
            || language.lexer.word == Some(entry.symbol)
            || (shown_named(language, entry.symbol)
                && input.ordinary_token(entry.symbol, entry.start, entry.end))
            || language
                .symbol(entry.symbol)
                .is_some_and(|symbol| match symbol.role {
                    SymbolRole::External => true,
                    SymbolRole::Terminal | SymbolRole::NonTerminal | SymbolRole::Auxiliary => {
                        entry.start < entry.end && !input.separator_span(entry.start, entry.end)
                    }
                    SymbolRole::End | SymbolRole::Alias => false,
                }))
        || recovered_error(builder, node)
}

fn prepend_trailing_error_extras(
    builder: &Builder,
    stack: &mut Vec<Entry>,
    nodes: &mut Vec<(u32, bool)>,
    control: Option<&dyn Control>,
) -> Option<()> {
    let mut boundary = stack.len();
    while boundary > 0 && stack[boundary - 1].extra {
        let node = stack[boundary - 1].node;
        if !permit(control, Phase::Recover, builder.node(node).start, 1) {
            return None;
        }
        if !recovered_error(builder, node) {
            break;
        }
        boundary -= 1;
    }
    if boundary != stack.len() {
        if !permit(
            control,
            Phase::Recover,
            0,
            (stack.len() - boundary).saturating_add(nodes.len()),
        ) {
            return None;
        }
        let mut prefix: Vec<_> = stack
            .drain(boundary..)
            .map(|entry| (entry.node, entry.extra))
            .collect();
        prefix.append(nodes);
        *nodes = prefix;
    }
    Some(())
}

fn error_region_bounds(
    language: &Language,
    builder: &Builder,
    input: &Input<'_, '_, '_>,
    nodes: &[(u32, bool)],
    control: Option<&dyn Control>,
) -> Option<(Option<usize>, Option<usize>)> {
    let has_weighted_or_recovered = nodes.iter().any(|&(node, extra)| {
        if !permit(control, Phase::Recover, builder.node(node).start, 1) {
            return true;
        }
        !extra && builder.error_weight(language, node, control) != 0
            || recovered_error(builder, node)
    });
    let first = if has_weighted_or_recovered {
        nodes.iter().position(|entry| {
            let node = builder.node(entry.0);
            !separator_fence(
                language,
                input,
                node.symbol,
                node.start,
                node.end,
                builder.error_weight(language, entry.0, control),
            ) && (node_is_observable(language, builder, input, control, *entry)
                || (!entry.1
                    && node.start == node.end
                    && language.scanner.layout_frame_boundary(node.symbol))
                || (!entry.1
                    && node.end > node.start
                    && !input.separator_span(node.start, node.end)))
        })
    } else {
        nodes.iter().position(|&(node, extra)| {
            !permit(control, Phase::Recover, builder.node(node).start, 1) || !extra
        })
    };
    let last = nodes.iter().rposition(|&(node, extra)| {
        !permit(control, Phase::Recover, builder.node(node).start, 1)
            || !extra
            || recovered_error(builder, node)
    });
    if control_failed(control) {
        return None;
    }
    Some((first, last))
}

fn build_or_extend_error_node(
    builder: &mut Builder,
    nodes: &[(u32, bool)],
    first: usize,
    last: usize,
    control: Option<&dyn Control>,
) -> Option<u32> {
    let start = builder.node(nodes[first].0).start;
    let end = builder.node(nodes[last].0).end;
    if recovered_error(builder, nodes[first].0) {
        let error = nodes[first].0;
        builder.extend_error_with_control(
            error,
            end,
            plain_edges(&nodes[first + 1..=last]),
            control,
        )?;
        Some(error)
    } else {
        builder.branch_with_control(
            ERROR,
            start,
            end,
            plain_edges(&nodes[first..=last]),
            control,
        )
    }
}

pub(in crate::parse) fn attach(
    language: &Language,
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    state: u32,
    nodes: Vec<(u32, bool)>,
    input: &Input<'_, '_, '_>,
) -> Option<()> {
    attach_island(language, builder, stack, state, nodes, input, None).map(|_| ())
}

pub(super) struct AttachedIsland {
    pub(super) error: Option<u32>,
}

pub(super) fn attach_island(
    language: &Language,
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    state: u32,
    mut nodes: Vec<(u32, bool)>,
    input: &Input<'_, '_, '_>,
    return_span: Option<(u32, u32)>,
) -> Option<AttachedIsland> {
    let control = input.control();
    if !permit(
        control,
        Phase::Recover,
        nodes.first().map_or(0, |&(n, _)| builder.node(n).start),
        nodes.len().saturating_add(stack.len()),
    ) {
        return None;
    }
    let has_observable = nodes
        .iter()
        .any(|&node| node_is_observable(language, builder, input, control, node));
    if control_failed(control) {
        return None;
    }
    let trailing = stack
        .last()
        .and_then(|entry| builder.trailing_error(language, entry.node, control));
    if !has_observable
        && let Some(error) = trailing
        && let Some(&(last, _)) = nodes.iter().rfind(|(_, extra)| !extra)
    {
        let end = builder.node(last).end;
        builder.extend_error_with_control(error, end, plain_edges(&nodes), control)?;
        return Some(AttachedIsland { error: Some(error) });
    }
    if control_failed(control) {
        return None;
    }
    if !has_observable && trailing.is_none() {
        let byte = nodes.first().map_or(0, |&(n, _)| builder.node(n).start);
        if !permit(control, Phase::Recover, byte, nodes.len()) {
            return None;
        }
        nodes.retain(|&(_, extra)| extra);
    }
    if control_failed(control) {
        return None;
    }
    prepend_trailing_error_extras(builder, stack, &mut nodes, control)?;
    let (Some(first), Some(mut last)) =
        error_region_bounds(language, builder, input, &nodes, control)?
    else {
        push_extra_nodes(builder, stack, state, &nodes, control)?;
        return Some(AttachedIsland { error: None });
    };
    if let Some((lo, hi)) = return_span
        && first < last
        && let [.., (owner, false), (error, true)] = &nodes[..=last]
        && builder.node(nodes[first].0).start == lo
        && let body = builder.node(*owner)
        && body.flags & (FLAG_HAS_ERROR | FLAG_MISSING) == 0
        && body.start < hi
        && body.end == hi
        && let tail = builder.node(*error)
        && tail.symbol == ERROR
        && tail.flags == (FLAG_EXTRA | FLAG_HAS_ERROR)
        && hi == tail.start
        && tail.start < tail.end
    {
        last -= 1;
    }
    let trailing = stack
        .last()
        .and_then(|entry| builder.trailing_error(language, entry.node, control));
    if let Some(error) = trailing {
        let end = builder.node(nodes[last].0).end;
        builder.extend_error_with_control(
            error,
            end,
            plain_edges(&nodes[first..=last]),
            control,
        )?;
        push_extra_nodes(builder, stack, state, &nodes[last + 1..], control)?;
        return Some(AttachedIsland { error: Some(error) });
    }
    if control_failed(control) {
        return None;
    }
    push_extra_nodes(builder, stack, state, &nodes[..first], control)?;
    let error = build_or_extend_error_node(builder, &nodes, first, last, control)?;
    builder.mark_extra(error);
    builder.states(error, 0, 0);
    stack.push(Entry {
        state,
        public_state: provenance::current(stack),
        node: error,
        extra: true,
    });
    push_extra_nodes(builder, stack, state, &nodes[last + 1..], control)?;
    if control_failed(control) {
        return None;
    }
    Some(AttachedIsland { error: Some(error) })
}

fn push_extra_nodes(
    builder: &Builder,
    stack: &mut Vec<Entry>,
    state: u32,
    nodes: &[(u32, bool)],
    control: Option<&dyn Control>,
) -> Option<()> {
    for &(node, _) in nodes {
        if !permit(control, Phase::Recover, builder.node(node).start, 1) {
            return None;
        }
        stack.push(Entry {
            state,
            public_state: provenance::current(stack),
            node,
            extra: true,
        });
    }
    Some(())
}

pub(super) fn tick_recovery(control: Option<&dyn Control>, byte: u32) -> bool {
    control.is_none_or(|c| c.advance_parse_in(Phase::Recover, byte, 1))
}

/// Linear, progress-checked fallback tail after recovery has no survivor.
pub(in crate::parse) fn tail(
    language: &Language,
    source: &[u8],
    input: &mut Input<'_, '_, '_>,
    state: u32,
    mut pos: u32,
    builder: &mut Builder,
) -> Vec<u32> {
    let mut nodes = Vec::new();
    if input.refused() {
        return nodes;
    }
    let budget = input.end_byte().saturating_sub(pos) as usize + STEPS;
    for _ in 0..budget {
        if !input.charge(Phase::Recover, pos, 1) {
            return Vec::new();
        }
        let cursor = input.recovery_start(pos);
        let Ok(Some(obs)) =
            input.symbolic_observation(state, cursor, None, PublicState::default(), true)
        else {
            break;
        };
        if obs.token.symbol == END || obs.token.end <= pos || obs.token.symbol == ERROR {
            break;
        }
        if source
            .get(pos as usize..obs.token.start as usize)
            .is_some_and(|gap| gap.contains(&b'\n'))
        {
            break;
        }
        let extra = matches!(
            actions::action(language, state, obs.token.symbol),
            Some(Action::Shift { extra: true, .. })
        );
        let node = builder.leaf(obs.token.symbol, obs.token.start, obs.token.end, extra);
        provenance::discard(language, builder, node, obs.token.symbol, obs.origin);
        nodes.push(node);
        pos = obs.token.end;
        input.recovery_commit(obs.after);
        if !tick_recovery(input.control(), pos) {
            return Vec::new();
        }
    }
    if input.refused() {
        return Vec::new();
    }
    nodes
}

/// Apply sole lexical reductions and prefix normalization when a recovery session
/// aborts without a surviving plan (`AbortSession`), preserving completed visible
/// constructs before the driver wraps the remaining stack (`julia:656`).
pub(in crate::parse::recovery) fn apply_abort_reductions(
    language: &Language,
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    frames: &[usize],
    input: &mut Input<'_, '_, '_>,
    pos: u32,
    at_end: bool,
) -> bool {
    let control = input.control();
    let base = frames.last().copied().unwrap_or(0);
    let Some(mut initial) = summarize(language, builder, stack, control) else {
        return false;
    };
    for _ in 0..MAX_ABORT_DEPTH {
        if !input.charge(Phase::Recover, pos, 1) {
            return false;
        }
        let Some(act) = lexical_reduction(language, &initial, control) else {
            break;
        };
        if reduce(language, &mut initial, base, pos, act, control).is_none()
            || !crate::parse::reduce(language, builder, stack, frames, pos, act, control)
        {
            return false;
        }
    }
    let Some((_, before)) = normalize_prefix(language, &initial, base, pos, at_end, control) else {
        return false;
    };
    for act in before {
        if !crate::parse::reduce(language, builder, stack, frames, pos, act, control) {
            break;
        }
    }
    true
}

fn reduce_sole_prefix(
    language: &Language,
    states: &mut Vec<State>,
    before: &mut Vec<Action>,
    base: usize,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<()> {
    for _ in 0..MAX_ABORT_DEPTH {
        if !permit(control, Phase::Recover, pos, 1) {
            return None;
        }
        let top = states.last()?;
        let Some(act) = actions::only_reduction(
            language,
            top.state,
            top.end,
            control,
            Phase::Recover,
            |a, b| actions::same_node(language, a, b),
        ) else {
            break;
        };
        if reduce(language, states, base, pos, act, control).is_none() {
            break;
        }
        before.push(act);
    }
    Some(())
}

fn prefix_error_weight(states: &[State]) -> u32 {
    states
        .iter()
        .filter(|entry| !entry.extra)
        .fold(0_u32, |sum, entry| sum.saturating_add(entry.cost))
}

fn collect_prefix_reductions(
    language: &Language,
    state: StateId,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Vec<Action>> {
    let mut reductions = Vec::new();
    for (_, cell) in language.table.action_cells(state) {
        for &act in cell {
            if !permit(
                control,
                Phase::Recover,
                pos,
                reductions.len().saturating_add(1),
            ) {
                return None;
            }
            if let Some((lhs, _)) = actions::node(language, act)
                && !reductions
                    .iter()
                    .any(|&seen| actions::same_node(language, seen, act))
                && !language
                    .table
                    .goto(language.table.start, lhs)
                    .is_some_and(|target| {
                        language
                            .table
                            .actions(target, END)
                            .contains(&Action::Accept)
                    })
            {
                reductions.push(act);
            }
        }
    }
    Some(reductions)
}

fn search_lower_cost_prefix(
    language: &Language,
    states: &mut Vec<State>,
    before: &mut Vec<Action>,
    base: usize,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<()> {
    if !permit(
        control,
        Phase::Recover,
        pos,
        states.len().saturating_add(before.len()),
    ) {
        return None;
    }
    let mut pending = vec![(states.clone(), before.clone())];
    let mut visits = 0usize;
    while let Some((prefix, actions_taken)) = pending.pop() {
        if !permit(control, Phase::Recover, pos, prefix.len().saturating_add(1)) {
            return None;
        }
        if visits >= STEPS || actions_taken.len() >= MAX_ABORT_DEPTH {
            break;
        }
        visits += 1;
        let Some(top) = prefix.last() else { continue };
        let reductions = collect_prefix_reductions(language, top.state, pos, control)?;
        for act in reductions {
            if !permit(
                control,
                Phase::Recover,
                pos,
                prefix.len().saturating_add(actions_taken.len()),
            ) {
                return None;
            }
            let mut next = prefix.clone();
            if reduce(language, &mut next, base, pos, act, control).is_none() {
                continue;
            }
            let mut after = actions_taken.clone();
            after.push(act);
            let Some((lhs, _)) = actions::node(language, act) else {
                continue;
            };
            if !permit(
                control,
                Phase::Recover,
                pos,
                next.len().saturating_add(states.len()).saturating_mul(2),
            ) {
                return None;
            }
            let next_w = prefix_error_weight(&next);
            let cur_w = prefix_error_weight(states);
            if next_w < cur_w
                || (next_w == cur_w && !language.is_visible(lhs) && after.len() > before.len())
            {
                next.clone_into(states);
                after.clone_into(before);
            }
            if pending.len() < MAX_ABORT_DEPTH {
                pending.push((next, after));
            }
        }
    }
    Some(())
}

fn normalize_prefix(
    language: &Language,
    initial: &[State],
    base: usize,
    pos: u32,
    at_end: bool,
    control: Option<&dyn Control>,
) -> Option<(Vec<State>, Vec<Action>)> {
    if !permit(
        control,
        Phase::Recover,
        pos,
        initial.len().saturating_add(1),
    ) {
        return None;
    }
    let mut states = initial.to_vec();
    let mut before = Vec::new();
    reduce_sole_prefix(language, &mut states, &mut before, base, pos, control)?;
    if at_end
        && states
            .iter()
            .rfind(|entry| !entry.extra)
            .is_some_and(|entry| entry.cost > 0)
    {
        search_lower_cost_prefix(language, &mut states, &mut before, base, pos, control)?;
    }
    if control_failed(control) {
        return None;
    }
    Some((states, before))
}
