//! Parse-side grammar shape facts, stack summary operations, and shared helper
//! utilities consumed across normal parsing, deferred resolution, and recovery.

use crate::control::{Control, Phase, Refusal, Work};
use crate::language::{END, ERROR, Language, ProductionInfo, RecoveryFacts, SymbolId, SymbolRole};
use crate::lexer::Token;
use crate::parse::Entry;
use crate::parse::actions::{action, node, same_node, transparent_unit};
use crate::parse::builder::{Builder, NONE};
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::{Input, permit};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use std::sync::OnceLock;

/// Bounded lookahead window for suffix comparisons and repair trials.
pub(in crate::parse) const WINDOW: usize = 6;
/// Bounded step limit for non-shifting reduction walks.
pub(in crate::parse) const STEPS: usize = 192;
/// Maximum retained potential-reduction pasts per failed frontier.
pub(in crate::parse) const BASES: usize = 16;

const NO_CLOSER: SymbolId = SymbolId::MAX;

pub(in crate::parse) fn push_unique_reduction(
    language: &Language,
    reductions: &mut Vec<Action>,
    act: Action,
) {
    if let Action::Reduce { child_count, .. } = act
        && child_count > 0
        && !reductions.iter().any(|&seen| same_node(language, seen, act))
    {
        reductions.push(act);
    }
}

pub(in crate::parse) fn collect_opener_flags(
    count: usize,
    facts: &RecoveryFacts,
    public_of: impl Fn(usize) -> SymbolId,
) -> Vec<bool> {
    let mut flags = vec![false; count];
    for s in 0..count {
        let s16 = SymbolId::try_from(s).unwrap_or(SymbolId::MAX);
        if facts.is_opener(s16) {
            flags[s] = true;
            if let Some(slot) = flags.get_mut(usize::from(public_of(s))) {
                *slot = true;
            }
        }
    }
    for (s, marked) in flags.iter_mut().enumerate() {
        if !*marked && facts.is_opener(public_of(s)) {
            *marked = true;
        }
    }
    flags
}

pub(in crate::parse) fn compute_grouping_flags(
    count: usize,
    opener_flag: &[bool],
    units: &[Vec<(SymbolId, Option<SymbolId>)>],
) -> Vec<bool> {
    let is_opener = |s: SymbolId| opener_flag.get(usize::from(s)).copied().unwrap_or(false);
    (0..count)
        .map(|s| {
            opener_flag[s]
                || units[s]
                    .iter()
                    .any(|&(rhs, alias)| is_opener(rhs) || alias.is_some_and(is_opener))
        })
        .collect()
}

pub(in crate::parse) fn collect_by_public(
    count: usize,
    public_of: impl Fn(usize) -> SymbolId,
) -> Vec<Vec<SymbolId>> {
    let mut by_public: Vec<Vec<SymbolId>> = vec![Vec::new(); count];
    for s in 0..count {
        let pub_sym = public_of(s);
        if let Some(bucket) = by_public.get_mut(usize::from(pub_sym)) {
            bucket.push(SymbolId::try_from(s).unwrap_or(SymbolId::MAX));
        }
    }
    by_public
}

#[allow(clippy::too_many_arguments)]
pub(in crate::parse) fn claim_direct_delimiter_pairs(
    language: &Language,
    grouping: &[bool],
    units: &[Vec<(SymbolId, Option<SymbolId>)>],
    by_public: &[Vec<SymbolId>],
    is_literal: &[bool],
    is_named: impl Fn(SymbolId) -> bool,
    mut on_rule: impl FnMut() -> Result<(), Refusal>,
    mut claim: impl FnMut(SymbolId, SymbolId),
) -> Result<(), Refusal> {
    let facts = language.recovery_facts();
    for rule in &language.productions {
        on_rule()?;
        if rule.rhs.len() < 3 {
            continue;
        }
        let first = rule.rhs[0];
        let Some(&last) = rule.rhs.last() else {
            continue;
        };
        let grouped = grouping.get(usize::from(first)).copied().unwrap_or(false);
        let last_literal = is_literal.get(usize::from(last)).copied().unwrap_or(false);
        if !grouped
            || facts.inferred_closer(first).is_some_and(|c| c != last)
            || !is_terminal(language, first)
            || !is_terminal(language, last)
            || !last_literal
            || language.public_symbol(first) == language.public_symbol(last)
            || is_named(first)
            || is_named(last)
        {
            continue;
        }
        let claim_class = |claim: &mut dyn FnMut(SymbolId, SymbolId), raw: SymbolId| {
            claim(raw, last);
            let pub_sym = language.public_symbol(raw);
            if let Some(peers) = by_public.get(usize::from(pub_sym)) {
                for &s in peers {
                    claim(s, last);
                }
            }
        };
        claim_class(&mut claim, first);
        if let Some(alias) = rule.children.first().and_then(|c| c.alias) {
            claim(alias, last);
        }
        if let Some(list) = units.get(usize::from(first)) {
            for &(rhs, alias) in list {
                claim_class(&mut claim, rhs);
                if let Some(alias) = alias {
                    claim(alias, last);
                }
            }
        }
    }
    Ok(())
}

/// Compact summary of one parser stack entry used by deferred decisions and recovery.
#[allow(clippy::struct_field_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in crate::parse) struct State {
    pub state: StateId,
    pub symbol: SymbolId,
    pub extra: bool,
    pub start: u32,
    pub end: u32,
    pub cost: u32,
    /// Published repair flags survive re-entry; version repair prices do not.
    pub has_error: bool,
    /// Trailing zero-width syntax or an ordered omitted suffix.
    pub empty_end: Option<u32>,
}

/// One zero-width MISSING insertion effect anchored before publication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::parse) struct MissingEffect {
    pub leaf_body_closer: bool,
    pub symbol: SymbolId,
    pub target: StateId,
    pub after: ProbeCursor,
    pub source: StateId,
    pub from: ProbeCursor,
}

/// One skipped lexical unit attached inside an ERROR island.
#[derive(Clone, Copy)]
pub(in crate::parse) struct Unit {
    pub token: Token,
    pub extra: bool,
    pub after: ProbeCursor,
    pub origin: PublicState,
}

/// Grammar shape facts per symbol (stored in [`crate::language::Derived`]).
pub(crate) struct Shapes {
    closer: Box<[SymbolId]>,
    closer_flag: Box<[bool]>,
    by_lhs: Box<[Box<[u32]>]>,
    left_recursive: Box<[bool]>,
    shown_named: Box<[bool]>,
    quote_ids: Box<[SymbolId]>,
    potential: Box<[OnceLock<Potential>]>,
}

/// A state's distinct non-empty reductions (filled lazily per state).
pub(in crate::parse) struct Potential {
    pub reductions: Box<[Action]>,
}

fn shapes(language: &Language) -> &Shapes {
    language.derived.0.get_or_init(|| build_shapes(language))
}

struct ShapeTables {
    units: Vec<Vec<(SymbolId, Option<SymbolId>)>>,
    by_lhs: Vec<Vec<u32>>,
    left_recursive: Vec<bool>,
    shown_named: Vec<bool>,
}

#[allow(clippy::cast_possible_truncation)]
fn collect_shape_tables(language: &Language, count: usize) -> ShapeTables {
    let mut units: Vec<Vec<(SymbolId, Option<SymbolId>)>> = vec![Vec::new(); count];
    let mut by_lhs: Vec<Vec<u32>> = vec![Vec::new(); count];
    let mut left_recursive = vec![false; count];
    let mut shown_named = vec![false; count];
    for (id, production) in language.productions.iter().enumerate() {
        let lhs = usize::from(production.lhs);
        if let &[only] = &production.rhs[..]
            && language.grammar_is_visible(production.lhs)
            && language.is_named(production.lhs)
            && let Some(flag) = shown_named.get_mut(usize::from(only))
        {
            *flag = true;
        }
        for (&step, child) in production.rhs.iter().zip(production.children.iter()) {
            if let Some(alias) = child.alias
                && language.is_named(alias)
                && let Some(flag) = shown_named.get_mut(usize::from(step))
            {
                *flag = true;
            }
        }
        if let Some(list) = by_lhs.get_mut(lhs) {
            list.push(id as u32);
        }
        if production.rhs.first() == Some(&production.lhs)
            && let Some(flag) = left_recursive.get_mut(lhs)
        {
            *flag = true;
        }
        if production.rhs.len() == 1
            && let Some(list) = units.get_mut(lhs)
        {
            list.push((
                production.rhs[0],
                production.children.first().and_then(|child| child.alias),
            ));
        }
    }
    ShapeTables {
        units,
        by_lhs,
        left_recursive,
        shown_named,
    }
}

#[allow(clippy::cast_possible_truncation)]
fn build_shapes(language: &Language) -> Shapes {
    let count = language.symbols.len();
    let facts = language.recovery_facts();
    let public = |s: usize| language.public_symbol(s as SymbolId);
    let mut literal = vec![false; count];
    for symbol in language.lexer.string_symbols() {
        if let Some(flag) = literal.get_mut(usize::from(symbol)) {
            *flag = true;
        }
    }
    let named = collect_opener_flags(count, facts, public);
    let tables = collect_shape_tables(language, count);
    let grouping = compute_grouping_flags(count, &named, &tables.units);
    let by_public = collect_by_public(count, public);
    let mut closer = vec![NO_CLOSER; count].into_boxed_slice();
    let _ = claim_direct_delimiter_pairs(
        language,
        &grouping,
        &tables.units,
        &by_public,
        &literal,
        |s| language.symbol(s).is_some_and(|info| info.named),
        || Ok(()),
        |s, last| {
            if let Some(slot) = closer.get_mut(usize::from(s))
                && *slot == NO_CLOSER
            {
                *slot = last;
            }
        },
    );
    let mut closer_flag = vec![false; count];
    for &last in &closer {
        if last == NO_CLOSER {
            continue;
        }
        for id in [last, language.public_symbol(last)] {
            if let Some(flag) = closer_flag.get_mut(usize::from(id)) {
                *flag = true;
            }
        }
    }
    let quote_ids: Box<[SymbolId]> = (0..count)
        .filter(|&symbol| facts.is_quote(symbol as SymbolId))
        .map(|symbol| symbol as SymbolId)
        .collect();
    Shapes {
        closer,
        closer_flag: closer_flag.into_boxed_slice(),
        by_lhs: tables
            .by_lhs
            .into_iter()
            .map(Vec::into_boxed_slice)
            .collect(),
        left_recursive: tables.left_recursive.into_boxed_slice(),
        shown_named: tables.shown_named.into_boxed_slice(),
        quote_ids,
        potential: (0..language.table.state_count())
            .map(|_| OnceLock::new())
            .collect(),
    }
}

fn quote_symbols(language: &Language) -> &[SymbolId] {
    &shapes(language).quote_ids
}

pub(in crate::parse) fn quote_terminal(language: &Language, symbol: SymbolId) -> bool {
    language.recovery_facts().is_quote(symbol)
}

pub(in crate::parse) fn shown_named(language: &Language, symbol: SymbolId) -> bool {
    shapes(language)
        .shown_named
        .get(usize::from(symbol))
        .copied()
        .unwrap_or(false)
}

pub(in crate::parse) fn grouping_closer(language: &Language, symbol: SymbolId) -> bool {
    shapes(language)
        .closer_flag
        .get(usize::from(symbol))
        .copied()
        .unwrap_or(false)
}

pub(in crate::parse) fn is_terminal(language: &Language, symbol: SymbolId) -> bool {
    language
        .symbol(symbol)
        .is_some_and(|info| info.role == SymbolRole::Terminal)
}

fn left_recursive(language: &Language, symbol: SymbolId) -> bool {
    shapes(language)
        .left_recursive
        .get(usize::from(symbol))
        .copied()
        .unwrap_or(false)
}

pub(in crate::parse) fn paired_closer(
    language: &Language,
    opener: SymbolId,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<SymbolId> {
    if !permit(control, Phase::Recover, pos, 1) {
        return None;
    }
    shapes(language)
        .closer
        .get(usize::from(opener))
        .copied()
        .filter(|&closer| closer != NO_CLOSER)
}

pub(in crate::parse) fn started_repetition(
    language: &Language,
    boundary: SymbolId,
    pos: u32,
    control: Option<&dyn Control>,
) -> bool {
    language
        .symbol(boundary)
        .is_some_and(|info| info.role == SymbolRole::Auxiliary)
        && (left_recursive(language, boundary) || !permit(control, Phase::Recover, pos, 1))
}

fn productions_of(
    language: &Language,
    lhs: SymbolId,
) -> impl Iterator<Item = &ProductionInfo> {
    shapes(language)
        .by_lhs
        .get(usize::from(lhs))
        .map_or(&[][..], |ids| &ids[..])
        .iter()
        .filter_map(|&id| language.productions.get(id as usize))
}

pub(in crate::parse) fn has_longer_suffix(
    language: &Language,
    short: &ProductionInfo,
    pos: u32,
    control: Option<&dyn Control>,
) -> bool {
    let work = short
        .rhs
        .len()
        .saturating_add(short.children.len())
        .saturating_add(1);
    for longer in productions_of(language, short.lhs) {
        if !permit(control, Phase::Recover, pos, work) {
            return false;
        }
        if longer.rhs.len() > short.rhs.len()
            && longer.rhs.starts_with(&short.rhs)
            && longer.children.starts_with(&short.children)
        {
            return true;
        }
    }
    false
}

pub(in crate::parse) fn potential<'a>(
    language: &'a Language,
    state: StateId,
    control: Option<&dyn Control>,
    pos: u32,
) -> Option<&'a Potential> {
    let slot = shapes(language)
        .potential
        .get(usize::try_from(state).ok()?)?;
    if let Some(facts) = slot.get() {
        return Some(facts);
    }
    let mut reductions: Vec<Action> = Vec::new();
    for (_, cell) in language.table.action_cells(state) {
        if !permit(control, Phase::Recover, pos, cell.len()) {
            return None;
        }
        for act in cell {
            let alternatives = match *act {
                Action::Deferred { decision } => {
                    &crate::parse::deferred::plan(&language.deferred.plans, decision, control, pos)?
                        .actions[..]
                }
                _ => std::slice::from_ref(act),
            };
            if !permit(control, Phase::Recover, pos, alternatives.len()) {
                return None;
            }
            for &act in alternatives {
                push_unique_reduction(language, &mut reductions, act);
            }
        }
    }
    let _ = slot.set(Potential {
        reductions: reductions.into_boxed_slice(),
    });
    slot.get()
}

pub(in crate::parse) fn summarize(
    language: &Language,
    builder: &Builder,
    stack: &[Entry],
    control: Option<&dyn Control>,
) -> Option<Vec<State>> {
    stack
        .iter()
        .map(|entry| {
            let byte = if entry.node == NONE {
                0
            } else {
                builder.node(entry.node).start
            };
            if !permit(control, Phase::Recover, byte, 1) {
                return None;
            }
            let (start, end, cost, empty_end) = if entry.node == NONE {
                (0, 0, 0, None)
            } else {
                let raw = builder.node(entry.node);
                (
                    raw.start,
                    raw.end,
                    builder.error_weight(language, entry.node, control),
                    builder.empty_end(language, entry.node, control),
                )
            };
            if control.is_some_and(|c| c.failure().is_some()) {
                return None;
            }
            Some(State {
                state: entry.state,
                symbol: if entry.node == NONE {
                    END
                } else {
                    builder.node(entry.node).symbol
                },
                extra: entry.extra,
                start,
                end,
                cost,
                empty_end,
                has_error: entry.node != NONE
                    && (builder.node(entry.node).symbol == ERROR
                        || builder.node(entry.node).flags
                            & (crate::tree::FLAG_HAS_ERROR | crate::tree::FLAG_MISSING)
                            != 0),
            })
        })
        .collect()
}

fn locate_reduce_range(
    stack: &[State],
    base: usize,
    pos: u32,
    child_count: u16,
    control: Option<&dyn Control>,
) -> Option<(usize, usize)> {
    let mut end = stack.len();
    while end > base + 1 && stack[end - 1].extra {
        if !permit(control, Phase::Recover, pos, 1) {
            return None;
        }
        end -= 1;
    }
    let mut first = end;
    let mut remaining = usize::from(child_count);
    while remaining > 0 && first > base + 1 {
        if !permit(control, Phase::Recover, pos, 1) {
            return None;
        }
        first -= 1;
        if !stack[first].extra {
            remaining -= 1;
        }
    }
    if remaining != 0 || first == 0 {
        return None;
    }
    Some((first, end))
}

fn summarize_reduced_slice(
    _language: &Language,
    production: &ProductionInfo,
    slice: &[State],
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<(u32, bool, Option<u32>)> {
    let mut step = 0;
    let mut cost = 0_u32;
    let mut has_error = false;
    let mut empty_end = slice.is_empty().then_some(pos);
    for entry in slice {
        if !permit(control, Phase::Recover, entry.start, 1) {
            return None;
        }
        has_error |= entry.has_error;
        if entry.extra {
            continue;
        }
        empty_end = entry.empty_end;
        let child_cost = if production.children[step].alias.is_some() {
            1
        } else {
            entry.cost
        };
        cost = cost.saturating_add(child_cost);
        step += 1;
    }
    Some((cost, has_error, empty_end))
}

#[allow(clippy::too_many_lines)]
pub(in crate::parse) fn reduce(
    language: &Language,
    stack: &mut Vec<State>,
    base: usize,
    pos: u32,
    act: Action,
    control: Option<&dyn Control>,
) -> Option<()> {
    if !permit(control, Phase::Recover, pos, 1) {
        return None;
    }
    let Action::Reduce {
        production,
        child_count,
    } = act
    else {
        return None;
    };
    let production = language.productions.get(production as usize)?;
    if production.children.len() != usize::from(child_count) {
        return None;
    }
    let (first, end) = locate_reduce_range(stack, base, pos, child_count, control)?;
    let target = language
        .table
        .goto(stack[first - 1].state, production.lhs)?;
    let (start, end_byte) = if first == end {
        (pos, pos)
    } else {
        (stack[first].start, stack[end - 1].end)
    };
    let (mut cost, has_error, mut empty_end) =
        summarize_reduced_slice(language, production, &stack[first..end], pos, control)?;
    if language.is_visible(production.lhs) {
        cost = 1;
        if end_byte > start {
            empty_end = None;
        }
    }
    if !permit(
        control,
        Phase::Recover,
        pos,
        stack.len().saturating_sub(first),
    ) {
        return None;
    }
    drop(stack.drain(first..end));
    stack.insert(
        first,
        State {
            state: target,
            symbol: production.lhs,
            extra: false,
            start,
            end: end_byte,
            cost,
            has_error,
            empty_end,
        },
    );
    for extra in &mut stack[first + 1..] {
        if !permit(control, Phase::Recover, extra.start, 1) {
            return None;
        }
        extra.state = target;
    }
    Some(())
}

pub(in crate::parse) fn visible_nodes(
    language: &Language,
    act: Action,
    work: Work<'_>,
    pos: u32,
) -> Option<u32> {
    let Action::Reduce { production, .. } = act else {
        return Some(0);
    };
    let Some(production) = language.productions.get(production as usize) else {
        return Some(0);
    };
    let mut nodes = u32::from(language.is_visible(production.lhs));
    for step in 0..production.children.len() {
        work.tick(pos as usize)?;
        let hidden = production
            .rhs
            .get(step)
            .is_some_and(|&symbol| !language.is_visible(symbol));
        if hidden && production.children[step].alias.is_some() {
            nodes = nodes.saturating_add(1);
        }
    }
    Some(nodes)
}

pub(in crate::parse) fn lexical_reduction(
    language: &Language,
    stack: &[State],
    control: Option<&dyn Control>,
) -> Option<Action> {
    if !permit(control, Phase::Recover, stack.last()?.end, stack.len()) {
        return None;
    }
    let top = stack.iter().rfind(|entry| !entry.extra)?;
    if top.cost != 0
        || top.start == top.end
        || language.symbol(top.symbol)?.role != SymbolRole::Terminal
        || language.is_visible(top.symbol)
    {
        return None;
    }
    let mut result = None;
    for (_, actions) in language.table.action_cells(top.state) {
        for &act in actions {
            if !permit(control, Phase::Recover, top.end, 1) {
                return None;
            }
            if !matches!(act, Action::Reduce { child_count: 1, .. })
                || !node(language, act).is_some_and(|(lhs, _)| language.grammar_is_visible(lhs))
            {
                continue;
            }
            if result.is_some_and(|previous| !same_node(language, previous, act)) {
                return None;
            }
            result = Some(act);
        }
    }
    result
}

fn caller_end_reduction(
    language: &Language,
    state: StateId,
    public: PublicState,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Action> {
    let table = &language.table;
    if !table.actions(state, END).is_empty()
        || public == PublicState::ERROR
        || language.public_states.transition(public, END) != PublicState::ERROR
    {
        return None;
    }
    let (_, mode) = table.modes(state)?;
    let externals = table.valid_externals(mode)?;
    let origins = &language.public_states.origins;
    if !permit(control, Phase::Recover, pos, origins.len()) {
        return None;
    }
    let mut reduction = None;
    for (donor, &origin) in origins.iter().enumerate() {
        if origin != public {
            continue;
        }
        let donor = StateId::try_from(donor).ok()?;
        let actions = table.actions(donor, END);
        if actions.is_empty() {
            continue;
        }
        let (_, donor_mode) = table.modes(donor)?;
        if donor_mode != mode {
            if !permit(control, Phase::Recover, pos, externals.len()) {
                return None;
            }
            if table.valid_externals(donor_mode) != Some(externals) {
                continue;
            }
        }
        let &[act @ Action::Reduce { child_count: 1.., .. }] = actions else {
            return None;
        };
        if reduction.is_some_and(|previous| previous != act) {
            return None;
        }
        reduction = Some(act);
    }
    let reduction = reduction?;
    for (_, actions) in table.action_cells(state) {
        if !permit(control, Phase::Recover, pos, actions.len().saturating_add(1)) {
            return None;
        }
        if actions.contains(&reduction) {
            return Some(reduction);
        }
    }
    None
}

pub(in crate::parse) fn contextual_end_unit(
    language: &Language,
    state: StateId,
    caller: (StateId, PublicState),
    symbol: SymbolId,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<(Action, StateId, SymbolId)> {
    if !is_terminal(language, symbol)
        || language.is_named(symbol)
        || action(language, caller.0, symbol) != Some(Action::Shift { state, extra: false })
    {
        return None;
    }
    let facts = potential(language, state, control, pos)?;
    let [unit @ Action::Reduce { production, child_count: 1 }] = facts.reductions.as_ref() else {
        return None;
    };
    let rule = language.productions.get(*production as usize)?;
    if !transparent_unit(language, *unit) {
        return None;
    }
    let next = language.table.goto(caller.0, rule.lhs)?;
    let public = language.public_states.transition(caller.1, rule.lhs);
    let Action::Reduce { production, child_count: 1 } = action(language, next, END)
        .or_else(|| caller_end_reduction(language, next, public, pos, control))?
    else {
        return None;
    };
    let wrapper = language.productions.get(production as usize)?;
    (language.grammar_is_visible(wrapper.lhs)
        && language.is_named(wrapper.lhs)
        && wrapper.plain_step(0)
        && language.table.goto(caller.0, wrapper.lhs).is_some())
    .then_some((*unit, next, rule.lhs))
}

pub(in crate::parse) fn resume_lookahead(
    language: &Language,
    input: &mut Input<'_, '_, '_>,
    state: StateId,
    from: ProbeCursor,
    symbol: SymbolId,
) -> Option<SymbolId> {
    if action(language, state, symbol).is_some() {
        return Some(symbol);
    }
    if symbol != END || !input.quote_in_progress(from) {
        return None;
    }
    if !input.charge(Phase::Recover, from.pos, 1) {
        return None;
    }
    let probe = input.recovery_token(state, from)?;
    if probe.token.end != probe.token.start || probe.after.snapshot == from.snapshot {
        return None;
    }
    let external = language
        .symbol(probe.token.symbol)
        .is_some_and(|s| s.role == SymbolRole::External);
    if !external
        || !language.scanner.is_layout_continuation(probe.token.symbol)
        || action(language, state, probe.token.symbol).is_none()
    {
        return None;
    }
    Some(probe.token.symbol)
}

fn shifts_quote(language: &Language, state: StateId) -> bool {
    quote_symbols(language)
        .iter()
        .any(|&symbol| action(language, state, symbol).is_some())
}

pub(in crate::parse) fn error_leaf_symbol(
    language: &Language,
    input: &mut Input<'_, '_, '_>,
    state: StateId,
    unit: &Unit,
) -> SymbolId {
    if unit.extra || unit.token.symbol != ERROR {
        return unit.token.symbol;
    }
    if !input.charge(Phase::Recover, unit.token.start, 1) {
        return unit.token.symbol;
    }
    let from = ProbeCursor {
        pos: unit.token.start,
        snapshot: unit.after.snapshot,
    };
    let probe_state = if shifts_quote(language, state) { 0 } else { state };
    let Some(probe) = input.recovery_token(probe_state, from) else {
        return unit.token.symbol;
    };
    if probe.token.start == unit.token.start
        && probe.token.end == unit.token.end
        && language.is_visible(probe.token.symbol)
        && language.is_named(probe.token.symbol)
        && !quote_terminal(language, probe.token.symbol)
        && !language.scanner.recovery_fragment(probe.token.symbol, None, 0)
        && !language.lexer.string_token(probe.token.symbol)
        && action(language, state, probe.token.symbol).is_none()
    {
        probe.token.symbol
    } else {
        unit.token.symbol
    }
}

/// All paths consumed the same terminals after distinct callers shifted into one receiver.
pub(in crate::parse) fn shared_shift_suffix<I: Iterator<Item = State>>(
    paths: &mut [std::iter::Peekable<I>],
    fork: u32,
    mut admit: impl FnMut(StateId, SymbolId) -> bool,
    mut charge: impl FnMut(usize) -> bool,
) -> bool {
    if paths.len() < 2 {
        return false;
    }
    for _ in 0..WINDOW {
        if !charge(paths.len()) {
            return false;
        }
        let (mut shared, mut caller) = (None, None);
        let mut split = false;
        for path in &mut *paths {
            let Some(child) = path.next() else {
                return false;
            };
            let Some(parent) = path.peek() else {
                return false;
            };
            if child.extra
                || child.has_error
                || child.start < fork
                || child.start >= child.end
                || parent.extra
                || *shared.get_or_insert(child) != child
                || !admit(parent.state, child.symbol)
            {
                return false;
            }
            split |= *caller.get_or_insert(parent.state) != parent.state;
        }
        if split {
            return true;
        }
    }
    false
}
