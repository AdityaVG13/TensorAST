//! Caller-visible grammar states, independent of execution table layout.
use crate::langfile::compact::{Bytes, Numbers};
use crate::langfile::PackedTable;
use crate::language::SymbolId;
use crate::table::{Action, StateId};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

/// A grammar-state identity. It is never an execution-table index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PublicState(pub(crate) u16);
impl PublicState {
    pub(crate) const ERROR: Self = Self(0);
    pub(crate) const INVALID: Self = Self(u16::MAX);
    #[must_use]
    /// Numeric identity in the grammar observation graph.
    pub const fn id(self) -> u16 {
        self.0
    }
}

/// The caller-visible states retained with a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NodeStates {
    pub(crate) entry: PublicState,
    pub(crate) exit: PublicState,
    /// A reduction leaves its lookahead pending, including the acquisition state.
    pub(crate) completion: PublicState,
}

impl Default for NodeStates {
    fn default() -> Self {
        Self::new(PublicState::ERROR, PublicState::ERROR)
    }
}

impl NodeStates {
    pub(crate) const INVALID: Self = Self {
        entry: PublicState::INVALID,
        exit: PublicState::INVALID,
        completion: PublicState::INVALID,
    };

    pub(crate) const fn new(entry: PublicState, exit: PublicState) -> Self {
        Self {
            entry,
            exit,
            completion: PublicState::INVALID,
        }
    }
}

/// A symbol admitted by one grammar state. Reductions have no direct successor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Transition {
    pub symbol: SymbolId,
    pub next: PublicState,
}

impl Transition {
    pub(crate) fn from_bytes(b: [u8; 4]) -> Self {
        Self {
            symbol: u16::from_le_bytes([b[0], b[1]]),
            next: PublicState(u16::from_le_bytes([b[2], b[3]])),
        }
    }
}

#[derive(Default)]
pub(crate) struct Proven(pub(crate) Box<[AtomicU64]>);

impl Proven {
    pub(crate) fn new(count: usize) -> Self {
        Self((0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect())
    }
}

impl Clone for Proven {
    fn clone(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|w| AtomicU64::new(w.load(Relaxed)))
                .collect(),
        )
    }
}

impl std::fmt::Debug for Proven {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Proven").field(&self.0.len()).finish()
    }
}

const TRANS_KEY_MASK: u64 = (1_u64 << 33) - 1;

pub(crate) struct TransMemo {
    slots: Box<[AtomicU64]>,
    mask: usize,
}

impl TransMemo {
    fn new(state_count: usize) -> Self {
        let len = state_count
            .saturating_mul(8)
            .next_power_of_two()
            .clamp(128, 2048);
        Self {
            slots: (0..len).map(|_| AtomicU64::new(0)).collect(),
            mask: len - 1,
        }
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn slot(&self, state: u16, symbol: SymbolId) -> usize {
        crate::fasthash::mix64(u64::from(state), u64::from(symbol)) as usize & self.mask
    }
}

pub(crate) struct DerivedRows {
    pub(crate) bytes: Bytes,
    pub(crate) wire_start: usize,
    pub(crate) wire_end: usize,
    pub(crate) count: usize,
    pub(crate) symbols: usize,
    pub(crate) first_exec: Box<[u32]>,
    pub(crate) global_self: Box<[SymbolId]>,
    pub(crate) global_const: Box<[(SymbolId, PublicState)]>,
    pub(crate) patch_ids: Numbers,
    pub(crate) patch_spans: Numbers,
    pub(crate) patch_entries_offset: usize,
    pub(crate) patch_entries_count: usize,
    pub(crate) patch_proven: OnceLock<Proven>,
    pub(crate) table: Option<Arc<PackedTable>>,
    pub(crate) memo: OnceLock<TransMemo>,
}

impl Clone for DerivedRows {
    fn clone(&self) -> Self {
        Self {
            bytes: self.bytes.clone(),
            wire_start: self.wire_start,
            wire_end: self.wire_end,
            count: self.count,
            symbols: self.symbols,
            first_exec: self.first_exec.clone(),
            global_self: self.global_self.clone(),
            global_const: self.global_const.clone(),
            patch_ids: self.patch_ids,
            patch_spans: self.patch_spans,
            patch_entries_offset: self.patch_entries_offset,
            patch_entries_count: self.patch_entries_count,
            patch_proven: OnceLock::new(),
            table: self.table.clone(),
            memo: OnceLock::new(),
        }
    }
}

impl std::fmt::Debug for DerivedRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DerivedRows")
            .field("count", &self.count)
            .field("symbols", &self.symbols)
            .field("patch_entries_count", &self.patch_entries_count)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) enum Rows {
    #[default]
    Empty,
    #[cfg(feature = "compiler")]
    Compiled(Vec<Vec<Transition>>),
    Packed {
        bytes: Bytes,
        spans: Vec<(u32, u32)>,
        symbols: usize,
        proven: Proven,
    },
    Derived(DerivedRows),
}

/// For each reordered row, maps lookahead ordinal to the index of a symbol in
/// the sorted transition row. `Direct` stores per-state byte offsets (`u32::MAX`
/// for natural rows, v10/v11); `Pooled` deduplicates permutations by 1-based id
/// (`0` for natural rows, v12+).
#[derive(Clone, Debug)]
pub(crate) enum LookaheadOrder {
    Direct {
        bytes: Bytes,
        offsets: Vec<u32>,
    },
    Pooled {
        bytes: Bytes,
        ids: Numbers,
        spans: Numbers,
        data_offset: usize,
        data_len: usize,
    },
}

#[derive(Clone)]
pub(crate) enum Row<'a> {
    #[cfg(feature = "compiler")]
    Compiled(&'a [Transition]),
    Packed(&'a [[u8; 4]]),
    Derived(Vec<Transition>),
}

impl Row<'_> {
    pub(crate) fn len(&self) -> usize {
        match self {
            #[cfg(feature = "compiler")]
            Self::Compiled(r) => r.len(),
            Self::Packed(r) => r.len(),
            Self::Derived(r) => r.len(),
        }
    }
    fn at(&self, index: usize) -> Transition {
        match self {
            #[cfg(feature = "compiler")]
            Self::Compiled(r) => r[index],
            Self::Packed(r) => Transition::from_bytes(r[index]),
            Self::Derived(r) => r[index],
        }
    }
    pub(crate) fn entries(&self) -> impl ExactSizeIterator<Item = Transition> + '_ {
        (0..self.len()).map(move |i| self.at(i))
    }
}

#[inline]
fn lookup_global_const(
    global_const: &[(SymbolId, PublicState)],
    symbol: SymbolId,
) -> Option<PublicState> {
    global_const
        .binary_search_by_key(&symbol, |&(sym, _)| sym)
        .ok()
        .map(|i| global_const[i].1)
}

/// Shared base-transition rule for an action cell, used by both v12 encoding
/// and runtime derivation so they cannot drift.
#[inline]
pub(crate) fn action_cell_base(
    actions: &[Action],
    origins: &[PublicState],
    ps: PublicState,
    symbol: SymbolId,
    global_const: &[(SymbolId, PublicState)],
) -> PublicState {
    for &action in actions {
        if let Action::Shift { state, extra } = action {
            let origin = origins
                .get(state as usize)
                .copied()
                .unwrap_or(PublicState::INVALID);
            if extra && origin == PublicState::INVALID {
                return if ps == PublicState::ERROR {
                    PublicState::ERROR
                } else {
                    lookup_global_const(global_const, symbol).unwrap_or(ps)
                };
            }
            return if origin == PublicState::INVALID {
                PublicState::ERROR
            } else {
                origin
            };
        }
    }
    PublicState::ERROR
}

/// Shared base-transition rule for a goto target.
#[inline]
pub(crate) fn goto_target_base(target: StateId, origins: &[PublicState]) -> PublicState {
    let origin = origins
        .get(target as usize)
        .copied()
        .unwrap_or(PublicState::INVALID);
    if origin == PublicState::INVALID {
        PublicState::ERROR
    } else {
        origin
    }
}

/// Build the sorted base transition row for `ps` from optional execution-state
/// cells plus `global_self`/`global_const` defaults (for `ps != ERROR`).
pub(crate) fn materialize_base_row<'a>(
    actions: impl IntoIterator<Item = (SymbolId, &'a [Action])>,
    gotos: impl IntoIterator<Item = (SymbolId, StateId)>,
    origins: &[PublicState],
    ps: PublicState,
    global_self: &[SymbolId],
    global_const: &[(SymbolId, PublicState)],
) -> Vec<Transition> {
    let mut actions = actions
        .into_iter()
        .filter(|(_, cell)| !cell.is_empty())
        .peekable();
    let mut gotos = gotos.into_iter().peekable();
    let mut exec = Vec::new();
    loop {
        match (actions.peek(), gotos.peek()) {
            (Some(&(sa, _)), Some(&(sg, _))) if sa <= sg => {
                let (sym, cell) = actions.next().unwrap_or_default();
                if sa == sg {
                    let _ = gotos.next();
                }
                exec.push(Transition {
                    symbol: sym,
                    next: action_cell_base(cell, origins, ps, sym, global_const),
                });
            }
            (Some(_) | None, Some(_)) => {
                let (sym, target) = gotos.next().unwrap_or_default();
                exec.push(Transition {
                    symbol: sym,
                    next: goto_target_base(target, origins),
                });
            }
            (Some(_), None) => {
                let (sym, cell) = actions.next().unwrap_or_default();
                exec.push(Transition {
                    symbol: sym,
                    next: action_cell_base(cell, origins, ps, sym, global_const),
                });
            }
            (None, None) => break,
        }
    }
    if ps == PublicState::ERROR || (global_self.is_empty() && global_const.is_empty()) {
        return exec;
    }
    let mut out = Vec::with_capacity(exec.len() + global_self.len() + global_const.len());
    let mut ei = 0;
    let mut si = 0;
    let mut ci = 0;
    while ei < exec.len() || si < global_self.len() || ci < global_const.len() {
        let next_global = match (global_self.get(si), global_const.get(ci)) {
            (Some(&s), Some(&(c, _))) => {
                if s <= c {
                    Some((s, ps, true))
                } else {
                    Some((c, global_const[ci].1, false))
                }
            }
            (Some(&s), None) => Some((s, ps, true)),
            (None, Some(&(c, val))) => Some((c, val, false)),
            (None, None) => None,
        };
        match (exec.get(ei), next_global) {
            (Some(&e), Some((gs, gnext, is_self))) => {
                if e.symbol <= gs {
                    out.push(e);
                    ei += 1;
                    if e.symbol == gs {
                        if is_self {
                            si += 1;
                        } else {
                            ci += 1;
                        }
                    }
                } else {
                    out.push(Transition {
                        symbol: gs,
                        next: gnext,
                    });
                    if is_self {
                        si += 1;
                    } else {
                        ci += 1;
                    }
                }
            }
            (Some(&e), None) => {
                out.push(e);
                ei += 1;
            }
            (None, Some((gs, gnext, is_self))) => {
                out.push(Transition {
                    symbol: gs,
                    next: gnext,
                });
                if is_self {
                    si += 1;
                } else {
                    ci += 1;
                }
            }
            (None, None) => break,
        }
    }
    out
}

fn patch_entries(d: &DerivedRows, ps: usize) -> Option<&[[u8; 4]]> {
    if ps >= d.patch_ids.len {
        return None;
    }
    let pid = d.patch_ids.get(&d.bytes, ps) as usize;
    if pid == 0 {
        return Some(&[]);
    }
    if pid >= d.patch_spans.len {
        return None;
    }
    let start = d.patch_spans.get(&d.bytes, pid - 1) as usize;
    let end = d.patch_spans.get(&d.bytes, pid) as usize;
    if start >= end || end > d.patch_entries_count {
        return None;
    }
    let byte_start = d.patch_entries_offset + start * 4;
    let byte_end = d.patch_entries_offset + end * 4;
    let entries = d.bytes.as_slice().get(byte_start..byte_end)?.as_chunks::<4>().0;
    let idx = pid - 1;
    let proven = d
        .patch_proven
        .get_or_init(|| Proven::new(d.patch_spans.len - 1));
    let word = &proven.0[idx / 64];
    let bit = 1_u64 << (idx % 64);
    if word.load(Relaxed) & bit == 0 {
        let mut previous = None;
        for &raw in entries {
            let entry = Transition::from_bytes(raw);
            if usize::from(entry.symbol) >= d.symbols
                || (entry.next != PublicState::INVALID && usize::from(entry.next.id()) >= d.count)
                || previous.is_some_and(|s| s >= entry.symbol)
            {
                return None;
            }
            previous = Some(entry.symbol);
        }
        word.fetch_or(bit, Relaxed);
    }
    Some(entries)
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
fn derived_transition(
    d: &DerivedRows,
    origins: &[PublicState],
    state: PublicState,
    symbol: SymbolId,
) -> PublicState {
    let ps = usize::from(state.0);
    if ps >= d.count || usize::from(symbol) >= d.symbols {
        return PublicState::INVALID;
    }
    let key = (u64::from(state.0) + 1) | (u64::from(symbol) << 17);
    if let Some(memo) = d.memo.get() {
        let entry = memo.slots[memo.slot(state.0, symbol)].load(Relaxed);
        if entry & TRANS_KEY_MASK == key {
            return PublicState((entry >> 33) as u16);
        }
    }
    derived_transition_miss(d, origins, state, symbol, key)
}

#[cold]
#[inline(never)]
fn derived_transition_miss(
    d: &DerivedRows,
    origins: &[PublicState],
    state: PublicState,
    symbol: SymbolId,
    key: u64,
) -> PublicState {
    let result = compute_derived_transition(d, origins, state, symbol);
    let memo = d.memo.get_or_init(|| TransMemo::new(d.count));
    memo.slots[memo.slot(state.0, symbol)].store(key | (u64::from(result.0) << 33), Relaxed);
    result
}

fn compute_derived_transition(
    d: &DerivedRows,
    origins: &[PublicState],
    state: PublicState,
    symbol: SymbolId,
) -> PublicState {
    let ps = usize::from(state.0);
    let Some(patch) = patch_entries(d, ps) else {
        return PublicState::INVALID;
    };
    if !patch.is_empty() {
        let found = if patch.len() <= 8 {
            patch
                .iter()
                .find(|raw| u16::from_le_bytes([raw[0], raw[1]]) == symbol)
                .copied()
        } else {
            patch
                .binary_search_by_key(&symbol, |raw| u16::from_le_bytes([raw[0], raw[1]]))
                .ok()
                .map(|i| patch[i])
        };
        if let Some(raw) = found {
            return Transition::from_bytes(raw).next;
        }
    }
    let exec = d.first_exec[ps];
    if exec != u32::MAX
        && let Some(table) = &d.table
    {
        let actions = table.actions(exec, symbol);
        if !actions.is_empty() {
            return action_cell_base(actions, origins, state, symbol, &d.global_const);
        }
        if let Some(target) = table.goto(exec, symbol) {
            return goto_target_base(target, origins);
        }
    }
    if ps > 0 {
        if !d.global_self.is_empty() && d.global_self.binary_search(&symbol).is_ok() {
            return state;
        }
        if !d.global_const.is_empty()
            && let Some(next) = lookup_global_const(&d.global_const, symbol)
        {
            return next;
        }
    }
    PublicState::INVALID
}

fn packed_row<'a>(
    bytes: &'a Bytes,
    spans: &[(u32, u32)],
    symbols: usize,
    proven: &Proven,
    state: usize,
) -> Option<&'a [[u8; 4]]> {
    let &(start, len) = spans.get(state)?;
    let start = start as usize;
    let entries = bytes.as_slice()[start..start + len as usize * 4]
        .as_chunks::<4>()
        .0;
    let word = &proven.0[state / 64];
    let bit = 1_u64 << (state % 64);
    if word.load(Relaxed) & bit == 0 {
        let mut previous = None;
        for &raw in entries {
            let entry = Transition::from_bytes(raw);
            if usize::from(entry.symbol) >= symbols
                || usize::from(entry.next.id()) >= spans.len()
                || previous.is_some_and(|s| s >= entry.symbol)
            {
                return None;
            }
            previous = Some(entry.symbol);
        }
        word.fetch_or(bit, Relaxed);
    }
    Some(entries)
}

/// Immutable observation graph. Empty only for pre-provenance language files.
#[derive(Clone, Debug, Default)]
pub struct PublicStates {
    pub(crate) rows: Rows,
    pub(crate) origins: Vec<PublicState>,
    pub(crate) order: Option<LookaheadOrder>,
}
impl PartialEq for PublicStates {
    fn eq(&self, other: &Self) -> bool {
        self.origins == other.origins
            && self.len() == other.len()
            && self
                .rows_iter()
                .zip(other.rows_iter())
                .enumerate()
                .all(|(state, (a, b))| {
                    a.entries().eq(b.entries())
                        && self.ordinals(state, a.len()) == other.ordinals(state, b.len())
                })
    }
}
impl Eq for PublicStates {}

fn derived_row(d: &DerivedRows, origins: &[PublicState], state: usize) -> Option<Vec<Transition>> {
    use std::cmp::Ordering;

    if state >= d.count {
        return None;
    }
    let ps = PublicState(u16::try_from(state).ok()?);
    let patch = patch_entries(d, state)?;
    let exec = d.first_exec[state];
    let base = if exec != u32::MAX
        && let Some(table) = &d.table
    {
        materialize_base_row(
            table.action_cells(exec),
            table.goto_cells(exec),
            origins,
            ps,
            &d.global_self,
            &d.global_const,
        )
    } else {
        materialize_base_row(
            std::iter::empty(),
            std::iter::empty(),
            origins,
            ps,
            &d.global_self,
            &d.global_const,
        )
    };
    if patch.is_empty() {
        return Some(base);
    }
    let mut out = Vec::with_capacity(base.len() + patch.len());
    let mut bi = 0;
    let mut pi = 0;
    while bi < base.len() || pi < patch.len() {
        match (base.get(bi), patch.get(pi)) {
            (Some(&b), Some(&raw)) => {
                let p = Transition::from_bytes(raw);
                match b.symbol.cmp(&p.symbol) {
                    Ordering::Less => {
                        out.push(b);
                        bi += 1;
                    }
                    Ordering::Equal => {
                        if p.next != PublicState::INVALID {
                            out.push(p);
                        }
                        bi += 1;
                        pi += 1;
                    }
                    Ordering::Greater => {
                        if p.next != PublicState::INVALID {
                            out.push(p);
                        }
                        pi += 1;
                    }
                }
            }
            (Some(&b), None) => {
                out.push(b);
                bi += 1;
            }
            (None, Some(&raw)) => {
                let p = Transition::from_bytes(raw);
                if p.next != PublicState::INVALID {
                    out.push(p);
                }
                pi += 1;
            }
            (None, None) => break,
        }
    }
    Some(out)
}

impl PublicStates {
    pub(crate) fn bind_table(&mut self, table: Arc<PackedTable>) {
        if let Rows::Derived(d) = &mut self.rows {
            d.table = Some(table);
        }
    }
    fn row(&self, state: usize) -> Option<Row<'_>> {
        match &self.rows {
            Rows::Empty => None,
            #[cfg(feature = "compiler")]
            Rows::Compiled(rows) => Some(Row::Compiled(rows.get(state)?)),
            Rows::Packed {
                bytes,
                spans,
                symbols,
                proven,
            } => packed_row(bytes, spans, *symbols, proven, state).map(Row::Packed),
            Rows::Derived(d) => derived_row(d, &self.origins, state).map(Row::Derived),
        }
    }
    pub(crate) fn rows_iter(&self) -> impl ExactSizeIterator<Item = Row<'_>> {
        (0..self.len()).map(|i| self.row(i).unwrap_or(Row::Packed(&[])))
    }
    pub(crate) fn ordinals(&self, state: usize, width: usize) -> Option<&[u8]> {
        if width < 2 {
            return None;
        }
        match self.order.as_ref()? {
            LookaheadOrder::Direct { bytes, offsets } => {
                let &offset = offsets.get(state)?;
                if offset == u32::MAX {
                    return None;
                }
                let offset = offset as usize;
                bytes.as_slice().get(offset..offset + width)
            }
            LookaheadOrder::Pooled {
                bytes,
                ids,
                spans,
                data_offset,
                data_len,
            } => {
                if state >= ids.len {
                    return None;
                }
                let id = ids.get(bytes, state) as usize;
                if id == 0 || id >= spans.len {
                    return None;
                }
                let start = spans.get(bytes, id - 1) as usize;
                let end = spans.get(bytes, id) as usize;
                if end < start || end > *data_len || end - start != width {
                    return None;
                }
                bytes.as_slice().get(data_offset + start..data_offset + end)
            }
        }
    }
    #[must_use]
    /// Number of caller-visible states, including the reserved error state.
    pub fn len(&self) -> usize {
        match &self.rows {
            Rows::Empty => 0,
            #[cfg(feature = "compiler")]
            Rows::Compiled(rows) => rows.len(),
            Rows::Packed { spans, .. } => spans.len(),
            Rows::Derived(d) => d.count,
        }
    }
    #[must_use]
    /// Whether this artifact predates separate public state provenance.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Direct successor; reductions, absent symbols and invalid states return zero.
    #[inline]
    #[must_use]
    pub fn next_state(&self, state: u16, symbol: SymbolId) -> u16 {
        let next = self.transition(PublicState(state), symbol);
        if next == PublicState::INVALID {
            0
        } else {
            next.id()
        }
    }
    /// Admitted terminal and nonterminal symbols in lookahead order. Invalid
    /// states return `None`.
    #[must_use]
    pub fn symbols(&self, state: u16) -> Option<impl Iterator<Item = SymbolId> + '_> {
        let state = usize::from(state);
        let row = self.row(state)?;
        let len = row.len();
        let order = self.ordinals(state, len);
        Some((0..len).map(move |i| {
            let index = order.map_or(i, |ordinals| usize::from(ordinals[i]));
            row.at(index).symbol
        }))
    }
    #[inline]
    pub(crate) fn origin(&self, execution: u32) -> PublicState {
        self.origins
            .get(execution as usize)
            .copied()
            .unwrap_or(PublicState::INVALID)
    }
    #[inline]
    pub(crate) fn transition(&self, state: PublicState, symbol: SymbolId) -> PublicState {
        match &self.rows {
            Rows::Derived(d) => derived_transition(d, &self.origins, state, symbol),
            Rows::Empty => PublicState::INVALID,
            #[cfg(feature = "compiler")]
            Rows::Compiled(rows) => rows
                .get(usize::from(state.0))
                .and_then(|r| {
                    r.binary_search_by_key(&symbol, |e| e.symbol)
                        .ok()
                        .map(|i| r[i].next)
                })
                .unwrap_or(PublicState::INVALID),
            Rows::Packed {
                bytes,
                spans,
                symbols,
                proven,
            } => packed_row(bytes, spans, *symbols, proven, usize::from(state.0))
                .and_then(|r| {
                    r.binary_search_by_key(&symbol, |e| u16::from_le_bytes([e[0], e[1]]))
                        .ok()
                        .map(|i| Transition::from_bytes(r[i]).next)
                })
                .unwrap_or(PublicState::INVALID),
        }
    }
}
