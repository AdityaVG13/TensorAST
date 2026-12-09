//! Deterministic fuel accounting and beam-eviction bounds for `RecoveryDag`.
//! Layer 0 inside `dag/` (depends only on `crate::control`).

use super::super::facts::MAX_PASTS;
use crate::control::{Refusal, Work};
use crate::parse::deferred::version_law::MAX_VERSIONS;
use std::cmp::Reverse;

/// Maximum Pareto-undominated edges packed into a single `EquivalenceClass`
/// (replaces legacy single-slot `alt: Option<Box<Frontier>>`).
pub(crate) const MAX_PACKED_EDGES: usize = 4;

/// Maximum active `EquivalenceClass` buckets retained per recovery round.
pub(crate) const MAX_ACTIVE_CLASSES: usize = 16;

/// Overflow admission ceiling paired with [`MAX_ACTIVE_CLASSES`] before eviction.
const DAG_OVERFLOW_ROOM: usize = MAX_ACTIVE_CLASSES + 2;

/// Minimum beam slots reserved for pure structural (`missing_count == 0`) classes.
pub(crate) const MIN_PURE_STRUCTURAL_SLOTS: usize = 4;

/// Clean lookahead shifts required before a `missing_count > 0` branch may prune
/// a `missing_count == 0` branch on mid-stream tails (`remaining >= 2`).
pub(crate) const LOOKAHEAD_CONFIRM: u16 = 2;

/// Cross-regime cost spread threshold retiring the legacy `1800` cost cliff.
pub(crate) const MAX_PRUNE_SPREAD: u32 = 4000;

/// Maximum non-extra stack frames walked during bucket-collision verification.
pub(crate) const STACK_VERIFY_DEPTH: usize = 16;

/// Maximum `pasts` handles retained per `ErrorMode` frontier in `RecoveryDag` mode
/// (raises legacy `MAX_PASTS = 16` without allowing unbounded O(N^2) fuel blowup).
const DAG_MAX_PASTS: usize = 64;

/// Deterministic total eviction rank for an `EquivalenceClass`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EvictionRank {
    pub(crate) in_error: bool,
    pub(crate) best_cost: u32,
    pub(crate) best_dynamic: i32,
    pub(crate) best_line_plus_visible: u32,
    pub(crate) best_missing_count: u16,
    pub(crate) best_error_bytes: u32,
    pub(crate) seq_id: u32,
}

impl EvictionRank {
    #[must_use]
    fn sort_key(self) -> (bool, u32, Reverse<i32>, u32, u16, u32, u32) {
        (
            self.in_error,
            self.best_cost,
            Reverse(self.best_dynamic),
            self.best_line_plus_visible,
            self.best_missing_count,
            self.best_error_bytes,
            self.seq_id,
        )
    }
}

impl Ord for EvictionRank {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl PartialOrd for EvictionRank {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Charge recovery DAG fuel deterministically against `Work`.
pub(crate) fn charge_work(work: Work<'_>, pos: u32, units: usize) -> Result<(), Refusal> {
    work.require(pos as usize, units.max(1))
}

/// Whether `RecoveryDag` rules are active for the current parse invocation.
///
/// Active by default in all builds; `ShadowMode::RecoveryDag` evaluates the legacy
/// `Frontier` path side-by-side when compiled with `--features shadow_audit`.
#[inline]
pub(in crate::parse::recovery) fn recovery_dag_active() -> bool {
    #[cfg(feature = "shadow_audit")]
    {
        !super::super::shadow::legacy_recovery_dag_active()
    }
    #[cfg(not(feature = "shadow_audit"))]
    {
        true
    }
}

#[inline]
pub(in crate::parse::recovery) fn max_packed_edges() -> usize {
    if recovery_dag_active() {
        MAX_PACKED_EDGES
    } else {
        2
    }
}

#[inline]
pub(in crate::parse::recovery) fn active_beam_cap() -> usize {
    if recovery_dag_active() {
        MAX_ACTIVE_CLASSES
    } else {
        MAX_VERSIONS
    }
}

#[inline]
pub(in crate::parse::recovery) fn overflow_room() -> usize {
    if recovery_dag_active() {
        DAG_OVERFLOW_ROOM
    } else {
        MAX_VERSIONS + 2
    }
}

#[inline]
pub(in crate::parse::recovery) fn pasts_cap() -> usize {
    if recovery_dag_active() {
        DAG_MAX_PASTS
    } else {
        MAX_PASTS
    }
}
