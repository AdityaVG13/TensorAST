//! Indexed grammar, nullable/FIRST data, and immutable dotted-item metadata.

use super::bits::Bits;
use super::ProdRef;
use crate::compile::control::Budget;
use crate::compile::CompileError;
use crate::grammar::{PreparedGrammar, Production, Sym, SymKind, Visibility};
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;

pub(super) struct LookItem {
    pub id: u32,
    pub look: Bits,
    // Auxiliary productions inherit the originating syntax rule, per lookahead.
    // A shared repeat helper must not claim every rule that ever references it.
    pub origins: Origins,
}

/// An item's auxiliary owner lookaheads, sorted by owner. Broadcasts and gotos
/// share the immutable snapshot. Only a changed owner detaches the list.
#[derive(Default)]
pub(super) struct Origins(Option<Rc<Vec<(u16, Bits)>>>);

impl std::ops::Deref for Origins {
    type Target = [(u16, Bits)];

    fn deref(&self) -> &[(u16, Bits)] {
        match &self.0 {
            Some(values) => values,
            None => &[],
        }
    }
}

impl Origins {
    pub(super) fn from_vec(values: Vec<(u16, Bits)>, budget: &Budget) -> Result<Self, CompileError> {
        if values.is_empty() {
            return Ok(Self(None));
        }
        super::storage::<(usize, usize, Vec<(u16, Bits)>)>(budget, 1)?;
        Ok(Self(Some(Rc::new(values))))
    }

    pub(super) fn copy(&self, budget: &Budget) -> Result<Self, CompileError> {
        let Some(values) = &self.0 else {
            return Ok(Self::default());
        };
        budget.work("lr", 1)?;
        Ok(Self(Some(Rc::clone(values))))
    }

    fn writable(&mut self, budget: &Budget) -> Result<&mut Vec<(u16, Bits)>, CompileError> {
        if self
            .0
            .as_ref()
            .is_none_or(|values| Rc::strong_count(values) != 1)
        {
            super::storage::<(usize, usize, Vec<(u16, Bits)>)>(budget, 1)?;
            super::storage::<(u16, Bits)>(budget, self.len())?;
            let values = self
                .iter()
                .map(|(owner, look)| (*owner, look.share()))
                .collect();
            self.0 = Some(Rc::new(values));
        }
        self.0
            .as_mut()
            .and_then(Rc::get_mut)
            .ok_or_else(|| CompileError::new("lr", "shared origin list"))
    }

    pub(super) fn merge(&mut self, from: &Self, budget: &Budget) -> Result<bool, CompileError> {
        let Some(source) = &from.0 else {
            return Ok(false);
        };
        let Some(values) = &self.0 else {
            *self = from.copy(budget)?;
            return Ok(true);
        };
        budget.work("lr", 1)?;
        if Rc::ptr_eq(values, source) {
            return Ok(false);
        }
        let mut changed = false;
        for (owner, look) in from.iter() {
            changed |= self.merge_owner(*owner, look, budget)?;
        }
        Ok(changed)
    }

    pub(super) fn merge_owner(
        &mut self,
        owner: u16,
        look: &Bits,
        budget: &Budget,
    ) -> Result<bool, CompileError> {
        budget.work(
            "lr",
            1 + usize::BITS as usize - self.len().leading_zeros() as usize,
        )?;
        match self.binary_search_by_key(&owner, |entry| entry.0) {
            Ok(i) => {
                if let Some(values) = self.0.as_mut().and_then(Rc::get_mut) {
                    return values[i].1.union(look, budget);
                }
                let mut merged = self[i].1.copy(budget)?;
                if !merged.union(look, budget)? {
                    return Ok(false);
                }
                self.writable(budget)?[i].1 = merged;
            }
            Err(i) => {
                let into = self.writable(budget)?;
                super::grow(into, budget)?;
                budget.work("lr", into.len() - i)?;
                into.insert(i, (owner, look.copy(budget)?));
            }
        }
        Ok(true)
    }
}

pub(super) struct RawState {
    pub domain: usize,
    /// LR(0) core id (`danger::Danger::core`).
    pub core: usize,
    pub kernel: Vec<LookItem>,
    pub items: Vec<LookItem>,
    pub transitions: Vec<(Sym, usize)>,
    pub(super) kernel_look: Bits,
    // Includes auxiliary origin lookaheads as well as ordinary item lookaheads.
    pub(super) kernel_word_mask: u64,
    // Closure item identities depend only on the LR(0) core, not lookaheads or
    // auxiliary origins. Thus shifts are fixed even when a merge re-expands it.
    pub(super) shift_terminals: Bits,
    // Per kernel item: terminals a one-sided lookahead must avoid (LR(0)
    // facts of the core, shared by every state of it).
    pub(super) danger: Vec<Bits>,
    pub(super) valid_terminals: Bits,
    pub(super) closure_core: usize,
    pub(super) items_dirty: bool,
    pub(super) queued: bool,
}

/// Terminal index of END. Recovery observes reductions on END although it
/// never shifts: importing another caller's END can make a locally reducible
/// missing token shadow the caller's actual closer, so no merge imports END.
pub(super) const END: usize = 0;

/// END's bit in lookahead word `word` (see [`END`]).
pub(super) fn end_bit(word: usize) -> u64 {
    if word == END / 64 {
        1 << (END % 64)
    } else {
        0
    }
}

/// The reserved-word set a step's encoding selects: 0 is unannotated, `n`
/// selects `PreparedGrammar::reserved_sets[n - 1]`.
fn reserved_set(encoded: u16) -> Option<usize> {
    usize::from(encoded).checked_sub(1)
}

pub(super) struct FlatProd {
    pub(super) lhs: Sym,
    pub(super) reference: Option<ProdRef>,
    pub(super) symbols: Vec<Sym>,
    pub(super) first: u32,
}

pub(super) struct ItemMeta {
    pub(super) production: usize,
    pub(super) dot: usize,
    pub(super) next: Option<Sym>,
    pub(super) tail_first: Bits,
    pub(super) tail_nullable: bool,
}

/// A root domain: the start symbol (domain 0) or a standalone nonterminal extra.
pub(super) struct Root {
    pub(super) symbol: Sym,
    pub(super) item: u32,
    /// Lookahead seeding the root item: END for the start root, every
    /// terminal for an extra root (an extra may be followed by anything).
    pub(super) look: Bits,
}

pub(super) struct Model<'a> {
    pub(super) budget: Budget,
    pub(super) grammar: &'a PreparedGrammar,
    pub(super) terminal_count: usize,
    pub(super) refs: Vec<ProdRef>,
    pub(super) prods: Vec<FlatProd>,
    pub(super) items: Vec<ItemMeta>,
    pub(super) starts: Vec<Vec<u32>>,
    pub(super) roots: Vec<Root>,
    /// Terminals no merge imports: END, externals, and tokens an external
    /// also names (their validity reaches the scanner).
    pub(super) pinned: Bits,
    /// `PreparedGrammar::reserved_sets`, each sorted and deduplicated once.
    pub(super) reserved: Vec<Vec<Sym>>,
    first: Vec<Bits>,
    /// FIRST of each terminal, built once: `first_of` shares these immutable
    /// singletons instead of allocating one per query (millions in scala).
    terminal_first: Vec<Bits>,
    nullable: Vec<bool>,
}

impl<'a> Model<'a> {
    pub(super) fn new(grammar: &'a PreparedGrammar, budget: &Budget) -> Result<Self, CompileError> {
        budget.work("lr", 1)?;
        Self::validate_limits(grammar)?;
        let terminal_count = 1 + grammar.tokens.len() + grammar.externals.len();
        let n = grammar.variables.len();
        super::storage::<Vec<u32>>(budget, n)?;
        super::storage::<Bits>(budget, n)?;
        super::storage::<bool>(budget, n)?;
        let first = (0..n)
            .map(|_| Bits::new(terminal_count, budget))
            .collect::<Result<_, _>>()?;
        super::storage::<Bits>(budget, terminal_count)?;
        let terminal_first = (0..terminal_count)
            .map(|t| Bits::singleton(terminal_count, t, budget))
            .collect::<Result<_, _>>()?;
        let mut model = Self {
            budget: budget.clone(),
            grammar,
            terminal_count,
            refs: Vec::new(),
            prods: Vec::new(),
            items: Vec::new(),
            starts: vec![Vec::new(); grammar.variables.len()],
            roots: Vec::new(),
            pinned: Bits::new(terminal_count, budget)?,
            reserved: Vec::new(),
            first,
            terminal_first,
            nullable: vec![false; grammar.variables.len()],
        };
        model.validate_externals()?;
        model.collect_productions()?;
        model.compute_first()?;
        let roots = model.collect_extra_roots()?;
        model.build_dotted_items()?;
        model.build_roots(roots)?;
        model.build_pinned_and_reserved()?;
        Ok(model)
    }

    fn validate_limits(grammar: &PreparedGrammar) -> Result<(), CompileError> {
        if grammar.variables.is_empty() {
            return Err(CompileError::new("lr", "no start variable"));
        }
        for (space, count) in [
            ("variables", grammar.variables.len()),
            ("tokens", grammar.tokens.len()),
            ("externals", grammar.externals.len()),
        ] {
            if count > usize::from(u16::MAX) + 1 {
                return Err(CompileError::new("lr", format!("too many {space}: {count}")));
            }
        }
        Ok(())
    }

    fn validate_externals(&self) -> Result<(), CompileError> {
        for external in &self.grammar.externals {
            self.budget.work("lr", 1)?;
            if let Some(sym) = external.internal {
                self.validate(sym)?;
                if matches!(sym.kind, SymKind::External | SymKind::End) {
                    return Err(super::refuse(&self.budget, &external.name, |name| {
                        format!("invalid internal alias of external {name}")
                    }));
                }
            }
        }
        Ok(())
    }

    fn collect_productions(&mut self) -> Result<(), CompileError> {
        let budget = &self.budget;
        for (v, variable) in self.grammar.variables.iter().enumerate() {
            budget.work("lr", 1)?;
            for (p, production) in variable.productions.iter().enumerate() {
                budget.work("lr", 1)?;
                if p > usize::from(u16::MAX) {
                    return Err(super::refuse(budget, &variable.name, |name| {
                        format!("too many productions in {name}")
                    }));
                }
                let var_id = u16::try_from(v).unwrap_or(u16::MAX);
                let reference = ProdRef {
                    variable: var_id,
                    index: u16::try_from(p).unwrap_or(u16::MAX),
                };
                for step in &production.steps {
                    budget.work("lr", 1)?;
                    self.validate(step.symbol)?;
                    if reserved_set(step.reserved)
                        .is_some_and(|set| set >= self.grammar.reserved_sets.len())
                    {
                        return Err(super::refuse(budget, &variable.name, |name| {
                            format!("absent reserved context {} in {name}", step.reserved)
                        }));
                    }
                }
                budget.cells("lr", 1)?;
                super::grow(&mut self.refs, budget)?;
                super::grow(&mut self.prods, budget)?;
                super::storage::<Sym>(budget, production.steps.len())?;
                self.refs.push(reference);
                self.prods.push(FlatProd {
                    lhs: Sym::non_terminal(var_id),
                    reference: Some(reference),
                    symbols: production.steps.iter().map(|s| s.symbol).collect(),
                    first: 0,
                });
            }
        }
        for &extra in &self.grammar.extra_symbols {
            budget.work("lr", 1)?;
            self.validate(extra)?;
        }
        Ok(())
    }

    fn collect_extra_roots(&mut self) -> Result<Vec<Sym>, CompileError> {
        let budget = &self.budget;
        super::storage::<Sym>(budget, 1)?;
        let mut roots = vec![Sym::non_terminal(0)];
        let mut seen = BTreeSet::new();
        for &extra in &self.grammar.extra_symbols {
            for extra in self.equivalents(extra).into_iter().flatten() {
                super::storage::<Sym>(budget, 1)?;
                if extra.kind == SymKind::NonTerminal && seen.insert(extra) {
                    if self.is_nullable(extra) {
                        return Err(super::refuse(budget, self.name(extra), |name| {
                            format!("extra {name} matches empty input")
                        }));
                    }
                    super::grow(&mut roots, budget)?;
                    roots.push(extra);
                }
            }
        }
        for &symbol in &roots {
            super::grow(&mut self.prods, budget)?;
            super::storage::<Sym>(budget, 1)?;
            self.prods.push(FlatProd {
                lhs: Sym::END,
                reference: None,
                symbols: vec![symbol],
                first: 0,
            });
        }
        Ok(roots)
    }

    fn build_dotted_items(&mut self) -> Result<(), CompileError> {
        let budget = &self.budget;
        let mut next_id = 0usize;
        for p in 0..self.prods.len() {
            let len = self.prods[p].symbols.len();
            let end = next_id
                .checked_add(len + 1)
                .filter(|&n| u32::try_from(n).is_ok())
                .ok_or_else(|| CompileError::new("lr", "dotted-item id space exhausted"))?;
            let first = u32::try_from(next_id).unwrap_or(u32::MAX);
            self.prods[p].first = first;
            if let Some(reference) = self.prods[p].reference {
                super::grow(&mut self.starts[usize::from(reference.variable)], budget)?;
                self.starts[usize::from(reference.variable)].push(first);
            }
            super::storage::<(Bits, bool)>(budget, len + 1)?;
            let mut suffix = (0..=len)
                .map(|_| Ok((Bits::new(self.terminal_count, budget)?, true)))
                .collect::<Result<Vec<_>, CompileError>>()?;
            for dot in (0..len).rev() {
                let symbol = self.prods[p].symbols[dot];
                let mut bits = self.first_of(symbol)?;
                let nullable = self.is_nullable(symbol);
                if nullable {
                    bits.union(&suffix[dot + 1].0, budget)?;
                }
                suffix[dot] = (bits, nullable && suffix[dot + 1].1);
            }
            for dot in 0..=len {
                budget.cells("lr", 1)?;
                super::grow(&mut self.items, budget)?;
                let after = (dot + 1).min(len);
                self.items.push(ItemMeta {
                    production: p,
                    dot,
                    next: self.prods[p].symbols.get(dot).copied(),
                    tail_first: suffix[after].0.copy(budget)?,
                    tail_nullable: suffix[after].1,
                });
            }
            next_id = end;
        }
        Ok(())
    }

    fn build_roots(&mut self, roots: Vec<Sym>) -> Result<(), CompileError> {
        let budget = &self.budget;
        let root_start = self.refs.len();
        for (i, symbol) in roots.into_iter().enumerate() {
            super::grow(&mut self.roots, budget)?;
            let look = if i == 0 {
                Bits::singleton(self.terminal_count, END, budget)?
            } else {
                Bits::all(self.terminal_count, budget)?
            };
            self.roots.push(Root {
                symbol,
                item: self.prods[root_start + i].first,
                look,
            });
        }
        Ok(())
    }

    fn build_pinned_and_reserved(&mut self) -> Result<(), CompileError> {
        let budget = &self.budget;
        let mut pinned = Bits::singleton(self.terminal_count, END, budget)?;
        for t in 1 + self.grammar.tokens.len()..self.terminal_count {
            pinned.insert(t, budget)?;
        }
        for external in &self.grammar.externals {
            budget.work("lr", 1)?;
            if let Some(internal) = external.internal.filter(|s| s.kind == SymKind::Terminal)
                && let Some(t) = self.terminal(internal)
            {
                pinned.insert(t, budget)?;
            }
        }
        self.pinned = pinned;
        super::storage::<Vec<Sym>>(budget, self.grammar.reserved_sets.len())?;
        for (_, set) in &self.grammar.reserved_sets {
            super::storage::<Sym>(budget, set.len())?;
            super::sort_work(budget, set.len())?;
            let mut sorted = set.clone();
            sorted.sort_unstable();
            sorted.dedup();
            self.reserved.push(sorted);
        }
        Ok(())
    }

    fn validate(&self, sym: Sym) -> Result<(), CompileError> {
        self.budget.work("lr", 1)?;
        let valid = match sym.kind {
            SymKind::End => sym.index == 0,
            SymKind::Terminal => usize::from(sym.index) < self.grammar.tokens.len(),
            SymKind::External => usize::from(sym.index) < self.grammar.externals.len(),
            SymKind::NonTerminal => usize::from(sym.index) < self.grammar.variables.len(),
        };
        if valid {
            Ok(())
        } else {
            Err(super::refuse(&self.budget, "", |_| {
                format!("out-of-range symbol {sym:?}")
            }))
        }
    }

    pub(super) fn terminal(&self, sym: Sym) -> Option<usize> {
        match sym.kind {
            SymKind::End => Some(0),
            SymKind::Terminal => Some(1 + usize::from(sym.index)),
            SymKind::External => match self.grammar.externals[usize::from(sym.index)].internal {
                Some(internal) if internal.kind == SymKind::Terminal => self.terminal(internal),
                _ => Some(1 + self.grammar.tokens.len() + usize::from(sym.index)),
            },
            SymKind::NonTerminal => None,
        }
    }

    pub(super) fn symbol(&self, terminal: usize) -> Sym {
        if terminal == 0 {
            Sym::END
        } else if terminal <= self.grammar.tokens.len() {
            Sym::terminal(u16::try_from(terminal - 1).unwrap_or(u16::MAX))
        } else {
            let external = Sym::external(
                u16::try_from(terminal - 1 - self.grammar.tokens.len()).unwrap_or(u16::MAX),
            );
            match self.grammar.externals[usize::from(external.index)].internal {
                Some(internal) if internal.kind == SymKind::Terminal => internal,
                _ => external,
            }
        }
    }

    /// An external is a scanner terminal and may also have an internal fallback.
    /// Both consume the same grammar step; NT fallbacks enter closure as usual.
    pub(super) fn equivalents(&self, sym: Sym) -> [Option<Sym>; 2] {
        let internal = if sym.kind == SymKind::External {
            self.grammar.externals[usize::from(sym.index)].internal
        } else {
            None
        };
        // CLI w3d-identity: STRING/PATTERN externals share the internal
        // lexical terminal's identity, not just its public vocabulary id.
        // Keep the dual scanner-terminal/syntax fallback only for NT externals.
        match internal {
            Some(internal) if internal.kind == SymKind::Terminal => [Some(internal), None],
            _ => [Some(sym), internal],
        }
    }

    pub(super) fn variable(&self, sym: Sym) -> Option<usize> {
        self.equivalents(sym)
            .into_iter()
            .flatten()
            .find(|s| s.kind == SymKind::NonTerminal)
            .map(|s| usize::from(s.index))
    }

    pub(super) fn is_nullable(&self, sym: Sym) -> bool {
        self.variable(sym).is_some_and(|v| self.nullable[v])
    }

    pub(super) fn first_of(&self, sym: Sym) -> Result<Bits, CompileError> {
        let equivalents = self.equivalents(sym);
        if let [Some(symbol), None] = equivalents {
            return if let Some(t) = self.terminal(symbol) {
                self.terminal_first[t].copy(&self.budget)
            } else {
                self.first[usize::from(symbol.index)].copy(&self.budget)
            };
        }
        let mut result = Bits::new(self.terminal_count, &self.budget)?;
        for sym in equivalents.into_iter().flatten() {
            if let Some(t) = self.terminal(sym) {
                result.insert(t, &self.budget)?;
            } else {
                result.union(&self.first[usize::from(sym.index)], &self.budget)?;
            }
        }
        Ok(result)
    }

    fn compute_first(&mut self) -> Result<(), CompileError> {
        let budget = &self.budget;
        let n = self.grammar.variables.len();
        super::storage::<Vec<usize>>(budget, n)?;
        let mut dependents = vec![Vec::new(); n];
        for (v, variable) in self.grammar.variables.iter().enumerate() {
            budget.work("lr", 1)?;
            for production in &variable.productions {
                budget.work("lr", 1)?;
                for step in &production.steps {
                    budget.work("lr", 1)?;
                    if let Some(dep) = self.variable(step.symbol) {
                        super::grow(&mut dependents[dep], budget)?;
                        dependents[dep].push(v);
                    }
                }
            }
        }
        for dependencies in &mut dependents {
            super::sort_work(budget, dependencies.len())?;
            dependencies.sort_unstable();
            dependencies.dedup();
        }
        super::storage::<usize>(budget, n)?;
        super::storage::<bool>(budget, n)?;
        let mut queue: VecDeque<usize> = (0..n).collect();
        let mut queued = vec![true; n];
        while let Some(v) = queue.pop_front() {
            budget.work("lr", 1)?;
            queued[v] = false;
            let mut first = Bits::new(self.terminal_count, budget)?;
            let mut nullable = false;
            for production in &self.grammar.variables[v].productions {
                budget.work("lr", 1)?;
                let mut all_nullable = true;
                for step in &production.steps {
                    budget.work("lr", 1)?;
                    first.union(&self.first_of(step.symbol)?, budget)?;
                    if !self.is_nullable(step.symbol) {
                        all_nullable = false;
                        break;
                    }
                }
                nullable |= all_nullable;
            }
            let grew = self.first[v].union(&first, budget)?;
            let changed = grew || (nullable && !self.nullable[v]);
            self.nullable[v] |= nullable;
            if changed {
                for &dependent in &dependents[v] {
                    budget.work("lr", 1)?;
                    if !queued[dependent] {
                        queue.push_back(dependent);
                        queued[dependent] = true;
                    }
                }
            }
        }
        Ok(())
    }

    /// The production of a grammar helper: an auxiliary or self-repeat
    /// variable (never a synthetic root production).
    pub(super) fn is_helper(&self, p: usize) -> bool {
        let flat = &self.prods[p];
        flat.reference.is_some()
            && flat.lhs.kind == SymKind::NonTerminal
            && self.is_helper_variable(usize::from(flat.lhs.index))
    }

    /// An auxiliary or self-repeat variable (repeat helpers and the like).
    pub(super) fn is_helper_variable(&self, v: usize) -> bool {
        let variable = &self.grammar.variables[v];
        variable.visibility == Visibility::Auxiliary || variable.self_repeat
    }

    /// Whether item `id` carrying lookahead `look` acts on `terminal`: it
    /// shifts it (FIRST of the next symbol) or reduces on it.
    pub(super) fn acts_on(&self, id: u32, look: &Bits, terminal: usize) -> Result<bool, CompileError> {
        Ok(match self.items[id as usize].next {
            Some(next) => self.first_of(next)?.contains(terminal),
            None => look.contains(terminal),
        })
    }

    /// Reserved-word set selected at step `dot` of production `p`; `None`
    /// when unannotated or synthetic.
    pub(super) fn reserved_context(&self, p: usize, dot: usize) -> Option<usize> {
        reserved_set(self.production(p)?.steps.get(dot)?.reserved)
    }

    pub(super) fn production(&self, p: usize) -> Option<&'a Production> {
        let reference = self.prods[p].reference?;
        Some(
            &self.grammar.variables[usize::from(reference.variable)].productions
                [usize::from(reference.index)],
        )
    }

    pub(super) fn name(&self, sym: Sym) -> &str {
        match sym.kind {
            SymKind::End => "END",
            SymKind::Terminal => &self.grammar.tokens[usize::from(sym.index)].name,
            SymKind::External => &self.grammar.externals[usize::from(sym.index)].name,
            SymKind::NonTerminal => &self.grammar.variables[usize::from(sym.index)].name,
        }
    }
}
