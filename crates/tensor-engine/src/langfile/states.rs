//! Bounded, validated encoding of caller-visible state identities.
#[cfg(feature = "compiler")]
use super::compact;
#[cfg(feature = "compiler")]
use super::wire::Writer;
use super::{
    compact::{Bytes, Numbers},
    wire::{u16_at, Reader},
    Result,
};
#[cfg(feature = "compiler")]
use crate::language::SymbolId;
#[cfg(feature = "compiler")]
use crate::states::materialize_base_row;
use crate::states::{DerivedRows, LookaheadOrder, Proven, PublicState, PublicStates, Rows, Transition};
#[cfg(feature = "compiler")]
use crate::table::ParseTable;

#[cfg(feature = "compiler")]
#[allow(clippy::too_many_lines)]
pub(super) fn encode(states: &PublicStates, table: &ParseTable, w: &mut Writer) -> bool {
    use std::collections::BTreeMap;

    if let Rows::Derived(d) = &states.rows {
        w.align();
        w.raw(&d.bytes.as_slice()[d.wire_start..d.wire_end]);
        return states.order.is_some();
    }
    let count = states.len();
    if count == 0 {
        w.count(0);
        w.count(0);
        return false;
    }
    w.count(count);
    w.list(&states.origins, |w, id| w.u16(id.id()));
    let mut first_exec = vec![u32::MAX; count];
    for (exec, &origin) in states.origins.iter().enumerate() {
        if origin != PublicState::INVALID {
            let ps = usize::from(origin.id());
            if ps < count && first_exec[ps] == u32::MAX {
                first_exec[ps] = u32::try_from(exec).unwrap_or(u32::MAX);
            }
        }
    }
    let nz_count = count.saturating_sub(1).max(1);
    let mut sym_self = BTreeMap::<SymbolId, usize>::new();
    let mut sym_const = BTreeMap::<SymbolId, BTreeMap<PublicState, usize>>::new();
    for (ps, row) in states.rows_iter().enumerate().skip(1) {
        let ps_id = PublicState(u16::try_from(ps).unwrap_or(u16::MAX));
        for entry in row.entries() {
            if entry.next == ps_id {
                *sym_self.entry(entry.symbol).or_default() += 1;
            } else {
                *sym_const
                    .entry(entry.symbol)
                    .or_default()
                    .entry(entry.next)
                    .or_default() += 1;
            }
        }
    }
    let global_self: Vec<SymbolId> = sym_self
        .into_iter()
        .filter_map(|(sym, freq)| (freq * 2 > nz_count).then_some(sym))
        .collect();
    let mut global_const: Vec<(SymbolId, PublicState)> = Vec::new();
    for (sym, targets) in sym_const {
        if global_self.binary_search(&sym).is_ok() {
            continue;
        }
        if let Some((best_next, best_freq)) = targets
            .into_iter()
            .max_by_key(|&(next, freq)| (freq, std::cmp::Reverse(next)))
            && best_freq * 2 > nz_count
        {
            global_const.push((sym, best_next));
        }
    }
    w.list(&global_self, |w, &sym| w.u16(sym));
    w.count(global_const.len());
    for &(sym, next) in &global_const {
        w.u16(sym);
        w.u16(next.id());
    }
    w.align();

    let mut patch_pool = BTreeMap::<Vec<(SymbolId, u16)>, u32>::new();
    let mut patch_spans = vec![0_u32];
    let mut patch_entries = Vec::<(SymbolId, u16)>::new();
    let mut patch_ids = Vec::with_capacity(count);
    for (ps, target_row) in states.rows_iter().enumerate() {
        let ps_id = PublicState(u16::try_from(ps).unwrap_or(u16::MAX));
        let exec = first_exec[ps];
        let base = if exec == u32::MAX {
            materialize_base_row(
                std::iter::empty(),
                std::iter::empty(),
                &states.origins,
                ps_id,
                &global_self,
                &global_const,
            )
        } else {
            materialize_base_row(
                table.action_cells(exec),
                table.goto_cells(exec),
                &states.origins,
                ps_id,
                &global_self,
                &global_const,
            )
        };
        let mut patch = Vec::new();
        let mut bi = 0;
        let mut target_iter = target_row.entries().peekable();
        while bi < base.len() || target_iter.peek().is_some() {
            match (base.get(bi), target_iter.peek().copied()) {
                (Some(&b), Some(t)) => match b.symbol.cmp(&t.symbol) {
                    std::cmp::Ordering::Less => {
                        patch.push((b.symbol, PublicState::INVALID.id()));
                        bi += 1;
                    }
                    std::cmp::Ordering::Equal => {
                        if b.next != t.next {
                            patch.push((t.symbol, t.next.id()));
                        }
                        bi += 1;
                        let _ = target_iter.next();
                    }
                    std::cmp::Ordering::Greater => {
                        patch.push((t.symbol, t.next.id()));
                        let _ = target_iter.next();
                    }
                },
                (Some(&b), None) => {
                    patch.push((b.symbol, PublicState::INVALID.id()));
                    bi += 1;
                }
                (None, Some(t)) => {
                    patch.push((t.symbol, t.next.id()));
                    let _ = target_iter.next();
                }
                (None, None) => break,
            }
        }
        if patch.is_empty() {
            patch_ids.push(0);
        } else {
            let pid = *patch_pool.entry(patch).or_insert_with_key(|entries| {
                let id = u32::try_from(patch_spans.len()).unwrap_or(u32::MAX);
                patch_entries.extend_from_slice(entries);
                patch_spans.push(u32::try_from(patch_entries.len()).unwrap_or(u32::MAX));
                id
            });
            patch_ids.push(pid);
        }
    }
    compact::numbers(w, &patch_ids);
    compact::numbers(w, &patch_spans);
    w.count(patch_entries.len());
    for &(sym, val) in &patch_entries {
        w.u16(sym);
        w.u16(val);
    }
    w.align();

    if states.order.is_some() {
        let mut ord_pool = BTreeMap::<Vec<u8>, u32>::new();
        let mut ord_spans = vec![0_u32];
        let mut ord_data = Vec::<u8>::new();
        let mut ord_ids = Vec::with_capacity(count);
        for (ps, row) in states.rows_iter().enumerate() {
            if let Some(ordinals) = states.ordinals(ps, row.len()) {
                let oid = *ord_pool.entry(ordinals.to_vec()).or_insert_with_key(|bytes| {
                    let id = u32::try_from(ord_spans.len()).unwrap_or(u32::MAX);
                    ord_data.extend_from_slice(bytes);
                    ord_spans.push(u32::try_from(ord_data.len()).unwrap_or(u32::MAX));
                    id
                });
                ord_ids.push(oid);
            } else {
                ord_ids.push(0);
            }
        }
        if ord_spans.len() >= 2 {
            compact::numbers(w, &ord_ids);
            compact::numbers(w, &ord_spans);
            w.bytes(&ord_data);
            return true;
        }
    }
    false
}

pub(super) fn decode(
    r: &mut Reader<'_>,
    version: u32,
    symbols: usize,
    storage: &Bytes,
    has_order: bool,
) -> Result<PublicStates> {
    if version >= 12 {
        return decode_v12(r, symbols, storage, has_order);
    }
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
    let origins_rec = r.records(2)?;
    let mut origins = Vec::new();
    origins
        .try_reserve_exact(origins_rec.len())
        .map_err(|_| r.error("table allocation failed"))?;
    origins.extend(
        origins_rec
            .raw()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| PublicState(u16_at(c, 0))),
    );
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

#[allow(clippy::too_many_lines)]
fn decode_v12(
    r: &mut Reader<'_>,
    symbols: usize,
    storage: &Bytes,
    has_order: bool,
) -> Result<PublicStates> {
    r.align()?;
    let wire_start = r.offset();
    let count = r.count(1)?;
    r.check(
        u16::try_from(count).is_ok(),
        "public state identities exceed u16",
    )?;
    let origins_rec = r.records(2)?;
    let mut origins = Vec::new();
    origins
        .try_reserve_exact(origins_rec.len())
        .map_err(|_| r.error("table allocation failed"))?;
    origins.extend(
        origins_rec
            .raw()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| PublicState(u16_at(c, 0))),
    );
    r.check(
        count != 0 || origins.is_empty(),
        "origins without public states",
    )?;
    if count == 0 {
        r.check(!has_order, "invalid lookahead row count")?;
        return Ok(PublicStates {
            rows: Rows::Empty,
            origins,
            order: None,
        });
    }
    r.check(
        u32::try_from(origins.len()).is_ok(),
        "execution state count exceeds u32",
    )?;
    r.charge(count * size_of::<u32>())?;
    let mut first_exec = Vec::new();
    first_exec
        .try_reserve_exact(count)
        .map_err(|_| r.error("public state allocation failed"))?;
    first_exec.resize(count, u32::MAX);
    for (exec, &origin) in origins.iter().enumerate() {
        if origin == PublicState::INVALID {
            continue;
        }
        let ps = usize::from(origin.id());
        r.check(ps < count, "execution origin outside public state graph")?;
        if first_exec[ps] == u32::MAX {
            first_exec[ps] = u32::try_from(exec).unwrap_or(u32::MAX);
        }
    }
    let global_self_vec = r.u16_vec()?;
    let mut prev_sym = None;
    for &sym in &global_self_vec {
        r.check(
            usize::from(sym) < symbols && prev_sym.is_none_or(|p| sym > p),
            "invalid global self symbol table",
        )?;
        prev_sym = Some(sym);
    }
    let global_const_rec = r.records(4)?;
    r.charge(global_const_rec.len() * size_of::<(u16, PublicState)>())?;
    let mut global_consts = Vec::new();
    global_consts
        .try_reserve_exact(global_const_rec.len())
        .map_err(|_| r.error("global const allocation failed"))?;
    let mut prev_sym = None;
    for raw in global_const_rec.raw().as_chunks::<4>().0 {
        let sym = u16_at(raw, 0);
        let next = u16_at(raw, 2);
        r.check(
            usize::from(sym) < symbols
                && prev_sym.is_none_or(|p| sym > p)
                && global_self_vec.binary_search(&sym).is_err()
                && usize::from(next) < count,
            "invalid global const symbol table",
        )?;
        prev_sym = Some(sym);
        global_consts.push((sym, PublicState(next)));
    }
    let patch_ids = Numbers::read(r)?;
    r.check(patch_ids.len == count, "invalid patch id dimensions")?;
    let patch_spans = Numbers::read(r)?;
    r.check(patch_spans.len >= 1, "missing patch span sentinel")?;
    let patch_entries_rec = r.records(4)?;
    let unique_patches = patch_spans.len - 1;
    let raw_storage = storage.as_slice();
    let mut prev = patch_spans.get_in(raw_storage, 0);
    r.check(prev == 0, "invalid patch span")?;
    for i in 1..=unique_patches {
        let next = patch_spans.get_in(raw_storage, i);
        r.check(
            next > prev && (next as usize) <= patch_entries_rec.len(),
            "invalid patch span",
        )?;
        prev = next;
    }
    r.check(
        prev as usize == patch_entries_rec.len(),
        "invalid patch span",
    )?;
    r.check(
        patch_ids.max_range(storage, 0, count) as usize <= unique_patches,
        "patch id out of range",
    )?;
    r.charge(unique_patches.div_ceil(64) * size_of::<u64>())?;

    let order = if has_order {
        let ord_ids = Numbers::read(r)?;
        r.check(ord_ids.len == count, "invalid lookahead id dimensions")?;
        let ord_spans = Numbers::read(r)?;
        r.check(ord_spans.len >= 2, "invalid lookahead row count")?;
        let ord_data_len = r.count(1)?;
        let ord_data_offset = r.offset();
        let ord_data = r.take(ord_data_len)?;
        r.align()?;
        let unique_orders = ord_spans.len - 1;
        let mut prev = ord_spans.get(storage, 0);
        r.check(prev == 0, "invalid lookahead span")?;
        let mut seen = [0_u32; 256];
        for i in 1..=unique_orders {
            let next = ord_spans.get(storage, i);
            r.check(
                next > prev && (next as usize) <= ord_data_len,
                "invalid lookahead span",
            )?;
            let width = (next - prev) as usize;
            r.check(
                (2..=256).contains(&width),
                "invalid ordered lookahead width",
            )?;
            let ordinals = &ord_data[prev as usize..next as usize];
            let stamp = u32::try_from(i).unwrap_or(u32::MAX);
            r.check(
                permutes(ordinals, &mut seen, stamp),
                "invalid lookahead permutation",
            )?;
            r.check(
                ordinals
                    .iter()
                    .enumerate()
                    .any(|(position, &index)| usize::from(index) != position),
                "redundant lookahead permutation",
            )?;
            prev = next;
        }
        r.check(prev as usize == ord_data_len, "invalid lookahead span")?;
        let max_ord = ord_ids.max_range(storage, 0, count) as usize;
        r.check(
            (1..=unique_orders).contains(&max_ord),
            "lookahead id out of range",
        )?;
        Some(LookaheadOrder::Pooled {
            bytes: storage.clone(),
            ids: ord_ids,
            spans: ord_spans,
            data_offset: ord_data_offset,
            data_len: ord_data_len,
        })
    } else {
        None
    };
    r.align()?;
    let wire_end = r.offset();
    Ok(PublicStates {
        rows: Rows::Derived(DerivedRows {
            bytes: storage.clone(),
            wire_start,
            wire_end,
            count,
            symbols,
            first_exec: first_exec.into_boxed_slice(),
            global_self: global_self_vec.into_boxed_slice(),
            global_const: global_consts.into_boxed_slice(),
            patch_ids,
            patch_spans,
            patch_entries_offset: patch_entries_rec.base(),
            patch_entries_count: patch_entries_rec.len(),
            patch_proven: std::sync::OnceLock::new(),
            table: None,
            memo: std::sync::OnceLock::new(),
        }),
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
    Ok(LookaheadOrder::Direct {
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
#[path = "../../tests/langfile/permutes.rs"]
mod permutes_tests;
