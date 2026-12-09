//! Exact opaque-group summaries. A grammar wrapper, not a token spelling, names
//! a possible call. Its LR recognizer is compiled with recursive wrappers as
//! atoms. Every first return must reduce that wrapper, in one lexical mode;
//! otherwise this optimization is discarded. Mutually recursive proofs are
//! inductive because every call consumes a proved nonempty opener.

use super::{
    Analysis, Automaton, BTreeMap, BTreeSet, Budget, CompileError, Config, Edge, LrAction,
    MAX_CLOSURE, MAX_NODES, Node, PreparedGrammar, Refusal, Sequence, Stack, Sym, VecDeque,
};
use crate::grammar::SymKind;
use crate::parse::deferred::GroupOp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Call {
    pub(super) summary: u32,
    variable: Sym,
    mode: u32,
}

#[derive(Clone)]
struct Entry {
    variable: Sym,
    opener: Sym,
    // Every post-opener state that begins this wrapper. One opaque summary
    // serves them all: mutually recursive callers reach the same wrapper
    // through different shifted states, and the product can only suspend
    // into a single summary when their continuations reunite.
    roots: Vec<u32>,
    mode: u32,
}

#[derive(Default)]
pub(super) struct Groups {
    calls: BTreeMap<(u32, Sym), Call>,
    entries: Vec<Entry>,
    machines: BTreeMap<u32, Vec<Node>>,
    invalid: BTreeSet<u32>,
}

fn direct_shift(automaton: &Automaton, state: u32, symbol: Sym, budget: &Budget) -> Option<u32> {
    let row = automaton.states.get(state as usize)?;
    let actions = super::super::lookup(&row.actions, symbol, budget).ok()??;
    let [
        LrAction::Shift {
            state,
            extra: false,
        },
    ] = actions.as_slice()
    else {
        return None;
    };
    Some(*state)
}

fn shift(automaton: &Automaton, state: u32, symbol: Sym, budget: &Budget) -> Option<u32> {
    let actions = &automaton.states.get(state as usize)?.actions;
    let actions = super::super::lookup(actions, symbol, budget).ok()??;
    super::super::retain::<u32>(budget, actions.len()).ok()?;
    let targets = actions
        .iter()
        .filter_map(|a| match *a {
            LrAction::Shift {
                state,
                extra: false,
            } => Some(state),
            _ => None,
        })
        .collect::<BTreeSet<_>>();
    (targets.len() == 1)
        .then(|| targets.iter().next().copied())
        .flatten()
}

fn mode(automaton: &Automaton, state: u32, budget: &Budget) -> Option<(Vec<Sym>, Vec<Sym>)> {
    let row = automaton.states.get(state as usize)?;
    super::super::retain::<Sym>(budget, row.actions.len()).ok()?;
    super::super::retain::<Sym>(budget, row.reserved.len()).ok()?;
    Some((
        row.actions
            .iter()
            .filter(|(_, actions)| {
                actions
                    .iter()
                    .any(|a| !matches!(a, LrAction::Shift { extra: true, .. }))
            })
            .map(|e| e.0)
            .collect(),
        row.reserved.clone(),
    ))
}

fn collect_wrappers(
    grammar: &PreparedGrammar,
    lexical: &super::super::lexical::Nullable,
    budget: &Budget,
) -> Result<BTreeMap<Sym, Sym>, CompileError> {
    let mut wrappers = BTreeMap::new();
    for (variable, rule) in grammar.variables.iter().enumerate() {
        budget.work("resolve", rule.productions.len().max(1))?;
        let Some(first) = rule.productions.first() else {
            continue;
        };
        let Some(open) = first.steps.first().map(|s| s.symbol) else {
            continue;
        };
        let Some(close) = first.steps.last().map(|s| s.symbol) else {
            continue;
        };
        if open == close
            || !lexical.nonempty(open)
            || !lexical.nonempty(close)
            || rule.productions.iter().any(|p| {
                p.steps.len() < 2
                    || p.steps.first().map(|s| s.symbol) != Some(open)
                    || p.steps.last().map(|s| s.symbol) != Some(close)
            })
        {
            continue;
        }
        if let Ok(variable) = u16::try_from(variable) {
            super::super::retain::<(Sym, Sym)>(budget, 1)?;
            wrappers.insert(Sym::non_terminal(variable), open);
        }
    }
    Ok(wrappers)
}

fn collect_group_candidates(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    wrappers: &BTreeMap<Sym, Sym>,
    budget: &Budget,
) -> Result<BTreeMap<(Sym, u32), Vec<GroupCandidate>>, CompileError> {
    let mut candidates: BTreeMap<(Sym, u32), Vec<GroupCandidate>> = BTreeMap::new();
    for (source, row) in automaton.states.iter().enumerate() {
        let Ok(source) = u32::try_from(source) else {
            continue;
        };
        for &(variable, _) in &row.gotos {
            budget.work("resolve", 1)?;
            let Some(&open) = wrappers.get(&variable) else {
                continue;
            };
            let Some(shifted) = direct_shift(automaton, source, open, budget) else {
                continue;
            };
            let Some(completed) =
                collect_source_completions(grammar, automaton, source, variable, budget)?
            else {
                continue;
            };
            for end in completed {
                super::super::retain::<((Sym, u32), Vec<GroupCandidate>)>(budget, 1)?;
                super::super::retain::<GroupCandidate>(budget, 1)?;
                candidates
                    .entry((variable, shifted))
                    .or_default()
                    .push((source, open, end));
            }
        }
    }
    Ok(candidates)
}

fn collect_source_completions(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    source: u32,
    variable: Sym,
    budget: &Budget,
) -> Result<Option<Vec<u32>>, CompileError> {
    let productions = &grammar.variables[usize::from(variable.index)].productions;
    let mut completed = Vec::new();
    for (index, production) in productions.iter().enumerate() {
        let mut state = Some(source);
        for step in &production.steps {
            budget.work("resolve", 1)?;
            state = state.and_then(|s| advance_wrapper_step(automaton, s, step.symbol, budget));
        }
        if let Some(state) = state
            && state_reduces_production(automaton, state, variable.index, index, budget)?
        {
            super::super::retain::<u32>(budget, 1)?;
            completed.push(state);
        }
    }
    Ok((completed.len() == productions.len()).then_some(completed))
}

fn advance_wrapper_step(
    automaton: &Automaton,
    state: u32,
    symbol: Sym,
    budget: &Budget,
) -> Option<u32> {
    if symbol.kind == SymKind::NonTerminal {
        let row = automaton.states.get(state as usize)?;
        budget.work("resolve", row.gotos.len()).ok()?;
        row.gotos.iter().find(|e| e.0 == symbol).map(|e| e.1)
    } else {
        shift(automaton, state, symbol, budget)
    }
}

fn state_reduces_production(
    automaton: &Automaton,
    state: u32,
    variable: u16,
    index: usize,
    budget: &Budget,
) -> Result<bool, CompileError> {
    let Some(row) = automaton.states.get(state as usize) else {
        return Ok(false);
    };
    for (_, actions) in &row.actions {
        budget.work("resolve", actions.len().max(1))?;
    }
    Ok(row
        .actions
        .iter()
        .flat_map(|e| &e.1)
        .any(|a| match *a {
            LrAction::Reduce { production } => automaton
                .productions
                .get(production as usize)
                .is_some_and(|r| r.variable == variable && usize::from(r.index) == index),
            _ => false,
        }))
}

fn merge_group_candidates(
    automaton: &Automaton,
    candidates: BTreeMap<(Sym, u32), Vec<GroupCandidate>>,
    budget: &Budget,
) -> Result<BTreeMap<(Sym, Sym, u32), MergedGroup>, CompileError> {
    let mut merged: BTreeMap<(Sym, Sym, u32), MergedGroup> = BTreeMap::new();
    for ((variable, shifted), sources) in candidates {
        let Some(&(_, opener, end)) = sources.first() else {
            continue;
        };
        budget.check("resolve")?;
        let expected = mode(automaton, end, budget);
        if expected.is_none()
            || sources
                .iter()
                .any(|e| mode(automaton, e.2, budget) != expected)
        {
            continue;
        }
        super::super::retain::<((Sym, Sym, u32), MergedGroup)>(budget, 1)?;
        let entry = merged.entry((variable, opener, end)).or_default();
        super::super::retain::<u32>(budget, 1)?;
        entry.0.push(shifted);
        super::super::retain::<(u32, Sym)>(budget, sources.len())?;
        entry
            .1
            .extend(sources.iter().map(|&(source, open, _)| (source, open)));
    }
    Ok(merged)
}

type GroupCandidate = (u32, Sym, u32);
type MergedGroup = (Vec<u32>, Vec<(u32, Sym)>);

impl Groups {
    pub(super) fn new(
        grammar: &PreparedGrammar,
        automaton: &Automaton,
        lexical: &super::super::lexical::Nullable,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let wrappers = collect_wrappers(grammar, lexical, budget)?;
        let candidates = collect_group_candidates(grammar, automaton, &wrappers, budget)?;
        // Entries sharing a wrapper, opener and completion mode admit one
        // opaque summary with several post-opener roots. Separate summaries
        // per shifted state would force the product to expand mutually
        // recursive interiors concretely instead of suspending into the
        // shared group. Different completion modes stay separate entries.
        let merged = merge_group_candidates(automaton, candidates, budget)?;
        let mut out = Self::default();
        let mut ambiguous = BTreeSet::new();
        for ((variable, opener, end), (roots, sources)) in merged {
            let Ok(summary) = u32::try_from(out.entries.len()) else {
                break;
            };
            super::super::retain::<Entry>(budget, 1)?;
            out.entries.push(Entry {
                variable,
                opener,
                roots,
                mode: end,
            });
            let call = Call {
                summary,
                variable,
                mode: end,
            };
            for (source, open) in sources {
                let key = (source, open);
                if out.calls.get(&key).is_some_and(|c| c.variable != variable) {
                    super::super::retain::<(u32, Sym)>(budget, 1)?;
                    ambiguous.insert(key);
                }
                super::super::retain::<((u32, Sym), Call)>(budget, 1)?;
                out.calls.insert(key, call);
            }
        }
        for key in ambiguous {
            out.calls.remove(&key);
        }
        budget.check("resolve")?;
        Ok(out)
    }

    // A failed optimization never truncates a continuation set or admits a cell.
    fn ensure(&mut self, analysis: &Analysis<'_>, entry: u32) -> bool {
        if self.invalid.contains(&entry) {
            return false;
        }
        if self.machines.contains_key(&entry) {
            return true;
        }
        if analysis.retain::<u32>(1).is_err() {
            return false;
        }
        let mut queue = VecDeque::from([entry]);
        let mut built = BTreeMap::new();
        while let Some(id) = queue.pop_front() {
            if analysis.budget.check("resolve").is_err() {
                return false;
            }
            if built.contains_key(&id)
                || self.machines.contains_key(&id)
                || self.invalid.contains(&id)
            {
                continue;
            }
            let Some(spec) = self.entries.get(id as usize) else {
                return false;
            };
            if let Ok(nodes) = compile(analysis, spec, &self.calls) {
                for node in &nodes {
                    for edge in &node.edges {
                        if let GroupOp::Call { summary, .. } = edge.group {
                            if analysis.retain::<u32>(1).is_err() {
                                return false;
                            }
                            queue.push_back(summary);
                        }
                    }
                }
                if analysis.retain::<(u32, Vec<Node>)>(1).is_err() {
                    return false;
                }
                built.insert(id, nodes);
            } else {
                if analysis.retain::<u32>(1).is_err() {
                    return false;
                }
                self.invalid.insert(id);
            }
        }
        loop {
            if analysis
                .retain::<u32>(built.len().saturating_mul(2))
                .is_err()
            {
                return false;
            }
            for nodes in built.values() {
                for node in nodes {
                    if analysis.budget.work("resolve", node.edges.len()).is_err() {
                        return false;
                    }
                }
            }
            let bad = built.iter().filter_map(|(&id, nodes)| {
                (!self.invalid.contains(&id) && nodes.iter().flat_map(|n| &n.edges).any(|e|
                    matches!(e.group, GroupOp::Call { summary, .. } if self.invalid.contains(&summary))))
                    .then_some(id)
            }).collect::<Vec<_>>();
            if bad.is_empty() {
                break;
            }
            self.invalid.extend(bad);
        }
        for (id, nodes) in built {
            if !self.invalid.contains(&id) {
                if analysis.retain::<(u32, Vec<Node>)>(1).is_err() {
                    return false;
                }
                self.machines.insert(id, nodes);
            }
        }
        self.machines.contains_key(&entry)
    }

    pub(super) fn find(
        &mut self,
        analysis: &Analysis<'_>,
        configs: &[Config],
        token: Sym,
    ) -> Option<Call> {
        let first = configs.first()?;
        let call = *self.calls.get(&(first.stack.top(), token))?;
        if configs.iter().any(|c| {
            !c.pending
                || c.cursor != first.cursor
                || self.calls.get(&(c.stack.top(), token)) != Some(&call)
        }) || !self.ensure(analysis, call.summary)
        {
            return None;
        }
        Some(call)
    }

    pub(super) fn after_open(
        &mut self,
        analysis: &Analysis<'_>,
        configs: &[Config],
        token: Sym,
    ) -> Option<(Call, Vec<Config>)> {
        let (call, before) = unshift(analysis, configs, token, &self.calls)?;
        if !self.ensure(analysis, call.summary) {
            return None;
        }
        Some((call, summarize(analysis, &before, call)?))
    }

    pub(super) fn append(
        &self,
        nodes: &mut Vec<Node>,
        analysis: &Analysis<'_>,
    ) -> Result<bool, Refusal> {
        let mut needed = BTreeSet::new();
        for node in nodes.iter() {
            analysis.retain::<u32>(node.edges.len())?;
        }
        let mut work = nodes
            .iter()
            .flat_map(|n| &n.edges)
            .filter_map(|e| match e.group {
                GroupOp::Call { summary, .. } => Some(summary),
                _ => None,
            })
            .collect::<VecDeque<_>>();
        while let Some(id) = work.pop_front() {
            analysis.retain::<u32>(1)?;
            if !needed.insert(id) {
                continue;
            }
            let body = self.machines.get(&id).ok_or("missing proved group body")?;
            for node in body {
                analysis.retain::<u32>(node.edges.len())?;
            }
            work.extend(
                body.iter()
                    .flat_map(|n| &n.edges)
                    .filter_map(|e| match e.group {
                        GroupOp::Call { summary, .. } => Some(summary),
                        _ => None,
                    }),
            );
        }
        let mut offsets = BTreeMap::new();
        let mut count = nodes.len();
        for &id in &needed {
            analysis.retain::<(u32, u32)>(1)?;
            offsets.insert(id, u32::try_from(count).map_err(|_| "group node overflow")?);
            count = count
                .checked_add(self.machines[&id].len())
                .ok_or("group node overflow")?;
        }
        for node in nodes.iter_mut() {
            for edge in &mut node.edges {
                if let GroupOp::Call { summary, .. } = edge.group {
                    edge.target = offsets[&summary];
                }
            }
        }
        for &id in &needed {
            let offset = offsets[&id];
            analysis.retain::<Node>(self.machines[&id].len())?;
            for node in &self.machines[&id] {
                analysis.retain::<Sym>(node.alphabet.len() + node.reserved.len())?;
                analysis.retain::<Edge>(node.edges.len())?;
                for edge in &node.edges {
                    analysis.retain::<u16>(edge.cursors.len())?;
                }
            }
            for mut node in self.machines[&id].clone() {
                for edge in &mut node.edges {
                    match &mut edge.group {
                        GroupOp::None => {
                            edge.target += offset;
                        }
                        GroupOp::Call { return_to, summary } => {
                            *return_to += offset;
                            edge.target = offsets[summary];
                        }
                        GroupOp::Return => {}
                    }
                }
                nodes.push(node);
            }
        }
        Ok(!needed.is_empty())
    }
}

pub(super) fn summarize(
    analysis: &Analysis<'_>,
    configs: &[Config],
    call: Call,
) -> Option<Vec<Config>> {
    analysis.retain::<Config>(configs.len()).ok()?;
    configs
        .iter()
        .map(|c| {
            let target = analysis
                .automaton
                .states
                .get(c.stack.top() as usize)?
                .gotos
                .iter()
                .find(|e| e.0 == call.variable)?
                .1;
            let mut next = c.clone();
            let roots = analysis.roots(call.variable);
            analysis
                .push(&mut next.stack.tail, (call.variable, target, roots))
                .ok()?;
            next.forest = next
                .forest
                .zip(roots)
                .and_then(|(forest, roots)| forest.checked_add(i64::from(roots)));
            next.lookahead = Some(call.mode);
            Some(next)
        })
        .collect()
}

// A macro has no caller stack. Any reduction crossing its sentinel is a failed
// proof, including a different wrapper with the same opener. Its concrete local
// stacks exist only here at compilation, never in the language file or runtime.
fn advance(
    analysis: &Analysis<'_>,
    configs: &[Config],
    token: Sym,
    entry: &Entry,
) -> Result<(Vec<Config>, bool), Refusal> {
    analysis.retain::<Config>(configs.len())?;
    let mut queue = VecDeque::from(configs.to_vec());
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut returned = false;
    // Families share one opaque body only while they agree on every token:
    // each live family must advance, return or die together. A lone return
    // or a silent death would accept a shape one family rejects.
    let live: BTreeSet<u32> = configs.iter().map(|c| c.domain).collect();
    analysis.retain::<u32>(live.len())?;
    let mut returned_domains = BTreeSet::new();
    while let Some(mut config) = queue.pop_front() {
        analysis.retain::<Stack>(1)?;
        config.score = 0;
        if !seen.insert(config.stack.clone()) {
            continue;
        }
        if seen.len() > MAX_CLOSURE {
            return Err("group reduction closure is not finite".into());
        }
        let Some(row) = analysis.automaton.states.get(config.stack.top() as usize) else {
            return Err("group has no local state".into());
        };
        let Some(actions) = super::super::lookup(&row.actions, token, &analysis.budget)? else {
            continue;
        };
        for &action in actions {
            if matches!(action, LrAction::Shift { extra: true, .. }) {
                continue;
            }
            if let LrAction::Reduce { production } = action {
                let (reference, p) = analysis.production(production)?;
                if p.steps.len() >= config.stack.tail.len() {
                    if p.steps.len() != config.stack.tail.len()
                        || reference.variable != entry.variable.index
                        || p.steps
                            .iter()
                            .rev()
                            .zip(config.stack.tail.rev_values())
                            .any(|(a, b)| a.symbol != b.0)
                        || mode(
                            analysis.automaton,
                            config.lookahead.unwrap_or_else(|| config.stack.top()),
                            &analysis.budget,
                        ) != mode(analysis.automaton, entry.mode, &analysis.budget)
                    {
                        return Err("group has a non-neutral first return".into());
                    }
                    returned = true;
                    analysis.retain::<u32>(1)?;
                    returned_domains.insert(config.domain);
                    continue;
                }
            }
            if matches!(action, LrAction::Accept | LrAction::Deferred { .. }) {
                return Err("group escapes without a wrapper reduction".into());
            }
            let (next, consumed) = analysis.act(&config, action, token)?;
            analysis.retain::<Config>(next.len())?;
            if consumed {
                out.extend(next);
            } else {
                queue.extend(next);
            }
        }
    }
    if returned && !out.is_empty() {
        return Err("group completion has unequal token spans".into());
    }
    if returned {
        if returned_domains != live {
            return Err("merged group roots complete on different token spans".into());
        }
    } else if !out.is_empty() {
        let survived: BTreeSet<u32> = out.iter().map(|c| c.domain).collect();
        analysis.retain::<u32>(survived.len())?;
        if survived != live {
            return Err("merged group roots diverge within a token span".into());
        }
    }
    for c in &mut out {
        c.score = 0;
    }
    out.sort();
    out.dedup();
    Ok((out, returned))
}

fn unshift(
    analysis: &Analysis<'_>,
    configs: &[Config],
    token: Sym,
    calls: &BTreeMap<(u32, Sym), Call>,
) -> Option<(Call, Vec<Config>)> {
    if configs.is_empty() {
        return None;
    }
    analysis.retain::<Config>(configs.len()).ok()?;
    let mut before = configs.to_vec();
    for c in &mut before {
        if c.lookahead.is_some() || c.stack.tail.last()?.0 != token {
            return None;
        }
        let roots = c.stack.tail.last()?.2;
        analysis.pop(&mut c.stack.tail).ok()?;
        c.forest = c
            .forest
            .zip(roots)
            .and_then(|(forest, roots)| forest.checked_sub(i64::from(roots)));
    }
    let call = *calls.get(&(before[0].stack.top(), token))?;
    if before
        .iter()
        .any(|c| calls.get(&(c.stack.top(), token)) != Some(&call))
    {
        return None;
    }
    Some((call, before))
}

#[allow(clippy::too_many_lines)]
fn compile(
    analysis: &Analysis<'_>,
    entry: &Entry,
    calls: &BTreeMap<(u32, Sym), Call>,
) -> Result<Vec<Node>, Refusal> {
    analysis.retain::<Config>(2)?;
    analysis.retain::<Vec<Config>>(3)?;
    // One root configuration per post-opener state. The domain tags the
    // family each configuration descends from, so the shared body can
    // require every family to advance, return or die together on each
    // token instead of silently accepting a shape one family rejects.
    let mut root = Vec::new();
    for (index, shifted) in entry.roots.iter().enumerate() {
        let mut tail = Sequence::default();
        analysis.push(
            &mut tail,
            (entry.opener, *shifted, analysis.roots(entry.opener)),
        )?;
        let domain = u32::try_from(index).map_err(|_| "too many merged group roots")?;
        analysis.retain::<Config>(1)?;
        root.push(Config {
            origin: 0,
            order: None,
            domain,
            stack: Stack {
                base: u32::MAX,
                tail,
                history: Sequence::default(),
            },
            score: 0,
            forest: None,
            accepted: false,
            cursor: 0,
            pending: true,
            lookahead: None,
            trail: 0,
            slot: Vec::new(),
            joined: 0,
            walk: Sequence::default(),
        });
    }
    root.sort();
    root.dedup();
    let mut keys = BTreeMap::from([(root.clone(), 0u32)]);
    let mut work = VecDeque::from([root]);
    let mut nodes = Vec::new();
    let mut exits = false;
    while let Some(configs) = work.pop_front() {
        analysis.retain::<Node>(1)?;
        let alphabet = analysis.alphabet(&configs[0])?;
        let reserved = analysis.reserved(&configs[0])?;
        for c in &configs {
            if analysis.alphabet(c)? != alphabet || analysis.reserved(c)? != reserved {
                return Err("group interior has distinct lexical readings".into());
            }
        }
        if alphabet.iter().any(|s| analysis.extra_tokens.contains(s)) {
            return Err("group interior has distinct lexical readings".into());
        }
        let mut edges = Vec::new();
        for &token in alphabet {
            let mut call = calls
                .get(&(configs[0].stack.top(), token))
                .copied()
                .filter(|call| {
                    configs
                        .iter()
                        .all(|c| calls.get(&(c.stack.top(), token)) == Some(call))
                });
            let (mut next, returned) = if let Some(call) = call {
                (
                    summarize(analysis, &configs, call).ok_or("missing group goto")?,
                    false,
                )
            } else {
                advance(analysis, &configs, token, entry)?
            };
            if call.is_none() && !returned
                && let Some((found, before)) = unshift(analysis, &next, token, calls) {
                    next = summarize(analysis, &before, found)
                        .ok_or("missing post-open group goto")?;
                    call = Some(found);
                }
            if next.is_empty() && !returned {
                continue;
            }
            for c in &mut next {
                c.score = 0;
                c.trail = 0;
                c.walk = Sequence::default();
                c.slot.clear();
            }
            next.sort();
            next.dedup();
            let target = if returned {
                exits = true;
                0
            } else if let Some(&id) = keys.get(&next) {
                id
            } else {
                if keys.len() >= MAX_NODES {
                    return Err("group local DFA is not finite".into());
                }

                let id = u32::try_from(keys.len()).map_err(|_| "group node overflow")?;
                analysis.retain::<Config>(next.len())?;
                analysis.retain::<(Vec<Config>, u32)>(1)?;
                analysis.retain::<Vec<Config>>(1)?;
                keys.insert(next.clone(), id);
                work.push_back(next);
                id
            };
            for reuse in [None, Some(0)] {
                if reuse.is_some() && analysis.lexical.nonempty(token) {
                    continue;
                }
                let group = if returned {
                    GroupOp::Return
                } else if let Some(call) = call {
                    GroupOp::Call {
                        return_to: target,
                        summary: call.summary,
                    }
                } else {
                    GroupOp::None
                };
                analysis.retain::<Edge>(1)?;
                analysis.retain::<u16>(1)?;
                edges.push(Edge {
                    token: Some(token),
                    reuse,
                    target: call.map_or(target, |c| c.summary),
                    cursors: vec![u16::from(!(returned || reuse.is_some()))],
                    round_end: true,
                    group,
                });
            }
        }
        analysis.retain::<Sym>(alphabet.len() + reserved.len())?;
        nodes.push(Node {
            alphabet: alphabet.iter().copied().collect(),
            reserved: reserved.iter().copied().collect(),
            cursor: 0,
            edges,
            winner: None,
        });
    }
    if !exits {
        return Err("group has no finite completion witness".into());
    }
    Ok(nodes)
}
