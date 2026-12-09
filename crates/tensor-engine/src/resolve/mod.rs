//! Declared conflicts without runtime parser forking.
//!
//! First prove bounded lookahead (at most three tokens); otherwise compile a
//! bounded finite subset of continuations into one deterministic decision DFA.
//! Equivalent continuations compare their *summed* dynamic precedence. The
//! runtime executes only that DFA and then the winning action, building one tree.
//!
//! Joined products can call exact recursive grammar-wrapper recognizers. Their
//! input-sized endpoint index makes nested shared interiors linear to probe; one
//! compiled-id return stack replaces unbounded concrete continuation enumeration.
//! Unproved covers and caller-dependent ties still name the exact refused cell.

mod continuation;
mod lexical;

pub(crate) use continuation::{field_carriers, inherits_fields};

use std::collections::{BTreeMap, VecDeque};

use crate::compile::control::Budget;
use crate::compile::{CompileError, CompileErrorKind};
use crate::grammar::{PreparedGrammar, Sym, SymKind};
use crate::lr::{Automaton, LrAction, LrState, MergeLaw};
use crate::parse::deferred::{
    DecisionEdge, DecisionNode, DecisionPlan, DecisionProbe, DecisionSummary, DeferredTables,
    MAX_DECISION_REGISTERS, Mechanism, RecognizerStart,
};
use crate::table::Action;

fn symbol_name(grammar: &PreparedGrammar, symbol: Sym) -> &str {
    match symbol.kind {
        SymKind::End => "<end>",
        SymKind::Terminal => grammar
            .tokens
            .get(usize::from(symbol.index))
            .map_or("<token?>", |t| &t.name),
        SymKind::External => grammar
            .externals
            .get(usize::from(symbol.index))
            .map_or("<external?>", |t| &t.name),
        SymKind::NonTerminal => grammar
            .variables
            .get(usize::from(symbol.index))
            .map_or("<variable?>", |t| &t.name),
    }
}

fn action(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    action: LrAction,
) -> Result<Action, CompileError> {
    match action {
        LrAction::Shift { state, extra } => Ok(Action::Shift { state, extra }),
        LrAction::Accept => Ok(Action::Accept),
        LrAction::Reduce { production } => {
            let reference = automaton
                .productions
                .get(production as usize)
                .ok_or_else(|| {
                    CompileError::new("resolve", format!("missing production {production}"))
                })?;
            let steps = grammar
                .variables
                .get(usize::from(reference.variable))
                .and_then(|v| v.productions.get(usize::from(reference.index)))
                .map(|p| p.steps.len())
                .ok_or_else(|| CompileError::new("resolve", "missing production steps"))?;
            let child_count = u16::try_from(steps)
                .map_err(|_| CompileError::new("resolve", "production exceeds u16 children"))?;
            Ok(Action::Reduce {
                production,
                child_count,
            })
        }
        LrAction::Deferred { decision } => Err(CompileError::new(
            "resolve",
            format!("already deferred decision {decision}"),
        )),
    }
}

fn retain<T>(budget: &Budget, count: usize) -> Result<(), CompileError> {
    budget.work("resolve", count)?;
    budget.alloc(
        "resolve",
        count,
        std::mem::size_of::<T>() + 3 * std::mem::size_of::<usize>(),
    )?;
    budget.cells("resolve", count)
}

fn lookup<'a, T>(
    row: &'a [(Sym, T)],
    symbol: Sym,
    budget: &Budget,
) -> Result<Option<&'a T>, CompileError> {
    budget.work(
        "resolve",
        1 + usize::BITS as usize - row.len().leading_zeros() as usize,
    )?;
    Ok(row
        .binary_search_by_key(&symbol, |entry| entry.0)
        .ok()
        .map(|i| &row[i].1))
}

/// Build the LR automaton and remove every multi-action cell from it.
///
/// Construction-time merging may add reductions on input one side rejected;
/// the runtime-decision analysis explores every token and can refuse those
/// as stationary cycles (Rust). An unsupported resolution is retried once on
/// the exactly merged automaton, charged to the same budget.
///
/// # Errors
/// An LR refusal, or the refusal of [`resolve`] on the exact automaton.
pub fn build(
    grammar: &PreparedGrammar,
    budget: &Budget,
) -> Result<(Automaton, DeferredTables), CompileError> {
    let automaton = crate::lr::build(grammar, budget, MergeLaw::Lookahead)?;
    match resolve(grammar, automaton, budget) {
        Err(error) if error.kind == CompileErrorKind::Unsupported && error.stage == "resolve" => {
            resolve(
                grammar,
                crate::lr::build(grammar, budget, MergeLaw::Exact)?,
                budget,
            )
        }
        result => result,
    }
}

pub(crate) fn build_with_vocab(
    grammar: &PreparedGrammar,
    vocab: &crate::vocab::Vocab,
    budget: &Budget,
) -> Result<(Automaton, DeferredTables), CompileError> {
    let mut automaton =
        crate::lr::build_with_vocab(grammar, Some(vocab), budget, MergeLaw::Lookahead)?;
    let public_observation = std::mem::take(&mut automaton.public_observation);
    match resolve(grammar, automaton, budget) {
        Ok((mut automaton, deferred)) => {
            automaton.public_observation = public_observation;
            Ok((automaton, deferred))
        }
        Err(error) if error.kind == CompileErrorKind::Unsupported && error.stage == "resolve" => {
            let (mut automaton, deferred) = resolve(
                grammar,
                crate::lr::build_with_vocab(grammar, None, budget, MergeLaw::Exact)?,
                budget,
            )?;
            automaton.public_observation = public_observation;
            Ok((automaton, deferred))
        }
        Err(error) => Err(error),
    }
}

/// Remove every multi-action cell, emitting runtime deferred-decision data.
///
/// Decision-only states appended after `decision_base` obtain a candidate's own
/// lexer/external mode; only identical modes share a probe. They are never parser
/// states and no real shift/goto targets them. All analysis uses the original
/// automaton, before any source cell is replaced by a singleton `Deferred`.
///
/// Continuation visits, configuration references and copied stack entries are
/// charged to `budget`. Exhaustion refuses compilation; it never truncates a
/// continuation or chooses a different action.
///
/// # Errors
/// An unsupported or unproved cell, named by state, lookahead and alternatives,
/// or the sticky resource refusal of `budget`.
pub fn resolve(
    grammar: &PreparedGrammar,
    mut automaton: Automaton,
    budget: &Budget,
) -> Result<(Automaton, DeferredTables), CompileError> {
    budget.check("resolve")?;
    let cells = conflict_cells(&automaton, budget)?;
    if cells.is_empty() {
        return Ok((automaton, DeferredTables::default()));
    }
    let plans = prove(grammar, &automaton, &cells, budget)?;
    let tables = emit(grammar, &mut automaton, cells, plans, budget)?;
    budget.check("resolve")?;
    Ok((automaton, tables))
}

fn conflict_cells(automaton: &Automaton, budget: &Budget) -> Result<Vec<(u32, Sym)>, CompileError> {
    let mut cells = Vec::new();
    for (state, row) in automaton.states.iter().enumerate() {
        for (symbol, actions) in &row.actions {
            budget.work("resolve", actions.len().max(1))?;
            if actions.len() > 1 {
                retain::<(u32, Sym)>(budget, 1)?;
                let state = u32::try_from(state)
                    .map_err(|_| CompileError::new("resolve", "too many LR states"))?;
                cells.push((state, *symbol));
            }
        }
    }
    Ok(cells)
}

/// One proved cell: its decision machine, its actions in reference version
/// order, and the recognizer ranks when the finite proof fell back.
struct Plan {
    machine: continuation::Machine,
    actions: Vec<Action>,
    ranks: Option<Vec<Option<(u16, u16)>>>,
}

fn prove(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    cells: &[(u32, Sym)],
    budget: &Budget,
) -> Result<Vec<Plan>, CompileError> {
    let analysis = continuation::Analysis::new(grammar, automaton, budget)?;
    let finite_empty = finite_empty_derivations(grammar, budget)?;
    let mut plans = Vec::new();
    for &(state, symbol) in cells {
        // A refusal inside a cell names the cell, so the cheapest fix is visible.
        let at = |mut error: CompileError| {
            error.detail = format!(
                "state {state}, lookahead {:?}: {}",
                symbol_name(grammar, symbol),
                error.detail
            );
            error
        };
        let actions = automaton
            .states
            .get(state as usize)
            .map(|s| lookup(&s.actions, symbol, budget))
            .transpose()?
            .flatten()
            .ok_or_else(|| CompileError::new("resolve", "conflict cell disappeared"))?;
        if actions.len() > MAX_DECISION_REGISTERS {
            return Err(CompileError::new(
                "resolve",
                format!(
                    "state {state}, lookahead {symbol:?}, actions {actions:?}: cell exceeds {MAX_DECISION_REGISTERS} recognizers"
                ),
            ));
        }
        // Cells inside nonterminal extras are proved like any other cell: the
        // extra is parsed by the same LR machine from its own entry state and
        // its Accept ends the reading (see `continuation::Analysis::act`).
        // OCaml oracle: `f [@attr ...] 1` keeps the attribute node inside
        // application_expression, so the extra's own conflicts must resolve.
        let proof = analysis.compile(state, symbol, actions);
        // Optional proof failures may select a recognizer, but never erase a
        // shared accounting refusal swallowed by an optimization's Option API.
        budget.check("resolve").map_err(at)?;
        let (machine, ranks) = match proof {
            Ok(machine) => (machine, None),
            Err(reason) if reason.recognizer_fallback() && finite_empty => {
                retain::<Option<(u16, u16)>>(budget, actions.len())?;
                // Readings rank by reference parse version, exactly as in the
                // finite product (`continuation::Analysis::versions`).
                let versions = analysis.versions(state, symbol, actions);
                budget.check("resolve").map_err(at)?;
                let ranks = actions
                    .iter()
                    .zip(&versions)
                    .map(|(a, &v)| matches!(a, LrAction::Reduce { .. }).then_some((v, 0)))
                    .collect();
                let machine = continuation::Machine {
                    nodes: Vec::new(),
                    versions,
                    summary: DecisionSummary {
                        mechanism: Mechanism::Recognizers,
                        states: 0,
                        dynamic_ties: false,
                        rule_order_ties: false,
                    },
                };
                (machine, Some(ranks))
            }
            Err(reason) => {
                return Err(CompileError::new(
                    "resolve",
                    format!(
                        "state {state}, lookahead {:?} ({symbol:?}), actions {actions:?}: {reason}",
                        symbol_name(grammar, symbol)
                    ),
                ));
            }
        };
        retain::<Action>(budget, actions.len())?;
        let actions = actions
            .iter()
            .map(|&a| action(grammar, automaton, a))
            .collect::<Result<Vec<_>, _>>()?;
        let plan = order(machine, &actions, ranks, budget)?;
        retain::<Plan>(budget, 1)?;
        plans.push(plan);
    }
    Ok(plans)
}

// Plans list their actions in reference version order, so action 0 is the one
// keeping its reading's version slot: a recognizer that meets this cell nested
// inside another reading can tell whether that reading moved to a newer slot
// (`versions` module doc).
fn order(
    mut machine: continuation::Machine,
    actions: &[Action],
    ranks: Option<Vec<Option<(u16, u16)>>>,
    budget: &Budget,
) -> Result<Plan, CompileError> {
    retain::<usize>(budget, actions.len().saturating_mul(2))?;
    let mut order = (0..actions.len()).collect::<Vec<_>>();
    order.sort_by_key(|&i| (machine.versions.get(i).copied().unwrap_or(u16::MAX), i));
    let mut inverse = vec![0u16; order.len()];
    for (to, &from) in order.iter().enumerate() {
        inverse[from] = u16::try_from(to)
            .map_err(|_| CompileError::new("resolve", "too many conflict actions"))?;
    }
    for node in &mut machine.nodes {
        if let Some(winner) = node.winner {
            node.winner = inverse.get(usize::from(winner)).copied();
        }
    }
    Ok(Plan {
        actions: order.iter().map(|&i| actions[i]).collect(),
        ranks: ranks.map(|ranks| {
            order
                .iter()
                .map(|&i| ranks.get(i).copied().flatten())
                .collect()
        }),
        machine,
    })
}

// Preserve the ordinary extra protocol in decision lexer contexts too: self
// shifts skip lexical extras; nonself shifts enter the same standalone extra
// recognizer that the driver's buffered probe already understands.
fn extra_entries(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    budget: &Budget,
) -> Result<BTreeMap<Sym, Option<u32>>, CompileError> {
    let mut extras = BTreeMap::new();
    for (source, row) in automaton.states.iter().enumerate() {
        for (symbol, actions) in &row.actions {
            for action in actions {
                budget.work("resolve", 1)?;
                if let LrAction::Shift {
                    state: target,
                    extra: true,
                } = *action
                {
                    let entry = (target as usize != source).then_some(target);
                    if extras
                        .get(symbol)
                        .is_some_and(|previous| *previous != entry)
                    {
                        return Err(CompileError::new(
                            "resolve",
                            format!(
                                "state {source}, lookahead {:?} ({symbol:?}), actions {actions:?}: inconsistent extra entry contexts",
                                symbol_name(grammar, *symbol)
                            ),
                        ));
                    }
                    retain::<(Sym, Option<u32>)>(budget, 1)?;
                    extras.insert(*symbol, entry);
                }
            }
        }
    }
    Ok(extras)
}

/// Decision-token ids, shared by every plan's edges and recognizer starts.
#[derive(Default)]
struct Symbols {
    ids: BTreeMap<Sym, u16>,
    list: Vec<Sym>,
}

impl Symbols {
    fn intern(&mut self, symbol: Sym, budget: &Budget) -> Result<u16, CompileError> {
        if let Some(&id) = self.ids.get(&symbol) {
            return Ok(id);
        }
        let id = u16::try_from(self.list.len())
            .map_err(|_| CompileError::new("resolve", "too many decision symbols"))?;
        retain::<(Sym, u16)>(budget, 1)?;
        retain::<Sym>(budget, 1)?;
        self.ids.insert(symbol, id);
        self.list.push(symbol);
        Ok(id)
    }
}

#[allow(clippy::too_many_lines)]
fn emit(
    grammar: &PreparedGrammar,
    automaton: &mut Automaton,
    cells: Vec<(u32, Sym)>,
    plans: Vec<Plan>,
    budget: &Budget,
) -> Result<DeferredTables, CompileError> {
    let mut tables = DeferredTables::default();
    let mut symbols = Symbols::default();
    automaton.decision_base = u32::try_from(automaton.states.len())
        .map_err(|_| CompileError::new("resolve", "too many LR states"))?;
    let extras = extra_entries(grammar, automaton, budget)?;
    for (((state, symbol), plan), decision) in cells.into_iter().zip(plans).zip(0u32..) {
        let mut nodes = Vec::new();
        for node in plan.machine.nodes {
            retain::<DecisionNode>(budget, 1)?;
            let mut edges = Vec::new();
            let probe_state = if node.winner.is_none() {
                u32::try_from(automaton.states.len())
                    .map_err(|_| CompileError::new("resolve", "too many decision states"))?
            } else {
                u32::MAX
            };
            let mut probe_actions = Vec::new();
            for symbol in node.alphabet {
                retain::<(Sym, Vec<LrAction>)>(budget, 1)?;
                retain::<LrAction>(budget, 1)?;
                probe_actions.push((
                    symbol,
                    vec![LrAction::Shift {
                        state: probe_state,
                        extra: false,
                    }],
                ));
            }
            for edge in node.edges {
                retain::<DecisionEdge>(budget, 1)?;
                retain::<Option<u16>>(budget, 1)?;
                let token = edge
                    .token
                    .map(|symbol| symbols.intern(symbol, budget))
                    .transpose()?;
                edges.push(DecisionEdge {
                    tokens: vec![token],
                    reuse: edge.reuse,
                    target: edge.target,
                    cursors: edge.cursors,
                    group: edge.group,
                });
            }
            if node.winner.is_none() {
                for (&extra, &entry) in &extras {
                    if !probe_actions.iter().any(|e| e.0 == extra) {
                        retain::<(Sym, Vec<LrAction>)>(budget, 1)?;
                        retain::<LrAction>(budget, 1)?;
                        probe_actions.push((
                            extra,
                            vec![LrAction::Shift {
                                state: entry.unwrap_or(probe_state),
                                extra: true,
                            }],
                        ));
                    }
                }
                probe_actions.sort_unstable_by_key(|e| e.0);
                retain::<LrState>(budget, 1)?;
                automaton.states.push(LrState {
                    actions: probe_actions,
                    gotos: Vec::new(),
                    reserved: node.reserved,
                    repetition_shifts: Vec::new(),
                    suppressed_reductions: Vec::new(),
                    suppressed_shifts: Vec::new(),
                });
            }
            edges.sort_by(|a, b| (&a.tokens, a.reuse).cmp(&(&b.tokens, b.reuse)));
            if node.winner.is_none() {
                retain::<DecisionProbe>(budget, 1)?;
            }
            nodes.push(DecisionNode {
                probes: if node.winner.is_none() {
                    vec![DecisionProbe {
                        state: probe_state,
                        cursor: node.cursor,
                    }]
                } else {
                    Vec::new()
                },
                edges,
                winner: node.winner,
            });
        }
        let recognizer = match plan.ranks {
            Some(ranks) => Some(RecognizerStart {
                state,
                token: symbols.intern(symbol, budget)?,
                ranks,
            }),
            None => None,
        };
        retain::<DecisionPlan>(budget, 1)?;
        tables.plans.push(DecisionPlan {
            actions: plan.actions,
            nodes,
            summary: plan.machine.summary,
            recognizer,
        });
        let cell = automaton
            .states
            .get_mut(state as usize)
            .and_then(|s| s.actions.iter_mut().find(|e| e.0 == symbol))
            .ok_or_else(|| {
                CompileError::new("resolve", "conflict cell disappeared during emission")
            })?;
        retain::<LrAction>(budget, 1)?;
        cell.1 = vec![LrAction::Deferred { decision }];
    }
    tables.symbols = symbols.list;
    Ok(tables)
}

// Nullable dependency cycles would permit an ever-growing stack without a
// probe, outside Brent's finite configuration premise. No work-fuel workaround.
fn finite_empty_derivations(
    grammar: &PreparedGrammar,
    budget: &Budget,
) -> Result<bool, CompileError> {
    retain::<bool>(budget, grammar.variables.len())?;
    let mut nullable = vec![false; grammar.variables.len()];
    loop {
        let mut changed = false;
        for (id, variable) in grammar.variables.iter().enumerate() {
            for production in &variable.productions {
                budget.work("resolve", production.steps.len().max(1))?;
            }
            if !nullable[id]
                && variable.productions.iter().any(|p| {
                    p.steps.iter().all(|s| {
                        s.symbol.kind == SymKind::NonTerminal
                            && nullable[usize::from(s.symbol.index)]
                    })
                })
            {
                nullable[id] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    retain::<Vec<usize>>(budget, nullable.len())?;
    retain::<usize>(budget, nullable.len())?;
    let mut edges = vec![Vec::new(); nullable.len()];
    let mut incoming = vec![0usize; nullable.len()];
    for (id, variable) in grammar.variables.iter().enumerate() {
        for p in &variable.productions {
            budget.work("resolve", p.steps.len().max(1))?;
            if p.steps.iter().all(|s| {
                s.symbol.kind == SymKind::NonTerminal && nullable[usize::from(s.symbol.index)]
            }) {
                for s in &p.steps {
                    let target = usize::from(s.symbol.index);
                    retain::<usize>(budget, 1)?;
                    edges[id].push(target);
                    incoming[target] += 1;
                }
            }
        }
    }
    retain::<usize>(budget, incoming.len())?;
    let mut work = incoming
        .iter()
        .enumerate()
        .filter(|e| *e.1 == 0)
        .map(|e| e.0)
        .collect::<VecDeque<_>>();
    let mut count = 0;
    while let Some(id) = work.pop_front() {
        count += 1;
        for &target in &edges[id] {
            budget.work("resolve", 1)?;
            incoming[target] -= 1;
            if incoming[target] == 0 {
                retain::<usize>(budget, 1)?;
                work.push_back(target);
            }
        }
    }
    Ok(count == nullable.len())
}
