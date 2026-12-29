//! The merged-version law (`resolve::continuation::versions` module doc),
//! shared by the finite product at compile time and the runtime recognizer
//! fallback (`recognizer.rs`), so both rank and merge readings identically.

#[cfg(feature = "compiler")]
use super::Handle;

/// One entry of a reading's reference version-list slot. Slots compare
/// lexicographically: plain order is version order.
pub(crate) type Slot = u32;

/// Ordered live versions after a token boundary. The independent
/// `decision_room_probe` keeps slots 0..5 and drops 6..7, even when only
/// a dropped slot could accept the later suffix.
pub(crate) const MAX_VERSIONS: usize = 6;

/// Keep the earliest version groups, not six readings of a merged version.
/// Input ranks already include the condense's dynamic-precedence ordering.
/// The fixed array needs no call-owned allocation.
pub(crate) fn retained_groups<K: Copy + Eq>(
    versions: impl Iterator<Item = (Slot, K)>,
) -> [Option<(Slot, K)>; MAX_VERSIONS] {
    let mut kept: [Option<(Slot, K)>; MAX_VERSIONS] = [None; MAX_VERSIONS];
    for (rank, group) in versions {
        if let Some(entry) = kept.iter_mut().flatten().find(|v| v.1 == group) {
            entry.0 = entry.0.min(rank);
        } else if kept[MAX_VERSIONS - 1].is_none_or(|v| rank < v.0) {
            kept[MAX_VERSIONS - 1] = Some((rank, group));
        }
        kept.sort_unstable_by_key(|entry| (entry.is_none(), entry.map_or(0, |v| v.0)));
    }
    kept
}

/// Write the spawned child slot for `rank` into `out`, reusing its capacity.
pub(crate) fn spawn_into(slot: &[Slot], rank: Slot, out: &mut Vec<Slot>) {
    out.clear();
    if rank == 0 {
        out.extend_from_slice(slot);
        return;
    }
    out.reserve(slot.len() + 2);
    out.push(slot.first().copied().unwrap_or(0).saturating_add(1));
    out.extend_from_slice(slot);
    out.push(rank);
}

/// The slot of a reading that took the action of version `rank` at a fork:
/// rank 0 keeps `slot`; rank `i` from slot `K` is `[K[0] + 1, K.., i]`.
#[cfg_attr(
    not(feature = "compiler"),
    expect(
        dead_code,
        reason = "Used by the compile-time continuation solver."
    )
)]
pub(crate) fn spawned(slot: &[Slot], rank: Slot) -> Vec<Slot> {
    let mut next = Vec::with_capacity(if rank == 0 { slot.len() } else { slot.len() + 2 });
    spawn_into(slot, rank, &mut next);
    next
}

/// Densify a round's version keys to their ranks among the distinct keys,
/// keeping their order: each reading's next slot is `[0, rank]`. `None` only
/// when a rank does not fit a [`Slot`].
#[cfg_attr(
    not(feature = "compiler"),
    expect(
        dead_code,
        reason = "Used by the compile-time continuation solver."
    )
)]
pub(crate) fn densify<K: Ord + Clone>(keys: &[K]) -> Option<Vec<Slot>> {
    densify_refs(keys)
}

/// Like [`densify`], without cloning `K`.
pub(crate) fn densify_refs<K: Ord>(keys: &[K]) -> Option<Vec<Slot>> {
    let n = keys.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| keys[a].cmp(&keys[b]));
    let mut ranks = vec![0; n];
    let mut rank: Slot = 0;
    for (pos, &idx) in order.iter().enumerate() {
        if pos > 0 && keys[order[pos - 1]] != keys[idx] {
            rank = rank.checked_add(1)?;
        }
        ranks[idx] = rank;
    }
    Some(ranks)
}

/// A later parked version retains its place when the active reduction reaches
/// its waiting state. Both lists contain one entry per original action.
pub(crate) fn place_after_hosts(
    processing: &[usize],
    order: &mut [usize],
    mut reaches: impl FnMut(usize, usize) -> bool,
) {
    order.copy_from_slice(processing);
    for (i, &active) in processing.iter().enumerate() {
        if let Some(&host) = processing[i + 1..]
            .iter()
            .find(|&&host| reaches(active, host))
        {
            let Some(from) = order.iter().position(|&v| v == active) else {
                unreachable!("action in processing order");
            };
            let Some(to) = order.iter().position(|&v| v == host) else {
                unreachable!("host in processing order");
            };
            order[from..=to].rotate_left(1);
        }
    }
}

/// The later path can pause at its splitting pop; the earlier one continues.
/// A shorter *earlier* walk already shifted and is not a waiting host. Return
/// the reduction index on each walk where the active path reaches the host.
pub(crate) fn meeting<T: PartialEq>(later: &[T], earlier: &[T]) -> Option<(usize, usize)> {
    if later.len() >= earlier.len() {
        return None;
    }
    let prefix = later
        .iter()
        .zip(earlier)
        .take_while(|(x, y)| x == y)
        .count();
    let rest = later.len() - prefix;
    later[prefix..]
        .eq(&earlier[earlier.len() - rest..])
        .then_some((prefix, earlier.len() - rest))
}

/// Whether the meeting node of two readings (their outermost differing
/// fork-enclosing handles, given outermost first) has one symbol and child
/// count: the merge then keeps the existing node without comparing.
#[cfg(feature = "compiler")]
pub(crate) fn same_meeting<'a, K: PartialEq + 'a>(
    a: impl Iterator<Item = &'a Handle<K>>,
    b: impl Iterator<Item = &'a Handle<K>>,
) -> bool {
    a.zip(b)
        .find(|(x, y)| x != y)
        .is_some_and(|(x, y)| x.symbol == y.symbol && x.children == y.children)
}
