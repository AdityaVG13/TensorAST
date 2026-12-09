//! Exact minimization of the assembled runtime parse table.
//!
//! Law: two parse states are interchangeable when every runtime read of them
//! answers alike: the same lex mode, the same external-validity mode, the
//! same action cell for every lookahead and the same goto for every
//! nonterminal, once shift and goto targets are compared by class and
//! reductions by everything the runtime can read of their production. Lexing,
//! recovery valid sets, deferred decisions and tree building then cannot tell
//! a merged state from its members, so CST dumps stay byte-identical. Execution
//! state numbering does change; exact public reference-state identity remains
//! a separate compatibility requirement, not a consequence of CST parity.
//!
//! This runs after `crate::resolve`: the resolver walks predecessor paths by
//! exact production right-hand sides and needs the unmerged rows (canonical
//! reductions before resolve make it lose continuations). The table here is
//! final, so its rows are exactly what the driver reads.
//!
//! Reduction identity is what a reduction builds: (grammar variable, lhs,
//! dynamic precedence, per-child alias/field), never its production id or rhs,
//! because error recovery (`parse/recover*`) reads only what a reduction
//! builds. Exception: a production with a child that inherits fields (an
//! unaliased hidden child whose children carry fields) is its own identity,
//! as in the reference, whose condense then sees distinct states
//! (`resolve::continuation::versions` carries the grammar evidence). Full right-hand
//! sides already participate in LR minimization. Every table
//! reduction is renamed to the first production of its identity, so id comparisons between
//! cells stay consistent after merging. Grouping only within one variable
//! keeps the order of production ids across variables, which recognizer
//! rule-order ties compare. Decision alternatives keep their exact ids.
//!
//! A decision-machine cell names a unique decision (its nodes probe explicit
//! states), so its state is never merged and the decision stays exact. A
//! recognizer cell compares by plan shape and alternatives' target classes
//! (`Shapes`): equal ones merge and then share one plan. Self edges are observable (a self extra shift
//! skips an extra in place, a non-self one enters a nonterminal-extra frame;
//! recovery tests `target == state`), so self-ness is part of the row, and a
//! merge that would turn an edge into a self edge is split apart. Every state
//! id the deferred tables hold (alternative shifts, probe states, recognizer
//! starts) is remapped through the class map. Classes are numbered by
//! smallest member, so the start state stays first.

use std::collections::HashMap;

use crate::compile::control::Budget;
use crate::compile::partition::{Groups, number};

use crate::compile::CompileError;
use crate::language::{ProductionInfo, SymbolId};
use crate::lr::ProdRef;
use crate::parse::deferred::{DecisionPlan, DeferredTables, Mechanism};
use crate::table::{Action, ParseState, ParseTable, StateId};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Edge {
    Own,
    Class(u32),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Cell {
    Shift(Edge, bool),
    Reduce(u32),
    Deferred(u32),
    /// A shared recognizer plan: its interned shape and its alternatives'
    /// shift targets by class.
    Plan(u32, Vec<Edge>),
    Accept,
}

/// Recognizer plans carry nothing of the state holding their cell: the
/// runtime explores the plan's alternatives on the real caller stack, and the
/// stored start state is never read. Two cells with equal token, ranks,
/// summary and alternatives (shift targets compared by class) therefore
/// decide alike, so their states may merge and their plans become one.
/// Decision machines probe explicit states and stay exact (`None`).
struct Shapes {
    shape: Vec<Option<u32>>,
    shifts: Vec<Vec<StateId>>,
}

type ShapeKey = (
    SymbolId,
    Vec<Option<(u16, u16)>>,
    Vec<(u8, u32, u16)>,
    u32,
    bool,
    bool,
);

fn shapes(deferred: &DeferredTables, budget: &Budget) -> Result<Shapes, CompileError> {
    let mut ids: HashMap<ShapeKey, u32> = HashMap::new();
    let mut shape = Vec::new();
    let mut shifts = Vec::new();
    for plan in &deferred.plans {
        budget.work("assemble", 1 + plan.actions.len())?;
        let shared = match &plan.recognizer {
            Some(start)
                if plan.nodes.is_empty() && plan.summary.mechanism == Mechanism::Recognizers =>
            {
                let actions = plan
                    .actions
                    .iter()
                    .map(|a| match *a {
                        Action::Shift { extra, .. } => (0, u32::from(extra), 0),
                        Action::Reduce {
                            production,
                            child_count,
                        } => (1, production, child_count),
                        Action::Deferred { decision } => (2, decision, 0),
                        Action::Accept => (3, 0, 0),
                    })
                    .collect();
                let key = (
                    start.token,
                    start.ranks.clone(),
                    actions,
                    plan.summary.states,
                    plan.summary.dynamic_ties,
                    plan.summary.rule_order_ties,
                );
                let next = u32::try_from(ids.len()).unwrap_or(u32::MAX);
                Some(*ids.entry(key).or_insert(next))
            }
            _ => None,
        };
        shape.push(shared);
        shifts.push(
            plan.actions
                .iter()
                .filter_map(|a| match *a {
                    Action::Shift { state, .. } => Some(state),
                    _ => None,
                })
                .collect(),
        );
    }
    Ok(Shapes { shape, shifts })
}

impl Shapes {
    /// Shift targets of the shared plan named by `action`, if any.
    fn targets(&self, action: Action) -> &[StateId] {
        match action {
            Action::Deferred { decision }
                if self
                    .shape
                    .get(decision as usize)
                    .copied()
                    .flatten()
                    .is_some() =>
            {
                self.shifts[decision as usize].as_slice()
            }
            _ => &[],
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Row {
    seed: u32,
    lex_mode: u16,
    external_mode: u16,
    end_policy: u16,
    actions: Vec<(SymbolId, Vec<Cell>)>,
    gotos: Vec<(SymbolId, Edge)>,
}

type ReduceKey = (
    u16,
    SymbolId,
    i32,
    Vec<(Option<SymbolId>, u16)>,
    Option<usize>,
);

pub(super) fn reductions(
    productions: &[ProductionInfo],
    refs: &[ProdRef],
    own: &[bool],
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    budget.alloc("assemble", productions.len(), size_of::<ReduceKey>() + 64)?;
    let mut ids = HashMap::with_capacity(productions.len());
    let mut result = Vec::with_capacity(productions.len());
    for (id, (info, reference)) in productions.iter().zip(refs).enumerate() {
        budget.work("assemble", 1 + info.children.len())?;
        budget.alloc(
            "assemble",
            info.children.len(),
            size_of::<(Option<SymbolId>, u16)>(),
        )?;
        let children = info
            .children
            .iter()
            .map(|c| (c.alias, c.field))
            .collect();
        let child_key: ReduceKey = (
            reference.variable,
            info.lhs,
            info.dynamic_precedence,
            children,
            own[id].then_some(id),
        );
        result.push(*ids.entry(child_key).or_insert(u32::try_from(id).unwrap_or(u32::MAX)));
    }
    Ok(result)
}

fn row(
    state: &ParseState,
    own: StateId,
    seed: u32,
    end_policy: u16,
    reduce: &[u32],
    plans: &Shapes,
    class: impl Fn(StateId) -> u32,
) -> Row {
    let edge = |target: StateId| {
        if target == own {
            Edge::Own
        } else {
            Edge::Class(class(target))
        }
    };
    let cell = |action: &Action| match *action {
        Action::Shift { state, extra } => Cell::Shift(edge(state), extra),
        Action::Reduce { production, .. } => Cell::Reduce(reduce[production as usize]),
        Action::Deferred { decision } => {
            match plans.shape.get(decision as usize).copied().flatten() {
                Some(shape) => Cell::Plan(
                    shape,
                    plans.shifts[decision as usize]
                        .iter()
                        .map(|&t| edge(t))
                        .collect(),
                ),
                None => Cell::Deferred(decision),
            }
        }
        Action::Accept => Cell::Accept,
    };
    Row {
        seed,
        lex_mode: state.lex_mode,
        external_mode: state.external_mode,
        end_policy,
        actions: state
            .actions
            .iter()
            .map(|(sym, actions)| (*sym, actions.iter().map(cell).collect()))
            .collect(),
        gotos: state
            .gotos
            .iter()
            .map(|&(sym, target)| (sym, edge(target)))
            .collect(),
    }
}

fn targets<'a>(state: &'a ParseState, plans: &'a Shapes) -> impl Iterator<Item = StateId> + 'a {
    let cells = || state.actions.iter().flat_map(|(_, cell)| cell.iter());
    cells()
        .filter_map(|a| match *a {
            Action::Shift { state, .. } => Some(state),
            _ => None,
        })
        .chain(cells().flat_map(|&a| plans.targets(a).iter().copied()))
        .chain(state.gotos.iter().map(|g| g.1))
}

struct RefineContext<'a> {
    seed: &'a [u32],
    end_policy: &'a [u16],
    reduce: &'a [u32],
    plans: &'a Shapes,
}

fn build_predecessors(
    states: &[ParseState],
    plans: &Shapes,
    production_count: usize,
    budget: &Budget,
) -> Result<Vec<Vec<u32>>, CompileError> {
    let count = states.len();
    budget.alloc("assemble", count, size_of::<Vec<u32>>())?;
    let mut predecessors: Vec<Vec<u32>> = vec![Vec::new(); count];
    for (id, state) in states.iter().enumerate() {
        budget.work("assemble", 1 + state.actions.len() + state.gotos.len())?;
        for target in targets(state, plans) {
            budget.alloc("assemble", 1, size_of::<u32>())?;
            predecessors
                .get_mut(target as usize)
                .ok_or_else(|| error(format!("absent target state {target}")))?
                .push(u32::try_from(id).unwrap_or(u32::MAX));
        }
        for (_, cell) in &state.actions {
            for action in cell {
                if let Action::Reduce { production, .. } = *action
                    && production as usize >= production_count
                {
                    return Err(error(format!("absent reduce production {production}")));
                }
            }
        }
    }
    Ok(predecessors)
}

/// Coarsest stable partition of states refining their seeded rows.
fn refine(
    states: &[ParseState],
    ctx: &RefineContext<'_>,
    predecessors: &[Vec<u32>],
    class: &mut [u32],
    budget: &Budget,
) -> Result<usize, CompileError> {
    budget.alloc(
        "assemble",
        states.len(),
        size_of::<Row>() + size_of::<Vec<u32>>() + size_of::<u32>() * 2 + size_of::<bool>(),
    )?;
    let mut shapes = Vec::with_capacity(states.len());
    for (id, state) in states.iter().enumerate() {
        budget.work("assemble", 1 + state.actions.len() + state.gotos.len())?;
        let sid = StateId::try_from(id).unwrap_or(StateId::MAX);
        shapes.push(row(
            state,
            sid,
            ctx.seed[id],
            ctx.end_policy.get(id).copied().unwrap_or(u16::MAX),
            ctx.reduce,
            ctx.plans,
            |_| 0,
        ));
    }
    let classes = number(shapes, class);
    let mut members: Vec<Vec<u32>> = vec![Vec::new(); classes];
    for (id, &c) in class.iter().enumerate() {
        members[c as usize].push(u32::try_from(id).unwrap_or(u32::MAX));
    }
    let mut dirty = vec![true; classes];
    let mut queue: Vec<u32> = (0..u32::try_from(classes).unwrap_or(u32::MAX)).collect();
    while let Some(c) = queue.pop() {
        budget.check("assemble")?;
        dirty[c as usize] = false;
        let group = std::mem::take(&mut members[c as usize]);
        if group.len() < 2 {
            members[c as usize] = group;
            continue;
        }
        budget.alloc("assemble", group.len(), size_of::<Row>() + size_of::<u32>())?;
        let mut groups = Groups::new();
        for &id in &group {
            let state = &states[id as usize];
            budget.work("assemble", 1 + state.actions.len() + state.gotos.len())?;
            let key = row(
                state,
                id,
                ctx.seed[id as usize],
                ctx.end_policy.get(id as usize).copied().unwrap_or(u16::MAX),
                ctx.reduce,
                ctx.plans,
                |s| class[s as usize],
            );
            groups.push(key, id);
        }
        let mut parts = groups.into_members();
        members[c as usize] = parts.remove(0);
        if parts.is_empty() {
            continue;
        }
        for part in parts {
            let id = u32::try_from(members.len()).unwrap_or(u32::MAX);
            for &state in &part {
                class[state as usize] = id;
            }
            members.push(part);
            dirty.push(false);
        }
        for &state in &group {
            budget.work("assemble", predecessors[state as usize].len())?;
            for &p in &predecessors[state as usize] {
                let pc = class[p as usize] as usize;
                if !dirty[pc] {
                    dirty[pc] = true;
                    queue.push(u32::try_from(pc).unwrap_or(u32::MAX));
                }
            }
        }
    }
    let keys = class.to_vec();
    Ok(number(keys, class))
}

fn solve_classes(
    states: &[ParseState],
    plans: &Shapes,
    predecessors: &[Vec<u32>],
    reduce: &[u32],
    end_policy: &[u16],
    budget: &Budget,
) -> Result<(Vec<u32>, usize), CompileError> {
    let count = states.len();
    budget.alloc("assemble", count, size_of::<u32>() * 2)?;
    let mut seed = vec![0_u32; count];
    let mut class = vec![0_u32; count];
    let classes = loop {
        let ctx = RefineContext {
            seed: &seed,
            end_policy,
            reduce,
            plans,
        };
        let classes = refine(states, &ctx, predecessors, &mut class, budget)?;
        // An edge between two members of one class would become a self edge:
        // seed its target apart and refine again.
        let mut split = false;
        for (id, state) in states.iter().enumerate() {
            for target in targets(state, plans) {
                let t = target as usize;
                if t != id && class[t] == class[id] && seed[t] == 0 {
                    seed[t] = target + 1;
                    split = true;
                }
            }
        }
        if !split {
            break classes;
        }
    };
    Ok((class, classes))
}

/// Compute the baseline equivalence classes and grouped members (`end_policy`
/// ignored) using the exact same `Shapes` / `Row` / `targets` / `refine` rules
/// as [`minimize`].
pub(super) fn baseline_classes(
    table: &ParseTable,
    deferred: &DeferredTables,
    productions: &[ProductionInfo],
    reduce: &[u32],
    budget: &Budget,
) -> Result<(Vec<u32>, Vec<Vec<usize>>), CompileError> {
    if table.states.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let plans = shapes(deferred, budget)?;
    let predecessors = build_predecessors(&table.states, &plans, productions.len(), budget)?;
    let (class, classes) =
        solve_classes(&table.states, &plans, &predecessors, reduce, &[], budget)?;
    budget.alloc("assemble", table.states.len(), size_of::<usize>())?;
    budget.alloc("assemble", classes, size_of::<Vec<usize>>())?;
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); classes];
    for (id, &cid) in class.iter().enumerate() {
        members[cid as usize].push(id);
    }
    Ok((class, members))
}

/// Merge behaviour-identical states of an assembled table in place.
///
/// # Errors
/// Exhausted compilation budget, or a state reference outside the table.
#[allow(clippy::too_many_lines)]
pub(super) fn minimize(
    table: &mut ParseTable,
    deferred: &mut DeferredTables,
    productions: &[ProductionInfo],
    refs: &[ProdRef],
    own: &[bool],
    end_policy: &[u16],
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    if refs.len() != productions.len() || own.len() != productions.len() {
        return Err(error("production references differ from productions"));
    }
    let plans = shapes(deferred, budget)?;
    let predecessors = build_predecessors(&table.states, &plans, productions.len(), budget)?;
    let reduce = reductions(productions, refs, own, budget)?;
    let (class, classes) =
        solve_classes(&table.states, &plans, &predecessors, &reduce, end_policy, budget)?;
    drop(predecessors);
    let map = |state: StateId| {
        class
            .get(state as usize)
            .copied()
            .ok_or_else(|| error(format!("absent deferred state {state}")))
    };
    for plan in &mut deferred.plans {
        budget.work("assemble", 1 + plan.actions.len() + plan.nodes.len())?;
        for action in &mut plan.actions {
            if let Action::Shift { state, .. } = action {
                *state = map(*state)?;
            }
        }
        for node in &mut plan.nodes {
            for probe in &mut node.probes {
                probe.state = map(probe.state)?;
            }
        }
        if let Some(start) = &mut plan.recognizer {
            start.state = map(start.state)?;
        }
    }
    table.start = map(table.start)?;
    let mut merged: Vec<Option<ParseState>> = vec![None; classes];
    for (id, mut state) in std::mem::take(&mut table.states).into_iter().enumerate() {
        let slot = &mut merged[class[id] as usize];
        if slot.is_some() {
            continue;
        }
        for (_, cell) in &mut state.actions {
            for action in cell.iter_mut() {
                match action {
                    Action::Shift { state, .. } => *state = class[*state as usize],
                    Action::Reduce { production, .. } => *production = reduce[*production as usize],
                    _ => {}
                }
            }
        }
        for (_, target) in &mut state.gotos {
            *target = class[*target as usize];
        }
        *slot = Some(state);
    }
    table.states = merged.into_iter().flatten().collect();
    share_plans(table, deferred, &plans, budget)?;
    Ok(class)
}

/// Renumber decisions in first-reference order: cells of one shape whose
/// alternatives now shift to the same classes name one plan, and plans whose
/// cells merged away are dropped. Machine plans keep one plan per cell.
fn share_plans(
    table: &mut ParseTable,
    deferred: &mut DeferredTables,
    plans: &Shapes,
    budget: &Budget,
) -> Result<(), CompileError> {
    if deferred.plans.is_empty() {
        return Ok(());
    }
    let old: Vec<DecisionPlan> = deferred.plans.iter().cloned().collect();
    let mut remap = vec![u32::MAX; old.len()];
    let mut ids: HashMap<(u32, Vec<StateId>), u32> = HashMap::new();
    let mut kept: Vec<DecisionPlan> = Vec::new();
    for state in &mut table.states {
        budget.work("assemble", 1 + state.actions.len())?;
        for (_, cell) in &mut state.actions {
            for action in cell.iter_mut() {
                let Action::Deferred { decision } = action else {
                    continue;
                };
                let d = *decision as usize;
                let plan = old
                    .get(d)
                    .ok_or_else(|| error(format!("absent decision {d}")))?;
                if remap[d] == u32::MAX {
                    let fresh = |kept: &mut Vec<DecisionPlan>, plan: DecisionPlan| {
                        let id = u32::try_from(kept.len()).unwrap_or(u32::MAX);
                        kept.push(plan);
                        id
                    };
                    remap[d] = match plans.shape[d] {
                        Some(shape) => {
                            let shifts: Vec<StateId> = plan
                                .actions
                                .iter()
                                .filter_map(|a| match *a {
                                    Action::Shift { state, .. } => Some(state),
                                    _ => None,
                                })
                                .collect();
                            if let Some(&id) = ids.get(&(shape, shifts.clone())) {
                                id
                            } else {
                                // The first referencing state stays the stored start; the
                                // recognizer accepts any state whose cell names the plan.
                                let id = fresh(&mut kept, plan.clone());
                                ids.insert((shape, shifts), id);
                                id
                            }
                        }
                        None => fresh(&mut kept, plan.clone()),
                    };
                }
                *decision = remap[d];
            }
        }
    }
    deferred.set_plans(kept);
    Ok(())
}

fn error(detail: impl Into<String>) -> CompileError {
    CompileError::new("assemble", detail)
}
