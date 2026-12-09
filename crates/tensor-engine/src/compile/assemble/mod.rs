//! The last compiler stage: validate stage boundaries, lower internal symbols
//! to the runtime table, minimize it, and publish the [`Language`].

mod end_cells;
mod minimize;
mod states;
mod subtypes;

use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Sym};
use crate::language::{ChildInfo, Language, ProductionInfo, SymbolId};
use crate::lexgen::LexBuild;
use crate::lr::{Automaton, LrAction};
use crate::parse::deferred::DeferredTables;
use crate::scan::ScannerConfig;
use crate::table::{Action, ParseState, ParseTable};
use crate::vocab::Vocab;
use std::collections::{BTreeMap, HashMap};

/// Assemble a complete language for the grammar source whose SHA-256 is
/// `grammar_digest`, under its caller's compilation permission.
///
/// # Errors
/// Inconsistent production references, symbols, states or lex mode counts, or
/// an exhausted compilation resource limit.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn assemble(
    prepared: &PreparedGrammar,
    vocab: Vocab,
    automaton: &Automaton,
    lex: LexBuild,
    scanner: ScannerConfig,
    mut deferred: DeferredTables,
    grammar_digest: [u8; 32],
    budget: &Budget,
) -> Result<Language, CompileError> {
    budget.work("assemble", 1)?;
    budget.alloc(
        "assemble",
        automaton.productions.len(),
        size_of::<ProductionInfo>(),
    )?;
    budget.alloc(
        "assemble",
        automaton.states.len(),
        2 * (size_of::<ParseState>() + size_of::<crate::table::StateIndex>()),
    )?;
    budget.alloc("assemble", vocab.symbols.len(), 64)?;
    budget.cells("assemble", automaton.productions.len())?;
    if lex.state_modes.len() != automaton.states.len() || automaton.states.is_empty() {
        return Err(error(
            "one lex mode per automaton state (including the start) is required",
        ));
    }
    let assembled = assemble_productions(prepared, &vocab, &automaton.productions, budget)?;
    remap_deferred(&mut deferred, &vocab, budget)?;
    budget.check("assemble")?;
    let mut table = build_parse_table(
        prepared,
        &vocab,
        automaton,
        &lex,
        &assembled.productions,
        deferred.len(),
        budget,
    )?;
    let source_count = if automaton.decision_base == 0 {
        automaton.states.len()
    } else {
        automaton.decision_base as usize
    };
    validate_recovery_symbols(&lex.recovery_symbols, vocab.symbols.len(), budget)?;
    // State zero can start a standalone extra on its first token, but is
    // not a normal grammar caller to which the completed extra can return.
    let mut public_states = states::freeze(
        &table,
        &deferred,
        &states::Rules {
            grammar: prepared,
            productions: &assembled.productions,
            refs: &automaton.productions,
            units: &assembled.unit_capabilities,
            observations: &automaton.states,
            public_observation: &automaton.public_observation,
            lexical_reuse_rivals: &automaton.lexical_reuse_rivals,
            vocab: &vocab,
        },
        source_count,
        &lex.recovery_symbols,
        budget,
    )?;
    let end_cell_plan = end_cells::compute(
        prepared,
        &table,
        &deferred,
        &public_states,
        &assembled.productions,
        &automaton.productions,
        &assembled.own_identity,
        &automaton.raw_end_provenance,
        budget,
    )?;
    let execution_map = minimize::minimize(
        &mut table,
        &mut deferred,
        &assembled.productions,
        &automaton.productions,
        &assembled.own_identity,
        &end_cell_plan.state_policy,
        budget,
    )?;
    public_states.origins = remap_origins(&public_states.origins, &execution_map, table.states.len());
    table.end_cells = end_cell_plan.cells;
    table.state_end_policy = end_cells::remap_policy(
        &end_cell_plan.state_policy,
        &execution_map,
        table.states.len(),
        budget,
    )?;
    table.layout_fallback = states::compute_layout_recovery_fallback(
        &table,
        &scanner,
        prepared.externals.len(),
        &vocab,
        budget,
    )?;
    // IndexRow::build retains at most four slots per key, plus a key scratch
    // vector; these upper-bound charges precede its bulk standard-library work.
    for state in &table.states {
        budget.work("assemble", state.actions.len() + state.gotos.len())?;
        budget.alloc("assemble", state.actions.len(), 40)?;
        budget.alloc("assemble", state.gotos.len(), 40)?;
    }
    let table = table.indexed();
    budget.check("assemble")?;
    let (supertypes, subtypes) = subtypes::build(prepared, &vocab, budget)?;
    budget.work(
        "assemble",
        vocab.symbols.len() + vocab.ids.len() + prepared.externals.len(),
    )?;
    budget.alloc("assemble", prepared.name.len(), 1)?;
    Ok(Language {
        name: prepared.name.clone(),
        grammar_digest,
        metadata: prepared.metadata,
        grammar_abi: None,
        symbols: vocab.symbols,
        fields: vocab.fields,
        supertypes,
        subtypes,
        public_symbols: vocab.public_symbols,
        lookup_symbols: vocab.lookup_symbols,
        grammar_visible: vocab.grammar_visible,
        productions: assembled.productions,
        table,
        public_states,
        lexer: lex.tables,
        scanner,
        deferred,
        queries: crate::langfile::QueryPacks::default(),
        derived: crate::language::Derived::default(),
    })
}

struct AssembledProductions {
    productions: Vec<ProductionInfo>,
    own_identity: Vec<bool>,
    unit_capabilities: Vec<bool>,
}

fn vocab_symbol(vocab: &Vocab, sym: Sym) -> Result<SymbolId, CompileError> {
    vocab
        .id(sym)
        .filter(|id| usize::from(*id) < vocab.symbols.len())
        .ok_or_else(|| error(format!("absent public symbol {sym:?}")))
}

fn assemble_productions(
    prepared: &PreparedGrammar,
    vocab: &Vocab,
    refs: &[crate::lr::ProdRef],
    budget: &Budget,
) -> Result<AssembledProductions, CompileError> {
    let carriers = crate::resolve::field_carriers(prepared, "assemble", budget)?;
    let mut own_identity = Vec::with_capacity(refs.len());
    budget.alloc("assemble", refs.len(), size_of::<bool>())?;
    let mut unit_capabilities = Vec::with_capacity(refs.len());
    let mut productions = Vec::with_capacity(refs.len());
    budget.work("assemble", vocab.symbols.len())?;
    budget.alloc("assemble", vocab.symbols.len(), size_of::<bool>())?;
    let mut observable: Vec<bool> = vocab.symbols.iter().map(|symbol| symbol.visible).collect();
    for reference in refs {
        budget.work("assemble", 1)?;
        let variable = prepared
            .variables
            .get(usize::from(reference.variable))
            .ok_or_else(|| error(format!("absent production variable {}", reference.variable)))?;
        let production = variable
            .productions
            .get(usize::from(reference.index))
            .ok_or_else(|| {
                error(format!(
                    "absent production {}:{}",
                    variable.name, reference.index
                ))
            })?;
        budget.alloc(
            "assemble",
            production.steps.len(),
            size_of::<ChildInfo>() + size_of::<SymbolId>(),
        )?;
        budget.cells("assemble", production.steps.len())?;
        let mut children = Vec::with_capacity(production.steps.len());
        let mut rhs = Vec::with_capacity(production.steps.len());
        for step in &production.steps {
            budget.work("assemble", 1)?;
            let original = vocab_symbol(vocab, step.symbol)?;
            rhs.push(original);
            let (alias, field) = crate::lr::resolve_step_child(
                step,
                original,
                vocab,
                &mut observable,
                "assemble",
                budget,
            )?;
            children.push(ChildInfo { alias, field });
        }
        let _ = u16::try_from(children.len())
            .map_err(|_| error("production exceeds u16 child count"))?;
        let owns_fields = crate::resolve::inherits_fields(production, &carriers);
        own_identity.push(owns_fields);
        // Hidden helpers and non-supertype hidden rules are transparent units;
        // a simple alias that keeps the child's own symbol id renames nothing.
        let transparent = match variable.visibility {
            crate::grammar::Visibility::Auxiliary => true,
            crate::grammar::Visibility::Hidden => {
                budget.work("assemble", prepared.supertypes.len())?;
                !prepared
                    .supertypes
                    .contains(&Sym::non_terminal(reference.variable))
            }
            _ => false,
        };
        unit_capabilities.push(
            transparent
                && !owns_fields
                && production.dynamic_prec == 0
                && matches!(
                    (children.as_slice(), rhs.as_slice()),
                    ([ChildInfo { alias, field: 0 }], [child])
                        if alias.is_none_or(|alias| alias == *child)
                ),
        );
        productions.push(ProductionInfo {
            lhs: vocab_symbol(vocab, Sym::non_terminal(reference.variable))?,
            dynamic_precedence: production.dynamic_prec,
            children: children.into(),
            rhs: rhs.into(),
        });
    }
    budget.work("assemble", productions.len())?;
    for (capability, production) in unit_capabilities.iter_mut().zip(&productions) {
        *capability &= !observable[usize::from(production.lhs)];
    }
    Ok(AssembledProductions {
        productions,
        own_identity,
        unit_capabilities,
    })
}

fn remap_deferred(
    deferred: &mut DeferredTables,
    vocab: &Vocab,
    budget: &Budget,
) -> Result<(), CompileError> {
    budget.alloc("assemble", deferred.symbols.len(), size_of::<SymbolId>())?;
    budget.work("assemble", deferred.symbols.len())?;
    for plan in &deferred.plans {
        budget.work("assemble", 1)?;
        for node in &plan.nodes {
            budget.work("assemble", node.edges.len())?;
            // Stable sort may retain a scratch array of edges, without cloning
            // their separately allocated cursor/token buffers.
            budget.alloc(
                "assemble",
                node.edges.len(),
                size_of::<crate::parse::deferred::DecisionEdge>(),
            )?;
            for edge in &node.edges {
                budget.work("assemble", edge.tokens.len())?;
            }
        }
    }
    deferred.remap_symbols(|sym| vocab.id(sym))
}

fn translate_state_actions(
    state: &crate::lr::LrState,
    vocab: &Vocab,
    automaton: &Automaton,
    productions: &[ProductionInfo],
    deferred_len: usize,
    budget: &Budget,
) -> Result<BTreeMap<SymbolId, Vec<Action>>, CompileError> {
    let mut actions: BTreeMap<SymbolId, Vec<Action>> = BTreeMap::new();
    for (symbol, cell) in &state.actions {
        budget.work("assemble", cell.len())?;
        budget.alloc("assemble", cell.len(), 2 * size_of::<Action>())?;
        let row = actions.entry(vocab_symbol(vocab, *symbol)?).or_default();
        for action in cell {
            let action = match action {
                LrAction::Shift { state, extra } => {
                    check_state(*state, automaton)?;
                    Action::Shift {
                        state: *state,
                        extra: *extra,
                    }
                }
                LrAction::Reduce { production } => {
                    let info = productions.get(*production as usize).ok_or_else(|| {
                        error(format!("absent reduce production {production}"))
                    })?;
                    let child_count = u16::try_from(info.children.len())
                        .map_err(|_| error("production exceeds u16 child count"))?;
                    Action::Reduce {
                        production: *production,
                        child_count,
                    }
                }
                LrAction::Accept => Action::Accept,
                LrAction::Deferred { decision } => {
                    if (*decision as usize) >= deferred_len {
                        return Err(error(format!("absent deferred decision {decision}")));
                    }
                    Action::Deferred {
                        decision: *decision,
                    }
                }
            };
            if !row.contains(&action) {
                row.push(action);
            }
        }
    }
    Ok(actions)
}

fn translate_state_gotos(
    state: &crate::lr::LrState,
    index: usize,
    vocab: &Vocab,
    automaton: &Automaton,
) -> Result<BTreeMap<SymbolId, u32>, CompileError> {
    let mut gotos = BTreeMap::new();
    for (symbol, target) in &state.gotos {
        check_state(*target, automaton)?;
        let symbol = vocab_symbol(vocab, *symbol)?;
        if gotos
            .insert(symbol, *target)
            .is_some_and(|previous| previous != *target)
        {
            return Err(error(format!(
                "inconsistent goto in state {index} for {symbol}"
            )));
        }
    }
    Ok(gotos)
}

fn intern_external_mode(
    external_ids: &[SymbolId],
    actions: &BTreeMap<SymbolId, Vec<Action>>,
    external_sets: &mut HashMap<Vec<bool>, u16>,
    external_valid: &mut Vec<Box<[bool]>>,
    budget: &Budget,
) -> Result<u16, CompileError> {
    budget.work("assemble", external_ids.len())?;
    budget.alloc("assemble", external_ids.len(), 2)?;
    let valid: Vec<bool> = external_ids
        .iter()
        .map(|symbol| actions.get(symbol).is_some_and(|cell| !cell.is_empty()))
        .collect();
    if let Some(&mode) = external_sets.get(&valid) {
        return Ok(mode);
    }
    let mode = u16::try_from(external_valid.len())
        .map_err(|_| error("external validity modes exceed u16"))?;
    budget.alloc("assemble", 2, size_of::<Vec<bool>>() + 32)?;
    external_valid.push(valid.clone().into_boxed_slice());
    external_sets.insert(valid, mode);
    Ok(mode)
}

fn build_parse_table(
    prepared: &PreparedGrammar,
    vocab: &Vocab,
    automaton: &Automaton,
    lex: &LexBuild,
    productions: &[ProductionInfo],
    deferred_len: usize,
    budget: &Budget,
) -> Result<ParseTable, CompileError> {
    let external_ids =
        crate::lr::external_symbol_ids(prepared.externals.len(), vocab, "assemble", budget)?;
    let mut table = ParseTable::default();
    let mut external_sets: HashMap<Vec<bool>, u16> = HashMap::new();
    for (index, state) in automaton.states.iter().enumerate() {
        budget.work("assemble", state.actions.len() + state.gotos.len() + 1)?;
        budget.alloc("assemble", state.actions.len(), 96)?;
        budget.alloc("assemble", state.gotos.len(), 80)?;
        budget.cells("assemble", state.actions.len() + state.gotos.len())?;
        let actions =
            translate_state_actions(state, vocab, automaton, productions, deferred_len, budget)?;
        let gotos = translate_state_gotos(state, index, vocab, automaton)?;
        let external_mode = intern_external_mode(
            &external_ids,
            &actions,
            &mut external_sets,
            &mut table.external_valid,
            budget,
        )?;
        table.states.push(ParseState {
            actions: actions
                .into_iter()
                .map(|(sym, cell)| (sym, cell.into_boxed_slice()))
                .collect(),
            gotos: gotos.into_iter().collect(),
            lex_mode: lex.state_modes[index],
            external_mode,
        });
    }
    Ok(table)
}

fn validate_recovery_symbols(
    recovery_symbols: &[SymbolId],
    vocab_len: usize,
    budget: &Budget,
) -> Result<(), CompileError> {
    budget.work("assemble", recovery_symbols.len())?;
    if recovery_symbols.windows(2).any(|pair| pair[0] >= pair[1])
        || recovery_symbols
            .iter()
            .any(|&symbol| usize::from(symbol) >= vocab_len)
    {
        return Err(error("noncanonical recovery symbol set"));
    }
    Ok(())
}

fn remap_origins(
    origins: &[crate::states::PublicState],
    execution_map: &[u32],
    state_count: usize,
) -> Vec<crate::states::PublicState> {
    let mut mapped = vec![crate::states::PublicState::INVALID; state_count];
    for (old, &new) in execution_map.iter().enumerate() {
        if mapped[new as usize] == crate::states::PublicState::INVALID {
            mapped[new as usize] = origins[old];
        }
    }
    mapped
}

fn error(detail: impl Into<String>) -> CompileError {
    CompileError::new("assemble", detail)
}

fn check_state(state: u32, automaton: &Automaton) -> Result<(), CompileError> {
    if (state as usize) < automaton.states.len() {
        Ok(())
    } else {
        Err(error(format!("absent target state {state}")))
    }
}
