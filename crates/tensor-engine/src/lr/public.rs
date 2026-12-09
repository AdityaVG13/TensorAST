//! Public reduction equivalence and pure-completion core grouping for
//! caller-local public state construction.
//!
//! Public reductions carry a publication identity and a construction identity.
//! A published action depends on its LHS, dynamic precedence, child aliases and
//! field maps. The construction identity also retains the source rank used by
//! conflict selection.
//!
//! Pure non-unit completion LR(0) cores whose completed items map to the exact
//! same set of public reductions belong to one public completion core:
//! construction pools their lexical danger and preserves caller-local
//! lookaheads, and public compaction merges them directly without passing
//! through execution compaction.

use std::collections::HashMap;

use super::ProdRef;
use super::model::Model;
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{Assoc, Prec, PreparedGrammar, Step, Sym, SymKind, Visibility};
use crate::language::SymbolId;
use crate::vocab::Vocab;

/// Public-observation facts derived from the grammar and public vocabulary.
pub(super) struct Profile {
    pub reductions: ReductionIdentities,
    /// Per flat production: whether it is a transparent unit elided from the
    /// public graph (must retain its concrete RHS until unit elision).
    pub units: Vec<bool>,
}

pub(crate) struct ReductionIdentities {
    /// Per flat production: identity retaining static rank and associativity.
    pub context: Vec<u32>,
    /// Per flat production: identity of the resulting published action.
    pub action: Vec<u32>,
}

type ChildKey = (Option<SymbolId>, u16, Option<u16>);
type ActionKey = (SymbolId, i32, Vec<ChildKey>);
type ContextKey<'a> = (u16, u32, Option<(&'a Prec, Option<Assoc>)>);

/// Resolve one production step's optional alias and field against `vocab`,
/// marking `observable[original]` whenever the step carries an alias.
pub(crate) fn resolve_step_child(
    step: &Step,
    original: SymbolId,
    vocab: &Vocab,
    observable: &mut [bool],
    stage: &'static str,
    budget: &Budget,
) -> Result<(Option<SymbolId>, u16), CompileError> {
    let alias = if let Some(alias) = &step.alias {
        budget.alloc(stage, alias.value.len(), 1)?;
        let info = &vocab.symbols[usize::from(original)];
        // A global/simple alias keeps its underlying symbol id, even
        // when another symbol has exactly the same observable name.
        let alias_id =
            if info.visible && info.name == alias.value && info.named == alias.named {
                original
            } else {
                *vocab
                    .alias_ids
                    .get(&(alias.value.clone(), alias.named))
                    .ok_or_else(|| {
                        CompileError::new(stage, format!("absent alias {}", alias.value))
                    })?
            };
        observable[usize::from(original)] = true;
        Some(alias_id)
    } else {
        None
    };
    let field = match &step.field {
        Some(field) => {
            budget.work(stage, vocab.fields.len())?;
            vocab
                .field(field)
                .ok_or_else(|| CompileError::new(stage, format!("absent field {field}")))?
        }
        None => 0,
    };
    Ok((alias, field))
}

/// Resolve each declared external index `0..externals` to its public [`SymbolId`].
pub(crate) fn external_symbol_ids(
    externals: usize,
    vocab: &Vocab,
    stage: &'static str,
    budget: &Budget,
) -> Result<Vec<SymbolId>, CompileError> {
    budget.alloc(stage, externals, size_of::<SymbolId>())?;
    budget.work(stage, externals)?;
    let mut ids = Vec::with_capacity(externals);
    for index in 0..externals {
        let external = Sym::checked_index(index, stage, "external")?;
        let sym = Sym::external(external);
        let id = vocab
            .id(sym)
            .filter(|id| usize::from(*id) < vocab.symbols.len())
            .ok_or_else(|| CompileError::new(stage, format!("absent external vocabulary id {sym:?}")))?;
        ids.push(id);
    }
    Ok(ids)
}

#[allow(clippy::too_many_lines)]
fn build_profile(
    grammar: &PreparedGrammar,
    vocab: &Vocab,
    refs: &[ProdRef],
    stage: &'static str,
    budget: &Budget,
) -> Result<Profile, CompileError> {
    let carriers = crate::resolve::field_carriers(grammar, stage, budget)?;
    budget.alloc(stage, grammar.variables.len(), size_of::<bool>())?;
    // An auxiliary repetition helper contributes its own public field map only
    // for fields directly on its steps; recursively spliced children keep their
    // own maps.
    let mut public_carriers = carriers.clone();
    for (var, carries) in grammar.variables.iter().zip(&mut public_carriers) {
        if *carries && var.visibility == Visibility::Auxiliary {
            *carries = false;
            for p in &var.productions {
                budget.work(stage, 1 + p.steps.len())?;
                if p.steps.iter().any(|s| s.field.is_some()) {
                    *carries = true;
                    break;
                }
            }
        }
    }
    budget.alloc(stage, vocab.symbols.len(), size_of::<bool>())?;
    let mut observable: Vec<bool> = vocab.symbols.iter().map(|s| s.visible).collect();
    budget.alloc(
        stage,
        refs.len(),
        2 * size_of::<u32>() + size_of::<bool>() + size_of::<SymbolId>() + 96,
    )?;
    let mut action_ids: HashMap<ActionKey, u32> = HashMap::with_capacity(refs.len());
    let mut context_ids: HashMap<ContextKey<'_>, u32> = HashMap::with_capacity(refs.len());
    let mut action = Vec::with_capacity(refs.len());
    let mut context = Vec::with_capacity(refs.len());
    let mut units = Vec::with_capacity(refs.len());
    let mut lhs_ids = Vec::with_capacity(refs.len());

    for (id, reference) in refs.iter().enumerate() {
        budget.work(stage, 1)?;
        let variable = &grammar.variables[usize::from(reference.variable)];
        let production = &variable.productions[usize::from(reference.index)];
        let lhs = vocab
            .id(Sym::non_terminal(reference.variable))
            .ok_or_else(|| CompileError::new(stage, "absent public production lhs"))?;
        lhs_ids.push(lhs);
        let mut children = Vec::with_capacity(production.steps.len());
        budget.alloc(stage, production.steps.len(), size_of::<ChildKey>())?;
        let mut unit_step = production.steps.len() == 1;
        for step in &production.steps {
            budget.work(stage, 1)?;
            let original = vocab
                .id(step.symbol)
                .ok_or_else(|| CompileError::new(stage, "absent public step symbol"))?;
            let (alias_id, field) =
                resolve_step_child(step, original, vocab, &mut observable, stage, budget)?;
            if field != 0 || alias_id.is_some_and(|a| a != original) {
                unit_step = false;
            }
            let public_alias = alias_id
                .filter(|&alias| {
                    alias != original
                        || step.symbol.kind == SymKind::NonTerminal
                            && public_carriers[usize::from(step.symbol.index)]
                })
                .map(|alias| vocab.public_symbols[usize::from(alias)]);
            let inherited = (step.alias.is_none()
                && step.symbol.kind == SymKind::NonTerminal
                && public_carriers[usize::from(step.symbol.index)])
            .then_some(step.symbol.index);
            children.push((public_alias, field, inherited));
        }
        let owns_fields = crate::resolve::inherits_fields(production, &carriers);
        let rank = production
            .steps
            .last()
            .map(|step| (&step.prec, step.assoc));
        if let Some((Prec::Name(name), _)) = rank {
            budget.work(stage, name.len())?;
        }
        let prod_id = u32::try_from(id).unwrap_or(u32::MAX);
        let payload = *action_ids
            .entry((lhs, production.dynamic_prec, children))
            .or_insert(prod_id);
        action.push(payload);
        context.push(
            *context_ids
                .entry((reference.variable, payload, rank))
                .or_insert(prod_id),
        );
        let transparent = match variable.visibility {
            Visibility::Auxiliary => true,
            Visibility::Hidden => {
                budget.work(stage, grammar.supertypes.len())?;
                !grammar
                    .supertypes
                    .contains(&Sym::non_terminal(reference.variable))
            }
            _ => false,
        };
        units.push(transparent && !owns_fields && production.dynamic_prec == 0 && unit_step);
    }
    budget.work(stage, units.len())?;
    for (unit, lhs) in units.iter_mut().zip(lhs_ids) {
        *unit &= !observable[usize::from(lhs)];
    }
    Ok(Profile {
        reductions: ReductionIdentities { context, action },
        units,
    })
}

impl Profile {
    pub(super) fn new(
        grammar: &PreparedGrammar,
        vocab: &Vocab,
        refs: &[ProdRef],
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        build_profile(grammar, vocab, refs, "lr", budget)
    }
}

/// Canonical public reduction identities for `refs`, shared by LR public
/// compaction and lookahead publication.
pub(crate) fn reductions(
    grammar: &PreparedGrammar,
    vocab: &Vocab,
    refs: &[ProdRef],
    stage: &'static str,
    budget: &Budget,
) -> Result<ReductionIdentities, CompileError> {
    Ok(build_profile(grammar, vocab, refs, stage, budget)?.reductions)
}

#[derive(Hash, PartialEq, Eq)]
enum CoreKey {
    Lr0(usize),
    Complete(usize, Vec<u32>),
}

#[derive(Hash, PartialEq, Eq)]
enum CohortItem {
    Grammar { reduction: u32, dot: usize, suffix: u32 },
    Entry(usize),
}

#[derive(Hash, PartialEq, Eq)]
enum CohortKey {
    Completion(u32),
    Continuation { domain: usize, items: Vec<u32> },
}

/// Once a step has been consumed, its contribution is recorded in the
/// reduction payload. The remaining steps still govern ordinary recognition.
pub(super) fn publication_cohorts(
    model: &Model<'_>,
    kernels: &[(usize, Vec<u32>)],
    completion_cores: &[u32],
    pure: &[bool],
    profile: Option<&Profile>,
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    let Some(profile) = profile else {
        return Ok(Vec::new());
    };
    let item_count = model.items.len();
    super::storage::<u32>(budget, item_count)?;
    budget.alloc("lr", item_count, 2 * size_of::<(CohortItem, u32)>())?;
    budget.alloc("lr", item_count, 2 * size_of::<((&Step, u32), u32)>())?;
    let mut observable = vec![0; item_count];
    let mut items = HashMap::new();
    let mut suffixes = HashMap::new();
    let mut suffix = 0;
    for (id, item) in model.items.iter().enumerate().rev() {
        budget.work("lr", 1)?;
        let key = if let Some(production) = model.production(item.production) {
            suffix = if let Some(step) = production.steps.get(item.dot) {
                for precedence in [&step.prec, &step.shift_prec] {
                    if let Prec::Name(name) = precedence {
                        budget.work("lr", name.len())?;
                    }
                }
                budget.work(
                    "lr",
                    step.alias.as_ref().map_or(0, |a| a.value.len())
                        + step.field.as_deref().map_or(0, str::len),
                )?;
                let next = u32::try_from(suffixes.len()).unwrap_or(u32::MAX - 1) + 1;
                *suffixes.entry((step, suffix)).or_insert(next)
            } else {
                0
            };
            CohortItem::Grammar {
                reduction: profile.reductions.context[item.production],
                dot: item.dot,
                suffix,
            }
        } else {
            CohortItem::Entry(id)
        };
        let next = u32::try_from(items.len()).unwrap_or(u32::MAX);
        observable[id] = *items.entry(key).or_insert(next);
    }
    super::storage::<u32>(budget, kernels.len())?;
    budget.alloc("lr", kernels.len(), 2 * size_of::<(CohortKey, u32)>())?;
    let mut cohorts = HashMap::new();
    kernels
        .iter()
        .enumerate()
        .map(|(i, (domain, kernel))| {
            let key = if pure[i] {
                CohortKey::Completion(completion_cores[i])
            } else {
                super::storage::<u32>(budget, kernel.len())?;
                super::sort_work(budget, kernel.len())?;
                let mut items: Vec<_> = kernel.iter().map(|&id| observable[id as usize]).collect();
                items.sort_unstable();
                items.dedup();
                CohortKey::Continuation { domain: *domain, items }
            };
            budget.work("lr", 1 + kernel.len())?;
            let next = u32::try_from(cohorts.len()).unwrap_or(u32::MAX);
            Ok(*cohorts.entry(key).or_insert(next))
        })
        .collect()
}

/// Map each LR(0) state (`0..closures.len()`) to its public completion core id
/// and whether it is a pure completion core (zero outgoing transitions).
pub(super) fn cores(
    model: &Model<'_>,
    kernels: &[(usize, Vec<u32>)],
    closures: &[Vec<u32>],
    profile: Option<&Profile>,
    budget: &Budget,
) -> Result<(Vec<u32>, Vec<bool>), CompileError> {
    let count = closures.len();
    super::storage::<u32>(budget, count)?;
    super::storage::<bool>(budget, count)?;
    let Some(profile) = profile else {
        let ids = (0..count)
            .map(|c| {
                u32::try_from(c).map_err(|_| CompileError::new("lr", "core id space exhausted"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok((ids, vec![false; count]));
    };
    let mut table: HashMap<CoreKey, u32> = HashMap::with_capacity(count);
    let mut public_core = Vec::with_capacity(count);
    let mut pure_completion = Vec::with_capacity(count);
    for (state, items) in closures.iter().enumerate() {
        budget.work("lr", 1 + items.len())?;
        let pure = !items.is_empty()
            && items
                .iter()
                .all(|&id| model.items[id as usize].next.is_none());
        pure_completion.push(pure);
        let key = if pure
            && items.iter().all(|&id| {
                let prod = model.items[id as usize].production;
                prod < profile.reductions.context.len() && !profile.units[prod]
            }) {
            let mut reduces: Vec<u32> = items
                .iter()
                .map(|&id| profile.reductions.context[model.items[id as usize].production])
                .collect();
            super::sort_work(budget, reduces.len())?;
            reduces.sort_unstable();
            reduces.dedup();
            CoreKey::Complete(kernels[state].0, reduces)
        } else {
            CoreKey::Lr0(state)
        };
        let next = table.len();
        let id = match table.entry(key) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let id = u32::try_from(next)
                    .map_err(|_| CompileError::new("lr", "public core id space exhausted"))?;
                entry.insert(id);
                id
            }
        };
        public_core.push(id);
    }
    Ok((public_core, pure_completion))
}
