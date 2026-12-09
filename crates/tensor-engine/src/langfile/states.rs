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
        let mut natural = true;
        for (position, &index) in r.take(width)?.iter().enumerate() {
            let index = usize::from(index);
            r.check(index < width && seen[index] != stamp, "invalid lookahead permutation")?;
            seen[index] = stamp;
            natural &= position == index;
        }
        r.check(!natural, "redundant lookahead permutation")?;
        offsets[state] = offset;
        previous = Some(state);
    }
    r.align()?;
    Ok(LookaheadOrder {
        bytes: storage.clone(),
        offsets,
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
