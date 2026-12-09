//! Work-list LR(1) construction with conservative, correlation-preserving merging,
//! followed by the reference's compatible same-core merge (`minimize::merge`).

use super::bits::Bits;
use super::conflicts;
use super::model::{LookItem, Model, Origins, RawState, end_bit};

use super::{Automaton, LrAction, MergeLaw};
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Sym, SymKind};
use std::collections::{HashMap, VecDeque};

type MergeSummary = (Option<usize>, Option<(Bits, u64, Bits)>);

struct Closure {
    positions: Vec<usize>,
    initialized: Vec<bool>,
    queued: Vec<bool>,
    items: Vec<LookItem>,
    work: VecDeque<usize>,
    var_look: Vec<Bits>,
    var_origins: Vec<Origins>,
    var_init: Vec<bool>,
    var_touched: Vec<usize>,
    var_empty: Option<Bits>,
}

impl Closure {
    fn new(count: usize, budget: &Budget) -> Result<Self, CompileError> {
        super::storage::<usize>(budget, count)?;
        super::storage::<bool>(budget, count)?;
        super::storage::<bool>(budget, count)?;
        Ok(Self {
            positions: vec![usize::MAX; count],
            initialized: vec![false; count],
            queued: vec![false; count],
            items: Vec::new(),
            work: VecDeque::new(),
            var_look: Vec::new(),
            var_origins: Vec::new(),
            var_init: Vec::new(),
            var_touched: Vec::new(),
            var_empty: None,
        })
    }

    fn add(
        &mut self,
        id: u32,
        look: &Bits,
        origins: &Origins,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        budget.work("lr", 1)?;
        let id_usize = id as usize;
        let slot = self.positions[id_usize];
        let changed = if slot == usize::MAX || !self.initialized[id_usize] {
            budget.cells("lr", 1)?;
            let item = LookItem {
                id,
                look: look.copy(budget)?,
                origins: origins.copy(budget)?,
            };
            if slot == usize::MAX {
                super::grow(&mut self.items, budget)?;
                self.positions[id_usize] = self.items.len();
                self.items.push(item);
            } else {
                self.items[slot] = item;
            }
            self.initialized[id_usize] = true;
            true
        } else {
            let item = &mut self.items[slot];
            item.look.union(look, budget)? | item.origins.merge(origins, budget)?
        };
        if changed && !self.queued[id_usize] {
            super::enqueue(&mut self.work, id_usize, budget)?;
            self.queued[id_usize] = true;
        }
        Ok(())
    }

    /// Ordinary production starts never occur in a kernel: gotos advance the
    /// dot, and augmented roots are absent from `Model::starts`. Their complete
    /// payloads therefore equal the variable's broadcast union. Call only when
    /// that union grew, or when all starts still need their first activation.
    fn broadcast(
        &mut self,
        variable: usize,
        starts: &[u32],
        budget: &Budget,
    ) -> Result<(), CompileError> {
        for &id in starts {
            budget.work("lr", 1)?;
            let id_usize = id as usize;
            let slot = self.positions[id_usize];
            let origins = self.var_origins[variable].copy(budget)?;
            if slot == usize::MAX {
                budget.cells("lr", 1)?;
                // The visit charge above covers this O(1) alias of the memo.
                let item = LookItem {
                    id,
                    look: self.var_look[variable].share(),
                    origins,
                };
                super::grow(&mut self.items, budget)?;
                self.positions[id_usize] = self.items.len();
                self.items.push(item);
            } else {
                if !self.initialized[id_usize] {
                    budget.cells("lr", 1)?;
                }
                let item = &mut self.items[slot];
                item.look = self.var_look[variable].share();
                item.origins = origins;
            }
            self.initialized[id_usize] = true;
            if !self.queued[id_usize] {
                super::enqueue(&mut self.work, id_usize, budget)?;
                self.queued[id_usize] = true;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn expand(
        &mut self,
        model: &Model<'_>,
        kernel: &[LookItem],
        previous: Vec<LookItem>,
        layout: Option<&[LookItem]>,
    ) -> Result<Vec<LookItem>, CompileError> {
        let budget = &model.budget;
        // A merge only adds lookaheads/origins to the same LR(0) core. Its
        // existing closed items remain valid: seed their slots and propagate
        // only changed inputs instead of rebuilding the entire fixed point.
        let previous_len = previous.len();
        self.items = previous;
        if previous_len == 0
            && let Some(layout) = layout
        {
            // Equal LR(0) cores share only sorted item identities here.
            // Lookaheads and auxiliary origins must start independently.
            super::storage::<LookItem>(budget, layout.len())?;
            // The first expansion of the core sized the memo's empty set.
            let empty = match &self.var_empty {
                Some(empty) => empty.share(),
                None => Bits::new(model.terminal_count, budget)?,
            };
            self.items = Vec::with_capacity(layout.len());
            // One pass builds each slot and indexes it. Activate a layout
            // slot only when add reaches it: eagerly queuing an auxiliary
            // could invent a default owner before its caller.
            budget.work("lr", layout.len())?;
            for (slot, item) in layout.iter().enumerate() {
                self.positions[item.id as usize] = slot;
                self.initialized[item.id as usize] = false;
                self.items.push(LookItem {
                    id: item.id,
                    look: empty.share(),
                    origins: Origins::default(),
                });
            }
        }
        let sorted_len = self.items.len();
        if previous_len != 0 {
            budget.work("lr", sorted_len)?;
            for (slot, item) in self.items.iter().enumerate() {
                self.positions[item.id as usize] = slot;
                self.initialized[item.id as usize] = true;
            }
        }
        for item in kernel {
            self.add(item.id, &item.look, &item.origins, budget)?;
        }
        // Size the per-variable broadcast memo once per grammar. Its immutable
        // payloads can be shared by every production start of that variable.
        if self.var_look.len() != model.starts.len() {
            debug_assert!(self.var_look.is_empty() && self.var_empty.is_none());
            super::storage::<Bits>(budget, model.starts.len())?;
            super::storage::<Origins>(budget, model.starts.len())?;
            super::storage::<bool>(budget, model.starts.len())?;
            self.var_look = Vec::with_capacity(model.starts.len());
            self.var_origins = Vec::with_capacity(model.starts.len());
            self.var_init = Vec::with_capacity(model.starts.len());
            for _ in 0..model.starts.len() {
                self.var_look.push(Bits::new(model.terminal_count, budget)?);
                self.var_origins.push(Origins::default());
                self.var_init.push(false);
            }
            self.var_empty = Some(Bits::new(model.terminal_count, budget)?);
        }
        while let Some(id) = self.work.pop_front() {
            budget.work("lr", 1)?;
            self.queued[id] = false;
            let meta = &model.items[id];
            let Some(variable) = meta.next.and_then(|s| model.variable(s)) else {
                continue;
            };
            // The pop's visit charge covers this O(1) alias.
            let mut look = meta.tail_first.share();
            if meta.tail_nullable {
                look.union(&self.items[self.positions[id]].look, budget)?;
            }

            let mut owner = None;
            if model.is_helper_variable(variable) {
                let flat = &model.prods[meta.production];
                let parent_repeat = model
                    .variable(flat.lhs)
                    .is_some_and(|v| model.is_helper_variable(v));
                if !parent_repeat && let Some(reference) = flat.reference {
                    owner = Some(reference.variable);
                }
                // A repeat entered from another repeat helper names no owner
                // through it (CLI 0.25.10: with `_lpm` inlined into both
                // `local_prop` and `modifiers: repeat1(choice('public', _lpm))`,
                // a conflict on `_lpm` asks only for the rules that start it
                // directly, never `modifiers`; swift declares exactly that set).
            }
            let mut activate = false;
            if !self.var_init[variable] {
                self.var_init[variable] = true;
                super::grow(&mut self.var_touched, budget)?;
                self.var_touched.push(variable);
                let previous = model.starts[variable]
                    .first()
                    .map(|&start| start as usize)
                    .filter(|&start| {
                        self.positions[start] != usize::MAX && self.initialized[start]
                    });
                if let Some(start) = previous {
                    // An incremental expansion must retain the previous fixed
                    // point, including requests not revisited by this delta.
                    let item = &self.items[self.positions[start]];
                    self.var_look[variable] = item.look.copy(budget)?;
                    self.var_origins[variable] = item.origins.copy(budget)?;
                } else {
                    // Even an empty request must create/activate new starts.
                    activate = true;
                }
            }
            let look_grew = self.var_look[variable].union(&look, budget)?;
            let origins_grew = match owner {
                Some(owner) => self.var_origins[variable].merge_owner(owner, &look, budget)?,
                None => false,
            };
            if activate || look_grew || origins_grew {
                self.broadcast(variable, &model.starts[variable], budget)?;
            }
        }
        // A repeat helper's in-progress items name the owners that most recently
        // started that helper on their path: a state that starts it relabels
        // its already-open items too. CLI 0.25.10 with one repeat shared by
        // `stmt: seq(body, ';')` and `array: seq('(', optional(body), ')')`,
        // `body = seq(choice(_e, seq('(', _e, ')')), repeat(seq(',', choice(_e,
        // seq('(', _e, ')')))))` and equal prec.left(100) on both parens: the
        // R/R on `_e , ( _e ) •` asks for `array` alone and builds with
        // conflicts [[array]] (perl `_expression_statement`/`array`); with the
        // repeat used by `stmt` and some other rule it asks for `stmt, array`.
        budget.work("lr", self.items.len())?;
        for index in 0..self.items.len() {
            let meta = &model.items[self.items[index].id as usize];
            let Some(variable) = model.variable(model.prods[meta.production].lhs) else {
                continue;
            };
            if meta.dot == 0 || !model.is_helper_variable(variable) {
                continue;
            }
            let Some(&start) = model.starts[variable].first() else {
                continue;
            };
            let slot = self.positions[start as usize];
            if slot == usize::MAX
                || !self.initialized[start as usize]
                || self.items[slot].origins.is_empty()
            {
                continue;
            }
            super::storage::<(u16, Bits)>(budget, self.items[slot].origins.len())?;
            let mut origins = Vec::with_capacity(self.items[slot].origins.len());
            for (owner, _) in self.items[slot].origins.iter() {
                origins.push((*owner, self.items[index].look.copy(budget)?));
            }
            self.items[index].origins = Origins::from_vec(origins, budget)?;
        }
        // Drop only scratch aliases. Returned items retain immutable payloads;
        // later growth detaches once per variable, not once per production.
        let empty = self
            .var_empty
            .as_ref()
            .ok_or_else(|| CompileError::new("lr", "broadcast memo missing"))?
            .copy(budget)?;
        for touched in self.var_touched.drain(..) {
            budget.work("lr", 1)?;
            self.var_look[touched] = empty.copy(budget)?;
            self.var_origins[touched] = Origins::default();
            self.var_init[touched] = false;
        }
        budget.work("lr", self.items.len())?;
        for item in &self.items {
            debug_assert!(self.initialized[item.id as usize]);
            self.positions[item.id as usize] = usize::MAX;
            self.initialized[item.id as usize] = false;
        }
        let mut result = std::mem::take(&mut self.items);
        if sorted_len == 0 {
            super::sort_work(budget, result.len())?;
            result.sort_unstable_by_key(|item| item.id);
        } else {
            debug_assert_eq!(result.len(), sorted_len, "an LR(0) core changed");
        }
        Ok(result)
    }
}

/// A token's contributing kernel-item sets must be nested across a merge.
/// Thus their union already occurred in one input state: no new pair (or triple)
/// of reductions can acquire that lookahead. Checking *kernel* correlations also
/// protects conflicts reached by later gotos, unlike testing only current cells.
/// This is deliberately more conservative than LALR or completed-item-only
/// merging. It preserves canonical LR(1) conflict behavior, including the classic
/// `a A d | b A e | a B e | b B d; A:c; B:c` non-LALR grammar.
/// Nesting alone does not protect shift/reduce cells: an imported reduction can
/// defeat a shift that previously had no competing reduction. A lookahead only
/// one side carries on a kernel item must miss that item's downstream danger
/// (`danger::Danger`): wherever it completes, the imported reduction is plain.
/// Cost is O(kernel items * lookahead words), not an all-item pair scan.
fn compatible(
    a: &[LookItem],
    b: &[LookItem],
    word_mask: u64,
    danger: &[Bits],
    refuse_end: bool,
    budget: &Budget,
) -> Result<bool, CompileError> {
    if a.len() != b.len() {
        return Ok(false);
    }
    let Some(first) = a.first() else {
        return Ok(true);
    };
    for word in first.look.word_indices(word_mask) {
        let mut only_a = 0;
        let mut only_b = 0;
        let mut steps = 0usize;
        let mut endangered = false;
        for ((a, b), danger) in a.iter().zip(b).zip(danger) {
            steps += 1;
            debug_assert_eq!(a.id, b.id);
            let mut item_a = a.look.0[word] & !b.look.0[word];
            let mut item_b = b.look.0[word] & !a.look.0[word];
            // An auxiliary can acquire another caller without changing its
            // LR(0) core. Missing owners are empty lookahead sets, not an
            // automatic incompatibility. Compare the sorted union by identity,
            // retaining the same no-crossing correlation law as the LR items.
            let mut left = a.origins.iter().peekable();
            let mut right = b.origins.iter().peekable();
            while left.peek().is_some() || right.peek().is_some() {
                steps += 1;
                match (left.peek(), right.peek()) {
                    (Some((a_owner, a)), Some((b_owner, b))) if a_owner == b_owner => {
                        item_a |= a.0[word] & !b.0[word];
                        item_b |= b.0[word] & !a.0[word];
                        left.next();
                        right.next();
                    }
                    (Some((a_owner, a_bits)), Some((b_owner, _))) if a_owner < b_owner => {
                        item_a |= a_bits.0[word];
                        left.next();
                    }
                    (_, Some((_, b_bits))) => {
                        item_b |= b_bits.0[word];
                        right.next();
                    }
                    (Some((_, a_bits)), None) => {
                        item_a |= a_bits.0[word];
                        left.next();
                    }
                    (None, None) => break,
                }
            }
            endangered |= (item_a | item_b) & danger.0[word] != 0;
            only_a |= item_a;
            only_b |= item_b;
        }
        budget.work("lr", steps)?;
        if only_a & only_b != 0
            || (refuse_end && (only_a | only_b) & end_bit(word) != 0)
            || endangered
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Same-core candidates in creation order, grouped by their lookahead key.
/// Two kernels of one core merge only if, item by item, their own lookaheads
/// agree on that item's danger set plus END (`compatible`'s endangered and
/// recovery-END refusals), and identical kernels agree everywhere. An admitted
/// merge preserves the projection, so a state's group never changes; scanning
/// its group in creation order finds the same first identical or mergeable
/// candidate as scanning the whole core. Completion-only cores have no
/// outgoing transitions and must keep distinct caller lookaheads separate
/// until lowering. Their key includes the full lookahead and names one state.
/// Owner lookaheads participate only in `compatible`.
#[derive(Default)]
struct CoreCandidates {
    all: Vec<usize>,
    projected: HashMap<Vec<u64>, Vec<usize>>,
}

/// The kernel's lookahead key, written into reused scratch. An optional
/// danger mask restricts the key to mandatory agreements for a merge.
fn projection(
    kernel: &[LookItem],
    danger: Option<&[Bits]>,
    key: &mut Vec<u64>,
    budget: &Budget,
) -> Result<(), CompileError> {
    let words = kernel.first().map_or(0, |item| item.look.0.len());
    let len = kernel.len().saturating_mul(words);
    budget.work("lr", len)?;
    key.clear();
    super::reserve(key, len, budget)?;
    if let Some(danger) = danger {
        for (item, mask) in kernel.iter().zip(danger) {
            for (word, &m) in mask.0.iter().enumerate() {
                key.push(item.look.0[word] & (m | end_bit(word)));
            }
        }
    } else {
        for item in kernel {
            key.extend_from_slice(&item.look.0);
        }
    }
    Ok(())
}

/// Grammar-wide terminal FOLLOW per internal token: the internal tokens that
/// may come next, and whether an external (no known spelling) may. Extras may
/// follow every token; the start root is followed by END only and standalone
/// extra roots by anything.
fn token_follow(model: &Model<'_>) -> Result<Vec<(Vec<usize>, bool)>, CompileError> {
    let budget = &model.budget;
    let count = model.terminal_count;
    let tokens = model.grammar.tokens.len();
    let variables = model.grammar.variables.len();
    let roots = model.refs.len();
    super::storage::<Bits>(budget, variables + count)?;
    let mut follow = (0..variables)
        .map(|_| Bits::new(count, budget))
        .collect::<Result<Vec<_>, _>>()?;
    let lhs = |production: usize, follow: &[Bits]| -> Result<Bits, CompileError> {
        if production >= roots {
            model.roots[production - roots].look.copy(budget)
        } else {
            let v = model
                .variable(model.prods[production].lhs)
                .ok_or_else(|| CompileError::new("lr", "invalid grammar production lhs"))?;
            follow[v].copy(budget)
        }
    };
    loop {
        let mut changed = false;
        for item in &model.items {
            budget.work("lr", 1)?;
            let Some(v) = item.next.and_then(|next| model.variable(next)) else {
                continue;
            };
            changed |= follow[v].union(&item.tail_first, budget)?;
            if item.tail_nullable {
                let from = lhs(item.production, &follow)?;
                changed |= follow[v].union(&from, budget)?;
            }
        }
        if !changed {
            break;
        }
    }
    let mut extras = Bits::new(count, budget)?;
    for &extra in &model.grammar.extra_symbols {
        budget.work("lr", 1)?;
        extras.union(&model.first_of(extra)?, budget)?;
    }
    let mut terminal = (0..count)
        .map(|_| extras.copy(budget))
        .collect::<Result<Vec<_>, _>>()?;
    for item in &model.items {
        budget.work("lr", 1)?;
        let Some(next) = item.next else {
            continue;
        };
        for symbol in model.equivalents(next).into_iter().flatten() {
            let Some(t) = model.terminal(symbol) else {
                continue;
            };
            terminal[t].union(&item.tail_first, budget)?;
            if item.tail_nullable {
                let from = lhs(item.production, &follow)?;
                terminal[t].union(&from, budget)?;
            }
        }
    }
    super::storage::<(Vec<usize>, bool)>(budget, tokens)?;
    let mut out = Vec::with_capacity(tokens);
    for set in terminal.iter().skip(1).take(tokens) {
        let mut next = Vec::new();
        let mut opaque = false;
        for f in set.iter() {
            budget.work("lr", 1)?;
            if f > tokens {
                opaque = true;
            } else if f > 0 {
                super::grow(&mut next, budget)?;
                next.push(f - 1);
            }
        }
        out.push((next, opaque));
    }
    Ok(out)
}

/// Directed lexical conflict rows over the terminal space: `rows[new]` holds
/// the valid terminals beside which `new` may not be added (law and evidence:
/// `crate::lexgen::merge_conflicts_with_budget`). `Model::pinned` terminals
/// are never imported, so their rows are full. A valid external or END
/// conflicts with no imported spelled token: the scanner reads only external
/// validity, and the internal lexer only gains a token on input the state
/// rejected. A token conflicting with every token has a full row as well.
struct LexicalConflicts {
    rows: Vec<Bits>,
    reuse_rivals: Vec<Vec<usize>>,
    rivals_bounded: bool,
    word: Option<crate::lexgen::WordInteractions>,
}

fn lexical_conflicts(model: &Model<'_>) -> Result<LexicalConflicts, CompileError> {
    let budget = &model.budget;
    let count = model.terminal_count;
    let follow = token_follow(model)?;
    let interactions = crate::lexgen::merge_conflicts_with_budget(model.grammar, &follow, budget)?;
    let matrix = interactions.merge_conflicts;
    super::storage::<bool>(budget, count)?;
    let mut total: Vec<bool> = (0..count).map(|t| model.pinned.contains(t)).collect();
    for (n, row) in matrix.iter().enumerate() {
        budget.work("lr", 1 + row.len())?;
        if row.iter().enumerate().all(|(e, &clash)| clash || e == n) {
            total[1 + n] = true;
        }
    }
    let all = Bits::all(count, budget)?;
    super::storage::<Bits>(budget, count)?;
    let mut rows = Vec::with_capacity(count);
    for t in 0..count {
        budget.work("lr", 1 + count)?;
        if total[t] {
            rows.push(all.copy(budget)?);
            continue;
        }
        let mut row = Bits::new(count, budget)?;
        for (e, &clash) in matrix[t - 1].iter().enumerate() {
            if clash {
                row.insert(1 + e, budget)?;
            }
        }
        rows.push(row);
    }
    Ok(LexicalConflicts {
        rows,
        reuse_rivals: interactions.reuse_rivals,
        rivals_bounded: interactions.bounded,
        word: interactions.word,
    })
}

struct Graph<'m, 'g> {
    model: &'m Model<'g>,
    states: Vec<RawState>,
    cores: HashMap<usize, CoreCandidates>,
    work: VecDeque<usize>,
    closure: Closure,
    // Goto kernel scratch per symbol slot (terminals, then variables). A goto
    // that joins an existing state leaves only a cleared buffer behind; only a
    // new state copies its kernel out at its exact size.
    buckets: Vec<Vec<LookItem>>,
    // Reused probe scratch: the LR(0) core key, the danger projection and the
    // projection group's candidates.
    core_key: Vec<u32>,
    projected: Vec<u64>,
    candidates: Vec<usize>,
    // Summaries of accepted probes are scratch, not new retained table cells.
    summaries: Option<(Bits, Bits)>,
    /// Per terminal: the valid terminals beside which it may not be added
    /// (`crate::lexgen::merge_conflicts_with_budget`).
    conflicts: Vec<Bits>,
    reuse_rivals: Vec<Vec<usize>>,
    rivals_bounded: bool,
    word: Option<crate::lexgen::WordInteractions>,
    danger: super::danger::Danger,
}

impl<'m, 'g> Graph<'m, 'g> {
    fn new(
        model: &'m Model<'g>,
        precedence: &conflicts::Precedence,
        law: MergeLaw,
        public: Option<&super::public::Profile>,
    ) -> Result<Self, CompileError> {
        let budget = &model.budget;
        let LexicalConflicts {
            rows: conflicts,
            reuse_rivals,
            rivals_bounded,
            word,
        } = lexical_conflicts(model)?;
        let danger = super::danger::Danger::new(model, precedence, &conflicts, law, public)?;
        Ok(Self {
            model,
            states: Vec::new(),
            cores: HashMap::new(),
            work: VecDeque::new(),
            closure: Closure::new(model.items.len(), budget)?,
            buckets: Vec::new(),
            core_key: Vec::new(),
            projected: Vec::new(),
            candidates: Vec::new(),
            summaries: None,
            conflicts,
            reuse_rivals,
            rivals_bounded,
            word,
            danger,
        })
    }

    /// Merging must not change any state's tokenization of valid input: a
    /// lookahead only one side has may not conflict lexically with the other
    /// side's valid tokens. TOML `_inline_value -> integer •` in a pair
    /// (external line end) and in an array (`\n`, `,`, `]`) stay apart: the
    /// newline token is spelled by separators alone.
    fn lexically_compatible(
        &self,
        id: usize,
        new: &Bits,
        new_valid: &Bits,
        skip_end: bool,
    ) -> Result<bool, CompileError> {
        let budget = &self.model.budget;
        let state = &self.states[id];
        let clashes = |extra: &Bits, valid: &Bits| -> Result<bool, CompileError> {
            budget.work("lr", extra.word_count(extra.word_mask()))?;
            for word in extra.word_indices(extra.word_mask()) {
                // Only terminals newly exposed by the merge can change lexing.
                let mut added = extra.0[word] & !valid.0[word];
                while added != 0 {
                    budget.work("lr", 1)?;
                    let t = word * 64 + added.trailing_zeros() as usize;
                    added &= added - 1;
                    if skip_end && t == super::model::END {
                        continue;
                    }
                    if self.conflicts[t].intersects(valid, budget)? {
                        return Ok(true);
                    }
                }
            }
            Ok(false)
        };
        Ok(!clashes(new, &state.valid_terminals)? && !clashes(&state.kernel_look, new_valid)?)
    }

    fn recycle_kernel(
        &mut self,
        kernel: &mut Vec<LookItem>,
        summary: Option<(Bits, u64, Bits)>,
    ) -> Result<(), CompileError> {
        let budget = &self.model.budget;
        budget.work("lr", kernel.len())?;
        kernel.clear();
        if let Some((kernel_look, _, valid_terminals)) = summary {
            self.summaries = Some((kernel_look, valid_terminals));
        }
        Ok(())
    }

    /// The probe's kernel lookahead union, its word mask including origin
    /// lookaheads, and its valid terminals (kernel lookaheads plus the core's
    /// fixed shifts). Only a merge test or a new state needs them, so an
    /// identical-kernel probe never builds them.
    fn summarize(
        &mut self,
        kernel: &[LookItem],
        same_core: Option<usize>,
    ) -> Result<(Bits, u64, Bits), CompileError> {
        let budget = &self.model.budget;
        let (mut kernel_look, mut valid_terminals) = match self.summaries.take() {
            Some(summaries) => summaries,
            None => (
                Bits::new(self.model.terminal_count, budget)?,
                Bits::new(self.model.terminal_count, budget)?,
            ),
        };
        // Both callers supply a singleton root or a nonempty goto kernel.
        let first = kernel
            .first()
            .ok_or_else(|| CompileError::new("lr", "empty root or goto kernel"))?;
        kernel_look.overwrite(&first.look, budget)?;
        let mut origin_mask = 0;
        for (index, item) in kernel.iter().enumerate() {
            // `union` charges the item visit; the first item's is `overwrite`.
            if index != 0 {
                kernel_look.union(&item.look, budget)?;
            }
            budget.work("lr", item.origins.len())?;
            for (_, look) in item.origins.iter() {
                origin_mask |= look.word_mask();
            }
        }
        let kernel_word_mask = kernel_look.word_mask() | origin_mask;
        // Every candidate for this core has exactly the same shift terminals.
        valid_terminals.overwrite(&kernel_look, budget)?;
        if let Some(first) = same_core {
            valid_terminals.union(&self.states[first].shift_terminals, budget)?;
        }
        Ok((kernel_look, kernel_word_mask, valid_terminals))
    }

    /// Intern the goto (or root) kernel held in the scratch `kernel`; it is
    /// left empty, its capacity kept for the caller's next goto. `core` is the
    /// kernel's LR(0) core when the caller already knows it (`Danger::goto`).
    fn intern(
        &mut self,
        domain: usize,
        kernel: &mut Vec<LookItem>,
        core: Option<usize>,
    ) -> Result<usize, CompileError> {
        let key = self.core_key_for(domain, kernel, core)?;
        let same_core = self
            .cores
            .get(&key)
            .and_then(|core| core.all.first())
            .copied();
        let pure_completion = self.danger.is_pure_completion(key);
        let (matched, summary) =
            self.try_merge_existing(key, same_core, pure_completion, kernel)?;
        if let Some(id) = matched {
            return Ok(id);
        }
        self.create_state(domain, key, same_core, pure_completion, kernel, summary)
    }

    fn core_key_for(
        &mut self,
        domain: usize,
        kernel: &[LookItem],
        core: Option<usize>,
    ) -> Result<usize, CompileError> {
        if let Some(core) = core {
            return Ok(core);
        }
        let budget = &self.model.budget;
        let mut core_key = std::mem::take(&mut self.core_key);
        core_key.clear();
        super::reserve(&mut core_key, kernel.len() + 1, budget)?;
        core_key.extend(kernel.iter().map(|item| item.id));
        core_key.push(u32::try_from(domain).unwrap_or(u32::MAX));
        let key = self.danger.core(&core_key, budget)?;
        self.core_key = core_key;
        Ok(key)
    }

    fn try_merge_existing(
        &mut self,
        key: usize,
        same_core: Option<usize>,
        pure_completion: bool,
        kernel: &mut Vec<LookItem>,
    ) -> Result<MergeSummary, CompileError> {
        let Some(first) = same_core else {
            return Ok((None, None));
        };
        let budget = &self.model.budget;
        // Built at the first merge test (once, not per candidate) or for a new state.
        let mut summary: Option<(Bits, u64, Bits)> = None;
        // The probe leaves the key in `self.projected` for a new state below.
        let mut candidates = std::mem::take(&mut self.candidates);
        candidates.clear();
        projection(
            kernel,
            (!pure_completion).then_some(self.states[first].danger.as_slice()),
            &mut self.projected,
            budget,
        )?;
        let ids = self
            .cores
            .get(&key)
            .and_then(|core| core.projected.get(self.projected.as_slice()))
            .map_or(&[][..], Vec::as_slice);
        if pure_completion && let Some(&id) = ids.first() {
            self.candidates = candidates;
            self.recycle_kernel(kernel, None)?;
            return Ok((Some(id), None));
        }
        budget.work("lr", ids.len())?;
        super::reserve(&mut candidates, ids.len(), budget)?;
        candidates.extend_from_slice(ids);
        let mut matched = None;
        for &id in &candidates {
            if self.merge_candidate_state(id, kernel, same_core, &mut summary)? {
                matched = Some(id);
                break;
            }
        }
        self.candidates = candidates;
        if matched.is_some() {
            self.recycle_kernel(kernel, summary)?;
            return Ok((matched, None));
        }
        Ok((None, summary))
    }

    fn merge_candidate_state(
        &mut self,
        id: usize,
        kernel: &[LookItem],
        same_core: Option<usize>,
        summary: &mut Option<(Bits, u64, Bits)>,
    ) -> Result<bool, CompileError> {
        let budget = &self.model.budget;
        // A state's owner attribution belongs to the first path that creates
        // its LR(1) kernel: a later path with an identical kernel (ids and
        // lookaheads) joins it without adding owners.
        // Equality of already-charged kernels, no growth (`Bits::same`).
        budget.work("lr", 1)?;
        let mut identical = true;
        for (old, new) in self.states[id].kernel.iter().zip(kernel.iter()) {
            if !old.look.same(&new.look, budget)? {
                identical = false;
                break;
            }
        }
        if identical {
            return Ok(true);
        }
        if summary.is_none() {
            *summary = Some(self.summarize(kernel, same_core)?);
        }
        let Some((kernel_look, kernel_word_mask, valid_terminals)) = summary.as_ref() else {
            unreachable!("summary built above");
        };
        if !compatible(
            &self.states[id].kernel,
            kernel,
            self.states[id].kernel_word_mask | *kernel_word_mask,
            &self.states[id].danger,
            true,
            budget,
        )? || !self.lexically_compatible(id, kernel_look, valid_terminals, false)?
        {
            return Ok(false);
        }
        let kernel_word_mask = *kernel_word_mask;
        let state = &mut self.states[id];
        let mut changed = false;
        for (old, new) in state.kernel.iter_mut().zip(kernel.iter()) {
            changed |= old.look.union(&new.look, budget)?;
            changed |= old.origins.merge(&new.origins, budget)?;
        }
        if !changed {
            return Ok(true);
        }
        state.kernel_word_mask |= kernel_word_mask;
        if state.kernel_look.union(kernel_look, budget)? {
            state.valid_terminals.union(kernel_look, budget)?;
        }
        // A queued state may receive several kernel updates before its turn.
        // Only its kernel and fixed shift set participate in interning; expand
        // the final closure once at dequeue.
        state.items_dirty = true;
        if !state.queued {
            state.queued = true;
            super::enqueue(&mut self.work, id, budget)?;
        }
        Ok(true)
    }

    fn create_state(
        &mut self,
        domain: usize,
        key: usize,
        same_core: Option<usize>,
        pure_completion: bool,
        kernel: &mut Vec<LookItem>,
        summary: Option<(Bits, u64, Bits)>,
    ) -> Result<usize, CompileError> {
        let budget = &self.model.budget;
        let (kernel_look, kernel_word_mask, mut valid_terminals) = match summary {
            Some(summary) => summary,
            None => self.summarize(kernel, same_core)?,
        };
        let shift_terminals = same_core
            .map(|id| self.states[id].shift_terminals.copy(budget))
            .transpose()?;
        let id = self.states.len();
        if id >= u32::MAX as usize {
            return Err(CompileError::new("lr", "state id space exhausted"));
        }
        // A new state retains its kernel: copy it out of the scratch at its
        // exact size (the scratch keeps its capacity for later gotos).
        super::storage::<LookItem>(budget, kernel.len())?;
        let mut owned = Vec::with_capacity(kernel.len());
        owned.append(kernel);
        let kernel = owned;
        let (items, shift_terminals, items_dirty) = if let Some(shifts) = shift_terminals {
            (Vec::new(), shifts, true)
        } else {
            let items = self.closure.expand(self.model, &kernel, Vec::new(), None)?;
            let mut shifts = Bits::new(self.model.terminal_count, budget)?;
            for item in &items {
                budget.work("lr", 1)?;
                if let Some(terminal) = self.model.items[item.id as usize]
                    .next
                    .and_then(|next| self.model.terminal(next))
                {
                    shifts.insert(terminal, budget)?;
                }
            }
            valid_terminals.union(&shifts, budget)?;
            (items, shifts, false)
        };
        let danger = if let Some(first) = same_core {
            self.states[first]
                .danger
                .iter()
                .map(|bits| bits.copy(budget))
                .collect::<Result<Vec<_>, _>>()?
        } else {
            super::storage::<u32>(budget, kernel.len())?;
            let ids = kernel.iter().map(|item| item.id).collect::<Vec<_>>();
            self.danger.kernel(self.model, key, &ids)?
        };
        // Retained cells: the state and its kernel items. Goto kernels that
        // join an existing state are scratch and are charged as work only.
        budget.cells("lr", 1 + kernel.len())?;
        super::grow(&mut self.states, budget)?;
        self.states.push(RawState {
            domain,
            core: key,
            kernel,
            items,
            transitions: Vec::new(),
            kernel_look,
            kernel_word_mask,
            shift_terminals,
            danger,
            valid_terminals,
            closure_core: same_core.unwrap_or(id),
            items_dirty,
            queued: true,
        });
        self.register_core_state(key, id, same_core, pure_completion)?;
        super::enqueue(&mut self.work, id, budget)?;
        Ok(id)
    }

    fn register_core_state(
        &mut self,
        key: usize,
        id: usize,
        same_core: Option<usize>,
        pure_completion: bool,
    ) -> Result<(), CompileError> {
        let budget = &self.model.budget;
        if !self.cores.contains_key(&key) && self.cores.len() == self.cores.capacity() {
            let capacity = self.cores.capacity().saturating_mul(2).max(4);
            super::storage::<(usize, CoreCandidates)>(budget, capacity)?;
            // Resizing moves the per-core index: member ids and exact-set keys.
            for core in self.cores.values() {
                budget.work("lr", 1 + core.all.len() + core.projected.len())?;
            }
            self.cores.reserve(capacity - self.cores.len());
        }
        if same_core.is_none() {
            // A known core's key was computed by the probe.
            projection(
                &self.states[id].kernel,
                (!pure_completion).then_some(self.states[id].danger.as_slice()),
                &mut self.projected,
                budget,
            )?;
        }
        let core = self.cores.entry(key).or_default();
        super::grow(&mut core.all, budget)?;
        core.all.push(id);
        budget.work("lr", 1)?;
        if !core.projected.contains_key(self.projected.as_slice()) {
            super::storage::<u64>(budget, self.projected.len())?;
            super::storage::<(Vec<u64>, Vec<usize>)>(budget, 1)?;
            core.projected.insert(self.projected.clone(), Vec::new());
        }
        let Some(members) = core.projected.get_mut(self.projected.as_slice()) else {
            return Ok(());
        };
        super::grow(members, budget)?;
        members.push(id);
        Ok(())
    }

    /// The END twins (`super::twins`) among the reachable finished states:
    /// same-core pairs that would join but for the recovery-END refusal, i.e.
    /// `compatible` without it and lexical compatibility with END spelling
    /// nothing.
    fn twins(&self, reachable: &[bool]) -> Result<super::twins::Twins, CompileError> {
        let budget = &self.model.budget;
        let mut twins = super::twins::Twins::default();
        for (id, b) in self.states.iter().enumerate() {
            budget.work("lr", 1)?;
            if !reachable[id] {
                continue;
            }
            let pure = self.danger.is_pure_completion(b.core);
            twins.record(b.core, id, &b.kernel, &b.danger, budget, |other| {
                let a = &self.states[other];
                let mask = a.kernel_word_mask | b.kernel_word_mask;
                if !compatible(&a.kernel, &b.kernel, mask, &a.danger, false, budget)?
                    || !self.lexically_compatible(
                        other,
                        &b.kernel_look,
                        &b.valid_terminals,
                        true,
                    )?
                {
                    return Ok(false);
                }
                if !pure {
                    return Ok(true);
                }
                Ok(
                    !compatible(&a.kernel, &b.kernel, mask, &a.danger, true, budget)?
                        || !self.lexically_compatible(
                            other,
                            &b.kernel_look,
                            &b.valid_terminals,
                            false,
                        )?,
                )
            })?;
        }
        Ok(twins)
    }

    fn finish(&mut self) -> Result<(), CompileError> {
        let model = self.model;
        let budget = &model.budget;
        let count = model.terminal_count + model.grammar.variables.len();
        if self.buckets.len() != count {
            super::storage::<Vec<LookItem>>(budget, count)?;
            self.buckets = (0..count).map(|_| Vec::new()).collect();
        }
        let slot = |symbol: Sym| {
            model
                .terminal(symbol)
                .unwrap_or_else(|| model.terminal_count + model.variable(symbol).unwrap_or(0))
        };
        // Symbols whose bucket is nonempty, in first-seen order.
        let mut touched: Vec<Sym> = Vec::new();
        while let Some(id) = self.work.pop_front() {
            budget.work("lr", 1)?;
            self.states[id].queued = false;
            if self.states[id].items_dirty {
                let previous = std::mem::take(&mut self.states[id].items);
                let layout = previous
                    .is_empty()
                    .then(|| self.states[self.states[id].closure_core].items.as_slice());
                let items =
                    self.closure
                        .expand(model, &self.states[id].kernel, previous, layout)?;
                self.states[id].items = items;
                self.states[id].items_dirty = false;
            }
            let domain = self.states[id].domain;
            // One step per item visit and one per goto kernel push.
            budget.work("lr", self.states[id].items.len())?;
            for item in &self.states[id].items {
                let Some(next) = self.model.items[item.id as usize].next else {
                    continue;
                };
                for next in self.model.equivalents(next).into_iter().flatten() {
                    budget.work("lr", 1)?;
                    let kernel = &mut self.buckets[slot(next)];
                    if kernel.is_empty() {
                        super::room(&mut touched, budget)?;
                        touched.push(next);
                    }
                    super::room(kernel, budget)?;
                    kernel.push(LookItem {
                        id: item.id + 1,
                        look: item.look.share(),
                        origins: item.origins.copy(budget)?,
                    });
                }
            }
            super::storage::<(Sym, usize)>(budget, touched.len())?;
            budget.cells("lr", touched.len())?;
            let mut transitions = Vec::with_capacity(touched.len());
            super::sort_work(budget, touched.len())?;
            touched.sort_unstable();
            for &symbol in &touched {
                budget.work("lr", 1)?;
                let index = slot(symbol);
                let mut kernel = std::mem::take(&mut self.buckets[index]);
                let core = self.danger.goto(self.states[id].core, symbol, budget)?;
                let target = self.intern(domain, &mut kernel, core)?;
                debug_assert!(kernel.is_empty());
                self.buckets[index] = kernel;
                transitions.push((symbol, target));
            }
            touched.clear();
            self.states[id].transitions = transitions;
        }
        Ok(())
    }
}

fn reachable(
    graph: &Graph<'_, '_>,
    entries: &[usize],
    vocab: Option<&crate::vocab::Vocab>,
) -> Result<(Vec<bool>, Vec<usize>), CompileError> {
    let budget = &graph.model.budget;
    let publish = vocab.is_some();
    super::storage::<bool>(budget, graph.states.len())?;
    budget.work("lr", graph.states.len())?;
    let mut seen = vec![false; graph.states.len()];
    let mut discovery = Vec::new();
    if publish {
        super::storage::<usize>(budget, graph.states.len())?;
        discovery.resize(graph.states.len(), usize::MAX);
    }
    let mut work = VecDeque::new();
    let discover = |entry: usize, seen: &mut [bool], work: &mut VecDeque<usize>| {
        budget.work("lr", 1)?;
        if !std::mem::replace(&mut seen[entry], true) {
            super::enqueue(work, entry, budget)?;
        }
        Ok::<_, CompileError>(())
    };
    let mut gotos = Vec::new();
    let mut successors = |entry: usize, seen: &mut [bool], work: &mut VecDeque<usize>| {
        let transitions = &graph.states[entry].transitions;
        let search = 1 + transitions.len().checked_ilog2().unwrap_or(0) as usize;
        budget.work("lr", 1 + 2 * search)?;
        let external = transitions.partition_point(|(sym, _)| sym.kind < SymKind::External);
        let after = transitions.partition_point(|(sym, _)| sym.kind <= SymKind::External);
        for &(_, target) in transitions[external..after]
            .iter()
            .chain(&transitions[..external])
        {
            discover(target, seen, work)?;
        }
        if let Some(vocab) = vocab {
            gotos.clear();
            super::reserve(&mut gotos, transitions.len() - after, budget)?;
            for &(symbol, target) in &transitions[after..] {
                budget.work("lr", 1)?;
                let id = vocab.id(symbol).ok_or_else(|| {
                    CompileError::new("lr", "absent public goto symbol during discovery")
                })?;
                gotos.push((id, target));
            }
            super::sort_work(budget, gotos.len())?;
            gotos.sort_unstable();
            for &(_, target) in &gotos {
                discover(target, seen, work)?;
            }
        } else {
            for &(_, target) in &transitions[after..] {
                discover(target, seen, work)?;
            }
        }
        Ok::<_, CompileError>(())
    };
    let (&start, extras) = entries
        .split_first()
        .ok_or_else(|| CompileError::new("lr", "parser has no start entry"))?;
    discover(start, &mut seen, &mut work)?;
    for &entry in extras {
        if publish {
            // An extra's execution-only entry has no public rank. Start its
            // consuming successors alongside the ordinary start state.
            seen[entry] = true;
            successors(entry, &mut seen, &mut work)?;
        } else {
            discover(entry, &mut seen, &mut work)?;
        }
    }
    let mut rank = 0;
    while let Some(id) = work.pop_front() {
        if publish {
            discovery[id] = rank;
            rank += 1;
        }
        successors(id, &mut seen, &mut work)?;
    }
    Ok((seen, discovery))
}

/// The execution-merged automaton, its lexicon, and the caller-local public
/// observation automaton (empty when compiled without a public vocabulary).
type Built = (
    Automaton,
    super::minimize::Lexicon,
    super::PublicObservation,
);

#[allow(clippy::too_many_lines)]
pub(super) fn build(
    grammar: &PreparedGrammar,
    vocab: Option<&crate::vocab::Vocab>,
    budget: &Budget,
    law: MergeLaw,
) -> Result<Built, CompileError> {
    let model = Model::new(grammar, budget)?;
    let precedence = conflicts::Precedence::new(&model)?;
    let profile = vocab
        .map(|vocab| super::public::Profile::new(grammar, vocab, &model.refs, budget))
        .transpose()?;
    let mut graph = Graph::new(&model, &precedence, law, profile.as_ref())?;
    super::storage::<usize>(budget, model.roots.len())?;
    let mut entries = Vec::with_capacity(model.roots.len());
    for (domain, root) in model.roots.iter().enumerate() {
        super::storage::<LookItem>(budget, 1)?;
        let mut kernel = vec![LookItem {
            id: root.item,
            look: root.look.copy(budget)?,
            origins: Origins::default(),
        }];
        entries.push(graph.intern(domain, &mut kernel, None)?);
    }
    graph.finish()?;
    let (reachable, discovery) = reachable(&graph, &entries, vocab)?;
    let twins = graph.twins(&reachable)?;
    let reduction_words = super::reserved::reduction_words(&model, &graph.states, &reachable)?;
    super::storage::<super::LrState>(budget, graph.states.len())?;
    budget.work("lr", graph.states.len())?;
    let mut states = Vec::with_capacity(graph.states.len());
    let mut lowering = conflicts::Scratch::new(&model)?;
    for (id, state) in graph.states.iter().enumerate() {
        states.push(if reachable[id] {
            conflicts::lower(
                &model,
                &precedence,
                &mut lowering,
                state,
                id,
                &entries,
                reduction_words.get(id).map(Vec::as_slice),
            )?
        } else {
            super::LrState::default()
        });
    }
    // Discover over sorted grammar transitions plus extra-entry edges. Re-running
    // this BFS after lookahead propagation makes numbering independent of how
    // often a merged state had to be revisited. Discard superseded unreachable
    // construction states, but retain statically suppressed grammar transitions.
    super::storage::<u32>(budget, states.len())?;
    super::storage::<usize>(budget, 1)?;
    let mut remap = vec![u32::MAX; states.len()];
    let mut order = vec![entries[0]];
    remap[entries[0]] = 0;
    let mut cursor = 0;
    let mut edges = Vec::new();
    while cursor < order.len() {
        budget.work("lr", 1)?;
        let old = order[cursor];
        edges.clear();
        let transitions = &graph.states[old].transitions;
        if edges.capacity() < transitions.len() {
            super::storage::<(Sym, usize)>(budget, transitions.len())?;
            edges.reserve_exact(transitions.len());
        }
        budget.work("lr", transitions.len())?;
        edges.extend_from_slice(transitions);
        for (symbol, actions) in &states[old].actions {
            budget.work("lr", 1)?;
            for action in actions {
                budget.work("lr", 1)?;
                if let LrAction::Shift { state, extra: true } = action {
                    super::grow(&mut edges, budget)?;
                    edges.push((*symbol, *state as usize));
                }
            }
        }
        super::sort_work(budget, edges.len())?;
        edges.sort_unstable();
        edges.dedup();
        for &(_, next) in &edges {
            budget.work("lr", 1)?;
            if remap[next] == u32::MAX {
                remap[next] = u32::try_from(order.len())
                    .map_err(|_| CompileError::new("lr", "state id space exhausted"))?;
                super::grow(&mut order, budget)?;
                order.push(next);
            }
        }
        cursor += 1;
    }
    super::storage::<u32>(budget, order.len())?;
    let core = order
        .iter()
        .map(|&old| u32::try_from(graph.states[old].core).unwrap_or(u32::MAX))
        .collect();
    super::storage::<super::LrState>(budget, order.len())?;
    let mut output = Vec::with_capacity(order.len());
    for &old in &order {
        budget.work("lr", 1)?;
        let mut state = std::mem::take(&mut states[old]);
        for (_, actions) in &mut state.actions {
            budget.work("lr", 1)?;
            for action in actions {
                budget.work("lr", 1)?;
                if let LrAction::Shift { state, .. } = action {
                    *state = remap[*state as usize];
                }
            }
        }
        for (_, target) in state.gotos.iter_mut().chain(&mut state.repetition_shifts) {
            budget.work("lr", 1)?;
            *target = remap[*target as usize];
        }
        output.push(state);
    }
    // Lexical facts for the merge: the same token-conflict rows that
    // `Graph::lexically_compatible` applies during construction.
    let mut index = HashMap::new();
    for state in &output {
        budget.work("lr", 1 + state.actions.len())?;
        for (sym, _) in &state.actions {
            if let Some(t) = model.terminal(*sym) {
                index.insert(*sym, t);
            }
        }
    }
    // Finished-state compaction must preserve the borrowed word recognizer's
    // non-keyword rivals. CLI 0.25.10 keyword-juxtaposition-probe: "^" or "a"
    // blocks `end` imports, whereas "^" alone does not. Construction retains
    // item lookahead correlations; this post-lowering pass has only rows.
    if let Some(words) = &graph.word {
        let word = words.word + 1;
        for (n, &keyword) in words.keywords.iter().enumerate() {
            if !keyword {
                continue;
            }
            budget.work("lr", words.rivals.len())?;
            for (e, &rival) in words.rivals.iter().enumerate() {
                if !rival || e == words.word || words.keywords[e] {
                    continue;
                }
                if graph.conflicts[word].contains(e + 1) {
                    graph.conflicts[n + 1].insert(e + 1, budget)?;
                }
                if graph.conflicts[e + 1].contains(word) {
                    graph.conflicts[e + 1].insert(n + 1, budget)?;
                }
            }
        }
    }
    let twins = twins.output(&remap, budget)?;
    let lexicon = super::minimize::Lexicon {
        core,
        index,
        clash: std::mem::take(&mut graph.conflicts),
        terminal_count: model.terminal_count,
        law,
    };
    let public_observation = if let Some(profile) = &profile {
        super::storage::<u32>(budget, lexicon.core.len())?;
        super::storage::<usize>(budget, order.len())?;
        budget.work("lr", order.len())?;
        let discovery: Vec<_> = order.iter().map(|&old| discovery[old]).collect();
        let cohorts: Vec<u32> = lexicon
            .core
            .iter()
            .map(|&c| graph.danger.publication_cohort(c as usize))
            .collect();

        super::minimize::public_merge(
            &output,
            &cohorts,
            &discovery,
            &twins,
            &lexicon,
            &profile.reductions.context,
            budget,
        )?
    } else {
        super::PublicObservation::default()
    };
    super::storage::<super::RawEndProvenance>(budget, order.len())?;
    let mut raw_provenance = Vec::with_capacity(order.len());
    for &old in &order {
        let raw = &graph.states[old];
        budget.work("lr", 1 + raw.items.len())?;
        let mut prov = super::RawEndProvenance::default();
        for item in &raw.items {
            let meta = &model.items[item.id as usize];
            let flat = &model.prods[meta.production];
            if meta.next.is_none() {
                if item.look.contains(super::model::END) {
                    prov.has_native_end_reduce = true;
                }
            } else if meta.dot > 0 {
                if flat.symbols[meta.dot..]
                    .iter()
                    .any(|&sym| model.terminal(sym).is_some())
                {
                    prov.has_unshifted_mandatory_delim = true;
                }
                if let Some(lhs_var) = flat
                    .reference
                    .map(|r| r.variable)
                    .or_else(|| model.variable(flat.lhs).and_then(|v| u16::try_from(v).ok()))
                    && !prov.enclosing_nonterminals.contains(&lhs_var)
                {
                    super::grow(&mut prov.enclosing_nonterminals, budget)?;
                    prov.enclosing_nonterminals.push(lhs_var);
                }
            }
        }
        if prov.enclosing_nonterminals.len() > 1 {
            super::sort_work(budget, prov.enclosing_nonterminals.len())?;
            prov.enclosing_nonterminals.sort_unstable();
        }
        raw_provenance.push(prov);
    }
    super::storage::<super::ProdRef>(budget, model.refs.len())?;
    let mut automaton = super::minimize::merge(
        output,
        &raw_provenance,
        model.refs.clone(),
        &lexicon,
        &twins,
        budget,
    )?;
    automaton.lexical_reuse_rivals = graph.reuse_rivals;
    automaton.lexical_rivals_bounded = graph.rivals_bounded;
    Ok((automaton, lexicon, public_observation))
}
