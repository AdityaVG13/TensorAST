//! Defaulted action/goto rows with independent valid-symbol masks.
//! A default reduction must not turn an inadmissible token into a valid action.
//!
//! Rows store (first, default, mask, exceptions). Exception values occupy a
//! contiguous, shareable span in key order; mask rank selects a key's position.
//! Values use the narrowest 1-4 byte width, with no displaced holes or check bytes.
//!
//! Loading validates counts, truncation, padding, masks and set offsets without
//! allocating per-state rows. State modes, row descriptors and action records
//! are checked before a lookup serves them, and immutable-byte proofs are cached.
//! An invalid row, set, action or mode reads as absent; it cannot authorize a
//! transition. Concurrent readers derive the same proof from the same bytes.
use crate::fasthash::{mix64, GOLDEN};
use crate::langfile::wire::Writer;
use crate::langfile::{
    compact::{Bytes, Numbers},
    wire::{u16_at, u32_at, u64_at, Reader, Records},
    LangFileError, Result,
};
use crate::language::SymbolId;
use crate::table::{Action, EndBorrowClass, MaterializedEndCell, ParseTable, StateId};
use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::OnceLock;

/// Sets decoded together on first use: small enough that a parse touching a
/// few thousand scattered sets decodes a small fraction of the action pool.
const CHUNK: usize = 16;

/// Opaque byte-backed parse table. Public callers use `ParseTable` accessors.
pub struct PackedTable {
    bytes: Bytes,
    start: usize,
    base_end: usize,
    end: usize,
    has_v11_tail: bool,
    states: usize,
    /// Number of 12-byte state records.
    state_count: usize,
    /// External-valid set count: the bound on a record's external mode.
    externals: usize,
    /// Lexer mode count, bound after the lexer section loads (0 until then:
    /// no mode is served before its bound is known).
    lex_modes: usize,
    /// `[actions, gotos]`.
    lanes: [Lane; 2],
    masks: usize,
    mask_count: usize,
    words: usize,
    sets: Sets,
    set_count: usize,
    /// Action records (8 bytes each), decoded per chunk of sets on first use.
    actions: usize,
    action_count: usize,
    chunks: OnceLock<Box<[OnceLock<Box<Chunk>>]>>,
    /// Child count per production, which proves reduce arity at decode.
    arity: Box<[u16]>,
    /// Deferred plan count, bound after the deferred section loads.
    decisions: usize,
    /// Direct-mapped cache of the per-state eager-reduction question: the
    /// only non-extra action is one Reduce, or none. Pure function of the
    /// immutable bytes, so a racing writer can only replace a correct answer.
    eager: OnceLock<Box<[AtomicU64]>>,
    /// v11 `MaterializedEndCell` records (10 bytes each).
    end_cells: usize,
    end_cells_count: usize,
    /// v11 per-state `EndBorrowClass` policy array (2 bytes each).
    state_end_policy: usize,
    state_end_policy_count: usize,
    /// v11 per-state misplaced-layout fallback bitset (`u64` words).
    layout_fallback: usize,
    layout_fallback_words: usize,
    legacy_layout_fallback: bool,
}

const EAGER: usize = 1024;

fn eager() -> Box<[AtomicU64]> {
    (0..EAGER).map(|_| AtomicU64::new(0)).collect()
}

/// Row descriptors (`first, default, mask, exceptions`, 16 bytes each), the
/// value array, the bound on every value, and which rows are already proven.
struct Lane {
    rows: usize,
    /// Row count: the bound on a state record's row id.
    count: usize,
    values: Numbers,
    bound: usize,
    proven: OnceLock<Box<[AtomicU64]>>,
    /// Direct-mapped memo of proven `value` lookups (see [`memo_entry`]).
    memo: OnceLock<Box<[AtomicU64]>>,
}

/// Memo slots per lane (a power of two). A parse revisits few (row, key)
/// cells; dense 10k-node benchmarks spent ~25% of their parse re-deriving them
/// (row descriptor, two mask tests, a rank, a width-dispatched read).
const MEMO: usize = 2048;

/// One memo entry: `row + 1` (24 bits, 0 = vacant) | key (16) | `value + 1`
/// (24 bits, 0 = absent). Rows or values that do not fit are never memoized.
/// Entries are derived from immutable bytes, so a racing writer can only
/// replace one correct entry with another; a reader checks row and key.
#[inline]
fn memo_entry(row: usize, key: SymbolId, value: Option<u32>) -> Option<u64> {
    let value = value.map_or(0, |v| u64::from(v) + 1);
    (row + 1 < 1 << 24 && value < 1 << 24)
        .then(|| (row as u64 + 1) | (u64::from(key) << 24) | (value << 40))
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
fn memo_slot(row: usize, key: SymbolId) -> usize {
    mix64(row as u64, u64::from(key)) as usize >> (usize::BITS - MEMO.trailing_zeros())
}

/// Decoded actions of sets `CHUNK * c..`, starting at action `first`. Bit `i`
/// of `bad` marks set `CHUNK * c + i` as holding an invalid record.
#[derive(Clone, Debug)]
struct Chunk {
    first: usize,
    actions: Box<[Action]>,
    bad: u32,
}

/// How an action-set id becomes a span of the action records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sets {
    /// `sets + 1` ascending u32 offsets, proven at load.
    Offsets(usize),
    /// Every set is a single action: set `i` is action `i`.
    /// Conflicts compile to `Deferred` decisions, so this is the common case
    /// (every vendored language file measured has exactly as many sets as actions).
    Identity,
}

fn bits(n: usize) -> Box<[AtomicU64]> {
    (0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect()
}

/// One pointer-sized cell per chunk at load (16 bytes); decoded chunks are
/// boxed on first use.
fn chunks(sets: usize) -> Box<[OnceLock<Box<Chunk>>]> {
    (0..sets.div_ceil(CHUNK)).map(|_| OnceLock::new()).collect()
}

impl Clone for Lane {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows,
            count: self.count,
            values: self.values,
            bound: self.bound,
            proven: OnceLock::new(),
            memo: OnceLock::new(),
        }
    }
}

fn memo() -> Box<[AtomicU64]> {
    (0..MEMO).map(|_| AtomicU64::new(0)).collect()
}

impl Clone for PackedTable {
    fn clone(&self) -> Self {
        Self {
            bytes: self.bytes.clone(),
            start: self.start,
            base_end: self.base_end,
            end: self.end,
            has_v11_tail: self.has_v11_tail,
            states: self.states,
            state_count: self.state_count,
            externals: self.externals,
            lex_modes: self.lex_modes,
            lanes: self.lanes.clone(),
            masks: self.masks,
            mask_count: self.mask_count,
            words: self.words,
            sets: self.sets,
            set_count: self.set_count,
            actions: self.actions,
            action_count: self.action_count,
            chunks: OnceLock::new(),
            arity: self.arity.clone(),
            decisions: self.decisions,
            eager: OnceLock::new(),
            end_cells: self.end_cells,
            end_cells_count: self.end_cells_count,
            state_end_policy: self.state_end_policy,
            state_end_policy_count: self.state_end_policy_count,
            layout_fallback: self.layout_fallback,
            layout_fallback_words: self.layout_fallback_words,
            legacy_layout_fallback: self.legacy_layout_fallback,
        }
    }
}

/// Behavior is the wire slice plus the bounds bound from sibling sections;
/// proof caches are derived state and never affect equality.
impl PartialEq for PackedTable {
    fn eq(&self, other: &Self) -> bool {
        self.wire_slice() == other.wire_slice()
            && self.arity == other.arity
            && self.decisions == other.decisions
            && self.legacy_layout_fallback == other.legacy_layout_fallback
    }
}
impl Eq for PackedTable {}

impl std::fmt::Debug for PackedTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackedTable")
            .field("wire_bytes", &(self.end - self.start))
            .field("sets", &self.set_count)
            .field("actions", &self.action_count)
            .finish_non_exhaustive()
    }
}

fn fail(offset: usize, reason: &'static str) -> LangFileError {
    LangFileError { offset, reason }
}

impl PackedTable {
    /// Canonical wire slice for re-encoding and equality.
    pub(crate) fn wire_slice(&self) -> &[u8] {
        &self.bytes.as_slice()[self.start..self.end]
    }
    /// Pre-v11 base wire slice (before any v11 tail), for canonical identity binding.
    pub(crate) fn base_wire_slice(&self) -> &[u8] {
        &self.bytes.as_slice()[self.start..self.base_end]
    }
    pub(crate) fn has_v11_tail(&self) -> bool {
        self.has_v11_tail
    }
    pub(crate) fn end_cells_count(&self) -> usize {
        self.end_cells_count
    }
    pub(crate) fn end_cell(&self, cell_id: u16) -> Option<MaterializedEndCell> {
        let idx = usize::from(cell_id);
        if idx >= self.end_cells_count {
            return None;
        }
        let b = self.bytes.as_slice();
        let p = self.end_cells + idx * 10;
        Some(MaterializedEndCell {
            prod_id: u32_at(b, p),
            arity: u16_at(b, p + 4),
            lhs: u16_at(b, p + 6),
            flags: b[p + 8],
            _pad: b[p + 9],
        })
    }
    pub(crate) fn end_borrow_class(&self, state: StateId) -> EndBorrowClass {
        let idx = state as usize;
        if !self.has_v11_tail || idx >= self.state_end_policy_count {
            return EndBorrowClass::Forbidden;
        }
        let policy = u16_at(self.bytes.as_slice(), self.state_end_policy + idx * 2);
        EndBorrowClass::from_policy(policy)
    }
    pub(crate) fn allows_misplaced_layout_fallback(&self, state: StateId) -> bool {
        let idx = state as usize;
        if !self.has_v11_tail {
            return self.legacy_layout_fallback && idx < self.state_count;
        }
        let word = idx / 64;
        if word >= self.layout_fallback_words {
            return false;
        }
        (u64_at(self.bytes.as_slice(), self.layout_fallback + word * 8) >> (idx % 64)) & 1 != 0
    }
    #[cfg(feature = "compiler")]
    pub(crate) fn legacy_layout_fallback(&self) -> bool {
        self.legacy_layout_fallback
    }
    /// Deferred decisions load after the table; actions naming a decision at
    /// or past `count` are never served. Load performs no lookup, so no
    /// chunk is decoded before this bound is set.
    pub(super) fn bind_decisions(&mut self, count: usize) {
        self.decisions = count;
    }
    /// Production arities (already extracted during production decoding).
    ///
    /// Ordering invariant: [`decode_packed`] initializes `arity` to an empty
    /// slice and decodes action records lazily on first state lookup; callers
    /// must invoke `bind_arity` before any action lookup occurs (safe during
    /// language activation because `deferred::decode` never inspects actions
    /// prior to `bind_arity`).
    pub(super) fn bind_arity(&mut self, arity: Box<[u16]>) {
        self.arity = arity;
    }
    /// The lexer section loads after the table; a record whose lexical mode
    /// is at or past `count` is never served.
    pub(super) fn bind_lex_modes(&mut self, count: usize) {
        self.lex_modes = count;
    }
    pub(crate) fn state_count(&self) -> usize {
        self.state_count
    }
    /// Raw `(lex, external)` mode fields of an existing state's record.
    pub(super) fn record_modes(&self, state: usize) -> (u16, u16) {
        let b = self.bytes.as_slice();
        let p = self.states + state * 12;
        (u16_at(b, p + 8), u16_at(b, p + 10))
    }
    /// A state's modes, bounded on every read (`None`: never served).
    pub(crate) fn modes(&self, state: StateId) -> Option<(u16, u16)> {
        let state = state as usize;
        if state >= self.state_count {
            return None;
        }
        let (lex, external) = self.record_modes(state);
        (usize::from(lex) < self.lex_modes && usize::from(external) < self.externals)
            .then_some((lex, external))
    }
    /// A state's row id in one lane, bounded by the state and row counts.
    #[inline]
    fn state_row(&self, state: StateId, goto: bool) -> Option<usize> {
        if state as usize >= self.state_count {
            return None;
        }
        let id = u32_at(
            self.bytes.as_slice(),
            self.states + state as usize * 12 + usize::from(goto) * 4,
        ) as usize;
        (id < self.lanes[usize::from(goto)].count).then_some(id)
    }
    /// The row descriptor, proven on first use (`None`: never served). Row
    /// ids come from `state_row`, which bounds them by the row count.
    #[inline]
    fn row(&self, goto: bool, id: usize) -> Option<[usize; 4]> {
        let lane = &self.lanes[usize::from(goto)];
        let b = self.bytes.as_slice();
        let p = lane.rows + id * 16;
        let row = [0, 4, 8, 12].map(|k| u32_at(b, p + k) as usize);
        let proven = lane.proven.get_or_init(|| bits(lane.count));
        let (word, bit) = (&proven[id / 64], 1_u64 << (id % 64));
        if word.load(Relaxed) & bit == 0 {
            if !self.row_valid(lane, row) {
                return None;
            }
            word.fetch_or(bit, Relaxed);
        }
        Some(row)
    }
    /// Masks are in range, the default and every listed value are below the
    /// lane bound, and the exception span lies inside the value array.
    fn row_valid(&self, lane: &Lane, [first, default, mask, exceptions]: [usize; 4]) -> bool {
        if mask >= self.mask_count || exceptions >= self.mask_count || default >= lane.bound {
            return false;
        }
        let Some(n) = self.exception_count(mask, exceptions) else {
            return false;
        };
        first
            .checked_add(n)
            .is_some_and(|end| end <= lane.values.len)
            && (n == 0 || (lane.values.max_range(&self.bytes, first, n) as usize) < lane.bound)
    }
    fn mask(&self, id: usize) -> (usize, usize, usize) {
        let b = self.bytes.as_slice();
        let p = self.masks + id * 8;
        (
            usize::from(u16_at(b, p)),
            usize::from(u16_at(b, p + 2)),
            u32_at(b, p + 4) as usize,
        )
    }
    #[inline]
    fn word(&self, index: usize) -> u64 {
        u64_at(self.bytes.as_slice(), self.words + index * 8)
    }
    fn exception_count(&self, mask: usize, exceptions: usize) -> Option<usize> {
        let (start, len, base) = self.mask(mask);
        let (first, count, offset) = self.mask(exceptions);
        let mut n = 0;
        for i in 0..count {
            let bits = self.word(offset + i);
            if bits != 0 {
                let j = (first + i).checked_sub(start)?;
                if j >= len || bits & !self.word(base + j) != 0 {
                    return None;
                }
                n += bits.count_ones() as usize;
            }
        }
        Some(n)
    }
    #[inline]
    fn contains(&self, mask: usize, key: SymbolId) -> bool {
        let (first, count, offset) = self.mask(mask);
        let word = usize::from(key) / 64;
        word >= first
            && word - first < count
            && self.word(offset + word - first) & (1_u64 << (key % 64)) != 0
    }
    /// Position of `key` among the keys of `mask`, if present.
    #[inline]
    fn rank(&self, mask: usize, key: SymbolId) -> Option<usize> {
        let (first, count, offset) = self.mask(mask);
        let word = usize::from(key) / 64;
        if word < first || word - first >= count {
            return None;
        }
        let bits = self.word(offset + word - first);
        let bit = 1_u64 << (key % 64);
        if bits & bit == 0 {
            return None;
        }
        let below = (offset..offset + word - first)
            .map(|i| self.word(i).count_ones() as usize)
            .sum::<usize>();
        Some(below + (bits & (bit - 1)).count_ones() as usize)
    }
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn value(&self, goto: bool, row: usize, key: SymbolId) -> Option<u32> {
        if let Some(table) = self.lanes[usize::from(goto)].memo.get() {
            let entry = table[memo_slot(row, key)].load(Relaxed);
            if entry & 0xff_ffff_ffff == (row as u64 + 1) | (u64::from(key) << 24) {
                return (entry >> 40).checked_sub(1).map(|v| v as u32);
            }
        }
        self.value_miss(goto, row, key)
    }
    #[cold]
    #[inline(never)]
    fn value_miss(&self, goto: bool, row: usize, key: SymbolId) -> Option<u32> {
        let value = self.derive_value(goto, row, key);
        if let Some(entry) = memo_entry(row, key, value) {
            let table = self.lanes[usize::from(goto)].memo.get_or_init(memo);
            table[memo_slot(row, key)].store(entry, Relaxed);
        }
        value
    }
    fn derive_value(&self, goto: bool, row: usize, key: SymbolId) -> Option<u32> {
        let [first, default, mask, exceptions] = self.row(goto, row)?;
        if !self.contains(mask, key) {
            return None;
        }
        Some(match self.rank(exceptions, key) {
            Some(i) => self.lanes[usize::from(goto)]
                .values
                .get(&self.bytes, first + i),
            None => u32::try_from(default).unwrap_or(u32::MAX),
        })
    }
    fn span(&self, set: usize) -> (usize, usize) {
        match self.sets {
            Sets::Offsets(p) => {
                let b = self.bytes.as_slice();
                let first = u32_at(b, p + set * 4) as usize;
                (first, u32_at(b, p + set * 4 + 4) as usize)
            }
            Sets::Identity => (set, set + 1),
        }
    }
    /// Decode and prove one chunk of sets: shift targets against the state
    /// count, reductions against their production's arity, decisions against
    /// the deferred plan count. Spans ascend (proven at load), so the chunk
    /// decodes each record once.
    fn decode_chunk(&self, chunk: usize) -> Chunk {
        let sets = chunk * CHUNK..(chunk * CHUNK + CHUNK).min(self.set_count);
        let first = self.span(sets.start).0;
        let end = self.span(sets.end - 1).1;
        let b = self.bytes.as_slice();
        let states = self.lanes[1].bound;
        let mut bad = 0_u32;
        let mut actions = Vec::with_capacity(end - first);
        for set in sets.clone() {
            let (from, to) = self.span(set);
            for i in from..to {
                let a = &b[self.actions + i * 8..self.actions + i * 8 + 8];
                let count = u16_at(a, 2);
                let value = u32_at(a, 4);
                let flat = a[1] == 0 && count == 0;
                let action = match a[0] {
                    0 | 1 if flat && (value as usize) < states => Some(Action::Shift {
                        state: value,
                        extra: a[0] != 0,
                    }),
                    2 if a[1] == 0
                        && self
                            .arity
                            .get(value as usize)
                            .is_some_and(|&n| n == count) =>
                    {
                        Some(Action::Reduce {
                            production: value,
                            child_count: count,
                        })
                    }
                    3 if flat && (value as usize) < self.decisions => {
                        Some(Action::Deferred { decision: value })
                    }
                    4 if flat && value == 0 => Some(Action::Accept),
                    _ => None,
                };
                if action.is_none() {
                    bad |= 1 << (set - sets.start);
                }
                actions.push(action.unwrap_or(Action::Accept));
            }
        }
        Chunk {
            first,
            actions: actions.into_boxed_slice(),
            bad,
        }
    }
    #[inline]
    pub(crate) fn actions(&self, state: StateId, key: SymbolId) -> &[Action] {
        let Some(id) = self
            .state_row(state, false)
            .and_then(|row| self.value(false, row, key))
        else {
            return &[];
        };
        self.action_set(id as usize)
    }
    #[inline]
    fn action_set(&self, id: usize) -> &[Action] {
        let table = self.chunks.get_or_init(|| chunks(self.set_count));
        let chunk = table[id / CHUNK].get_or_init(|| Box::new(self.decode_chunk(id / CHUNK)));
        if chunk.bad & (1 << (id % CHUNK)) != 0 {
            return &[];
        }
        let (from, to) = self.span(id);
        &chunk.actions[from - chunk.first..to - chunk.first]
    }
    #[inline]
    pub(crate) fn goto(&self, state: StateId, key: SymbolId) -> Option<StateId> {
        self.state_row(state, true)
            .and_then(|row| self.value(true, row, key))
    }
    fn keys(&self, mask: Option<usize>) -> Keys<'_> {
        let (first, count, offset) = mask.map_or((0, 0, 0), |id| self.mask(id));
        Keys {
            bytes: self.bytes.as_slice(),
            next: self.words + offset * 8,
            end: self.words + (offset + count) * 8,
            base: first * 64,
            bits: 0,
        }
    }
    fn cells(&self, state: StateId, goto: bool) -> impl Iterator<Item = (SymbolId, u32)> + '_ {
        let row = self
            .state_row(state, goto)
            .and_then(|id| self.row(goto, id));
        let keys = self.keys(row.map(|r| r[2]));
        let mut exceptions = self.keys(row.map(|r| r[3])).enumerate().peekable();
        let [first, default, ..] = row.unwrap_or_default();
        let default = u32::try_from(default).unwrap_or(u32::MAX);
        let values = &self.lanes[usize::from(goto)].values;
        keys.map(move |key| {
            let value = exceptions
                .next_if(|&(_, s)| s == key)
                .map_or(default, |(i, _)| values.get(&self.bytes, first + i));
            (key, value)
        })
    }
    /// Cells whose set failed its proof are skipped, never served.
    pub(crate) fn action_cells(
        &self,
        state: StateId,
    ) -> impl Iterator<Item = (SymbolId, &[Action])> {
        self.cells(state, false)
            .map(move |(s, id)| (s, self.action_set(id as usize)))
            .filter(|cell| !cell.1.is_empty())
    }
    /// The state's only non-extra action is one Reduce, or there is none.
    /// Pure function of the row bytes; cached because the eager check runs
    /// before every token and most states answer `None`.
    #[allow(clippy::cast_possible_truncation)]
    pub(crate) fn eager_candidate(&self, state: StateId) -> Option<Action> {
        let key = u64::from(state) + 1;
        let slot = ((u64::from(state).wrapping_mul(GOLDEN)) as usize) & (EAGER - 1);
        if let Some(table) = self.eager.get() {
            let entry = table[slot].load(Relaxed);
            if entry >> 32 == key {
                let low = entry as u32;
                if low == 0 {
                    return None;
                }
                let value = low - 1;
                return Some(Action::Reduce {
                    production: value >> 8,
                    child_count: (value & 0xff) as u16,
                });
            }
        }
        self.eager_candidate_miss(state, key, slot)
    }
    #[cold]
    #[inline(never)]
    fn eager_candidate_miss(&self, state: StateId, key: u64, slot: usize) -> Option<Action> {
        let found = self.scan_eager(state);
        // Key and answer share one word so racing writers cannot mix states.
        // Values that do not fit stay uncached; the bytes are immutable, so a
        // repeated computation returns the same answer.
        if key < 1 << 32 {
            let table = self.eager.get_or_init(eager);
            match found {
                None => table[slot].store(key << 32, Relaxed),
                Some(Action::Reduce {
                    production,
                    child_count,
                }) if production < 1 << 23 && child_count < 256 => {
                    let low = ((production << 8) | u32::from(child_count)) + 1;
                    table[slot].store((key << 32) | u64::from(low), Relaxed);
                }
                Some(_) => {}
            }
        }
        found
    }
    fn scan_eager(&self, state: StateId) -> Option<Action> {
        crate::table::scan_eager_cells(self.action_cells(state), None)
    }
    pub(crate) fn goto_cells(
        &self,
        state: StateId,
    ) -> impl Iterator<Item = (SymbolId, StateId)> + '_ {
        self.cells(state, true)
    }
}
struct Keys<'a> {
    bytes: &'a [u8],
    next: usize,
    end: usize,
    base: usize,
    bits: u64,
}
impl Iterator for Keys<'_> {
    type Item = SymbolId;
    fn next(&mut self) -> Option<SymbolId> {
        while self.bits == 0 {
            if self.next == self.end {
                return None;
            }
            self.bits = u64_at(self.bytes, self.next);
            self.next += 8;
            self.base += 64;
        }
        let bit = self.bits.trailing_zeros() as usize;
        self.bits &= self.bits - 1;
        u16::try_from(self.base - 64 + bit).ok()
    }
}

fn action_key(a: Action) -> (u8, u16, u32) {
    match a {
        Action::Shift { state, extra } => (u8::from(extra), 0, state),
        Action::Reduce {
            production,
            child_count,
        } => (2, child_count, production),
        Action::Deferred { decision } => (3, 0, decision),
        Action::Accept => (4, 0, 0),
    }
}

fn u32_len(len: usize) -> u32 {
    u32::try_from(len).unwrap_or(u32::MAX)
}

#[cfg(feature = "compiler")]
fn write_v11_tail(w: &mut Writer, table: &ParseTable, state_count: usize) {
    w.count(table.end_cells.len());
    for cell in &table.end_cells {
        w.u32(cell.prod_id);
        w.u16(cell.arity);
        w.u16(cell.lhs);
        w.u8(cell.flags);
        w.u8(0);
    }
    w.align();
    w.count(state_count);
    if table.state_end_policy.len() == state_count {
        for &policy in &table.state_end_policy {
            w.u16(policy);
        }
    } else {
        for _ in 0..state_count {
            w.u16(EndBorrowClass::FORBIDDEN_POLICY);
        }
    }
    w.align();
    let words = state_count.div_ceil(64);
    w.count(words);
    if table.layout_fallback.len() == words {
        for &word in &table.layout_fallback {
            w.u64(word);
        }
    } else if table
        .packed_rows()
        .is_some_and(PackedTable::legacy_layout_fallback)
    {
        for w_idx in 0..words {
            let rem = state_count - w_idx * 64;
            let word = if rem >= 64 {
                u64::MAX
            } else {
                (1_u64 << rem) - 1
            };
            w.u64(word);
        }
    } else {
        for _ in 0..words {
            w.u64(0);
        }
    }
    w.align();
}

/// Loaded rows are copied verbatim; compiled rows go through [`write_rows`].
#[cfg(feature = "compiler")]
pub(crate) fn encode(table: &ParseTable) -> Vec<u8> {
    if let Some(p) = table.packed_rows() {
        if p.has_v11_tail() {
            return p.wire_slice().to_vec();
        }
        // Upgrade v6..=v10 packed tables on `to_bytes()` by appending canonical
        // empty/conservative v11 tail metadata so v11 reload always validates.
        let mut w = Writer::with_capacity(p.wire_slice().len() + p.state_count() * 2 + 64);
        w.raw(p.wire_slice());
        write_v11_tail(&mut w, table, p.state_count());
        return w.finish();
    }
    let mut w = Writer::new();
    write_rows(&mut w, table);
    write_v11_tail(&mut w, table, table.states.len());
    w.finish()
}

/// The base rows in canonical wire form (no v11 tail): a language file's
/// bytes as loaded, compiled rows as `Language::to_bytes` writes them.
pub(crate) fn canonical_rows(table: &ParseTable) -> Cow<'_, [u8]> {
    if let Some(p) = table.packed_rows() {
        return Cow::Borrowed(p.base_wire_slice());
    }
    let mut w = Writer::new();
    write_rows(&mut w, table);
    Cow::Owned(w.finish())
}

/// Raw `lex, external` mode bytes of each 12-byte state record in canonical
/// rows; the records follow `start`, a zero word and their count.
pub(crate) fn mode_fields(rows: &[u8], states: usize) -> impl Iterator<Item = &[u8]> {
    rows.get(16..16 + states * 12)
        .unwrap_or_default()
        .as_chunks::<12>()
        .0
        .iter()
        .map(|record| &record[8..])
}

/// Version-4 writer. Wire order: start, 0, states (action row, goto row, lex,
/// external), action rows, goto rows (first, default, mask, exceptions),
/// masks, mask words, action values, goto values, set offsets (empty =
/// identity), actions, external-valid sets.
#[allow(clippy::too_many_lines, clippy::cast_possible_truncation)]
fn write_rows(w: &mut Writer, table: &ParseTable) {
    use std::collections::BTreeMap;
    let mut sets = BTreeMap::<Vec<(u8, u16, u32)>, u32>::new();
    let mut actions = Vec::new();
    let mut offsets = vec![0_u32];
    let mut masks = BTreeMap::<Vec<u16>, u32>::new();
    let mut mask_keys = Vec::<Vec<u16>>::new();
    let mut lists: [BTreeMap<Vec<u32>, u32>; 2] = Default::default();
    let mut values: [Vec<u32>; 2] = Default::default();
    let mut row_ids: [BTreeMap<[u32; 4], u32>; 2] = Default::default();
    let mut rows: [Vec<[u32; 4]>; 2] = Default::default();
    let mut states = Vec::new();
    for state in &table.states {
        let mut action_row = Vec::new();
        for (symbol, cell) in &state.actions {
            let key: Vec<_> = cell.iter().copied().map(action_key).collect();
            let id = *sets.entry(key.clone()).or_insert_with(|| {
                actions.extend(key);
                offsets.push(u32_len(actions.len()));
                u32_len(offsets.len() - 2)
            });
            action_row.push((*symbol, id));
        }
        let mut ids = [0; 2];
        for (lane, mut row) in [action_row, state.gotos.clone()].into_iter().enumerate() {
            row.sort_unstable_by_key(|e| e.0);
            let mut intern_mask = |keys: Vec<u16>| {
                *masks.entry(keys.clone()).or_insert_with(|| {
                    mask_keys.push(keys);
                    u32_len(mask_keys.len() - 1)
                })
            };
            let mask = intern_mask(row.iter().map(|e| e.0).collect());
            let mut counts = BTreeMap::<u32, usize>::new();
            for &(_, value) in &row {
                *counts.entry(value).or_default() += 1;
            }
            let default = counts
                .into_iter()
                .max_by_key(|&(value, count)| (count, std::cmp::Reverse(value)))
                .map_or(0, |e| e.0);
            row.retain(|e| e.1 != default);
            let exceptions = intern_mask(row.iter().map(|e| e.0).collect());
            let list: Vec<u32> = row.iter().map(|e| e.1).collect();
            let pool = &mut values[lane];
            let first = if list.is_empty() {
                0
            } else {
                *lists[lane].entry(list).or_insert_with_key(|list| {
                    pool.extend(list);
                    u32_len(pool.len() - list.len())
                })
            };
            let key = [first, default, mask, exceptions];
            let lane_rows = &mut rows[lane];
            ids[lane] = *row_ids[lane].entry(key).or_insert_with(|| {
                lane_rows.push(key);
                u32_len(lane_rows.len() - 1)
            });
        }
        states.push((ids, state.lex_mode, state.external_mode));
    }
    w.u32(table.start);
    w.u32(0);
    w.count(states.len());
    for (ids, lex, ext) in states {
        w.u32(ids[0]);
        w.u32(ids[1]);
        w.u16(lex);
        w.u16(ext);
    }
    for lane in &rows {
        w.count(lane.len());
        for row in lane {
            for &field in row {
                w.u32(field);
            }
        }
    }
    let mut words = Vec::new();
    w.count(mask_keys.len());
    for keys in mask_keys {
        let first = keys.first().map_or(0, |s| usize::from(*s) / 64);
        let end = keys.last().map_or(first, |s| usize::from(*s) / 64 + 1);
        w.u16(first as u16);
        w.u16((end - first) as u16);
        w.u32(u32_len(words.len()));
        let offset = words.len();
        words.resize(offset + end - first, 0_u64);
        for key in keys {
            words[offset + usize::from(key) / 64 - first] |= 1_u64 << (key % 64);
        }
    }
    w.list(&words, |w, &word| w.u64(word));
    for lane in &values {
        crate::langfile::compact::numbers(w, lane);
    }
    let identity = offsets.windows(2).all(|p| p[1] == p[0] + 1);
    w.list(if identity { &[][..] } else { &offsets[..] }, |w, &o| {
        w.u32(o);
    });
    w.count(actions.len());
    for (tag, count, value) in actions {
        w.u8(tag);
        w.u8(0);
        w.u16(count);
        w.u32(value);
    }
    w.list(&table.external_valid, |w, row| {
        w.list(row, |w, &v| w.bool(v));
    });
}

/// Structural load: counts, truncation, alignment, padding, masks (range,
/// contiguity, symbol bound) and the optional set table. State records, row
/// descriptors, values and action records are proven on first use (see the
/// module law); `arity` supplies the production arities reduce records meet
/// then (when passed empty during staged activation, callers must invoke
/// [`PackedTable::bind_arity`] before any action lookup; `deferred::decode`
/// never inspects actions before `bind_arity` runs).
#[allow(clippy::too_many_lines)]
pub(crate) fn decode_packed(
    mut r: Reader<'_>,
    bytes: Bytes,
    symbols: usize,
    arity: &[u16],
    version: u32,
    legacy_layout_fallback: bool,
) -> Result<ParseTable> {
    let start_offset = r.offset();
    let start = r.u32()?;
    r.zero32()?;
    let states = r.records(12)?;
    r.check(
        u32::try_from(states.len()).is_ok() && (start as usize) < states.len(),
        "invalid parse state count",
    )?;
    let action_rows = r.records(16)?;
    let goto_rows = r.records(16)?;
    let masks = r.records(8)?;
    r.check(masks.len() > 0, "missing parse masks")?;
    let words = r.records(8)?;
    let action_values = Numbers::read(&mut r)?;
    let goto_values = Numbers::read(&mut r)?;
    let offsets = r.records(4)?;
    let action_records = r.records(8)?;
    let external_valid = r.list(8, |r| Ok(r.bool_vec()?.into_boxed_slice()))?;
    r.align()?;
    let base_end = r.offset();
    let state_count = states.len();
    let (
        has_v11_tail,
        end,
        end_cells,
        end_cells_count,
        state_end_policy,
        state_end_policy_count,
        layout_fallback,
        layout_fallback_words,
    ) = if version >= 11 {
        let end_cells_rec = r.records(10)?;
        r.check(
            end_cells_rec.len() <= usize::from(EndBorrowClass::FORBIDDEN_POLICY),
            "end cells exceed policy range",
        )?;
        for (i, rec) in end_cells_rec.raw().as_chunks::<10>().0.iter().enumerate() {
            let prod_id = u32_at(rec, 0);
            let end_arity = u16_at(rec, 4);
            let lhs = u16_at(rec, 6);
            let flags = rec[8];
            let pad = rec[9];
            let rec_off = end_cells_rec.base() + i * 10;
            if pad != 0 || (flags & !MaterializedEndCell::KNOWN_FLAGS) != 0 {
                return Err(fail(rec_off, "invalid end cell flags or padding"));
            }
            if usize::from(lhs) >= symbols {
                return Err(fail(rec_off + 6, "end cell lhs out of range"));
            }
            let Some(&prod_arity) = arity.get(prod_id as usize) else {
                return Err(fail(rec_off, "end cell production out of range"));
            };
            if prod_arity != end_arity {
                return Err(fail(rec_off + 4, "end cell arity differs from production"));
            }
        }
        let policy_rec = r.records(2)?;
        r.check(
            policy_rec.len() == state_count,
            "state end policy dimensions",
        )?;
        for (i, rec) in policy_rec.raw().as_chunks::<2>().0.iter().enumerate() {
            let policy = u16_at(rec, 0);
            if policy != EndBorrowClass::DIRECT_POLICY
                && policy != EndBorrowClass::FORBIDDEN_POLICY
                && usize::from(policy) >= end_cells_rec.len()
            {
                return Err(fail(
                    policy_rec.base() + i * 2,
                    "end policy cell out of range",
                ));
            }
        }
        let fallback_rec = r.records(8)?;
        let expected_words = state_count.div_ceil(64);
        r.check(
            fallback_rec.len() == expected_words,
            "layout fallback dimensions",
        )?;
        if !state_count.is_multiple_of(64) {
            let last = u64_at(fallback_rec.raw(), (expected_words - 1) * 8);
            if last >> (state_count % 64) != 0 {
                return Err(fail(
                    fallback_rec.base() + (expected_words - 1) * 8,
                    "nonzero layout fallback tail bits",
                ));
            }
        }
        r.align()?;
        let end = r.offset();
        r.finish()?;
        (
            true,
            end,
            end_cells_rec.base(),
            end_cells_rec.len(),
            policy_rec.base(),
            policy_rec.len(),
            fallback_rec.base(),
            fallback_rec.len(),
        )
    } else {
        r.finish()?;
        (false, base_end, 0, 0, 0, 0, 0, 0)
    };
    let (sets, set_count) = if offsets.len() == 0 {
        (Sets::Identity, action_records.len())
    } else {
        let o = offsets.raw();
        let mut previous = u32_at(o, 0);
        let mut ascending = previous == 0;
        for i in 1..offsets.len() {
            let next = u32_at(o, i * 4);
            ascending &= next > previous;
            previous = next;
        }
        if !ascending || previous as usize != action_records.len() {
            return Err(fail(offsets.base(), "invalid action span"));
        }
        (Sets::Offsets(offsets.base()), offsets.len() - 1)
    };
    r.check(set_count > 0, "missing action sets")?;
    check_masks(masks, words, symbols)?;

    // No per-state loop: row ids and modes are bounded when a record is read.
    let externals = external_valid.len();
    let lane = |rows: Records<'_>, values: Numbers, bound: usize| Lane {
        rows: rows.base(),
        count: rows.len(),
        values,
        bound,
        proven: OnceLock::new(),
        memo: OnceLock::new(),
    };
    Ok(ParseTable::packed(
        start,
        external_valid,
        PackedTable {
            lanes: [
                lane(action_rows, action_values, set_count),
                lane(goto_rows, goto_values, state_count),
            ],
            bytes,
            start: start_offset,
            base_end,
            end,
            has_v11_tail,
            states: states.base(),
            state_count,
            externals,
            lex_modes: 0,
            masks: masks.base(),
            mask_count: masks.len(),
            words: words.base(),
            sets,
            set_count,
            actions: action_records.base(),
            action_count: action_records.len(),
            chunks: OnceLock::new(),
            arity: Box::default(),
            decisions: 0,
            eager: OnceLock::new(),
            end_cells,
            end_cells_count,
            state_end_policy,
            state_end_policy_count,
            layout_fallback,
            layout_fallback_words,
            legacy_layout_fallback: !has_v11_tail && legacy_layout_fallback,
        },
    ))
}

/// Mask ranges are contiguous and claim every word; the highest key of each
/// mask lives in its last nonzero word, so the symbol bound costs O(masks).
fn check_masks(masks: Records<'_>, words: Records<'_>, symbols: usize) -> Result<()> {
    let (m, w) = (masks.raw(), words.raw());
    let mut word_end = 0;
    for i in 0..masks.len() {
        let p = i * 8;
        let first = usize::from(u16_at(m, p));
        let count = usize::from(u16_at(m, p + 2));
        let offset = u32_at(m, p + 4) as usize;
        if first + count > 1024 || offset != word_end || count > words.len() - offset {
            return Err(fail(masks.base() + p, "invalid parse mask"));
        }
        let highest = (0..count)
            .rev()
            .map(|k| (k, u64_at(w, (offset + k) * 8)))
            .find(|&(_, bits)| bits != 0)
            .map(|(word, bits)| (first + word) * 64 + (63 - bits.leading_zeros() as usize));
        if highest.is_some_and(|key| key >= symbols) {
            return Err(fail(masks.base() + p, "parse symbol out of range"));
        }
        word_end += count;
    }
    if word_end != words.len() {
        return Err(fail(words.base(), "unclaimed parse masks"));
    }
    Ok(())
}
