//! Caller-visible grammar states, independent of execution table layout.
use crate::langfile::compact::Bytes;
use crate::language::SymbolId;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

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
}

/// For each reordered row, the byte span maps lookahead ordinal to the index
/// of a symbol in the sorted transition row. Natural rows use `u32::MAX`.
#[derive(Clone, Debug)]
pub(crate) struct LookaheadOrder {
    pub(crate) bytes: Bytes,
    pub(crate) offsets: Vec<u32>,
}

#[derive(Clone, Copy)]
pub(crate) enum Row<'a> {
    #[cfg(feature = "compiler")]
    Compiled(&'a [Transition]),
    Packed(&'a [[u8; 4]]),
}

impl Row<'_> {
    pub(crate) fn len(self) -> usize {
        match self {
            #[cfg(feature = "compiler")]
            Self::Compiled(r) => r.len(),
            Self::Packed(r) => r.len(),
        }
    }
    fn at(self, index: usize) -> Transition {
        match self {
            #[cfg(feature = "compiler")]
            Self::Compiled(r) => r[index],
            Self::Packed(r) => Transition::from_bytes(r[index]),
        }
    }
    fn lookup(self, symbol: SymbolId) -> Option<PublicState> {
        match self {
            #[cfg(feature = "compiler")]
            Self::Compiled(r) => r
                .binary_search_by_key(&symbol, |e| e.symbol)
                .ok()
                .map(|i| r[i].next),
            Self::Packed(r) => r
                .binary_search_by_key(&symbol, |e| u16::from_le_bytes([e[0], e[1]]))
                .ok()
                .map(|i| Transition::from_bytes(r[i]).next),
        }
    }
}

impl<'a> Row<'a> {
    pub(crate) fn entries(self) -> impl ExactSizeIterator<Item = Transition> + 'a {
        (0..self.len()).map(move |i| self.at(i))
    }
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

impl PublicStates {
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
            } => {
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
                        if usize::from(entry.symbol) >= *symbols
                            || usize::from(entry.next.id()) >= spans.len()
                            || previous.is_some_and(|s| s >= entry.symbol)
                        {
                            return None;
                        }
                        previous = Some(entry.symbol);
                    }
                    word.fetch_or(bit, Relaxed);
                }
                Some(Row::Packed(entries))
            }
        }
    }
    pub(crate) fn rows_iter(&self) -> impl ExactSizeIterator<Item = Row<'_>> {
        (0..self.len()).map(|i| self.row(i).unwrap_or(Row::Packed(&[])))
    }
    pub(crate) fn ordinals(&self, state: usize, width: usize) -> Option<&[u8]> {
        let order = self.order.as_ref()?;
        let offset = order.offsets[state];
        if offset == u32::MAX {
            return None;
        }
        let offset = offset as usize;
        Some(&order.bytes.as_slice()[offset..offset + width])
    }
    #[must_use]
    /// Number of caller-visible states, including the reserved error state.
    pub fn len(&self) -> usize {
        match &self.rows {
            Rows::Empty => 0,
            #[cfg(feature = "compiler")]
            Rows::Compiled(rows) => rows.len(),
            Rows::Packed { spans, .. } => spans.len(),
        }
    }
    #[must_use]
    /// Whether this artifact predates separate public state provenance.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Direct successor; reductions, absent symbols and invalid states return zero.
    #[must_use]
    pub fn next_state(&self, state: u16, symbol: SymbolId) -> u16 {
        self.row(usize::from(state))
            .and_then(|row| row.lookup(symbol))
            .map_or(0, PublicState::id)
    }
    /// Admitted terminal and nonterminal symbols in lookahead order. Invalid
    /// states return `None`.
    #[must_use]
    pub fn symbols(&self, state: u16) -> Option<impl Iterator<Item = SymbolId> + '_> {
        let state = usize::from(state);
        let row = self.row(state)?;
        let order = self.ordinals(state, row.len());
        Some((0..row.len()).map(move |i| {
            let index = order.map_or(i, |ordinals| usize::from(ordinals[i]));
            row.at(index).symbol
        }))
    }
    pub(crate) fn origin(&self, execution: u32) -> PublicState {
        self.origins
            .get(execution as usize)
            .copied()
            .unwrap_or(PublicState::INVALID)
    }
    pub(crate) fn transition(&self, state: PublicState, symbol: SymbolId) -> PublicState {
        self.row(usize::from(state.0))
            .and_then(|row| row.lookup(symbol))
            .unwrap_or(PublicState::INVALID)
    }
}
