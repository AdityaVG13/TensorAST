//! A compiled decision automaton, not a second parser.
//!
//! The compiler explores continuations once. Runtime carries one node and a
//! finite bank of byte/scanner cursors, never candidate stacks or trees. Mode
//! probes factor a tuple transition; each continuation sees only its own lexer.

use super::input::permit;
use crate::control::{Control, Phase, RefusalKind};
use crate::language::SymbolId;
use crate::lexer::Token;
use crate::table::{Action, StateId};

pub(in crate::parse) type CohortSeed<'a> = (
    &'a [super::facts::State],
    ProbeCursor,
    u32,
    i32,
    bool,
    Option<u32>,
);
pub(in crate::parse) type CohortDecision = (
    Option<Vec<Option<Action>>>,
    Option<(ProbeCursor, Token, ProbeCursor, usize)>,
);
#[derive(Default)]
struct FailedFrontier {
    stamp: Option<(ProbeCursor, Token, ProbeCursor)>,
    mixed: bool,
    heads: Vec<((usize, StateId), Option<u32>)>,
}

impl FailedFrontier {
    fn observe(
        &mut self,
        stamp: (ProbeCursor, Token, ProbeCursor),
        head: (usize, StateId),
        progress: Option<u32>,
    ) -> Option<()> {
        if self.stamp.is_none_or(|old| old.0.pos < stamp.0.pos) {
            self.stamp = Some(stamp);
            self.heads.clear();
            self.mixed = false;
        }
        if self.stamp != Some(stamp) {
            self.mixed |= self.stamp.is_some_and(|old| old.0.pos == stamp.0.pos);
        } else if let Some((_, count)) = self.heads.iter_mut().find(|(key, _)| *key == head) {
            *count = (*count).max(progress);
        } else if self.heads.len() < version_law::MAX_VERSIONS {
            self.heads.push((head, progress));
        } else {
            return None;
        }
        Some(())
    }

    fn width(&self, complete: bool) -> Option<(ProbeCursor, Token, ProbeCursor, usize)> {
        let (from, token, after) = self.stamp?;
        (complete && !self.mixed).then_some((from, token, after, self.heads.len()))
    }

    /// Choosing the first actions may finish before the last live head is
    /// polled. It occupies the same failed frontier only if its own lexer
    /// observes the identical token and its grammar has no continuation.
    fn pending_width(
        &self,
        language: &crate::Language,
        probe: &mut impl Probe,
        control: Option<&dyn Control>,
        candidates: impl Iterator<Item = (usize, ProbeCursor, Option<StateId>, bool)>,
    ) -> Option<(ProbeCursor, Token, ProbeCursor, usize)> {
        let (from, token, after) = self.stamp?;
        if self.mixed || token.start == token.end || self.heads.is_empty() {
            return None;
        }
        let mut added = Vec::new();
        for (origin, cursor, head, ready) in candidates {
            if !ready
                || cursor != from
                || !permit(
                    control,
                    Phase::Recognize,
                    from.pos,
                    self.heads.len() + added.len() + 1,
                )
            {
                return None;
            }
            let head = head?;
            let observed = probe.token(head, cursor)?;
            if observed.extras != 0
                || observed.token != token
                || observed.after != after
                || !language.table.actions(head, token.symbol).is_empty()
                || probe.keyword_as_word(head, head, token).is_some()
            {
                return None;
            }
            let key = (origin, head);
            if !self.heads.iter().any(|(h, _)| *h == key) && !added.contains(&key) {
                if self.heads.len() + added.len() == version_law::MAX_VERSIONS {
                    return None;
                }
                added.push(key);
            }
        }
        Some((from, token, after, self.heads.len() + added.len()))
    }

    fn survivors(
        &self,
        seeds: &[CohortSeed<'_>],
        certificates: usize,
        control: Option<&dyn Control>,
        at: u32,
    ) -> Option<usize> {
        let work = self
            .heads
            .len()
            .saturating_mul(self.heads.len() + certificates + 1);
        permit(control, Phase::Recognize, at, work).then(|| {
            self.heads
                .iter()
                .filter(|((origin, _), _)| !self.dominated(seeds[*origin].2, seeds))
                .count()
        })
    }

    fn dominated(&self, debt: u32, seeds: &[CohortSeed<'_>]) -> bool {
        self.heads.iter().any(|&((origin, _), count)| {
            count.is_some_and(|n| super::recovery::progress_dominates(seeds[origin].2, n, debt))
        })
    }
}

type CapacityHead = (
    Option<(Token, Token, ProbeCursor, u16, Action)>,
    ProbeCursor,
    StateId,
);

/// The cheapest proved mechanism used by a conflict cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mechanism {
    /// At most three tokens, including the cell's current lookahead.
    Lookahead(u8),
    /// A finite subset construction, possibly containing cycles.
    CombinedStates,
    /// Continuations coincide and their summed dynamic precedences differ.
    DynamicPrecedence,
    /// Equal-scoring readings: the selection law (see [`compare_handles`]).
    RuleOrder,
    /// Recursive grammar-wrapper summaries with one compiled-id return stack.
    BalancedGroups,
    /// Bounded-action, tree-free recognizers using the shared probe buffer.
    Recognizers,
}

impl Mechanism {
    pub(crate) const fn to_wire_parts(self) -> (u8, u8) {
        match self {
            Self::Lookahead(n) => (0, n),
            Self::CombinedStates => (1, 0),
            Self::DynamicPrecedence => (2, 0),
            Self::RuleOrder => (3, 0),
            Self::BalancedGroups => (4, 0),
            Self::Recognizers => (5, 0),
        }
    }

    pub(crate) const fn from_wire_parts(tag: u8, n: u8) -> Option<Self> {
        match (tag, n) {
            (0, n) if n <= 3 => Some(Self::Lookahead(n)),
            (1, 0) => Some(Self::CombinedStates),
            (2, 0) => Some(Self::DynamicPrecedence),
            (3, 0) => Some(Self::RuleOrder),
            (4, 0) => Some(Self::BalancedGroups),
            (5, 0) => Some(Self::Recognizers),
            _ => None,
        }
    }
}

/// An auditable description of a decision, independent of its private layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecisionSummary {
    /// Cheapest mechanism that proves the decision.
    pub mechanism: Mechanism,
    /// Number of deterministic decision nodes, including leaves.
    pub states: u32,
    /// A continuation-equivalence proof compared summed dynamic precedence.
    pub dynamic_ties: bool,
    /// An equal-score tie used version order or subtree order.
    pub rule_order_ties: bool,
}

/// A completed handle enclosing a conflict's fork point: its pop reached the
/// oldest entry pushed after the conflict (or an older one). Each reading of a
/// declared conflict records these innermost first.
///
/// SELECTION LAW for readings with equal error cost and summed dynamic
/// precedence (reference CLI 0.25.10 scratch grammars and `--log` traces only):
/// - Readings are parse versions, ranked as in `RecognizerStart::ranks`; a
///   later nested fork that keeps a reading only through a non-version-0
///   action moves it behind every existing version (`resolve::continuation::
///   versions`; Kotlin `P<Int> { it }` keeps `binary_expression`).
/// - Separate versions meeting in one state merge; the earlier version keeps
///   its top node when the newcomer's top has the same symbol, span and child
///   count. `/tmp/ta-kw/swift/tc` (`call: seq(_expr, suffix)`): `f(x) { y } z`
///   keeps the flat call (version 0) even with `_expr: choice(zname, call)`;
///   Kotlin `numbers.map(Int::toString)` keeps `navigation_expression` and Julia
///   `@m 2 x` keeps juxtaposition (version 0, no `select` log line).
/// - Finished trees, readings popped together into one node, and merged tops
///   with different child counts compare subtrees in pre-order: smaller symbol
///   id, then fewer children, then children left to right; the later one wins
///   only if strictly smaller. `f(x) { y }` at EOF logs `select_earlier` and
///   gives the flat call (`id` < `call`), but the nested call when `_expr`
///   wraps `zname`, declared after `call`. `c: choice(a, b)` over identical
///   `a`/`b`: `x();` gives `a` after `select_earlier` (`/tmp/ta-kw/sel/rr`).
///   Dart `void f({required this.n}) {}` keeps the one-child `formal_parameter`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Handle<K> {
    /// Produced symbol, in reference symbol order.
    pub(crate) symbol: K,
    /// Child count of the produced node.
    pub(crate) children: u16,
    /// Pre-conflict children left of the spine child. `None` is a hidden rule,
    /// whose reference node may be its unit-eliminated child.
    pub(crate) prefix: Box<[Option<K>]>,
    /// The child holding the fork point, if any child is younger.
    #[allow(clippy::option_option)]
    pub(crate) spine: Option<Option<K>>,
}

/// Pre-order subtree comparison of two readings' fork-enclosing handles, both
/// given OUTERMOST first and aligned at the same start. Equal-index older
/// children are one shared subtree. `None` means the recorded shapes cannot
/// decide (the version order then applies).
#[allow(clippy::many_single_char_names)]
pub(crate) fn compare_handles<'a, K: Ord + Copy + 'a>(
    a: impl Iterator<Item = &'a Handle<K>>,
    b: impl Iterator<Item = &'a Handle<K>>,
) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a.peekable(), b.peekable());
    loop {
        let (x, y) = (a.next()?, b.next()?);
        if x.symbol != y.symbol {
            return Some(x.symbol.cmp(&y.symbol));
        }
        if x.children != y.children {
            return Some(x.children.cmp(&y.children));
        }
        // A spine child is the next inner handle, else its recorded symbol.
        let xs = a.peek().map(|h| Some(h.symbol)).or(x.spine);
        let ys = b.peek().map(|h| Some(h.symbol)).or(y.spine);
        let common = x.prefix.len().min(y.prefix.len());
        let (left, right) = match x.prefix.len().cmp(&y.prefix.len()) {
            Ordering::Less => (xs, y.prefix.get(common).copied()),
            Ordering::Greater => (x.prefix.get(common).copied(), ys),
            Ordering::Equal if a.peek().is_some() && b.peek().is_some() => continue,
            Ordering::Equal => (xs, ys),
        };
        // Equal symbols would need an unrecorded child count or interior.
        return match (left.flatten(), right.flatten()) {
            (Some(l), Some(r)) if l != r => Some(l.cmp(&r)),
            _ => None,
        };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecisionProbe {
    pub(crate) state: StateId,
    pub(crate) cursor: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum GroupOp {
    #[default]
    None,
    Call {
        return_to: u32,
        summary: u32,
    },
    Return,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecisionEdge {
    pub(crate) tokens: Vec<Option<SymbolId>>,
    // Identity of an existing cursor equal to the probe's output, if any.
    pub(crate) reuse: Option<u16>,
    pub(crate) target: u32,
    // Sources in [incoming cursors..., probe outputs...], in target order.
    pub(crate) cursors: Vec<u16>,
    pub(crate) group: GroupOp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecisionNode {
    pub(crate) probes: Vec<DecisionProbe>,
    pub(crate) edges: Vec<DecisionEdge>,
    pub(crate) winner: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecognizerStart {
    pub(crate) state: StateId,
    pub(crate) token: SymbolId,
    // `(version, 0)` per reduction, `None` for a shift/accept, which always
    // keeps the original version 0 (reference `--log`: the shift is logged on
    // version 0, every reduction opens a later one; without a shift the last
    // reduction takes version 0, see `resolve::continuation::versions`).
    pub(crate) ranks: Vec<Option<(u16, u16)>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DecisionPlan {
    pub(crate) actions: Vec<Action>,
    pub(crate) nodes: Vec<DecisionNode>,
    pub(crate) summary: DecisionSummary,
    pub(crate) recognizer: Option<RecognizerStart>,
}

pub(super) enum DecisionBoundary {
    Unrecognized,
    Literal(ProbeToken),
}

impl DecisionPlan {
    fn repaired_end(
        &self,
        language: &crate::language::Language,
        states: &[super::facts::State],
        control: Option<&dyn Control>,
        pos: u32,
    ) -> Option<Action> {
        let [.., caller, value] = states else {
            return None;
        };
        if value.extra
            || caller.extra
            || self.summary.dynamic_ties
            || !permit(control, Phase::Recognize, pos, states.len())
            || !states.iter().any(|state| state.has_error)
        {
            return None;
        }
        let (first, alternatives) = self.actions.split_first()?;
        let Action::Reduce {
            production,
            child_count: width,
        } = *first
        else {
            return None;
        };
        let direct = language.productions.get(production as usize)?;
        if width < 2
            || direct.dynamic_precedence != 0
            || direct.rhs.last() != Some(&value.symbol)
            || !permit(control, Phase::Recognize, pos, alternatives.len())
        {
            return None;
        }
        let mut last = None;
        for &alternative in alternatives {
            let Action::Reduce {
                production,
                child_count: 1,
            } = alternative
            else {
                return None;
            };
            let unit = language.productions.get(production as usize)?;
            if unit.rhs.as_ref() != [value.symbol] || unit.dynamic_precedence != 0 {
                return None;
            }
            last = Some((alternative, unit.lhs));
        }
        let (action, mut symbol) = last?;
        for _ in 0..language.table.state_count() {
            if !permit(control, Phase::Recognize, pos, 1) {
                return None;
            }
            let state = language.table.goto(caller.state, symbol)?;
            let [
                Action::Reduce {
                    production: next,
                    child_count,
                },
            ] = language.table.actions(state, crate::language::END)
            else {
                return None;
            };
            let rule = language.productions.get(*next as usize)?;
            if rule.dynamic_precedence != 0 {
                return None;
            }
            if *child_count == width && rule.lhs == direct.lhs {
                return Some(action);
            }
            if *child_count != 1 || rule.lhs == symbol {
                return None;
            }
            symbol = rule.lhs;
        }
        None
    }

    pub(super) fn rejects_prefix(
        &self,
        mut from: ProbeCursor,
        control: Option<&dyn Control>,
        mut observe: impl FnMut(StateId, ProbeCursor) -> Option<DecisionBoundary>,
    ) -> bool {
        let mut index = 0;
        for _ in 0..self.nodes.len() {
            let Some(node) = self.nodes.get(index) else {
                break;
            };
            let [request] = node.probes.as_slice() else {
                break;
            };
            if request.cursor != 0
                || !permit(control, Phase::Recognize, from.pos, 1 + node.edges.len())
            {
                break;
            }
            let look = match observe(request.state, from) {
                Some(DecisionBoundary::Unrecognized) => return true,
                Some(DecisionBoundary::Literal(look)) => look,
                None => break,
            };
            let accepts = |edge: &DecisionEdge| edge.tokens.as_slice() == [Some(look.token.symbol)];
            if let [edge] = node.edges.as_slice()
                && accepts(edge)
                && edge.reuse.is_none()
                && edge.cursors.as_slice() == [1]
                && edge.group == GroupOp::None
            {
                index = edge.target as usize;
                from = look.after;
            } else {
                return !node
                    .edges
                    .iter()
                    .any(|edge| accepts(edge) || edge.tokens.as_slice() == [None]);
            }
        }
        false
    }
}

/// Deferred-decision tables emitted by the resolver.
///
/// Every `Action::Deferred` names one plan. Edges initially contain indices into
/// the compiler-only symbol list; assembly binds them to public ids exactly once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeferredTables {
    pub(crate) plans: Plans,
    bound: bool,
    pub(crate) facts: crate::derived::Derived<memo::Static>,
    #[cfg(feature = "compiler")]
    pub(crate) symbols: Vec<crate::grammar::Sym>,
}

/// Decision plans: compiled in memory, or the proven wire records of a loaded
/// language file, each materialized on its first execution.
///
/// Loading validates each wire plan with an allocation-free scan and retains
/// its offset. Execution materializes each reached plan once from those
/// validated bytes; unexecuted plans do not require owned node/edge vectors.
#[derive(Clone, Debug, Default)]
pub(crate) struct Plans {
    eager: Vec<DecisionPlan>,
    wire: Option<WirePlans>,
}

#[derive(Clone)]
struct WirePlans {
    bytes: crate::langfile::compact::Bytes,
    /// Absolute language file offset of each proven plan record.
    offsets: Box<[usize]>,
    cells: Box<[std::sync::OnceLock<Box<DecisionPlan>>]>,
}

impl std::fmt::Debug for WirePlans {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WirePlans")
            .field("plans", &self.offsets.len())
            .finish_non_exhaustive()
    }
}

impl Plans {
    pub(crate) fn len(&self) -> usize {
        self.wire
            .as_ref()
            .map_or(self.eager.len(), |w| w.offsets.len())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The plan, decoding a language file record on first use. The record was
    /// proven at load, so a decode failure means a corrupted mapping; the
    /// runtime refuses it (`plan`), never reads it as "no action".
    pub(crate) fn get(&self, index: usize) -> Result<&DecisionPlan, PlanError> {
        let Some(wire) = &self.wire else {
            return self.eager.get(index).ok_or(PlanError::Absent);
        };
        let cell = wire.cells.get(index).ok_or(PlanError::Absent)?;
        if let Some(plan) = cell.get() {
            return Ok(&**plan);
        }
        let plan = crate::langfile::decode_plan(wire.bytes.as_slice(), wire.offsets[index])
            .map_err(|_| PlanError::Undecodable)?;
        Ok(&**cell.get_or_init(|| Box::new(plan)))
    }

    pub(crate) fn iter(&self) -> PlanIter<'_> {
        PlanIter {
            plans: self,
            next: 0,
        }
    }

    pub(crate) fn iter_mut(&mut self) -> std::slice::IterMut<'_, DecisionPlan> {
        self.materialize();
        self.eager.iter_mut()
    }

    #[cfg_attr(
        not(feature = "compiler"),
        expect(
            dead_code,
            reason = "Only compiler passes append to owned deferred plans."
        )
    )]
    pub(crate) fn push(&mut self, plan: DecisionPlan) {
        self.materialize();
        self.eager.push(plan);
    }

    /// Mutation (compiler passes only) needs owned plans: decode every record.
    fn materialize(&mut self) {
        let Some(wire) = self.wire.take() else {
            return;
        };
        let WirePlans {
            bytes,
            offsets,
            cells,
        } = wire;
        self.eager = cells
            .into_vec()
            .into_iter()
            .zip(offsets.iter())
            .map(|(cell, &offset)| match cell.into_inner() {
                Some(plan) => *plan,
                None => match crate::langfile::decode_plan(bytes.as_slice(), offset) {
                    Ok(plan) => plan,
                    Err(_) => unreachable!("language file plans are proven at load"),
                },
            })
            .collect();
    }
}

/// Why `Plans::get` returned no plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanError {
    /// No plan has this index.
    Absent,
    /// A language file record failed to decode.
    Undecodable,
}

/// The runtime's plan lookup: an undecodable record refuses the parse as a
/// resource failure (as `materialize` refuses to continue); an absent one is
/// "no action".
pub(super) fn plan<'a>(
    plans: &'a Plans,
    decision: u32,
    control: Option<&dyn Control>,
    pos: u32,
) -> Option<&'a DecisionPlan> {
    match plans.get(decision as usize) {
        Ok(plan) => Some(plan),
        Err(PlanError::Absent) => None,
        Err(PlanError::Undecodable) => {
            if let Some(control) = control {
                control.refuse(RefusalKind::Resource, Phase::Recognize, pos);
            }
            None
        }
    }
}

impl PartialEq for Plans {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for Plans {}

pub(crate) struct PlanIter<'a> {
    plans: &'a Plans,
    next: usize,
}

impl<'a> Iterator for PlanIter<'a> {
    type Item = &'a DecisionPlan;
    fn next(&mut self) -> Option<&'a DecisionPlan> {
        let plan = self.plans.get(self.next).ok()?;
        self.next += 1;
        Some(plan)
    }
}

impl<'a> IntoIterator for &'a Plans {
    type Item = &'a DecisionPlan;
    type IntoIter = PlanIter<'a>;
    fn into_iter(self) -> PlanIter<'a> {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Plans {
    type Item = &'a mut DecisionPlan;
    type IntoIter = std::slice::IterMut<'a, DecisionPlan>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl DeferredTables {
    /// Replace the compiled plans (minimization renumbers shared decisions).
    #[cfg(feature = "compiler")]
    pub(crate) fn set_plans(&mut self, plans: Vec<DecisionPlan>) {
        self.plans = Plans {
            eager: plans,
            wire: None,
        };
    }

    /// Plans proven by the language file decoder, materialized on first use.
    pub(crate) fn from_wire(bytes: crate::langfile::compact::Bytes, offsets: Vec<usize>) -> Self {
        let cells = offsets.iter().map(|_| std::sync::OnceLock::new()).collect();
        Self {
            plans: Plans {
                eager: Vec::new(),
                wire: Some(WirePlans {
                    bytes,
                    offsets: offsets.into_boxed_slice(),
                    cells,
                }),
            },
            bound: true,
            facts: crate::derived::Derived::default(),
            #[cfg(feature = "compiler")]
            symbols: Vec::new(),
        }
    }

    /// Number of compiled decisions.
    #[must_use]
    pub fn len(&self) -> usize {
        self.plans.len()
    }

    /// Whether the grammar needed no deferred decisions.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    /// Mechanism and proof statistics of `decision`, if it exists.
    #[must_use]
    pub fn summary(&self, decision: u32) -> Option<DecisionSummary> {
        self.plans.get(decision as usize).ok().map(|p| p.summary)
    }

    /// Bind compiler symbols to the caller-observable vocabulary once.
    ///
    /// # Errors
    /// A missing public id, double binding, or two public-identical symbols that
    /// would require different decision edges. Such ambiguity is never hidden.
    #[cfg(feature = "compiler")]
    pub fn remap_symbols(
        &mut self,
        id: impl Fn(crate::grammar::Sym) -> Option<SymbolId>,
    ) -> Result<(), crate::compile::CompileError> {
        use crate::compile::CompileError;
        if self.bound {
            return Err(CompileError::new(
                "resolve",
                "decision symbols already bound",
            ));
        }
        let ids = self
            .symbols
            .iter()
            .map(|&sym| {
                id(sym).ok_or_else(|| {
                    CompileError::new("resolve", format!("missing public id for {sym:?}"))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        for (p, plan) in self.plans.iter_mut().enumerate() {
            if let Some(start) = &mut plan.recognizer {
                start.token = *ids
                    .get(usize::from(start.token))
                    .ok_or_else(|| CompileError::new("resolve", "bad recognizer start symbol"))?;
            }
            for (n, node) in plan.nodes.iter_mut().enumerate() {
                for edge in &mut node.edges {
                    for symbol in edge.tokens.iter_mut().flatten() {
                        *symbol = *ids.get(usize::from(*symbol)).ok_or_else(|| {
                            CompileError::new(
                                "resolve",
                                format!("bad symbol in decision {p} node {n}"),
                            )
                        })?;
                    }
                }
                node.edges
                    .sort_by(|a, b| (&a.tokens, a.reuse).cmp(&(&b.tokens, b.reuse)));
                if node.edges.windows(2).any(|e| {
                    e[0].tokens == e[1].tokens
                        && e[0].reuse == e[1].reuse
                        && (e[0].target != e[1].target
                            || e[0].cursors != e[1].cursors
                            || e[0].group != e[1].group)
                }) {
                    return Err(CompileError::new(
                        "resolve",
                        format!(
                            "decision {p} node {n}: public-identical tokens have distinct continuations"
                        ),
                    ));
                }
                node.edges.dedup();
            }
        }
        self.bound = true;
        Ok(())
    }
}

/// Maximum number of independent byte/scanner streams in a compiled decision.
/// The compiler and language file decoder reject larger register banks explicitly.
pub const MAX_DECISION_REGISTERS: usize = 16;

const CACHE_LIMIT: usize = 16_384;
const INITIAL_SLOTS: usize = 256;
const EMPTY_CURSOR: ProbeCursor = ProbeCursor {
    pos: 0,
    snapshot: 0,
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct MemoKey {
    decision: u32,
    node: u32,
    len: u8,
    cursors: [ProbeCursor; MAX_DECISION_REGISTERS],
}

impl MemoKey {
    fn hash(&self) -> usize {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |word: u64| {
            hash = (hash ^ word).wrapping_mul(0x100_0000_01b3);
        };
        mix(u64::from(self.decision));
        mix(u64::from(self.node));
        mix(u64::from(self.len));
        for cursor in &self.cursors[..usize::from(self.len)] {
            mix(u64::from(cursor.pos));
            mix(cursor.snapshot as u64);
        }
        #[allow(clippy::cast_possible_truncation)]
        let slot = hash as usize;
        slot
    }
}

struct MemoEntry {
    key: MemoKey,
    done: bool,
    outcome: Option<Action>,
}

/// Per-parse memo: bounded decision outcomes and input-sized group endpoints.
/// Outcome slots, entries and writeback indices are reserved once. Group calls
/// retain one exact endpoint per recognizer/start cursor to avoid nested rescans.
/// A full outcome cache transparently uses ordinary deterministic traversal.
#[derive(Default)]
pub struct DecisionCache {
    slots: Vec<u32>,
    entries: Vec<MemoEntry>,
    path: Vec<u32>,
    // An input-sized bracket index, shared across all decision plans. None is a
    // pending/failed summary; Some is the exact post-group scanner cursor.
    groups: crate::fasthash::FastMap<(u32, ProbeCursor), Option<ProbeCursor>>,
    recognizers: recognizer::Cache,
}

impl DecisionCache {
    /// Invalidate source/scanner-local keys while retaining allocation capacity.
    pub(crate) fn clear(&mut self) {
        // Reset only the slots the entries occupy when they are few: an
        // all-zero table is what `visit` builds on first use, so lookups are
        // unchanged, and the 128 KB re-fill is skipped (it ran per compaction).
        if !self.slots.is_empty() && self.entries.len() * 16 <= self.slots.len() {
            let mask = self.slots.len() - 1;
            for (id, entry) in self.entries.iter().enumerate() {
                let mut slot = entry.key.hash() & mask;
                let mut found = false;
                for _ in 0..self.slots.len() {
                    if self.slots[slot] as usize == id + 1 {
                        self.slots[slot] = 0;
                        found = true;
                        break;
                    }
                    slot = (slot + 1) & mask;
                }
                if !found {
                    self.slots.clear();
                    break;
                }
            }
        } else {
            self.slots.clear();
        }
        self.entries.clear();
        self.path.clear();
        self.groups.clear();
        self.recognizers.clear();
    }

    fn grow_slots(&mut self, control: Option<&dyn Control>, byte: u32) -> bool {
        let new_cap = if self.slots.is_empty() {
            INITIAL_SLOTS
        } else {
            (self.slots.len() * 2).min(CACHE_LIMIT * 2)
        };
        for _ in 0..new_cap / INITIAL_SLOTS {
            if !permit(control, Phase::Recognize, byte, INITIAL_SLOTS) {
                return false;
            }
        }
        self.slots.clear();
        self.slots.resize(new_cap, 0);
        let mask = new_cap - 1;
        for (id, entry) in self.entries.iter().enumerate() {
            let mut slot = entry.key.hash() & mask;
            while self.slots[slot] != 0 {
                slot = (slot + 1) & mask;
            }
            self.slots[slot] = u32::try_from(id + 1).unwrap_or(u32::MAX);
        }
        true
    }

    // Some(None) is either a cached error or a repeat of an unresolved exact
    // configuration. Both terminate; collisions always compare the full key.
    #[allow(
        clippy::large_types_passed_by_value,
        clippy::option_option,
        clippy::cast_possible_truncation
    )]
    fn visit(
        &mut self,
        key: MemoKey,
        control: Option<&dyn Control>,
        byte: u32,
    ) -> Option<Option<Action>> {
        if self.slots.is_empty() && !self.grow_slots(control, byte) {
            return Some(None);
        }
        let hash = key.hash();
        let mut slot = hash & (self.slots.len() - 1);
        loop {
            if !permit(control, Phase::Recognize, byte, 1) {
                return Some(None);
            }
            let id = self.slots[slot];
            if id == 0 {
                if self.entries.len() == CACHE_LIMIT {
                    return None;
                }
                if (self.entries.len() + 1) * 2 > self.slots.len()
                    && self.slots.len() < CACHE_LIMIT * 2
                {
                    if !self.grow_slots(control, byte) {
                        return Some(None);
                    }
                    let mask = self.slots.len() - 1;
                    slot = hash & mask;
                    while self.slots[slot] != 0 {
                        slot = (slot + 1) & mask;
                    }
                }
                let id = u32::try_from(self.entries.len()).ok()?;
                self.entries.push(MemoEntry {
                    key,
                    done: false,
                    outcome: None,
                });
                self.slots[slot] = id + 1;
                self.path.push(id);
                return None;
            }
            let entry = &self.entries[(id - 1) as usize];
            if entry.key == key {
                return Some(if entry.done { entry.outcome } else { None });
            }
            slot = (slot + 1) & (self.slots.len() - 1);
        }
    }

    fn finish(
        &mut self,
        outcome: Option<Action>,
        control: Option<&dyn Control>,
        byte: u32,
    ) -> Option<()> {
        for &id in &self.path {
            if !permit(control, Phase::Recognize, byte, 1) {
                return None;
            }
            let entry = &mut self.entries[id as usize];
            entry.done = true;
            entry.outcome = outcome;
        }
        self.path.clear();
        Some(())
    }
}

/// A byte position together with an interned, immutable scanner snapshot.
/// Equal cursors must denote equal scanner states, not merely equal byte offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProbeCursor {
    /// Next byte to lex.
    pub pos: u32,
    /// Driver-owned canonical scanner snapshot identity (zero without a scanner).
    pub snapshot: usize,
}

/// A buffered token and its post-token scanner cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProbeToken {
    /// First non-extra token in the requested mode.
    pub token: Token,
    /// Position and scanner snapshot after this token and preceding extras.
    pub after: ProbeCursor,
    /// Extra tokens skipped before `token` (whitespace separators excluded).
    pub extras: u16,
}

/// Execute a compiled decision with mode-specific, independently buffered cursors.
///
/// A failed probe eliminates that mode's candidates only. The driver interns equal
/// scanner snapshots and caches by (cursor, lexical mode, external mode). Register
/// transfers are compiled data: runtime never shifts/reduces a candidate parser.
#[must_use]
pub fn choose(
    tables: &DeferredTables,
    decision: u32,
    cache: &mut DecisionCache,
    probe: impl FnMut(StateId, ProbeCursor) -> Option<ProbeToken>,
    start: ProbeCursor,
) -> Option<Action> {
    choose_with_control(tables, decision, cache, probe, start, None)
}

/// Execute under shared permission, including epsilon transitions and memo work.
pub fn choose_with_control(
    tables: &DeferredTables,
    decision: u32,
    cache: &mut DecisionCache,
    probe: impl FnMut(StateId, ProbeCursor) -> Option<ProbeToken>,
    start: ProbeCursor,
    control: Option<&dyn Control>,
) -> Option<Action> {
    let outcome = walk(tables, decision, cache, probe, start, control);
    if control.is_some_and(|c| c.failure().is_some()) {
        cache.clear();
        return None;
    }
    if cache.finish(outcome, control, start.pos).is_none() {
        cache.clear();
        return None;
    }
    outcome
}

mod memo;
pub(in crate::parse) mod normal;
mod recognizer;
pub(crate) mod version_law;

#[derive(Clone, Copy, Debug)]
pub(super) struct RepairWitness {
    pub eof: bool,
    pub cost: u32,
    pub leaf_body_closer: Option<super::facts::MissingEffect>,
    pub dynamic: i32,
    // Same ordinary production, LR head and extent enclosing the retained fork.
    pub closed: Option<ClosedPrefix>,
    /// Enclosure retained by the winning repair, not by another explored path.
    pub selected: Option<ClosedPrefix>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ClosedPrefix {
    pub production: u32,
    pub state: StateId,
    pub start: u32,
    pub end: u32,
    pub cost: u32,
    pub dynamic: i32,
}

impl ClosedPrefix {
    fn compare(self, other: Self, prefix: i64, other_prefix: i64) -> Option<std::cmp::Ordering> {
        ((self.production, self.state, self.start, self.end)
            == (other.production, other.state, other.start, other.end))
            .then(|| {
                other.cost.cmp(&self.cost).then_with(|| {
                    (i128::from(prefix) + i128::from(self.dynamic))
                        .cmp(&(i128::from(other_prefix) + i128::from(other.dynamic)))
                })
            })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ProofUse {
    Select,
    Replay,
}

/// Input owns scanner observations and repair probes. A plain callback has
/// no geometry, so public state-only callers never invent repair costs.
pub(super) trait Probe {
    fn token(&mut self, state: StateId, from: ProbeCursor) -> Option<ProbeToken>;
    fn at_input_end(&self, _at: ProbeCursor) -> bool {
        false
    }
    fn keyword_as_word(&self, _lexed_in: StateId, _state: StateId, _token: Token) -> Option<Token> {
        None
    }
    fn certain(&self) -> bool {
        true
    }
    fn unrecognized_after(&mut self, _from: ProbeCursor, _plan: &DecisionPlan) -> bool {
        false
    }
    fn normal_path(&mut self) -> Option<&mut normal::Path> {
        None
    }
    fn repair_available(&self) -> bool {
        false
    }
    fn admits_resume(&self, _state: StateId, _symbol: SymbolId) -> bool {
        false
    }
    fn repair_joined_available(&self, _from: ProbeCursor, _look: ProbeToken) -> bool {
        false
    }
    fn repair_joined(
        &mut self,
        _states: Vec<(Vec<super::facts::State>, i64)>,
        _from: ProbeCursor,
        _look: Option<ProbeToken>,
        _displaced_owner: bool,
        _usage: ProofUse,
    ) -> Option<usize> {
        None
    }
    fn extras(
        &mut self,
        _state: StateId,
        _from: ProbeCursor,
        _look: ProbeToken,
    ) -> Option<Vec<super::facts::State>> {
        None
    }
    fn returns_context(&self) -> Option<&[super::facts::State]> {
        self.context()
    }
    fn context(&self) -> Option<&[super::facts::State]> {
        None
    }
    fn failed_context(&self) -> Option<&[super::facts::State]> {
        None
    }
    fn initial(&self) -> Option<Token> {
        None
    }
    fn repair(
        &mut self,
        _states: Option<Vec<super::facts::State>>,
        _prefix: usize,
        _from: ProbeCursor,
        _look: Option<ProbeToken>,
    ) -> Option<RepairWitness> {
        None
    }
}

impl<F: FnMut(StateId, ProbeCursor) -> Option<ProbeToken>> Probe for F {
    fn token(&mut self, state: StateId, from: ProbeCursor) -> Option<ProbeToken> {
        self(state, from)
    }
}

pub(super) fn choose_with_probe(
    language: &crate::language::Language,
    decision: u32,
    cache: &mut DecisionCache,
    mut probe: impl Probe,
    start: ProbeCursor,
    caller: &[StateId],
    control: Option<&dyn Control>,
) -> Option<Action> {
    if !permit(control, Phase::Recognize, start.pos, 1) {
        return None;
    }
    let compiled = plan(&language.deferred.plans, decision, control, start.pos)?;
    if compiled.recognizer.is_none() {
        let ordinary = choose_with_control(
            &language.deferred,
            decision,
            cache,
            |state, from| probe.token(state, from),
            start,
            control,
        );
        if compiled.summary.mechanism == Mechanism::RuleOrder
            && ordinary.is_some()
            && ordinary.as_ref() == compiled.actions.first()
            && probe
                .initial()
                .is_some_and(|t| t.symbol == crate::language::END)
            && let Some(states) = probe.context()
        {
            let selected = compiled.repaired_end(language, states, control, start.pos);
            if control.is_some_and(|c| c.failure().is_some()) {
                cache.clear();
                return None;
            }
            return selected.or(ordinary);
        }
        // A finite DFA proves an ordinary winner, not that the conflict token
        // itself was damaged. Only a real caller may follow its cached input
        // to the later failed boundary with the same tree-free recognizer.
        if ordinary.is_some()
            || (probe.context().is_none() && probe.failed_context().is_none())
            || !probe.repair_available()
            || probe.initial().is_none_or(|token| token.end == token.start)
            || !probe.unrecognized_after(start, compiled)
            || !probe.certain()
            || control.is_some_and(|c| c.failure().is_some())
        {
            return ordinary;
        }
    }
    let outcome = recognizer::choose(
        language, decision, cache, &mut probe, start, caller, control,
    );
    if control.is_some_and(|c| c.failure().is_some()) {
        cache.clear();
        return None;
    }
    outcome
}

#[allow(clippy::too_many_lines)]
fn walk(
    tables: &DeferredTables,
    decision: u32,
    cache: &mut DecisionCache,
    mut probe: impl FnMut(StateId, ProbeCursor) -> Option<ProbeToken>,
    start: ProbeCursor,
    control: Option<&dyn Control>,
) -> Option<Action> {
    if !tables.bound {
        return None;
    }
    let plan = plan(&tables.plans, decision, control, start.pos)?;
    let mut node_id = 0usize;
    let mut cursors = [EMPTY_CURSOR; MAX_DECISION_REGISTERS];
    cursors[0] = start;
    let mut cursor_count = 1usize;
    // Frames are compiled return addresses + memo keys, not parser stacks or
    // saved cursor banks. The live stream count remains at most sixteen.
    let mut groups: Vec<(u32, (u32, ProbeCursor))> = Vec::new();
    let mut checkpoint = (node_id, cursors, cursor_count, groups.len());
    let mut power = 1usize;
    let mut distance = 0usize;
    loop {
        if !permit(control, Phase::Recognize, cursors[0].pos, 1) {
            return None;
        }
        let node = plan.nodes.get(node_id)?;
        // A final-action memo is context free only outside a group call. Group
        // bodies instead memoize their endpoint, independent of their callers.
        if groups.is_empty() {
            let key = MemoKey {
                decision,
                node: u32::try_from(node_id).ok()?,
                len: u8::try_from(cursor_count).ok()?,
                cursors,
            };
            if let Some(outcome) = cache.visit(key, control, cursors[0].pos) {
                return outcome;
            }
        }
        if let Some(winner) = node.winner {
            if !groups.is_empty() {
                return None;
            }
            return plan
                .actions
                .get(usize::from(winner))
                .copied()
                .filter(|a| !matches!(a, Action::Deferred { .. }));
        }
        // The tuple is factored into single-probe nodes to avoid a Cartesian
        // alphabet explosion. Keep the vector format in the language file explicit.
        if node.probes.is_empty() {
            let [edge] = node.edges.as_slice() else {
                return None;
            };
            if edge.group != GroupOp::Return
                || !edge.tokens.is_empty()
                || edge.cursors.as_slice() != [0]
                || cursor_count != 1
            {
                return None;
            }
            let (return_to, key) = groups.pop()?;
            cache.groups.insert(key, Some(cursors[0]));
            node_id = return_to as usize;
            // No consuming call can recur at the same cursor; epsilon returns
            // strictly decrease the summary-stack depth.
            continue;
        }
        let [request] = node.probes.as_slice() else {
            return None;
        };
        let from = *cursors[..cursor_count].get(usize::from(request.cursor))?;
        let result = probe(request.state, from);
        if control.is_some_and(|c| c.failure().is_some()) {
            return None;
        }
        if result.as_ref().is_some_and(|r| {
            r.token.start < from.pos || r.token.end < r.token.start || r.after.pos != r.token.end
        }) {
            return None;
        }
        let mut symbol = None;
        for edge in &node.edges {
            if !permit(control, Phase::Recognize, from.pos, 1) {
                return None;
            }
            if let Some(result) = &result
                && edge.tokens.as_slice() == [Some(result.token.symbol)]
            {
                symbol = Some(result.token.symbol);
                break;
            }
        }
        // A token outside this candidate mode's action alphabet is the same
        // failed component as a lexical miss; other components remain live.
        let after = symbol.and_then(|_| result.as_ref().map(|r| r.after));
        let reuse = after
            .and_then(|after| cursors[..cursor_count].iter().position(|c| *c == after))
            .and_then(|i| u16::try_from(i).ok());
        let mut selected = None;
        for edge in &node.edges {
            if !permit(control, Phase::Recognize, from.pos, 1) {
                return None;
            }
            if edge.tokens.as_slice() == [symbol] && edge.reuse == reuse {
                selected = Some(edge);
                break;
            }
        }
        let edge = selected?;
        let next_count = edge.cursors.len();
        if next_count > MAX_DECISION_REGISTERS {
            return None;
        }
        let mut next = [EMPTY_CURSOR; MAX_DECISION_REGISTERS];
        for (target, &source) in edge.cursors.iter().enumerate() {
            let source = usize::from(source);
            next[target] = if source == cursor_count {
                after?
            } else {
                *cursors[..cursor_count].get(source)?
            };
        }
        let old_count = cursor_count;
        cursors = next;
        cursor_count = next_count;
        node_id = edge.target as usize;
        match edge.group {
            GroupOp::None => {}
            GroupOp::Call { return_to, summary } => {
                // This is the induction guard: summary recursion always consumes
                // an opener. No return frame may hide an independent cursor bank.
                if old_count != 1 || cursor_count != 1 || cursors[0].pos <= from.pos {
                    return None;
                }
                let key = (summary, cursors[0]);
                if let Some(endpoint) = cache.groups.get(&key) {
                    cursors[0] = (*endpoint)?;
                    node_id = return_to as usize;
                } else {
                    cache.groups.insert(key, None);
                    groups.push((return_to, key));
                }
            }
            GroupOp::Return => {
                if old_count != 1 || cursor_count != 1 || edge.cursors.as_slice() != [0] {
                    return None;
                }
                let (return_to, key) = groups.pop()?;
                cache.groups.insert(key, Some(cursors[0]));
                node_id = return_to as usize;
            }
        }
        // Brent cycle detection uses one fixed-size register checkpoint, no
        // replay or growing history. Checking the *transferred* cursor bank also
        // catches corrupt edges that discard a consuming probe's output. A
        // lagging candidate catching up is not a cycle and is never rejected.
        distance = distance.saturating_add(1);
        // Equal cursor banks and depth imply equal frames: replacing a frame
        // requires a call, and every call strictly advances the joined cursor.
        if checkpoint.0 == node_id
            && checkpoint.1 == cursors
            && checkpoint.2 == cursor_count
            && checkpoint.3 == groups.len()
        {
            return None;
        }
        if distance == power {
            checkpoint.0 = node_id;
            checkpoint.1 = cursors;
            checkpoint.2 = cursor_count;
            checkpoint.3 = groups.len();
            power = power.saturating_mul(2);
            distance = 0;
        }
    }
}
