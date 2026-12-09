//! Stable merging and exact minimization of LR states.
//!
//! Compatible merging stays within one LR(0) core (or, for public observation
//! states, one public completion core) and reserved-word context.
//! Common lookaheads require equal actions after target-class mapping. One-sided
//! cells may be imported only when their tokens are lexically independent of
//! the other state's admitted tokens and separator prefixes. External tokens
//! are never imported: they change scanner admission. Execution states never
//! import END either, since recovery reads END admission. Public observation
//! compaction (`public_merge`) runs directly on caller-local lowered states
//! before execution compaction. Ordered cohorts can share a one-sided END
//! reduction when both already perform it on an ordinary terminal. Final
//! compaction also considers END twins (`super::twins`) and settled completions.
//! Declared-conflict cells follow the same rule as single-action cells.
//!
//! Self-targets remain observable: merging must not turn a non-self transition
//! into a self transition. Ascending state order gives deterministic groups.
//!
//! Exact minimization additionally requires equal complete action cells, gotos
//! and reserved words after target-class mapping. Both operations share the
//! refinement inputs and emitter. Public cohorts apply splits in discovery
//! order. Execution minimization refines against one snapshot per round.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use super::bits::Bits;
use super::{Automaton, LrAction, LrState, MergeLaw, ProdRef};
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::compile::partition::{Groups, number};
use crate::grammar::{Sym, SymKind};

/// Lexical and core facts gathered by construction for `merge`.
pub(super) struct Lexicon {
    /// Per state: its LR(0) core id (`danger::Danger::core`).
    pub core: Vec<u32>,
    /// Terminal index of every lookahead symbol in the automaton.
    pub index: HashMap<Sym, usize>,
    /// Per terminal index: the valid terminals it may not join.
    pub clash: Vec<Bits>,
    /// Size of the terminal space.
    pub terminal_count: usize,
    /// `MergeLaw::Exact` admits only plain one-sided cells (a single reduction
    /// or accept), so a resolver refusal of a merged conflict cell still finds
    /// today's automaton.
    pub law: MergeLaw,
}

impl Lexicon {
    fn valid(&self, state: &LrState, budget: &Budget) -> Result<Bits, CompileError> {
        let mut valid = Bits::new(self.terminal_count, budget)?;
        for (sym, cell) in &state.actions {
            if let (false, Some(&t)) = (cell.is_empty(), self.index.get(sym)) {
                valid.insert(t, budget)?;
            }
        }
        Ok(valid)
    }

    /// Whether admitting `cell` on `sym` in a state with terminals `valid`
    /// could change that state's parse of input it already accepted.
    /// The cell's shape does not matter: a one-sided shift or declared-conflict
    /// cell, like a plain reduction, acts only on input the other side
    /// rejected (file comment, `rc1`). An extra shift is observable through
    /// its self-ness, so it never joins a state lacking it.
    fn exposes(
        &self,
        sym: Sym,
        cell: &[LrAction],
        valid: &Bits,
        import_end: bool,
        budget: &Budget,
    ) -> Result<bool, CompileError> {
        let plain = matches!(cell, [LrAction::Reduce { .. } | LrAction::Accept]);
        let extra = cell
            .iter()
            .any(|a| matches!(a, LrAction::Shift { extra: true, .. }));
        if (self.law == MergeLaw::Exact && !plain)
            || extra
            || sym.kind == SymKind::External
            || (sym.kind == SymKind::End && !import_end)
        {
            return Ok(true);
        }
        if sym.kind == SymKind::End {
            return Ok(false);
        }
        let Some(&t) = self.index.get(&sym) else {
            return Ok(true);
        };
        self.clash[t].intersects(valid, budget)
    }
}

/// A merged class under construction: class-mapped cells and gotos.
struct Group {
    members: Vec<u32>,
    /// END-twin roots of the members (`public_partition` only).
    twins: Vec<u32>,
    pinned: bool,
    actions: BTreeMap<Sym, Vec<LrAction>>,
    gotos: BTreeMap<Sym, u32>,
    valid: Bits,
    repetition_shifts: Vec<(Sym, u32)>,
}

const OWN: u32 = u32::MAX;

/// Value-interned pool for one split call's class-mapped action cells: equal
/// mapped cells share one id, so rows hash and compare `(Sym, u32)` tuples
/// instead of allocating a `Vec<LrAction>` per action per member. Single-threaded
/// per split call; `Rc` adds no new requirement.
#[derive(Default)]
struct CellInterner {
    by_value: HashMap<Rc<[LrAction]>, u32>,
    by_id: Vec<Rc<[LrAction]>>,
    scratch: Vec<LrAction>,
}

impl CellInterner {
    fn clear(&mut self) {
        self.scratch.clear();
    }

    fn intern(&mut self, budget: &Budget) -> Result<u32, CompileError> {
        if let Some(&id) = self.by_value.get(self.scratch.as_slice()) {
            self.scratch.clear();
            return Ok(id);
        }
        // Reuse-friendly scratch precedent: retained group maps keep their storage charges.
        budget.work("lr", 1)?;
        let id = u32::try_from(self.by_id.len()).unwrap_or(u32::MAX);
        let shared: Rc<[LrAction]> = Rc::from(self.scratch.as_slice());
        self.scratch.clear();
        self.by_value.insert(Rc::clone(&shared), id);
        self.by_id.push(shared);
        Ok(id)
    }

    fn resolve(&self, id: u32) -> &[LrAction] {
        &self.by_id[id as usize]
    }
}

#[derive(PartialEq, Eq, Hash)]
struct ClassRow {
    actions: Vec<(Sym, u32)>,
    gotos: Vec<(Sym, u32)>,
    repetition_shifts: Vec<(Sym, u32)>,
    pinned: bool,
}

type MergedRow = (
    BTreeMap<Sym, Vec<LrAction>>,
    BTreeMap<Sym, u32>,
    BTreeMap<Sym, u32>,
    Vec<Sym>,
    std::collections::BTreeSet<(Sym, u32)>,
    std::collections::BTreeSet<Sym>,
);

fn flat_row(
    state: &LrState,
    id: u32,
    class: &[u32],
    reduce: Option<&[u32]>,
    cells: &mut CellInterner,
    budget: &Budget,
) -> Result<ClassRow, CompileError> {
    budget.work("lr", 1 + state.actions.len() + state.gotos.len())?;
    let own = class[id as usize];
    let mut pinned = false;
    let mut map = |target: u32, extra: bool| {
        if target == id {
            OWN
        } else if class[target as usize] == own {
            pinned |= extra;
            OWN
        } else {
            class[target as usize]
        }
    };
    let mut actions = Vec::with_capacity(state.actions.len());
    for (sym, cell) in &state.actions {
        cells.clear();
        for a in cell {
            cells.scratch.push(match *a {
                LrAction::Shift { state, extra } => LrAction::Shift {
                    state: map(state, extra),
                    extra,
                },
                LrAction::Reduce { production } => LrAction::Reduce {
                    production: reduce.map_or(production, |ids| ids[production as usize]),
                },
                other => other,
            });
        }
        actions.push((*sym, cells.intern(budget)?));
    }
    let gotos = state
        .gotos
        .iter()
        .map(|&(sym, t)| (sym, map(t, false)))
        .collect();
    budget.work("lr", state.repetition_shifts.len())?;
    super::storage::<(Sym, u32)>(budget, state.repetition_shifts.len())?;
    let repetition_shifts = state
        .repetition_shifts
        .iter()
        .map(|&(sym, target)| (sym, map(target, false)))
        .collect();
    Ok(ClassRow {
        actions,
        gotos,
        repetition_shifts,
        pinned,
    })
}

/// One state's class-mapped row, offered to an existing merge group.
struct Candidate<'a> {
    actions: &'a [(Sym, u32)],
    gotos: &'a [(Sym, u32)],
    repetition_shifts: &'a [(Sym, u32)],
    valid: &'a Bits,
    cells: &'a CellInterner,
}

impl ClassRow {
    fn candidate<'a>(&'a self, valid: &'a Bits, cells: &'a CellInterner) -> Candidate<'a> {
        Candidate {
            actions: &self.actions,
            gotos: &self.gotos,
            repetition_shifts: &self.repetition_shifts,
            valid,
            cells,
        }
    }
}

#[derive(Clone, Copy)]
struct SharedFollower {
    state: u32,
    group: usize,
    symbol: Sym,
    production: u32,
}

fn redundant_follower(
    state: &LrState,
    actions: &[(Sym, u32)],
    cells: &CellInterner,
    group: &Group,
    budget: &Budget,
) -> Result<Option<(Sym, u32)>, CompileError> {
    if !state.gotos.is_empty()
        || !state.repetition_shifts.is_empty()
        || !state.suppressed_reductions.is_empty()
        || !state.suppressed_shifts.is_empty()
    {
        return Ok(None);
    }
    budget.work("lr", actions.len())?;
    let mut ordinary = actions
        .iter()
        .filter(|&(_, id)| !matches!(cells.resolve(*id), [LrAction::Shift { extra: true, .. }]));
    let Some(&(symbol, id)) = ordinary.next() else {
        return Ok(None);
    };
    let [LrAction::Reduce { production }] = *cells.resolve(id) else {
        return Ok(None);
    };
    if symbol.kind != SymKind::Terminal || ordinary.next().is_some() {
        return Ok(None);
    }
    let lookup = group.actions.len().checked_ilog2().unwrap_or(0) as usize + 1;
    budget.work("lr", actions.len().saturating_mul(lookup))?;
    Ok(actions
        .iter()
        .all(|&(symbol, id)| group.actions.get(&symbol).map(Vec::as_slice) == Some(cells.resolve(id)))
        .then_some((symbol, production)))
}

/// Find a compatible extension for a caller whose only ordinary follower is
/// already represented by another member of its group. A wider group must
/// cover every other action of that group with the same canonical reductions
/// and extra targets. The membership can then contribute its follower there
/// while leaving the original group's coverage intact.
fn share_redundant_follower(
    groups: &mut [Group],
    row: &Candidate<'_>,
    shared: SharedFollower,
    lexicon: &Lexicon,
    budget: &Budget,
) -> Result<(), CompileError> {
    let original = &groups[shared.group];
    let mut destination = None;
    for (index, group) in groups.iter().enumerate() {
        budget.work("lr", 1)?;
        if group.actions.len() <= original.actions.len()
            || !group.gotos.is_empty()
            || group.actions.contains_key(&shared.symbol)
        {
            continue;
        }
        let lookup = group.actions.len().ilog2() as usize + 1;
        budget.work(
            "lr",
            group.actions.len() + original.actions.len().saturating_mul(lookup),
        )?;
        let covers = original.actions.iter().all(|(symbol, cell)| {
            *symbol == shared.symbol || group.actions.get(symbol) == Some(cell)
        });
        let same_reduction = group.actions.values().all(|cell| match cell.as_slice() {
            [LrAction::Reduce { production }] => *production == shared.production,
            [LrAction::Shift { extra: true, .. }] => true,
            _ => false,
        });
        if covers && same_reduction && fits(group, row, lexicon, true, budget)? {
            if destination.is_some() {
                return Ok(());
            }
            destination = Some(index);
        }
    }
    if let Some(index) = destination {
        let members = &mut groups[shared.group].members;
        budget.work("lr", members.len())?;
        let Ok(at) = members.binary_search(&shared.state) else { return Ok(()) };
        members.remove(at);

        let group = &mut groups[index];
        budget.work("lr", group.members.len())?;
        super::grow(&mut group.members, budget)?;
        let at = group.members.partition_point(|&id| id < shared.state);
        group.members.insert(at, shared.state);
        group.valid.union(row.valid, budget)?;
        super::storage::<(Sym, Vec<LrAction>)>(budget, 1)?;
        super::storage::<LrAction>(budget, 1)?;
        group.actions.insert(
            shared.symbol,
            vec![LrAction::Reduce {
                production: shared.production,
            }],
        );
    }
    Ok(())
}

fn fits(
    group: &Group,
    row: &Candidate<'_>,
    lexicon: &Lexicon,
    import_end: bool,
    budget: &Budget,
) -> Result<bool, CompileError> {
    budget.work("lr", 1)?;
    budget.work("lr", row.repetition_shifts.len())?;
    if group.pinned || group.repetition_shifts != row.repetition_shifts {
        return Ok(false);
    }
    if !actions_fit(
        row,
        group.actions.iter().map(|(&sym, cell)| (sym, cell.as_slice())),
        &group.valid,
        lexicon,
        import_end,
        budget,
    )? {
        return Ok(false);
    }
    for (sym, target) in row.gotos {
        budget.work("lr", 1)?;
        if group.gotos.get(sym).is_some_and(|t| t != target) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn actions_fit<'a>(
    row: &Candidate<'_>,
    other: impl Iterator<Item = (Sym, &'a [LrAction])>,
    valid: &Bits,
    lexicon: &Lexicon,
    import_end: bool,
    budget: &Budget,
) -> Result<bool, CompileError> {
    let mut peers = other.peekable();
    for &(sym, cell_id) in row.actions {
        let cell = row.cells.resolve(cell_id);
        while let Some((other_sym, other_cell)) = peers.next_if(|&(id, _)| id < sym) {
            budget.work("lr", 1)?;
            if lexicon.exposes(other_sym, other_cell, row.valid, import_end, budget)? {
                return Ok(false);
            }
        }
        budget.work("lr", 1)?;
        if let Some((_, other_cell)) = peers.next_if(|&(id, _)| id == sym) {
            if other_cell != cell {
                return Ok(false);
            }
        } else if lexicon.exposes(sym, cell, valid, import_end, budget)? {
            return Ok(false);
        }
    }
    for (sym, cell) in peers {
        budget.work("lr", 1)?;
        if lexicon.exposes(sym, cell, row.valid, import_end, budget)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn fits_peer(
    row: &Candidate<'_>,
    peer: &ClassRow,
    valid: &Bits,
    lexicon: &Lexicon,
    step: RefinementStep,
    budget: &Budget,
) -> Result<bool, CompileError> {
    budget.work("lr", 1 + row.repetition_shifts.len())?;
    if peer.pinned || peer.repetition_shifts != row.repetition_shifts {
        return Ok(false);
    }
    let peer_action = |sym: &Sym| {
        let at = peer.actions.binary_search_by_key(sym, |e| e.0).ok()?;
        Some(peer.actions[at].1)
    };
    let end = row.actions.first().filter(|(sym, _)| *sym == Sym::END);
    if let (Some(cell_id), None) | (None, Some(cell_id)) =
        (end.map(|&(_, cell)| cell), peer_action(&Sym::END))
    {
        budget.work("lr", row.actions.len())?;
        if !matches!(row.cells.resolve(cell_id), [LrAction::Reduce { .. }])
            || !row.actions.iter().any(|&(sym, action)| {
                sym.kind == SymKind::Terminal
                    && action == cell_id
                    && peer_action(&sym) == Some(cell_id)
            })
        {
            return Ok(false);
        }
    }
    if !actions_fit(
        row,
        peer.actions
            .iter()
            .map(|&(sym, cell)| (sym, row.cells.resolve(cell))),
        valid,
        lexicon,
        true,
        budget,
    )? {
        return Ok(false);
    }
    if matches!(step, RefinementStep::FullSweep) {
        for (sym, target) in row.gotos {
            budget.work("lr", 1)?;
            if let Ok(at) = peer.gotos.binary_search_by_key(sym, |e| e.0)
                && peer.gotos[at].1 != *target
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
/// Merge the execution states without changing the public observation graph.
pub(super) fn merge(
    states: Vec<LrState>,
    raw_provenance: &[super::RawEndProvenance],
    productions: Vec<ProdRef>,
    lexicon: &Lexicon,
    twin_pairs: &[(u32, u32)],
    budget: &Budget,
) -> Result<Automaton, CompileError> {
    let mut states = Cow::<[LrState]>::Owned(states);
    let mut class = compatible(
        &states,
        &lexicon.core,
        lexicon,
        EndContext::Execution(None),
        None,
        budget,
    )?;
    if lexicon.law == MergeLaw::Lookahead {
        let callers = compatible(
            &states,
            &lexicon.core,
            lexicon,
            EndContext::Followers(None),
            None,
            budget,
        )?;
        let twins = super::twins::roots(twin_pairs, states.len(), |id| id, budget)?;
        if share_followers(
            &mut states,
            &callers,
            &class,
            &twins,
            productions.len(),
            None,
            budget,
        )? {
            // Imports can split an old execution class, never authorize a new merge.
            class = compatible(
                &states,
                &class,
                lexicon,
                EndContext::Execution(None),
                None,
                budget,
            )?;
        }
    }
    emit(&states, raw_provenance, class, productions, budget)
}

fn clone_states(states: &[LrState], budget: &Budget) -> Result<Vec<LrState>, CompileError> {
    super::storage::<LrState>(budget, states.len())?;
    let mut copy = Vec::with_capacity(states.len());
    for state in states {
        budget.work(
            "lr",
            1 + state.actions.len()
                + state.gotos.len()
                + state.reserved.len()
                + state.repetition_shifts.len()
                + state.suppressed_reductions.len()
                + state.suppressed_shifts.len(),
        )?;
        super::storage::<(Sym, Vec<LrAction>)>(budget, state.actions.len())?;
        for (_, cell) in &state.actions {
            super::storage::<LrAction>(budget, cell.len())?;
        }
        super::storage::<(Sym, u32)>(
            budget,
            state.gotos.len() + state.repetition_shifts.len() + state.suppressed_reductions.len(),
        )?;
        super::storage::<Sym>(budget, state.reserved.len() + state.suppressed_shifts.len())?;
        copy.push(state.clone());
    }
    Ok(copy)
}

/// Two-phase compatible merge of caller-local lowered states into the public
/// observation automaton:
/// 1. Non-END compaction over `cores` (pooling equivalent pure completion cores
///    under canonical `reduce`), plus follower sharing and exact minimization,
///    so non-END classmates merge before END-twin closure.
/// 2. Public END-twin / pure-completion merge over the closed classes.
pub(super) fn public_merge(
    states: &[LrState],
    cores: &[u32],
    discovery: &[usize],
    twin_pairs: &[(u32, u32)],
    lexicon: &Lexicon,
    reduce: &[u32],
    budget: &Budget,
) -> Result<super::PublicObservation, CompileError> {
    let mut work = Cow::Borrowed(states);
    let mut parents = Vec::new();
    let mut class = compatible(
        &work,
        cores,
        lexicon,
        EndContext::Execution(Some(reduce)),
        Some(CohortOrder {
            discovery,
            parents: &mut parents,
        }),
        budget,
    )?;

    if lexicon.law == MergeLaw::Lookahead {
        let callers = compatible(
            &work,
            cores,
            lexicon,
            EndContext::Followers(Some(reduce)),
            None,
            budget,
        )?;

        let raw_twins = super::twins::roots(twin_pairs, work.len(), |id| id, budget)?;
        if share_followers(
            &mut work,
            &callers,
            &class,
            &raw_twins,
            reduce.len(),
            Some(reduce),
            budget,
        )? {
            super::storage::<usize>(budget, class.len())?;
            let order: Vec<_> = class.iter().map(|&id| id as usize).collect();
            class = compatible(
                &work,
                &class,
                lexicon,
                EndContext::Execution(Some(reduce)),
                Some(CohortOrder {
                    discovery: &order,
                    parents: &mut parents,
                }),
                budget,
            )?;
        }
    }

    super::storage::<u32>(budget, class.len())?;
    let (merged, merge_class) = emit_states(&work, class.clone(), budget)?;

    let (exact, exact_class) = minimize_states(&merged, budget)?;
    super::storage::<u32>(budget, exact.len())?;
    let mut exact_cores = vec![u32::MAX; exact.len()];
    for (source, &c) in merge_class.iter().enumerate() {
        let slot = &mut exact_cores[exact_class[c as usize] as usize];
        if *slot == u32::MAX {
            *slot = cores[source];
        }
    }
    let finished = |state: u32| exact_class[merge_class[state as usize] as usize];
    let twins = super::twins::roots(twin_pairs, exact.len(), finished, budget)?;
    let pub_class = compatible(
        &exact,
        &exact_cores,
        lexicon,
        EndContext::Public(&twins, reduce),
        None,
        budget,
    )?;
    let count = pub_class.iter().max().map_or(0, |&last| last as usize + 1);
    super::storage::<u32>(budget, parents.len())?;
    budget.work("lr", class.len())?;
    let mut projected = vec![u32::MAX; parents.len()];
    for (slot, member) in class.into_iter().zip(merge_class) {
        projected[slot as usize] = pub_class[exact_class[member as usize] as usize];
    }
    debug_assert_eq!(pub_class[0], 0);
    let states = emit_rows(&exact, &pub_class, count, budget)?;
    Ok(super::PublicObservation {
        states,
        lineage: super::CohortLineage {
            parents,
            observations: projected,
        },
    })
}

#[derive(Clone, Copy)]
enum EndContext<'a> {
    Execution(Option<&'a [u32]>),

    Public(&'a [u32], &'a [u32]),
    Followers(Option<&'a [u32]>),
}

#[derive(Clone, Copy, Default)]
struct CallerGroup {
    members: u8,
    crosses: bool,
}

/// A lexical caller class crosses an execution class when the latter groups
/// its members with a different caller. Collapsing execution rows would erase
/// that choice. Otherwise ignoring END only coarsens the existing partition:
/// it is not evidence that unrelated reductions should acquire new followers.
fn caller_groups(
    callers: &[u32],
    execution: &[u32],
    budget: &Budget,
) -> Result<Vec<CallerGroup>, CompileError> {
    super::storage::<CallerGroup>(budget, callers.len())?;
    let mut groups = vec![CallerGroup::default(); callers.len()];
    super::storage::<Option<u32>>(budget, callers.len())?;
    let mut first = vec![None; callers.len()];
    for (&caller, &state) in callers.iter().zip(execution) {
        let other = *first[state as usize].get_or_insert(caller);
        if caller != other {
            groups[other as usize].crosses = true;
            groups[caller as usize].crosses = true;
        }
        let count = &mut groups[caller as usize].members;
        *count = count.saturating_add(1);
    }
    Ok(groups)
}

/// Only ordinary, unambiguous reductions cross caller contexts. Group before
/// execution compaction: its END split can first join a punctuation caller to
/// a keyword caller, concealing a separate word caller compatible with the punctuation.
fn share_followers(
    states: &mut Cow<'_, [LrState]>,
    callers: &[u32],
    execution: &[u32],
    twins: &[u32],
    production_count: usize,
    reduce: Option<&[u32]>,
    budget: &Budget,
) -> Result<bool, CompileError> {
    let canonical = |p: u32| reduce.map_or(p, |ids| ids[p as usize]);
    let groups = caller_groups(callers, execution, budget)?;
    let mut changed = false;
    super::storage::<usize>(budget, production_count)?;
    let mut last_state = vec![usize::MAX; production_count];
    let mut members = Vec::new();
    for (id, (&caller, state)) in callers.iter().zip(states.iter()).enumerate() {
        if groups[caller as usize].members < 2 {
            continue;
        }
        budget.work("lr", state.actions.len())?;
        let proof = if groups[caller as usize].crosses {
            None
        } else {
            let Some((_, first)) = state.actions.first() else {
                continue;
            };
            let [LrAction::Reduce { production: p0 }] = first.as_slice() else {
                continue;
            };
            let c0 = canonical(*p0);
            if !state.actions.iter().all(|(_, cell)| {
                matches!(cell.as_slice(), [LrAction::Reduce { production }] if canonical(*production) == c0)
            }) {
                continue;
            }
            Some(twins[id])
        };
        for (_, cell) in &state.actions {
            if let [LrAction::Reduce { production }] = cell.as_slice() {
                let prod = canonical(*production);
                let seen = &mut last_state[prod as usize];
                if *seen != id {
                    *seen = id;
                    super::grow(&mut members, budget)?;
                    members.push(((caller, proof, prod), id));
                }
            }
        }
    }
    super::sort_work(budget, members.len())?;
    members.sort_unstable();
    let mut terminals = Vec::new();
    for group in members.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1) {
        let ((_, _, production), _) = group[0];
        terminals.clear();
        for &(_, id) in group {
            let actions = &states[id].actions;
            budget.work("lr", actions.len())?;
            for (sym, cell) in actions {
                if sym.kind == SymKind::Terminal
                    && matches!(cell.as_slice(), [LrAction::Reduce { production: p }] if canonical(*p) == production)
                {
                    super::grow(&mut terminals, budget)?;
                    terminals.push(*sym);
                }
            }
        }
        super::sort_work(budget, terminals.len())?;
        terminals.sort_unstable();
        terminals.dedup();
        for &(_, id) in group {
            let len = states[id].actions.len();
            let depth = len.checked_ilog2().unwrap_or(0) as usize + 1;
            budget.work("lr", depth.saturating_mul(terminals.len()))?;
            for &sym in &terminals {
                let search = states[id].actions[..len].binary_search_by_key(&sym, |e| e.0);
                if search.is_err() {
                    if let Cow::Borrowed(source) = states {
                        *states = Cow::Owned(clone_states(source, budget)?);
                    }
                    let row = &mut states.to_mut()[id].actions;
                    super::grow(row, budget)?;
                    super::storage::<LrAction>(budget, 1)?;
                    row.push((sym, vec![LrAction::Reduce { production }]));
                }
            }
            if states[id].actions.len() != len {
                changed = true;
                let row = &mut states.to_mut()[id].actions;
                super::sort_work(budget, row.len())?;
                row.sort_unstable_by_key(|e| e.0);
            }
        }
    }
    Ok(changed)
}

fn compatible(
    states: &[LrState],
    cores: &[u32],
    lexicon: &Lexicon,
    context: EndContext<'_>,
    order: Option<CohortOrder<'_>>,
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    super::storage::<Bits>(budget, states.len())?;
    let valid: Vec<Bits> = states
        .iter()
        .map(|state| lexicon.valid(state, budget))
        .collect::<Result<_, _>>()?;
    let keys: Vec<(u32, &[Sym])> = states
        .iter()
        .zip(cores)
        .map(|(state, &core)| (core, state.reserved.as_slice()))
        .collect();
    refine(states, keys, order, budget, |ids, class, step| {
        if matches!(step, RefinementStep::Snapshot) {
            return regroup(ids, states, class, &valid, lexicon, context, budget);
        }
        let EndContext::Execution(reduce) = context else {
            unreachable!("only the publication build tracks split ancestry")
        };
        regroup_ordered(ids, states, class, &valid, lexicon, (reduce, step), budget)
    })
}

/// Retain a pairwise compatible prefix of witnesses. A rejected row joins the
/// residual in the order that its first incompatible witness was encountered.
/// Equal unpinned rows have the same witness, even after later peers join.
fn regroup_ordered(
    ids: &[u32],
    states: &[LrState],
    class: &[u32],
    valid: &[Bits],
    lexicon: &Lexicon,
    (reduce, step): (Option<&[u32]>, RefinementStep),
    budget: &Budget,
) -> Result<Vec<Vec<u32>>, CompileError> {
    super::storage::<ClassRow>(budget, ids.len())?;
    super::storage::<usize>(budget, ids.len())?;
    super::storage::<u32>(budget, ids.len())?;
    super::storage::<(usize, usize)>(budget, ids.len())?;
    super::storage::<(&ClassRow, Option<usize>)>(budget, ids.len().saturating_mul(2))?;
    let mut cells = CellInterner::default();
    let mut rows = Vec::with_capacity(ids.len());
    for &id in ids {
        rows.push(flat_row(
            &states[id as usize],
            id,
            class,
            reduce,
            &mut cells,
            budget,
        )?);
    }
    let mut accepted = vec![0];
    let mut members = vec![ids[0]];
    let mut rejected = Vec::new();
    let mut witnesses = HashMap::from([(&rows[0], None)]);
    for (index, (&id, row)) in ids.iter().zip(&rows).enumerate().skip(1) {
        budget.work(
            "lr",
            1 + row.actions.len() + row.gotos.len() + row.repetition_shifts.len(),
        )?;
        let witness = if row.pinned {
            Some(0)
        } else if let Some(&witness) = witnesses.get(row) {
            witness
        } else {
            let candidate = row.candidate(&valid[id as usize], &cells);
            let mut witness = None;
            for &peer in &accepted {
                if !fits_peer(
                    &candidate,
                    &rows[peer],
                    &valid[ids[peer] as usize],
                    lexicon,
                    step,
                    budget,
                )? {
                    witness = Some(peer);
                    break;
                }
            }
            witnesses.insert(row, witness);
            if witness.is_none() {
                accepted.push(index);
            }
            witness
        };
        if let Some(peer) = witness {
            rejected.push((peer, index));
        } else {
            members.push(id);
        }
    }
    let mut parts = vec![members];
    if !rejected.is_empty() {
        super::sort_work(budget, rejected.len())?;
        super::storage::<u32>(budget, rejected.len())?;
        rejected.sort_unstable();
        parts.push(rejected.into_iter().map(|(_, index)| ids[index]).collect());
    }
    Ok(parts)
}

/// A public END import is an observation, not a new executing action. Mixed
/// kernels with disjoint reduce followers cannot borrow a host terminator.
/// A repetition-prefix reduction is the helper choosing its own continuation,
/// not a follower both callers contributed before the union, so it does not
/// authorize the import. An opaque external continuation still shares its
/// folded successor: the child has no spelling. A completed reduction — a row
/// that is only the completion reduce and extra shifts, with no suppressed
/// repetition continuation on either side — and a repeated continuation that
/// already shares a non-prefix follower, can share their return.
fn public_end(
    group: &Group,
    row: &Candidate<'_>,
    twin: bool,
    budget: &Budget,
) -> Result<Option<bool>, CompileError> {
    let left = group.actions.get(&Sym::END).map(Vec::as_slice);
    let right = row
        .actions
        .first()
        .filter(|(s, _)| *s == Sym::END)
        .map(|&(_, a)| row.cells.resolve(a));
    if left.is_some() == right.is_some() {
        return Ok(Some(twin));
    }
    let terminal = left.or(right);
    let width = group.actions.len() + row.actions.len();
    budget.work(
        "lr",
        width.saturating_mul(4 + group.actions.len().checked_ilog2().unwrap_or(0) as usize),
    )?;
    let common = |s: &Sym, a: &[LrAction]| group.actions.get(s).map(Vec::as_slice) == Some(a);
    budget.work(
        "lr",
        row.actions
            .len()
            .saturating_mul(1 + row.repetition_shifts.len() + group.repetition_shifts.len())
            + row.repetition_shifts.len(),
    )?;
    let prefix = |sym: &Sym| {
        row.repetition_shifts.iter().any(|(s, _)| s == sym)
            || group.repetition_shifts.iter().any(|(s, _)| s == sym)
    };
    // Opaque: every suppressed continuation is external, so the child has no
    // spelling and the folded successor stays shared.
    let opaque = !row.repetition_shifts.is_empty()
        && row
            .repetition_shifts
            .iter()
            .all(|(sym, _)| sym.kind == SymKind::External);
    let shifted = !row.repetition_shifts.is_empty()
        || row.actions.iter().any(|&(_, cell)| {
            row.cells
                .resolve(cell)
                .iter()
                .any(|step| matches!(step, LrAction::Shift { extra: false, .. }))
        });
    if twin
        && !opaque
        && !row.gotos.is_empty()
        && let Some(end @ [LrAction::Reduce { .. }]) = terminal
        && group.actions.values().any(|a| a.as_slice() == end)
        && row
            .actions
            .iter()
            .any(|&(_, a)| row.cells.resolve(a) == end)
        && !row.actions.iter().any(|&(s, a)| {
            let cell = row.cells.resolve(a);
            cell == end && common(&s, cell) && !prefix(&s)
        })
        && shifted
    {
        return Ok(None);
    }
    if twin {
        return Ok(Some(true));
    }
    let Some([LrAction::Reduce { .. }]) = terminal else {
        return Ok(Some(false));
    };
    let completion = |a: &[LrAction]| {
        matches!(a, [LrAction::Reduce { .. } | LrAction::Shift { extra: true, .. }])
    };
    // A state that still holds a suppressed repetition continuation is not a
    // completed reduction. The resolver chose the helper's own reduce on every
    // lookahead, so the row looks like a completion, but the shift it suppressed
    // can still take another item: the return is not unambiguous, and importing
    // END there merges two contexts that only share a production. An opaque
    // continuation (an external, which has no spelling) leaves the folded
    // successor shared.
    budget.work(
        "lr",
        row.repetition_shifts.len() + group.repetition_shifts.len(),
    )?;
    let settled =
        |shifts: &[(Sym, u32)]| shifts.iter().all(|(sym, _)| sym.kind == SymKind::External);
    let complete = row.gotos.is_empty()
        && group.gotos.is_empty()
        && settled(row.repetition_shifts)
        && settled(&group.repetition_shifts)
        && row
            .actions
            .iter()
            .all(|&(_, a)| completion(row.cells.resolve(a)))
        && group.actions.values().all(|a| completion(a.as_slice()));
    let repeated = !row.repetition_shifts.is_empty()
        && row.actions.iter().any(|&(s, a)| {
            let cell = row.cells.resolve(a);
            s.kind == SymKind::Terminal
                && matches!(cell, [LrAction::Reduce { .. }])
                && common(&s, cell)
                && (opaque || !prefix(&s))
        });
    Ok(Some(complete || repeated))
}

fn find_group_slot(
    groups: &[Group],
    row: &Candidate<'_>,
    twin: Option<u32>,
    context: &EndContext<'_>,
    lexicon: &Lexicon,
    budget: &Budget,
) -> Result<Option<usize>, CompileError> {
    for (k, group) in groups.iter().enumerate() {
        budget.work("lr", group.twins.len())?;
        let import_end = if let Some(t) = twin {
            let Some(allow) = public_end(group, row, group.twins.contains(&t), budget)? else {
                continue;
            };
            allow
        } else {
            matches!(context, EndContext::Followers(_))
        };
        if fits(group, row, lexicon, import_end, budget)? {
            return Ok(Some(k));
        }
    }
    Ok(None)
}

/// Greedy grouping of one class's members against their current successors.
fn regroup(
    ids: &[u32],
    states: &[LrState],
    class: &[u32],
    valid: &[Bits],
    lexicon: &Lexicon,
    context: EndContext<'_>,
    budget: &Budget,
) -> Result<Vec<Vec<u32>>, CompileError> {
    let reduce = match context {
        EndContext::Execution(reduce) | EndContext::Followers(reduce) => reduce,
        EndContext::Public(_, reduce) => Some(reduce),
    };

    let mut groups: Vec<Group> = Vec::new();
    let mut shared_followers = Vec::new();
    let mut cells = CellInterner::default();
    // Reassignment needs an anchor, its redundant member, and a destination.
    let share_public_followers =
        ids.len() >= 3 && matches!(context, EndContext::Followers(Some(_)));
    for &id in ids {
        let state = &states[id as usize];
        let ClassRow {
            actions,
            gotos,
            repetition_shifts,
            pinned,
        } = flat_row(state, id, class, reduce, &mut cells, budget)?;
        let valid = &valid[id as usize];
        let twin = match context {
            EndContext::Public(roots, _) => Some(roots[id as usize]),
            _ => None,
        };
        let slot = if pinned {
            None
        } else {
            let row = Candidate {
                actions: &actions,
                gotos: &gotos,
                repetition_shifts: &repetition_shifts,
                valid,
                cells: &cells,
            };
            find_group_slot(&groups, &row, twin, &context, lexicon, budget)?
        };

        match slot {
            Some(k) => {
                let group = &mut groups[k];
                if share_public_followers
                    && let Some((symbol, production)) =
                        redundant_follower(state, &actions, &cells, group, budget)?
                {
                    super::grow(&mut shared_followers, budget)?;
                    shared_followers.push(SharedFollower {
                        state: id,
                        group: k,
                        symbol,
                        production,
                    });
                }
                group.members.push(id);
                if let Some(t) = twin.filter(|t| !group.twins.contains(t)) {
                    group.twins.push(t);
                }
                for (sym, cell_id) in actions {
                    group
                        .actions
                        .entry(sym)
                        .or_insert_with(|| cells.resolve(cell_id).to_vec());
                }
                for (sym, target) in gotos {
                    group.gotos.entry(sym).or_insert(target);
                }
                group.valid.union(valid, budget)?;
            }
            None => groups.push(Group {
                members: vec![id],
                twins: twin.into_iter().collect(),
                pinned,
                repetition_shifts,
                actions: actions
                    .into_iter()
                    .map(|(sym, cell_id)| (sym, cells.resolve(cell_id).to_vec()))
                    .collect(),
                gotos: gotos.into_iter().collect(),
                valid: valid.copy(budget)?,
            }),
        }
    }

    if groups.len() > 1 {
        for follower in shared_followers {
            let row = flat_row(
                &states[follower.state as usize],
                follower.state,
                class,
                reduce,
                &mut cells,
                budget,
            )?;
            let row = row.candidate(&valid[follower.state as usize], &cells);
            share_redundant_follower(&mut groups, &row, follower, lexicon, budget)?;
        }
    }
    Ok(groups.into_iter().map(|group| group.members).collect())
}

fn minimize_states(
    states: &[LrState],
    budget: &Budget,
) -> Result<(Vec<LrState>, Vec<u32>), CompileError> {
    super::storage::<u32>(budget, states.len())?;
    let mut shapes = Vec::with_capacity(states.len());
    for state in states {
        budget.work("lr", 1 + state.actions.len() + state.gotos.len())?;
        shapes.push((
            state
                .actions
                .iter()
                .map(|(sym, cell)| (*sym, mapped(cell, |_| 0)))
                .collect::<Vec<_>>(),
            state.gotos.iter().map(|g| g.0).collect::<Vec<_>>(),
            state.reserved.clone(),
            state.suppressed_reductions.as_slice(),
            state.suppressed_shifts.as_slice(),
        ));
    }
    let class = refine(states, shapes, None, budget, |ids, class, _| {
        let mut groups = Groups::new();
        for &id in ids {
            groups.push(row(&states[id as usize], class, budget)?, id);
        }
        Ok(groups.into_members())
    })?;
    emit_states(states, class, budget)
}

/// Exact minimization; also each emitted state's input-state class.
pub(super) fn minimize(
    automaton: Automaton,
    budget: &Budget,
) -> Result<(Automaton, Vec<u32>), CompileError> {
    let Automaton {
        states,
        productions,
        raw_end_provenance,
        ..
    } = automaton;
    let (states, class) = minimize_states(&states, budget)?;
    let raw_end_provenance =
        remap_provenance(&raw_end_provenance, &class, states.len(), budget)?;
    let decision_base = u32::try_from(states.len())
        .map_err(|_| CompileError::new("lr", "state id space exhausted"))?;
    Ok((
        Automaton {
            states,
            productions,
            decision_base,
            raw_end_provenance,
            ..Automaton::default()
        },
        class,
    ))
}

type Row = (Vec<(Sym, Vec<LrAction>)>, Vec<(Sym, u32)>, Vec<(Sym, u32)>);

fn mapped(cell: &[LrAction], class: impl Fn(u32) -> u32) -> Vec<LrAction> {
    cell.iter()
        .map(|a| match *a {
            LrAction::Shift { state, extra } => LrAction::Shift {
                state: class(state),
                extra,
            },
            other => other,
        })
        .collect()
}

fn row(state: &LrState, class: &[u32], budget: &Budget) -> Result<Row, CompileError> {
    budget.work(
        "lr",
        1 + state.actions.len() + state.gotos.len() + state.repetition_shifts.len(),
    )?;
    super::storage::<(Sym, u32)>(budget, state.repetition_shifts.len())?;
    Ok((
        state
            .actions
            .iter()
            .map(|(sym, cell)| (*sym, mapped(cell, |s| class[s as usize])))
            .collect(),
        state
            .gotos
            .iter()
            .map(|&(sym, target)| (sym, class[target as usize]))
            .collect(),
        state
            .repetition_shifts
            .iter()
            .map(|&(sym, target)| (sym, class[target as usize]))
            .collect(),
    ))
}

/// Partition refinement from the classes of equal `keys`: `split` divides one
/// class's members (ascending) into parts under the current classes, and the
/// first part keeps the class id. Rounds keep the simultaneous semantics (each
/// round reads the previous round's classes) but revisit only dirty classes: a
/// class with unchanged membership and target classes has the same rows and
/// cannot split again. Retain predecessor order even when stable targets
/// supply the first visit, so pruning work preserves class numbering.
fn refine<K: std::hash::Hash + Eq>(
    states: &[LrState],
    keys: Vec<K>,
    order: Option<CohortOrder<'_>>,
    budget: &Budget,
    mut split: impl FnMut(&[u32], &[u32], RefinementStep) -> Result<Vec<Vec<u32>>, CompileError>,
) -> Result<Vec<u32>, CompileError> {
    let count = states.len();
    super::storage::<u32>(budget, count)?;
    let mut class = vec![0_u32; count];
    let classes = number(keys, &mut class);
    if let Some(order) = &order {
        let ranks = project_order(order.discovery.iter().copied(), &class, classes, budget)?;
        renumber_classes(&mut class, &ranks, budget)?;
    }
    let mut predecessors: Vec<Vec<u32>> = vec![Vec::new(); count];
    let mut members: Vec<Vec<u32>> = vec![Vec::new(); classes];
    for (id, state) in states.iter().enumerate() {
        let state_id = u32::try_from(id).unwrap_or(u32::MAX);
        budget.work("lr", 1 + state.actions.len() + state.gotos.len())?;
        members[class[id] as usize].push(state_id);
        let shifts = state
            .actions
            .iter()
            .flat_map(|(_, cell)| cell)
            .filter_map(|a| match *a {
                LrAction::Shift { state, .. } => Some(state),
                _ => None,
            });
        for target in shifts.chain(
            state
                .gotos
                .iter()
                .chain(&state.repetition_shifts)
                .map(|g| g.1),
        ) {
            let users = &mut predecessors[target as usize];
            if target as usize != id && users.last() != Some(&state_id) {
                super::grow(users, budget)?;
                users.push(state_id);
            }
        }
    }
    if let Some(order) = order {
        for members in &mut members {
            super::sort_work(budget, members.len())?;
            members.sort_unstable_by_key(|&id| (order.discovery[id as usize], id));
        }
        return refine_in_public_order(class, members, &predecessors, order.parents, budget, split);
    }
    let mut marked = vec![false; classes];
    super::storage::<bool>(budget, classes)?;
    let mut changed = vec![true; classes];
    let mut dirty: Vec<u32> = (0..u32::try_from(classes).unwrap_or(u32::MAX)).collect();
    while !dirty.is_empty() {
        budget.check("lr")?;
        let mut splits: Vec<(u32, Vec<Vec<u32>>)> = Vec::new();
        for &c in &dirty {
            marked[c as usize] = false;
            let ids = &members[c as usize];
            if !std::mem::take(&mut changed[c as usize]) || ids.len() < 2 {
                continue;
            }
            let parts = split(ids, &class, RefinementStep::Snapshot)?;
            if parts.len() > 1 {
                splits.push((c, parts));
            }
        }
        dirty.clear();
        let first_new = members.len();
        let mut moved: Vec<u32> = Vec::new();
        for (c, parts) in splits {
            let mut parts = parts.into_iter();
            let first = parts.next().unwrap_or_default();
            // Keep the leader's position in the next round's traversal.
            // Only incoming edges to reclassified states invalidate its row.
            moved.extend_from_slice(&first);
            for part in parts {
                let id = u32::try_from(members.len()).unwrap_or(u32::MAX);
                for &state in &part {
                    class[state as usize] = id;
                }
                moved.extend_from_slice(&part);
                members.push(part);
                marked.push(false);
                super::grow(&mut changed, budget)?;
                changed.push(true);
            }
            members[c as usize] = first;
        }
        for &state in &moved {
            budget.work("lr", 1 + predecessors[state as usize].len())?;
            let reclassified = class[state as usize] as usize >= first_new;
            for &p in &predecessors[state as usize] {
                let pc = class[p as usize] as usize;
                changed[pc] |= reclassified;
                if !marked[pc] {
                    marked[pc] = true;
                    dirty.push(u32::try_from(pc).unwrap_or(u32::MAX));
                }
            }
        }
    }
    Ok(class)
}

struct CohortOrder<'a> {
    discovery: &'a [usize],
    parents: &'a mut Vec<u32>,
}

#[derive(Clone, Copy)]
enum RefinementStep {
    Snapshot,
    TerminalSweep,
    FullSweep,
}

/// Apply one split at a time in cohort order. Later cohorts see changes to
/// their successors immediately, and each residual is visited in its new slot.
fn refine_in_public_order(
    mut class: Vec<u32>,
    mut members: Vec<Vec<u32>>,
    predecessors: &[Vec<u32>],
    parents: &mut Vec<u32>,
    budget: &Budget,
    mut split: impl FnMut(&[u32], &[u32], RefinementStep) -> Result<Vec<Vec<u32>>, CompileError>,
) -> Result<Vec<u32>, CompileError> {
    let mut step = RefinementStep::FullSweep;
    if parents.is_empty() {
        super::storage::<u32>(budget, members.len())?;
        parents.resize(members.len(), u32::MAX);
        step = RefinementStep::TerminalSweep;
    }
    debug_assert_eq!(parents.len(), members.len());
    super::storage::<bool>(budget, members.len())?;
    let mut pending = vec![true; members.len()];
    let mut first = 0;
    loop {
        let mut revisit = usize::MAX;
        let mut slot = first;
        while slot < members.len() {
            budget.work("lr", 1)?;
            if std::mem::take(&mut pending[slot]) && members[slot].len() > 1 {
                let mut parts = split(&members[slot], &class, step)?;
                if let Some((rejected, kept)) =
                    (parts.len() > 1).then(|| Some((parts.pop()?, parts.pop()?))).flatten()
                {
                    let new = members.len();
                    let new_id = u32::try_from(new).unwrap_or(u32::MAX);
                    budget.work("lr", rejected.len())?;
                    for &id in &rejected {
                        class[id as usize] = new_id;
                    }
                    for &id in &rejected {
                        let users = &predecessors[id as usize];
                        budget.work("lr", users.len())?;
                        for &user in users {
                            let dependent = class[user as usize] as usize;
                            if dependent != new {
                                pending[dependent] = true;
                                if dependent <= slot {
                                    revisit = revisit.min(dependent);
                                }
                            }
                        }
                    }
                    members[slot] = kept;
                    super::grow(&mut members, budget)?;
                    super::grow(&mut pending, budget)?;
                    super::grow(parents, budget)?;
                    members.push(rejected);
                    pending.push(true);
                    parents.push(u32::try_from(slot).unwrap_or(u32::MAX));
                }
            }
            slot += 1;
        }
        if matches!(step, RefinementStep::TerminalSweep) {
            budget.work("lr", pending.len())?;
            pending.fill(true);
            step = RefinementStep::FullSweep;
            first = 0;
        } else if revisit == usize::MAX {
            return Ok(class);
        } else {
            first = revisit;
        }
    }
}

fn project_order(
    order: impl IntoIterator<Item = usize>,
    class: &[u32],
    count: usize,
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    super::storage::<usize>(budget, count)?;
    budget.work("lr", count + class.len())?;
    let mut ranks = vec![usize::MAX; count];
    for (rank, &id) in order.into_iter().zip(class) {
        let slot = &mut ranks[id as usize];
        *slot = (*slot).min(rank);
    }
    Ok(ranks)
}

fn renumber_classes(
    class: &mut [u32],
    first: &[usize],
    budget: &Budget,
) -> Result<(), CompileError> {
    let classes = first.len();
    super::storage::<usize>(budget, classes)?;
    super::storage::<u32>(budget, classes)?;
    super::sort_work(budget, classes)?;
    let mut seeds: Vec<_> = (0..classes).collect();
    seeds.sort_unstable_by_key(|&id| (first[id], id));
    let mut ranks = vec![0; classes];
    for (rank, seed) in seeds.into_iter().enumerate() {
        ranks[seed] = u32::try_from(rank).unwrap_or(u32::MAX);
    }
    budget.work("lr", class.len())?;
    for id in class {
        *id = ranks[*id as usize];
    }
    Ok(())
}

/// Renumber `class` by smallest member and emit each class's union row (for
/// `minimize` the members' rows are equal, so the union is any member's row).
fn emit_states(
    states: &[LrState],
    mut class: Vec<u32>,
    budget: &Budget,
) -> Result<(Vec<LrState>, Vec<u32>), CompileError> {
    let keys: Vec<u32> = class.clone();
    let classes = number(keys, &mut class);
    let states = emit_rows(states, &class, classes, budget)?;
    Ok((states, class))
}

fn emit_rows(
    states: &[LrState],
    class: &[u32],
    classes: usize,
    budget: &Budget,
) -> Result<Vec<LrState>, CompileError> {
    super::storage::<LrState>(budget, classes)?;
    let mut merged: Vec<Option<MergedRow>> = vec![None; classes];
    for (id, state) in states.iter().enumerate() {
        budget.work("lr", 1 + state.actions.len() + state.gotos.len())?;
        let slot = merged[class[id] as usize].get_or_insert_with(|| {
            (
                BTreeMap::new(),
                BTreeMap::new(),
                BTreeMap::new(),
                state.reserved.clone(),
                BTreeSet::new(),
                BTreeSet::new(),
            )
        });
        for &entry in &state.suppressed_reductions {
            budget.work("lr", 1 + slot.4.len().checked_ilog2().unwrap_or(0) as usize)?;
            super::storage::<(Sym, u32)>(budget, 1)?;
            slot.4.insert(entry);
        }
        for &sym in &state.suppressed_shifts {
            budget.work("lr", 1 + slot.5.len().checked_ilog2().unwrap_or(0) as usize)?;
            super::storage::<Sym>(budget, 1)?;
            slot.5.insert(sym);
        }
        for (sym, cell) in &state.actions {
            slot.0
                .entry(*sym)
                .or_insert_with(|| mapped(cell, |s| class[s as usize]));
        }
        for &(sym, target) in &state.repetition_shifts {
            budget.work("lr", 1)?;
            super::storage::<(Sym, u32)>(budget, 1)?;
            slot.2.entry(sym).or_insert(class[target as usize]);
        }
        for &(sym, target) in &state.gotos {
            slot.1.entry(sym).or_insert(class[target as usize]);
        }
    }
    let states: Vec<LrState> = merged
        .into_iter()
        .flatten()
        .map(
            |(actions, gotos, repetition_shifts, reserved, suppressed, suppressed_shifts)| {
                LrState {
                    suppressed_reductions: suppressed.into_iter().collect(),
                    suppressed_shifts: suppressed_shifts.into_iter().collect(),
                    actions: actions.into_iter().collect(),
                    gotos: gotos.into_iter().collect(),
                    reserved,
                    repetition_shifts: repetition_shifts.into_iter().collect(),
                }
            },
        )
        .collect();
    Ok(states)
}

fn remap_provenance(
    provenance: &[super::RawEndProvenance],
    class: &[u32],
    classes: usize,
    budget: &Budget,
) -> Result<Vec<super::RawEndProvenance>, CompileError> {
    if provenance.is_empty() {
        return Ok(Vec::new());
    }
    super::storage::<super::RawEndProvenance>(budget, classes)?;
    let mut out = vec![super::RawEndProvenance::default(); classes];
    for (old, src) in provenance.iter().enumerate() {
        let Some(&mapped) = class.get(old) else {
            continue;
        };
        let dst = &mut out[mapped as usize];
        budget.work("lr", 1 + src.enclosing_nonterminals.len())?;
        dst.has_native_end_reduce |= src.has_native_end_reduce;
        dst.has_unshifted_mandatory_delim |= src.has_unshifted_mandatory_delim;
        let mut added = false;
        for &var in &src.enclosing_nonterminals {
            if !dst.enclosing_nonterminals.contains(&var) {
                super::grow(&mut dst.enclosing_nonterminals, budget)?;
                dst.enclosing_nonterminals.push(var);
                added = true;
            }
        }
        if added && dst.enclosing_nonterminals.len() > 1 {
            super::sort_work(budget, dst.enclosing_nonterminals.len())?;
            dst.enclosing_nonterminals.sort_unstable();
        }
    }
    Ok(out)
}

fn emit(
    states: &[LrState],
    raw_provenance: &[super::RawEndProvenance],
    class: Vec<u32>,
    productions: Vec<ProdRef>,
    budget: &Budget,
) -> Result<Automaton, CompileError> {
    let (states, class) = emit_states(states, class, budget)?;
    let raw_end_provenance = remap_provenance(raw_provenance, &class, states.len(), budget)?;
    let decision_base = u32::try_from(states.len())
        .map_err(|_| CompileError::new("lr", "state id space exhausted"))?;
    Ok(Automaton {
        states,
        productions,
        decision_base,
        raw_end_provenance,
        ..Automaton::default()
    })
}
