//! Prepared grammar -> deterministic LR(1)-family automaton, with static
//! precedence, associativity and named precedences resolved at build time.
//! Cells left with more than one action are exactly the grammar's declared
//! conflicts; `crate::resolve` removes them without runtime forking.
//!
//! Kernels use compact dotted-item ids and bitset lookaheads. Same-core states
//! merge during construction only when kernel lookahead correlations are
//! preserved; the finished cells are then merged per core where they agree
//! (`minimize::merge`), which never creates a conflict. State numbers follow
//! a deterministic symbol-ordered BFS (classes keep their smallest member).
//!
//! Construction refuses END when merging same-core states; `twins` recovers the
//! pairs that refusal alone kept apart. Public observation states are merged
//! directly from caller-local lowered states (`minimize::public_merge`) before
//! execution compaction, keeping execution recovery states independent of
//! public numbering.
//!
//! Extras driver protocol: a self-target `Shift { extra: true }` consumes a
//! terminal extra without changing parser state. A non-self extra shift instead
//! enters a standalone nonterminal-extra entry WITHOUT consuming input. Save the
//! caller frame and re-lex in the entry mode; its ordinary reductions build the
//! extra root and its `Accept` returns that marked-extra root to the caller.
//! Re-lex at the unchanged position on return. Standalone roots have all-terminal
//! FOLLOW sets, including END. Entry domains remain separate from ordinary LR
//! states, and actual entry edges are checked never to be self-targets.

use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Sym};

mod bits;
mod conflicts;
mod construct;
mod danger;
mod minimize;
mod model;
mod public;
mod reserved;
mod twins;

pub(crate) use public::{external_symbol_ids, reductions as public_reductions, resolve_step_child};

/// One automaton action (internal symbols).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LrAction {
    /// Shift and go to `state`; `extra` marks shifting an extra token.
    Shift {
        /// Target state.
        state: u32,
        /// Shifting an extra.
        extra: bool,
    },
    /// Reduce by `Automaton::productions[production]`.
    Reduce {
        /// Production index.
        production: u32,
    },
    /// Accept the input, or return from a standalone extra-entry frame.
    Accept,
    /// Run a resolver-emitted deterministic decision (not emitted by `build`).
    Deferred {
        /// Index of the decision in the resolver tables.
        decision: u32,
    },
}

/// One automaton state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LrState {
    /// Terminal/external/end actions, sorted by symbol. More than one action
    /// only in a declared-conflict cell.
    pub actions: Vec<(Sym, Vec<LrAction>)>,
    /// Non-terminal gotos, sorted by symbol.
    pub gotos: Vec<(Sym, u32)>,
    /// Effective reserved keywords, even when absent from this state's actions.
    pub reserved: Vec<Sym>,
    /// Repetition-prefix shifts suppressed by deterministic reduction selection.
    /// Retained only for public grammar observations, never execution actions.
    pub repetition_shifts: Vec<(Sym, u32)>,
    /// Completed productions defeated by another reduction on this lookahead.
    /// They distinguish public states, but never become execution actions.
    pub suppressed_reductions: Vec<(Sym, u32)>,
    /// Lookaheads where a non-repetition shift was defeated by a reduction.
    /// Like `suppressed_reductions`, they distinguish public states without
    /// becoming part of their published actions.
    pub suppressed_shifts: Vec<Sym>,
}

/// Reference to a flat production: `variables[variable].productions[index]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProdRef {
    /// Variable index.
    pub variable: u16,
    /// Production index within the variable.
    pub index: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CohortLineage {
    pub parents: Vec<u32>,
    pub observations: Vec<u32>,
}

/// Caller-local observations and their split history, ready for assembly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PublicObservation {
    /// The observation graph starts at state 0 before publication.
    pub states: Vec<LrState>,
    pub(crate) lineage: CohortLineage,
}

/// Compact per-state compile-time `END` borrow provenance captured before LR
/// item cores (`LookItem`) are discarded.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct RawEndProvenance {
    /// True when at least one completed item in the LR state carries `END`
    /// in its native lookahead.
    pub has_native_end_reduce: bool,
    /// True when an active item (`dot > 0`) still has at least one unshifted
    /// terminal delimiter ahead of the dot.
    pub has_unshifted_mandatory_delim: bool,
    /// Sorted, deduplicated `PreparedGrammar` variable indices (`lhs`) of open
    /// active items (`0 < dot < rhs.len()`) in this state.
    pub enclosing_nonterminals: Vec<u16>,
}

/// The built automaton.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Automaton {
    /// States; state 0 is the start state.
    pub states: Vec<LrState>,
    /// Productions referenced by reduce actions.
    pub productions: Vec<ProdRef>,
    /// First resolver-only lexer-context state; `build` sets this to the state count.
    pub decision_base: u32,
    /// Distinct caller-local public observation states built before execution
    /// compaction (`minimize::public_merge`), independent of execution state
    /// numbering. Empty when built without a public vocabulary.
    pub public_observation: PublicObservation,
    /// Per internal terminal, a bit mask of terminals that cannot be added beside it.
    /// Used by lexer construction to share compatible token and separator prefixes.
    pub lexical_blockers: Vec<Vec<u64>>,
    /// Per internal token, other tokens that match its spelling or continue it.
    /// Public layout uses these facts to distinguish otherwise equal actions.
    #[doc(hidden)]
    pub lexical_reuse_rivals: Vec<Vec<usize>>,
    /// Whether `lexical_reuse_rivals` came from a complete union-DFA walk.
    #[doc(hidden)]
    pub lexical_rivals_bounded: bool,
    /// Compact per-state `END` borrow provenance aligned with `states[0..decision_base]`.
    #[doc(hidden)]
    pub raw_end_provenance: Vec<RawEndProvenance>,
}

impl Automaton {
    /// Cells with more than one action, as (state, symbol).
    #[must_use]
    pub fn conflict_cells(&self) -> Vec<(u32, Sym)> {
        let mut out = Vec::new();
        for (s, st) in self.states.iter().enumerate() {
            for (sym, acts) in &st.actions {
                if acts.len() > 1 {
                    // State ids fit u32: `minimize` refuses larger automata.
                    out.push((u32::try_from(s).unwrap_or(u32::MAX), *sym));
                }
            }
        }
        out
    }
}

/// Which same-core LR(1) states may merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeLaw {
    /// The reference's state-count law: construction admits a one-sided kernel
    /// lookahead that misses the item's downstream danger (`danger::Danger`),
    /// and the finished merge admits one-sided cells of any shape.
    Lookahead,
    /// No one-sided lookahead during construction (only equal kernel
    /// lookaheads merge) and only plain one-sided cells in the finished merge.
    /// The runtime-decision analysis (`crate::resolve`) explores reductions on
    /// every token, so reductions a merge adds on input one side rejected can
    /// form stationary cycles there; `crate::compile` rebuilds with this law
    /// when that analysis refuses.
    Exact,
}

/// Build the automaton under the compilation's shared resource permission.
///
/// # Errors
/// An undeclared conflict, invalid grammar, or exhausted compilation budget.
pub fn build(
    grammar: &PreparedGrammar,
    budget: &Budget,
    law: MergeLaw,
) -> Result<Automaton, CompileError> {
    build_with_vocab(grammar, None, budget, law)
}

pub(crate) fn build_with_vocab(
    grammar: &PreparedGrammar,
    vocab: Option<&crate::vocab::Vocab>,
    budget: &Budget,
    law: MergeLaw,
) -> Result<Automaton, CompileError> {
    budget.check("lr")?;
    let (mut merged, lexicon, public_observation) = construct::build(grammar, vocab, budget, law)?;
    let reuse_rivals = std::mem::take(&mut merged.lexical_reuse_rivals);
    let rivals_bounded = merged.lexical_rivals_bounded;
    let (mut automaton, _) = minimize::minimize(merged, budget)?;
    automaton.public_observation = public_observation;
    automaton.lexical_reuse_rivals = reuse_rivals;
    automaton.lexical_rivals_bounded = rivals_bounded;
    let count = grammar.tokens.len();
    budget.work("lr", count)?;
    if !grammar.separators.is_empty()
        || grammar
            .tokens
            .iter()
            .any(|t| t.immediate && t.from_string || t.literal_nul())
    {
        let words = count.div_ceil(64);
        storage::<Vec<u64>>(budget, count)?;
        storage::<u64>(budget, count.saturating_mul(words))?;
        budget.work("lr", count.saturating_mul(count))?;
        let mut blockers = vec![vec![0; words]; count];
        for (added, clashes) in lexicon.clash.iter().skip(1).take(count).enumerate() {
            for (existing, mask) in blockers.iter_mut().enumerate() {
                if clashes.contains(existing + 1) {
                    mask[added / 64] |= 1 << (added % 64);
                }
            }
        }
        automaton.lexical_blockers = blockers;
    }
    budget.check("lr")?;
    Ok(automaton)
}

// Requested storage includes replacement buffers; stdlib allocator bookkeeping
// remains a cooperative boundary, rather than a claim about measured RSS.
fn storage<T>(budget: &Budget, count: usize) -> Result<(), CompileError> {
    if count == 0 {
        return Ok(());
    }
    budget.alloc("lr", count, std::mem::size_of::<T>())?;
    budget.work("lr", count)
}

/// A formatted refusal about `subject`: the message is charged (subject plus a
/// fixed allowance) before it is formatted.
fn refuse(budget: &Budget, subject: &str, message: impl FnOnce(&str) -> String) -> CompileError {
    match storage::<u8>(budget, subject.len().saturating_add(128)) {
        Ok(()) => CompileError::new("lr", message(subject)),
        Err(exhausted) => exhausted,
    }
}

/// The extra capacity one push into a full buffer of `len` elements reserves
/// (doubling, at least four), charged; zero while there is room.
fn doubling<T>(len: usize, capacity: usize, budget: &Budget) -> Result<usize, CompileError> {
    if len < capacity {
        return Ok(0);
    }
    let capacity = capacity.saturating_mul(2).max(4);
    storage::<T>(budget, capacity)?;
    Ok(capacity - len)
}

/// Charge only the capacity growth of one push. For loops whose per-element
/// visit the caller already charged in one batched charge.
fn room<T>(values: &mut Vec<T>, budget: &Budget) -> Result<(), CompileError> {
    let extra = doubling::<T>(values.len(), values.capacity(), budget)?;
    values.reserve_exact(extra);
    Ok(())
}

/// Room for `extra` more elements in a reused scratch buffer: charges only
/// actual capacity growth (the new capacity), never a buffer that already fits.
fn reserve<T>(values: &mut Vec<T>, extra: usize, budget: &Budget) -> Result<(), CompileError> {
    let need = values.len().saturating_add(extra);
    if need > values.capacity() {
        storage::<T>(budget, need)?;
        values.reserve_exact(need - values.len());
    }
    Ok(())
}

fn grow<T>(values: &mut Vec<T>, budget: &Budget) -> Result<(), CompileError> {
    room(values, budget)?;
    budget.work("lr", 1)
}

fn enqueue<T>(
    values: &mut std::collections::VecDeque<T>,
    value: T,
    budget: &Budget,
) -> Result<(), CompileError> {
    let extra = doubling::<T>(values.len(), values.capacity(), budget)?;
    values.reserve_exact(extra);
    budget.work("lr", 1)?;
    values.push_back(value);
    Ok(())
}

fn sort_work(budget: &Budget, count: usize) -> Result<(), CompileError> {
    budget.check("lr")?;
    let depth = (usize::BITS - count.leading_zeros()) as usize;
    budget.work("lr", count.saturating_mul(depth))
}
