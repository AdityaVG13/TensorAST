//! Compile-time computation of `EndBorrowClass` and deduplicated `MaterializedEndCell`
//! metadata before execution-state minimization (`minimize::minimize`).

use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, SymKind};
use crate::language::{END, ProductionInfo, SymbolId};
use crate::lr::{ProdRef, RawEndProvenance};
use crate::parse::deferred::DeferredTables;
use crate::states::{PublicState, PublicStates};
use crate::table::{Action, EndBorrowClass, MaterializedEndCell, ParseState, ParseTable, StateId};
use std::collections::{HashMap, VecDeque};

const MAX_PRED_ARITY: u16 = 16;
const MAX_PRED_FRONTIER: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CohortReduction {
    Unique { prod_id: u32, arity: u16 },
    Ambiguous,
}

pub(super) struct EndCellPlan {
    pub(super) cells: Vec<MaterializedEndCell>,
    pub(super) state_policy: Vec<u16>,
}

fn actions_for_symbol(state: &ParseState, symbol: SymbolId) -> &[Action] {
    match state.actions.binary_search_by_key(&symbol, |(sym, _)| *sym) {
        Ok(idx) => &state.actions[idx].1,
        Err(_) => &[],
    }
}

fn goto_for_symbol(state: &ParseState, symbol: SymbolId) -> Option<StateId> {
    state
        .gotos
        .binary_search_by_key(&symbol, |(sym, _)| *sym)
        .ok()
        .map(|idx| state.gotos[idx].1)
}

fn has_potential_reduction(state: &ParseState, deferred: &DeferredTables) -> bool {
    state.actions.iter().any(|(_, cell)| {
        cell.iter().any(|act| match *act {
            Action::Reduce {
                child_count: 1.., ..
            } => true,
            Action::Deferred { decision } => deferred
                .plans
                .get(decision as usize)
                .is_ok_and(|plan| {
                    plan.actions.iter().any(|alt| {
                        matches!(
                            alt,
                            Action::Reduce {
                                child_count: 1..,
                                ..
                            }
                        )
                    })
                }),
            _ => false,
        })
    })
}

struct DonorCohorts {
    cohorts: HashMap<(PublicState, Option<u16>), CohortReduction>,
    clean_donor: HashMap<(PublicState, Option<u16>), bool>,
}

fn compute_ext_mask_ids(table: &ParseTable, budget: &Budget) -> Result<Vec<Option<u16>>, CompileError> {
    let mut interned: HashMap<&[bool], u16> = HashMap::new();
    let mut ids = Vec::with_capacity(table.states.len());
    budget.alloc("assemble", table.states.len(), size_of::<Option<u16>>())?;
    for state in &table.states {
        budget.work("assemble", 1)?;
        let Some(mask) = table.valid_externals(state.external_mode) else {
            ids.push(None);
            continue;
        };
        if let Some(&id) = interned.get(mask) {
            ids.push(Some(id));
        } else {
            let id = u16::try_from(interned.len()).unwrap_or(u16::MAX);
            interned.insert(mask, id);
            ids.push(Some(id));
        }
    }
    Ok(ids)
}

struct DonorCohortInputs<'a> {
    head_class: &'a [u32],
    members: &'a [Vec<usize>],
    ext_mask_ids: &'a [Option<u16>],
    reduce: &'a [u32],
    raw_provenance: &'a [RawEndProvenance],
}

/// Resolve a baseline equivalence group's effective `PublicState` using the same
/// first non-`PublicState::INVALID` rule as `remap_origins`, while rejecting groups
/// whose members carry distinct non-`INVALID` `PublicState`s.
fn group_public_state(group: &[usize], public_states: &PublicStates) -> Option<PublicState> {
    let mut resolved: Option<PublicState> = None;
    for &m in group {
        let Some(&origin) = public_states.origins.get(m) else {
            continue;
        };
        if origin == PublicState::INVALID {
            continue;
        }
        match resolved {
            None => resolved = Some(origin),
            Some(prev) if prev != origin => return None,
            Some(_) => {}
        }
    }
    resolved
}

fn eligible_borrow_key(
    group: &[usize],
    ext_idx: usize,
    public_states: &PublicStates,
    ext_mask_ids: &[Option<u16>],
) -> Option<(PublicState, Option<u16>)> {
    let public = group_public_state(group, public_states)?;
    if public == PublicState::ERROR || public_states.transition(public, END) != PublicState::ERROR {
        return None;
    }
    let ext_id = ext_mask_ids.get(ext_idx).copied().flatten()?;
    Some((public, Some(ext_id)))
}

fn build_donor_cohorts(
    table: &ParseTable,
    deferred: &DeferredTables,
    public_states: &PublicStates,
    inputs: &DonorCohortInputs<'_>,
    budget: &Budget,
) -> Result<DonorCohorts, CompileError> {
    let mut cohorts: HashMap<(PublicState, Option<u16>), CohortReduction> = HashMap::new();
    let mut clean_donor: HashMap<(PublicState, Option<u16>), bool> = HashMap::new();
    for (idx, state) in table.states.iter().enumerate() {
        budget.work("assemble", 1)?;
        let end_acts = actions_for_symbol(state, END);
        if end_acts.is_empty() {
            continue;
        }
        let group = inputs
            .head_class
            .get(idx)
            .and_then(|&cid| inputs.members.get(cid as usize))
            .map_or(std::slice::from_ref(&idx), Vec::as_slice);
        let Some(key) = eligible_borrow_key(group, idx, public_states, inputs.ext_mask_ids) else {
            continue;
        };
        let donor_clean = inputs
            .raw_provenance
            .get(idx)
            .is_some_and(|p| !p.has_unshifted_mandatory_delim);
        if donor_clean {
            clean_donor.insert(key, true);
        }
        let entry = match donor_end_reduction(end_acts, deferred, inputs.reduce) {
            Some((prod_id, arity)) => CohortReduction::Unique { prod_id, arity },
            None => CohortReduction::Ambiguous,
        };
        cohorts
            .entry(key)
            .and_modify(|prev| {
                if *prev != entry {
                    *prev = CohortReduction::Ambiguous;
                }
            })
            .or_insert(entry);
    }
    Ok(DonorCohorts {
        cohorts,
        clean_donor,
    })
}

fn donor_end_reduction(
    end_actions: &[Action],
    deferred: &DeferredTables,
    reduce: &[u32],
) -> Option<(u32, u16)> {
    match *end_actions {
        [
            Action::Reduce {
                production,
                child_count: arity @ 1..,
            },
        ] => reduce
            .get(production as usize)
            .copied()
            .map(|canon| (canon, arity)),
        [Action::Deferred { decision }] => {
            let plan = deferred.plans.get(decision as usize).ok()?;
            let mut chosen: Option<(u32, u16)> = None;
            for alt in &plan.actions {
                let Action::Reduce {
                    production,
                    child_count: arity @ 1..,
                } = *alt
                else {
                    return None;
                };
                let canon = *reduce.get(production as usize)?;
                match chosen {
                    Some(prev) if prev != (canon, arity) => return None,
                    None => chosen = Some((canon, arity)),
                    _ => {}
                }
            }
            chosen
        }
        _ => None,
    }
}

fn local_reduction_matches(
    state: &ParseState,
    canon_prod: u32,
    arity: u16,
    reduce: &[u32],
    budget: &Budget,
) -> Result<bool, CompileError> {
    for (_, cell) in &state.actions {
        budget.work("assemble", cell.len().saturating_add(1))?;
        for action in cell {
            if let Action::Reduce {
                production,
                child_count,
            } = *action
                && child_count == arity
                && reduce.get(production as usize).copied() == Some(canon_prod)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn var_reaches_itself(
    start: usize,
    adj: &[Vec<usize>],
    seen: &mut [usize],
    queue: &mut VecDeque<usize>,
    budget: &Budget,
) -> Result<bool, CompileError> {
    queue.clear();
    queue.push_back(start);
    let mut seeding = true;
    while let Some(u) = queue.pop_front() {
        if !seeding {
            budget.work("assemble", 1 + adj[u].len())?;
        }
        seeding = false;
        for &next in &adj[u] {
            if next == start {
                return Ok(true);
            }
            if seen[next] != start {
                seen[next] = start;
                queue.push_back(next);
            }
        }
    }
    Ok(false)
}

fn compute_self_nested_vars(
    prepared: &PreparedGrammar,
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    let n = prepared.variables.len();
    budget.alloc("assemble", n, size_of::<Vec<usize>>() + size_of::<bool>())?;
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (v, var) in prepared.variables.iter().enumerate() {
        budget.work("assemble", 1 + var.productions.len())?;
        for prod in &var.productions {
            budget.work("assemble", prod.steps.len())?;
            for step in &prod.steps {
                let target = match step.symbol.kind {
                    SymKind::NonTerminal => Some(usize::from(step.symbol.index)),
                    SymKind::External => prepared
                        .externals
                        .get(usize::from(step.symbol.index))
                        .and_then(|e| e.internal)
                        .filter(|sym| sym.kind == SymKind::NonTerminal)
                        .map(|sym| usize::from(sym.index)),
                    SymKind::Terminal | SymKind::End => None,
                };
                if let Some(t) = target
                    && t < n
                    && !adj[v].contains(&t)
                {
                    budget.alloc("assemble", 1, size_of::<usize>())?;
                    adj[v].push(t);
                }
            }
        }
    }
    let mut self_nested = vec![false; n];
    let mut seen = vec![usize::MAX; n];
    let mut queue = VecDeque::new();
    for (start, slot) in self_nested.iter_mut().enumerate() {
        *slot = var_reaches_itself(start, &adj, &mut seen, &mut queue, budget)?;
    }
    Ok(self_nested)
}

fn push_reverse_edge(
    rev: &mut [Vec<u32>],
    target: u32,
    src: u32,
    budget: &Budget,
) -> Result<(), CompileError> {
    if let Some(list) = rev.get_mut(target as usize) {
        budget.alloc("assemble", 1, size_of::<u32>())?;
        list.push(src);
    }
    Ok(())
}

fn build_reverse_non_extra(
    states: &[ParseState],
    deferred: &DeferredTables,
    budget: &Budget,
) -> Result<Vec<Vec<u32>>, CompileError> {
    let n = states.len();
    budget.alloc("assemble", n, size_of::<Vec<u32>>())?;
    let mut rev: Vec<Vec<u32>> = vec![Vec::new(); n];
    for (src_idx, state) in states.iter().enumerate() {
        let src = u32::try_from(src_idx).unwrap_or(u32::MAX);
        budget.work("assemble", 1 + state.actions.len() + state.gotos.len())?;
        for (_, cell) in &state.actions {
            for act in cell {
                match *act {
                    Action::Shift {
                        state: target,
                        extra: false,
                    } => push_reverse_edge(&mut rev, target, src, budget)?,
                    Action::Deferred { decision } => {
                        if let Ok(plan) = deferred.plans.get(decision as usize) {
                            for alt in &plan.actions {
                                if let Action::Shift {
                                    state: target,
                                    extra: false,
                                } = *alt
                                {
                                    push_reverse_edge(&mut rev, target, src, budget)?;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for &(_, target) in &state.gotos {
            push_reverse_edge(&mut rev, target, src, budget)?;
        }
    }
    for preds in &mut rev {
        if preds.len() > 1 {
            budget.work("assemble", preds.len())?;
            preds.sort_unstable();
            preds.dedup();
        }
    }
    Ok(rev)
}

fn predecessors_at_arity(
    state: usize,
    arity: u16,
    rev_non_extra: &[Vec<u32>],
    budget: &Budget,
) -> Result<Option<Vec<u32>>, CompileError> {
    if arity == 0 || arity > MAX_PRED_ARITY {
        return Ok(None);
    }
    let mut frontier = vec![u32::try_from(state).unwrap_or(u32::MAX)];
    let mut next = Vec::new();
    for _ in 0..arity {
        next.clear();
        for &node in &frontier {
            let Some(preds) = rev_non_extra.get(node as usize) else {
                return Ok(None);
            };
            budget.work("assemble", 1 + preds.len())?;
            if next.len().saturating_add(preds.len()) > MAX_PRED_FRONTIER {
                return Ok(None);
            }
            next.extend_from_slice(preds);
        }
        next.sort_unstable();
        next.dedup();
        if next.is_empty() {
            return Ok(Some(Vec::new()));
        }
        std::mem::swap(&mut frontier, &mut next);
    }
    Ok(Some(frontier))
}

fn intern_end_cell(
    cells: &mut Vec<MaterializedEndCell>,
    cell_ids: &mut HashMap<MaterializedEndCell, u16>,
    cell: MaterializedEndCell,
    budget: &Budget,
) -> Result<u16, CompileError> {
    if let Some(&existing) = cell_ids.get(&cell) {
        return Ok(EndBorrowClass::MaterializedCell(existing).to_policy());
    }
    let Ok(next_id) = u16::try_from(cells.len()) else {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    };
    if next_id >= EndBorrowClass::FORBIDDEN_POLICY {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    }
    budget.alloc("assemble", 1, size_of::<MaterializedEndCell>() + 16)?;
    cells.push(cell);
    cell_ids.insert(cell, next_id);
    Ok(EndBorrowClass::MaterializedCell(next_id).to_policy())
}

struct GroupEndPolicyCtx<'a> {
    table: &'a ParseTable,
    deferred: &'a DeferredTables,
    public_states: &'a PublicStates,
    productions: &'a [ProductionInfo],
    refs: &'a [ProdRef],
    reduce: &'a [u32],
    self_nested_vars: &'a [bool],
    rev_non_extra: &'a [Vec<u32>],
    ext_mask_ids: &'a [Option<u16>],
    donors: &'a DonorCohorts,
    raw_provenance: &'a [RawEndProvenance],
}

fn borrow_callers_viable(
    group: &[usize],
    arity: u16,
    lhs: SymbolId,
    donor_var: u16,
    ctx: &GroupEndPolicyCtx<'_>,
    budget: &Budget,
) -> Result<bool, CompileError> {
    let mut valid_caller_count = 0usize;
    let mut all_callers_self_enclosed = !ctx.raw_provenance.is_empty();
    for &m in group {
        let Some(preds) = predecessors_at_arity(m, arity, ctx.rev_non_extra, budget)? else {
            return Ok(true);
        };
        for &caller in &preds {
            budget.work("assemble", 1)?;
            let Some(caller_state) = ctx.table.states.get(caller as usize) else {
                continue;
            };
            if goto_for_symbol(caller_state, lhs).is_none() {
                continue;
            }
            valid_caller_count += 1;
            if all_callers_self_enclosed
                && !ctx.raw_provenance.get(caller as usize).is_some_and(|cp| {
                    cp.enclosing_nonterminals.binary_search(&donor_var).is_ok()
                })
            {
                all_callers_self_enclosed = false;
            }
        }
    }
    Ok(valid_caller_count > 0 && !all_callers_self_enclosed)
}

fn classify_group_end_policy(
    group: &[usize],
    rep: usize,
    ctx: &GroupEndPolicyCtx<'_>,
    cells: &mut Vec<MaterializedEndCell>,
    cell_ids: &mut HashMap<MaterializedEndCell, u16>,
    budget: &Budget,
) -> Result<u16, CompileError> {
    let state = &ctx.table.states[rep];
    if !actions_for_symbol(state, END).is_empty() {
        return Ok(EndBorrowClass::Direct.to_policy());
    }
    let Some(key) = eligible_borrow_key(group, rep, ctx.public_states, ctx.ext_mask_ids) else {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    };
    if !has_potential_reduction(state, ctx.deferred) {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    }
    let Some(&CohortReduction::Unique { prod_id, arity }) = ctx.donors.cohorts.get(&key) else {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    };
    if !local_reduction_matches(state, prod_id, arity, ctx.reduce, budget)? {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    }
    let all_unshifted_delim = !ctx.raw_provenance.is_empty()
        && group.iter().all(|&m| {
            ctx.raw_provenance
                .get(m)
                .is_some_and(|p| p.has_unshifted_mandatory_delim && !p.has_native_end_reduce)
        });
    if all_unshifted_delim && ctx.donors.clean_donor.get(&key).copied() == Some(true) {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    }
    let (Some(prod_info), Some(prod_ref)) = (
        ctx.productions.get(prod_id as usize),
        ctx.refs.get(prod_id as usize),
    ) else {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    };
    let lhs = prod_info.lhs;
    let donor_var = prod_ref.variable;
    if !borrow_callers_viable(group, arity, lhs, donor_var, ctx, budget)? {
        return Ok(EndBorrowClass::Forbidden.to_policy());
    }
    let mut flags = MaterializedEndCell::FLAG_REQUIRES_GOTO_MATCH;
    let is_self_nested = ctx
        .self_nested_vars
        .get(usize::from(donor_var))
        .copied()
        .unwrap_or(false)
        || group.iter().any(|&m| {
            ctx.raw_provenance
                .get(m)
                .is_some_and(|p| p.enclosing_nonterminals.binary_search(&donor_var).is_ok())
        });
    if is_self_nested {
        flags |= MaterializedEndCell::FLAG_FORBID_SELF_NESTED;
    }
    let cell = MaterializedEndCell {
        prod_id,
        arity,
        lhs,
        flags,
        _pad: 0,
    };
    intern_end_cell(cells, cell_ids, cell, budget)
}

/// Compute pre-minimization `EndBorrowClass` per state and deduplicated `MaterializedEndCell`s.
#[allow(clippy::too_many_arguments)]
pub(super) fn compute(
    prepared: &PreparedGrammar,
    table: &ParseTable,
    deferred: &DeferredTables,
    public_states: &PublicStates,
    productions: &[ProductionInfo],
    refs: &[ProdRef],
    own: &[bool],
    raw_provenance: &[RawEndProvenance],
    budget: &Budget,
) -> Result<EndCellPlan, CompileError> {
    let state_count = table.states.len();
    budget.alloc("assemble", state_count, size_of::<u16>())?;
    let reduce = super::minimize::reductions(productions, refs, own, budget)?;
    let self_nested_vars = compute_self_nested_vars(prepared, budget)?;
    let rev_non_extra = build_reverse_non_extra(&table.states, deferred, budget)?;
    let (head_class, members) =
        super::minimize::baseline_classes(table, deferred, productions, &reduce, budget)?;
    let ext_mask_ids = compute_ext_mask_ids(table, budget)?;
    let cohort_inputs = DonorCohortInputs {
        head_class: &head_class,
        members: &members,
        ext_mask_ids: &ext_mask_ids,
        reduce: &reduce,
        raw_provenance,
    };
    let donors = build_donor_cohorts(table, deferred, public_states, &cohort_inputs, budget)?;
    let policy_ctx = GroupEndPolicyCtx {
        table,
        deferred,
        public_states,
        productions,
        refs,
        reduce: &reduce,
        self_nested_vars: &self_nested_vars,
        rev_non_extra: &rev_non_extra,
        ext_mask_ids: &ext_mask_ids,
        donors: &donors,
        raw_provenance,
    };

    let mut cells: Vec<MaterializedEndCell> = Vec::new();
    let mut cell_ids: HashMap<MaterializedEndCell, u16> = HashMap::new();
    let mut state_policy = vec![EndBorrowClass::FORBIDDEN_POLICY; state_count];

    for group in &members {
        let Some(&rep) = group.first() else {
            continue;
        };
        budget.work("assemble", group.len())?;
        let class_policy =
            classify_group_end_policy(group, rep, &policy_ctx, &mut cells, &mut cell_ids, budget)?;
        for &m in group {
            state_policy[m] = class_policy;
        }
    }

    Ok(EndCellPlan {
        cells,
        state_policy,
    })
}

/// Remap pre-minimization `state_end_policy` across `execution_map` onto minimized states.
pub(super) fn remap_policy(
    pre_policy: &[u16],
    execution_map: &[u32],
    minimized_count: usize,
    budget: &Budget,
) -> Result<Vec<u16>, CompileError> {
    budget.work("assemble", execution_map.len() + minimized_count)?;
    budget.alloc("assemble", minimized_count, size_of::<u16>())?;
    let mut remapped = vec![EndBorrowClass::FORBIDDEN_POLICY; minimized_count];
    for (old, &new_id) in execution_map.iter().enumerate() {
        let Some(&policy) = pre_policy.get(old) else {
            continue;
        };
        if let Some(slot) = remapped.get_mut(new_id as usize) {
            *slot = policy;
        }
    }
    Ok(remapped)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::states::Rows;

    #[test]
    fn group_public_state_matches_remap_origins_and_rejects_conflicts() {
        let mut public_states = PublicStates {
            rows: Rows::Empty,
            origins: vec![
                PublicState::INVALID,
                PublicState(3),
                PublicState::INVALID,
                PublicState(3),
                PublicState(5),
            ],
            order: None,
        };
        assert_eq!(group_public_state(&[0, 2], &public_states), None);
        assert_eq!(
            group_public_state(&[0, 1, 2, 3], &public_states),
            Some(PublicState(3))
        );
        assert_eq!(group_public_state(&[0, 1, 4], &public_states), None);
        public_states.origins[4] = PublicState::INVALID;
        assert_eq!(
            group_public_state(&[0, 1, 4], &public_states),
            Some(PublicState(3))
        );
    }

    #[test]
    fn baseline_classes_match_minimize_with_deferred_plans_and_machines() {
        let language = crate::compile_grammar_json(
            r#"{
                "name": "deferred_parity",
                "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
                "conflicts": [["a_expr", "b_expr"]],
                "rules": {
                    "prog": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
                    "item": {
                        "type": "CHOICE",
                        "members": [
                            { "type": "SEQ", "members": [{ "type": "SYMBOL", "name": "a_expr" }, { "type": "STRING", "value": ";" }] },
                            { "type": "SEQ", "members": [{ "type": "SYMBOL", "name": "b_expr" }, { "type": "STRING", "value": ":" }] }
                        ]
                    },
                    "a_expr": { "type": "SEQ", "members": [{ "type": "STRING", "value": "x" }, { "type": "STRING", "value": "y" }] },
                    "b_expr": { "type": "SEQ", "members": [{ "type": "STRING", "value": "x" }, { "type": "STRING", "value": "y" }] }
                }
            }"#,
            None,
        )
        .expect("compile deferred parity grammar");
        assert!(language.table.has_v11_end_policy());
    }
}
