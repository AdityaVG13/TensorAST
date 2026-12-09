//! One substrate, several contractions.
//!
//! A contraction walks selected binary edges from a source orbit and folds
//! every path weight with a caller-supplied semiring. The store is never
//! re-ingested: counting, reachability, shortest-path, witness, provenance and
//! temporal contractions all read the same edges. Candidates and uncertain
//! edges never contribute.
//!
//! A contraction is bounded by `max_edges`; `truncated` reports that the walk
//! stopped while further edges remained. Every result retains the selected
//! edge basis it inspected, so a caller can receipt the algebra's weights
//! rather than a bare scalar.

use crate::model::{CANDIDATE, Edge, RelationStore};
use std::collections::{BTreeMap, BTreeSet};
use tensor_identity::OrbitId;

/// Stable identity of one selected edge, used by provenance weights.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct EdgeId {
    source: Option<OrbitId>,
    target: OrbitId,
    family: Box<str>,
    group: Option<u32>,
    uncertain: bool,
    span: (usize, usize),
}

impl EdgeId {
    /// Source orbit, or `None` for a file-root expression.
    #[must_use]
    pub const fn source(&self) -> Option<OrbitId> {
        self.source
    }

    /// Target orbit.
    #[must_use]
    pub const fn target(&self) -> OrbitId {
        self.target
    }

    /// Relation family.
    #[must_use]
    pub fn family(&self) -> &str {
        &self.family
    }

    /// Candidate group, when this is a candidate edge.
    #[must_use]
    pub const fn group(&self) -> Option<u32> {
        self.group
    }

    /// Whether this edge is uncertain.
    #[must_use]
    pub const fn uncertain(&self) -> bool {
        self.uncertain
    }

    /// Relation span in the source file.
    #[must_use]
    pub fn span(&self) -> core::ops::Range<usize> {
        self.span.0..self.span.1
    }
}

impl From<&Edge> for EdgeId {
    fn from(edge: &Edge) -> Self {
        Self {
            source: edge.source(),
            target: edge.target(),
            family: edge.family().into(),
            group: edge.group(),
            uncertain: edge.uncertain(),
            span: (edge.evidence().span().start, edge.evidence().span().end),
        }
    }
}

/// A semiring over path weights plus the weight of one edge.
///
/// `add` combines alternatives; `mul` extends a path. `zero` is no result and
/// `one` is the empty path. Implementations may use saturating arithmetic; they
/// must stay deterministic for equal inputs.
pub trait Semiring {
    /// Aggregated path weight.
    type Weight: Clone + Eq;

    /// No path.
    fn zero(&self) -> Self::Weight;

    /// Empty path.
    fn one(&self) -> Self::Weight;

    /// Combine two alternatives.
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight;

    /// Extend a path by one edge.
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight;

    /// Weight contributed by one selected edge.
    fn edge(&self, edge: &Edge) -> Self::Weight;
}

/// Number of distinct paths, with saturating arithmetic.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counting;

impl Semiring for Counting {
    type Weight = u64;

    fn zero(&self) -> Self::Weight {
        0
    }
    fn one(&self) -> Self::Weight {
        1
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        left.saturating_add(*right)
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        left.saturating_mul(*right)
    }
    fn edge(&self, _: &Edge) -> Self::Weight {
        1
    }
}

/// Whether any path exists.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reachability;

impl Semiring for Reachability {
    type Weight = bool;

    fn zero(&self) -> Self::Weight {
        false
    }
    fn one(&self) -> Self::Weight {
        true
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        *left || *right
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        *left && *right
    }
    fn edge(&self, _: &Edge) -> Self::Weight {
        true
    }
}

/// Least number of edges; `u64::MAX` means unreachable.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShortestPath;

impl Semiring for ShortestPath {
    type Weight = u64;

    fn zero(&self) -> Self::Weight {
        u64::MAX
    }
    fn one(&self) -> Self::Weight {
        0
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        (*left).min(*right)
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        left.saturating_add(*right)
    }
    fn edge(&self, _: &Edge) -> Self::Weight {
        1
    }
}

/// Set of selected edges witnessed by a path family.
///
/// `None` means no path; `Some(empty)` is the empty path. Union is both
/// alternative and extension, so the result is a deterministic witness set
/// rather than a path multiplicity.
#[derive(Clone, Debug, Default)]
pub struct Witness;

impl Semiring for Witness {
    type Weight = Option<BTreeSet<EdgeId>>;

    fn zero(&self) -> Self::Weight {
        None
    }
    fn one(&self) -> Self::Weight {
        Some(BTreeSet::new())
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        match (left, right) {
            (None, None) => None,
            (Some(left), None) => Some(left.clone()),
            (None, Some(right)) => Some(right.clone()),
            (Some(left), Some(right)) => Some(left.union(right).cloned().collect()),
        }
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        Some(match (left, right) {
            (None, _) | (_, None) => return None,
            (Some(left), Some(right)) => left.union(right).cloned().collect(),
        })
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        Some(BTreeSet::from([EdgeId::from(edge)]))
    }
}

/// One bounded contraction result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contraction<W> {
    weight: W,
    basis: Vec<Edge>,
    truncated: bool,
}

impl<W> Contraction<W> {
    /// Aggregated weight.
    #[must_use]
    pub fn weight(&self) -> &W {
        &self.weight
    }

    /// Selected edges inspected while walking, sorted and unique, with their
    /// evidence retained.
    #[must_use]
    pub fn basis(&self) -> &[Edge] {
        &self.basis
    }

    /// Whether the walk hit `max_edges` while more edges remained.
    #[must_use]
    pub const fn truncated(&self) -> bool {
        self.truncated
    }
}

impl RelationStore {
    /// Contract selected edges from `source` to `target` under `semiring`.
    ///
    /// Paths are folded by dynamic programming, so cycles terminate at
    /// `max_edges` and multiplicity is preserved for counting/shortest-path
    /// algebras. The empty path contributes when `source == target`.
    #[must_use]
    pub fn contract<S: Semiring>(
        &self,
        source: OrbitId,
        target: OrbitId,
        max_edges: usize,
        semiring: &S,
    ) -> Contraction<S::Weight> {
        let mut current: BTreeMap<OrbitId, S::Weight> = BTreeMap::new();
        current.insert(source, semiring.one());
        let mut total = semiring.zero();
        if source == target {
            total = semiring.add(&total, &semiring.one());
        }
        let mut basis: BTreeMap<EdgeId, Edge> = BTreeMap::new();
        for _ in 0..max_edges {
            let mut next: BTreeMap<OrbitId, S::Weight> = BTreeMap::new();
            for (node, weight) in &current {
                for edge in self.source_range(*node) {
                    if !selected(edge) {
                        continue;
                    }
                    let weighted = semiring.mul(weight, &semiring.edge(edge));
                    let slot = next.entry(edge.target()).or_insert_with(|| semiring.zero());
                    *slot = semiring.add(slot, &weighted);
                    basis.insert(EdgeId::from(edge), edge.clone());
                }
            }
            if next.is_empty() {
                current = next;
                break;
            }
            if let Some(weight) = next.get(&target) {
                total = semiring.add(&total, weight);
            }
            current = next;
        }
        let truncated = current
            .keys()
            .any(|node| self.source_range(*node).iter().any(selected));
        Contraction {
            weight: total,
            basis: basis.into_values().collect(),
            truncated,
        }
    }
}

fn selected(edge: &Edge) -> bool {
    !edge.uncertain() && edge.family() != CANDIDATE
}

/// Least additive cost, with a caller-supplied per-edge cost.
///
/// Use this for min-plus contractions such as token-cost or risk-cost; the
/// weight vector remains the caller's, never an implicit confidence. Costs at
/// `u64::MAX` are the unreachable sentinel.
pub struct MinPlus<F> {
    cost: F,
}

impl<F> MinPlus<F> {
    /// Build with an edge-cost function.
    pub fn new(cost: F) -> Self {
        Self { cost }
    }
}

impl<F: Fn(&Edge) -> u64> Semiring for MinPlus<F> {
    type Weight = u64;

    fn zero(&self) -> Self::Weight {
        u64::MAX
    }
    fn one(&self) -> Self::Weight {
        0
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        (*left).min(*right)
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        left.saturating_add(*right)
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        (self.cost)(edge)
    }
}

/// Widest bottleneck path, with a caller-supplied per-edge capacity.
///
/// `zero` is no path, `one` is the unbounded empty path; `add` takes the wider
/// alternative and `mul` takes the narrower edge. Capacities are positive:
/// zero is the no-path sentinel.
pub struct MaxMin<F> {
    capacity: F,
}

impl<F> MaxMin<F> {
    /// Build with an edge-capacity function.
    pub fn new(capacity: F) -> Self {
        Self { capacity }
    }
}

impl<F: Fn(&Edge) -> u64> Semiring for MaxMin<F> {
    type Weight = u64;

    fn zero(&self) -> Self::Weight {
        0
    }
    fn one(&self) -> Self::Weight {
        u64::MAX
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        (*left).max(*right)
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        (*left).min(*right)
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        (self.capacity)(edge)
    }
}

/// Independent per-mille probability, with a caller-supplied edge weight.
///
/// Weights are clamped to `0..=10_000`; alternatives combine by independent
/// union and extensions multiply. The result is a weighted fact with the
/// contraction basis retained, not a silent scalar confidence.
pub struct Probability<F> {
    weight: F,
}

impl<F> Probability<F> {
    /// Build with a per-edge weight in basis points.
    pub fn new(weight: F) -> Self {
        Self { weight }
    }
}

impl<F: Fn(&Edge) -> u64> Semiring for Probability<F> {
    type Weight = u64;

    fn zero(&self) -> Self::Weight {
        0
    }
    fn one(&self) -> Self::Weight {
        10_000
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        let (a, b) = (*left, *right);
        u64::try_from(u128::from(a) + u128::from(b) - u128::from(a) * u128::from(b) / 10_000)
            .unwrap_or(10_000)
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        u64::try_from(u128::from(*left) * u128::from(*right) / 10_000).unwrap_or(10_000)
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        (self.weight)(edge).min(10_000)
    }
}

/// Set of reached target orbits, with the empty path represented by `Some(empty)`.
#[derive(Clone, Debug, Default)]
pub struct Set;

impl Semiring for Set {
    type Weight = Option<BTreeSet<OrbitId>>;

    fn zero(&self) -> Self::Weight {
        None
    }
    fn one(&self) -> Self::Weight {
        Some(BTreeSet::new())
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        match (left, right) {
            (None, None) => None,
            (Some(left), None) => Some(left.clone()),
            (None, Some(right)) => Some(right.clone()),
            (Some(left), Some(right)) => Some(left.union(right).copied().collect()),
        }
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        match (left, right) {
            (None, _) | (_, None) => None,
            (Some(left), Some(right)) => Some(left.union(right).copied().collect()),
        }
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        Some(BTreeSet::from([edge.target()]))
    }
}

/// Provenance polynomial: a map from a family-sequence label to path count.
///
/// `add` unions alternatives, `mul` convolves extensions, and each edge
/// contributes one monomial labelled by its family. The result is the
/// derivation distribution, not a scalar confidence.
#[derive(Clone, Copy, Debug, Default)]
pub struct Provenance;

impl Semiring for Provenance {
    type Weight = BTreeMap<Box<str>, u64>;

    fn zero(&self) -> Self::Weight {
        BTreeMap::new()
    }
    fn one(&self) -> Self::Weight {
        BTreeMap::from([(Box::from(""), 1)])
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        let mut out: BTreeMap<Box<str>, u64> = left.clone();
        for (label, count) in right {
            let slot = out.entry(label.clone()).or_insert(0);
            *slot = (*slot).saturating_add(*count);
        }
        out
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        let mut out: BTreeMap<Box<str>, u64> = BTreeMap::new();
        for (a, ca) in left {
            for (b, cb) in right {
                let label: Box<str> = if a.is_empty() {
                    b.clone()
                } else if b.is_empty() {
                    a.clone()
                } else {
                    format!("{a}*{b}").into()
                };
                let slot = out.entry(label).or_insert(0);
                *slot = (*slot).saturating_add((*ca).saturating_mul(*cb));
            }
        }
        out
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        BTreeMap::from([(Box::from(edge.family()), 1)])
    }
}

/// Temporal validity: a union of half-open intervals.
///
/// `add` unions alternatives, `mul` intersects extensions, `zero` is no
/// interval and `one` is the unbounded interval. Each edge contributes the
/// caller-supplied validity interval; a path is valid only where every edge is.
pub struct Temporal<F> {
    interval: F,
}

impl<F> Temporal<F> {
    /// Build with a per-edge validity interval.
    pub fn new(interval: F) -> Self {
        Self { interval }
    }
}

impl<F: Fn(&Edge) -> core::ops::Range<u64>> Semiring for Temporal<F> {
    type Weight = Vec<core::ops::Range<u64>>;

    fn zero(&self) -> Self::Weight {
        Vec::new()
    }
    fn one(&self) -> Self::Weight {
        std::iter::once(0..u64::MAX).collect()
    }
    fn add(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        let mut out = left.clone();
        out.extend(right.iter().cloned());
        normalize(&mut out);
        out
    }
    fn mul(&self, left: &Self::Weight, right: &Self::Weight) -> Self::Weight {
        let mut out = Vec::new();
        for a in left {
            for b in right {
                let start = a.start.max(b.start);
                let end = a.end.min(b.end);
                if start < end {
                    out.push(start..end);
                }
            }
        }
        normalize(&mut out);
        out
    }
    fn edge(&self, edge: &Edge) -> Self::Weight {
        let range = (self.interval)(edge);
        if range.start < range.end {
            vec![range]
        } else {
            Vec::new()
        }
    }
}

fn normalize(intervals: &mut Vec<core::ops::Range<u64>>) {
    intervals.sort_by_key(|range| (range.start, range.end));
    let mut out: Vec<core::ops::Range<u64>> = Vec::with_capacity(intervals.len());
    for range in intervals.drain(..) {
        if let Some(last) = out.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
            continue;
        }
        out.push(range);
    }
    *intervals = out;
}
