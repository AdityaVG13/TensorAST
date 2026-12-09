//! Downstream danger of a one-sided kernel lookahead, for construction-time
//! merging of two LR(1) states of one LR(0) core.
//!
//! The merge gives each side the other's kernel lookaheads. A lookahead `t`
//! that only one side carries on kernel item `k` acts only where an item
//! inheriting `k`'s lookahead completes: there it adds a reduction on `t`.
//! The finished-cell law (`minimize::merge`, the reference's state-count law)
//! admits exactly the reductions that are plain on input the other side
//! rejected. `Danger::kernel` is, per kernel item, the union over every
//! completion reached from it in the LR(0) automaton (dot advances, plus
//! closure descent through nullable tails) of the terminals that break that:
//! shifts that do not outrank the completing reduction (`conflicts::shift_wins`),
//! tokens lexically conflicting with any terminal valid there (the shifts and
//! every completed item's LALR(1) lookahead: a newly valid token can change
//! how the lexer reads one the other side expects), and the LALR(1) lookahead
//! of every other item completed in that core (where a reduce/reduce choice
//! could appear) unless that rival statically defeats the reduction.
//! Reach is settled per strongly connected component, so goto cycles are exact;
//! only very deep descents count as every terminal. CLI 0.25.10 merges Lua's
//! statement states whatever keyword follows them (281 states); the earlier
//! continuation-alphabet law kept 3023 states before `minimize::merge`.

use super::MergeLaw;
use super::bits::Bits;
use super::conflicts::{Precedence, reduce_dominates, shift_wins};
use super::model::Model;
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::Sym;
use std::collections::{BTreeMap, HashMap};

const MAX_DEPTH: usize = 512;

/// Also the one LR(0) core index: a state's core id is its LR(0) state id here.
pub(super) struct Danger {
    /// LR(0) kernel (`core_key`) -> core id.
    index: HashMap<Vec<u32>, usize>,
    gotos: Vec<Vec<(Sym, usize)>>,
    /// Per LR(0) state and completed item: terminals that break a one-sided
    /// reduction of that item there.
    breaks: Vec<Vec<(u32, Bits)>>,
    memo: HashMap<(usize, u32), Bits>,
    /// Tarjan state of unsettled nodes: [discovery index, low link].
    order: HashMap<(usize, u32), [usize; 2]>,
    stack: Vec<(usize, u32)>,
    partial: HashMap<(usize, u32), Bits>,
    /// Successor nodes of every open `node` frame, one range per frame: a
    /// frame appends its successors, recursion appends above them and truncates
    /// back on return, so no frame allocates its own list.
    next: Vec<(usize, u32)>,
    all: Bits,
    /// The empty set every `node` accumulator starts from (shared, not copied).
    empty: Bits,
    /// Under `MergeLaw::Exact` every kernel item is endangered by every
    /// terminal: only kernels with equal lookaheads merge.
    law: MergeLaw,
    /// Per LR(0) core: its initial publication cohort (`public::publication_cohorts`).
    publication_cohorts: Vec<u32>,
    /// Per LR(0) core: whether every item in its closure is completed (0 gotos).
    pure_completions: Vec<bool>,
}

/// Index key of the LR(0) kernel `ids` in root domain `domain`: the sorted item
/// ids followed by the domain, so a lookup can borrow a flat slice.
pub(super) fn core_key(domain: usize, ids: &[u32]) -> Vec<u32> {
    let mut key = Vec::with_capacity(ids.len() + 1);
    key.extend_from_slice(ids);
    // Domains are root symbols: at most the u16 variable space.
    key.push(u32::try_from(domain).unwrap_or(u32::MAX));
    key
}

impl Danger {
    /// The LR(0) automaton of every root domain, as construction keys cores.
    pub(super) fn new(
        model: &Model<'_>,
        precedence: &Precedence,
        conflicts: &[Bits],
        law: MergeLaw,
        public: Option<&super::public::Profile>,
    ) -> Result<Self, CompileError> {
        let budget = &model.budget;
        let count = model.terminal_count;
        let all = Bits::all(count, budget)?;
        let empty = Bits::new(count, budget)?;
        let lr0 = build_lr0_automaton(model, budget)?;
        let (public_cores, pure_completions) =
            super::public::cores(model, &lr0.kernels, &lr0.closures, public, budget)?;
        let publication_cohorts = super::public::publication_cohorts(
            model,
            &lr0.kernels,
            &public_cores,
            &pure_completions,
            public,
            budget,
        )?;
        if law == MergeLaw::Exact {
            return Ok(Self::from_parts(
                lr0,
                Vec::new(),
                all,
                empty,
                law,
                publication_cohorts,
                pure_completions,
            ));
        }
        let rivals = lalr_completions(
            model,
            &lr0.index,
            &lr0.kernels,
            &lr0.closures,
            &lr0.gotos,
        )?;
        let pooled = if public.is_some() {
            pool_public_rivals(model, &public_cores, &rivals, budget)?
        } else {
            Vec::new()
        };
        let columns = lexical_columns(model, conflicts, budget)?;
        let breaks = compute_core_breaks(
            model,
            precedence,
            &lr0,
            &rivals,
            (&public_cores, &pooled),
            &columns,
        )?;
        Ok(Self::from_parts(
            lr0,
            breaks,
            all,
            empty,
            law,
            publication_cohorts,
            pure_completions,
        ))
    }

    fn from_parts(
        lr0: Lr0Automaton,
        breaks: Vec<Vec<(u32, Bits)>>,
        all: Bits,
        empty: Bits,
        law: MergeLaw,
        publication_cohorts: Vec<u32>,
        pure_completions: Vec<bool>,
    ) -> Self {
        Self {
            index: lr0.index,
            gotos: lr0.gotos,
            breaks,
            memo: HashMap::new(),
            order: HashMap::new(),
            stack: Vec::new(),
            partial: HashMap::new(),
            next: Vec::new(),
            all,
            empty,
            law,
            publication_cohorts,
            pure_completions,
        }
    }

    /// Whether LR(0) core `core` has only completed items (zero outgoing edges).
    pub(super) fn is_pure_completion(&self, core: usize) -> bool {
        self.pure_completions.get(core).copied().unwrap_or(false)
    }

    /// Initial publication cohort of LR(0) core `core`.
    pub(super) fn publication_cohort(&self, core: usize) -> u32 {
        self.publication_cohorts
            .get(core)
            .copied()
            .unwrap_or_else(|| u32::try_from(core).unwrap_or(u32::MAX))
    }

    /// Core id of the LR(0) kernel `key` (`core_key`): its LR(0) state. A kernel
    /// outside the LR(0) automaton gets a fresh id with no danger facts; only
    /// then is the key copied into the index.
    pub(super) fn core(&mut self, key: &[u32], budget: &Budget) -> Result<usize, CompileError> {
        budget.work("lr", 1 + key.len())?;
        if let Some(&core) = self.index.get(key) {
            return Ok(core);
        }
        let next = self.index.len();
        super::storage::<u32>(budget, key.len())?;
        super::storage::<(Vec<u32>, usize)>(budget, 1)?;
        self.index.insert(key.to_vec(), next);
        Ok(next)
    }

    /// The LR(0) goto of core `core` on `symbol`, when `core` is an LR(0)
    /// state with that edge. A construction state's goto kernel on `symbol`
    /// has exactly the LR(0) goto's item ids (same closure, same symbol
    /// buckets), so this is the core `core(key)` would find, without
    /// building and hashing the key.
    pub(super) fn goto(
        &self,
        core: usize,
        symbol: Sym,
        budget: &Budget,
    ) -> Result<Option<usize>, CompileError> {
        let Some(edges) = self.gotos.get(core) else {
            budget.work("lr", 1)?;
            return Ok(None);
        };
        budget.work(
            "lr",
            1 + usize::BITS as usize - edges.len().leading_zeros() as usize,
        )?;
        Ok(edges
            .binary_search_by_key(&symbol, |edge| edge.0)
            .ok()
            .map(|k| edges[k].1))
    }

    /// Danger of each kernel item `ids` of LR(0) core `core`.
    pub(super) fn kernel(
        &mut self,
        model: &Model<'_>,
        core: usize,
        ids: &[u32],
    ) -> Result<Vec<Bits>, CompileError> {
        let budget = &model.budget;
        super::storage::<Bits>(budget, ids.len())?;
        let known = self.law == MergeLaw::Lookahead && core < self.gotos.len();
        ids.iter()
            .map(|&id| {
                if known {
                    self.node(model, core, id)
                } else {
                    self.all.copy(budget)
                }
            })
            .collect()
    }

    /// Union of `breaks` over every completion reachable from `(state, id)`
    /// by goto advances and nullable-tail descents. LR(0) gotos cycle
    /// (`E -> E + . E` reaches itself through `E -> . E + E`), so values are
    /// settled per strongly connected component (Tarjan): a cycle adds
    /// nothing beyond its members' own reach. Only depth exhaustion is
    /// conservative (every terminal).
    fn node(&mut self, model: &Model<'_>, state: usize, id: u32) -> Result<Bits, CompileError> {
        let budget = &model.budget;
        let root = (state, id);
        if let Some(done) = self.memo.get(&root) {
            return done.copy(budget);
        }
        let mut frames = Vec::with_capacity(64);
        super::reserve(&mut frames, 64, budget)?;
        frames.push(self.open(model, root)?);
        loop {
            let Some((v, cursor, end)) = frames.last().map(|f| (f.v, f.cursor, self.next.len()))
            else {
                return self.empty.copy(budget);
            };
            if cursor < end {
                let w = self.next[cursor];
                if let Some(frame) = frames.last_mut() {
                    frame.cursor += 1;
                }
                budget.work("lr", 1)?;
                if let Some(done) = self.memo.get(&w) {
                    let done = done.share();
                    if let Some(frame) = frames.last_mut() {
                        frame.acc.union(&done, budget)?;
                    }
                    continue;
                }
                if let Some(&[w_index, _]) = self.order.get(&w) {
                    if let Some(entry) = self.order.get_mut(&v) {
                        entry[1] = entry[1].min(w_index);
                    }
                    continue;
                }
                if frames.len() > MAX_DEPTH {
                    let all = self.all.share();
                    if let Some(frame) = frames.last_mut() {
                        frame.acc.union(&all, budget)?;
                    }
                    continue;
                }
                super::grow(&mut frames, budget)?;
                frames.push(self.open(model, w)?);
                continue;
            }
            let Some(Frame {
                v,
                index,
                base,
                mut acc,
                ..
            }) = frames.pop()
            else {
                return self.empty.copy(budget);
            };
            self.next.truncate(base);
            if self.order[&v][1] == index {
                let mut members = Vec::new();
                while let Some(member) = self.stack.pop() {
                    budget.work("lr", 1)?;
                    if member == v {
                        break;
                    }
                    if let Some(part) = self.partial.remove(&member) {
                        acc.union(&part, budget)?;
                    }
                    super::grow(&mut members, budget)?;
                    members.push(member);
                }
                super::storage::<((usize, u32), Bits)>(budget, members.len() + 1)?;
                for member in members {
                    self.memo.insert(member, acc.copy(budget)?);
                }
                self.memo.insert(v, acc.copy(budget)?);
            } else {
                super::storage::<((usize, u32), Bits)>(budget, 1)?;
                self.partial.insert(v, acc.copy(budget)?);
            }
            let Some(parent) = frames.last_mut() else {
                return Ok(acc);
            };
            parent.acc.union(&acc, budget)?;
            if !self.memo.contains_key(&v)
                && let Some(&[_, low]) = self.order.get(&v)
                && let Some(entry) = self.order.get_mut(&parent.v)
            {
                entry[1] = entry[1].min(low);
            }
        }
    }

    /// Discover one iterative Tarjan frame and append its outgoing nodes.
    fn open(&mut self, model: &Model<'_>, v: (usize, u32)) -> Result<Frame, CompileError> {
        let budget = &model.budget;
        budget.work("lr", 1)?;
        let (state, id) = v;
        let index = self.order.len();
        super::storage::<((usize, u32), [usize; 2])>(budget, 1)?;
        self.order.insert(v, [index, index]);
        super::grow(&mut self.stack, budget)?;
        self.stack.push(v);
        let meta = &model.items[id as usize];
        let mut acc = self.empty.copy(budget)?;
        let base = self.next.len();
        match meta.next {
            None => {
                let bases = &self.breaks[state];
                if let Ok(k) = bases.binary_search_by_key(&id, |entry| entry.0) {
                    acc.union(&bases[k].1, budget)?;
                }
            }
            Some(next) => {
                for symbol in model.equivalents(next).into_iter().flatten() {
                    let edges = &self.gotos[state];
                    if let Ok(k) = edges.binary_search_by_key(&symbol, |e| e.0) {
                        super::grow(&mut self.next, budget)?;
                        self.next.push((edges[k].1, id + 1));
                    }
                }
                if meta.tail_nullable
                    && let Some(var) = model.variable(next)
                {
                    for &start in &model.starts[var] {
                        super::grow(&mut self.next, budget)?;
                        self.next.push((state, start));
                    }
                }
            }
        }
        Ok(Frame {
            v,
            index,
            cursor: base,
            base,
            acc,
        })
    }
}

struct Lr0Automaton {
    index: HashMap<Vec<u32>, usize>,
    kernels: Vec<(usize, Vec<u32>)>,
    closures: Vec<Vec<u32>>,
    gotos: Vec<Vec<(Sym, usize)>>,
}

fn build_lr0_automaton(model: &Model<'_>, budget: &Budget) -> Result<Lr0Automaton, CompileError> {
    let mut index = HashMap::new();
    let mut kernels: Vec<(usize, Vec<u32>)> = Vec::new();
    for (domain, root) in model.roots.iter().enumerate() {
        super::storage::<u32>(budget, 1)?;
        let key = core_key(domain, &[root.item]);
        if let std::collections::hash_map::Entry::Vacant(e) = index.entry(key) {
            e.insert(kernels.len());
            kernels.push((domain, vec![root.item]));
        }
    }
    super::storage::<bool>(budget, model.items.len() + model.starts.len())?;
    let mut seen = vec![false; model.items.len()];
    let mut opened = vec![false; model.starts.len()];
    let mut gotos = Vec::new();
    let mut closures: Vec<Vec<u32>> = Vec::new();
    let mut cursor = 0;
    while cursor < kernels.len() {
        budget.check("lr")?;
        let domain = kernels[cursor].0;
        let items = close_lr0_kernel(
            model,
            &kernels[cursor].1,
            &mut seen,
            &mut opened,
            budget,
        )?;
        let edges = collect_lr0_transitions(
            model,
            domain,
            &items,
            &mut index,
            &mut kernels,
            budget,
        )?;
        super::grow(&mut gotos, budget)?;
        gotos.push(edges);
        super::grow(&mut closures, budget)?;
        closures.push(items);
        cursor += 1;
    }
    Ok(Lr0Automaton {
        index,
        kernels,
        closures,
        gotos,
    })
}

fn close_lr0_kernel(
    model: &Model<'_>,
    kernel: &[u32],
    seen: &mut [bool],
    opened: &mut [bool],
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    super::storage::<u32>(budget, kernel.len())?;
    let mut stack = kernel.to_vec();
    let mut items: Vec<u32> = Vec::new();
    let mut touched = Vec::new();
    while let Some(id) = stack.pop() {
        budget.work("lr", 1)?;
        if seen[id as usize] {
            continue;
        }
        seen[id as usize] = true;
        super::grow(&mut items, budget)?;
        items.push(id);
        let next = model.items[id as usize].next;
        if let Some(v) = next.and_then(|s| model.variable(s))
            && !opened[v]
        {
            opened[v] = true;
            super::grow(&mut touched, budget)?;
            touched.push(v);
            super::storage::<u32>(budget, model.starts[v].len())?;
            stack.extend_from_slice(&model.starts[v]);
        }
    }
    for &id in &items {
        seen[id as usize] = false;
    }
    for v in touched {
        opened[v] = false;
    }
    super::sort_work(budget, items.len())?;
    items.sort_unstable();
    Ok(items)
}

fn collect_lr0_transitions(
    model: &Model<'_>,
    domain: usize,
    items: &[u32],
    index: &mut HashMap<Vec<u32>, usize>,
    kernels: &mut Vec<(usize, Vec<u32>)>,
    budget: &Budget,
) -> Result<Vec<(Sym, usize)>, CompileError> {
    let mut buckets: BTreeMap<Sym, Vec<u32>> = BTreeMap::new();
    for &id in items {
        budget.work("lr", 3)?;
        let Some(next) = model.items[id as usize].next else {
            continue;
        };
        for symbol in model.equivalents(next).into_iter().flatten() {
            super::storage::<u32>(budget, 1)?;
            buckets.entry(symbol).or_default().push(id + 1);
        }
    }
    super::storage::<(Sym, usize)>(budget, buckets.len())?;
    let mut edges = Vec::with_capacity(buckets.len());
    for (symbol, kernel) in buckets {
        budget.work("lr", 1 + 2 * kernel.len())?;
        let key = core_key(domain, &kernel);
        let target = if let Some(&target) = index.get(&key) {
            target
        } else {
            let target = kernels.len();
            index.insert(key, target);
            super::grow(kernels, budget)?;
            kernels.push((domain, kernel));
            target
        };
        edges.push((symbol, target));
    }
    Ok(edges)
}

/// Pure non-unit completion cores with identical public reduction sets share
/// one public completion class; pool their LALR(1) lookaheads so lexical
/// rivals from any sibling core propagate back through Tarjan reach.
fn pool_public_rivals(
    model: &Model<'_>,
    public_cores: &[u32],
    rivals: &[Vec<(u32, Bits)>],
    budget: &Budget,
) -> Result<Vec<Option<Bits>>, CompileError> {
    let group_count = public_cores
        .iter()
        .copied()
        .max()
        .map_or(0, |id| id as usize + 1);
    super::storage::<u32>(budget, group_count)?;
    let mut counts = vec![0_u32; group_count];
    for &pc in public_cores {
        counts[pc as usize] = counts[pc as usize].saturating_add(1);
    }
    super::storage::<Option<Bits>>(budget, group_count)?;
    let mut pooled: Vec<Option<Bits>> = (0..group_count).map(|_| None).collect();
    for (state, &pc) in public_cores.iter().enumerate() {
        if counts[pc as usize] < 2 {
            continue;
        }
        let slot = match &mut pooled[pc as usize] {
            Some(bits) => bits,
            slot @ None => slot.insert(Bits::new(model.terminal_count, budget)?),
        };
        for (_, look) in &rivals[state] {
            slot.union(look, budget)?;
        }
    }
    Ok(pooled)
}

/// A longer literal that can consume a valid continuation of a shorter literal
/// needs both caller contexts until the finished-row merge.
fn lexical_columns(
    model: &Model<'_>,
    conflicts: &[Bits],
    budget: &Budget,
) -> Result<Vec<Bits>, CompileError> {
    let count = model.terminal_count;
    super::storage::<Bits>(budget, count)?;
    let mut columns = (0..count)
        .map(|_| Bits::new(count, budget))
        .collect::<Result<Vec<_>, _>>()?;
    let spelling = |terminal: usize| -> Option<&str> {
        match &model.grammar.tokens.get(terminal.checked_sub(1)?)?.rule {
            crate::grammar::Rule::String(text) => Some(text.as_ref()),
            _ => None,
        }
    };
    for (t, row) in conflicts.iter().enumerate() {
        for s in row.iter() {
            columns[s].insert(t, budget)?;
            if let (Some(long), Some(short)) = (spelling(t), spelling(s))
                && long.len() > short.len()
            {
                budget.work("lr", short.len())?;
                if long.starts_with(short) {
                    columns[t].insert(s, budget)?;
                }
            }
        }
    }
    Ok(columns)
}

fn compute_core_breaks(
    model: &Model<'_>,
    precedence: &Precedence,
    lr0: &Lr0Automaton,
    rivals: &[Vec<(u32, Bits)>],
    (public_cores, pooled): (&[u32], &[Option<Bits>]),
    columns: &[Bits],
) -> Result<Vec<Vec<(u32, Bits)>>, CompileError> {
    let budget = &model.budget;
    super::storage::<Vec<(u32, Bits)>>(budget, lr0.closures.len())?;
    let mut breaks = Vec::with_capacity(lr0.closures.len());
    for (state, items) in lr0.closures.iter().enumerate() {
        let (domain, kernel) = &lr0.kernels[state];
        let shared = pooled.get(public_cores[state] as usize).and_then(Option::as_ref);
        let bases = state_breaks(
            model,
            precedence,
            (*domain, kernel, items),
            &rivals[state],
            shared,
            columns,
        )?;
        super::grow(&mut breaks, budget)?;
        breaks.push(bases);
    }
    Ok(breaks)
}

fn state_breaks(
    model: &Model<'_>,
    precedence: &Precedence,
    (domain, kernel, items): (usize, &[u32], &[u32]),
    rivals: &[(u32, Bits)],
    shared: Option<&Bits>,
    columns: &[Bits],
) -> Result<Vec<(u32, Bits)>, CompileError> {
    let budget = &model.budget;
    let count = model.terminal_count;
    let mut shifts = Bits::new(count, budget)?;
    let mut completed: Vec<u32> = Vec::new();
    for &id in items {
        budget.work("lr", 1)?;
        match model.items[id as usize].next {
            None => {
                super::grow(&mut completed, budget)?;
                completed.push(id);
            }
            Some(next) => {
                if let Some(t) = model.terminal(next) {
                    shifts.insert(t, budget)?;
                }
            }
        }
    }
    if completed.is_empty() {
        return Ok(Vec::new());
    }
    let mut valid = shifts.copy(budget)?;
    for (_, look) in rivals {
        valid.union(look, budget)?;
    }
    if let Some(shared) = shared {
        valid.union(shared, budget)?;
    }
    let mut lexical = Bits::new(count, budget)?;
    for s in valid.iter() {
        lexical.union(&columns[s], budget)?;
    }
    // END's full conflict row is recovery pinning, not lexing: END reads only
    // at end of input. Construction refuses one-sided END separately
    // (`construct::compatible`); here END stays endangered only by a rival
    // reduction, which is what END twins test.
    lexical.remove(super::model::END, budget)?;
    super::storage::<(u32, Bits)>(budget, completed.len())?;
    let mut bases = Vec::with_capacity(completed.len());
    for &reduce in &completed {
        let mut base = lexical.copy(budget)?;
        for t in shifts.iter() {
            if !shift_wins(model, precedence, domain, kernel, reduce, t)? {
                base.insert(t, budget)?;
            }
        }
        // Another completed item reduces only on its LALR(1) lookahead in this
        // core: there an imported lookahead may turn a plain reduction into a
        // reduce/reduce choice, unless that rival statically defeats this reduction.
        for (other, look) in rivals {
            if *other != reduce && !reduce_dominates(model, precedence, domain, *other, reduce)? {
                base.union(look, budget)?;
            }
        }
        bases.push((reduce, base));
    }
    Ok(bases)
}

/// One discovered Tarjan frame. `next` supplies successors in
/// `cursor..Danger::next.len()`; the caller advances `cursor`.
struct Frame {
    v: (usize, u32),
    index: usize,
    cursor: usize,
    base: usize,
    acc: Bits,
}

/// LALR(1) lookaheads of the completed items of every LR(0) state that
/// completes more than one item: the union over every LR(1) state of that core
/// (construction states are merges of those, owner lookaheads included).
/// Roots carry their `Root::look`. Kernel lookaheads propagate along gotos to a
/// fixpoint; closure lookaheads are recomputed per visit (spontaneous FIRST of
/// the tail, plus the item's own lookahead through a nullable tail).
#[allow(clippy::too_many_lines)]
fn lalr_completions(
    model: &Model<'_>,
    index: &HashMap<Vec<u32>, usize>,
    kernels: &[(usize, Vec<u32>)],
    closures: &[Vec<u32>],
    gotos: &[Vec<(Sym, usize)>],
) -> Result<Vec<Vec<(u32, Bits)>>, CompileError> {
    let budget = &model.budget;
    let count = model.terminal_count;
    super::storage::<Vec<Bits>>(budget, kernels.len())?;
    let mut kernel_look = kernels
        .iter()
        .map(|(_, ids)| {
            ids.iter()
                .map(|_| Bits::new(count, budget))
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    super::storage::<bool>(budget, kernels.len())?;
    let mut queued = vec![false; kernels.len()];
    let mut work = std::collections::VecDeque::new();
    for (domain, root) in model.roots.iter().enumerate() {
        let state = index[&core_key(domain, &[root.item])];
        kernel_look[state][0].union(&root.look, budget)?;
        if !queued[state] {
            queued[state] = true;
            super::enqueue(&mut work, state, budget)?;
        }
    }
    super::storage::<Vec<(u32, Bits)>>(budget, kernels.len())?;
    let mut out: Vec<Vec<(u32, Bits)>> = (0..kernels.len()).map(|_| Vec::new()).collect();
    let mut var_look: HashMap<usize, Bits> = HashMap::new();
    let empty = Bits::new(count, budget)?;
    while let Some(state) = work.pop_front() {
        queued[state] = false;
        budget.check("lr")?;
        let items = &closures[state];
        let kernel = &kernels[state].1;
        var_look.clear();
        let item_look = |id: u32,
                         own: &[Bits],
                         var_look: &HashMap<usize, Bits>|
         -> Result<Bits, CompileError> {
            let meta = &model.items[id as usize];
            let mine = kernel.binary_search(&id).ok().map(|p| &own[p]);
            let inherited = if meta.dot == 0 {
                model
                    .variable(model.prods[meta.production].lhs)
                    .and_then(|v| var_look.get(&v))
            } else {
                None
            };
            match (mine, inherited) {
                (Some(a), Some(b)) => {
                    let mut look = a.copy(budget)?;
                    look.union(b, budget)?;
                    Ok(look)
                }
                (Some(a), None) | (None, Some(a)) => a.copy(budget),
                (None, None) => empty.copy(budget),
            }
        };
        loop {
            let mut changed = false;
            for &id in items {
                budget.work("lr", 1)?;
                let meta = &model.items[id as usize];
                let Some(next) = meta.next else { continue };
                let through = if meta.tail_nullable {
                    Some(item_look(id, &kernel_look[state], &var_look)?)
                } else {
                    None
                };
                for symbol in model.equivalents(next).into_iter().flatten() {
                    let Some(var) = model.variable(symbol) else {
                        continue;
                    };
                    if let std::collections::hash_map::Entry::Vacant(e) = var_look.entry(var) {
                        super::storage::<(usize, Bits)>(budget, 1)?;
                        e.insert(Bits::new(count, budget)?);
                    }
                    let Some(entry) = var_look.get_mut(&var) else { continue };
                    changed |= entry.union(&meta.tail_first, budget)?;
                    if let Some(through) = &through {
                        changed |= entry.union(through, budget)?;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        let mut completed = Vec::new();
        for &id in items {
            budget.work("lr", 1)?;
            let meta = &model.items[id as usize];
            let look = item_look(id, &kernel_look[state], &var_look)?;
            let Some(next) = meta.next else {
                super::grow(&mut completed, budget)?;
                completed.push((id, look));
                continue;
            };
            if look.word_mask() == 0 {
                continue;
            }
            for symbol in model.equivalents(next).into_iter().flatten() {
                let edges = &gotos[state];
                let Ok(k) = edges.binary_search_by_key(&symbol, |e| e.0) else {
                    continue;
                };
                let target = edges[k].1;
                let Ok(p) = kernels[target].1.binary_search(&(id + 1)) else {
                    continue;
                };
                if kernel_look[target][p].union(&look, budget)? && !queued[target] {
                    queued[target] = true;
                    super::enqueue(&mut work, target, budget)?;
                }
            }
        }
        if !completed.is_empty() {
            out[state] = completed;
        }
    }
    Ok(out)
}
