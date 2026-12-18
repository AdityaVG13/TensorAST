//! Frontier condensation, order-independent dominance, origin tracking, and twin-merge arbitration.
//! Layer 3 in `facts -> machine -> frontier -> eof -> nominate -> session -> publish`.
//! Never imports `Builder` or higher layers (`eof`, `nominate`, `session`, `publish`).

mod dispute;
mod dominance;
mod enclosure;
mod twin;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NomineePlacement {
    Added(usize),
    Packed(usize),
    AtCapacity,
}

#[cfg(all(test, feature = "compiler"))]
pub(super) use super::facts::MAX_COST_DIFFERENCE;
#[cfg(all(test, feature = "compiler"))]
pub(super) use dominance::{SavedErrorFrame, snapshot_dominates};
pub(in crate::parse) use dominance::progress_dominates;
#[cfg(feature = "shadow_audit")]
pub(super) use dominance::better_exists;
pub(super) use dominance::{
    Frontier, FrontierSeed, InsertedPeer, IslandCrossings, OriginSpan, PastTag, Policy,
    SessionConfig, SessionResult, SessionStats, completed_suffix,
    restore_error_frame, returned_frontier, save_error_frame,
};
pub(super) use dispute::meets_recovered_duplicate;
pub(super) use enclosure::{
    MissingForkTarget, fork_missing_returns, prefer_unfinished_eof_twin, prefer_unfinished_twin,
};
pub(super) use twin::{
    absorb_reduced, arbitrate_twin_on_reduce, compare_closed_peer_skip, distinct_shift_callers,
    pair_repairs, prefers_twin_over_primary, push_nominee, resolve_pausing_twin, same_enclosure, same_repair,
    step_twin_non_reduce,
};

#[cfg(feature = "shadow_audit")]
use dominance::prune_dominated_frontiers;
#[cfg(feature = "shadow_audit")]
use super::machine::{HeadPhase, Machine};
#[cfg(feature = "shadow_audit")]
use crate::control::{Refusal, Work};
#[cfg(feature = "shadow_audit")]
use crate::parse::deferred::version_law::MAX_VERSIONS;
#[cfg(feature = "shadow_audit")]
use crate::parse::input::Input;
#[cfg(feature = "shadow_audit")]
use std::cmp::{Ordering, Reverse};

#[cfg(feature = "shadow_audit")]
fn peers_can_merge(
    machine: &Machine<'_>,
    left: &Frontier,
    right: &Frontier,
    separate_owners: bool,
) -> bool {
    let no_saved = right.saved_errors.is_empty() && left.saved_errors.is_empty();
    let ei = right.in_error();
    let pi = matches!(right.head.phase, HeadPhase::PausedAtError);
    let pj = matches!(left.head.phase, HeadPhase::PausedAtError);
    let xi = right.head.in_extra();
    let phase_compatible = no_saved && ((!ei && !left.in_error()) || (pi && pj));
    let owners_compatible = !separate_owners
        || left.owner == right.owner
        || (left.effective_cost() == right.effective_cost()
            && left.head.dynamic == right.head.dynamic
            && left
                .origin
                .zip(right.origin)
                .is_some_and(|(a, b)| a.same_closed(b)));
    phase_compatible
        && owners_compatible
        && left.state(machine) == right.state(machine)
        && left.head.cursor == right.head.cursor
        && left.head.in_extra() == xi
        && left.effective_cost() == right.effective_cost()
        && (left.effective_cost() == 0
            || left.head.dynamic == right.head.dynamic
            || xi
            || !distinct_shift_callers(machine, left.head, right.head))
}

#[cfg(feature = "shadow_audit")]
struct CondenseCtx<'a, 'm, 's, 'i, 'c> {
    machine: &'a mut Machine<'m>,
    input: &'a Input<'s, 'i, 'c>,
    work: Work<'a>,
    separate_owners: bool,
    settled_out: &'a mut Option<usize>,
    stats: &'a mut SessionStats,
}

#[cfg(feature = "shadow_audit")]
impl CondenseCtx<'_, '_, '_, '_, '_> {
    fn try_merge_peer(
        &mut self,
        live: &mut Vec<Frontier>,
        j: usize,
        i: usize,
    ) -> Result<bool, Refusal> {
        if pair_repairs(self.machine, live, j, i)
            || !peers_can_merge(self.machine, &live[j], &live[i], self.separate_owners)
        {
            return Ok(false);
        }
        let ei = live[i].in_error();
        let pi = matches!(live[i].head.phase, HeadPhase::PausedAtError);
        let pj = matches!(live[j].head.phase, HeadPhase::PausedAtError);
        let xi = live[i].head.in_extra();
        let rank_i = (live[i].effective_cost(), Reverse(live[i].head.dynamic));
        let rank_j = (live[j].effective_cost(), Reverse(live[j].head.dynamic));
        let right_wins = rank_i < rank_j;
        let tied = rank_i == rank_j;
        let settled_owner = self.separate_owners
            && tied
            && live[j].owner != live[i].owner
            && live[j]
                .origin
                .zip(live[i].origin)
                .is_some_and(|(a, b)| a.same_closed(b));
        let paused_enclosure = tied
            && pj
            && pi
            && live[j]
                .head
                .look
                .zip(live[i].head.look)
                .is_some_and(|(a, b)| a.token == b.token && a.after == b.after)
            && same_enclosure(self.machine, &live[j], &live[i], self.work)?;
        if pi && !paused_enclosure {
            return Ok(false);
        }
        let removed = live.remove(i);
        if right_wins || paused_enclosure {
            live[j] = removed;
        } else if settled_owner {
            if removed.owner < live[j].owner {
                live[j] = removed;
            }
            *self.settled_out = Some(live[j].owner);
        } else if tied && !ei && !xi && live[j].effective_cost() > 0 {
            // Settle closed-group-vs-skip merges immediately (`recover_versions_owner::join_predecessor`)
            // before retaining an equal-cost twin in `alt`.
            let settled_skip = if !self.separate_owners {
                compare_closed_peer_skip(self.machine, self.input, &live[j], &removed, self.work)?
            } else {
                Ordering::Equal
            };
            match settled_skip {
                Ordering::Greater => {}
                Ordering::Less => {
                    live[j] = removed;
                }
                Ordering::Equal => {
                    absorb_equal_twin(self.machine, &mut live[j], removed, self.work)?;
                }
            }
        }
        self.stats.merges += 1;
        Ok(true)
    }

    fn merge_congruent_frontiers(&mut self, live: &mut Vec<Frontier>) -> Result<(), Refusal> {
        let mut i = 0;
        while i < live.len() {
            self.work.require(live[i].head.cursor.pos as usize, 1)?;
            let mut merged_away = false;
            for j in 0..i {
                if self.try_merge_peer(live, j, i)? {
                    merged_away = true;
                    break;
                }
            }
            if !merged_away {
                i += 1;
            }
        }
        Ok(())
    }
}

#[cfg(feature = "shadow_audit")]
fn absorb_equal_twin(
    machine: &mut Machine<'_>,
    host: &mut Frontier,
    mut removed: Frontier,
    work: Work<'_>,
) -> Result<(), Refusal> {
    if same_enclosure(machine, host, &removed, work)?
        || prefers_twin_over_primary(machine, host, &removed, work)?
    {
        let mut old_primary = std::mem::replace(host, removed);
        host.alt = None;
        host.swapped_at_merge = true;
        old_primary.alt = None;
        old_primary.swapped_at_merge = false;
        host.alt = Some(Box::new(old_primary));
    } else if host.alt.is_none() {
        removed.alt = None;
        removed.swapped_at_merge = false;
        host.swapped_at_merge = false;
        host.alt = Some(Box::new(removed));
    }
    Ok(())
}

/// Condense live frontiers: remove dead heads, merge congruent `(state, cursor, phase)`
/// peers (retaining equal-cost/dynamic twins in `alt`), apply order-independent dominance
/// pruning, and bound the frontier set to `MAX_VERSIONS`.
#[cfg(feature = "shadow_audit")]
#[allow(clippy::too_many_arguments)]
pub(super) fn condense_frontiers(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    work: Work<'_>,
    live: &mut Vec<Frontier>,
    separate_owners: bool,
    settled_out: &mut Option<usize>,
    stats: &mut SessionStats,
) -> Result<u32, Refusal> {
    // 1. Remove halted or finished heads.
    live.retain(|f| {
        !matches!(
            f.head.phase,
            HeadPhase::Halted | HeadPhase::Finished { .. }
        )
    });

    // 2. Exact frontier merge at identical (state, cursor, snapshot, in_error, in_extra).
    CondenseCtx {
        machine,
        input,
        work,
        separate_owners,
        settled_out,
        stats,
    }
    .merge_congruent_frontiers(live)?;

    // 3. Snapshot-evaluated, order-independent dominance pruning (no-op for < 2 frontiers).
    if live.len() < 2 {
        return Ok(live.first().filter(|f| !f.in_error()).map_or(u32::MAX, |f| f.cost));
    }
    let has_eof_sub = live.iter().any(|f| f.eof_substituted_skip);
    prune_dominated_frontiers(machine, input.end_byte(), has_eof_sub, work, live, stats)?;

    // 4. Transitive total ordering & bounded MAX_VERSIONS eviction.
    live.sort_by_key(|f| f.transitive_key());
    if live.len() > MAX_VERSIONS {
        stats.evictions += (live.len() - MAX_VERSIONS) as u32;
        live.truncate(MAX_VERSIONS);
    }

    let min_clean = live
        .iter()
        .filter(|f| !f.in_error())
        .map(|f| f.cost)
        .min()
        .unwrap_or(u32::MAX);
    Ok(min_clean)
}
