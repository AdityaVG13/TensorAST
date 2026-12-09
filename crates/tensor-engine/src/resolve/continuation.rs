//! Compile-time-only continuation subsets. No configuration survives into the
//! language file. Unknown stack prefixes are expanded through *symbol-labelled*
//! reverse LR edges; this is an over-approximation, so failure can only refuse a
//! proof, never manufacture a winner. Histories prevent mixing distinct callers.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PreparedGrammar, Production, Sym};
use crate::lr::{Automaton, LrAction, ProdRef};
use crate::parse::deferred::version_law::{self, Slot};
use crate::parse::deferred::{
    DecisionSummary, Handle, MAX_DECISION_REGISTERS, Mechanism, compare_handles,
};

mod balanced;
mod callers;
mod product;
mod sequence;
mod versions;

use sequence::Sequence;
pub(crate) use versions::{field_carriers, inherits_fields};

// Resource limits are explicit proof refusals, never truncated state sets. Caller
// paths are deduplicated before the limit: Python's ordinary call sites exceed
// the old 128-path ceiling even though their labelled reverse graph is finite.
// A construction-cost gate, not a language limit: larger products use the
// bounded-action recognizer fallback instead of expanding the language file indefinitely.
const MAX_NODES: usize = 512;
const MAX_CONFIGS: usize = 8192;
const MAX_STACK: usize = 128;
const MAX_CLOSURE: usize = 131_072;
const MAX_PRODUCT_WORK: usize = 1_048_576;
const MAX_FAILED_PRODUCTS: usize = 1024;
// Stop paying repeatedly for discarded finite constructions. This controls an
// optional strategy, not accepted readings: remaining cells retain their own
// exact caller-aware recognizers under the ordinary admission gate.
const MAX_FAILED_PRODUCT_WORK: usize = 16_777_216;
// Version ordering for recognizer fallback cells re-seeds a cell whose product
// already failed. Each attempt and their sum are bounded separately; past
// either bound the cell degrades to production order. Unbounded, these seeds
// drew the shared resolver budget dry on 15 roster grammars (2026-11-05).
const MAX_VERSION_WORK: usize = 65_536;
// Swift's `case let n as Int` cell is seeded after ~78M of earlier seeds; at
// 256M zig's seeds retained ~200M scratch cells, past the default table-cell
// limit (refused), with no observable change. 96M keeps both.
const MAX_TOTAL_VERSION_WORK: usize = 100_663_296;

// A finite product can prove different winners for different abstract callers
// without identifying the driver's caller. Preserve that distinction until the
// existing recognizer receives the complete real stack; it is not a tie rule.
const CALLER_CONTEXT_REQUIRED: &str = "caller-dependent winners require exact caller recognizers";

/// Why a finite proof was refused. Only the variant routes the cell; the text
/// is the compile error's detail.
#[derive(Clone, Debug)]
pub(super) enum Refusal {
    /// A construction bound of the optional finite product: the exact
    /// caller-aware recognizer still decides the cell.
    Bound(String),
    /// Winners differ by abstract caller (`CALLER_CONTEXT_REQUIRED`).
    CallerContext,
    /// Equivalent readings whose order depends on context: no fallback.
    MixedTie,
    /// A shared compile-resource refusal.
    Resource(CompileError),
    /// An unsupported grammar fact or inconsistent input: no fallback.
    Unproved(String),
}

impl Refusal {
    fn bound(detail: impl Into<String>) -> Self {
        Self::Bound(detail.into())
    }

    /// Whether the exact runtime recognizers may decide the cell instead.
    pub(super) fn recognizer_fallback(&self) -> bool {
        matches!(self, Self::Bound(_) | Self::CallerContext)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bound(detail) | Self::Unproved(detail) => f.write_str(detail),
            Self::CallerContext => f.write_str(CALLER_CONTEXT_REQUIRED),
            Self::MixedTie => {
                f.write_str("true tie has context-dependent or unpinned mixed-action ordering")
            }
            Self::Resource(error) => error.fmt(f),
        }
    }
}

impl From<&str> for Refusal {
    fn from(detail: &str) -> Self {
        Self::Unproved(detail.to_owned())
    }
}

impl From<String> for Refusal {
    fn from(detail: String) -> Self {
        Self::Unproved(detail)
    }
}

impl From<CompileError> for Refusal {
    fn from(error: CompileError) -> Self {
        Self::Resource(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Stack {
    base: u32,
    // Snapshots share immutable prefixes. Push/pop never copy a complete stack.
    tail: Sequence<(Sym, u32, Option<u32>)>,
    // Original stack edges exposed by reductions, top first. Equal histories
    // denote exactly the same constraint on the driver's unseen stack prefix.
    history: Sequence<(Sym, u32)>,
}

impl Stack {
    fn top(&self) -> u32 {
        self.tail.last().map_or(self.base, |e| e.1)
    }
}

// Reference symbol order: the public numbering of `crate::vocab`.
type SymRank = (u8, u16);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Config {
    origin: u16,
    // Fork-enclosing handles (`Handle`), innermost first: the subtree shape
    // that the selection law compares between equal-scoring readings.
    order: Option<Sequence<Handle<SymRank>>>,
    // Distinct unknown-caller domains may never dominate one another.
    domain: u32,
    stack: Stack,
    score: i64,
    // Public-root count relative to the common caller forest. Unknown older
    // hidden nodes and opaque summaries never become guessed recovery costs.
    forest: Option<i64>,
    accepted: bool,
    cursor: u16,
    pending: bool,
    // Retain the lexer that saw a completed opaque group's next lookahead.
    lookahead: Option<u32>,
    // Reference-equivalent state classes since the last round boundary: equal
    // trails mean one parse version (see `versions`).
    trail: u64,
    // Reference version-list slot (`versions` module doc), densified to
    // `[0, rank]` at every round boundary; a nested fork appends a spawn.
    slot: Vec<Slot>,
    // Merged-version group (`versions` module doc, "shared stack top"):
    // readings that once stood on one equivalent top state at one position
    // are one reference version from then on. Densified at every boundary.
    joined: u16,
    // Classes this round's reductions reached (`versions::paused`), cleared
    // at every round boundary like `trail`.
    walk: Sequence<u32>,
}

#[derive(Clone, Debug)]
pub(super) struct Edge {
    pub(super) token: Option<Sym>,
    pub(super) reuse: Option<u16>,
    pub(super) target: u32,
    pub(super) cursors: Vec<u16>,
    pub(super) round_end: bool,
    pub(super) group: crate::parse::deferred::GroupOp,
}

impl Edge {
    fn continuation(&self) -> u32 {
        match self.group {
            crate::parse::deferred::GroupOp::Call { return_to, .. } => return_to,
            _ => self.target,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Node {
    pub(super) alphabet: Vec<Sym>,
    pub(super) reserved: Vec<Sym>,
    pub(super) cursor: u16,
    pub(super) edges: Vec<Edge>,
    pub(super) winner: Option<u16>,
}

pub(super) struct Machine {
    pub(super) nodes: Vec<Node>,
    pub(super) summary: DecisionSummary,
    // Reference version rank per conflict action (`versions::order`).
    pub(super) versions: Vec<u16>,
}

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct LexicalMode {
    alphabet: BTreeSet<Sym>,
    reserved: BTreeSet<Sym>,
}

// This identity is local to one immutable grammar/automaton. Equal ids require
// equality of BOTH complete sets, not a fingerprint or just a token alphabet.
fn lexical_modes(
    automaton: &Automaton,
    budget: &Budget,
) -> Result<(Vec<LexicalMode>, Vec<usize>), CompileError> {
    let capacity = automaton.states.len() + 2;
    super::retain::<LexicalMode>(budget, capacity)?;
    super::retain::<usize>(budget, automaton.states.len())?;
    super::retain::<(LexicalMode, usize)>(budget, capacity.saturating_mul(2))?;
    let mut modes = Vec::with_capacity(capacity);
    let mut by_state = Vec::with_capacity(automaton.states.len());
    let mut known = HashMap::with_capacity(capacity);
    let mut intern = |mode: LexicalMode| -> Result<usize, CompileError> {
        budget.work("resolve", 1 + mode.alphabet.len() + mode.reserved.len())?;
        if let Some(&id) = known.get(&mode) {
            return Ok(id);
        }
        super::retain::<Sym>(budget, mode.alphabet.len() + mode.reserved.len())?;
        let id = modes.len();
        known.insert(mode.clone(), id);
        modes.push(mode);
        Ok(id)
    };
    intern(LexicalMode::default())?;
    super::retain::<Sym>(budget, 1)?;
    intern(LexicalMode {
        alphabet: BTreeSet::from([Sym::END]),
        reserved: BTreeSet::new(),
    })?;
    for state in &automaton.states {
        super::retain::<Sym>(budget, state.actions.len() + state.reserved.len())?;
        for (_, actions) in &state.actions {
            budget.work("resolve", actions.len())?;
        }
        let mode = LexicalMode {
            alphabet: state
                .actions
                .iter()
                .filter(|(_, actions)| {
                    actions
                        .iter()
                        .any(|a| !matches!(a, LrAction::Shift { extra: true, .. }))
                })
                .map(|e| e.0)
                .collect(),
            reserved: state.reserved.iter().copied().collect(),
        };
        by_state.push(intern(mode)?);
    }
    Ok((modes, by_state))
}

pub(super) struct Analysis<'a> {
    grammar: &'a PreparedGrammar,
    automaton: &'a Automaton,
    reverse: Vec<Vec<(Sym, u32)>>,
    extra_tokens: BTreeSet<Sym>,
    lexical: super::lexical::Nullable,
    atomic_modes: bool,
    modes: Vec<LexicalMode>,
    mode_by_state: Vec<usize>,
    groups: std::cell::RefCell<balanced::Groups>,
    classes: Vec<u32>,
    failed_products: std::cell::RefCell<HashMap<Vec<LrAction>, Refusal>>,
    failed_product_work: std::cell::Cell<usize>,
    // Every unit `spend` charged, for the per-strategy work caps below.
    work: std::cell::Cell<usize>,
    product_work: std::cell::Cell<usize>,
    version_work: std::cell::Cell<usize>,
    // Per rule, the rules completing it at their right end (`chain_rules`).
    right_ends: std::cell::OnceCell<Vec<BTreeSet<u16>>>,
    // Memo of `reduce_targets`: (state, production) -> goto targets.
    reduce_targets: std::cell::RefCell<ReduceTargets>,
    budget: Budget,
}

type ReduceTargets = HashMap<(u32, u32), std::rc::Rc<[u32]>>;

struct Ties {
    dynamic: bool,
    rule_order: bool,
}

impl Ties {
    #[allow(clippy::too_many_lines)]
    fn normalize(
        &mut self,
        configs: &mut Vec<Config>,
        analysis: &Analysis<'_>,
    ) -> Result<(), Refusal> {
        analysis.spend(configs.len())?;
        if configs.len() <= 1 {
            if let Some(config) = configs.first_mut() {
                config.score = 0;
            }
            return Ok(());
        }
        analysis.retain::<Config>(configs.len())?;
        analysis.retain::<&Config>(configs.len())?;
        // Identical continuations add identical future precedence. Dominance
        // therefore applies to *summed* scores, not just the initial reduction.
        configs.sort_by(|a, b| {
            (
                a.domain,
                &a.stack,
                a.accepted,
                a.cursor,
                a.pending,
                a.lookahead,
                a.origin,
                -a.score,
            )
                .cmp(&(
                    b.domain,
                    &b.stack,
                    b.accepted,
                    b.cursor,
                    b.pending,
                    b.lookahead,
                    b.origin,
                    -b.score,
                ))
        });
        configs.dedup_by(|a, b| {
            a.order == b.order
                && a.forest == b.forest
                && a.domain == b.domain
                && a.stack == b.stack
                && a.accepted == b.accepted
                && a.cursor == b.cursor
                && a.pending == b.pending
                && a.lookahead == b.lookahead
                && a.origin == b.origin
        });
        let mut out = Vec::new();
        let mut start = 0;
        while start < configs.len() {
            let mut end = start + 1;
            while end < configs.len()
                && configs[start].domain == configs[end].domain
                && configs[start].stack == configs[end].stack
                && configs[start].accepted == configs[end].accepted
                && configs[start].cursor == configs[end].cursor
                && configs[start].pending == configs[end].pending
                && configs[start].lookahead == configs[end].lookahead
            {
                end += 1;
            }
            let best_score = configs[start..end]
                .iter()
                .map(|c| c.score)
                .max()
                .unwrap_or(0);
            if configs[start..end].iter().any(|c| c.score < best_score) {
                self.dynamic = true;
            }
            let mut best = configs[start..end]
                .iter()
                .filter(|c| c.score == best_score)
                .collect::<Vec<_>>();
            analysis
                .budget
                .work("resolve", best.len().saturating_mul(best.len()))?;
            // The selection law (`Handle`). Later versions (by slot, see
            // `versions`) merge into the earliest in turn. One version (equal
            // trail, e.g. `a`/`b` reduced into one reference state) compares
            // the subtrees its next pop takes; so do finished readings (CLI
            // mixed_tie `x;`) and separate versions whose fork-enclosing tops
            // differ in child count. Readings of one merged-version group
            // (`joined`) that split in this round merge into the paused path
            // (`versions` module doc, "Merged versions"): the existing node
            // stays when the meeting node has one symbol, else the subtrees
            // are compared. Other merges (condensed after the shift) keep the
            // earlier version; Swift `n.r(0) { p }` condenses the flat and
            // nested calls with no `select` line and keeps version 0.
            // Condensing identical stacks walks down the equal post-meeting
            // entries to the MEETING node (the outermost fork-enclosing node,
            // `tail[0]`, however many entries were shifted above it). Its
            // child count, not the top's, decides whether the earlier node is
            // kept or both are compared. Dart `U({required this.a, required
            // this.b})` (oracle --log: both versions shift `,` and `}` and
            // condense silently): the first `_default_named_parameter` meets
            // with 1 vs 2 children, compared, `type(required)` wins; the second
            // meets at `optional_formal_parameters_repeat2` (2 vs 2), so the
            // earlier keyword reading stays.
            let part_of = |c: &Config| if c.accepted { 0 } else { c.trail };
            let top = |c: &Config| {
                (c.stack.tail.len() != 0)
                    .then(|| c.order.as_ref().and_then(|o| o.last()).map(|h| h.children))
                    .flatten()
            };
            best.sort_by(|a, b| (&a.slot, a.origin).cmp(&(&b.slot, b.origin)));
            let mut winner = best[0];
            for &other in &best[1..] {
                let mut merged_in_round = false;
                if other.joined == winner.joined
                    && !other.accepted
                    && !winner.accepted
                    && part_of(other) != part_of(winner)
                {
                    match analysis.paused_meeting(other, winner)? {
                        Some(true) => {
                            winner = other;
                            continue;
                        }
                        Some(false) => merged_in_round = true,
                        None => {}
                    }
                }
                let compared = part_of(other) == part_of(winner)
                    || merged_in_round
                    || matches!((top(other), top(winner)), (Some(a), Some(b)) if a != b);
                let order = other.order.as_ref().zip(winner.order.as_ref());
                analysis.spend(order.map_or(0, |(a, b)| a.len().min(b.len())))?;
                if compared
                    && order.and_then(|(a, b)| compare_handles(a.rev_values(), b.rev_values()))
                        == Some(std::cmp::Ordering::Less)
                {
                    winner = other;
                }
            }
            if best.iter().any(|c| c.origin != winner.origin) {
                self.rule_order = true;
                // The merged version keeps the lowest slot of all its members.
                let mut merged = winner.clone();
                if let Some(slot) = configs[start..end].iter().map(|c| &c.slot).min() {
                    slot.clone_into(&mut merged.slot);
                }
                out.push(merged);
            } else {
                out.extend(best.into_iter().cloned());
            }
            start = end;
        }
        // A common additive score does not affect future decisions. Removing it
        // permits exact cycle detection for repetitions with nonzero precedence.
        let offset = out.iter().map(|c| c.score).max().unwrap_or(0);
        for config in &mut out {
            config.score -= offset;
        }
        out.sort();
        *configs = out;
        Ok(())
    }
}

impl<'a> Analysis<'a> {
    pub(super) fn new(
        grammar: &'a PreparedGrammar,
        automaton: &'a Automaton,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        budget.work("resolve", automaton.states.len())?;
        budget.alloc(
            "resolve",
            automaton.states.len(),
            std::mem::size_of::<Vec<(Sym, u32)>>(),
        )?;
        budget.cells("resolve", automaton.states.len())?;
        let mut reverse = vec![Vec::new(); automaton.states.len()];
        let mut extra_tokens = BTreeSet::new();
        for (source, state) in automaton.states.iter().enumerate() {
            let Ok(source) = u32::try_from(source) else {
                continue;
            };
            for &(symbol, target) in &state.gotos {
                budget.work("resolve", 1)?;
                if let Some(row) = reverse.get_mut(target as usize) {
                    budget.alloc("resolve", 1, std::mem::size_of::<(Sym, u32)>())?;
                    budget.cells("resolve", 1)?;
                    row.push((symbol, source));
                }
            }
            for (symbol, actions) in &state.actions {
                for &action in actions {
                    budget.work("resolve", 1)?;
                    if matches!(action, LrAction::Shift { extra: true, .. }) {
                        budget.alloc("resolve", 1, std::mem::size_of::<Sym>() * 4)?;
                        extra_tokens.insert(*symbol);
                    }
                    if let LrAction::Shift {
                        state: target,
                        extra: false,
                    } = action
                        && let Some(row) = reverse.get_mut(target as usize)
                    {
                        budget.alloc("resolve", 1, std::mem::size_of::<(Sym, u32)>())?;
                        budget.cells("resolve", 1)?;
                        row.push((*symbol, source));
                    }
                }
            }
        }
        for row in &mut reverse {
            row.sort_unstable();
            row.dedup();
        }
        let lexical = super::lexical::Nullable::new(grammar, budget)?;
        let atomic_modes = super::lexical::atomic_modes(grammar, budget)?;
        let groups = balanced::Groups::new(grammar, automaton, &lexical, budget)?;
        let (modes, mode_by_state) = lexical_modes(automaton, budget)?;
        let classes = versions::state_classes(grammar, automaton, budget)?;
        Ok(Self {
            classes,
            grammar,
            automaton,
            reverse,
            extra_tokens,
            lexical,
            atomic_modes,
            modes,
            mode_by_state,
            groups: std::cell::RefCell::new(groups),
            failed_products: std::cell::RefCell::new(HashMap::new()),
            failed_product_work: std::cell::Cell::new(0),
            work: std::cell::Cell::new(0),
            product_work: std::cell::Cell::new(0),
            version_work: std::cell::Cell::new(0),
            right_ends: std::cell::OnceCell::new(),
            reduce_targets: std::cell::RefCell::new(HashMap::new()),
            budget: budget.clone(),
        })
    }

    // Charge before copying/expanding, not after a possibly enormous temporary
    // has already been allocated. The shared budget spans every token and
    // conflict cell, unlike the per-closure and per-product cardinality limits.
    fn spend(&self, amount: usize) -> Result<(), Refusal> {
        self.budget.work("resolve", amount)?;
        self.work.set(self.work.get().saturating_add(amount));
        let product_work = self.product_work.get().saturating_add(amount);
        self.product_work.set(product_work);
        if product_work > MAX_PRODUCT_WORK {
            return Err(Refusal::bound(format!(
                "continuation product exceeds {MAX_PRODUCT_WORK} work units; tree-free recognizer needed"
            )));
        }
        Ok(())
    }

    fn copy_configs(&self, configs: &[Config]) -> Result<(), Refusal> {
        self.retain::<Config>(configs.len())
    }

    // Charge logical retained entries (including scratch and cache copies) before
    // growth. Tree/hash nodes include pointer overhead, not an RSS guarantee.
    fn retain<T>(&self, count: usize) -> Result<(), Refusal> {
        // Scratch copies are construction work too. Otherwise a joined caller
        // can allocate far past the existing product-work permission before its
        // next explicitly charged transition reaches the recognizer fallback.
        self.spend(count)?;
        self.budget.alloc(
            "resolve",
            count,
            std::mem::size_of::<T>() + 3 * std::mem::size_of::<usize>(),
        )?;
        Ok(self.budget.cells("resolve", count)?)
    }

    fn push<T: Clone>(&self, entries: &mut Sequence<T>, value: T) -> Result<(), Refusal> {
        self.spend(1)?;
        self.retain::<sequence::Entry<T>>(1)?;
        entries.push(value);
        Ok(())
    }

    fn pop<T: Clone>(&self, entries: &mut Sequence<T>) -> Result<(), Refusal> {
        self.spend(1)?;
        entries.pop();
        Ok(())
    }

    fn prepend<T: Clone>(&self, entries: &mut Sequence<T>, value: T) -> Result<(), Refusal> {
        self.spend(entries.len().saturating_add(1))?;
        self.retain::<sequence::Entry<T>>(entries.len().saturating_add(1))?;
        self.retain::<T>(entries.len())?;
        entries.prepend(value);
        Ok(())
    }

    fn remove_prefix<T: Clone>(
        &self,
        entries: &mut Sequence<T>,
        count: usize,
    ) -> Result<(), Refusal> {
        let keep = entries.len() - count;
        self.spend(keep)?;
        self.retain::<sequence::Entry<T>>(keep)?;
        self.retain::<T>(keep)?;
        entries.remove_prefix(count);
        Ok(())
    }

    fn production(&self, id: u32) -> Result<(ProdRef, &Production), Refusal> {
        let reference = *self
            .automaton
            .productions
            .get(id as usize)
            .ok_or("invalid production id")?;
        let production = self
            .grammar
            .variables
            .get(usize::from(reference.variable))
            .and_then(|v| v.productions.get(usize::from(reference.index)))
            .ok_or("invalid production reference")?;
        Ok((reference, production))
    }

    #[allow(clippy::too_many_lines)]
    fn reduce(&self, config: &Config, id: u32, contested: bool) -> Result<Vec<Config>, Refusal> {
        let (reference, production) = self.production(id)?;
        self.spend(1)?;
        self.retain::<Stack>(1)?;
        let mut stacks = vec![(config.stack.clone(), Some(0u32), Some(0u32))];
        for step in production.steps.iter().rev() {
            let mut predecessors = Vec::new();
            for (mut stack, removed, payload) in stacks {
                self.spend(1)?;
                let add = |count: Option<u32>| {
                    let aliased = if step.alias.is_some() { Some(1) } else { count };
                    (
                        removed.zip(count).and_then(|(a, b)| a.checked_add(b)),
                        payload.zip(aliased).and_then(|(a, b)| a.checked_add(b)),
                    )
                };
                if let Some(&(symbol, _, roots)) = stack.tail.last() {
                    if self.matches_step(symbol, step.symbol) {
                        let (removed, payload) = add(roots);
                        self.pop(&mut stack.tail)?;
                        self.retain::<Stack>(1)?;
                        predecessors.push((stack, removed, payload));
                    }
                } else if let Some(row) = self.reverse.get(stack.base as usize) {
                    for &(symbol, source) in row {
                        self.spend(1)?;
                        if self.matches_step(symbol, step.symbol) {
                            self.spend(1)?;
                            let mut candidate = stack.clone();
                            candidate.base = source;
                            self.push(&mut candidate.history, (symbol, source))?;
                            let (removed, payload) = add(self.roots(symbol));
                            self.retain::<Stack>(1)?;
                            predecessors.push((candidate, removed, payload));
                        }
                    }
                }
            }
            predecessors.sort();
            predecessors.dedup();
            if predecessors.len() > MAX_CONFIGS {
                return Err(Refusal::bound(format!(
                    "reverse caller context count exceeds {MAX_CONFIGS} distinct labelled paths"
                )));
            }
            stacks = predecessors;
        }
        let lhs = Sym::non_terminal(reference.variable);
        // Every entry below the tail predates the conflict, so this handle
        // encloses the fork exactly when it pops the whole tail.
        let steps = &production.steps;
        let tail = config.stack.tail.len();
        // A reduction taken at a multi-action cell keeps its node (`hidden`).
        let unit = !contested
            && steps.len() == 1
            && self.hidden(lhs)
            && steps[0].alias.is_none()
            && steps[0].field.is_none();
        // A repeat helper's append `R -> R c..` is two reference nodes: the
        // element `R -> c..` and the binary join `R -> R R` (oracle perl
        // `1, 1, (2);` logs `repeat1, child_count:4` then `child_count:2`, and
        // the condense meeting node is the 2-child join).
        let append = steps.len() >= 2
            && !(steps.len() == 2 && steps[1].symbol == lhs)
            && steps[0].symbol == lhs
            && self
                .grammar
                .variables
                .get(usize::from(reference.variable))
                .is_some_and(|v| v.visibility == crate::grammar::Visibility::Auxiliary);
        let mut handles = Vec::new();
        if config.order.is_some() && steps.len() >= tail && !unit {
            let older = steps.len() - tail;
            self.retain::<Option<SymRank>>(older)?;
            let count = |n: usize| u16::try_from(n).map_err(|_| "production exceeds u16");
            if append && older >= 1 {
                handles.push(Handle {
                    symbol: self.rank(lhs),
                    children: count(steps.len() - 1)?,
                    prefix: steps[1..older]
                        .iter()
                        .map(|s| self.item(s.symbol))
                        .collect(),
                    spine: steps.get(older).map(|s| self.item(s.symbol)),
                });
                handles.push(Handle {
                    symbol: self.rank(lhs),
                    children: 2,
                    prefix: [self.item(lhs)].into(),
                    spine: Some(self.item(lhs)),
                });
            } else if append {
                handles.push(Handle {
                    symbol: self.rank(lhs),
                    children: 2,
                    prefix: [].into(),
                    spine: Some(self.item(lhs)),
                });
            } else {
                handles.push(Handle {
                    symbol: self.rank(lhs),
                    children: count(steps.len())?,
                    prefix: steps[..older].iter().map(|s| self.item(s.symbol)).collect(),
                    spine: steps.get(older).map(|s| self.item(s.symbol)),
                });
            }
        }
        let mut out = Vec::new();
        for (mut stack, removed, payload) in stacks {
            let target = self
                .automaton
                .states
                .get(stack.top() as usize)
                .map(|s| super::lookup(&s.gotos, lhs, &self.budget))
                .transpose()?
                .flatten()
                .copied();
            if let Some(target) = target {
                // A repeat's public arity is unbounded. Do not turn that
                // counter into infinitely many otherwise finite LR keys.
                // Opaque group bodies likewise prove endpoints, not costs.
                let opaque = config.forest.is_none()
                    || self
                        .grammar
                        .variables
                        .get(usize::from(lhs.index))
                        .is_some_and(|v| v.visibility == crate::grammar::Visibility::Auxiliary);
                let roots = self.roots(lhs).or(if opaque { None } else { payload });
                self.push(&mut stack.tail, (lhs, target, roots))?;
                let mut order = config.order.clone();
                if let Some(order) = order.as_mut() {
                    for handle in &handles {
                        if order.len() >= MAX_STACK {
                            return Err(Refusal::bound(
                                "completed-handle ordering exceeds finite proof bound",
                            ));
                        }
                        self.push(order, handle.clone())?;
                    }
                }
                let score = config
                    .score
                    .checked_add(if unit {
                        0
                    } else {
                        i64::from(production.dynamic_prec)
                    })
                    .ok_or("dynamic precedence sum overflow")?;
                self.retain::<Config>(1)?;
                let mut walk = config.walk.clone();
                self.retain::<u32>(1)?;
                walk.push(self.class(target));
                out.push(Config {
                    walk,
                    stack,
                    order,
                    score,
                    forest: config.forest.zip(removed).zip(roots).and_then(
                        |((forest, removed), roots)| {
                            forest.checked_add(i64::from(roots) - i64::from(removed))
                        },
                    ),
                    origin: config.origin,
                    domain: config.domain,
                    accepted: config.accepted,
                    cursor: config.cursor,
                    pending: config.pending,
                    lookahead: config.lookahead,
                    trail: versions::mix(config.trail, self.class(target)),
                    slot: config.slot.clone(),
                    joined: config.joined,
                });
            }
        }
        Ok(out)
    }

    // Reference symbol order (`crate::vocab` numbering): end, lexical tokens
    // with `word` first, external-only tokens, rules, then repeat helpers.
    fn rank(&self, symbol: Sym) -> SymRank {
        use crate::grammar::SymKind;
        let grammar = self.grammar;
        match symbol.kind {
            SymKind::End => (0, 0),
            SymKind::Terminal if grammar.word == Some(symbol) => (1, 0),
            SymKind::Terminal => (1, symbol.index.saturating_add(1)),
            SymKind::External => match grammar.externals.get(usize::from(symbol.index)) {
                Some(external) => match external.internal {
                    Some(internal) if internal.kind != SymKind::External => self.rank(internal),
                    _ => (2, symbol.index),
                },
                None => (2, symbol.index),
            },
            SymKind::NonTerminal => {
                let auxiliary = grammar
                    .variables
                    .get(usize::from(symbol.index))
                    .is_some_and(|v| v.visibility == crate::grammar::Visibility::Auxiliary);
                (3 + u8::from(auxiliary), symbol.index)
            }
        }
    }

    // A hidden rule (not a supertype or repeat helper) may lose its node to
    // the reference's unit-reduction elimination (`tc`: no `reduce sym:_expr`
    // for `_expr: choice(id, call)`; with `supertypes: [_expr]` it is logged).
    // Never at a multi-action cell: its node survives and is compared.
    // Scratch `nav: seq(choice(_t, _e), suffix)`, `_t: ty`, `ty: x`,
    // `_e: choice(x, num)`, conflict `[_e, ty]`, `a.b;`: logs `reduce sym:_e`
    // (no `reduce sym:_t`) and `select_earlier`; ids `ty < _e` keep `ty`,
    // `_e < ty < x` keep `x` (an eliminated `_e` would compare `x`, not `_e`).
    // Swift `a.b`: `_expression` vs `_navigable_type_expression` keeps the
    // `simple_identifier` target.
    fn hidden(&self, symbol: Sym) -> bool {
        symbol.kind == crate::grammar::SymKind::NonTerminal
            && !self.grammar.supertypes.contains(&symbol)
            && self
                .grammar
                .variables
                .get(usize::from(symbol.index))
                .is_some_and(|v| v.visibility == crate::grammar::Visibility::Hidden)
    }

    fn roots(&self, symbol: Sym) -> Option<u32> {
        use crate::grammar::SymKind;
        let visibility = match symbol.kind {
            SymKind::End => return Some(0),
            SymKind::Terminal => {
                self.grammar
                    .tokens
                    .get(usize::from(symbol.index))?
                    .visibility
            }
            SymKind::External => {
                self.grammar
                    .externals
                    .get(usize::from(symbol.index))?
                    .visibility
            }
            SymKind::NonTerminal => {
                return self
                    .grammar
                    .variables
                    .get(usize::from(symbol.index))?
                    .visibility
                    .visible()
                    .then_some(1);
            }
        };
        Some(u32::from(visibility.visible()))
    }

    // An older child's symbol, unless its reference node may be another one.
    fn item(&self, symbol: Sym) -> Option<SymRank> {
        (!self.hidden(symbol)).then(|| self.rank(symbol))
    }

    // Match the same external/internal fallback identities as LR construction.
    fn matches_step(&self, actual: Sym, expected: Sym) -> bool {
        actual == expected
            || (expected.kind == crate::grammar::SymKind::External
                && self.grammar.externals[usize::from(expected.index)].internal == Some(actual))
    }

    fn act(
        &self,
        config: &Config,
        action: LrAction,
        symbol: Sym,
    ) -> Result<(Vec<Config>, bool), Refusal> {
        self.spend(1)?;
        self.retain::<Config>(1)?;
        match action {
            LrAction::Shift {
                state,
                extra: false,
            } => {
                let mut next = config.clone();
                if next.stack.tail.len() >= MAX_STACK {
                    return Err(Refusal::bound(
                        "combined state requires unbounded grouping; bracket/cover proof needed",
                    ));
                }
                let roots = self.roots(symbol);
                self.push(&mut next.stack.tail, (symbol, state, roots))?;
                next.forest = next
                    .forest
                    .zip(roots)
                    .and_then(|(forest, roots)| forest.checked_add(i64::from(roots)));
                next.lookahead = None;
                Ok((vec![next], true))
            }
            LrAction::Reduce { production } => {
                let contested = self
                    .automaton
                    .states
                    .get(config.stack.top() as usize)
                    .map(|s| super::lookup(&s.actions, symbol, &self.budget))
                    .transpose()?
                    .flatten()
                    .is_some_and(|actions| {
                        actions
                            .iter()
                            .filter(|a| !matches!(a, LrAction::Shift { extra: true, .. }))
                            .count()
                            > 1
                    });
                Ok((self.reduce(config, production, contested)?, false))
            }
            LrAction::Accept => {
                // Accept on any other lookahead completes a nonterminal extra.
                // What follows belongs to the unseen caller, so the finite
                // product stops here and the exact runtime recognizers, which
                // hold the real stack, decide (OCaml attribute payloads).
                if symbol != Sym::END {
                    return Err(Refusal::bound(
                        "nonterminal extra completion exceeds the finite proof bound",
                    ));
                }
                Ok((
                    vec![Config {
                        accepted: true,
                        ..config.clone()
                    }],
                    true,
                ))
            }
            // Skip role: a token grammatical in the decision but a terminal
            // extra in the state a reduction reached is shifted there as an
            // extra, leaving the stack unchanged (oracle --log elixir: after
            // `)` the reduced state logs `shift_extra` on `_terminator_token1`).
            LrAction::Shift { state, extra: true } if state == config.stack.top() => {
                let mut next = config.clone();
                next.forest = None;
                next.lookahead = None;
                Ok((vec![next], true))
            }
            LrAction::Shift { extra: true, .. } => {
                Err("declared conflict includes an extra-entry action".into())
            }
            LrAction::Deferred { .. } => {
                Err("input automaton already contains deferred actions".into())
            }
        }
    }

    fn class(&self, state: u32) -> u32 {
        self.classes
            .get(state as usize)
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Version ranks of a nested multi-action cell met inside a closure
    /// (`versions::order` by production, no merge observation), or `None`
    /// for a single action: the rank-0 action keeps its reading's slot.
    pub(super) fn fork_ranks(&self, actions: &[LrAction]) -> Result<Option<Vec<u16>>, Refusal> {
        let live = actions
            .iter()
            .filter(|a| !matches!(a, LrAction::Shift { extra: true, .. }))
            .count();
        if live < 2 {
            return Ok(None);
        }
        self.retain::<Option<(usize, u16, u16)>>(actions.len().saturating_mul(2))?;
        let ranks = actions
            .iter()
            .map(|&action| match action {
                LrAction::Reduce { production } => self
                    .production(production)
                    .map(|(r, p)| Some((p.steps.len(), r.variable, r.index))),
                _ => Ok(None),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(versions::order(actions, &ranks, &[], &[])))
    }

    // A version trail restarts at each round boundary from the top state.
    fn restart_trail(&self, config: &mut Config) {
        config.trail = versions::mix(0, self.class(config.stack.top()));
        config.walk = Sequence::default();
    }

    /// Whether the later version was waiting with the same meeting node.
    /// `None` means the two reductions did not join within the round.
    fn paused_meeting(&self, left: &Config, right: &Config) -> Result<Option<bool>, Refusal> {
        let (Some(left_ord), Some(right_ord)) = (left.order.as_ref(), right.order.as_ref()) else {
            return Ok(None);
        };
        self.retain::<u32>(left.walk.len().saturating_add(right.walk.len()))?;
        self.spend(left_ord.len().min(right_ord.len()))?;
        let walk = |cfg: &Config| {
            let mut path = cfg.walk.rev_values().copied().collect::<Vec<_>>();
            path.reverse();
            path
        };
        Ok(version_law::meeting(&walk(left), &walk(right))
            .map(|_| version_law::same_meeting(left_ord.rev_values(), right_ord.rev_values())))
    }

    fn advance(&self, configs: &[Config], symbol: Sym) -> Result<Vec<Config>, Refusal> {
        self.advance_traced(configs, symbol, None)
    }

    // `visits` collects the classes passed through before the token shifts.
    fn advance_traced(
        &self,
        configs: &[Config],
        symbol: Sym,
        mut visits: Option<&mut BTreeSet<u32>>,
    ) -> Result<Vec<Config>, Refusal> {
        self.copy_configs(configs)?;
        let mut queue = VecDeque::from(configs.to_vec());
        let mut seen = BTreeMap::new();
        let mut out = Vec::new();
        let mut steps = 0;
        while let Some(config) = queue.pop_front() {
            steps += 1;
            if steps > MAX_CLOSURE {
                return Err(Refusal::bound(
                    "reduction closure exceeds the finite proof bound (possible precedence cycle)",
                ));
            }
            if config.accepted {
                if symbol == Sym::END {
                    self.retain::<Config>(1)?;
                    out.push(config);
                }
                continue;
            }
            self.spend(1)?;
            let key = (
                config.domain,
                config.origin,
                config.stack.clone(),
                config.order.clone(),
            );
            if seen.get(&key).is_some_and(|score| *score >= config.score) {
                continue;
            }
            self.retain::<(Config, i64)>(1)?;
            seen.insert(key, config.score);
            if let Some(visits) = visits.as_deref_mut() {
                self.retain::<u32>(1)?;
                visits.insert(self.class(config.stack.top()));
            }
            let actions = self
                .automaton
                .states
                .get(config.stack.top() as usize)
                .map(|s| super::lookup(&s.actions, symbol, &self.budget))
                .transpose()?
                .flatten();
            if let Some(actions) = actions {
                let forks = self.fork_ranks(actions)?;
                for (index, &action) in actions.iter().enumerate() {
                    // A nonterminal extra entry belongs to the driver; a
                    // self-target terminal extra is consumed in place (`act`).
                    if matches!(action, LrAction::Shift { state, extra: true } if state != config.stack.top())
                    {
                        continue;
                    }
                    let (mut next, consumed) = self.act(&config, action, symbol)?;
                    if let Some(&rank) = forks.as_ref().and_then(|f| f.get(index)) {
                        for c in &mut next {
                            c.slot = version_law::spawned(&c.slot, Slot::from(rank));
                        }
                    }
                    self.retain::<Config>(next.len())?;
                    if consumed {
                        out.extend(next);
                    } else {
                        queue.extend(next);
                    }
                }
            }
            if queue.len() + out.len() > MAX_CLOSURE {
                return Err(Refusal::bound(
                    "continuation subset exceeds the finite proof bound",
                ));
            }
        }
        Ok(out)
    }

    /// The rules a reduction chain can complete after reducing `rule` without
    /// shifting: `rule` and, transitively, every `Z -> α Y β` with `β`
    /// nullable and `Y` already in the set. A reading's chain can reach a
    /// sibling's waiting state only by reducing that sibling's rule (a state
    /// is entered through one symbol), so other cells need no visit walk.
    /// Computed once per grammar (rules times right-end edges).
    pub(super) fn chain_rules(&self, rule: u16) -> &BTreeSet<u16> {
        use crate::grammar::SymKind;
        static EMPTY: BTreeSet<u16> = BTreeSet::new();
        let chains = self.right_ends.get_or_init(|| {
            let variables = &self.grammar.variables;
            let mut nullable = vec![false; variables.len()];
            let mut changed = true;
            while changed {
                changed = false;
                for (id, variable) in variables.iter().enumerate() {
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
            }
            let mut ends = vec![Vec::new(); variables.len()];
            for (id, variable) in variables.iter().enumerate() {
                let Ok(id) = u16::try_from(id) else { continue };
                for p in &variable.productions {
                    for s in p.steps.iter().rev() {
                        if s.symbol.kind == SymKind::NonTerminal {
                            if let Some(row) = ends.get_mut(usize::from(s.symbol.index)) {
                                row.push(id);
                            }
                            if nullable[usize::from(s.symbol.index)] {
                                continue;
                            }
                        }
                        break;
                    }
                }
            }
            (0..ends.len())
                .map(|start| {
                    let mut rules = BTreeSet::new();
                    let mut work = vec![start];
                    while let Some(next) = work.pop() {
                        if let Ok(id) = u16::try_from(next)
                            && rules.insert(id)
                        {
                            work.extend(ends[next].iter().map(|&z| usize::from(z)));
                        }
                    }
                    rules
                })
                .collect()
        });
        chains.get(usize::from(rule)).unwrap_or(&EMPTY)
    }

    /// The classes a reading's reduction chain passes through before the
    /// cell's token shifts (`versions::order` visits), for version ordering.
    /// Walked over LR states, not stacks: every pop below a state goes to
    /// all its predecessors (`reduce_targets`), the over-approximation the
    /// caller expansion already makes at the conflict state, so the walk is
    /// bounded by the automaton. Only a chain still able to reduce one of
    /// the `hosts` rules (the siblings', `chain_rules`) is followed. Exact
    /// stacks made these walks explode and drain the version bound, which
    /// left Swift's `case let n as Int` cell unseeded (wrong version).
    fn visits(
        &self,
        configs: &[Config],
        symbol: Sym,
        hosts: &BTreeSet<u16>,
    ) -> Result<BTreeSet<u32>, Refusal> {
        self.retain::<u32>(configs.len())?;
        let mut queue = configs
            .iter()
            .filter(|c| !c.accepted)
            .map(|c| c.stack.top())
            .collect::<VecDeque<_>>();
        let mut seen = BTreeSet::new();
        let mut visits = BTreeSet::new();
        while let Some(state) = queue.pop_front() {
            self.spend(1)?;
            if !seen.insert(state) {
                continue;
            }
            self.retain::<u32>(2)?;
            visits.insert(self.class(state));
            let actions = self
                .automaton
                .states
                .get(state as usize)
                .map(|s| super::lookup(&s.actions, symbol, &self.budget))
                .transpose()?
                .flatten();
            // Only reductions continue a chain (shifts end it), and only one
            // whose rule can still complete a host rule is worth following.
            for &action in actions.into_iter().flatten() {
                let LrAction::Reduce { production } = action else {
                    continue;
                };
                let (rule, _) = self.production(production)?;
                if self.chain_rules(rule.variable).is_disjoint(hosts) {
                    continue;
                }
                let targets = self.reduce_targets(state, production)?;
                self.retain::<u32>(targets.len())?;
                queue.extend(targets.iter().copied());
            }
        }
        Ok(visits)
    }

    /// Goto targets of reducing `production` on top of `state`, through every
    /// predecessor path labelled by its steps; memoized per grammar.
    fn reduce_targets(&self, state: u32, production: u32) -> Result<std::rc::Rc<[u32]>, Refusal> {
        if let Some(targets) = self.reduce_targets.borrow().get(&(state, production)) {
            return Ok(targets.clone());
        }
        let (reference, rule) = self.production(production)?;
        let mut frontier = BTreeSet::from([state]);
        for step in rule.steps.iter().rev() {
            let mut next = BTreeSet::new();
            for s in frontier {
                for &(symbol, source) in self.reverse.get(s as usize).into_iter().flatten() {
                    self.spend(1)?;
                    if self.matches_step(symbol, step.symbol) {
                        next.insert(source);
                    }
                }
            }
            self.retain::<u32>(next.len())?;
            frontier = next;
        }
        let lhs = Sym::non_terminal(reference.variable);
        let mut targets = Vec::new();
        for p in frontier {
            let target = self
                .automaton
                .states
                .get(p as usize)
                .map(|s| super::lookup(&s.gotos, lhs, &self.budget))
                .transpose()?
                .flatten();
            targets.extend(target.copied());
        }
        let targets: std::rc::Rc<[u32]> = targets.into();
        self.retain::<((u32, u32), u32)>(targets.len().saturating_add(1))?;
        self.reduce_targets
            .borrow_mut()
            .insert((state, production), targets.clone());
        Ok(targets)
    }

    fn mode_id(&self, config: &Config) -> Result<usize, Refusal> {
        self.budget.work("resolve", 1)?;
        Ok(if config.accepted {
            1
        } else {
            self.mode_by_state
                .get(config.lookahead.unwrap_or_else(|| config.stack.top()) as usize)
                .copied()
                .unwrap_or(0)
        })
    }

    fn alphabet(&self, config: &Config) -> Result<&BTreeSet<Sym>, Refusal> {
        Ok(&self.modes[self.mode_id(config)?].alphabet)
    }

    fn reserved(&self, config: &Config) -> Result<&BTreeSet<Sym>, Refusal> {
        Ok(&self.modes[self.mode_id(config)?].reserved)
    }

    /// Version rank per action of a cell left to the recognizer fallback
    /// (`RecognizerStart::ranks` holds `(version, 0)` per reduction, `None`
    /// for a shift/accept, which is version 0). The versions are the reference order `versions::order` that the finite
    /// product uses too, not grammar variable numbers: reduce/reduce without
    /// a shift continues the LAST reduction in version 0 (scratch `_x`/`_y`
    /// under `a`/`b` keeps the later-declared `_y`), and a reading that
    /// reaches a sibling's waiting state merges into it (Swift `case let n as
    /// Int`). When the seeded closure itself exceeds the finite bound (an
    /// extra completing on a caller's token) no merge can be observed, so the
    /// order degrades to the production order of `versions::order` alone.
    pub(super) fn versions(&self, state: u32, current: Sym, actions: &[LrAction]) -> Vec<u16> {
        // A merge needs one reading's chain to reduce a reduction sibling's
        // rule (`chain_rules`). Without such a pair the order is fixed, so
        // seeding would only drain the parse-wide bound that later cells
        // need (Swift: hopeless cells exhausted it before `case let n as
        // Int`, whose cell then lost the merge and kept the wrong pattern).
        let rules = actions
            .iter()
            .filter_map(|&a| match a {
                LrAction::Reduce { production } => {
                    self.automaton.productions.get(production as usize)
                }
                _ => None,
            })
            .map(|r| r.variable)
            .collect::<Vec<_>>();
        let merges = rules.iter().enumerate().any(|(i, &rule)| {
            let chain = self.chain_rules(rule);
            rules
                .iter()
                .enumerate()
                .any(|(j, r)| i != j && chain.contains(r))
        });
        let seeded = if merges && self.version_work.get() < MAX_TOTAL_VERSION_WORK {
            self.product_work
                .set(MAX_PRODUCT_WORK.saturating_sub(MAX_VERSION_WORK));
            let before = self.work.get();
            let seeded = product::version_order(self, state, current, actions);
            self.version_work.set(
                self.version_work
                    .get()
                    .saturating_add(self.work.get().saturating_sub(before)),
            );
            seeded.ok()
        } else {
            None
        };
        seeded.unwrap_or_else(|| {
            let ranks = actions
                .iter()
                .map(|&action| match action {
                    LrAction::Reduce { production } => self
                        .production(production)
                        .ok()
                        .map(|(r, p)| (p.steps.len(), r.variable, r.index)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            versions::order(actions, &ranks, &[], &[])
        })
    }

    pub(super) fn compile(
        &self,
        state: u32,
        current: Sym,
        actions: &[LrAction],
    ) -> Result<Machine, Refusal> {
        // Bound this finite-product optimization separately from the caller's
        // total compilation budget. A3 can recognize the same readings without
        // expanding a large product; no continuation is truncated.
        self.product_work.set(0);
        self.spend(actions.len())?;
        if self.failed_product_work.get() >= MAX_FAILED_PRODUCT_WORK {
            return Err(Refusal::bound(
                "discarded continuation-product work exceeds construction policy; tree-free recognizer needed",
            ));
        }
        self.retain::<LrAction>(actions.len())?;
        // Share only whether to repeat an expensive construction strategy.
        // Shift destinations are not semantic cache keys here: each skipped
        // attempt still builds its own exact caller-aware recognizer below.
        // Keep reduction handles, order and extra roles; never share winners,
        // machines, unsupported facts or exhausted whole-call permissions.
        let family = actions
            .iter()
            .map(|&action| match action {
                LrAction::Shift { extra, .. } => LrAction::Shift { state: 0, extra },
                action => action,
            })
            .collect::<Vec<_>>();
        if let Some(reason) = self.failed_products.borrow().get(&family) {
            self.retain::<u8>(reason.to_string().len())?;
            return Err(reason.clone());
        }
        let before = self.work.get();
        let result = product::compile(self, state, current, actions);
        // Optional group proofs may reject an optimization internally. They
        // cannot swallow a hard work refusal and admit a different mechanism.
        let result = self.spend(0).and(result);
        if let Err(reason) = &result
            && let Refusal::Bound(detail) = reason
        {
            self.failed_product_work.set(
                self.failed_product_work
                    .get()
                    .saturating_add(self.work.get().saturating_sub(before)),
            );
            // This is a construction strategy, NOT a proof that cells are
            // equivalent. Repeating an expensive failed finite-product
            // optimization is optional: the caller still builds a separate
            // recognizer with this cell's exact state, actions and caller
            // stack, under the unchanged finite-empty-derivation gate.
            // Never cache a winner, machine, hard-budget refusal or tie.
            // Only the attempt policy is shared across states/lookaheads.
            let mut failed = self.failed_products.borrow_mut();
            if failed.len() < MAX_FAILED_PRODUCTS {
                self.retain::<(Vec<LrAction>, Refusal)>(1)?;
                self.retain::<u8>(detail.len())?;
                failed.insert(family, reason.clone());
            }
        }
        result
    }
}
