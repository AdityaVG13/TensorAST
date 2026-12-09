//! Public row layout and sparse lookahead order.
mod legacy;

use super::{Cell, Rules, SourceState};
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{Generator, Sym, SymKind};
use crate::langfile::compact::Bytes;
use crate::language::{END, ERROR, SymbolId, SymbolRole};
use crate::lr::{CohortLineage, external_symbol_ids};
use crate::scan::ScannerConfig;
use crate::states::{LookaheadOrder, PublicState, Transition};
use crate::table::{Action, ParseTable};
use crate::vocab::Vocab;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

/// Fix cohort position after transparent units and duplicate rows are folded.
/// When a residual's leading row folds back into an ancestor, its earliest
/// distinct descendant retains the split slot.
fn cohort_ranks(
    lineage: &CohortLineage,
    classes: &[u32],
    count: usize,
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    const ABSENT: u32 = u32::MAX;
    let parents = &lineage.parents;
    budget.alloc("assemble", count, size_of::<usize>())?;
    budget.alloc(
        "assemble",
        parents.len(),
        2 * size_of::<u32>() + size_of::<Option<(usize, u32)>>(),
    )?;
    budget.work("assemble", count + parents.len())?;
    let projected: Vec<_> = lineage
        .observations
        .iter()
        .map(|&id| classes[id as usize])
        .collect();
    let mut ranks = vec![usize::MAX; count];
    let mut owners = vec![ABSENT; parents.len()];
    for (slot, &id) in projected.iter().enumerate() {
        if id != ABSENT && ranks[id as usize] == usize::MAX {
            ranks[id as usize] = slot;
            owners[slot] = id;
        }
    }
    let mut descendants: Vec<Option<(usize, u32)>> = vec![None; parents.len()];
    for slot in (0..parents.len()).rev() {
        let parent = parents[slot];
        if parent == ABSENT {
            continue;
        }
        let original = projected[slot];
        let first = if owners[slot] != ABSENT {
            (slot, owners[slot])
        } else if let Some((mut rank, id)) = descendants[slot] {
            let mut ancestor = parent;
            while original != ABSENT && ancestor != ABSENT {
                budget.work("assemble", 1)?;
                if projected[ancestor as usize] == original {
                    ranks[id as usize] = slot;
                    rank = slot;
                    break;
                }
                ancestor = parents[ancestor as usize];
            }
            (rank, id)
        } else {
            continue;
        };
        let child = &mut descendants[parent as usize];
        if child.is_none_or(|earlier| first < earlier) {
            *child = Some(first);
        }
    }
    Ok(ranks)
}

pub(super) fn state_order(
    count: usize,
    start: usize,
    width: impl Fn(usize) -> usize,
    lineage: &CohortLineage,
    classes: &[u32],
    generator: Generator,
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    let error = count;
    budget.alloc("assemble", count + 1, size_of::<usize>())?;
    let mut order = Vec::with_capacity(count + 1);
    order.push(error);
    order.extend(0..count);
    let work = order.len().saturating_mul(1 + order.len().ilog2() as usize);
    if !lineage.parents.is_empty() {
        let ranks = cohort_ranks(lineage, classes, count, budget)?;
        budget.work("assemble", work)?;
        order[1..].sort_unstable_by_key(|&id| (ranks[id], id));
    }
    let key = |id| {
        if id == error {
            (0, Reverse(0))
        } else if id == start {
            (1, Reverse(0))
        } else {
            (2, Reverse(width(id)))
        }
    };
    if generator.uses_legacy_state_order() {
        legacy::sort(&mut order, |a, b| key(a) < key(b), budget)?;
    } else {
        budget.work("assemble", work)?;
        order.sort_unstable_by_key(|&id| key(id));
    }
    Ok(order)
}

#[derive(PartialEq, Eq, Hash)]
struct Terminal {
    actions: Vec<Cell>,
    reusable: bool,
    repetition: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Action(usize),
    Goto(u16),
}

struct Layout<'a, Mapping> {
    reuse_rivals: Vec<Vec<SymbolId>>,
    // An entry equals the current public state ID just when it is active in
    // this row. The recovery row uses zero and inactive symbols start at MAX.
    active: Vec<u16>,
    actions: HashMap<Terminal, usize>,
    reductions: &'a [u32],
    public: Mapping,
}

fn reuse_rival_symbols(
    rules: &Rules<'_>,
    budget: &Budget,
) -> Result<Vec<Vec<SymbolId>>, CompileError> {
    let count = rules.vocab.symbols.len();
    budget.alloc("assemble", count, size_of::<Vec<SymbolId>>())?;
    let mut out = vec![Vec::new(); count];
    let id = |index| {
        u16::try_from(index)
            .ok()
            .and_then(|i| rules.vocab.id(Sym::terminal(i)))
            .ok_or_else(|| CompileError::new("assemble", "absent lexical reuse rival symbol"))
    };
    for (i, rivals) in rules.lexical_reuse_rivals.iter().enumerate() {
        if rivals.is_empty() {
            continue;
        }
        budget.alloc("assemble", rivals.len(), size_of::<SymbolId>())?;
        budget.work("assemble", 1 + rivals.len())?;
        out[usize::from(id(i)?)] = rivals.iter().map(|&i| id(i)).collect::<Result<_, _>>()?;
    }
    Ok(out)
}

fn terminal_order(rules: &Rules<'_>, budget: &Budget) -> Result<Vec<SymbolId>, CompileError> {
    let count = rules.vocab.symbols.len();
    budget.alloc("assemble", count, size_of::<SymbolId>())?;
    budget.work("assemble", count + rules.grammar.tokens.len())?;
    let mut order = (0..count)
        .map(|id| SymbolId::try_from(id).unwrap_or(SymbolId::MAX))
        .collect::<Vec<_>>();
    // Public numbering promotes the word token to ID 1. Within a sparse
    // action group the original token extraction order still applies.
    for index in 0..rules.grammar.tokens.len() {
        let tid = Sym::checked_index(index, "assemble", "token")?;
        let symbol = rules
            .vocab
            .id(Sym::terminal(tid))
            .ok_or_else(|| CompileError::new("assemble", "absent lexical token symbol"))?;
        order[usize::from(symbol)] = SymbolId::try_from(index + 1).unwrap_or(SymbolId::MAX);
    }
    Ok(order)
}

impl<'a, Mapping: Fn(u32) -> PublicState> Layout<'a, Mapping> {
    fn new(
        rules: &Rules<'_>,
        error: &[Transition],
        reductions: &'a [u32],
        public: Mapping,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let reuse_rivals = reuse_rival_symbols(rules, budget)?;
        budget.alloc("assemble", reuse_rivals.len(), size_of::<u16>())?;
        budget.work("assemble", error.len())?;
        let mut active = vec![u16::MAX; reuse_rivals.len()];
        for entry in error {
            active[usize::from(entry.symbol)] = 0;
        }
        let mut layout = Self {
            reuse_rivals,
            active,
            actions: HashMap::new(),
            reductions,
            public,
        };
        // Recovery publishes the lexical extra action and the standalone
        // extra entry actions before any ordinary grammar rows.
        for &symbol in &rules.grammar.extra_symbols {
            budget.work("assemble", 1)?;
            if symbol.kind != SymKind::NonTerminal
                && let Some(id) = rules.vocab.id(symbol)
                && error.binary_search_by_key(&id, |e| e.symbol).is_ok()
            {
                layout.intern(
                    Terminal {
                        actions: vec![Cell::Shift(u32::MAX, true)],
                        reusable: true,
                        repetition: false,
                    },
                    budget,
                )?;
                break;
            }
        }
        for entry in error
            .iter()
            .filter(|entry| entry.next != PublicState::ERROR)
        {
            let reusable = layout.reusable(0, entry.symbol, budget)?;
            budget.alloc("assemble", 1, size_of::<Cell>())?;
            layout.intern(
                Terminal {
                    actions: vec![Cell::Shift(u32::from(entry.next.id()), false)],
                    reusable,
                    repetition: false,
                },
                budget,
            )?;
        }
        Ok(layout)
    }

    fn intern(&mut self, action: Terminal, budget: &Budget) -> Result<Group, CompileError> {
        let rank = self.actions.len();
        let rank = match self.actions.entry(action) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                budget.alloc("assemble", 1, 2 * size_of::<(Terminal, usize)>())?;
                *entry.insert(rank)
            }
        };
        Ok(Group::Action(rank))
    }

    fn action(
        &mut self,
        state: u16,
        source: &SourceState,
        symbol: SymbolId,
        actions: &[Action],
        budget: &Budget,
    ) -> Result<Group, CompileError> {
        budget.work("assemble", 1 + actions.len())?;
        budget.alloc("assemble", actions.len(), size_of::<Cell>())?;
        let reusable = self.reusable(state, symbol, budget)?;
        let repetition = source.repetitions.binary_search(&symbol).is_ok();
        let actions = actions
            .iter()
            .map(|action| match *action {
                Action::Shift { state: next, extra } => {
                    let next = (self.public)(next).id();
                    Cell::Shift(
                        if extra && next == state {
                            u32::MAX
                        } else {
                            u32::from(next)
                        },
                        extra,
                    )
                }
                Action::Reduce { production, .. } => {
                    Cell::Reduce(self.reductions[production as usize])
                }
                Action::Accept => Cell::Accept,
                Action::Deferred { .. } => unreachable!("layout receives expanded actions"),
            })
            .collect();
        self.intern(
            Terminal {
                actions,
                reusable,
                repetition,
            },
            budget,
        )
    }

    fn reusable(
        &self,
        state: u16,
        symbol: SymbolId,
        budget: &Budget,
    ) -> Result<bool, CompileError> {
        let rivals = &self.reuse_rivals[usize::from(symbol)];
        budget.work("assemble", rivals.len())?;
        Ok(!rivals
            .iter()
            .any(|&other| self.active[usize::from(other)] == state))
    }
}

pub(super) fn lookahead_order(
    rows: &[Vec<Transition>],
    sources: &[&SourceState],
    public: impl Fn(u32) -> PublicState,
    reductions: &[u32],
    rules: &Rules<'_>,
    budget: &Budget,
) -> Result<Option<LookaheadOrder>, CompileError> {
    let sparse_limit = (rules.vocab.symbols.len() / 2).min(64);
    if !rows
        .iter()
        .skip(2)
        .any(|r| (2..=sparse_limit).contains(&r.len()))
    {
        return Ok(None);
    }
    let mut layout = Layout::new(rules, &rows[0], reductions, public, budget)?;
    let terminal_order = terminal_order(rules, budget)?;
    budget.alloc("assemble", rows.len(), size_of::<u32>())?;
    let mut offsets = vec![u32::MAX; rows.len()];
    let mut bytes = Vec::new();
    for (index, ((row, offset), &source)) in rows
        .iter()
        .zip(&mut offsets)
        .skip(1)
        .zip(sources)
        .enumerate()
    {
        let state = u16::try_from(index + 1).unwrap_or(u16::MAX);
        budget.work("assemble", row.len())?;
        for &(symbol, _) in &source.actions {
            layout.active[usize::from(symbol)] = state;
        }
        let sparse = state > 1 && (2..=sparse_limit).contains(&row.len());
        let mut groups = BTreeMap::<Group, Vec<u8>>::new();
        if sparse {
            budget.alloc("assemble", row.len(), 64)?;
            budget.work("assemble", row.len() * (1 + 2 * row.len().ilog2() as usize))?;
        }
        let mut actions = source.actions.iter().peekable();
        for (position, entry) in row.iter().enumerate() {
            let group = if let Some((symbol, cell)) =
                actions.next_if(|(symbol, _)| *symbol == entry.symbol)
            {
                layout.action(state, source, *symbol, cell, budget)?
            } else {
                Group::Goto(entry.next.id())
            };
            if sparse {
                groups
                    .entry(group)
                    .or_default()
                    .push(u8::try_from(position).unwrap_or(u8::MAX));
            }
        }
        if sparse {
            let mut groups: Vec<_> = groups.into_iter().collect();
            groups.sort_unstable_by_key(|(group, members)| (members.len(), *group));
            for (group, members) in &mut groups {
                if matches!(group, Group::Action(_)) {
                    members.sort_unstable_by_key(|&position| {
                        let symbol = usize::from(row[usize::from(position)].symbol);
                        let external = rules.vocab.symbols[symbol].role == SymbolRole::External;
                        (!external, terminal_order[symbol])
                    });
                }
            }
            let perm = groups
                .iter()
                .flat_map(|(_, members)| members.iter().copied());
            let row_width = u8::try_from(row.len()).unwrap_or(u8::MAX);
            if !perm.clone().eq(0..row_width) {
                // A u16 graph has fewer than 65,536 rows of at most 64 bytes.
                *offset = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
                bytes.extend(perm);
            }
        }
    }
    Ok((!bytes.is_empty()).then(|| LookaheadOrder {
        bytes: Bytes::owned(bytes),
        offsets,
    }))
}

/// Compute per-state misplaced-layout recovery fallback flags strictly from
/// compiled parse-table actions and scanner capabilities (zero `supertypes`
/// or ABI checks).
///
/// Layout grammars with an external non-word extra (e.g. external `Until`
/// comment scanner) allow fallback in states with no layout action that admit
/// non-`END`/non-`ERROR` syntax, while keeping internal-extra layout grammars
/// on their missing-token path.
pub(in crate::compile) fn compute_layout_recovery_fallback(
    table: &ParseTable,
    scanner: &ScannerConfig,
    external_count: usize,
    vocab: &Vocab,
    budget: &Budget,
) -> Result<Vec<u64>, CompileError> {
    let state_count = table.states.len();
    let words = state_count.div_ceil(64);
    budget.alloc("assemble", words, size_of::<u64>())?;
    budget.work("assemble", words.max(1))?;
    let mut bitset = vec![0_u64; words];
    if !scanner.has_layout() {
        return Ok(bitset);
    }
    let external_ids = external_symbol_ids(external_count, vocab, "assemble", budget)?;
    let mut non_word_extra_symbols = Vec::new();
    for (ext_idx, &ext_sym) in external_ids.iter().enumerate() {
        budget.work("assemble", 1)?;
        if !scanner.is_layout(ext_sym) && scanner.non_word_external(ext_idx) {
            non_word_extra_symbols.push(ext_sym);
        }
    }
    if non_word_extra_symbols.is_empty() {
        return Ok(bitset);
    }
    let has_external_extra = table.states.iter().any(|state| {
        state.actions.iter().any(|&(sym, ref actions)| {
            non_word_extra_symbols.contains(&sym)
                && actions
                    .iter()
                    .any(|a| matches!(a, Action::Shift { extra: true, .. }))
        })
    });
    if !has_external_extra {
        return Ok(bitset);
    }
    for (state_idx, state) in table.states.iter().enumerate() {
        budget.work("assemble", state.actions.len().saturating_add(1))?;
        let mut has_layout_action = false;
        let mut accepts_other = false;
        for &(symbol, ref actions) in &state.actions {
            if actions.is_empty() {
                continue;
            }
            if scanner.is_layout(symbol) {
                has_layout_action = true;
                break;
            }
            if symbol != END && symbol != ERROR {
                accepts_other = true;
            }
        }
        if !has_layout_action && accepts_other {
            bitset[state_idx / 64] |= 1_u64 << (state_idx % 64);
        }
    }
    Ok(bitset)
}
