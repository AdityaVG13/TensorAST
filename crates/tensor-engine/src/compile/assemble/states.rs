//! Grammar-state observations are frozen before execution-state minimization.
mod layout;
pub(super) use layout::compute_layout_recovery_fallback;

use crate::compile::{CompileError, control::Budget, partition::Groups};
use crate::language::{ProductionInfo, SymbolId};
use crate::lr::{LrAction, LrState, ProdRef, PublicObservation};
use crate::parse::deferred::DeferredTables;
use crate::states::{PublicState, PublicStates, Transition};
use crate::table::{Action, ParseTable};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Cell {
    Shift(u32, bool),
    Reduce(u32),
    Accept,
}
// Complete rows: reduce-only rows with different lookahead sets stay apart,
// as reference public states do.
#[derive(PartialEq, Eq, Hash)]
struct Key(Vec<(SymbolId, Vec<Cell>)>, Vec<(SymbolId, u32)>);
pub(super) struct Rules<'a> {
    pub productions: &'a [ProductionInfo],
    pub grammar: &'a crate::grammar::PreparedGrammar,
    pub refs: &'a [ProdRef],
    pub units: &'a [bool],
    pub observations: &'a [LrState],
    pub public_observation: &'a PublicObservation,
    pub lexical_reuse_rivals: &'a [Vec<usize>],
    pub vocab: &'a crate::vocab::Vocab,
}
#[derive(Default)]
struct SourceState {
    suppressed: Vec<(SymbolId, u32)>,
    suppressed_shifts: Vec<SymbolId>,
    repetitions: Vec<SymbolId>,
    actions: Vec<(SymbolId, Vec<Action>)>,
    gotos: Vec<(SymbolId, u32)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Unit {
    lhs: SymbolId,
    rhs: SymbolId,
}
// A row whose every reduction is a transparent unit: the units it may perform,
// one per lookahead. LR state merging may join units of different helpers.
fn unit(row: &SourceState, state: u32, rules: &Rules<'_>) -> Option<Vec<Unit>> {
    if !row.gotos.is_empty() {
        return None;
    }
    let mut found = Vec::new();
    for (_, cell) in &row.actions {
        for action in cell {
            match *action {
                Action::Shift {
                    state: target,
                    extra: true,
                } if target == state => {}
                Action::Reduce {
                    production,
                    child_count: 1,
                } if rules.units.get(production as usize).copied() == Some(true) => {
                    let info = rules.productions.get(production as usize)?;
                    let [rhs] = &*info.rhs else {
                        return None;
                    };
                    let next = Unit {
                        lhs: info.lhs,
                        rhs: *rhs,
                    };
                    if !found.contains(&next) {
                        found.push(next);
                    }
                }
                _ => return None,
            }
        }
    }
    (!found.is_empty()).then_some(found)
}
// A transparent unit is bypassed through this caller's goto, never a global target.
// The execution grammar still builds its complete rope and field/alias metadata.
// The caller must expect exactly one of the row's units for `symbol`.
fn redirect(
    caller: &[(SymbolId, u32)],
    units: &[Option<Vec<Unit>>],
    symbol: SymbolId,
    target: u32,
    budget: &Budget,
) -> Result<u32, CompileError> {
    let (mut symbol, mut next) = (symbol, target);
    for _ in 0..=units.len() {
        let Some(row) = &units[next as usize] else {
            return Ok(next);
        };
        budget.work(
            "assemble",
            row.len() * (1 + usize::BITS as usize - caller.len().leading_zeros() as usize),
        )?;
        let mut expected = row.iter().filter_map(|&Unit { lhs, rhs }| {
            if rhs != symbol {
                return None;
            }
            let index = caller.binary_search_by_key(&lhs, |e| e.0).ok()?;
            Some((lhs, caller[index].1))
        });
        let (Some((lhs, after)), None) = (expected.next(), expected.next()) else {
            return Ok(next);
        };
        symbol = lhs;
        next = after;
    }
    Ok(target)
}
fn elide_units(
    source: &mut [SourceState],
    rules: &Rules<'_>,
    start: u32,
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    budget.alloc(
        "assemble",
        source.len(),
        size_of::<Option<Vec<Unit>>>()
            + size_of::<Vec<(SymbolId, u32)>>()
            + size_of::<bool>()
            + size_of::<usize>(),
    )?;
    let units = source
        .iter()
        .enumerate()
        .map(|(i, row)| {
            budget.work(
                "assemble",
                row.actions.len()
                    + row
                        .actions
                        .iter()
                        .map(|(_, cell)| cell.len())
                        .sum::<usize>(),
            )?;
            Ok(unit(row, state_id(i)?, rules))
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let mut gotos = Vec::with_capacity(source.len());
    for row in source.iter() {
        budget.alloc("assemble", row.gotos.len(), size_of::<(SymbolId, u32)>())?;
        gotos.push(row.gotos.clone());
    }
    for (i, row) in source.iter_mut().enumerate() {
        for (symbol, cell) in &mut row.actions {
            for action in cell {
                budget.work("assemble", 1)?;
                if let Action::Shift { state, extra } = action
                    && (!*extra || *state as usize != i)
                {
                    *state = redirect(&gotos[i], &units, *symbol, *state, budget)?;
                }
            }
        }
        for (symbol, target) in &mut row.gotos {
            *target = redirect(&gotos[i], &units, *symbol, *target, budget)?;
        }
    }
    let mut live = vec![false; source.len()];
    let mut pending = Vec::with_capacity(source.len());
    live[start as usize] = true;
    pending.push(start);
    while let Some(state) = pending.pop() {
        let row = &source[state as usize];
        let shifts = row
            .actions
            .iter()
            .flat_map(|(_, cell)| cell)
            .filter_map(|a| {
                if let Action::Shift { state, .. } = *a {
                    Some(state)
                } else {
                    None
                }
            });
        for target in shifts.chain(row.gotos.iter().map(|e| e.1)) {
            budget.work("assemble", 1)?;
            if !std::mem::replace(&mut live[target as usize], true) {
                pending.push(target);
            }
        }
    }
    Ok(live)
}
/// A nonterminal extra enters its standalone root domain without consuming
/// input (`lr` extras protocol); callers observe no such entry state. The
/// extra's first token goes straight to the entry's own shift target, and the
/// host's state after the finished root is the host itself: per host row, the
/// extra roots that become self gotos once unit elision has run, and every
/// bypassed entry token with its shift target (the error state admits them).
type ExtraEntries = (Vec<Vec<SymbolId>>, Vec<(SymbolId, u32)>);
fn bypass_extra_entries(
    source: &mut [SourceState],
    budget: &Budget,
) -> Result<ExtraEntries, CompileError> {
    budget.alloc("assemble", source.len(), size_of::<Vec<SymbolId>>())?;
    let mut roots = vec![Vec::new(); source.len()];
    let mut entries = Vec::new();
    for i in 0..source.len() {
        for k in 0..source[i].actions.len() {
            let symbol = source[i].actions[k].0;
            for a in 0..source[i].actions[k].1.len() {
                budget.work("assemble", 1)?;
                let Action::Shift {
                    state: entry,
                    extra: true,
                } = source[i].actions[k].1[a]
                else {
                    continue;
                };
                if entry as usize == i {
                    continue;
                }
                let row = &source[entry as usize];
                let Ok(at) = row.actions.binary_search_by_key(&symbol, |e| e.0) else {
                    continue;
                };
                budget.work("assemble", row.actions[at].1.len() + row.gotos.len())?;
                let mut shifts = row.actions[at].1.iter().filter_map(|action| match *action {
                    Action::Shift {
                        state,
                        extra: false,
                    } => Some(state),
                    _ => None,
                });
                let (Some(target), None) = (shifts.next(), shifts.next()) else {
                    continue;
                };
                let accepts = |state: u32| {
                    source[state as usize]
                        .actions
                        .iter()
                        .any(|(_, cell)| cell.contains(&Action::Accept))
                };
                let Some(&(root, _)) = row.gotos.iter().find(|&&(_, after)| accepts(after)) else {
                    continue;
                };
                source[i].actions[k].1[a] = Action::Shift {
                    state: target,
                    extra: false,
                };
                if !roots[i].contains(&root) {
                    budget.alloc("assemble", 1, size_of::<SymbolId>())?;
                    roots[i].push(root);
                }
                budget.work("assemble", entries.len())?;
                if !entries.contains(&(symbol, target)) {
                    budget.alloc("assemble", 1, size_of::<(SymbolId, u32)>())?;
                    entries.push((symbol, target));
                }
            }
        }
    }
    Ok((roots, entries))
}
/// Execution seeds standalone extras with every host lookahead so they can
/// return without consuming it. Their public end state observes only END.
/// If the same symbol appears in a grammar RHS it also has an ordinary
/// caller: do not narrow a row shared with that caller.
fn close_extra_roots(
    source: &mut [SourceState],
    roots: &[Vec<SymbolId>],
    rules: &Rules<'_>,
    budget: &Budget,
) -> Result<(), CompileError> {
    let n = rules.vocab.symbols.len();
    budget.alloc("assemble", n, size_of::<bool>())?;
    budget.work("assemble", n + roots.len())?;
    let mut standalone = vec![false; n];
    let mut found = false;
    for row in roots {
        budget.work("assemble", row.len())?;
        for &root in row {
            standalone[usize::from(root)] = true;
            found = true;
        }
    }
    if !found {
        return Ok(());
    }
    for production in rules.productions {
        budget.work("assemble", 1 + production.rhs.len())?;
        for &symbol in &*production.rhs {
            standalone[usize::from(symbol)] = false;
        }
    }
    for row in source {
        budget.work("assemble", 1 + row.actions.len())?;
        if row.gotos.is_empty() && row.actions.first().is_some_and(|(s,_)| *s == crate::language::END) && row.actions.iter().all(|(_,cell)| matches!(cell.as_slice(), [Action::Reduce {production,..}] if standalone[usize::from(rules.productions[*production as usize].lhs)])) { row.actions.truncate(1); }
    }
    Ok(())
}

/// Lower caller-local public observation states (`Automaton::public_observation`)
/// directly to public symbol ids, independently of the execution table.
#[allow(clippy::too_many_lines)]
fn lower_observation(
    states: &[LrState],
    rules: &Rules<'_>,
    reduce: &[u32],
    budget: &Budget,
) -> Result<Vec<SourceState>, CompileError> {
    let n = states.len();
    budget.alloc("assemble", n, 128)?;
    let mut source = Vec::with_capacity(n);
    let check = |target: u32| -> Result<u32, CompileError> {
        if (target as usize) < n {
            Ok(target)
        } else {
            Err(CompileError::new(
                "assemble",
                "public observation transition out of range",
            ))
        }
    };
    for observed in states {
        budget.work(
            "assemble",
            1 + observed.actions.len()
                + observed.gotos.len()
                + observed.repetition_shifts.len()
                + observed.suppressed_reductions.len()
                + observed.suppressed_shifts.len(),
        )?;
        budget.alloc(
            "assemble",
            observed.actions.len() + observed.repetition_shifts.len(),
            size_of::<(SymbolId, Vec<Action>)>(),
        )?;
        budget.alloc(
            "assemble",
            observed.gotos.len(),
            size_of::<(SymbolId, u32)>(),
        )?;
        let mut actions: BTreeMap<SymbolId, Vec<Action>> = BTreeMap::new();
        for (symbol, cell) in &observed.actions {
            let symbol = rules
                .vocab
                .id(*symbol)
                .ok_or_else(|| CompileError::new("assemble", "absent public observation symbol"))?;
            budget.work("assemble", cell.len())?;
            budget.alloc("assemble", cell.len(), size_of::<Action>())?;
            let row = actions.entry(symbol).or_default();
            for action in cell {
                let action = match *action {
                    LrAction::Shift { state, extra } => Action::Shift {
                        state: check(state)?,
                        extra,
                    },
                    LrAction::Reduce { production } => {
                        let info = rules.productions.get(production as usize).ok_or_else(|| {
                            CompileError::new("assemble", "absent public reduce production")
                        })?;
                        let child_count = u16::try_from(info.children.len()).map_err(|_| {
                            CompileError::new("assemble", "production exceeds u16 child count")
                        })?;
                        Action::Reduce {
                            production,
                            child_count,
                        }
                    }
                    LrAction::Accept => Action::Accept,
                    LrAction::Deferred { .. } => {
                        return Err(CompileError::new(
                            "assemble",
                            "unexpected deferred action in public observation",
                        ));
                    }
                };
                if !row.contains(&action) {
                    row.push(action);
                }
            }
        }
        let mut repetitions = Vec::with_capacity(observed.repetition_shifts.len());
        budget.alloc("assemble", observed.repetition_shifts.len(), size_of::<SymbolId>())?;
        for &(symbol, state) in &observed.repetition_shifts {
            let symbol = rules
                .vocab
                .id(symbol)
                .ok_or_else(|| CompileError::new("assemble", "absent observed repetition symbol"))?;
            let action = Action::Shift {
                state: check(state)?,
                extra: false,
            };
            budget.alloc("assemble", 1, size_of::<Action>())?;
            let row = actions.entry(symbol).or_default();
            repetitions.push(symbol);
            if !row.contains(&action) {
                row.push(action);
            }
        }
        sort_symbols(&mut repetitions, budget)?;
        let mut gotos: BTreeMap<SymbolId, u32> = BTreeMap::new();
        for &(symbol, target) in &observed.gotos {
            let symbol = rules
                .vocab
                .id(symbol)
                .ok_or_else(|| CompileError::new("assemble", "absent public goto symbol"))?;
            let target = check(target)?;
            if gotos
                .insert(symbol, target)
                .is_some_and(|previous| previous != target)
            {
                return Err(CompileError::new(
                    "assemble",
                    "inconsistent public observation goto",
                ));
            }
        }
        let (suppressed, suppressed_shifts) =
            lower_suppressed(observed, rules, reduce, budget)?;
        source.push(SourceState {
            suppressed,
            suppressed_shifts,
            repetitions,
            actions: actions.into_iter().collect(),
            gotos: gotos.into_iter().collect(),
        });
    }
    Ok(source)
}

type Suppressed = (Vec<(SymbolId, u32)>, Vec<SymbolId>);

fn lower_suppressed(
    observed: &LrState,
    rules: &Rules<'_>,
    reduce: &[u32],
    budget: &Budget,
) -> Result<Suppressed, CompileError> {
    let count = observed.suppressed_reductions.len();
    budget.alloc("assemble", count, size_of::<(SymbolId, u32)>())?;
    budget.work("assemble", count)?;
    let mut suppressed = Vec::with_capacity(count);
    for &(symbol, production) in &observed.suppressed_reductions {
        let symbol = rules
            .vocab
            .id(symbol)
            .ok_or_else(|| CompileError::new("assemble", "absent reduction lookahead"))?;
        suppressed.push((symbol, reduce[production as usize]));
    }
    budget.work(
        "assemble",
        count.saturating_mul(1 + count.checked_ilog2().unwrap_or(0) as usize),
    )?;
    suppressed.sort_unstable();
    suppressed.dedup();
    let shift_count = observed.suppressed_shifts.len();
    budget.alloc("assemble", shift_count, size_of::<SymbolId>())?;
    let mut suppressed_shifts = Vec::with_capacity(shift_count);
    for &symbol in &observed.suppressed_shifts {
        let symbol = rules
            .vocab
            .id(symbol)
            .ok_or_else(|| CompileError::new("assemble", "absent suppressed shift lookahead"))?;
        suppressed_shifts.push(symbol);
    }
    budget.work(
        "assemble",
        shift_count.saturating_mul(1 + shift_count.checked_ilog2().unwrap_or(0) as usize),
    )?;
    suppressed_shifts.sort_unstable();
    suppressed_shifts.dedup();
    Ok((suppressed, suppressed_shifts))
}

/// Derive execution-table `origins` independently of public state numbering:
/// `table.start` receives `PublicState(1)`, unit-elided or decision-only
/// execution states receive `PublicState::INVALID` (preserving recognizer
/// unit-elision checks), and every other live execution state receives a valid
/// `PublicState` reached along the matching grammar path.
fn execution_origins(
    table: &ParseTable,
    deferred: &DeferredTables,
    rules: &Rules<'_>,
    source_count: usize,
    public_rows: &[Vec<Transition>],
    budget: &Budget,
) -> Result<Vec<PublicState>, CompileError> {
    let mut exec = Vec::with_capacity(source_count);
    budget.alloc("assemble", source_count, size_of::<SourceState>())?;
    for i in 0..source_count {
        exec.push(SourceState {
            suppressed: Vec::new(),
            suppressed_shifts: Vec::new(),
            repetitions: Vec::new(),
            actions: actions(table, deferred, i, budget)?,
            gotos: table.states[i].gotos.clone(),
        });
    }
    let _ = bypass_extra_entries(&mut exec, budget)?;
    let live = elide_units(&mut exec, rules, table.start, budget)?;
    let fallback = PublicState(1);
    budget.alloc("assemble", table.states.len(), size_of::<PublicState>())?;
    let mut origins = vec![PublicState::INVALID; table.states.len()];
    if public_rows.len() <= 1 {
        return Ok(origins);
    }
    let mut queue = VecDeque::new();
    if live[table.start as usize] {
        origins[table.start as usize] = fallback;
        queue.push_back((table.start, fallback));
    }
    while let Some((state, public_id)) = queue.pop_front() {
        let row = &exec[state as usize];
        let pub_row = &public_rows[usize::from(public_id.id())];
        let mut visit = |symbol: SymbolId, target: u32| -> Result<(), CompileError> {
            budget.work("assemble", 1)?;
            let idx = target as usize;
            if idx >= source_count || !live[idx] || origins[idx] != PublicState::INVALID {
                return Ok(());
            }
            let next = pub_row
                .binary_search_by_key(&symbol, |e| e.symbol)
                .ok()
                .map(|at| pub_row[at].next)
                .filter(|&id| id != PublicState::ERROR)
                .unwrap_or(fallback);
            origins[idx] = next;
            queue.push_back((target, next));
            Ok(())
        };
        for (symbol, cell) in &row.actions {
            for action in cell {
                if let Action::Shift {
                    state: target,
                    extra,
                } = *action
                    && (!extra || target != state)
                {
                    visit(*symbol, target)?;
                }
            }
        }
        for &(symbol, target) in &row.gotos {
            visit(symbol, target)?;
        }
    }
    budget.work("assemble", source_count)?;
    for (origin, is_live) in origins.iter_mut().zip(live) {
        if is_live && *origin == PublicState::INVALID {
            *origin = fallback;
        }
    }
    Ok(origins)
}
fn actions(
    table: &ParseTable,
    deferred: &DeferredTables,
    state: usize,
    budget: &Budget,
) -> Result<Vec<(SymbolId, Vec<Action>)>, CompileError> {
    table.states[state]
        .actions
        .iter()
        .map(|(symbol, cell)| {
            budget.alloc("assemble", cell.len(), std::mem::size_of::<Action>())?;
            let mut out = Vec::new();
            for action in cell {
                match action {
                    Action::Deferred { decision } => {
                        let plan = deferred.plans.get(*decision as usize).map_err(|_| {
                            CompileError::new("assemble", "absent public-state decision")
                        })?;
                        if plan
                            .actions
                            .iter()
                            .any(|a| matches!(a, Action::Deferred { .. }))
                        {
                            return Err(CompileError::new(
                                "assemble",
                                "nested public-state decision",
                            ));
                        }
                        budget.work("assemble", plan.actions.len())?;
                        budget.alloc(
                            "assemble",
                            plan.actions.len(),
                            std::mem::size_of::<Action>(),
                        )?;
                        out.extend_from_slice(&plan.actions);
                    }
                    action => out.push(*action),
                }
            }
            Ok((*symbol, out))
        })
        .collect()
}
fn key(
    row: &[(SymbolId, Vec<Action>)],
    gotos: &[(SymbolId, u32)],
    own: u32,
    class: &[u32],
    reduce: &[u32],
) -> Key {
    let target = |state: u32| {
        if state == own {
            u32::MAX
        } else {
            class[state as usize]
        }
    };
    let cells = row
        .iter()
        .map(|(symbol, actions)| {
            let cells = actions
                .iter()
                .map(|action| match *action {
                    Action::Shift { state, extra } => Cell::Shift(
                        if extra {
                            target(state)
                        } else {
                            class[state as usize]
                        },
                        extra,
                    ),
                    Action::Reduce { production, .. } => Cell::Reduce(reduce[production as usize]),
                    Action::Accept => Cell::Accept,
                    Action::Deferred { .. } => {
                        unreachable!("decisions are expanded before observation compaction")
                    }
                })
                .collect();
            (*symbol, cells)
        })
        .collect();
    Key(
        cells,
        gotos
            .iter()
            .map(|&(symbol, state)| (symbol, target(state)))
            .collect(),
    )
}
fn state_id(index: usize) -> Result<u32, CompileError> {
    u32::try_from(index)
        .map_err(|_| CompileError::new("assemble", "source state identity exceeds u32"))
}
fn classify(
    source: &[SourceState],
    live: &[bool],
    start: u32,
    reduce: &[u32],
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    let mut class = (0..source.len())
        .map(|i| if live[i] { state_id(i) } else { Ok(u32::MAX) })
        .collect::<Result<Vec<_>, _>>()?;
    loop {
        budget.alloc("assemble", source.len(), 64)?;
        let mut groups = Groups::new();
        for (i, row) in source.iter().enumerate().filter(|&(i, _)| live[i]) {
            budget.work("assemble", 1 + row.actions.len() + row.gotos.len())?;
            budget.alloc("assemble", row.actions.len(), 64)?;
            let id = state_id(i)?;
            groups.push(
                (
                    id == start,
                    row.suppressed.as_slice(),
                    row.suppressed_shifts.as_slice(),
                    key(&row.actions, &row.gotos, id, &class, reduce),
                ),
                id,
            );
        }
        let mut next = vec![u32::MAX; source.len()];
        for (id, members) in groups.into_members().into_iter().enumerate() {
            let id = state_id(id)?;
            for member in members {
                next[member as usize] = id;
            }
        }
        if next == class {
            return Ok(class);
        }
        class = next;
    }
}
#[allow(clippy::too_many_lines)]
pub(super) fn freeze(
    table: &ParseTable,
    deferred: &DeferredTables,
    rules: &Rules<'_>,
    source_count: usize,
    error_symbols: &[SymbolId],
    budget: &Budget,
) -> Result<PublicStates, CompileError> {
    let n = source_count;
    if n == 0 || n > table.states.len() || table.start as usize >= n {
        return Err(CompileError::new(
            "assemble",
            "invalid source-state boundary",
        ));
    }
    let reductions = crate::lr::public_reductions(
        rules.grammar,
        rules.vocab,
        rules.refs,
        "assemble",
        budget,
    )?;
    let reduce = &reductions.context;
    let distinct = !rules.public_observation.states.is_empty();
    let (mut source, start) = if distinct {
        (
            lower_observation(&rules.public_observation.states, rules, reduce, budget)?,
            0_u32,
        )
    } else {
        budget.alloc("assemble", n, 128)?;
        let mut source = Vec::with_capacity(n);
        for i in 0..n {
            budget.alloc(
                "assemble",
                table.states[i].actions.len(),
                size_of::<(SymbolId, Vec<Action>)>(),
            )?;
            budget.alloc(
                "assemble",
                table.states[i].gotos.len(),
                size_of::<(SymbolId, u32)>(),
            )?;
            let mut actions = actions(table, deferred, i, budget)?;
            let observed = rules
                .observations
                .get(i)
                .ok_or_else(|| CompileError::new("assemble", "absent source observation state"))?;
            let mut repetitions = Vec::with_capacity(observed.repetition_shifts.len());
            budget.alloc("assemble", observed.repetition_shifts.len(), size_of::<SymbolId>())?;
            for &(symbol, state) in &observed.repetition_shifts {
                budget.work(
                    "assemble",
                    1 + usize::BITS as usize - actions.len().leading_zeros() as usize,
                )?;
                let symbol = rules.vocab.id(symbol).ok_or_else(|| {
                    CompileError::new("assemble", "absent observed repetition symbol")
                })?;
                let action = Action::Shift {
                    state,
                    extra: false,
                };
                repetitions.push(symbol);
                budget.alloc("assemble", 1, size_of::<Action>())?;
                match actions.binary_search_by_key(&symbol, |e| e.0) {
                    Ok(index) => actions[index].1.push(action),
                    Err(index) => {
                        budget.work("assemble", actions.len() - index)?;
                        budget.alloc("assemble", 1, size_of::<(SymbolId, Vec<Action>)>())?;
                        actions.insert(index, (symbol, vec![action]));
                    }
                }
            }
            sort_symbols(&mut repetitions, budget)?;
            let (suppressed, suppressed_shifts) =
                lower_suppressed(observed, rules, reduce, budget)?;
            source.push(SourceState {
                suppressed,
                suppressed_shifts,
                repetitions,
                actions,
                gotos: table.states[i].gotos.clone(),
            });
        }
        for row in &source {
            budget.work("assemble", 1 + row.actions.len() + row.gotos.len())?;
            budget.alloc("assemble", row.actions.len() + row.gotos.len(), 96)?;
            if row
                .actions
                .iter()
                .flat_map(|(_, cell)| cell)
                .any(|a| matches!(a, Action::Shift { state, .. } if *state as usize >= n))
                || row.gotos.iter().any(|(_, state)| *state as usize >= n)
            {
                return Err(CompileError::new(
                    "assemble",
                    "source transition enters decision-only state",
                ));
            }
        }
        (source, table.start)
    };
    let (roots, entries) = bypass_extra_entries(&mut source, budget)?;
    close_extra_roots(&mut source, &roots, rules, budget)?;
    let live = elide_units(&mut source, rules, start, budget)?;
    for (i, (row, roots)) in source.iter_mut().zip(roots).enumerate() {
        for root in roots {
            budget.work("assemble", 1 + row.gotos.len())?;
            if let Err(at) = row.gotos.binary_search_by_key(&root, |e| e.0) {
                budget.alloc("assemble", 1, size_of::<(SymbolId, u32)>())?;
                row.gotos.insert(at, (root, state_id(i)?));
            }
        }
    }
    let class = classify(&source, &live, start, reduce, budget)?;
    let Layout { rows, ids, sources } = layout_rows(
        &source,
        &class,
        &live,
        start,
        (error_symbols, &entries),
        rules,
        budget,
    )?;
    let order = layout::lookahead_order(
        &rows,
        &sources,
        |state| ids[class[state as usize] as usize],
        &reductions.action,
        rules,
        budget,
    )?;
    let origins = if distinct {
        execution_origins(table, deferred, rules, source_count, &rows, budget)?
    } else {
        let mut origins: Vec<_> = class
            .into_iter()
            .map(|id| {
                if id == u32::MAX {
                    PublicState::INVALID
                } else {
                    ids[id as usize]
                }
            })
            .collect();
        origins.resize(table.states.len(), PublicState::INVALID);
        origins
    };
    Ok(PublicStates {
        rows: crate::states::Rows::Compiled(rows),
        origins,
        order,
    })
}

struct Layout<'a> {
    rows: Vec<Vec<Transition>>,
    ids: Vec<PublicState>,
    sources: Vec<&'a SourceState>,
}

fn sort_symbols(symbols: &mut [SymbolId], budget: &Budget) -> Result<(), CompileError> {
    let len = symbols.len();
    budget.work("assemble", len.saturating_mul(1 + len.checked_ilog2().unwrap_or(0) as usize))?;
    symbols.sort_unstable();
    Ok(())
}

// `error`: the error state's recovery symbols (no successor) and the extra
// entry tokens it shifts like any host.
fn layout_rows<'a>(
    source: &'a [SourceState],
    class: &[u32],
    live: &[bool],
    start: u32,
    error: (&[SymbolId], &[(SymbolId, u32)]),
    rules: &Rules<'_>,
    budget: &Budget,
) -> Result<Layout<'a>, CompileError> {
    let lineage = &rules.public_observation.lineage;
    let generator = rules.grammar.generator;
    let count = class
        .iter()
        .copied()
        .filter(|&id| id != u32::MAX)
        .max()
        .map_or(0, |id| id as usize + 1);
    if count >= usize::from(u16::MAX) {
        return Err(CompileError::new(
            "assemble",
            "public grammar states exceed u16 identities",
        ));
    }
    budget.alloc(
        "assemble",
        count,
        std::mem::size_of::<BTreeMap<SymbolId, u32>>(),
    )?;
    let mut rows = vec![BTreeMap::new(); count];
    budget.alloc("assemble", 2 * count, size_of::<&SourceState>())?;
    let mut representatives = vec![None; count];
    for (i, row) in source.iter().enumerate() {
        if !live[i] {
            continue;
        }
        let id = class[i] as usize;
        let group = &mut rows[id];
        representatives[id] = Some(row);
        for (symbol, cell) in &row.actions {
            budget.work("assemble", 1 + cell.len())?;
            let target = cell.iter().find_map(|a| match *a {
                Action::Shift { state, .. } => Some(class[state as usize]),
                _ => None,
            });
            group.insert(*symbol, target);
        }
        for &(symbol, target) in &row.gotos {
            group.insert(symbol, Some(class[target as usize]));
        }
    }
    let start = class[start as usize] as usize;
    let order = layout::state_order(
        count,
        start,
        |i| rows[i].len(),
        lineage,
        class,
        generator,
        budget,
    )?;
    let mut ids = vec![PublicState::ERROR; count];
    for (rank, &old) in order.iter().enumerate().skip(1) {
        ids[old] = PublicState(
            u16::try_from(rank)
                .map_err(|_| CompileError::new("assemble", "public grammar state overflow"))?,
        );
    }
    budget.work("assemble", error.0.len() + error.1.len())?;
    let mut recovery: BTreeMap<SymbolId, PublicState> =
        error.0.iter().map(|&s| (s, PublicState::ERROR)).collect();
    for &(symbol, target) in error.1 {
        if let Some(&id) = class.get(target as usize).filter(|&&id| id != u32::MAX) {
            recovery.insert(symbol, ids[id as usize]);
        }
    }
    let mut out = vec![
        recovery
            .into_iter()
            .map(|(symbol, next)| Transition { symbol, next })
            .collect(),
    ];
    let mut sources = Vec::with_capacity(count);
    for old in order.into_iter().skip(1) {
        sources.push(
            representatives[old]
                .ok_or_else(|| CompileError::new("assemble", "public class missing source"))?,
        );
        out.push(
            rows[old]
                .iter()
                .map(|(&symbol, &target)| Transition {
                    symbol,
                    next: target.map_or(PublicState::ERROR, |id| ids[id as usize]),
                })
                .collect(),
        );
    }
    Ok(Layout { rows: out, ids, sources })
}
