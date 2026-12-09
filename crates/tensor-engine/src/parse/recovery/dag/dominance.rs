//! Two-regime Pareto dominance, shallow-return layout protection, and
//! packed `RepairEdge` schema for `RecoveryDag`.
//! Layer 1 inside `dag/` (depends on `budget`, `facts`, `frontier`, `machine`).

use super::budget::{LOOKAHEAD_CONFIRM, MAX_PRUNE_SPREAD};
use super::super::facts::{MISSING, RECOVERY_COST};
use super::super::frontier::OriginSpan;
use super::super::machine::{Head, StackId};
use crate::language::SymbolId;
use crate::parse::deferred::ProbeCursor;
use crate::table::StateId;
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct SavedErrorListId(pub(crate) u32);

/// Compact owner-set mask tracking `joined_seeds` across deduplicated merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct JoinedSeedMask {
    pub(crate) low: u64,
    pub(crate) overflow: bool,
}

impl JoinedSeedMask {
    #[must_use]
    pub(crate) const fn from_owner(owner: usize) -> Self {
        if owner < 64 {
            Self {
                low: 1_u64 << owner,
                overflow: false,
            }
        } else {
            Self {
                low: 0,
                overflow: true,
            }
        }
    }

    #[must_use]
    pub(crate) const fn union(self, other: Self) -> Self {
        Self {
            low: self.low | other.low,
            overflow: self.overflow || other.overflow,
        }
    }

    pub(crate) fn insert_owner(&mut self, owner: usize) {
        *self = self.union(Self::from_owner(owner));
    }
}

pub(crate) const EDGE_HALTED_RAW: u16 = 1 << 0;
pub(crate) const EDGE_PUBLIC_LEAF: u16 = 1 << 1;
pub(crate) const EDGE_CONTEXTUAL_END: u16 = 1 << 2;
pub(crate) const EDGE_EOF_SUB_SKIP: u16 = 1 << 3;
pub(crate) const EDGE_NORMAL_PATH: u16 = 1 << 4;
pub(crate) const EDGE_LAYOUT_CROSSED: u16 = 1 << 5;
pub(crate) const EDGE_RECOVERY_RUN: u16 = 1 << 6;
pub(crate) const EDGE_SWAPPED_AT_MERGE: u16 = 1 << 7;
pub(crate) const EDGE_CONTAINED_REPAIR: u16 = 1 << 8;
pub(crate) const EDGE_COMPLETE_SUFFIX: u16 = 1 << 9;
pub(crate) const EDGE_IN_ERROR: u16 = 1 << 10;
pub(crate) const EDGE_PAUSED: u16 = 1 << 11;

/// Lossless `Copy` representation of one frontier derivation edge inside an
/// `EquivalenceClass`.
#[derive(Clone, Copy)]
pub(crate) struct RepairEdge {
    pub(crate) head: Head,
    pub(crate) cost: u32,
    pub(crate) dynamic: i32,
    pub(crate) line_penalty: u32,
    pub(crate) visible_weight: u32,
    pub(crate) error_bytes: u32,
    pub(crate) missing_count: u16,
    pub(crate) skipped_count: u16,
    pub(crate) confirmed_clean_shifts: u16,
    pub(crate) stack_depth_non_extra: u16,
    pub(crate) owner: u16,
    pub(crate) nodes: u32,
    pub(crate) birth: u32,
    pub(crate) payload_idx: u32,
    pub(crate) pack_group: u16,
    pub(crate) pack_pos: u8,
    pub(crate) saved_errors_head: Option<SavedErrorListId>,
    pub(crate) joined_seeds: JoinedSeedMask,
    pub(crate) flags: u16,
    pub(crate) origin: Option<OriginSpan>,
    pub(crate) halted_raw: Option<StackId>,
    pub(crate) public_leaf: Option<(usize, usize)>,
    pub(crate) contextual_end: Option<(ProbeCursor, StateId, SymbolId)>,
}

impl RepairEdge {
    #[must_use]
    pub(crate) const fn in_error(&self) -> bool {
        (self.flags & EDGE_IN_ERROR) != 0
    }

    #[must_use]
    pub(crate) const fn effective_cost(&self) -> u32 {
        if (self.flags & EDGE_PAUSED) != 0 {
            self.cost.saturating_add(RECOVERY_COST)
        } else {
            self.cost
        }
    }

    #[must_use]
    pub(crate) const fn is_pure_structural(&self) -> bool {
        self.missing_count == 0
    }
}

const fn edge_pareto_le(a: &RepairEdge, b: &RepairEdge) -> bool {
    a.cost <= b.cost
        && a.dynamic >= b.dynamic
        && a.line_penalty <= b.line_penalty
        && a.visible_weight <= b.visible_weight
        && a.missing_count <= b.missing_count
        && a.skipped_count <= b.skipped_count
        && a.error_bytes <= b.error_bytes
}

/// Exact 7-metric Pareto dominance relation within a compatible equivalence bucket.
#[cfg(all(test, feature = "compiler"))]
#[must_use]
pub(crate) const fn dominates(a: &RepairEdge, b: &RepairEdge) -> bool {
    edge_pareto_le(a, b)
}

#[must_use]
pub(crate) const fn strictly_dominates(a: &RepairEdge, b: &RepairEdge) -> bool {
    edge_pareto_le(a, b) && !edge_pareto_le(b, a)
}

/// EOF / short-tail (`remaining_non_extra_tokens < 2`) grading tuple used when
/// fewer than `LOOKAHEAD_CONFIRM` clean shifts remain before `END`.
#[must_use]
pub(crate) const fn eof_short_tail_key(
    edge: &RepairEdge,
    missing_penalty: u32,
) -> (u32, u32, u32, Reverse<i32>) {
    let adjusted_cost = edge
        .cost
        .saturating_add((edge.missing_count as u32).saturating_mul(missing_penalty));
    (
        adjusted_cost,
        edge.line_penalty,
        edge.visible_weight,
        Reverse(edge.dynamic),
    )
}

/// Protect pure-structural (`missing_count == 0`) `ErrorMode` skip branches at
/// differing layout snapshots against immediate `depth == 1` error-bearing returns
/// before the skip branch reaches a layout boundary or delimiter sync.
#[must_use]
pub(crate) const fn shallow_return_layout_blocked(a: &RepairEdge, b: &RepairEdge) -> bool {
    !a.in_error()
        && b.in_error()
        && b.missing_count == 0
        && b.skipped_count <= 2
        && (b.flags & EDGE_LAYOUT_CROSSED) == 0
        && a.head.cursor.snapshot != b.head.cursor.snapshot
        && a.stack_depth_non_extra == 1
        && a.error_bytes > 0
}

/// Cross-class two-regime Pareto dominance predicate (`MAX_PRUNE_SPREAD = 4000`).
///
/// Guarantees:
/// - Synthetic `missing_count > 0` branches NEVER prune `missing_count == 0` non-error
///   structural branches via the legacy `1800` cliff.
/// - On mid-stream tails (`remaining_non_extra_tokens >= 2`), synthetic `missing_count > 0`
///   branches must confirm `>= LOOKAHEAD_CONFIRM` clean shifts AND clear `MAX_PRUNE_SPREAD`.
/// - On short tails near EOF (`remaining_non_extra_tokens < 2`), impossible future shifts
///   are not required; short-tail grading uses cost + missing/line/visible/dynamic.
#[must_use]
pub(crate) fn cross_class_dominates(
    a: &RepairEdge,
    b: &RepairEdge,
    remaining_non_extra_tokens: u32,
    end_byte: u32,
    has_eof_sub: bool,
) -> bool {
    if has_eof_sub && a.head.cursor.pos >= end_byte && b.head.cursor.pos < end_byte {
        return false;
    }
    if shallow_return_layout_blocked(a, b) {
        return false;
    }

    let a_cost = a.effective_cost();
    let b_cost = b.effective_cost();
    if a_cost >= b_cost {
        return false;
    }

    let a_err = a.in_error();
    let b_err = b.in_error();
    if !a_err && b_err {
        return true;
    }
    if a_err != b_err {
        return false;
    }

    if a.missing_count > 0 && b.missing_count == 0 {
        if remaining_non_extra_tokens >= u32::from(LOOKAHEAD_CONFIRM) {
            return a.confirmed_clean_shifts >= LOOKAHEAD_CONFIRM
                && b_cost.saturating_sub(a_cost) > MAX_PRUNE_SPREAD;
        }
        return b_cost
            .saturating_sub(a_cost)
            .saturating_mul(a.nodes.saturating_add(1))
            > super::super::facts::MAX_COST_DIFFERENCE
            && eof_short_tail_key(a, MISSING) < eof_short_tail_key(b, MISSING);
    }

    let a_contained = (a.flags & EDGE_CONTAINED_REPAIR) != 0;
    let a_complete = (a.flags & EDGE_COMPLETE_SUFFIX) != 0;
    let complete_bonus = !a_err && a_complete && a.head.cursor == b.head.cursor;
    if !a_err && a_contained && !complete_bonus {
        return false;
    }

    let spread = if b.missing_count == 0
        && (a.missing_count > 0
            || (a.nodes < u32::from(LOOKAHEAD_CONFIRM)
                && a.confirmed_clean_shifts < LOOKAHEAD_CONFIRM))
    {
        MAX_PRUNE_SPREAD
    } else {
        super::super::facts::MAX_COST_DIFFERENCE
    };
    let adj_nodes = a.nodes.saturating_add(u32::from(complete_bonus));
    b_cost
        .saturating_sub(a_cost)
        .saturating_mul(adj_nodes.saturating_add(1))
        > spread
}
