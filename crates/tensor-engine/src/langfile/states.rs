//! Bounded, validated encoding of caller-visible state identities.
#[cfg(feature = "compiler")]
use super::wire::Writer;
use super::{compact::Bytes, wire::Reader, Result};
use crate::states::{LookaheadOrder, Proven, PublicState, PublicStates, Rows, Transition};

#[cfg(feature = "compiler")]
pub(super) fn encode(states: &PublicStates, w: &mut Writer) {
    w.count(states.len());
    for row in states.rows_iter() {
        w.count(row.len());
        for entry in row.entries() {
            w.u16(entry.symbol);
            w.u16(entry.next.id());
        }
        w.align();
    }
    w.list(&states.origins, |w, id| w.u16(id.id()));
    if let Some(order) = &states.order {
        w.count(
            order
                .offsets
                .iter()
                .filter(|&&offset| offset != u32::MAX)
                .count(),
        );
        for (state, row) in states.rows_iter().enumerate() {
            if let Some(ordinals) = states.ordinals(state, row.len()) {
                w.u16(u16::try_from(state).unwrap_or(u16::MAX));
                w.raw(ordinals);
            }
        }
    }
}
pub(super) fn decode(
    r: &mut Reader<'_>,
    symbols: usize,
    storage: &Bytes,
    has_order: bool,
) -> Result<PublicStates> {
    let count = r.count(8)?;
    r.check(
        u16::try_from(count).is_ok(),
        "public state identities exceed u16",
    )?;
    // Retain the v9/v10 materialization limit even though rows no longer expand.
    r.charge(count * (size_of::<Vec<Transition>>() - 8))?;
    let mut spans = Vec::new();
    spans
        .try_reserve_exact(count)
        .map_err(|_| r.error("public state allocation failed"))?;
    for _ in 0..count {
        let len = r.count(4)?;
        let start = r.offset();
        r.take(len * 4)?;
        r.align()?;
        // Transition bounds and strict symbol order are verified lazily per
        // accessed state in `PublicStates::row` (`proven` bitset), matching
        // `PackedTable` and `PackedDfa`. The whole file was charged at load.
        spans.push((
            u32::try_from(start).unwrap_or(u32::MAX),
            u32::try_from(len).unwrap_or(u32::MAX),
        ));
    }
    let origins = r.list(2, |r| Ok(PublicState(r.u16()?)))?;
    r.check(
        origins
            .iter()
            .all(|id| *id == PublicState::INVALID || usize::from(id.id()) < count),
        "execution origin outside public state graph",
    )?;
    r.check(
        count != 0 || origins.is_empty(),
        "origins without public states",
    )?;
    let order = if has_order {
        Some(decode_order(r, &spans, storage)?)
    } else {
        None
    };
    Ok(PublicStates {
        rows: Rows::Packed {
            bytes: storage.clone(),
            spans,
            symbols,
            proven: Proven::new(count),
        },
        origins,
        order,
    })
}

fn decode_order(
    r: &mut Reader<'_>,
    spans: &[(u32, u32)],
    storage: &Bytes,
) -> Result<LookaheadOrder> {
    let count = r.count(4)?;
    r.check(
        (1..=spans.len()).contains(&count),
        "invalid lookahead row count",
    )?;
    r.charge(spans.len() * size_of::<u32>())?;
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(spans.len())
        .map_err(|_| r.error("lookahead allocation failed"))?;
    offsets.resize(spans.len(), u32::MAX);
    let mut previous = None;
    let mut seen = [0u32; 256];
    for (row_idx, _) in (0..count).enumerate() {
        let state = usize::from(r.u16()?);
        r.check(
            previous.is_none_or(|last| state > last),
            "noncanonical lookahead states",
        )?;
        let &(_, width) = spans
            .get(state)
            .ok_or_else(|| r.error("lookahead state outside graph"))?;
        let width = width as usize;
        r.check((2..=256).contains(&width), "invalid ordered lookahead width")?;
        let offset = u32::try_from(r.offset()).unwrap_or(u32::MAX);
        let stamp = u32::try_from(row_idx + 1).unwrap_or(u32::MAX);
        let ordinals = r.take(width)?;
        r.check(permutes(ordinals, &mut seen, stamp), "invalid lookahead permutation")?;
        r.check(
            ordinals.iter().enumerate().any(|(position, &index)| usize::from(index) != position),
            "redundant lookahead permutation",
        )?;
        offsets[state] = offset;
        previous = Some(state);
    }
    r.align()?;
    Ok(LookaheadOrder {
        bytes: storage.clone(),
        offsets,
    })
}

/// Whether `ordinals` holds each of `0..ordinals.len()` exactly once. Rows of
/// at most 64 (every shipped row) fold into one register bitset: all values
/// below the width and as many distinct values as entries is exactly a
/// permutation. Wider rows mark `seen` with this row's unique `stamp`.
fn permutes(ordinals: &[u8], seen: &mut [u32; 256], stamp: u32) -> bool {
    let width = ordinals.len();
    if width <= 64 {
        let (bits, max) = ordinals
            .iter()
            .fold((0_u64, 0_u8), |(bits, max), &index| {
                (bits | 1 << (index & 63), max.max(index))
            });
        return usize::from(max) < width && bits.count_ones() as usize == width;
    }
    ordinals.iter().all(|&index| {
        let index = usize::from(index);
        let fresh = index < width && seen[index] != stamp;
        seen[index] = stamp;
        fresh
    })
}

pub(super) fn feed_identity(states: &PublicStates, h: &mut super::IdentityHasher) {
    if states.is_empty() {
        return;
    }
    h.blob(b"public grammar states v1");
    h.usizele(states.len());
    for row in states.rows_iter() {
        h.usizele(row.len());
        for e in row.entries() {
            h.u16le(e.symbol);
            h.u16le(e.next.id());
        }
    }
    h.usizele(states.origins.len());
    for id in &states.origins {
        h.u16le(id.id());
    }
    if states.order.is_some() {
        h.blob(b"public lookahead order v1");
        for (state, row) in states.rows_iter().enumerate() {
            h.blob(states.ordinals(state, row.len()).unwrap_or_default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::permutes;

    fn sorted_is_identity(row: &[u8]) -> bool {
        let mut sorted = row.to_vec();
        sorted.sort_unstable();
        sorted.iter().enumerate().all(|(i, &v)| usize::from(v) == i)
    }

    #[test]
    fn permutation_check_matches_sorting_on_both_sides_of_the_register_width() {
        let mut seen = [0_u32; 256];
        let mut stamp = 0;
        let mut state = 0x9e37_79b9_u32;
        let mut next = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            u8::try_from(state as usize % bound).unwrap_or(u8::MAX)
        };
        for width in [2, 3, 31, 63, 64, 65, 66, 127, 128, 200, 256] {
            let identity: Vec<u8> = (0..=255).take(width).collect();
            let mut rows = vec![identity.clone(), identity.iter().rev().copied().collect()];
            for _ in 0..200 {
                let mut row = identity.clone();
                for i in (1..width).rev() {
                    row.swap(i, usize::from(next(i + 1)));
                }
                rows.push(row.clone());
                let at = usize::from(next(width));
                let mut duplicate = row.clone();
                duplicate[at] = row[(at + 1) % width];
                rows.push(duplicate);
                for value in [width, width + 63, width + 64] {
                    let mut outside = row.clone();
                    outside[at] = u8::try_from(value).unwrap_or(u8::MAX);
                    rows.push(outside);
                }
            }
            for row in &rows {
                stamp += 1;
                assert_eq!(permutes(row, &mut seen, stamp), sorted_is_identity(row), "{row:?}");
            }
        }
    }
}
