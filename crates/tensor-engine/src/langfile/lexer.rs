use super::compact::{Rows, numbers};
use super::wire::Writer;
use super::{
    LangFileError, Result,
    compact::{Bytes, Comb, Numbers},
    wire::{Reader, i32_at, u16_at, u32_at, u64_at},
};
use crate::control::Work;
use crate::derived::Derived;
use crate::language::{ERROR, MAX_IDS};
use crate::lexer::Eof;
use crate::lexer::{
    Accept, DEAD, DfaRows, ExternalArb, LONG_WALK, LexTables, Mode, PackedRows, UnifiedAccept,
    UnifiedCandidate, UnifiedDfaPartition, Walk, walk, walk_exact,
};
use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[cfg(feature = "compiler")]
fn write_v11_tail(w: &mut Writer, t: &LexTables) {
    let u = &t.unified;
    w.list(&u.mode_bitsets, |w, &word| w.u64(word));
    w.list(&u.direct_masks, |w, &id| w.u32(id));
    w.list(&u.recovery_mode_masks, |w, &id| w.u32(id));
    w.list(&u.external_arb, |w, &arb| w.u8(arb as u8));
    w.count(u.partitions.len());
    for part in &u.partitions {
        w.u32(part.start);
        w.u32(part.after_separator);
        w.u32(part.mode_bitset_id);
        w.u32(part.state_count);
        write_partition_rows(w, t.class_count, part);
        numbers(w, &part.accept_index);
        w.count(part.accepts.len());
        for a in &part.accepts {
            w.u16(a.symbol);
            w.u16(a.order);
            w.i32(a.precedence);
            w.u32(a.mode_bitset_id);
            w.u8(a.flags);
            w.u8(0);
            w.u16(0);
        }
        w.align();
    }
}

fn write_partition_rows(w: &mut Writer, class_count: usize, part: &UnifiedDfaPartition) {
    let mut rows = Rows::new();
    let state_count = part.state_count as usize;
    let mut row_ids = Vec::with_capacity(state_count);
    for state in 0..state_count {
        let mut row = Vec::new();
        for class in 0..class_count {
            let idx = state * class_count + class;
            let target = part.transitions.get(idx).copied().unwrap_or(DEAD);
            let skip = part.skips.get(idx).copied().unwrap_or(false);
            if target != DEAD {
                row.push((
                    u16::try_from(class).unwrap_or(u16::MAX),
                    ((target + 1) << 1) | u32::from(skip),
                ));
            }
        }
        row_ids.push(rows.intern(row));
    }
    numbers(w, &row_ids);
    rows.write(w);
}

#[cfg(feature = "compiler")]
pub(crate) fn encode(t: &LexTables) -> Vec<u8> {
    if let Some(p) = &t.packed {
        // The nonempty-state wire invariant is kept here, not in the decoder:
        // copying a zero-row packed view verbatim would emit an unloadable
        // section, so fall through and synthesize the dummy rejecting row.
        if p.state_count() > 0 {
            if p.has_v11_tail() {
                return p.wire_slice().to_vec();
            }
            // Upgrade v6..=v10 packed lexer tables on `to_bytes()` by appending
            // canonical empty v11 tail metadata so v11 reload always validates.
            let mut w = Writer::with_capacity(p.wire_slice().len() + 64);
            w.raw(p.wire_slice());
            write_v11_tail(&mut w, t);
            return w.finish();
        }
    }
    let mut w = Writer::new();
    write_rows(&mut w, t);
    write_v11_tail(&mut w, t);
    w.finish()
}

/// The base DFA rows in canonical wire form (no v11 tail): a language file's
/// bytes as loaded, compiled rows as `Language::to_bytes` writes them.
fn canonical_rows(t: &LexTables) -> Cow<'_, [u8]> {
    if let Some(p) = &t.packed {
        return Cow::Borrowed(p.base_wire_slice());
    }
    let mut w = Writer::new();
    write_rows(&mut w, t);
    Cow::Owned(w.finish())
}

/// A unified partition's transition rows in canonical wire form.
fn canonical_partition_rows(t: &LexTables, partition: usize) -> Cow<'_, [u8]> {
    if let Some(p) = &t.packed {
        return Cow::Borrowed(p.unified_transitions_wire_slice(partition));
    }
    let mut w = Writer::new();
    if let Some(part) = t.unified.partitions.get(partition) {
        write_partition_rows(&mut w, t.class_count, part);
    }
    Cow::Owned(w.finish())
}

fn write_rows(w: &mut Writer, t: &LexTables) {
    w.u32(u32::try_from(t.class_count).unwrap_or(u32::MAX));
    w.u32(t.separator_start);
    w.u16(t.word.unwrap_or(ERROR));
    w.u16(t.end);
    w.u16(t.error_mode);
    w.u16(t.word_mode.map_or(0, |mode| mode + 1));
    w.raw(&t.byte_classes);
    w.count(t.modes.len());
    for mode in &t.modes {
        w.u32(mode.start);
        w.u32(mode.after_separator);
        w.u32(mode.keywords);
        w.u32(mode.keywords_after_separator);
        w.bool(mode.word_allowed);
        w.bool(mode.word_allowed_after_separator);
        w.bool(mode.separators);
        w.u8(mode.eof as u8);
        w.u32(u32::from(mode.invalid_atoms) | (u32::from(mode.recheck_rejected) << 1));
    }
    let mut rows = Rows::new();
    let mut row_ids = Vec::new();
    for state in 0..t.accepts.len() {
        let mut row = Vec::new();
        let state_id = u32::try_from(state).unwrap_or(u32::MAX);
        for class in 0..t.class_count {
            let (target, skip) = t.transition(state_id, class);
            if target != DEAD {
                row.push((
                    u16::try_from(class).unwrap_or(u16::MAX),
                    ((target + 1) << 1) | u32::from(skip),
                ));
            }
        }
        row_ids.push(rows.intern(row));
    }
    // An all-external grammar can have no internal DFA states: every start is
    // DEAD. Keep the wire's nonempty-state invariant with one rejecting row,
    // without changing any start or relaxing validation of supplied language files.
    if row_ids.is_empty() {
        row_ids.push(rows.intern(Vec::new()));
    }
    numbers(w, &row_ids);
    rows.write(w);
    let mut pool = Vec::<Accept>::new();
    let mut accept_ids = Vec::new();
    for &accept in &t.accepts {
        let id = accept.map_or(0, |a| {
            let id = pool.iter().position(|&b| a == b).unwrap_or_else(|| {
                pool.push(a);
                pool.len() - 1
            });
            u32::try_from(id).unwrap_or(u32::MAX).saturating_add(1)
        });
        accept_ids.push(id);
    }
    accept_ids.resize(row_ids.len(), 0);
    numbers(w, &accept_ids);
    w.count(pool.len());
    for a in pool {
        w.u16(a.symbol);
        w.u16(a.order);
        w.i32(a.precedence);
        w.bool(a.from_string);
        w.u8(0);
        w.u16(0);
    }
}

fn eof(r: &mut Reader<'_>) -> Result<Eof> {
    [Eof::End, Eof::Reject, Eof::LiteralNul]
        .get(usize::from(r.u8()?))
        .copied()
        .ok_or_else(|| r.error("unknown lexical EOF observation"))
}

/// Validate vocabulary references and unified DFA invariants for both the main lexer and scanner DFAs.
pub(crate) fn validate(t: &LexTables, symbols: usize) -> Result<()> {
    super::require(
        t.end == crate::language::END && t.word.is_none_or(|s| usize::from(s) < symbols),
        "invalid lexer vocabulary binding",
    )?;
    if let Some(packed) = &t.packed {
        if packed.validated_symbols() == Some(symbols) {
            return Ok(());
        }
        super::require(
            packed.pool().iter().all(|a| usize::from(a.symbol) < symbols),
            "DFA accept symbol out of range",
        )?;
        if let Some((offset, reason)) = packed.validate_unified_symbols(symbols) {
            return Err(LangFileError { offset, reason });
        }
        return Ok(());
    }
    super::require(
        t.accepts
            .iter()
            .flatten()
            .all(|a| usize::from(a.symbol) < symbols),
        "DFA accept symbol out of range",
    )?;
    super::require(
        t.unified
            .partitions
            .iter()
            .flat_map(|p| &p.accepts)
            .all(|a| usize::from(a.symbol) < symbols && a.flags & !UnifiedAccept::KNOWN_FLAGS == 0),
        "unified DFA accept symbol or flags out of range",
    )?;
    Ok(())
}

/// DFA rows feed in their canonical wire form, so compiled tables and the
/// language file `Language::to_bytes` writes for them bind one identity. The
/// row stream is the one loaded tables always fed; the version 2 tag in
/// `langfile::prepared_identity` still moves every identity.
pub(crate) fn feed_identity(t: &LexTables, h: &mut super::IdentityHasher) {
    h.usizele(t.class_count);
    h.u32le(t.separator_start);
    h.u16le(t.word.unwrap_or(ERROR));
    h.u16le(t.end);
    h.u16le(t.error_mode);
    h.blob(&t.byte_classes);
    h.usizele(t.modes.len());
    for m in &t.modes {
        h.u32le(m.start);
        h.u32le(m.after_separator);
        h.u32le(m.keywords);
        h.u32le(m.keywords_after_separator);
        h.flag(m.word_allowed);
        h.flag(m.word_allowed_after_separator);
        h.flag(m.separators);
        h.flag(m.recheck_rejected);
    }
    h.byte(1);
    h.blob(&canonical_rows(t));
    feed_unified_identity(t, h);
}

fn feed_unified_identity(t: &LexTables, h: &mut super::IdentityHasher) {
    let mode_words = t.unified_mode_words();
    let bitset_count = t.unified_bitset_count();
    h.usizele(mode_words);
    h.usizele(bitset_count);
    for b in 0..bitset_count {
        let id = u32::try_from(b).unwrap_or(u32::MAX);
        for w in 0..mode_words {
            h.u64le(t.unified_bitset_word(id, w));
        }
    }
    let direct_len = t.unified_direct_masks_len();
    h.usizele(direct_len);
    for m in 0..direct_len {
        h.u32le(
            t.unified_direct_mask(u16::try_from(m).unwrap_or(u16::MAX))
                .unwrap_or(0),
        );
    }
    let rec_len = t.unified_recovery_masks_len();
    h.usizele(rec_len);
    for m in 0..rec_len {
        h.u32le(
            t.unified_recovery_mask(u16::try_from(m).unwrap_or(u16::MAX))
                .unwrap_or(0),
        );
    }
    let arb_len = t.unified_external_arb_len();
    h.usizele(arb_len);
    for m in 0..arb_len {
        h.byte(t.unified_external_arb(u16::try_from(m).unwrap_or(u16::MAX)) as u8);
    }
    let part_count = t.unified_partition_count();
    h.usizele(part_count);
    for pi in 0..part_count {
        if let Some((start, after_sep, mode_bitset_id, state_count)) = t.unified_partition_meta(pi)
        {
            h.u32le(start);
            h.u32le(after_sep);
            h.u32le(mode_bitset_id);
            h.u32le(state_count);
        }
        h.byte(1);
        h.blob(&canonical_partition_rows(t, pi));
        if let Some((_, _, _, state_count)) = t.unified_partition_meta(pi) {
            for s in 0..=state_count as usize {
                h.u32le(t.unified_accept_index_at(pi, s).unwrap_or(0));
            }
        }
        let accept_total = t.unified_accept_total(pi);
        h.usizele(accept_total);
        for ai in 0..accept_total {
            if let Some(a) = t.unified_accept_at(pi, ai) {
                h.u16le(a.symbol);
                h.u16le(a.order);
                h.i32le(a.precedence);
                h.u32le(a.mode_bitset_id);
                h.byte(a.flags);
            }
        }
    }
}

pub(crate) fn valid_start(t: &LexTables, state: u32) -> bool {
    (state as usize) < t.state_count()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PackedUnifiedPartition {
    start: u32,
    after_separator: u32,
    mode_bitset_id: u32,
    state_count: u32,
    transitions_start: usize,
    transitions_end: usize,
    rows: Numbers,
    comb: Comb,
    accept_index: Numbers,
    accepts_base: usize,
    accepts_len: usize,
    cells: Derived<Option<Cells>>,
}

#[inline]
fn comb_cell(raw: &[u8], rows: Numbers, comb: &Comb, state: u32, class: usize) -> (u32, bool) {
    let row = rows.get_in(raw, state as usize) as usize;
    if row >= comb.rows() {
        return (DEAD, false);
    }
    // The encoder writes `(target + 1) << 1 | skip` (>= 2) in every occupied
    // slot. Codes 0 and 1 and out-of-range targets name no state and read as DEAD.
    match comb.find_in(raw, row, u16::try_from(class).unwrap_or(u16::MAX)) {
        Some(code) if code >= 2 && ((code >> 1) as usize) <= rows.len => {
            ((code >> 1) - 1, code & 1 != 0)
        }
        _ => (DEAD, false),
    }
}

impl PackedUnifiedPartition {
    #[inline]
    fn cells(&self) -> Option<&Cells> {
        self.cells
            .get_or_init(|| Cells::new(self.state_count as usize))
            .as_ref()
    }

    #[inline]
    fn cell_in(&self, raw: &[u8], state: u32, class: usize) -> (u32, bool) {
        comb_cell(raw, self.rows, &self.comb, state, class)
    }

    #[inline]
    fn accept_span(&self, raw: &[u8], state: u32) -> Option<(usize, usize)> {
        if state >= self.state_count {
            return None;
        }
        let start = self.accept_index.get_in(raw, state as usize) as usize;
        let end = self.accept_index.get_in(raw, state as usize + 1) as usize;
        Some((start, end))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct PackedUnifiedTail {
    mode_words: usize,
    mode_bitsets_base: usize,
    bitset_count: usize,
    direct_masks_base: usize,
    direct_masks_len: usize,
    recovery_masks_base: usize,
    recovery_masks_len: usize,
    external_arb_base: usize,
    external_arb_len: usize,
    partitions: Vec<PackedUnifiedPartition>,
}

/// Immutable, validated offsets into an owned or static language file, not a dense DFA.
#[derive(Clone, Debug, Eq)]
struct PackedDfa {
    bytes: Bytes,
    start: usize,
    base_end: usize,
    end: usize,
    has_v11_tail: bool,
    rows: Numbers,
    comb: Comb,
    accepts: Numbers,
    pool: Vec<Accept>,
    cells: Derived<Option<Cells>>,
    external_arb_symbols: Derived<(bool, Box<[u64]>)>,
    unified: PackedUnifiedTail,
    validated_symbols: Option<usize>,
}

impl PartialEq for PackedDfa {
    fn eq(&self, other: &Self) -> bool {
        self.bytes == other.bytes
            && self.start == other.start
            && self.base_end == other.base_end
            && self.end == other.end
            && self.has_v11_tail == other.has_v11_tail
            && self.rows == other.rows
            && self.comb == other.comb
            && self.accepts == other.accepts
            && self.pool == other.pool
            && self.cells == other.cells
            && self.external_arb_symbols == other.external_arb_symbols
            && self.unified == other.unified
    }
}
/// One token walk's view: the backing file is borrowed once per token, not per byte.
struct Borrowed<'a> {
    dfa: &'a PackedDfa,
    raw: &'a [u8],
}

impl DfaRows for Borrowed<'_> {
    #[inline]
    fn cell(&self, state: u32, class: usize) -> (u32, bool) {
        self.dfa.cell_in(self.raw, state, class)
    }
    #[inline]
    fn accept(&self, state: u32) -> Option<Accept> {
        self.dfa.accept_in(self.raw, state)
    }
}

/// Direct-mapped memo of `(state, class) -> (target, skip, target accept)`.
/// A packed cell read is four dependent variable-width loads (row id, base,
/// check, value) plus the accept id; a hit is one load and one compare. Each
/// slot is one atomic word holding its own key, so a racing fill can only
/// replace a whole entry and every hit is the exact packed answer.
/// Slot: high 32 bits `(state << 8 | class) + 1` (0 = vacant); low 32 bits
/// target+1 (24 bits, 0 = DEAD), skip (bit 24), accept code (bits 25..32: 0
/// none, 1..=126 pool index + 1, 127 read the accept array).
struct Cells {
    slots: Box<[AtomicU64]>,
    shift: u32,
}

const CELL_STATES: usize = (1 << 24) - 1;
const ACCEPT_LOOKUP: u32 = 127;

impl Cells {
    /// Absent when state ids do not fit the slot key. Size: about 32 slots per
    /// state, 64..=4096 slots (bench: one 32 KiB table per DFA at most, so a
    /// tiny nested scanner DFA does not pay a large zeroed table on first use).
    fn new(states: usize) -> Option<Self> {
        if states >= CELL_STATES {
            return None;
        }
        let bits = (states.saturating_mul(32))
            .next_power_of_two()
            .trailing_zeros()
            .clamp(6, 12);
        Some(Self {
            slots: (0..1usize << bits).map(|_| AtomicU64::new(0)).collect(),
            shift: 32 - bits,
        })
    }
}

struct Cached<'a> {
    dfa: &'a PackedDfa,
    raw: &'a [u8],
    cells: &'a Cells,
}

impl DfaRows for Cached<'_> {
    #[inline]
    fn cell(&self, state: u32, class: usize) -> (u32, bool) {
        let value = self.value(state, class);
        ((value & 0xFF_FFFF).wrapping_sub(1), value & (1 << 24) != 0)
    }
    #[inline]
    fn accept(&self, state: u32) -> Option<Accept> {
        self.dfa.accept_in(self.raw, state)
    }
    #[inline]
    fn step(&self, state: u32, class: usize) -> (u32, bool, Option<Accept>) {
        let value = self.value(state, class);
        let target = (value & 0xFF_FFFF).wrapping_sub(1);
        let accept = match value >> 25 {
            0 => None,
            ACCEPT_LOOKUP => self.dfa.accept_in(self.raw, target),
            id => self.dfa.pool.get(id as usize - 1).copied(),
        };
        (target, value & (1 << 24) != 0, accept)
    }
}

impl Cached<'_> {
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn value(&self, state: u32, class: usize) -> u32 {
        if state == DEAD {
            return 0;
        }
        let key = ((state << 8) | class as u32) + 1;
        let slot = &self.cells.slots[(key.wrapping_mul(0x9E37_79B9) >> self.cells.shift) as usize];
        let entry = slot.load(Relaxed);
        if (entry >> 32) as u32 == key {
            entry as u32
        } else {
            let value = self.fill(state, class);
            slot.store(u64::from(key) << 32 | u64::from(value), Relaxed);
            value
        }
    }

    #[cold]
    fn fill(&self, state: u32, class: usize) -> u32 {
        let (target, skip) = self.dfa.cell_in(self.raw, state, class);
        if target == DEAD {
            return 0;
        }
        let id = self.dfa.accepts.get_in(self.raw, target as usize);
        let code = if id == 0 || id as usize > self.dfa.pool.len() {
            0
        } else {
            id.min(ACCEPT_LOOKUP)
        };
        (target + 1) | u32::from(skip) << 24 | code << 25
    }
}

impl DfaRows for PackedDfa {
    #[inline]
    fn cell(&self, state: u32, class: usize) -> (u32, bool) {
        // Single-cell callers (scanner steps) read the comb directly: the
        // memo pays only inside token walks.
        self.cell_in(self.bytes.as_slice(), state, class)
    }
    #[inline]
    fn accept(&self, state: u32) -> Option<Accept> {
        self.accept_in(self.bytes.as_slice(), state)
    }
}

impl PackedRows for PackedDfa {
    fn state_count(&self) -> usize {
        self.rows.len
    }
    fn wire_slice(&self) -> &[u8] {
        &self.bytes.as_slice()[self.start..self.end]
    }
    fn pool(&self) -> &[Accept] {
        &self.pool
    }
    fn walk(
        &self,
        classes: &[u8; 256],
        state: u32,
        src: &[u8],
        start: usize,
        empty: bool,
        separators: bool,
        work: Work<'_>,
    ) -> Walk {
        let raw = self.bytes.as_slice();
        if let Some(cells) = self.cells() {
            let rows = Cached {
                dfa: self,
                raw,
                cells,
            };
            if separators {
                walk::<_, true>(&rows, classes, state, src, start, empty, work)
            } else {
                walk::<_, false>(&rows, classes, state, src, start, empty, work)
            }
        } else {
            let rows = Borrowed { dfa: self, raw };
            if separators {
                walk::<_, true>(&rows, classes, state, src, start, empty, work)
            } else {
                walk::<_, false>(&rows, classes, state, src, start, empty, work)
            }
        }
    }
    fn walk_exact(
        &self,
        classes: &[u8; 256],
        state: u32,
        bytes: &[u8],
        start: usize,
        work: Work<'_>,
    ) -> Option<Accept> {
        let raw = self.bytes.as_slice();
        match self.cells() {
            Some(cells) => walk_exact(
                &Cached {
                    dfa: self,
                    raw,
                    cells,
                },
                classes,
                state,
                bytes,
                start,
                work,
            ),
            None => walk_exact(
                &Borrowed { dfa: self, raw },
                classes,
                state,
                bytes,
                start,
                work,
            ),
        }
    }
    fn has_v11_tail(&self) -> bool {
        self.has_v11_tail
    }
    fn base_wire_slice(&self) -> &[u8] {
        &self.bytes.as_slice()[self.start..self.base_end]
    }
    fn unified_partition_count(&self) -> usize {
        self.unified.partitions.len()
    }
    fn unified_partition_meta(&self, partition: usize) -> Option<(u32, u32, u32, u32)> {
        self.unified
            .partitions
            .get(partition)
            .map(|p| (p.start, p.after_separator, p.mode_bitset_id, p.state_count))
    }
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn unified_cell(&self, partition: usize, state: u32, class: usize) -> (u32, bool) {
        let Some(p) = self.unified.partitions.get(partition) else {
            return (DEAD, false);
        };
        if state == DEAD || state >= p.state_count {
            return (DEAD, false);
        }
        let raw = self.bytes.as_slice();
        if class < 256
            && let Some(cells) = p.cells()
        {
            let key = ((state << 8) | class as u32) + 1;
            let slot = &cells.slots[(key.wrapping_mul(0x9E37_79B9) >> cells.shift) as usize];
            let entry = slot.load(Relaxed);
            let value = if (entry >> 32) as u32 == key {
                entry as u32
            } else {
                let (target, skip) = p.cell_in(raw, state, class);
                let value = if target == DEAD {
                    0
                } else {
                    (target + 1) | (u32::from(skip) << 24)
                };
                slot.store(u64::from(key) << 32 | u64::from(value), Relaxed);
                value
            };
            return ((value & 0xFF_FFFF).wrapping_sub(1), value & (1 << 24) != 0);
        }
        p.cell_in(raw, state, class)
    }
    fn unified_accept_len(&self, partition: usize, state: u32) -> usize {
        let Some(p) = self.unified.partitions.get(partition) else {
            return 0;
        };
        let Some((start, end)) = p.accept_span(self.bytes.as_slice(), state) else {
            return 0;
        };
        end.saturating_sub(start).min(p.accepts_len.saturating_sub(start))
    }
    fn unified_accept_get(&self, partition: usize, state: u32, index: usize) -> Option<UnifiedAccept> {
        let p = self.unified.partitions.get(partition)?;
        let raw = self.bytes.as_slice();
        let (start, end) = p.accept_span(raw, state)?;
        let pos = start.checked_add(index)?;
        (pos < end && pos < p.accepts_len).then(|| read_unified_accept(raw, p.accepts_base + pos * 16))
    }
    fn unified_accept_total(&self, partition: usize) -> usize {
        self.unified.partitions.get(partition).map_or(0, |p| p.accepts_len)
    }
    fn unified_accept_at(&self, partition: usize, index: usize) -> Option<UnifiedAccept> {
        let p = self.unified.partitions.get(partition)?;
        (index < p.accepts_len)
            .then(|| read_unified_accept(self.bytes.as_slice(), p.accepts_base + index * 16))
    }
    fn unified_accept_index_at(&self, partition: usize, state: usize) -> Option<u32> {
        let p = self.unified.partitions.get(partition)?;
        (state < p.accept_index.len).then(|| p.accept_index.get_in(self.bytes.as_slice(), state))
    }
    fn unified_transitions_wire_slice(&self, partition: usize) -> &[u8] {
        let Some(p) = self.unified.partitions.get(partition) else {
            return &[];
        };
        &self.bytes.as_slice()[p.transitions_start..p.transitions_end]
    }
    fn unified_mode_words(&self) -> usize {
        self.unified.mode_words
    }
    fn unified_bitset_count(&self) -> usize {
        self.unified.bitset_count
    }
    fn unified_bitset_word(&self, bitset_id: u32, word: usize) -> u64 {
        if word >= self.unified.mode_words || (bitset_id as usize) >= self.unified.bitset_count {
            return 0;
        }
        let idx = (bitset_id as usize) * self.unified.mode_words + word;
        u64_at(
            self.bytes.as_slice(),
            self.unified.mode_bitsets_base + idx * 8,
        )
    }
    fn unified_bitsets_intersect(&self, a: u32, b: u32) -> bool {
        let (words, count) = (self.unified.mode_words, self.unified.bitset_count);
        if (a as usize) >= count || (b as usize) >= count {
            return false;
        }
        let bytes = self.bytes.as_slice();
        let base = self.unified.mode_bitsets_base;
        let (a, b) = (a as usize * words, b as usize * words);
        (0..words).any(|w| {
            u64_at(bytes, base + (a + w) * 8) & u64_at(bytes, base + (b + w) * 8) != 0
        })
    }
    fn unified_direct_masks_len(&self) -> usize {
        self.unified.direct_masks_len
    }
    fn unified_direct_mask(&self, mode: usize) -> Option<u32> {
        (mode < self.unified.direct_masks_len).then(|| {
            u32_at(
                self.bytes.as_slice(),
                self.unified.direct_masks_base + mode * 4,
            )
        })
    }
    fn unified_recovery_masks_len(&self) -> usize {
        self.unified.recovery_masks_len
    }
    fn unified_recovery_mask(&self, mode: usize) -> Option<u32> {
        (mode < self.unified.recovery_masks_len).then(|| {
            u32_at(
                self.bytes.as_slice(),
                self.unified.recovery_masks_base + mode * 4,
            )
        })
    }
    fn unified_external_arb_len(&self) -> usize {
        self.unified.external_arb_len
    }
    fn unified_external_arb(&self, mode: usize) -> Option<ExternalArb> {
        (mode < self.unified.external_arb_len).then(|| {
            let b = self.bytes.as_slice()[self.unified.external_arb_base + mode];
            ExternalArb::from_wire(b).unwrap_or_default()
        })
    }
    fn unified_is_external_arb_symbol(&self, symbol: crate::language::SymbolId) -> bool {
        let (has_any, bits) = self.external_arb_info();
        if !*has_any {
            return false;
        }
        let s = usize::from(symbol);
        bits.get(s / 64).is_some_and(|&w| (w >> (s % 64)) & 1 != 0)
    }
    fn validate_unified_symbols(&self, symbols: usize) -> Option<(usize, &'static str)> {
        if self.validated_symbols == Some(symbols) || symbols > usize::from(u16::MAX) {
            return None;
        }
        let raw = self.bytes.as_slice();
        for p in &self.unified.partitions {
            let slice = &raw[p.accepts_base..p.accepts_base + p.accepts_len * 16];
            for (i, rec) in slice.as_chunks::<16>().0.iter().enumerate() {
                if usize::from(u16_at(rec, 0)) >= symbols {
                    return Some((p.accepts_base + i * 16, "unified DFA accept symbol out of range"));
                }
            }
        }
        None
    }
    fn validated_symbols(&self) -> Option<usize> {
        self.validated_symbols
    }
    fn direct_window_end(
        &self,
        classes: &[u8; 256],
        start_state: u32,
        sep_start: u32,
        src: &[u8],
        start: usize,
        work: Work<'_>,
    ) -> usize {
        let raw = self.bytes.as_slice();
        match self.cells() {
            Some(cells) => direct_window_in(
                &Cached {
                    dfa: self,
                    raw,
                    cells,
                },
                classes,
                start_state,
                sep_start,
                src,
                start,
                work,
            ),
            None => direct_window_in(
                &Borrowed { dfa: self, raw },
                classes,
                start_state,
                sep_start,
                src,
                start,
                work,
            ),
        }
    }
    #[allow(clippy::too_many_arguments)]
    fn walk_unified_partition(
        &self,
        classes: &[u8; 256],
        pi: usize,
        mut state: u32,
        src: &[u8],
        token_start: usize,
        ctx_flag: u8,
        mask_bitset: u32,
        allow_empty_direct: bool,
        filter_isolated_mask: Option<u32>,
        outlive: Option<(crate::language::SymbolId, i32)>,
        work: Work<'_>,
        check_reachable: &mut dyn FnMut(u32, usize, usize) -> Option<bool>,
    ) -> Option<UnifiedCandidate> {
        let p = self.unified.partitions.get(pi)?;
        let raw = self.bytes.as_slice();
        let cells = p.cells();
        let mut part_best: Option<UnifiedCandidate> = None;
        if allow_empty_direct
            && let Some(a) = self.unified_best_non_kw_in(
                raw,
                p,
                state,
                ctx_flag,
                mask_bitset,
                filter_isolated_mask,
                None,
            )
        {
            part_best = Some(UnifiedCandidate {
                accept: a,
                partition: pi,
                start: token_start,
                end: token_start,
                state,
            });
        }
        for (end, byte) in work.atoms(&src[token_start..], token_start) {
            let class = usize::from(classes[usize::from(byte)]);
            state = unified_cell_fast(raw, p, cells, state, class);
            if state == DEAD {
                break;
            }
            if let Some(a) = self.unified_best_non_kw_in(
                raw,
                p,
                state,
                ctx_flag,
                mask_bitset,
                filter_isolated_mask,
                outlive,
            ) && part_best.is_none_or(|prev| a.precedence >= prev.accept.precedence)
            {
                part_best = Some(UnifiedCandidate {
                    accept: a,
                    partition: pi,
                    start: token_start,
                    end,
                    state,
                });
            }
            let walked = end - token_start;
            if walked >= LONG_WALK
                && walked.is_power_of_two()
                && !check_reachable(state, walked.saturating_mul(8), end)?
            {
                break;
            }
        }
        part_best
    }
}

fn direct_window_in<R: DfaRows>(
    rows: &R,
    classes: &[u8; 256],
    mut state: u32,
    sep_start: u32,
    src: &[u8],
    start: usize,
    work: Work<'_>,
) -> usize {
    let mut separator = sep_start;
    if state == DEAD || (separator == DEAD && rows.accept(state).is_none()) {
        return src.len();
    }
    for (end, byte) in work.atoms(&src[start..], start) {
        let class = usize::from(classes[usize::from(byte)]);
        let next = rows.cell(state, class).0;
        if next == DEAD {
            if rows.accept(state).is_some() {
                return end - 1;
            }
            break;
        }
        if separator == DEAD {
            break;
        }
        let advanced = rows.cell(separator, class).0;
        separator = if advanced == DEAD && rows.accept(separator).is_some() {
            rows.cell(sep_start, class).0
        } else {
            advanced
        };
        if separator == DEAD {
            break;
        }
        state = next;
    }
    src.len()
}

#[inline]
#[allow(clippy::cast_possible_truncation)]
fn unified_cell_fast(
    raw: &[u8],
    p: &PackedUnifiedPartition,
    cells: Option<&Cells>,
    state: u32,
    class: usize,
) -> u32 {
    if state == DEAD || state >= p.state_count {
        return DEAD;
    }
    if class < 256
        && let Some(cells) = cells
    {
        let key = ((state << 8) | class as u32) + 1;
        let slot = &cells.slots[(key.wrapping_mul(0x9E37_79B9) >> cells.shift) as usize];
        let entry = slot.load(Relaxed);
        let value = if (entry >> 32) as u32 == key {
            entry as u32
        } else {
            let (target, skip) = p.cell_in(raw, state, class);
            let value = if target == DEAD {
                0
            } else {
                (target + 1) | (u32::from(skip) << 24)
            };
            slot.store(u64::from(key) << 32 | u64::from(value), Relaxed);
            value
        };
        return (value & 0xFF_FFFF).wrapping_sub(1);
    }
    p.cell_in(raw, state, class).0
}

#[inline]
fn read_unified_accept(raw: &[u8], offset: usize) -> UnifiedAccept {
    UnifiedAccept {
        symbol: u16_at(raw, offset),
        order: u16_at(raw, offset + 2),
        precedence: i32_at(raw, offset + 4),
        mode_bitset_id: u32_at(raw, offset + 8),
        flags: raw[offset + 12],
    }
}

impl PackedDfa {
    #[inline]
    fn bitsets_intersect_in(&self, raw: &[u8], a: u32, b: u32) -> bool {
        let (words, count) = (self.unified.mode_words, self.unified.bitset_count);
        if (a as usize) >= count || (b as usize) >= count {
            return false;
        }
        let base = self.unified.mode_bitsets_base;
        if words == 1 {
            return u64_at(raw, base + (a as usize) * 8) & u64_at(raw, base + (b as usize) * 8) != 0;
        }
        let (a, b) = (a as usize * words, b as usize * words);
        (0..words).any(|w| u64_at(raw, base + (a + w) * 8) & u64_at(raw, base + (b + w) * 8) != 0)
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn unified_best_non_kw_in(
        &self,
        raw: &[u8],
        p: &PackedUnifiedPartition,
        state: u32,
        ctx_flag: u8,
        mask_bitset: u32,
        filter_isolated_mask: Option<u32>,
        outlive: Option<(crate::language::SymbolId, i32)>,
    ) -> Option<UnifiedAccept> {
        let (start, end) = p.accept_span(raw, state)?;
        let end = end.min(p.accepts_len);
        if start >= end {
            return None;
        }
        for pos in start..end {
            let a = read_unified_accept(raw, p.accepts_base + pos * 16);
            if a.is_separator() || a.is_keyword() || (a.flags & ctx_flag) == 0 {
                continue;
            }
            if !self.bitsets_intersect_in(raw, a.mode_bitset_id, mask_bitset) {
                continue;
            }
            if let Some(allow_mask) = filter_isolated_mask
                && a.external_arb()
                && !self.bitsets_intersect_in(raw, a.mode_bitset_id, allow_mask)
            {
                let allowed = (start..end).any(|j| {
                    let b = read_unified_accept(raw, p.accepts_base + j * 16);
                    b.symbol == a.symbol
                        && (b.flags & ctx_flag) != 0
                        && !b.external_arb()
                        && self.bitsets_intersect_in(raw, b.mode_bitset_id, allow_mask)
                });
                if !allowed {
                    continue;
                }
            }
            if let Some((pa_sym, pa_prec)) = outlive
                && a.symbol != pa_sym
                && a.precedence <= pa_prec
            {
                continue;
            }
            return Some(a);
        }
        None
    }

    fn external_arb_info(&self) -> &(bool, Box<[u64]>) {
        self.external_arb_symbols.get_or_init(|| {
            let raw = self.bytes.as_slice();
            let mut bits: Vec<u64> = Vec::new();
            for p in &self.unified.partitions {
                let slice = &raw[p.accepts_base..p.accepts_base + p.accepts_len * 16];
                for rec in slice.as_chunks::<16>().0 {
                    if rec[12] & UnifiedAccept::FLAG_EXTERNAL_ARB != 0 {
                        let sym = usize::from(u16_at(rec, 0));
                        let word = sym / 64;
                        if word >= bits.len() {
                            bits.resize(word + 1, 0);
                        }
                        bits[word] |= 1_u64 << (sym % 64);
                    }
                }
            }
            let has_any = !bits.is_empty();
            (has_any, bits.into_boxed_slice())
        })
    }
    #[inline]
    fn cells(&self) -> Option<&Cells> {
        self.cells
            .get_or_init(|| Cells::new(self.rows.len))
            .as_ref()
    }
    #[inline]
    fn cell_in(&self, raw: &[u8], state: u32, class: usize) -> (u32, bool) {
        // DEAD is a valid mode start and an absorbing non-row in dense tables.
        if state == DEAD {
            return (DEAD, false);
        }
        comb_cell(raw, self.rows, &self.comb, state, class)
    }
    #[inline]
    fn accept_in(&self, raw: &[u8], state: u32) -> Option<Accept> {
        let id = self.accepts.get_in(raw, state as usize) as usize;
        id.checked_sub(1).and_then(|i| self.pool.get(i)).copied()
    }
}

/// Load cost law: no pass over any array. The bytes are untrusted; every value
/// a lookup reads is bounded at the lookup (`PackedDfa::cell_in`/`accept_in`)
/// -- row ids by the comb's row count, transition codes by the state count,
/// accept ids by the pool -- so no lookup can index outside the file or a
/// decoded array, and out-of-range content reads as DEAD / no accept. Any byte
/// content therefore defines one deterministic DFA. A whole-array maximum
/// here cost large grammars ~0.25 ms per load (sampled bench) for three compares
/// per lookup instead.
pub(crate) fn decode_packed(r: Reader<'_>, bytes: Bytes) -> Result<LexTables> {
    decode_packed_inner(r, bytes, None, None)
}

pub(super) fn decode_packed_version(
    r: Reader<'_>,
    bytes: Bytes,
    version: u32,
    symbols: Option<usize>,
) -> Result<LexTables> {
    decode_packed_inner(r, bytes, Some(version), symbols)
}

fn decode_mask_ids(
    r: &mut Reader<'_>,
    mode_count: usize,
    bitset_count: usize,
    dim_err: &'static str,
    range_err: &'static str,
) -> Result<(usize, usize)> {
    let rec = r.records(4)?;
    r.check(rec.len() == 0 || rec.len() == mode_count, dim_err)?;
    for (i, item) in rec.raw().as_chunks::<4>().0.iter().enumerate() {
        if (u32_at(item, 0) as usize) >= bitset_count {
            return Err(LangFileError {
                offset: rec.base() + i * 4,
                reason: range_err,
            });
        }
    }
    Ok((rec.base(), rec.len()))
}

fn decode_v11_tail(
    r: &mut Reader<'_>,
    bytes: &Bytes,
    mode_count: usize,
    symbols: Option<usize>,
) -> Result<(PackedUnifiedTail, bool)> {
    let mode_bitsets_rec = r.records(8)?;
    let mode_words = if mode_bitsets_rec.len() == 0 {
        0
    } else {
        mode_count.div_ceil(64)
    };
    let bitset_count = if mode_bitsets_rec.len() == 0 {
        0
    } else {
        r.check(
            mode_words > 0 && mode_bitsets_rec.len() % mode_words == 0,
            "invalid unified mode bitset dimensions",
        )?;
        let count = mode_bitsets_rec.len() / mode_words;
        r.check(
            u32::try_from(count).is_ok(),
            "unified mode bitset count overflow",
        )?;
        if !mode_count.is_multiple_of(64) {
            let rem = mode_count % 64;
            let raw = mode_bitsets_rec.raw();
            for b in 0..count {
                let word_idx = (b + 1) * mode_words - 1;
                let last = u64_at(raw, word_idx * 8);
                if last >> rem != 0 {
                    return Err(LangFileError {
                        offset: mode_bitsets_rec.base() + word_idx * 8,
                        reason: "nonzero unified mode bitset tail bits",
                    });
                }
            }
        }
        count
    };
    let (direct_masks_base, direct_masks_len) = decode_mask_ids(
        r,
        mode_count,
        bitset_count,
        "unified direct mask dimensions",
        "unified direct mask bitset out of range",
    )?;
    let (recovery_masks_base, recovery_masks_len) = decode_mask_ids(
        r,
        mode_count,
        bitset_count,
        "unified recovery mask dimensions",
        "unified recovery mask bitset out of range",
    )?;
    let external_arb_rec = r.records(1)?;
    r.check(
        external_arb_rec.len() == 0 || external_arb_rec.len() == mode_count,
        "unified external arb dimensions",
    )?;
    for (i, &b) in external_arb_rec.raw().iter().enumerate() {
        if ExternalArb::from_wire(b).is_none() {
            return Err(LangFileError {
                offset: external_arb_rec.base() + i,
                reason: "invalid unified external arb policy",
            });
        }
    }
    let part_count = r.count(16)?;
    if part_count > 0 {
        r.check(
            mode_count > 0
                && direct_masks_len == mode_count
                && recovery_masks_len == mode_count
                && external_arb_rec.len() == mode_count,
            "unified partition missing mode masks",
        )?;
    }
    let mut partitions = Vec::new();
    partitions
        .try_reserve_exact(part_count)
        .map_err(|_| r.error("unified partition allocation failed"))?;
    let raw_file = bytes.as_slice();
    let mut symbols_ok = true;
    for _ in 0..part_count {
        let (part, ok) = decode_unified_partition(r, raw_file, bitset_count, symbols)?;
        symbols_ok &= ok;
        partitions.push(part);
    }
    Ok((
        PackedUnifiedTail {
            mode_words,
            mode_bitsets_base: mode_bitsets_rec.base(),
            bitset_count,
            direct_masks_base,
            direct_masks_len,
            recovery_masks_base,
            recovery_masks_len,
            external_arb_base: external_arb_rec.base(),
            external_arb_len: external_arb_rec.len(),
            partitions,
        },
        symbols_ok,
    ))
}

fn check_monotonic<const W: usize>(
    slice: &[u8],
    decode: impl Fn(&[u8; W]) -> usize,
    expected_total: usize,
) -> std::result::Result<(), &'static str> {
    let (chunks, _) = slice.as_chunks::<W>();
    if decode(&chunks[0]) != 0 {
        return Err("unified accept index must start at zero");
    }
    let mut prev = 0_usize;
    for chunk in &chunks[1..] {
        let cur = decode(chunk);
        if cur < prev {
            return Err("non-monotonic unified accept index");
        }
        prev = cur;
    }
    if prev != expected_total {
        return Err("unified accept index tail mismatch");
    }
    Ok(())
}

fn check_accept_index(
    raw: &[u8],
    offset: usize,
    len: usize,
    width: usize,
    expected_total: usize,
) -> std::result::Result<(), &'static str> {
    if len == 0 {
        return Err("unified DFA accept index dimensions");
    }
    let slice = &raw[offset..offset + len * width];
    match width {
        1 => check_monotonic::<1>(slice, |c| usize::from(c[0]), expected_total),
        2 => check_monotonic::<2>(slice, |c| usize::from(u16_at(c, 0)), expected_total),
        3 => check_monotonic::<3>(
            slice,
            |c| u32::from_le_bytes([c[0], c[1], c[2], 0]) as usize,
            expected_total,
        ),
        _ => check_monotonic::<4>(slice, |c| u32_at(c, 0) as usize, expected_total),
    }
}

fn decode_unified_partition(
    r: &mut Reader<'_>,
    raw_file: &[u8],
    bitset_count: usize,
    symbols: Option<usize>,
) -> Result<(PackedUnifiedPartition, bool)> {
    let start = r.u32()?;
    let after_separator = r.u32()?;
    let mode_bitset_id = r.u32()?;
    let state_count = r.u32()?;
    r.check(
        (mode_bitset_id as usize) < bitset_count,
        "unified partition mode bitset out of range",
    )?;
    r.check(
        state_count > 0 && (state_count as usize) < (u32::MAX / 2) as usize,
        "invalid unified DFA state count",
    )?;
    r.check(
        start == DEAD || start < state_count,
        "unified DFA start out of range",
    )?;
    r.check(
        after_separator == DEAD || after_separator < state_count,
        "unified DFA after_separator out of range",
    )?;
    let transitions_start = r.offset();
    let rows = Numbers::read(r)?;
    r.check(
        rows.len == state_count as usize,
        "unified DFA row dimensions",
    )?;
    let comb = Comb::read(r)?;
    let transitions_end = r.offset();
    let accept_index = Numbers::read(r)?;
    r.check(
        accept_index.len == state_count as usize + 1,
        "unified DFA accept index dimensions",
    )?;
    let accepts_rec = r.records(16)?;
    if let Err(reason) = check_accept_index(
        raw_file,
        accept_index.offset,
        accept_index.len,
        accept_index.width(),
        accepts_rec.len(),
    ) {
        return Err(LangFileError {
            offset: accept_index.offset,
            reason,
        });
    }
    let sym_bound = symbols.unwrap_or(usize::MAX);
    let mut symbols_ok = true;
    for (i, rec) in accepts_rec.raw().as_chunks::<16>().0.iter().enumerate() {
        symbols_ok &= usize::from(u16_at(rec, 0)) < sym_bound;
        let bitset_id = u32_at(rec, 8);
        let flags = rec[12];
        if (bitset_id as usize) >= bitset_count {
            return Err(LangFileError {
                offset: accepts_rec.base() + i * 16 + 8,
                reason: "unified accept mode bitset out of range",
            });
        }
        if flags & !UnifiedAccept::KNOWN_FLAGS != 0
            || rec[13] != 0
            || rec[14] != 0
            || rec[15] != 0
        {
            return Err(LangFileError {
                offset: accepts_rec.base() + i * 16 + 12,
                reason: "invalid unified accept flags or padding",
            });
        }
    }
    r.align()?;
    Ok((
        PackedUnifiedPartition {
            start,
            after_separator,
            mode_bitset_id,
            state_count,
            transitions_start,
            transitions_end,
            rows,
            comb,
            accept_index,
            accepts_base: accepts_rec.base(),
            accepts_len: accepts_rec.len(),
            cells: Derived::default(),
        },
        symbols_ok,
    ))
}

#[allow(clippy::too_many_lines)]
fn decode_packed_inner(
    mut r: Reader<'_>,
    bytes: Bytes,
    version: Option<u32>,
    symbols: Option<usize>,
) -> Result<LexTables> {
    let start = r.offset();
    let class_count = r.u32()? as usize;
    r.check((1..=256).contains(&class_count), "invalid DFA class count")?;
    let separator_start = r.u32()?;
    let word = r.u16()?;
    let end = r.u16()?;
    let error_mode = r.u16()?;
    let word_mode = r.u16()?.checked_sub(1);
    let mut byte_classes = [0; 256];
    byte_classes.copy_from_slice(r.take(256)?);
    r.check(
        byte_classes.iter().all(|&c| usize::from(c) < class_count),
        "DFA byte class out of range",
    )?;
    let modes = r.list(24, |r| {
        let mut m = Mode {
            start: r.u32()?,
            after_separator: r.u32()?,
            keywords: r.u32()?,
            keywords_after_separator: r.u32()?,
            word_allowed: r.bool()?,
            word_allowed_after_separator: r.bool()?,
            separators: r.bool()?,
            eof: eof(r)?,
            invalid_atoms: false,
            recheck_rejected: false,
        };
        let flags = r.u32()?;
        r.check(flags & !3 == 0, "unknown lexical mode flags")?;
        m.invalid_atoms = flags & 1 != 0;
        m.recheck_rejected = flags & 2 != 0;
        Ok(m)
    })?;
    let rows = Numbers::read(&mut r)?;
    r.check(
        rows.len > 0 && rows.len < (u32::MAX / 2) as usize,
        "invalid DFA state count",
    )?;
    let comb = Comb::read(&mut r)?;
    let accepts = Numbers::read(&mut r)?;
    let sym_bound = symbols.unwrap_or(usize::MAX);
    let mut pool_symbols_ok = true;
    let pool = r.list(12, |r| {
        let symbol = r.u16()?;
        pool_symbols_ok &= usize::from(symbol) < sym_bound;
        let a = Accept {
            symbol,
            order: r.u16()?,
            precedence: r.i32()?,
            from_string: r.bool()?,
        };
        let pad = r.u8()?;
        r.check(pad == 0, "nonzero accept padding")?;
        r.zero16()?;
        Ok(a)
    })?;
    r.check(accepts.len == rows.len, "DFA accept dimensions")?;
    let valid = |s| s == DEAD || (s as usize) < rows.len;
    r.check(valid(separator_start), "separator DFA state out of range")?;
    r.check(
        modes.len() <= MAX_IDS
            && if modes.is_empty() {
                error_mode == 0
            } else {
                usize::from(error_mode) < modes.len()
            },
        "DFA mode out of range",
    )?;
    r.check(
        word_mode.is_none_or(|mode| word != ERROR && usize::from(mode) < modes.len()),
        "word DFA mode out of range",
    )?;
    for m in &modes {
        r.check(
            [
                m.start,
                m.after_separator,
                m.keywords,
                m.keywords_after_separator,
            ]
            .into_iter()
            .all(valid),
            "DFA start state out of range",
        )?;
    }
    r.align()?;
    let base_end = r.offset();
    let read_tail = if let Some(v) = version {
        v >= 11
    } else {
        let probe = r;
        probe.finish().is_err()
    };
    let (has_v11_tail, file_end, unified, unified_symbols_ok) = if read_tail {
        let (unified, ok) = decode_v11_tail(&mut r, &bytes, modes.len(), symbols)?;
        r.align()?;
        let file_end = r.offset();
        r.finish()?;
        (true, file_end, unified, ok)
    } else {
        r.finish()?;
        (false, base_end, PackedUnifiedTail::default(), true)
    };
    let validated_symbols = if pool_symbols_ok && unified_symbols_ok {
        symbols
    } else {
        None
    };
    Ok(LexTables {
        modes,
        byte_classes,
        class_count,
        transitions: Vec::new(),
        skips: Vec::new(),
        accepts: Vec::new(),
        separator_start,
        word: (word != ERROR).then_some(word),
        word_mode,
        end,
        error_mode,
        unified: crate::lexer::UnifiedDfa::default(),
        contained_words: Derived::default(),
        packed: Some(Arc::new(PackedDfa {
            bytes,
            start,
            base_end,
            end: file_end,
            has_v11_tail,
            rows,
            comb,
            accepts,
            pool,
            cells: Derived::default(),
            external_arb_symbols: Derived::default(),
            unified,
            validated_symbols,
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::{UnifiedAccept, UnifiedDfaPartition};

    #[test]
    fn validate_checks_unpacked_unified_partition_symbols() {
        let mut tables = LexTables {
            end: crate::language::END,
            ..LexTables::default()
        };
        tables.unified.partitions.push(UnifiedDfaPartition {
            accepts: vec![UnifiedAccept {
                symbol: 2,
                precedence: 0,
                order: 0,
                mode_bitset_id: 0,
                flags: 0,
            }],
            ..UnifiedDfaPartition::default()
        });
        assert!(validate(&tables, 3).is_ok());
        assert!(validate(&tables, 2).is_err());
    }

    #[test]
    fn validate_and_identity_accept_widened_portable_bit_and_reject_unknown_bit() {
        let make = |flags: u8| {
            let mut tables = LexTables {
                end: crate::language::END,
                ..LexTables::default()
            };
            tables.unified.mode_bitsets.push(1);
            tables.unified.partitions.push(UnifiedDfaPartition {
                accepts: vec![UnifiedAccept {
                    symbol: 2,
                    precedence: 0,
                    order: 0,
                    mode_bitset_id: 0,
                    flags,
                }],
                ..UnifiedDfaPartition::default()
            });
            tables
        };
        let legacy = make(0);
        let widened = make(UnifiedAccept::FLAG_WIDENED_PORTABLE);
        let poisoned = make(1_u8 << 7);

        assert!(validate(&legacy, 3).is_ok());
        assert!(validate(&widened, 3).is_ok());
        assert!(validate(&poisoned, 3).is_err());

        let hash_of = |t: &LexTables| {
            let mut h = super::super::IdentityHasher::new();
            feed_identity(t, &mut h);
            h.finish()
        };
        assert_ne!(hash_of(&legacy), hash_of(&widened));
    }

    #[cfg(feature = "compiler")]
    #[test]
    #[allow(clippy::expect_used)]
    fn widened_portable_and_external_arb_roundtrip_via_language_bytes() {
        let grammar_json = r#"{
            "name": "abstract_langfile_widened_flag",
            "word": "id",
            "extras": [{"type": "PATTERN", "value": "[ \\t]+"}],
            "rules": {
                "doc": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "aa"},
                                {"type": "STRING", "value": "="},
                                {"type": "SYMBOL", "name": "id"}
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                {"type": "STRING", "value": "bb"},
                                {"type": "STRING", "value": ":"}
                            ]
                        }
                    ]
                },
                "id": {"type": "PATTERN", "value": "[a-z]+"}
            }
        }"#;
        let compiled = crate::compile_grammar_json(grammar_json, None).expect("compile");
        let bytes = compiled.to_bytes();
        let loaded = crate::Language::from_bytes(&bytes).expect("roundtrip");
        let reloaded = crate::Language::from_bytes(&loaded.to_bytes()).expect("reencode");
        assert_eq!(loaded.prepared_identity(), reloaded.prepared_identity());
        assert!(loaded.lexer.unified_partition_count() > 0);
        assert_eq!(
            compiled.lexer.unified_accept_total(0),
            loaded.lexer.unified_accept_total(0)
        );
        let widened_count = compiled
            .lexer
            .unified
            .partitions
            .iter()
            .flat_map(|p| &p.accepts)
            .filter(|a| a.is_widened_portable())
            .count();
        assert!(widened_count > 0);
    }
}
