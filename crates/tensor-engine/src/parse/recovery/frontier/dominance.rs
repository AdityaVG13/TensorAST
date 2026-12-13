//! Frontier state types, origin tracking, snapshot-evaluated DAG dominance,
//! and return-pricing predicates. Leaf module in `frontier/` (zero sibling deps).

use crate::control::{Phase, Refusal, Work};
use crate::language::{Language, SymbolId};
use crate::parse::actions::eager_reduction;
#[cfg(feature = "shadow_audit")]
use crate::parse::deferred::version_law::MAX_VERSIONS;
use crate::parse::deferred::{ClosedPrefix, ProbeCursor, normal};
use crate::parse::recovery::facts::{MAX_COST_DIFFERENCE, RECOVERY_COST, State, TREE};
use crate::parse::recovery::machine::{Head, HeadPhase, Machine, StackId, StackValue};
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::parse::recovery) enum Policy {
    /// Snapshot-evaluated, permutation-invariant DAG dominance (`1800` margin + contained-repair guard).
    TransitiveProgress,
}

/// Tracks whether a recovery plan encloses the disputed fork region of a deferred conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::parse::recovery) struct OriginSpan {
    pub start: u32,
    pub end: u32,
    pub live: bool,
    pub closed: Option<ClosedPrefix>,
}

impl OriginSpan {
    pub(in crate::parse::recovery) fn from_prefix(states: &[State], prefix: usize) -> Option<Self> {
        let index = prefix.checked_sub(1)?;
        let state = states.iter().filter(|s| !s.extra).nth(index)?;
        (state.end > state.start).then_some(Self {
            start: state.start,
            end: state.end,
            live: true,
            closed: None,
        })
    }

    pub(in crate::parse::recovery) fn disputed(states: &[(Vec<State>, i64)]) -> Option<Self> {
        let [(left, a), (right, b)] = states else {
            return None;
        };
        if a == b {
            return None;
        }
        let prefix = left.iter().zip(right).take_while(|(x, y)| x == y).count();
        let (left, right) = (&left[prefix..], &right[prefix..]);
        let suffix = left
            .iter()
            .rev()
            .zip(right.iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let mut spans = left[..left.len() - suffix]
            .iter()
            .chain(&right[..right.len() - suffix])
            .filter(|s| !s.extra && s.end > s.start);
        let first = spans.next()?;
        let (start, end) = spans.fold((first.start, first.end), |(start, end), s| {
            (start.min(s.start), end.max(s.end))
        });
        Some(Self {
            start,
            end,
            live: true,
            closed: None,
        })
    }

    pub(in crate::parse::recovery) fn observe_reduce(
        &mut self,
        language: &Language,
        reduced: StackValue,
        action: Action,
        cost: u32,
        dynamic: i32,
    ) {
        if let Action::Reduce { production, .. } = action
            && self.live
            && language.is_visible(reduced.symbol)
            && reduced.span.0 <= self.start
            && reduced.span.1 >= self.end
            && (reduced.span.0 < self.start || reduced.span.1 > self.end)
        {
            self.closed = Some(ClosedPrefix {
                production,
                state: reduced.state,
                start: reduced.span.0,
                end: reduced.span.1,
                cost,
                dynamic,
            });
        }
    }

    pub(in crate::parse::recovery) fn same_closed(self, other: Self) -> bool {
        matches!(
            (self.closed, other.closed),
            (Some(a), Some(b))
                if (a.production, a.state, a.start, a.end, a.cost, a.dynamic)
                    == (b.production, b.state, b.start, b.end, b.cost, b.dynamic)
        )
    }
}

#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct PastTag {
    pub owner: usize,
    pub origin: Option<OriginSpan>,
    pub is_twin: bool,
    pub unowned_alias: bool,
    pub floor_depth: usize,
}

#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct FrontierSeed {
    pub head: Head,
    pub owner: usize,
    pub origin: Option<OriginSpan>,
}

#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct SessionConfig {
    pub policy: Policy,
    pub complete: bool,
    pub separate_owners: bool,
    pub linked_return: bool,
}

#[derive(Clone, Copy, Default)]
pub(in crate::parse::recovery) struct IslandCrossings {
    /// Active error island discarded a zero-width layout close (`_dedent`)
    /// that changed the scanner checkpoint (`recover_versions_owner::discarded_layout_close`).
    pub layout: bool,
    /// Active error island already skipped an external scanner recovery run
    /// (`scan::is_recovery_run`), e.g. Kotlin `_multiline_string_content`.
    pub recovery_run: bool,
}

/// Saved outer `ErrorMode` bookkeeping pushed when entering a nonterminal extra frame from
/// inside an active error island, and restored verbatim on `Extra::Leave` back to `ErrorMode`.
#[derive(Clone)]
pub(in crate::parse::recovery) struct SavedErrorFrame {
    pub pasts: Vec<Head>,
    pub past_tags: Vec<PastTag>,
    pub island_span: Option<(u32, u32)>,
    pub island_cost: u32,
    pub island_trees: u32,
    pub island_skips: u32,
    pub island_origin: ProbeCursor,
    pub island_crossings: IslandCrossings,
    pub public_leaf: Option<(usize, usize)>,
    pub outer_cost: u32,
}

pub(in crate::parse::recovery) fn save_error_frame(frontier: &mut Frontier) {
    frontier.saved_errors.push(SavedErrorFrame {
        pasts: std::mem::take(&mut frontier.pasts),
        past_tags: std::mem::take(&mut frontier.past_tags),
        island_span: frontier.island_span.take(),
        island_cost: std::mem::replace(&mut frontier.island_cost, 0),
        island_trees: std::mem::replace(&mut frontier.island_trees, 0),
        island_skips: std::mem::replace(&mut frontier.island_skips, 0),
        island_origin: frontier.island_origin,
        island_crossings: std::mem::take(&mut frontier.island_crossings),
        public_leaf: frontier.public_leaf.take(),
        outer_cost: frontier.cost,
    });
}

pub(in crate::parse::recovery) fn restore_error_frame(frontier: &mut Frontier) {
    if let Some(saved) = frontier.saved_errors.pop() {
        frontier.pasts = saved.pasts;
        frontier.past_tags = saved.past_tags;
        frontier.island_span = saved.island_span;
        frontier.island_cost = saved.island_cost;
        frontier.island_trees = saved.island_trees;
        frontier.island_skips = saved.island_skips;
        frontier.island_origin = saved.island_origin;
        frontier.island_crossings = saved.island_crossings;
        frontier.public_leaf = saved.public_leaf;
        frontier.cost = saved.outer_cost;
    }
}

#[derive(Clone)]
pub(in crate::parse::recovery) struct Frontier {
    pub head: Head,
    pub owner: usize,
    pub origin: Option<OriginSpan>,
    pub cost: u32,
    pub nodes: u32,
    pub pops: u32,
    pub error_start: u32,
    pub stalls: u8,
    pub island_span: Option<(u32, u32)>,
    pub island_cost: u32,
    pub island_trees: u32,
    pub island_skips: u32,
    pub island_origin: ProbeCursor,
    pub island_crossings: IslandCrossings,
    /// Bounded merged twin sharing `(state, cursor, cost, dynamic)` until a reduction parts them.
    pub alt: Option<Box<Frontier>>,
    pub birth: u32,
    /// Bounded O(1)-shared potential-reduction pasts held only while in `ErrorMode`.
    pub pasts: Vec<Head>,
    pub past_tags: Vec<PastTag>,
    /// Additional deferred-owner seeds joining the first error island on entry.
    pub joined_seeds: Vec<FrontierSeed>,
    /// Normal-path repeat witness captured by `deferred::returns` for replay restoration.
    pub normal_path: normal::Path,
    /// Unreduced pre-projection stack captured only when recording a halted EOF forest.
    pub halted_raw: Option<StackId>,
    /// Captured hidden-leaf-to-visible-unit promotion (`recover_versions_finish_cost::captured_error_leaf`):
    /// `(leaf_depth_non_extra, past_idx)` preferring the projected public leaf past below `leaf_depth`.
    pub public_leaf: Option<(usize, usize)>,
    /// Stack head reached by an EOF-only contextual reduction (`recover_versions::contextual_end`).
    pub contextual_end: Option<(ProbeCursor, StateId, SymbolId)>,
    pub saved_errors: Vec<SavedErrorFrame>,
    /// True when `prefers_twin_over_primary` / `same_enclosure` already promoted the absorbed twin
    /// ahead of the original primary at merge time (prevents double-swapping on subsequent reduce).
    pub swapped_at_merge: bool,
    /// True when this frontier forked/skipped an EOF-substituted scanner run to `end_byte`,
    /// preserving competing shorter-token pre-EOF recovery branches from premature retirement.
    pub eof_substituted_skip: bool,
}

impl Frontier {
    pub(in crate::parse::recovery) fn in_error(&self) -> bool {
        matches!(
            self.head.phase,
            HeadPhase::ErrorMode(_) | HeadPhase::PausedAtError
        )
    }

    /// Total cost including the pending recovery charge of a paused frontier
    /// (`ErrorMode` already includes `RECOVERY_COST + island_cost` in `self.cost`).
    pub(in crate::parse::recovery) fn effective_cost(&self) -> u32 {
        if matches!(self.head.phase, HeadPhase::PausedAtError) {
            self.cost.saturating_add(RECOVERY_COST)
        } else {
            self.cost
        }
    }

    pub(in crate::parse::recovery) fn state(&self, machine: &Machine<'_>) -> StateId {
        machine.arena.stack(self.head.stack).value.state
    }

    pub(in crate::parse::recovery) const fn status_cost(cost: u32, paused: bool) -> u32 {
        if paused {
            cost.saturating_add(RECOVERY_COST + TREE)
        } else {
            cost
        }
    }

    fn comparison_cost(&self) -> u32 {
        Self::status_cost(
            self.cost,
            matches!(self.head.phase, HeadPhase::PausedAtError),
        )
    }

    /// Strict total transitive ordering key (antisymmetric & order-independent):
    /// `!in_error` before `in_error`, lower comparison cost, higher `dynamic`, then arrival `birth`.
    pub(in crate::parse::recovery) fn transitive_key(&self) -> (bool, u32, Reverse<i32>, u32) {
        (
            self.in_error(),
            self.comparison_cost(),
            Reverse(self.head.dynamic),
            self.birth,
        )
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(in crate::parse::recovery) struct SessionStats {
    pub rounds: usize,
    pub pops_emitted: u32,
    pub missing_emitted: u32,
    pub skips_emitted: u32,
    pub merges: u32,
    pub paused_retired: u32,
    pub evictions: u32,
    #[cfg(all(test, feature = "compiler"))]
    pub multiple_live_rounds: usize,
    #[cfg(all(test, feature = "compiler"))]
    pub checked_pairs: usize,
    #[cfg(all(test, feature = "compiler"))]
    pub reused_pairs: usize,
    #[cfg(all(test, feature = "compiler"))]
    pub last_admission: Option<(usize, usize, super::NomineePlacement)>,
}

pub(in crate::parse::recovery) struct SessionResult {
    pub winner: Head,
    pub owner: usize,
    pub cost: u32,
    pub eof_halt: Option<bool>,
    pub closed: Option<ClosedPrefix>,
    pub selected: Option<ClosedPrefix>,
    pub normal_path: normal::Path,
    #[cfg_attr(not(test), allow(dead_code))]
    pub stats: SessionStats,
}

/// Metadata for a `MISSING` frontier nominated in the current `expand_first_paused` round,
/// used by `eof_insertion_competitor` and `insertion_competitor` to price prospective
/// `ReturnToCaller` targets accurately against the newly inserted peer.
#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct InsertedPeer {
    pub host_idx: usize,
    pub pre_stack: StackId,
    pub root_progress: Option<u32>,
}

/// Construct a clean resumed/returned frontier sharing zero error-island state.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn returned_frontier(
    head: Head,
    tag: PastTag,
    cost: u32,
    nodes: u32,
    pops: u32,
    error_start: u32,
    alt: Option<Box<Frontier>>,
    birth: u32,
) -> Frontier {
    Frontier {
        head,
        owner: tag.owner,
        origin: tag.origin,
        cost,
        nodes,
        pops,
        error_start,
        stalls: 0,
        island_span: None,
        island_cost: 0,
        island_trees: 0,
        island_skips: 0,
        island_origin: head.cursor,
        island_crossings: IslandCrossings::default(),
        alt,
        birth,
        pasts: Vec::new(),
        past_tags: Vec::new(),
        joined_seeds: Vec::new(),
        normal_path: normal::Path::default(),
        halted_raw: None,
        public_leaf: None,
        contextual_end: None,
        saved_errors: Vec::new(),
        swapped_at_merge: false,
        eof_substituted_skip: false,
    }
}

/// Progress-weighted dominance predicate: `cheaper < cost` and `(cost - cheaper) * (nodes + 1) > 1800`.
pub(in crate::parse) fn progress_dominates(cheaper: u32, nodes: u32, cost: u32) -> bool {
    cheaper < cost && (cost - cheaper).saturating_mul(nodes.saturating_add(1)) > MAX_COST_DIFFERENCE
}

/// Snapshot-evaluated, strictly acyclic dominance predicate over immutable round snapshots.
///
/// Tuple: `(in_error, effective_cost, nodes, contained_unresumed_repair)`.
/// Every dominance edge strictly increases `effective_cost`, so the dominance graph over any
/// finite frontier set is guaranteed to be a DAG (irreflexive, antisymmetric, cycle-free)
/// and evaluating `exists j: snapshot_dominates(S[j], S[i])` is 100% permutation-invariant.
#[cfg(any(all(test, feature = "compiler"), feature = "shadow_audit"))]
pub(in crate::parse::recovery) fn snapshot_dominates(
    (a_err, a_cost, a_nodes, a_contained): (bool, u32, u32, bool),
    (b_err, b_cost, _b_nodes, _b_contained): (bool, u32, u32, bool),
) -> bool {
    if !a_err && b_err {
        return a_cost < b_cost;
    }
    if a_err != b_err {
        return false;
    }
    if !a_err && a_contained {
        return false;
    }
    progress_dominates(a_cost, a_nodes, b_cost)
}

#[cfg(feature = "shadow_audit")]
#[derive(Clone, Copy)]
struct ReturnPriceQuery {
    self_cursor: ProbeCursor,
    self_cost: u32,
    estimate: u32,
    pos: u32,
    insertion: Option<(usize, u32, u32)>,
    new_resumes: Option<usize>,
}

#[cfg(feature = "shadow_audit")]
fn peer_prices_out_return(
    machine: &Machine<'_>,
    other: &Frontier,
    query: ReturnPriceQuery,
    k: usize,
) -> Result<bool, Refusal> {
    if other.head.cursor.pos < query.pos
        || matches!(
            other.head.phase,
            HeadPhase::Halted | HeadPhase::Finished { .. }
        )
    {
        return Ok(false);
    }
    if let Some(first_new) = query.new_resumes
        && k >= first_new
        && !other.in_error()
        && other.cost < query.self_cost
        && other.head.cursor == query.self_cursor
    {
        return Ok(false);
    }
    let oc = other.effective_cost();
    if let Some((host, nodes, discarded_marker)) = query.insertion
        && k == host
        && !other.in_error()
        && other.head.cursor == query.self_cursor
    {
        let pop_cost = query.estimate.saturating_add(discarded_marker);
        return Ok(progress_dominates(oc, nodes, pop_cost));
    }
    if other.in_error() {
        return Ok(false);
    }
    Ok(progress_dominates(oc, other.nodes, query.estimate)
        && ((query.new_resumes.is_none() && other.head.cursor.pos > query.pos)
            || !machine.has_unresumed_contained_repair(other.head.stack, other.head.cursor.pos)?))
}

/// True when an active clean frontier or finished document strictly prices out a prospective
/// return of `estimate` cost at `pos`.
#[cfg(feature = "shadow_audit")]
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn better_exists(
    machine: &Machine<'_>,
    live: &[Frontier],
    finished: &Option<(Frontier, bool)>,
    self_idx: usize,
    estimate: u32,
    pos: u32,
    insertion: Option<(usize, u32, u32)>,
    new_resumes: Option<usize>,
) -> Result<bool, Refusal> {
    if let Some((fin, _)) = finished
        && fin.cost <= estimate
    {
        return Ok(true);
    }
    let query = ReturnPriceQuery {
        self_cursor: live[self_idx].head.cursor,
        self_cost: live[self_idx]
            .cost
            .saturating_sub(live[self_idx].island_cost),
        estimate,
        pos,
        insertion,
        new_resumes,
    };
    for (k, other) in live.iter().enumerate() {
        if k != self_idx && peer_prices_out_return(machine, other, query, k)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A completed, scanner-free public handle above a live in-session repaired value is real
/// progress for a cost comparison at the same cursor (`recover_versions_owner::completed_suffix`).
pub(in crate::parse::recovery) fn completed_suffix(
    machine: &Machine<'_>,
    frontier: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if frontier.cost == 0
        || frontier.head.look.is_some()
        || frontier.in_error()
        || frontier.head.in_extra()
        || matches!(
            frontier.head.phase,
            HeadPhase::Halted | HeadPhase::Finished { .. }
        )
    {
        return Ok(false);
    }
    let pos = frontier.head.cursor.pos;
    let state = frontier.state(machine);
    let Some(action @ Action::Reduce { child_count, .. }) = eager_reduction(
        machine.language(),
        state,
        pos,
        work.control(),
        Phase::Recover,
    ) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(false);
    };
    work.require_checkpoint(pos as usize)?;
    if child_count < 2 || machine.visible_nodes_for(action) == 0 {
        return Ok(false);
    }
    let Some((_, caller, slice)) = machine.reduce_handle_summary(frontier.head, child_count)?
    else {
        return Ok(false);
    };
    let handle_clean = slice
        .iter()
        .all(|s| s.flags & FLAG_EXTRA == 0 && !s.contained_err && s.span.0 < s.span.1);
    if !handle_clean {
        return Ok(false);
    }
    let mut cur = Some(caller);
    while let Some(id) = cur {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            return Ok(node.value.contained_err && node.value.err_cost > 0);
        }
        cur = node.parent;
    }
    Ok(false)
}

#[cfg(feature = "shadow_audit")]
#[derive(Clone, Copy)]
struct DominanceSnapshot {
    in_error: bool,
    effective_cost: u32,
    nodes: u32,
    cursor: ProbeCursor,
    contained: bool,
    complete: bool,
}

#[cfg(feature = "shadow_audit")]
const INLINE_DOMINANCE_CAP: usize = MAX_VERSIONS + 2;

#[cfg(feature = "shadow_audit")]
fn build_dominance_snapshot(
    machine: &Machine<'_>,
    f: &Frontier,
    work: Work<'_>,
) -> Result<DominanceSnapshot, Refusal> {
    let (contained, complete) = (
        !f.in_error() && machine.has_unresumed_contained_repair(f.head.stack, f.head.cursor.pos)?,
        completed_suffix(machine, f, work)?,
    );
    Ok(DominanceSnapshot {
        in_error: f.in_error(),
        effective_cost: f.comparison_cost(),
        nodes: f.nodes,
        cursor: f.head.cursor,
        contained,
        complete,
    })
}

#[cfg(feature = "shadow_audit")]
fn snapshot_pair_dominates(
    aj: DominanceSnapshot,
    bi: DominanceSnapshot,
    end_byte: u32,
    has_eof_sub: bool,
) -> bool {
    if has_eof_sub && aj.cursor.pos >= end_byte && bi.cursor.pos < end_byte {
        return false;
    }
    let complete_bonus = !aj.in_error
        && !bi.in_error
        && aj.effective_cost < bi.effective_cost
        && aj.cursor == bi.cursor
        && aj.complete;
    let adj_nodes = aj.nodes.saturating_add(u32::from(complete_bonus));
    let adj_contained = aj.contained && !complete_bonus;
    snapshot_dominates(
        (aj.in_error, aj.effective_cost, adj_nodes, adj_contained),
        (bi.in_error, bi.effective_cost, bi.nodes, bi.contained),
    )
}

#[cfg(feature = "shadow_audit")]
pub(super) fn prune_dominated_frontiers(
    machine: &Machine<'_>,
    end_byte: u32,
    has_eof_sub: bool,
    work: Work<'_>,
    live: &mut Vec<Frontier>,
    stats: &mut SessionStats,
) -> Result<(), Refusal> {
    const EMPTY: DominanceSnapshot = DominanceSnapshot {
        in_error: false,
        effective_cost: 0,
        nodes: 0,
        cursor: ProbeCursor {
            pos: 0,
            snapshot: 0,
        },
        contained: false,
        complete: false,
    };
    let mut inline = [EMPTY; INLINE_DOMINANCE_CAP];
    let mut overflow = Vec::new();
    let snaps: &[DominanceSnapshot] = if live.len() <= INLINE_DOMINANCE_CAP {
        for (slot, f) in inline.iter_mut().zip(live.iter()) {
            *slot = build_dominance_snapshot(machine, f, work)?;
        }
        &inline[..live.len()]
    } else {
        overflow.reserve(live.len());
        for f in live.iter() {
            overflow.push(build_dominance_snapshot(machine, f, work)?);
        }
        &overflow
    };
    let mut keep_bits = u16::MAX;
    let mut keep_overflow = if snaps.len() > u16::BITS as usize {
        vec![true; snaps.len()]
    } else {
        Vec::new()
    };
    for (i, &bi) in snaps.iter().enumerate() {
        let dominated = snaps
            .iter()
            .enumerate()
            .any(|(j, &aj)| i != j && snapshot_pair_dominates(aj, bi, end_byte, has_eof_sub));
        if dominated {
            if keep_overflow.is_empty() {
                keep_bits &= !(1u16 << i);
            } else {
                keep_overflow[i] = false;
            }
            stats.evictions += 1;
        }
    }
    let mut idx = 0usize;
    live.retain(|_| {
        let keep = if keep_overflow.is_empty() {
            (keep_bits & (1u16 << idx)) != 0
        } else {
            keep_overflow[idx]
        };
        idx += 1;
        keep
    });
    Ok(())
}
