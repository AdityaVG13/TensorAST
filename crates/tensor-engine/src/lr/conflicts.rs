//! Static precedence and exact declared-conflict coverage, observed with CLI 0.25.10.

use super::model::{LookItem, Model, RawState};
use super::{LrAction, LrState};
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{Assoc, Prec, PrecOrderEntry, Sym, SymKind, Visibility};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt::Write;

static NO_PRECEDENCE: Prec = Prec::None;

#[derive(Clone, Copy)]
struct Rank<'grammar> {
    source: Sym,
    prec: &'grammar Prec,
    assoc: Option<Assoc>,
}

fn prec_work(prec: &Prec, budget: &Budget) -> Result<(), CompileError> {
    budget.work("lr", 1)?;
    if let Prec::Name(name) = prec {
        budget.work("lr", name.len())?;
    }
    Ok(())
}

fn detail_space(detail: &mut String, bytes: usize, budget: &Budget) -> Result<(), CompileError> {
    super::storage::<u8>(budget, bytes)?;
    if detail.capacity() - detail.len() < bytes {
        super::storage::<u8>(budget, detail.len())?;
        detail.reserve_exact(bytes);
    }
    Ok(())
}

fn name_space(detail: &mut String, name: &str, budget: &Budget) -> Result<(), CompileError> {
    // Debug escaping needs at most six bytes per input byte, plus punctuation.
    detail_space(
        detail,
        name.len().saturating_mul(6).saturating_add(32),
        budget,
    )
}

fn entry_work(entry: &PrecOrderEntry, budget: &Budget) -> Result<(), CompileError> {
    let (PrecOrderEntry::Name(name) | PrecOrderEntry::Symbol(name)) = entry;
    budget.work("lr", 1)?;
    budget.work("lr", name.len())
}

#[derive(Clone, Copy)]
struct Candidate<'grammar> {
    action: LrAction,
    rank: Rank<'grammar>,
}

/// Scratch rows stay in canonical terminal slots across states. Only used
/// slots need clearing. Candidates within a slot keep their insertion order.
pub(super) struct Scratch<'grammar> {
    shifts: TerminalRows<Rank<'grammar>>,
    fallback: TerminalRows<Rank<'grammar>>,
    candidates: TerminalRows<Candidate<'grammar>>,
}

impl<'grammar> Scratch<'grammar> {
    pub(super) fn new(model: &Model<'grammar>) -> Result<Self, CompileError> {
        let count = model.terminal_count;
        let budget = &model.budget;
        Ok(Self {
            shifts: TerminalRows::new(count, budget)?,
            fallback: TerminalRows::new(count, budget)?,
            candidates: TerminalRows::new(count, budget)?,
        })
    }
}

struct TerminalRows<T> {
    rows: Vec<Vec<T>>,
    occupied: Vec<usize>,
}

impl<T: Copy> TerminalRows<T> {
    fn new(count: usize, budget: &Budget) -> Result<Self, CompileError> {
        super::storage::<Vec<T>>(budget, count)?;
        Ok(Self {
            rows: (0..count).map(|_| Vec::new()).collect(),
            occupied: Vec::new(),
        })
    }

    fn push(&mut self, terminal: usize, value: T, budget: &Budget) -> Result<(), CompileError> {
        budget.work("lr", 2)?;
        let row = &mut self.rows[terminal];
        if row.is_empty() {
            super::grow(&mut self.occupied, budget)?;
            self.occupied.push(terminal);
        }
        super::room(row, budget)?;
        row.push(value);
        Ok(())
    }

    fn clear(&mut self, budget: &Budget) -> Result<(), CompileError> {
        budget.work("lr", self.occupied.len())?;
        for terminal in self.occupied.drain(..) {
            self.rows[terminal].clear();
        }
        Ok(())
    }
}

fn canonical_terminal(model: &Model<'_>, terminal: usize) -> usize {
    model.terminal(model.symbol(terminal)).unwrap_or(terminal)
}

/// Ordinary candidates are collected before any extra candidate is added.
/// A slot containing only extras can still receive another extra entry.
fn has_ordinary(candidates: &[Candidate<'_>]) -> bool {
    candidates
        .first()
        .is_some_and(|candidate| !matches!(candidate.action, LrAction::Shift { extra: true, .. }))
}

// Sparse first positions, never a transitive ordering. Name and symbol entries
// remain distinct, then merge at comparison time using the earlier position.
#[derive(Default)]
struct OrderIndex {
    names: BTreeMap<Box<str>, usize>,
    sources: [Vec<Option<usize>>; 4],
    positions: Vec<Vec<(usize, usize)>>,
}

impl OrderIndex {
    fn new(model: &Model<'_>) -> Result<Self, CompileError> {
        let budget = &model.budget;
        let mut index = Self::default();
        let mut symbols = BTreeMap::<Box<str>, usize>::new();
        for (list_id, list) in model.grammar.precedence_orders.iter().enumerate() {
            budget.work("lr", 1)?;
            for (position, entry) in list.iter().enumerate() {
                entry_work(entry, budget)?;
                let (map, name) = match entry {
                    PrecOrderEntry::Name(name) => (&mut index.names, name),
                    PrecOrderEntry::Symbol(name) => (&mut symbols, name),
                };
                let search = 1 + usize::BITS as usize - map.len().leading_zeros() as usize;
                budget.work("lr", name.len().saturating_add(1).saturating_mul(search))?;
                let id = if let Some(&id) = map.get(name.as_ref()) {
                    id
                } else {
                    super::storage::<(Box<str>, usize)>(budget, 1)?;
                    super::storage::<u8>(budget, name.len())?;
                    super::grow(&mut index.positions, budget)?;
                    let id = index.positions.len();
                    index.positions.push(Vec::new());
                    map.insert(name.clone(), id);
                    id
                };
                let positions = &mut index.positions[id];
                if positions.last().is_none_or(|&(list, _)| list != list_id) {
                    budget.cells("lr", 1)?;
                    super::grow(positions, budget)?;
                    positions.push((list_id, position));
                }
            }
        }
        // Resolve rule-name strings once for every symbol namespace. Aliased
        // terminals retain their own source name, just as Model::name does.
        if !symbols.is_empty() {
            for (slot, kind, count) in [
                (0, SymKind::End, 1),
                (1, SymKind::Terminal, model.grammar.tokens.len()),
                (2, SymKind::External, model.grammar.externals.len()),
                (3, SymKind::NonTerminal, model.grammar.variables.len()),
            ] {
                super::storage::<Option<usize>>(budget, count)?;
                let mut sources = Vec::with_capacity(count);
                let search = 1 + usize::BITS as usize - symbols.len().leading_zeros() as usize;
                for i in 0..count {
                    budget.work("lr", 1)?;
                    let name = model.name(Sym {
                        kind,
                        index: u16::try_from(i).unwrap_or(u16::MAX),
                    });
                    budget.work("lr", name.len().saturating_add(1).saturating_mul(search))?;
                    sources.push(symbols.get(name).copied());
                }
                index.sources[slot] = sources;
            }
        }
        Ok(index)
    }

    fn positions<'a>(
        &'a self,
        rank: &Rank<'_>,
        budget: &Budget,
    ) -> Result<[&'a [(usize, usize)]; 2], CompileError> {
        budget.work("lr", 1)?;
        let named = if let Prec::Name(name) = rank.prec {
            let search = 1 + usize::BITS as usize - self.names.len().leading_zeros() as usize;
            budget.work("lr", name.len().saturating_add(1).saturating_mul(search))?;
            self.names.get(name.as_ref()).copied()
        } else {
            None
        };
        let slot = match rank.source.kind {
            SymKind::End => 0,
            SymKind::Terminal => 1,
            SymKind::External => 2,
            SymKind::NonTerminal => 3,
        };
        let source = self.sources[slot]
            .get(usize::from(rank.source.index))
            .copied()
            .flatten();
        Ok([named, source].map(|id| id.map_or(&[][..], |id| self.positions[id].as_slice())))
    }
}

fn next_position(
    positions: &mut [&[(usize, usize)]; 2],
    budget: &Budget,
) -> Result<Option<(usize, usize)>, CompileError> {
    budget.work("lr", 1)?;
    let next = match (positions[0].first(), positions[1].first()) {
        (Some(&a), Some(&b)) if a.0 == b.0 => (a.0, a.1.min(b.1)),
        (Some(&a), Some(&b)) => {
            if a.0 < b.0 {
                a
            } else {
                b
            }
        }
        (Some(&a), None) | (None, Some(&a)) => a,
        (None, None) => return Ok(None),
    };
    for entries in positions {
        if entries.first().is_some_and(|entry| entry.0 == next.0) {
            *entries = &entries[1..];
        }
    }
    Ok(Some(next))
}

pub(super) struct Precedence {
    declared: HashSet<Vec<Sym>>,
    origins: Vec<Vec<Sym>>,
    orders: OrderIndex,
}

impl Precedence {
    /// CLI probes `named_transitive`, `named_cycle`, `repeated_symbol_order`:
    /// only entries occurring together in one list compare; separate lists do
    /// NOT imply a transitive relation. Direct reversed orders are invalid.
    #[allow(clippy::too_many_lines)]
    pub fn new(model: &Model<'_>) -> Result<Self, CompileError> {
        let budget = &model.budget;
        let grammar = model.grammar;
        let mut pairs = HashSet::new();
        let mut names = HashSet::new();
        for list in &grammar.precedence_orders {
            budget.work("lr", 1)?;
            for entry in list {
                entry_work(entry, budget)?;
                if let PrecOrderEntry::Name(name) = entry {
                    super::storage::<&str>(budget, 1)?;
                    names.insert(&**name);
                }
            }
            for (i, a) in list.iter().enumerate() {
                for b in &list[i + 1..] {
                    entry_work(a, budget)?;
                    entry_work(b, budget)?;
                    if a == b || pairs.contains(&(b, a)) {
                        let mut detail = String::new();
                        let (PrecOrderEntry::Name(a_name) | PrecOrderEntry::Symbol(a_name)) = a;
                        let (PrecOrderEntry::Name(b_name) | PrecOrderEntry::Symbol(b_name)) = b;
                        let bytes = a_name
                            .len()
                            .saturating_add(b_name.len())
                            .saturating_mul(6)
                            .saturating_add(128);
                        detail_space(&mut detail, bytes, budget)?;
                        let _ = write!(
                            detail,
                            "conflicting precedence orderings for {a:?} and {b:?}"
                        );
                        return Err(CompileError::new("lr", detail));
                    }
                    super::storage::<(&PrecOrderEntry, &PrecOrderEntry)>(budget, 1)?;
                    pairs.insert((a, b));
                }
            }
        }
        for variable in &grammar.variables {
            budget.work("lr", 1)?;
            for production in &variable.productions {
                budget.work("lr", 1)?;
                for step in &production.steps {
                    for prec in [&step.prec, &step.shift_prec] {
                        prec_work(prec, budget)?;
                        if let Prec::Name(name) = prec
                            && !names.contains(&**name)
                        {
                            let mut detail = String::new();
                            let bytes = name
                                .len()
                                .saturating_add(variable.name.len())
                                .saturating_mul(6)
                                .saturating_add(128);
                            detail_space(&mut detail, bytes, budget)?;
                            let _ = write!(
                                detail,
                                "undeclared precedence {name:?} in rule {}",
                                variable.name
                            );
                            return Err(CompileError::new("lr", detail));
                        }
                    }
                }
            }
        }
        let mut declared = HashSet::new();
        for group in &grammar.conflicts {
            super::storage::<Vec<Sym>>(budget, 1)?;
            super::storage::<Sym>(budget, group.len())?;
            super::sort_work(budget, group.len())?;
            let mut group = group.clone();
            group.sort_unstable();
            group.dedup();
            budget.work("lr", group.len())?;
            declared.insert(group);
        }
        // Generated factoring/repeat variables represent their nearest original
        // owning rules in conflict declarations, never a generated kind name.
        let n = grammar.variables.len();
        super::storage::<Vec<usize>>(budget, n)?;
        let mut parents = vec![Vec::new(); n];
        for (v, variable) in grammar.variables.iter().enumerate() {
            budget.work("lr", 1)?;
            for production in &variable.productions {
                budget.work("lr", 1)?;
                for step in &production.steps {
                    budget.work("lr", 1)?;
                    if let Some(child) = model.variable(step.symbol)
                        && (grammar.variables[child].visibility == Visibility::Auxiliary
                            || grammar.variables[child].self_repeat)
                        && child != v
                    {
                        super::grow(&mut parents[child], budget)?;
                        parents[child].push(v);
                    }
                }
            }
        }
        super::storage::<BTreeSet<Sym>>(budget, n)?;
        let mut origins: Vec<BTreeSet<Sym>> = grammar
            .variables
            .iter()
            .enumerate()
            .map(|(v, variable)| {
                budget.work("lr", 1)?;
                if variable.visibility == Visibility::Auxiliary || variable.self_repeat {
                    Ok(BTreeSet::new())
                } else {
                    super::storage::<Sym>(budget, 1)?;
                    Ok(BTreeSet::from([Sym::non_terminal(u16::try_from(v).unwrap_or(u16::MAX))]))
                }
            })
            .collect::<Result<_, CompileError>>()?;
        super::storage::<Vec<usize>>(budget, n)?;
        let mut children = vec![Vec::new(); n];
        for (child, parents) in parents.iter().enumerate() {
            budget.work("lr", 1)?;
            for &parent in parents {
                super::grow(&mut children[parent], budget)?;
                children[parent].push(child);
            }
        }
        super::storage::<usize>(budget, n)?;
        super::storage::<bool>(budget, n)?;
        let mut work: VecDeque<usize> = (0..n).collect();
        let mut queued = vec![true; n];
        while let Some(parent) = work.pop_front() {
            budget.work("lr", 1)?;
            queued[parent] = false;
            for &child in &children[parent] {
                super::storage::<Sym>(budget, origins[parent].len())?;
                let inherited = origins[parent].clone();
                let before = origins[child].len();
                super::storage::<Sym>(budget, inherited.len())?;
                for origin in inherited {
                    budget.work(
                        "lr",
                        1 + usize::BITS as usize - origins[child].len().leading_zeros() as usize,
                    )?;
                    origins[child].insert(origin);
                }
                if origins[child].len() != before && !queued[child] {
                    queued[child] = true;
                    work.push_back(child);
                }
            }
        }
        super::storage::<Vec<Sym>>(budget, origins.len())?;
        let origins = origins
            .into_iter()
            .map(|set| {
                super::storage::<Sym>(budget, set.len())?;
                Ok(set.into_iter().collect())
            })
            .collect::<Result<_, CompileError>>()?;
        Ok(Self {
            declared,
            origins,
            orders: OrderIndex::new(model)?,
        })
    }

    /// CLI `reduce_reduce_{0,1,m1}`, `symbol_vs_prec_*`, `mixed_*`: absent
    /// precedence equals integer zero; unequal integers compare first. Otherwise
    /// the first ordering list that orders either named precedence or rule
    /// symbol wins. Named values have no numeric rank; lexical token precedence
    /// is NOT syntactic precedence (`shared_lex_{0,9}` both refuse identically).
    fn compare(
        &self,
        model: &Model<'_>,
        a: &Rank<'_>,
        b: &Rank<'_>,
    ) -> Result<Ordering, CompileError> {
        let budget = &model.budget;
        prec_work(a.prec, budget)?;
        prec_work(b.prec, budget)?;
        let number = |prec: &Prec| match prec {
            Prec::None => Some(0),
            Prec::Int(value) => Some(*value),
            Prec::Name(_) => None,
        };
        if let (Some(a), Some(b)) = (number(a.prec), number(b.prec))
            && a != b
        {
            return Ok(a.cmp(&b));
        }
        if self.orders.positions.is_empty() {
            return Ok(Ordering::Equal);
        }
        let mut a_positions = self.orders.positions(a, budget)?;
        let mut b_positions = self.orders.positions(b, budget)?;
        let mut a = next_position(&mut a_positions, budget)?;
        let mut b = next_position(&mut b_positions, budget)?;
        while let (Some((a_list, a_pos)), Some((b_list, b_pos))) = (a, b) {
            budget.work("lr", 1)?;
            if a_list == b_list && a_pos != b_pos {
                return Ok(b_pos.cmp(&a_pos));
            }
            // Equal positions do not decide a tie: the old list walk continued
            // to the next list. Lists containing only one rank never compare.
            if a_list <= b_list {
                a = next_position(&mut a_positions, budget)?;
            }
            if b_list <= a_list {
                b = next_position(&mut b_positions, budget)?;
            }
        }
        Ok(Ordering::Equal)
    }

    fn sources(
        &self,
        source: Sym,
        into: &mut BTreeSet<Sym>,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        if source.kind == SymKind::NonTerminal {
            let origins = &self.origins[usize::from(source.index)];
            if !origins.is_empty() {
                super::storage::<Sym>(budget, origins.len())?;
                for _ in origins {
                    budget.work(
                        "lr",
                        1 + usize::BITS as usize - into.len().leading_zeros() as usize,
                    )?;
                }
                into.extend(origins.iter().copied());
                return Ok(());
            }
        }
        super::storage::<Sym>(budget, 1)?;
        into.insert(source);
        Ok(())
    }
}

/// CLI `step_first/middle/last/whole` and `nested_reduce`: only the final
/// step controls a reduction; a wrapper closing at that step overrides inner
/// wrappers. Shift ranks instead use still-open boundary scopes. CLI
/// `shift_detail_separate/first_nt/last_nt` loses to short prec1, while a
/// prec2 spanning the sequence wins. `shift_nested_2` proves that a kernel
/// parent's precedence participates through FIRST of an unannotated child NT.
fn rank_at<'grammar>(
    model: &Model<'grammar>,
    domain: usize,
    id: u32,
    reduction: bool,
) -> Result<Rank<'grammar>, CompileError> {
    let budget = &model.budget;
    budget.work("lr", 1)?;
    let meta = &model.items[id as usize];
    let flat = &model.prods[meta.production];
    let source = if flat.reference.is_some() {
        flat.lhs
    } else {
        model.roots[domain].symbol
    };
    let step = model.production(meta.production).and_then(|production| {
        if reduction {
            production.steps.last()
        } else {
            meta.dot
                .checked_sub(1)
                .and_then(|i| production.steps.get(i))
        }
    });
    Ok(Rank {
        source,
        prec: step.map_or(&NO_PRECEDENCE, |step| {
            if reduction {
                &step.prec
            } else {
                &step.shift_prec
            }
        }),
        assoc: if reduction {
            step.and_then(|step| step.assoc)
        } else {
            None
        },
    })
}

fn contexts<'grammar, 'item>(
    model: &Model<'grammar>,
    state: &RawState,
    item: &'item LookItem,
    reduction: bool,
) -> Result<impl Iterator<Item = Rank<'grammar>> + Clone + use<'grammar, 'item>, CompileError> {
    let base = rank_at(model, state.domain, item.id, reduction)?;
    // CLI w3d-java: a shared helper represents every owning rule present in
    // this state, even an owner whose own FOLLOW excludes the conflict token.
    // Lookahead-correlated origins still protect merges, but declaration
    // membership is state-wide (array/other/modifiers on `a`, other follows `b`).
    let direct = item.origins.is_empty().then_some(base);
    Ok(direct
        .into_iter()
        .chain(item.origins.iter().map(move |(owner, _)| Rank {
            source: Sym::non_terminal(*owner),
            ..base
        })))
}

fn repetition_shift(
    model: &Model<'_>,
    state: &RawState,
    symbol: Sym,
    resolved: &[LrAction],
    candidates: &[Candidate<'_>],
) -> Result<Option<u32>, CompileError> {
    let [LrAction::Reduce { production }] = resolved else {
        return Ok(None);
    };
    let reference = model.refs[*production as usize];
    let variable = &model.grammar.variables[usize::from(reference.variable)];
    if variable.helper_origin.is_none() && !variable.self_repeat {
        return Ok(None);
    }
    let Some(terminal) = model.terminal(symbol) else {
        return Ok(None);
    };
    let lhs = Sym::non_terminal(reference.variable);
    if !model.first_of(lhs)?.contains(terminal) {
        return Ok(None);
    }
    // Only a shift contributed by the repeating helper itself (e.g. `H -> H • H`)
    // is a suppressed repetition continuation; a shift from an unrelated outer
    // rule that lost by precedence (like `bounded_type` vs `trait_bounds_repeat1`)
    // is not a repetition shift.
    let mut continues_repeat = false;
    for item in &state.kernel {
        model.budget.work("lr", 1)?;
        let meta = &model.items[item.id as usize];
        if model.prods[meta.production].lhs == lhs
            && let Some(next) = meta.next
            && model.first_of(next)?.contains(terminal)
        {
            continues_repeat = true;
            break;
        }
    }
    if !continues_repeat {
        return Ok(None);
    }
    model.budget.work("lr", candidates.len())?;
    Ok(candidates
        .iter()
        .find_map(|candidate| match candidate.action {
            LrAction::Shift {
                state,
                extra: false,
            } => Some(state),
            _ => None,
        }))
}
pub(super) fn lower<'grammar>(
    model: &Model<'grammar>,
    precedence: &Precedence,
    scratch: &mut Scratch<'grammar>,
    state: &RawState,
    id: usize,
    entries: &[usize],
    reduction_words: Option<&[Sym]>,
) -> Result<LrState, CompileError> {
    let budget = &model.budget;
    let Scratch {
        shifts,
        fallback,
        candidates: cells,
    } = scratch;
    collect_kernel_shifts(model, state, shifts)?;
    collect_state_items(model, state, shifts, fallback, cells)?;
    let gotos = collect_transitions_and_gotos(model, state, shifts, fallback, cells)?;
    add_nonterminal_extras(model, id, entries, cells)?;
    add_terminal_extras(model, id, cells)?;
    let (actions, repetition_shifts, suppressed_reductions, suppressed_shifts) =
        resolve_occupied_actions(model, precedence, state, id, cells)?;
    shifts.clear(budget)?;
    fallback.clear(budget)?;
    cells.clear(budget)?;
    Ok(LrState {
        actions,
        gotos,
        repetition_shifts,
        suppressed_reductions,
        suppressed_shifts,
        reserved: super::reserved::keywords(model, state, reduction_words)?,
    })
}

fn collect_kernel_shifts<'grammar>(
    model: &Model<'grammar>,
    state: &RawState,
    shifts: &mut TerminalRows<Rank<'grammar>>,
) -> Result<(), CompileError> {
    let budget = &model.budget;
    for item in &state.kernel {
        budget.work("lr", 1)?;
        let meta = &model.items[item.id as usize];
        if model.prods[meta.production].reference.is_none() {
            continue;
        }
        if let Some(next) = meta.next {
            let contexts = contexts(model, state, item, false)?;
            let first = model.first_of(next)?;
            budget.work("lr", first.0.len())?;
            for terminal in first.iter() {
                budget.work("lr", 1)?;
                let terminal = canonical_terminal(model, terminal);
                for context in contexts.clone() {
                    shifts.push(terminal, context, budget)?;
                }
            }
        }
    }
    Ok(())
}

fn collect_state_items<'grammar>(
    model: &Model<'grammar>,
    state: &RawState,
    shifts: &TerminalRows<Rank<'grammar>>,
    fallback: &mut TerminalRows<Rank<'grammar>>,
    cells: &mut TerminalRows<Candidate<'grammar>>,
) -> Result<(), CompileError> {
    let budget = &model.budget;
    for item in &state.items {
        budget.work("lr", 1)?;
        let meta = &model.items[item.id as usize];
        if let Some(next) = meta.next {
            let mut fallback_contexts = None;
            for next in model.equivalents(next).into_iter().flatten() {
                let Some(t) = model.terminal(next) else {
                    continue;
                };
                // Kernel ranks take precedence over closure ranks.
                budget.work("lr", 1)?;
                if !shifts.rows[t].is_empty() {
                    continue;
                }
                if fallback_contexts.is_none() {
                    fallback_contexts = Some(contexts(model, state, item, false)?);
                }
                let Some(contexts) = &fallback_contexts else {
                    unreachable!("fallback contexts initialized above");
                };
                for context in (*contexts).clone() {
                    fallback.push(t, context, budget)?;
                }
            }
        } else if item.look.word_mask() != 0 {
            let action = if model.prods[meta.production].reference.is_some() {
                let production = u32::try_from(meta.production)
                    .map_err(|_| CompileError::new("lr", "production id space exhausted"))?;
                LrAction::Reduce { production }
            } else {
                LrAction::Accept
            };
            let contexts = contexts(model, state, item, true)?;
            budget.work("lr", item.look.0.len())?;
            for terminal in item.look.iter() {
                budget.work("lr", 1)?;
                let terminal = canonical_terminal(model, terminal);
                for context in contexts.clone() {
                    cells.push(terminal, Candidate { action, rank: context }, budget)?;
                }
            }
        }
    }
    Ok(())
}

fn collect_transitions_and_gotos<'grammar>(
    model: &Model<'grammar>,
    state: &RawState,
    shifts: &TerminalRows<Rank<'grammar>>,
    fallback: &TerminalRows<Rank<'grammar>>,
    cells: &mut TerminalRows<Candidate<'grammar>>,
) -> Result<Vec<(Sym, u32)>, CompileError> {
    let budget = &model.budget;
    let mut gotos = Vec::new();
    for &(symbol, target) in &state.transitions {
        budget.work("lr", 1)?;
        let target = u32::try_from(target)
            .map_err(|_| CompileError::new("lr", "state id space exhausted"))?;
        let Some(terminal) = model.terminal(symbol) else {
            budget.cells("lr", 1)?;
            super::grow(&mut gotos, budget)?;
            gotos.push((symbol, target));
            continue;
        };
        let action = LrAction::Shift {
            state: target,
            extra: false,
        };
        let ranks = if shifts.rows[terminal].is_empty() {
            &fallback.rows[terminal]
        } else {
            &shifts.rows[terminal]
        };
        for &context in ranks {
            cells.push(terminal, Candidate { action, rank: context }, budget)?;
        }
    }
    Ok(gotos)
}

fn add_terminal_extras<'grammar>(
    model: &Model<'grammar>,
    id: usize,
    cells: &mut TerminalRows<Candidate<'grammar>>,
) -> Result<(), CompileError> {
    let budget = &model.budget;
    let state_id = u32::try_from(id)
        .map_err(|_| CompileError::new("lr", "state id space exhausted"))?;
    // Named terminal extras only fill vacancies: ordinary actions and
    // nonterminal extra entries take precedence, regardless of extras order.
    // Literal whitespace extras are lexer separators, without a table action.
    for &extra in &model.grammar.extra_symbols {
        budget.work("lr", 1)?;
        if extra.kind == SymKind::NonTerminal {
            continue;
        }
        for extra in model.equivalents(extra).into_iter().flatten() {
            budget.work("lr", 1)?;
            if let Some(terminal) = model.terminal(extra)
                && cells.rows[terminal].is_empty()
            {
                cells.push(
                    terminal,
                    Candidate {
                        action: LrAction::Shift {
                            state: state_id,
                            extra: true,
                        },
                        rank: Rank {
                            source: extra,
                            prec: &NO_PRECEDENCE,
                            assoc: None,
                        },
                    },
                    budget,
                )?;
            }
        }
    }
    Ok(())
}

fn add_nonterminal_extras<'grammar>(
    model: &Model<'grammar>,
    id: usize,
    entries: &[usize],
    cells: &mut TerminalRows<Candidate<'grammar>>,
) -> Result<(), CompileError> {
    let budget = &model.budget;
    // EXTRA FRAME PROTOCOL (E4): non-self Shift(extra=true) names an ENTRY,
    // not a consuming target. Save the caller, re-lex the same position, and run
    // the entry normally. Its root has all-terminal lookaheads; its Accept marks
    // the completed root extra and restores the caller, re-lexing again. A
    // self-target extra shift is a consuming lexical extra. An extra also nests
    // inside its own domain (oracle: lua `----`, perl `##`): every entry, the
    // same extra's included, only fills a terminal with no ordinary action, and
    // the entry state shifts its root's FIRST itself, so a nested entry never
    // targets its own state. Check every actual entry edge as well.
    for (domain, root) in model.roots.iter().enumerate().skip(1) {
        budget.work("lr", 1)?;
        let entry = u32::try_from(entries[domain])
            .map_err(|_| CompileError::new("lr", "state id space exhausted"))?;
        let first = model.first_of(root.symbol)?;
        budget.work("lr", first.0.len())?;
        for terminal in first.iter() {
            budget.work("lr", 1)?;
            let terminal = canonical_terminal(model, terminal);
            if has_ordinary(&cells.rows[terminal]) {
                continue;
            }
            if entries[domain] == id {
                let mut detail = String::new();
                name_space(&mut detail, model.name(root.symbol), budget)?;
                detail_space(
                    &mut detail,
                    model.name(root.symbol).len().saturating_add(128),
                    budget,
                )?;
                let _ = write!(
                    detail,
                    "nonterminal extra {} has a self-entry in state {id}",
                    model.name(root.symbol)
                );
                return Err(CompileError::new("lr", detail));
            }
            cells.push(
                terminal,
                Candidate {
                    action: LrAction::Shift {
                        state: entry,
                        extra: true,
                    },
                    rank: Rank {
                        source: root.symbol,
                        prec: &NO_PRECEDENCE,
                        assoc: None,
                    },
                },
                budget,
            )?;
        }
    }
    Ok(())
}

type LoweredActions = (
    Vec<(Sym, Vec<LrAction>)>,
    Vec<(Sym, u32)>,
    Vec<(Sym, u32)>,
    Vec<Sym>,
);

fn resolve_occupied_actions(
    model: &Model<'_>,
    precedence: &Precedence,
    state: &RawState,
    id: usize,
    cells: &mut TerminalRows<Candidate<'_>>,
) -> Result<LoweredActions, CompileError> {
    let budget = &model.budget;
    // Canonical slots follow Sym order: END, lexical terminals, externals.
    let count = cells.occupied.len();
    super::sort_work(budget, count)?;
    cells.occupied.sort_unstable();
    super::storage::<(Sym, Vec<LrAction>)>(budget, count)?;
    budget.cells("lr", count)?;
    let mut actions = Vec::with_capacity(count);
    let mut repetition_shifts = Vec::new();
    let mut suppressed_reductions = Vec::new();
    let mut suppressed_shifts = Vec::new();
    for &terminal in &cells.occupied {
        let symbol = model.symbol(terminal);
        let candidates = &cells.rows[terminal];
        let resolved = resolve(model, precedence, state, id, symbol, candidates)?;
        if let Some(target) = repetition_shift(model, state, symbol, &resolved, candidates)? {
            super::grow(&mut repetition_shifts, budget)?;
            repetition_shifts.push((symbol, target));
        } else if let [LrAction::Reduce { .. }] = resolved.as_slice() {
            budget.work("lr", candidates.len())?;
            if candidates
                .iter()
                .any(|candidate| matches!(candidate.action, LrAction::Shift { extra: false, .. }))
            {
                super::grow(&mut suppressed_shifts, budget)?;
                suppressed_shifts.push(symbol);
            }
        }
        if let [LrAction::Reduce { production: winner }] = resolved.as_slice() {
            budget.work("lr", candidates.len())?;
            for candidate in candidates {
                if let LrAction::Reduce { production } = candidate.action
                    && production != *winner
                {
                    super::grow(&mut suppressed_reductions, budget)?;
                    suppressed_reductions.push((symbol, production));
                }
            }
        }
        actions.push((symbol, resolved));
    }
    Ok((
        actions,
        repetition_shifts,
        suppressed_reductions,
        suppressed_shifts,
    ))
}

/// CLI `repeat_fields`: a shared repeat1 helper in consecutive fields gives
/// every item but the last to the first field (greedy first repetition), without
/// a declaration. For the chosen H -> H content | content lowering, prefer the
/// recursive reduction over the base reduction ONLY within that same auxiliary
/// and when the suffix metadata/public children are identical. Distinct repeat
/// contents still conflict (`repeat_distinct`), as do root/helper alternatives
/// involving optional repeats (`repeat_self_0`).
fn repeat_order(model: &Model<'_>, a: u32, b: u32) -> Result<Ordering, CompileError> {
    let a_ref = model.refs[a as usize];
    let b_ref = model.refs[b as usize];
    if a_ref.variable != b_ref.variable {
        return Ok(Ordering::Equal);
    }
    let variable = &model.grammar.variables[usize::from(a_ref.variable)];
    if variable.visibility != Visibility::Auxiliary && !variable.self_repeat {
        return Ok(Ordering::Equal);
    }
    let a = &variable.productions[usize::from(a_ref.index)];
    let b = &variable.productions[usize::from(b_ref.index)];
    // Step equality includes aliases, fields and named precedence payloads.
    for production in [a, b] {
        for step in &production.steps {
            prec_work(&step.prec, &model.budget)?;
            prec_work(&step.shift_prec, &model.budget)?;
            if let Some(alias) = &step.alias {
                model.budget.work("lr", alias.value.len())?;
            }
            if let Some(field) = &step.field {
                model.budget.work("lr", field.len())?;
            }
        }
    }
    let extends = |recursive: &crate::grammar::Production, base: &crate::grammar::Production| {
        recursive.steps.first().is_some_and(|step| {
            step.symbol == Sym::non_terminal(a_ref.variable)
                && step.alias.is_none()
                && step.field.is_none()
        }) && !base.steps.is_empty()
            && recursive.steps[1..] == base.steps[..]
            && recursive.dynamic_prec == base.dynamic_prec
    };
    if extends(a, b) {
        Ok(Ordering::Greater)
    } else if extends(b, a) {
        Ok(Ordering::Less)
    } else {
        Ok(Ordering::Equal)
    }
}

/// CLI `assoc_side_left/right/mixed`: only the REDUCING productions' unanimous
/// associativity resolves an equal-rank S/R (left reduces, right shifts).
/// CLI `multiple_assoc_left_right/left_plain/plain_right` retains all three
/// alternatives: contradictory/missing reduction associativity is not a vote.
/// Associativity never settles R/R (`rr_assoc` refuses). Dynamic precedence is
/// absent from this stage; declared alternatives remain for the resolver.
fn dominance(
    model: &Model<'_>,
    precedence: &Precedence,
    a: &Candidate<'_>,
    b: &Candidate<'_>,
) -> Result<Ordering, CompileError> {
    use LrAction::{Reduce, Shift};
    match (a.action, b.action) {
        (Reduce { production: a_prod }, Reduce { production: b_prod }) => {
            let order = precedence.compare(model, &a.rank, &b.rank)?;
            if order == Ordering::Equal {
                repeat_order(model, a_prod, b_prod)
            } else {
                Ok(order)
            }
        }
        (Reduce { .. }, Shift { .. }) => precedence.compare(model, &a.rank, &b.rank),
        (Shift { .. }, Reduce { .. }) => Ok(dominance(model, precedence, b, a)?.reverse()),
        _ => Ok(Ordering::Equal),
    }
}

/// Whether `resolve` keeps only the shift when the single completed item
/// `reduce` of an LR(0) core meets `terminal`, whatever lookaheads or helper
/// owners the core's LR(1) states carry. Mirrors `lower`/`resolve`: shift
/// ranks come from kernel items whose next symbol begins with `terminal`;
/// the shift survives a strictly lower reduction rank, or an equal one with
/// right associativity. Owner contexts rename sources, which only ordering
/// lists observe, so helpers under ordering lists answer false (conservative).
pub(super) fn shift_wins(
    model: &Model<'_>,
    precedence: &Precedence,
    domain: usize,
    kernel: &[u32],
    reduce: u32,
    terminal: usize,
) -> Result<bool, CompileError> {
    let budget = &model.budget;
    let ordered = !precedence.orders.positions.is_empty();
    let meta = &model.items[reduce as usize];
    if model.prods[meta.production].reference.is_none()
        || (ordered && model.is_helper(meta.production))
    {
        return Ok(false);
    }
    let reduction = rank_at(model, domain, reduce, true)?;
    let (mut greater, mut less, mut any) = (false, false, false);
    for &id in kernel {
        budget.work("lr", 1)?;
        let meta = &model.items[id as usize];
        let Some(next) = meta.next else { continue };
        if model.prods[meta.production].reference.is_none()
            || !model.first_of(next)?.contains(terminal)
        {
            continue;
        }
        if ordered && model.is_helper(meta.production) {
            return Ok(false);
        }
        any = true;
        match precedence.compare(model, &reduction, &rank_at(model, domain, id, false)?)? {
            Ordering::Greater => greater = true,
            Ordering::Less => less = true,
            Ordering::Equal => {}
        }
    }
    Ok(any && !greater && (less || reduction.assoc == Some(Assoc::Right)))
}

/// Whether completed item `winner` statically defeats completed item `loser`
/// on any shared lookahead (`dominance`, the pairwise reduce/reduce pruning
/// of `resolve`): then importing a lookahead into the loser is invisible
/// where the winner already reduces. Helpers under ordering lists answer
/// false, as in `shift_wins`.
pub(super) fn reduce_dominates(
    model: &Model<'_>,
    precedence: &Precedence,
    domain: usize,
    winner: u32,
    loser: u32,
) -> Result<bool, CompileError> {
    let ordered = !precedence.orders.positions.is_empty();
    let mut candidates = Vec::with_capacity(2);
    for id in [winner, loser] {
        let production = model.items[id as usize].production;
        let flat = &model.prods[production];
        if flat.reference.is_none() {
            return Ok(false);
        }
        if ordered && model.is_helper(production) {
            return Ok(false);
        }
        candidates.push(Candidate {
            action: LrAction::Reduce {
                production: u32::try_from(production).unwrap_or(u32::MAX),
            },
            rank: rank_at(model, domain, id, true)?,
        });
    }
    Ok(dominance(model, precedence, &candidates[0], &candidates[1])? == Ordering::Greater)
}

/// Every item contributing a shift or reduce candidate on `symbol` belongs to
/// an auxiliary helper (a repeat helper's closure into its repeated content
/// does not make an outer shift candidate non-auxiliary).
fn auxiliary_only(model: &Model<'_>, state: &RawState, symbol: Sym) -> Result<bool, CompileError> {
    let Some(terminal) = model.terminal(symbol) else {
        return Ok(false);
    };
    let mut kernel_shifts = false;
    for item in &state.kernel {
        model.budget.work("lr", 1)?;
        let meta = &model.items[item.id as usize];
        if model.prods[meta.production].reference.is_none() {
            continue;
        }
        if model.acts_on(item.id, &item.look, terminal)? {
            if !model.is_helper(meta.production) {
                return Ok(false);
            }
            if meta.next.is_some() {
                kernel_shifts = true;
            }
        }
    }
    for item in &state.items {
        model.budget.work("lr", 1)?;
        let meta = &model.items[item.id as usize];
        if model.prods[meta.production].reference.is_none() {
            continue;
        }
        if (meta.next.is_none() || !kernel_shifts)
            && model.acts_on(item.id, &item.look, terminal)?
            && !model.is_helper(meta.production)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn action_key(action: &LrAction) -> (u8, u32, bool) {
    match *action {
        LrAction::Shift { state, extra } => (0, state, extra),
        LrAction::Reduce { production } => (1, production, false),
        LrAction::Accept => (2, 0, false),
        LrAction::Deferred { decision } => (3, decision, false),
    }
}

fn resolve(
    model: &Model<'_>,
    precedence: &Precedence,
    state: &RawState,
    id: usize,
    symbol: Sym,
    candidates: &[Candidate<'_>],
) -> Result<Vec<LrAction>, CompileError> {
    let budget = &model.budget;
    budget.work("lr", candidates.len())?;
    if let Some(first) = candidates.first()
        && candidates
            .iter()
            .all(|candidate| candidate.action == first.action)
    {
        super::storage::<LrAction>(budget, 1)?;
        budget.cells("lr", 1)?;
        return Ok(vec![first.action]);
    }
    super::storage::<bool>(budget, candidates.len())?;
    let mut keep = vec![true; candidates.len()];
    prune_dominated_reductions(model, precedence, candidates, &mut keep)?;
    let unanimous = prune_by_precedence(model, precedence, candidates, &mut keep)?;
    prune_by_associativity(budget, candidates, &mut keep, unanimous)?;
    let mut actions = Vec::new();
    let mut sources = BTreeSet::new();
    for (candidate, keep) in candidates.iter().zip(&keep) {
        budget.work("lr", 1)?;
        if *keep {
            budget.cells("lr", 1)?;
            super::grow(&mut actions, budget)?;
            actions.push(candidate.action);
            precedence.sources(candidate.rank.source, &mut sources, budget)?;
        }
    }
    super::sort_work(budget, actions.len())?;
    actions.sort_unstable_by_key(action_key);
    actions.dedup();
    if actions.len() == 1 {
        return Ok(actions);
    }
    // CLI e1sr1/e1sr5: an equal-rank shift/reduce among repeat-helper
    // productions only is not reported; the reduction wins in either member
    // order. The same shape in named rules refuses (e1sr3/e1sr4).
    budget.work("lr", actions.len())?;
    budget.work("lr", actions.len())?;
    let shifts = actions.iter().any(|a| matches!(a, LrAction::Shift { .. }));
    let reduces = actions.iter().any(|a| matches!(a, LrAction::Reduce { .. }));
    budget.work("lr", actions.len())?;
    if shifts && reduces && auxiliary_only(model, state, symbol)? {
        actions.retain(|a| !matches!(a, LrAction::Shift { .. }));
        if actions.len() == 1 {
            return Ok(actions);
        }
    }
    // CLI coverage_{a_b,a,a_b_unused}, self_coverage_{expr,root_expr},
    // coverage_three_*: coverage is EXACT equality of the distinct surviving
    // rule set, not subset/superset containment and not pairwise coverage.
    super::storage::<Sym>(budget, sources.len())?;
    if actions.len() > 1
        && precedence
            .declared
            .contains(&sources.iter().copied().collect::<Vec<_>>())
    {
        return Ok(actions);
    }
    Err(undeclared_conflict_error(model, state, id, symbol, &sources)?)
}

fn prune_dominated_reductions(
    model: &Model<'_>,
    precedence: &Precedence,
    candidates: &[Candidate<'_>],
    keep: &mut [bool],
) -> Result<(), CompileError> {
    let budget = &model.budget;
    for (i, a) in candidates.iter().enumerate() {
        for (j, b) in candidates.iter().enumerate().skip(i + 1) {
            budget.work("lr", 1)?;
            if a.action != b.action
                && matches!(
                    (a.action, b.action),
                    (LrAction::Reduce { .. }, LrAction::Reduce { .. })
                )
            {
                match dominance(model, precedence, a, b)? {
                    Ordering::Greater => keep[j] = false,
                    Ordering::Less => keep[i] = false,
                    Ordering::Equal => {}
                }
            }
        }
    }
    Ok(())
}

fn prune_by_precedence(
    model: &Model<'_>,
    precedence: &Precedence,
    candidates: &[Candidate<'_>],
    keep: &mut [bool],
) -> Result<bool, CompileError> {
    // CLI w3d-shift / w3d-reduce-range: compare the whole surviving
    // reduction range to ALL kernel shift ranks. Reduce 1 beats shifts {0,1};
    // shifts {0,2} straddle 1 and conflict, even with right associativity.
    // A shift greater than one reduction and equal to another beats BOTH.
    // Pairwise candidate deletion invents conflicts and silently loses branches.
    let budget = &model.budget;
    let mut greater = false;
    let mut less = false;
    for (reduction, &kept) in candidates.iter().zip(keep.iter()) {
        budget.work("lr", 1)?;
        if !kept || !matches!(reduction.action, LrAction::Reduce { .. }) {
            continue;
        }
        for shift in candidates {
            budget.work("lr", 1)?;
            if matches!(shift.action, LrAction::Shift { .. }) {
                match precedence.compare(model, &reduction.rank, &shift.rank)? {
                    Ordering::Greater => greater = true,
                    Ordering::Less => less = true,
                    Ordering::Equal => {}
                }
            }
        }
    }
    for (candidate, kept) in candidates.iter().zip(keep.iter_mut()) {
        budget.work("lr", 1)?;
        if matches!(
            (greater, less, candidate.action),
            (true, false, LrAction::Shift { .. }) | (false, true, LrAction::Reduce { .. })
        ) {
            *kept = false;
        }
    }
    Ok(!greater && !less)
}

fn prune_by_associativity(
    budget: &Budget,
    candidates: &[Candidate<'_>],
    keep: &mut [bool],
    unanimous: bool,
) -> Result<(), CompileError> {
    let mut assoc = None;
    let mut same_assoc = unanimous;
    let mut has_reduce = false;
    let mut has_shift = false;
    for (candidate, &kept) in candidates.iter().zip(keep.iter()) {
        budget.work("lr", 1)?;
        if !kept {
            continue;
        }
        match candidate.action {
            LrAction::Reduce { .. } => {
                if has_reduce && assoc != candidate.rank.assoc {
                    same_assoc = false;
                }
                assoc = candidate.rank.assoc;
                has_reduce = true;
            }
            LrAction::Shift { .. } => has_shift = true,
            _ => {}
        }
    }
    if has_reduce && has_shift && same_assoc {
        for (candidate, kept) in candidates.iter().zip(keep.iter_mut()) {
            budget.work("lr", 1)?;
            if matches!(
                (assoc, candidate.action),
                (Some(Assoc::Left), LrAction::Shift { .. })
                    | (Some(Assoc::Right), LrAction::Reduce { .. })
            ) {
                *kept = false;
            }
        }
    }
    Ok(())
}

fn undeclared_conflict_error(
    model: &Model<'_>,
    state: &RawState,
    id: usize,
    symbol: Sym,
    sources: &BTreeSet<Sym>,
) -> Result<CompileError, CompileError> {
    let budget = &model.budget;
    let mut detail = String::new();
    detail_space(
        &mut detail,
        model
            .name(symbol)
            .len()
            .saturating_mul(6)
            .saturating_add(96),
        budget,
    )?;
    let _ = writeln!(
        detail,
        "undeclared conflict in state {id} on lookahead {:?}; items:",
        model.name(symbol)
    );
    super::storage::<&str>(budget, sources.len())?;
    let mut bytes = 32usize;
    for source in sources {
        budget.work("lr", 1)?;
        let name = model.name(*source);
        budget.work("lr", name.len())?;
        bytes = bytes.saturating_add(name.len().saturating_mul(6).saturating_add(4));
    }
    detail_space(&mut detail, bytes, budget)?;
    let _ = writeln!(
        detail,
        "  conflicting rules: {:?}",
        sources
            .iter()
            .map(|source| model.name(*source))
            .collect::<Vec<_>>()
    );
    for item in &state.items {
        let meta = &model.items[item.id as usize];
        budget.work("lr", 1)?;
        let relevant = match model.terminal(symbol) {
            Some(terminal) => model.acts_on(item.id, &item.look, terminal)?,
            None => false,
        };
        budget.work(
            "lr",
            1 + usize::BITS as usize - state.kernel.len().leading_zeros() as usize,
        )?;
        if !relevant
            && state
                .kernel
                .binary_search_by_key(&item.id, |item| item.id)
                .is_err()
        {
            continue;
        }
        let production = &model.prods[meta.production];
        let lhs = if production.reference.is_none() {
            "<augmented>"
        } else {
            model.name(production.lhs)
        };
        name_space(&mut detail, lhs, budget)?;
        let _ = write!(detail, "  {lhs} ->");
        for dot in 0..=production.symbols.len() {
            detail_space(&mut detail, 8, budget)?;
            if dot == meta.dot {
                detail.push_str(" •");
            }
            if let Some(&symbol) = production.symbols.get(dot) {
                name_space(&mut detail, model.name(symbol), budget)?;
                let _ = write!(detail, " {:?}", model.name(symbol));
            }
        }
        detail_space(&mut detail, 8, budget)?;
        detail.push_str(" , {");
        budget.work("lr", item.look.0.len())?;
        for (i, terminal) in item.look.iter().enumerate() {
            name_space(&mut detail, model.name(model.symbol(terminal)), budget)?;
            if i != 0 {
                detail.push_str(", ");
            }
            let _ = write!(detail, "{:?}", model.name(model.symbol(terminal)));
        }
        detail_space(&mut detail, 2, budget)?;
        detail.push_str("}\n");
    }
    Ok(CompileError::new("lr", detail))
}
