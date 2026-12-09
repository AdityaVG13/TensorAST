//! Ordered child admissibility is a CFG/finite-state intersection, not a list
//! of node-type exceptions. Hidden productions form the CFG; a query prefix is
//! a monotone finite automaton that may skip siblings. A finite fixed point
//! handles recursive repeat helpers without unrolling or a depth cutoff.
use super::types::{
    CaptureQuantifier, ChildStep, Expr, Item2, Plan, QueryPredicate, QueryPredicateArg, Selector,
    Sequence, Step,
};
use crate::language::{ERROR, MAX_IDS, SymbolRole};
use crate::{FieldId, Language, SymbolId};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;

const MAX_STRUCTURE_STEPS: usize = 256;

struct Atom<'a> {
    step: &'a Step,
    field: Option<FieldId>,
}
impl Atom<'_> {
    fn accepts(&self, language: &Language, symbol: SymbolId, field: FieldId) -> bool {
        (self.field.is_none() || self.field == Some(field))
            && self.step.expr.accepts(symbol, language)
    }
}

// A positive prefix program: groups compose sibling constraints and the first
// syntactic alternative supplies the parent-sequence witness, as observed in
// native compile diagnostics. Parser::structure still checks the node bodies in
// every alternative independently. Optional quantifiers cannot legalize an
// impossible atom by omitting it. States remain in topological order (`i -> i+1`);
// no grammar derivations are enumerated.
struct Prefix<'a> {
    atoms: Vec<Atom<'a>>,
    required: Vec<(usize, usize)>,
}
impl<'a> Prefix<'a> {
    fn sequence(&mut self, steps: &'a [Step], field: Option<FieldId>, origin: usize) {
        for (index, step) in steps.iter().enumerate() {
            self.step(
                step,
                if index == 0 { field } else { None },
                if index == 0 { origin } else { step.offset },
            );
        }
    }
    fn step(&mut self, step: &'a Step, field: Option<FieldId>, origin: usize) {
        let field = step.field.or(field);
        match &step.expr {
            Expr::Node(..) => {
                self.atoms.push(Atom { step, field });
                self.required.push((self.atoms.len(), origin));
            }
            Expr::Group(sequence) => self.sequence(&sequence.steps, field, origin),
            Expr::Alternation(alternatives) => self.step(&alternatives[0], field, origin),
        }
    }
}

pub(crate) struct QueryStructureIndex {
    is_nonterminal: Box<[bool]>,
    productions_by_lhs: Box<[Box<[usize]>]>,
    extras: Box<[SymbolId]>,
    canon: Box<[SymbolId]>,
    visible_sources: VisibleSources,
}

impl QueryStructureIndex {
    fn new(language: &Language) -> Self {
        let symbols = language.symbols.len().min(MAX_IDS);
        let lhs_count = language
            .productions
            .iter()
            .map(|p| usize::from(p.lhs) + 1)
            .max()
            .unwrap_or(0)
            .max(symbols);
        let mut by_lhs = vec![Vec::new(); lhs_count];
        let mut used = vec![false; symbols];
        for (id, production) in language.productions.iter().enumerate() {
            by_lhs[usize::from(production.lhs)].push(id);
            for &symbol in &production.rhs {
                if let Some(used) = used.get_mut(usize::from(symbol)) {
                    *used = true;
                }
            }
        }
        let extras = language
            .symbols
            .iter()
            .zip(used)
            .enumerate()
            .filter(|(_, (info, used))| {
                !used && info.visible && matches!(info.role, SymbolRole::Terminal | SymbolRole::External)
            })
            .filter_map(|(id, _)| SymbolId::try_from(id).ok())
            .collect();
        Self {
            is_nonterminal: by_lhs.iter().map(|ids| !ids.is_empty()).collect(),
            productions_by_lhs: by_lhs.into_iter().map(Vec::into_boxed_slice).collect(),
            extras,
            canon: canon(language),
            visible_sources: VisibleSources::new(language, symbols),
        }
    }

    fn is_nonterminal(&self, symbol: SymbolId) -> bool {
        self.is_nonterminal.get(usize::from(symbol)).copied().unwrap_or(false)
    }

    fn for_lhs(&self, symbol: SymbolId) -> &[usize] {
        self.productions_by_lhs.get(usize::from(symbol)).map_or(&[], Box::as_ref)
    }

    fn productions(&self, symbol: SymbolId) -> Cow<'_, [usize]> {
        let Some(group) = self.visible_sources.group(symbol) else {
            return Cow::Borrowed(self.for_lhs(symbol));
        };
        let sources = &self.visible_sources.sources[group];
        if sources.is_empty() || sources.as_slice() == [symbol] {
            return Cow::Borrowed(self.for_lhs(symbol));
        }
        let mut ids: Vec<_> = sources
            .iter()
            .copied()
            .chain(std::iter::once(symbol))
            .flat_map(|source| self.for_lhs(source).iter().copied())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        Cow::Owned(ids)
    }
}

struct VisibleSources {
    by_symbol: Box<[Option<usize>]>,
    sources: Vec<Vec<SymbolId>>,
    error: usize,
}

impl VisibleSources {
    fn new(language: &Language, count: usize) -> Self {
        let mut kinds = HashMap::new();
        let mut add_kind = |symbol| {
            let next = kinds.len();
            *kinds.entry((language.symbol_name(symbol), language.is_named(symbol))).or_insert(next)
        };
        let error = add_kind(ERROR);
        let by_symbol = (0..count)
            .filter_map(|id| SymbolId::try_from(id).ok())
            .map(|symbol| language.is_visible(symbol).then(|| add_kind(symbol)))
            .collect();
        let mut visible = Self {
            by_symbol,
            sources: vec![Vec::new(); kinds.len()],
            error,
        };
        for (symbol, group) in (0..count)
            .filter_map(|id| SymbolId::try_from(id).ok())
            .zip(visible.by_symbol.iter().copied())
        {
            if let Some(group) = group {
                visible.sources[group].push(symbol);
            }
        }
        let mut aliases = HashSet::new();
        for production in &language.productions {
            for (&source, child) in production.rhs.iter().zip(production.children.iter()) {
                if let Some(group) = child.alias.and_then(|alias| visible.group(alias))
                    && visible.by_symbol.get(usize::from(source)).copied().flatten() != Some(group)
                    && aliases.insert((group, source))
                {
                    visible.sources[group].push(source);
                }
            }
        }
        visible
    }

    fn group(&self, symbol: SymbolId) -> Option<usize> {
        if symbol == ERROR {
            Some(self.error)
        } else {
            self.by_symbol.get(usize::from(symbol)).copied().flatten()
        }
    }
}

fn canon(language: &Language) -> Box<[SymbolId]> {
    let mut first = HashMap::new();
    language
        .symbols
        .iter()
        .enumerate()
        .map(|(id, info)| {
            let id = SymbolId::try_from(id).unwrap_or(SymbolId::MAX);
            *first.entry((&*info.name, info.named)).or_insert(id)
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Item {
    Visible(Item2),
    Hidden(usize),
}

#[derive(Default)]
struct Context {
    key: (SymbolId, FieldId),
    alternatives: Vec<Vec<Item>>,
    parents: Vec<usize>,
    auxiliary: bool,
}

type Items = Rc<[Item2]>;
type Edge = (Items, bool);

pub(super) struct Graph<'a> {
    language: &'a Language,
    index: &'a QueryStructureIndex,
    ids: HashMap<(SymbolId, FieldId), usize>,
    contexts: Vec<Context>,
    items: Vec<Items>,
    edges: [Vec<Edge>; 2],
    non_local_roots: Option<Vec<usize>>,
}

impl<'a> Graph<'a> {
    pub(super) fn new(language: &'a Language) -> Self {
        Self {
            language,
            index: language.derived.5.get_or_init(|| Box::new(QueryStructureIndex::new(language))),
            ids: HashMap::new(),
            contexts: Vec::new(),
            items: Vec::new(),
            edges: std::array::from_fn(|_| Vec::new()),
            non_local_roots: None,
        }
    }

    pub(super) fn canonical_symbols(&self) -> &[SymbolId] {
        &self.index.canon
    }

    fn add_context(&mut self, symbol: SymbolId, field: FieldId) -> usize {
        let key = (symbol, field);
        *self.ids.entry(key).or_insert_with(|| {
            let id = self.contexts.len();
            let auxiliary = self.language.symbol(symbol).is_some_and(|info| info.role == SymbolRole::Auxiliary);
            self.contexts.push(Context { key, auxiliary, ..Context::default() });
            id
        })
    }

    fn intern(&mut self, symbol: SymbolId, inherited: FieldId) -> usize {
        let mut id = self.contexts.len();
        let root = self.add_context(symbol, inherited);
        let index = self.index;
        while id < self.contexts.len() {
            let (symbol, inherited) = self.contexts[id].key;
            let alternatives = index.productions(symbol).iter().map(|&production| {
                self.alternative(id, inherited, production)
            }).collect();
            self.contexts[id].alternatives = alternatives;
            id += 1;
        }
        root
    }

    fn alternative(&mut self, parent: usize, inherited: FieldId, production: usize) -> Vec<Item> {
        let language = self.language;
        let production = &language.productions[production];
        production.rhs.iter().zip(production.children.iter()).filter_map(|(&source, info)| {
            let symbol = info.alias.unwrap_or(source);
            let field = if info.field == 0 { inherited } else { info.field };
            if language.is_visible(symbol) {
                Some(Item::Visible((symbol, field)))
            } else if self.index.is_nonterminal(symbol) {
                let child = self.add_context(symbol, field);
                self.contexts[child].parents.push(parent);
                Some(Item::Hidden(child))
            } else {
                None
            }
        }).collect()
    }

    pub(super) fn invalid_prefix(&mut self, parent: SymbolId, steps: &[Step]) -> Option<usize> {
        let mut prefix = Prefix { atoms: Vec::new(), required: Vec::new() };
        prefix.sequence(steps, None, steps.first()?.offset);
        let root = self.intern(parent, 0);
        if self.contexts[root].alternatives.is_empty() {
            return prefix.required.first().map(|&(_, offset)| offset);
        }
        let language = self.language;
        let extras = &self.index.extras;
        let window = prefix.atoms.len().min(MAX_STRUCTURE_STEPS);
        let atoms = &prefix.atoms[..window];
        let reach = PrefixReach::new(atoms, language, extras).solve(self, root);
        if let Some(&(_, offset)) = prefix.required[..window]
            .iter().find(|&&(end, _)| reach == usize::MAX || end > reach)
        {
            return Some(offset);
        }
        if prefix.atoms.len() > window {
            let items = self.items(root);
            for (atom, &(_, offset)) in prefix.atoms[window..].iter().zip(&prefix.required[window..]) {
                if !items.iter().any(|&(symbol, field)| atom.accepts(language, symbol, field))
                    && !extras.iter().any(|&symbol| atom.accepts(language, symbol, 0))
                {
                    return Some(offset);
                }
            }
        }
        None
    }
}

struct Scope {
    ids: Vec<usize>,
    rows: Vec<usize>,
}

impl Scope {
    fn reachable(graph: &Graph<'_>, roots: impl IntoIterator<Item = usize>) -> Self {
        let mut scope = Self { ids: Vec::new(), rows: vec![usize::MAX; graph.contexts.len()] };
        for root in roots {
            scope.include(root);
        }
        let mut next = 0;
        while let Some(&id) = scope.ids.get(next) {
            for item in graph.contexts[id].alternatives.iter().flatten() {
                if let Item::Hidden(child) = *item {
                    scope.include(child);
                }
            }
            next += 1;
        }
        scope
    }

    fn include(&mut self, id: usize) {
        if self.rows[id] == usize::MAX {
            self.rows[id] = self.ids.len();
            self.ids.push(id);
        }
    }

    fn solve(&self, graph: &Graph<'_>, update: impl FnMut(usize, &Context) -> bool) {
        propagate(
            self.ids.len(),
            |row| &graph.contexts[self.ids[row]],
            |id| self.rows.get(id).copied(),
            update,
        );
    }
}

fn propagate<'g>(
    len: usize,
    context: impl Fn(usize) -> &'g Context,
    row_of: impl Fn(usize) -> Option<usize>,
    mut update: impl FnMut(usize, &Context) -> bool,
) {
    let mut pending = vec![true; len];
    let mut queue: VecDeque<_> = (0..len).rev().collect();
    while let Some(row) = queue.pop_front() {
        pending[row] = false;
        let context = context(row);
        if update(row, context) {
            for &parent in &context.parents {
                if let Some(row) = row_of(parent)
                    && let Some(queued) = pending.get_mut(row)
                    && !*queued
                {
                    *queued = true;
                    queue.push_back(row);
                }
            }
        }
    }
}

struct PrefixReach<'a, 's> {
    atoms: &'a [Atom<'s>],
    language: &'a Language,
    close_to: Vec<usize>,
}

impl<'a, 's> PrefixReach<'a, 's> {
    fn new(atoms: &'a [Atom<'s>], language: &'a Language, extras: &[SymbolId]) -> Self {
        let mut close_to = vec![atoms.len(); atoms.len() + 1];
        for (i, atom) in atoms.iter().enumerate().rev() {
            close_to[i] = if extras.iter().any(|&symbol| atom.accepts(language, symbol, 0)) {
                close_to[i + 1]
            } else {
                i
            };
        }
        Self { atoms, language, close_to }
    }

    fn solve(&self, graph: &Graph<'_>, root: usize) -> usize {
        let scope = Scope::reachable(graph, [root]);
        let width = self.close_to.len();
        let mut reach = vec![usize::MAX; scope.ids.len() * width];
        scope.solve(graph, |row, context| {
            let mut changed = false;
            for alternative in &context.alternatives {
                for start in 0..width {
                    if let Some(hi) = self.advance(alternative, start, &reach, &scope) {
                        let best = &mut reach[row * width + start];
                        if *best == usize::MAX || hi > *best {
                            *best = hi;
                            changed = true;
                        }
                    }
                }
            }
            changed
        });
        reach[0]
    }

    fn advance(&self, alternative: &[Item], start: usize, reach: &[usize], scope: &Scope) -> Option<usize> {
        let width = self.close_to.len();
        let mut hi = self.close_to[start];
        for item in alternative {
            match *item {
                Item::Visible((symbol, field)) => {
                    if self.atoms.get(hi).is_some_and(|atom| atom.accepts(self.language, symbol, field)) {
                        hi = self.close_to[hi + 1];
                    }
                }
                Item::Hidden(child) => {
                    let base = scope.rows[child] * width;
                    let best = reach[base + start..=base + hi]
                        .iter().copied().filter(|&end| end != usize::MAX).max()?;
                    hi = self.close_to[best];
                }
            }
        }
        Some(hi)
    }
}

fn extend(set: &mut BTreeSet<Item2>, items: impl IntoIterator<Item = Item2>) -> bool {
    let before = set.len();
    set.extend(items);
    set.len() != before
}

fn union(sets: &mut [BTreeSet<Item2>], row: usize, child: usize) -> bool {
    let Ok([set, other]) = sets.get_disjoint_mut([row, child]) else {
        return false;
    };
    extend(set, other.iter().copied())
}

impl Graph<'_> {
    fn solve_new(&self, start: usize, update: impl FnMut(usize, &Context) -> bool) {
        propagate(self.contexts.len() - start, |row| &self.contexts[start + row], |id| id.checked_sub(start), update);
    }

    fn prepare_items(&mut self) {
        let start = self.items.len();
        let mut sets = vec![BTreeSet::new(); self.contexts.len() - start];
        self.solve_new(start, |row, context| {
            let mut changed = false;
            for item in context.alternatives.iter().flatten() {
                changed |= match *item {
                    Item::Visible(item) => sets[row].insert(item),
                    Item::Hidden(child) if child < start => extend(&mut sets[row], self.items[child].iter().copied()),
                    Item::Hidden(child) => union(&mut sets, row, child - start),
                };
            }
            changed
        });
        self.items.extend(sets.into_iter().map(|set| set.into_iter().collect::<Items>()));
    }

    fn items(&mut self, root: usize) -> Items {
        if root >= self.items.len() {
            self.prepare_items();
        }
        Rc::clone(&self.items[root])
    }

    fn contains(&self, scope: &Scope, accept: &impl Fn(Item2) -> bool) -> Vec<bool> {
        let mut value = vec![false; scope.ids.len()];
        scope.solve(self, |row, context| {
            if value[row] {
                return false;
            }
            value[row] = context.alternatives.iter().flatten().any(|item| match *item {
                Item::Visible(item) => accept(item),
                Item::Hidden(child) => value[scope.rows[child]],
            });
            value[row]
        });
        value
    }

    fn edges(&mut self, root: usize, last: bool) -> Edge {
        let direction = usize::from(last);
        let cached = &self.edges[direction];
        let start = cached.len();
        if root >= start {
            let count = self.contexts.len() - start;
            let mut sets = vec![BTreeSet::new(); count];
            let mut bare = vec![false; count];
            self.solve_new(start, |row, context| {
                let mut changed = false;
                for alternative in &context.alternatives {
                    let mut items = alternative.iter();
                    let mut empty = true;
                    while let Some(item) = if last { items.next_back() } else { items.next() } {
                        empty = match *item {
                            Item::Visible(item) if self.language.is_named(item.0) => {
                                changed |= sets[row].insert(item);
                                false
                            }
                            Item::Visible(_) => true,
                            Item::Hidden(child) if child < start => {
                                changed |= extend(&mut sets[row], cached[child].0.iter().copied());
                                cached[child].1
                            }
                            Item::Hidden(child) => {
                                changed |= union(&mut sets, row, child - start);
                                bare[child - start]
                            }
                        };
                        if !empty {
                            break;
                        }
                    }
                    if empty && !bare[row] {
                        bare[row] = true;
                        changed = true;
                    }
                }
                changed
            });
            self.edges[direction].extend(sets.into_iter().zip(bare).map(|(set, bare)| (set.into_iter().collect(), bare)));
        }
        self.edges[direction][root].clone()
    }

    fn live(&self, scope: &Scope, accept: &impl Fn(Item2) -> bool) -> Vec<BTreeSet<Item2>> {
        let has = self.contains(scope, accept);
        let mut sets = vec![BTreeSet::new(); scope.ids.len()];
        scope.solve(self, |row, context| {
            let mut changed = false;
            for alternative in &context.alternatives {
                let mut later = false;
                for item in alternative.iter().rev() {
                    match *item {
                        Item::Visible(item) => {
                            if later {
                                changed |= sets[row].insert(item);
                            }
                            later |= accept(item);
                        }
                        Item::Hidden(child) => {
                            if later {
                                changed |= extend(&mut sets[row], self.items[child].iter().copied());
                            }
                            changed |= union(&mut sets, row, scope.rows[child]);
                            later |= has[scope.rows[child]];
                        }
                    }
                }
            }
            changed
        });
        sets
    }
}

fn node_ok<'s>(step: &'s Step, symbol: SymbolId, language: &Language) -> Option<&'s Sequence> {
    match &step.expr {
        Expr::Node(selector, inner, negated)
            if negated.is_empty()
                && !matches!(selector, Selector::Missing { .. })
                && step.expr.accepts(symbol, language) =>
        {
            Some(inner)
        }
        _ => None,
    }
}

/// Whether every derivation supplies the required children in order.
fn guaranteed(
    graph: &mut Graph<'_>,
    sequence: &Sequence,
    kind: SymbolId,
    depth: usize,
) -> bool {
    use CaptureQuantifier::{One, OneOrMore};
    if sequence.steps.is_empty() {
        return true;
    }
    if depth > 6
        || sequence.steps.len() > MAX_STRUCTURE_STEPS
        || sequence.steps.iter().enumerate().any(|(index, step)| {
            (step.anchor && index > 0) || !matches!(step.quant, One | OneOrMore)
        })
    {
        return false;
    }
    let language = graph.language;
    let root = graph.intern(kind, 0);
    let first = &sequence.steps[0];
    let last = &sequence.steps[sequence.steps.len() - 1];
    for (on, step, end) in [
        (first.anchor, first, false),
        (sequence.trailing_anchor, last, true),
    ] {
        if !on {
            continue;
        }
        let (edge, bare) = graph.edges(root, end);
        if bare || edge.is_empty() || step.quant != One {
            return false;
        }
        for &(symbol, field) in edge.iter() {
            if step.field.is_some_and(|f| f != field) {
                return false;
            }
            let Some(inner) = node_ok(step, symbol, language) else {
                return false;
            };
            if !guaranteed(graph, inner, symbol, depth + 1) {
                return false;
            }
        }
    }
    let candidates = graph.items(root);
    let mut accepted = Vec::new();
    for step in &sequence.steps {
        if let (Expr::Alternation(arms), true, One) = (&step.expr, depth > 0, step.quant)
            && arms
                .iter()
                .all(|arm| matches!(&arm.expr, Expr::Node(_, inner, _) if inner.steps.is_empty()))
        {
            continue;
        }
        let arms: Vec<_> = match &step.expr {
            Expr::Alternation(arms) => arms.iter()
                .filter(|arm| arm.field.is_none() && arm.quant == One && !arm.anchor)
                .collect(),
            _ => vec![step],
        };
        let mut ok = Vec::new();
        for &(symbol, field) in candidates.iter() {
            if step.field.is_none_or(|f| f == field)
                && arms.iter().any(|arm| {
                    node_ok(arm, symbol, language)
                        .is_some_and(|inner| guaranteed(graph, inner, symbol, depth + 1))
                })
            {
                ok.push((symbol, field));
            }
        }
        if ok.is_empty() {
            return false;
        }
        accepted.push(ok);
    }
    graph.progress(root, &accepted, Barrier::Repeat) == accepted.len()
}

/// Which auxiliary repetitions in a rule body stop [`Graph::progress`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Barrier {
    /// Every repetition helper (streaming order).
    Repeat,
    /// Only a helper that derives no visible item (definite steps).
    SilentRepeat,
}

struct Progress<'a, 'l> {
    accepted: &'a [Vec<Item2>],
    scope: Scope,
    graph: &'a Graph<'l>,
    barrier: Barrier,
}

impl Progress<'_, '_> {
    fn solve(&self) -> usize {
        let n = self.accepted.len();
        let width = n + 1;
        let mut values = vec![n; self.scope.ids.len() * width];
        let mut next = vec![n; width];
        self.scope.solve(self.graph, |row, context| {
            for (from, least) in next.iter_mut().enumerate() {
                *least = context.alternatives.iter()
                    .map(|alternative| self.advance(alternative, from, &values))
                    .min()
                    .unwrap_or(from);
            }
            let mut changed = false;
            for (current, &least) in values[row * width..][..width].iter_mut().zip(&next) {
                if least < *current {
                    *current = least;
                    changed = true;
                }
            }
            changed
        });
        values[0]
    }

    fn advance(&self, alternative: &[Item], from: usize, values: &[usize]) -> usize {
        let width = self.accepted.len() + 1;
        let mut at = from;
        for item in alternative {
            match *item {
                Item::Visible(item) => {
                    if self.accepted.get(at).is_some_and(|items| items.binary_search(&item).is_ok()) {
                        at += 1;
                    }
                }
                Item::Hidden(child) => {
                    at = values[self.scope.rows[child] * width + at];
                    if self.graph.contexts[child].auxiliary
                        && (self.barrier == Barrier::Repeat || self.graph.items[child].is_empty())
                    {
                        break;
                    }
                }
            }
        }
        at
    }
}

impl Graph<'_> {
    /// Least greedy progress across derivations, solved from above.
    fn progress(&mut self, root: usize, accepted: &[Vec<Item2>], barrier: Barrier) -> usize {
        if accepted.is_empty() {
            return 0;
        }
        if barrier == Barrier::SilentRepeat && root >= self.items.len() {
            self.prepare_items();
        }
        Progress {
            accepted,
            scope: Scope::reachable(self, [root]),
            graph: self,
            barrier,
        }.solve()
    }

    fn canonical_symbol(&self, symbol: SymbolId) -> SymbolId {
        self.index.canon.get(usize::from(symbol)).copied().unwrap_or(symbol)
    }

    fn canonical_items(&self, items: impl IntoIterator<Item = Item2>) -> Vec<Item2> {
        let mut out: Vec<_> = items.into_iter().map(|(s, f)| (self.canonical_symbol(s), f)).collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// A node step of one known kind: `(kind ...)` or `(supertype/kind ...)`.
fn kind_of(expr: &Expr) -> Option<(SymbolId, &Sequence)> {
    match expr {
        Expr::Node(
            Selector::Symbol(kind) | Selector::Super(_, Some(kind)),
            inner,
            _,
        ) if *kind != ERROR => Some((*kind, inner)),
        _ => None,
    }
}

fn child_steps(graph: &mut Graph<'_>, kind: SymbolId, sequence: &Sequence, depth: usize) -> Vec<ChildStep> {
    let mut out = Vec::new();
    if depth > 6 || sequence.steps.is_empty() || sequence.steps.len() > MAX_STRUCTURE_STEPS {
        return out;
    }
    let language = graph.language;
    let root = graph.intern(kind, 0);
    let items = graph.items(root);
    let scope = Scope::reachable(graph, [root]);
    for (index, child) in sequence.steps.iter().enumerate() {
        let accept = |(symbol, field): Item2| {
            child.field.is_none_or(|f| f == field) && child.expr.accepts(symbol, language)
        };
        let mut live = graph.live(&scope, &accept);
        let mut step = ChildStep {
            waits: !(child.anchor
                || index + 1 == sequence.steps.len()
                    && child.quant == CaptureQuantifier::One
                    && child.captures.is_empty()
                    && matches!(&child.expr, Expr::Node(_, body, _) if body.steps.is_empty())),
            anchor: child.anchor,
            field: child.field.is_some(),
            accepted: graph.canonical_items(items.iter().copied().filter(|&i| accept(i))),
            live: graph.canonical_items(std::mem::take(&mut live[0])),
            arms: Vec::new(),
        };
        let arms = match &child.expr {
            Expr::Alternation(arms) => arms.as_slice(),
            _ => std::slice::from_ref(child),
        };
        for arm in arms {
            if let Some((k, inner)) = kind_of(&arm.expr)
                && !inner.steps.is_empty()
            {
                let steps = child_steps(graph, k, inner, depth + 1);
                step.arms.push((graph.canonical_symbol(k), steps));
            }
        }
        out.push(step);
    }
    out
}

impl Graph<'_> {
    pub(super) fn non_local(&mut self, step: &Step) -> bool {
        if step.quant != CaptureQuantifier::One || step.anchor {
            return false;
        }
        let Expr::Group(sequence) = &step.expr else {
            return false;
        };
        if sequence.steps.len() < 2 {
            return false;
        }
        let language = self.language;
        if self.non_local_roots.is_none() {
            let roots = language.symbols.iter().enumerate().filter(|(_, info)| !info.visible && !info.named)
                .map(|(id, _)| self.intern(SymbolId::try_from(id).unwrap_or(SymbolId::MAX), 0))
                .collect();
            self.non_local_roots = Some(roots);
        }
        let scope = Scope::reachable(self, self.non_local_roots.iter().flatten().copied());
        self.prepare_items();
        let mut active: Vec<_> = scope.ids.iter().enumerate()
            .filter_map(|(row, &context)| (!self.contexts[context].alternatives.is_empty()).then_some(row))
            .collect();
        for child in &sequence.steps {
            if active.is_empty() {
                return false;
            }
            let live = self.live(&scope, &|(item, _)| child.expr.accepts(item, language));
            active.retain(|&row| !live[row].is_empty());
        }
        !active.is_empty()
    }
}

fn definite_requirements<'s>(steps: &'s [Step], force_first: bool, out: &mut Vec<&'s Step>) {
    for (index, step) in steps.iter().enumerate() {
        if !(matches!(
            step.quant,
            CaptureQuantifier::One | CaptureQuantifier::OneOrMore
        ) || force_first && index == 0)
        {
            continue;
        }
        if let Expr::Group(inner) = &step.expr {
            definite_requirements(&inner.steps, force_first && index == 0, out);
        } else {
            out.push(step);
        }
    }
}

/// The final arm is definite once every earlier arm has been ruled out.
fn mark_definite_arm(step: &Step, points: &mut BTreeMap<usize, bool>) {
    points.insert(step.offset, true);
    match &step.expr {
        Expr::Node(_, inner, _) | Expr::Group(inner) => {
            for child in &inner.steps {
                mark_definite_arm(child, points);
            }
        }
        Expr::Alternation(arms) => {
            for arm in arms {
                mark_definite_arm(arm, points);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct VisitState {
    current: bool,
    continuation: bool,
    first: bool,
    parent: Option<SymbolId>,
    depth: usize,
}

fn definite_body(
    graph: &mut Graph<'_>,
    step: &Step,
    symbol: SymbolId,
    captured: &BTreeSet<u32>,
    depth: usize,
) -> bool {
    if step.captures.iter().any(|id| captured.contains(id)) {
        return false;
    }
    match &step.expr {
        Expr::Node(_, inner, negated) => {
            let absent = negated.is_empty() || {
                let context = graph.intern(symbol, 0);
                let items = graph.items(context);
                negated
                    .iter()
                    .all(|field| !items.iter().any(|item| item.1 == *field))
            };
            absent && definite_sequence(graph, symbol, &inner.steps, false, captured, depth + 1)
        }
        Expr::Alternation(arms) => arms.iter().any(|arm| {
            arm.expr.accepts(symbol, graph.language)
                && definite_body(graph, arm, symbol, captured, depth)
        }),
        Expr::Group(inner) => {
            definite_sequence(graph, symbol, &inner.steps, false, captured, depth)
        }
    }
}

fn is_bare_node_alternation(step: &Step) -> bool {
    let Expr::Alternation(arms) = &step.expr else {
        return false;
    };
    arms.len() > 1
        && arms
            .iter()
            .all(|arm| matches!(&arm.expr, Expr::Node(_, inner, _) if inner.steps.is_empty()))
}

fn step_accepted_items(
    graph: &mut Graph<'_>,
    candidates: &[Item2],
    step: &Step,
    captured: &BTreeSet<u32>,
    depth: usize,
) -> Vec<Item2> {
    let mut items = Vec::new();
    for &(symbol, field) in candidates {
        if step.field.is_none_or(|f| f == field)
            && step.expr.accepts(symbol, graph.language)
            && definite_body(graph, step, symbol, captured, depth)
        {
            items.push((symbol, field));
        }
    }
    items
}

fn has_complete_final_arm(
    graph: &mut Graph<'_>,
    root: usize,
    step: &Step,
    captured: &BTreeSet<u32>,
    depth: usize,
) -> bool {
    let Expr::Alternation(arms) = &step.expr else {
        return false;
    };
    arms.iter().enumerate().any(|(arm_index, arm)| {
        arm_index > 0
            && kind_of(&arm.expr).is_some_and(|(_, inner)| !inner.steps.is_empty())
            && graph.items(root).iter().any(|&(symbol, _)| {
                arm.expr.accepts(symbol, graph.language)
                    && definite_body(graph, arm, symbol, captured, depth)
            })
    })
}

fn definite_sequence(
    graph: &mut Graph<'_>,
    kind: SymbolId,
    steps: &[Step],
    force_first: bool,
    captured: &BTreeSet<u32>,
    depth: usize,
) -> bool {
    if steps.is_empty() {
        return true;
    }
    if steps.len() > MAX_STRUCTURE_STEPS {
        return false;
    }
    let root = graph.intern(kind, 0);
    let candidates = graph.items(root);
    let mut required = Vec::new();
    definite_requirements(steps, force_first, &mut required);
    let mut accepted = Vec::new();
    let mut complete_arm = false;
    let total = required.len();
    for (index, step) in required.into_iter().enumerate() {
        if depth > 1 && index == 0 && !force_first && is_bare_node_alternation(step) {
            continue;
        }
        let items = step_accepted_items(graph, &candidates, step, captured, depth);
        if items.is_empty() {
            return false;
        }
        if index + 1 == total {
            complete_arm = has_complete_final_arm(graph, root, step, captured, depth);
        }
        accepted.push(items);
    }
    let reached = graph.progress(root, &accepted, Barrier::SilentRepeat);
    complete_arm || reached == accepted.len()
}

fn visit_definite(
    graph: &mut Graph<'_>,
    step: &Step,
    state: VisitState,
    captured: &BTreeSet<u32>,
    points: &mut BTreeMap<usize, bool>,
) {
    points.insert(step.offset, state.current);
    match &step.expr {
        Expr::Node(_, inner, _) => {
            let Some((kind, _)) = kind_of(&step.expr) else {
                return;
            };
            visit_node_children(graph, kind, &inner.steps, state, captured, points);
        }
        Expr::Group(inner) => {
            visit_group_children(graph, &inner.steps, state, captured, points);
        }
        Expr::Alternation(arms) => {
            visit_alternation_arms(graph, step, arms, state, captured, points);
        }
    }
}

fn visit_node_children(
    graph: &mut Graph<'_>,
    kind: SymbolId,
    steps: &[Step],
    state: VisitState,
    captured: &BTreeSet<u32>,
    points: &mut BTreeMap<usize, bool>,
) {
    for (index, child) in steps.iter().enumerate() {
        let rest = state.continuation
            && definite_sequence(
                graph,
                kind,
                &steps[index + 1..],
                false,
                captured,
                state.depth + 1,
            );
        let current = state.continuation
            && definite_sequence(
                graph,
                kind,
                &steps[index..],
                true,
                captured,
                state.depth + 1,
            );
        visit_definite(
            graph,
            child,
            VisitState {
                current,
                continuation: rest,
                first: index == 0,
                parent: Some(kind),
                depth: state.depth + 1,
            },
            captured,
            points,
        );
    }
}

fn visit_group_children(
    graph: &mut Graph<'_>,
    steps: &[Step],
    state: VisitState,
    captured: &BTreeSet<u32>,
    points: &mut BTreeMap<usize, bool>,
) {
    for (index, child) in steps.iter().enumerate() {
        let rest = state.continuation
            && state.parent.map_or_else(
                || {
                    steps[index + 1..].iter().all(|s| {
                        !matches!(s.quant, CaptureQuantifier::One | CaptureQuantifier::OneOrMore)
                    })
                },
                |kind| {
                    definite_sequence(graph, kind, &steps[index + 1..], false, captured, state.depth)
                },
            );
        let current = state.continuation
            && state.parent.is_some_and(|kind| {
                definite_sequence(graph, kind, &steps[index..], true, captured, state.depth)
            });
        visit_definite(
            graph,
            child,
            VisitState {
                current,
                continuation: rest,
                first: state.first && index == 0,
                parent: state.parent,
                depth: state.depth,
            },
            captured,
            points,
        );
    }
}

fn visit_alternation_arms(
    graph: &mut Graph<'_>,
    step: &Step,
    arms: &[Step],
    state: VisitState,
    captured: &BTreeSet<u32>,
    points: &mut BTreeMap<usize, bool>,
) {
    let no_pred_capture = !step.captures.iter().any(|id| captured.contains(id));
    let eligible = state.first && state.depth > 0 && state.continuation && no_pred_capture;
    for (index, arm) in arms.iter().enumerate() {
        if index > 0
            && eligible
            && arm.quant == CaptureQuantifier::One
            && matches!(&arm.expr, Expr::Group(_))
        {
            mark_definite_arm(arm, points);
            continue;
        }
        let definite = if index > 0 && state.first && state.depth > 0 {
            kind_of(&arm.expr).is_some_and(|(kind, _)| {
                state.continuation
                    && no_pred_capture
                    && definite_body(graph, arm, kind, captured, state.depth)
            })
        } else {
            state.current
        };
        visit_definite(
            graph,
            arm,
            VisitState {
                current: definite,
                continuation: state.continuation,
                first: state.first,
                parent: state.parent,
                depth: state.depth,
            },
            captured,
            points,
        );
    }
}

/// Preserve false source-map entries: each byte resolves to the nearest step,
/// not the union of definite ancestor ranges. Predicate references block only
/// the steps carrying those captures; predicate syntax maps to its continuation.
pub(super) fn definite_steps(
    graph: &mut Graph<'_>,
    step: &Step,
    predicates: &[QueryPredicate],
    predicate_offsets: &[usize],
) -> Vec<std::ops::Range<usize>> {
    let captured: BTreeSet<u32> = predicates
        .iter()
        .flat_map(|predicate| {
            predicate.args.iter().filter_map(|arg| match arg {
                QueryPredicateArg::Capture(id) => Some(*id),
                QueryPredicateArg::String(_) => None,
            })
        })
        .collect();
    let mut points = BTreeMap::new();
    visit_definite(
        graph,
        step,
        VisitState {
            current: false,
            continuation: true,
            first: true,
            parent: None,
            depth: 0,
        },
        &captured,
        &mut points,
    );
    for &offset in predicate_offsets.iter().rev() {
        let definite = points
            .range(offset..)
            .next()
            .is_none_or(|(_, &value)| value);
        points.insert(offset, definite);
    }
    let points: Vec<_> = points.into_iter().collect();
    points
        .iter()
        .enumerate()
        .filter(|(_, point)| point.1)
        .map(|(index, &(start, _))| {
            start..points.get(index + 1).map_or(usize::MAX, |&(end, _)| end)
        })
        .collect()
}

/// Compile-time exposure facts for one pattern (`predicated` patterns are
/// never definite: a text predicate can still reject the finished match).
pub(super) fn plan(graph: &mut Graph<'_>, step: &Step, predicated: bool) -> Plan {
    use CaptureQuantifier::One;
    let mut top = step;
    while let Expr::Group(sequence) = &top.expr {
        if sequence.steps.len() != 1
            || !top.captures.is_empty()
            || top.field.is_some()
            || top.anchor
            || top.quant != One
        {
            break;
        }
        top = &sequence.steps[0];
    }
    let Some((kind, sequence)) = kind_of(&top.expr) else {
        let mut plan = Plan::default();
        if let (Expr::Alternation(arms), false, One) = (&top.expr, predicated, top.quant) {
            let mut level = Vec::new();
            for arm in arms {
                if let (Some((k, inner)), One, None) = (kind_of(&arm.expr), arm.quant, arm.field)
                    && guaranteed(graph, inner, k, 0)
                {
                    level.push(graph.canonical_symbol(k));
                }
            }
            level.sort_unstable();
            level.dedup();
            if !level.is_empty() {
                plan.definite.push(level);
            }
        }
        return plan;
    };
    let mut plan = Plan {
        top: Some(graph.canonical_symbol(kind)),
        ..Plan::default()
    };
    if !top.captures.is_empty() {
        plan.root = Some(graph.canonical_symbol(kind));
    }
    plan.steps = child_steps(graph, kind, sequence, 0);
    if predicated {
        return plan;
    }
    // Spine: each level's last step; stop at quantified, anchored-tail or
    // non-symbol levels (an alternation level of symbol arms is the last).
    let mut level = vec![graph.canonical_symbol(kind)];
    if !guaranteed(graph, sequence, kind, 0) {
        level.clear();
    }
    plan.definite.push(level);
    let mut current = sequence;
    while plan.definite.len() < 6 {
        let Some(last) = current.steps.last() else {
            break;
        };
        if current.trailing_anchor || last.quant != One {
            break;
        }
        if let Some((k, inner)) = kind_of(&last.expr) {
            let mut level = Vec::new();
            if guaranteed(graph, inner, k, plan.definite.len()) {
                level.push(graph.canonical_symbol(k));
            }
            plan.definite.push(level);
            current = inner;
            continue;
        }
        match &last.expr {
            Expr::Alternation(arms) => {
                let mut level = Vec::new();
                for arm in arms {
                    if let (Some((k, inner)), One) = (kind_of(&arm.expr), arm.quant)
                        && guaranteed(graph, inner, k, plan.definite.len())
                    {
                        level.push(graph.canonical_symbol(k));
                    }
                }
                level.sort_unstable();
                level.dedup();
                plan.definite.push(level);
                break;
            }
            _ => break,
        }
    }
    while plan.definite.last().is_some_and(Vec::is_empty) {
        plan.definite.pop();
    }
    plan
}

#[cfg(test)]
mod tests {
    use crate::language::{ChildInfo, ProductionInfo, Steps, SymbolInfo, SymbolRole};
    use crate::query::{Query, QueryErrorKind};
    use crate::{Language, SymbolId};

    fn production(lhs: SymbolId, rhs: &[(SymbolId, ChildInfo)]) -> ProductionInfo {
        let (symbols, children): (Vec<_>, Vec<_>) = rhs.iter().copied().unzip();
        ProductionInfo {
            lhs,
            rhs: Steps::from_slice(&symbols),
            children: Steps::from_slice(&children),
            ..ProductionInfo::default()
        }
    }

    #[test]
    fn shared_structure_keeps_aliases_extras_fields_and_root_scope() -> Result<(), crate::query::QueryError> {
        use SymbolRole::{Alias, Auxiliary, End, NonTerminal, Terminal};
        let plain = ChildInfo::default();
        let language = Language {
            symbols: [
                ("end", false, End), ("host", true, NonTerminal),
                ("hidden_owner", false, NonTerminal), ("view", true, Alias),
                ("view", true, NonTerminal), ("cycle", false, Auxiliary),
                ("part", true, Terminal), ("spare", true, Terminal), ("more", true, Terminal),
            ].into_iter().map(|(name, visible, role)| SymbolInfo {
                name: name.into(), visible, named: visible, supertype: false, role,
            }).collect(),
            fields: ["", "slot"].map(Into::into).to_vec(),
            productions: vec![
                production(1, &[(6, plain), (2, ChildInfo { alias: Some(3), field: 0 }), (6, plain)]),
                production(2, &[(5, ChildInfo { alias: None, field: 1 })]),
                production(5, &[(6, plain), (5, plain)]),
                production(5, &[]),
                production(4, &[(8, plain)]),
            ],
            ..Language::default()
        };
        let source = "(host (view)) (view slot: (part) slot: (part)) (view (spare)) (view (more)) ((view) (part))";
        assert!(language.derived.5.get().is_none());
        let query = Query::new(&language, source)?;
        assert_eq!(query.pattern_count(), 5);
        assert!(!query.pattern_is_non_local(4));
        assert!(language.derived.5.get().is_some());
        let clone = language.clone();
        assert!(clone.derived.5.get().is_none());
        assert_eq!(clone, language);
        assert_eq!(Query::new(&clone, source)?.pattern_count(), query.pattern_count());
        let invalid = "(view (part))\n(view (part) (more))";
        let Err(error) = Query::new(&language, invalid) else {
            panic!("separate productions cannot satisfy one ordered sequence");
        };
        assert_eq!(error.kind, QueryErrorKind::Structure);
        assert_eq!(error.offset, invalid.rfind("(more)").unwrap_or_default());
        Ok(())
    }
}
