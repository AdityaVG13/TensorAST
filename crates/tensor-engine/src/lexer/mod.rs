//! Allocation-free byte lexer. Unicode and regular expressions exist only in
//! the compiler; the runtime follows dense, byte-classed DFA transitions.

use crate::control::{Control, Phase, Work};
use crate::language::SymbolId;
use std::sync::Arc;

pub(crate) mod regex;

pub(crate) const DEAD: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Accept {
    pub symbol: SymbolId,
    pub precedence: i32,
    pub order: u16,
    pub from_string: bool,
}

/// Accept metadata for one candidate inside a [`UnifiedDfaPartition`].
/// Preserves full `i32` precedence, rule order, context/kind flags, and the
/// deduplicated lexical-mode bitset id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct UnifiedAccept {
    pub(crate) symbol: SymbolId,
    pub(crate) precedence: i32,
    pub(crate) order: u16,
    pub(crate) mode_bitset_id: u32,
    pub(crate) flags: u8,
}

impl UnifiedAccept {
    pub(crate) const FLAG_FROM_STRING: u8 = 1 << 0;
    pub(crate) const FLAG_START_CTX: u8 = 1 << 1;
    pub(crate) const FLAG_AFTER_SEP_CTX: u8 = 1 << 2;
    pub(crate) const FLAG_IS_KEYWORD: u8 = 1 << 3;
    pub(crate) const FLAG_IS_SEPARATOR: u8 = 1 << 4;
    pub(crate) const FLAG_EXTERNAL_ARB: u8 = 1 << 5;
    pub(crate) const FLAG_WIDENED_PORTABLE: u8 = 1 << 6;
    pub(crate) const KNOWN_FLAGS: u8 = Self::FLAG_FROM_STRING
        | Self::FLAG_START_CTX
        | Self::FLAG_AFTER_SEP_CTX
        | Self::FLAG_IS_KEYWORD
        | Self::FLAG_IS_SEPARATOR
        | Self::FLAG_EXTERNAL_ARB
        | Self::FLAG_WIDENED_PORTABLE;

    #[inline]
    pub(crate) const fn is_from_string(self) -> bool {
        self.flags & Self::FLAG_FROM_STRING != 0
    }
    #[inline]
    pub(crate) const fn is_keyword(self) -> bool {
        self.flags & Self::FLAG_IS_KEYWORD != 0
    }
    #[inline]
    pub(crate) const fn is_separator(self) -> bool {
        self.flags & Self::FLAG_IS_SEPARATOR != 0
    }
    #[inline]
    pub(crate) const fn external_arb(self) -> bool {
        self.flags & Self::FLAG_EXTERNAL_ARB != 0
    }
    #[inline]
    pub(crate) const fn is_widened_portable(self) -> bool {
        self.flags & Self::FLAG_WIDENED_PORTABLE != 0
    }
}

/// Per-mode external-scanner vs internal-token arbitration policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum ExternalArb {
    #[default]
    LongestWins = 0,
    PreferExternalRun = 1,
    PreferInternalDirect = 2,
}

impl ExternalArb {
    pub(crate) const fn from_wire(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::LongestWins),
            1 => Some(Self::PreferExternalRun),
            2 => Some(Self::PreferInternalDirect),
            _ => None,
        }
    }
}

/// One minimized partition of the unified masked token DFA.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UnifiedDfaPartition {
    pub(crate) start: u32,
    pub(crate) after_separator: u32,
    pub(crate) mode_bitset_id: u32,
    pub(crate) state_count: u32,
    pub(crate) transitions: Vec<u32>,
    pub(crate) skips: Vec<bool>,
    /// Monotonic offsets (`len == state_count + 1` when non-empty) into `accepts`.
    pub(crate) accept_index: Vec<u32>,
    pub(crate) accepts: Vec<UnifiedAccept>,
}

/// Unified masked token DFA tables and per-mode recovery masks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UnifiedDfa {
    pub(crate) partitions: Vec<UnifiedDfaPartition>,
    /// Deduplicated mode bitsets stored as `bitset_count * mode_words` words.
    pub(crate) mode_bitsets: Vec<u64>,
    pub(crate) mode_words: usize,
    /// Per-mode `mode_bitset_id` for direct tokens.
    pub(crate) direct_masks: Vec<u32>,
    /// Per-mode `mode_bitset_id` for recovery-eligible tokens.
    pub(crate) recovery_mode_masks: Vec<u32>,
    /// Per-mode external-scanner vs internal arbitration policy.
    pub(crate) external_arb: Vec<ExternalArb>,
}

/// Equal-length tie rank: lexical precedence, then a string over a pattern,
/// then the earlier `order`. Keyword extraction ranks tokens by the same law.
pub(crate) fn rank<O: Ord>(
    precedence: i32,
    from_string: bool,
    order: O,
) -> (i32, bool, std::cmp::Reverse<O>) {
    (precedence, from_string, std::cmp::Reverse(order))
}

impl Accept {
    #[cfg_attr(
        not(feature = "compiler"),
        expect(
            dead_code,
            reason = "Lexical tie ranking is resolved when compiler DFAs are built."
        )
    )]
    pub(crate) fn outranks(self, other: Self) -> bool {
        rank(self.precedence, self.from_string, self.order)
            > rank(other.precedence, other.from_string, other.order)
    }
}

/// `start` is a position in `src`, and `src` fits the byte-coordinate space.
fn in_bounds(src: &[u8], start: usize) -> bool {
    start <= src.len() && u32::try_from(src.len()).is_ok()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Eof {
    #[default]
    End = 0,
    Reject = 1,
    LiteralNul = 2,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Mode {
    pub start: u32,
    pub after_separator: u32,
    pub keywords: u32,
    pub keywords_after_separator: u32,
    pub word_allowed: bool,
    pub word_allowed_after_separator: bool,
    pub(crate) separators: bool,
    /// The observation this lexical context makes at physical end of input.
    pub(crate) eof: Eof,
    /// The compiled alphabet preserves invalid decoder atoms independently.
    pub(crate) invalid_atoms: bool,
    /// Whether this receiver may classify a rejected token through the error program.
    pub(crate) recheck_rejected: bool,
}

/// Cell reads of one byte-classed DFA. Compiled dense rows and a language
/// file's packed comb both implement it, so each token walk is written once
/// and monomorphized per backing.
pub(crate) trait DfaRows {
    /// `(target, skip)` of `state` on byte class `class`; DEAD when absent.
    fn cell(&self, state: u32, class: usize) -> (u32, bool);
    /// The token `state` accepts, if any.
    fn accept(&self, state: u32) -> Option<Accept>;
    /// `cell` plus the target's accept (None when DEAD), for backings that
    /// return both from one lookup.
    #[inline]
    fn step(&self, state: u32, class: usize) -> (u32, bool, Option<Accept>) {
        let (next, skip) = self.cell(state, class);
        let accept = if next == DEAD {
            None
        } else {
            self.accept(next)
        };
        (next, skip, accept)
    }
}

/// `(best (accept, start, end), final token start)` of one token walk.
pub(crate) type Walk = (Option<(Accept, usize, usize)>, usize);

/// Language file DFA rows behind [`LexTables::packed`]. A token walk costs one
/// dynamic call; its per-byte loop runs on the concrete rows.
pub(crate) trait PackedRows: DfaRows + std::fmt::Debug + Send + Sync {
    fn state_count(&self) -> usize;
    /// Canonical wire section, for re-encoding and identity binding.
    fn wire_slice(&self) -> &[u8];
    /// Every distinct accept the rows can return.
    fn pool(&self) -> &[Accept];
    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        classes: &[u8; 256],
        state: u32,
        src: &[u8],
        start: usize,
        empty: bool,
        separators: bool,
        work: Work<'_>,
    ) -> Walk;
    fn walk_exact(
        &self,
        classes: &[u8; 256],
        state: u32,
        bytes: &[u8],
        start: usize,
        work: Work<'_>,
    ) -> Option<Accept>;
    #[cfg_attr(not(feature = "compiler"), allow(dead_code))]
    fn has_v11_tail(&self) -> bool;
    fn base_wire_slice(&self) -> &[u8];
    fn unified_partition_count(&self) -> usize;
    fn unified_partition_meta(&self, partition: usize) -> Option<(u32, u32, u32, u32)>;
    fn unified_cell(&self, partition: usize, state: u32, class: usize) -> (u32, bool);
    fn unified_accept_len(&self, partition: usize, state: u32) -> usize;
    fn unified_accept_get(&self, partition: usize, state: u32, index: usize) -> Option<UnifiedAccept>;
    fn unified_accept_total(&self, partition: usize) -> usize;
    fn unified_accept_at(&self, partition: usize, index: usize) -> Option<UnifiedAccept>;
    fn unified_accept_index_at(&self, partition: usize, state: usize) -> Option<u32>;
    fn unified_transitions_wire_slice(&self, partition: usize) -> &[u8];
    fn unified_mode_words(&self) -> usize;
    fn unified_bitset_count(&self) -> usize;
    fn unified_bitset_word(&self, bitset_id: u32, word: usize) -> u64;
    fn unified_bitsets_intersect(&self, a: u32, b: u32) -> bool;
    fn unified_direct_masks_len(&self) -> usize;
    fn unified_direct_mask(&self, mode: usize) -> Option<u32>;
    fn unified_recovery_masks_len(&self) -> usize;
    fn unified_recovery_mask(&self, mode: usize) -> Option<u32>;
    fn unified_external_arb_len(&self) -> usize;
    fn unified_external_arb(&self, mode: usize) -> Option<ExternalArb>;
    fn unified_is_external_arb_symbol(&self, symbol: SymbolId) -> bool;
    fn validate_unified_symbols(&self, symbols: usize) -> Option<(usize, &'static str)>;
    fn validated_symbols(&self) -> Option<usize> {
        None
    }
    fn direct_window_end(
        &self,
        classes: &[u8; 256],
        start_state: u32,
        sep_start: u32,
        src: &[u8],
        start: usize,
        work: Work<'_>,
    ) -> usize;
    #[allow(clippy::too_many_arguments)]
    fn walk_unified_partition(
        &self,
        classes: &[u8; 256],
        pi: usize,
        state: u32,
        src: &[u8],
        token_start: usize,
        ctx_flag: u8,
        mask_bitset: u32,
        allow_empty_direct: bool,
        filter_isolated_mask: Option<u32>,
        outlive: Option<(SymbolId, i32)>,
        work: Work<'_>,
        check_reachable: &mut dyn FnMut(u32, usize, usize) -> Option<bool>,
    ) -> Option<UnifiedCandidate>;
}

pub(crate) struct ContainedWord {
    pattern: SymbolId,
    pattern_modes: u32,
    word_modes: u32,
}

/// Immutable lexer tables. Modes are indexed directly, not searched at runtime.
#[derive(Clone, Debug)]
pub struct LexTables {
    pub(crate) modes: Vec<Mode>,
    pub(crate) byte_classes: [u8; 256],
    pub(crate) class_count: usize,
    pub(crate) transitions: Vec<u32>,
    pub(crate) skips: Vec<bool>,
    pub(crate) accepts: Vec<Option<Accept>>,
    pub(crate) packed: Option<Arc<dyn PackedRows>>,
    pub(crate) unified: UnifiedDfa,
    pub(crate) contained_words: crate::derived::Derived<Box<[ContainedWord]>>,
    pub(crate) separator_start: u32,
    pub(crate) word: Option<SymbolId>,
    /// Standalone grammar-word mode; independent of competing token priorities.
    pub(crate) word_mode: Option<u16>,
    pub(crate) end: SymbolId,
    /// Recovery mode: nullable accepts disabled; immediates require adjacency.
    pub error_mode: u16,
}

impl Default for LexTables {
    fn default() -> Self {
        Self {
            modes: Vec::new(),
            byte_classes: [0; 256],
            class_count: 0,
            transitions: Vec::new(),
            skips: Vec::new(),
            accepts: Vec::new(),
            packed: None,
            unified: UnifiedDfa::default(),
            contained_words: crate::derived::Derived::default(),
            separator_start: DEAD,
            word: None,
            word_mode: None,
            end: crate::language::END,
            error_mode: 0,
        }
    }
}

/// Packed rows compare by their wire section: equal sections decode to the same DFA.
impl PartialEq for LexTables {
    fn eq(&self, other: &Self) -> bool {
        self.modes == other.modes
            && self.byte_classes == other.byte_classes
            && self.class_count == other.class_count
            && self.transitions == other.transitions
            && self.skips == other.skips
            && self.accepts == other.accepts
            && self.separator_start == other.separator_start
            && self.word == other.word
            && self.word_mode == other.word_mode
            && self.end == other.end
            && self.error_mode == other.error_mode
            && self.unified == other.unified
            && match (&self.packed, &other.packed) {
                (None, None) => true,
                (Some(a), Some(b)) => a.wire_slice() == b.wire_slice(),
                _ => false,
            }
    }
}

impl Eq for LexTables {}

/// The compiled dense rows of a [`LexTables`] without packed rows.
struct Dense<'a>(&'a LexTables);

impl DfaRows for Dense<'_> {
    #[inline]
    fn cell(&self, state: u32, class: usize) -> (u32, bool) {
        let cell = (state as usize)
            .checked_mul(self.0.class_count)
            .and_then(|row| row.checked_add(class));
        (
            cell.and_then(|c| self.0.transitions.get(c).copied())
                .unwrap_or(DEAD),
            cell.and_then(|c| self.0.skips.get(c).copied())
                .unwrap_or(false),
        )
    }

    #[inline]
    fn accept(&self, state: u32) -> Option<Accept> {
        self.0.accepts.get(state as usize).copied().flatten()
    }
}

impl LexTables {
    /// Equivalence class index for `byte` in the compiled byte DFA.
    #[inline]
    pub(crate) fn byte_class(&self, byte: u8) -> usize {
        usize::from(self.byte_classes[usize::from(byte)])
    }

    #[inline]
    pub(crate) fn transition(&self, state: u32, class: usize) -> (u32, bool) {
        match &self.packed {
            Some(packed) => packed.cell(state, class),
            None => Dense(self).cell(state, class),
        }
    }

    #[inline]
    pub(crate) fn accept(&self, state: u32) -> Option<Accept> {
        match &self.packed {
            Some(packed) => packed.accept(state),
            None => Dense(self).accept(state),
        }
    }

    /// STRING-derived tokens (keywords, punctuation) beat the word regex.
    pub(crate) fn string_token(&self, symbol: SymbolId) -> bool {
        self.string_token_at(symbol, 0, Work::new(None, Phase::Lex))
    }

    /// Symbols with a string-derived accept, including hidden literals.
    pub(crate) fn string_symbols(&self) -> impl Iterator<Item = SymbolId> + '_ {
        let packed = self.packed.as_deref().map_or(&[][..], PackedRows::pool);
        packed
            .iter()
            .chain(self.accepts.iter().flatten())
            .filter(|accept| accept.from_string)
            .map(|accept| accept.symbol)
    }

    /// Deduplicated ordinary DFA entry states across all lexical modes.
    pub(crate) fn unique_start_states(&self) -> Vec<u32> {
        let mut starts: Vec<u32> = self
            .modes
            .iter()
            .flat_map(|mode| [mode.start, mode.after_separator])
            .filter(|&start| start != DEAD)
            .collect();
        starts.sort_unstable();
        starts.dedup();
        starts
    }

    /// Symbols that accept a single literal byte from the given entry states.
    pub(crate) fn byte_literals<'a>(
        &'a self,
        starts: &'a [u32],
        byte: u8,
    ) -> impl Iterator<Item = SymbolId> + 'a {
        let class = self.byte_class(byte);
        starts.iter().filter_map(move |&start| {
            let (state, skipped) = self.transition(start, class);
            if state == DEAD || skipped {
                return None;
            }
            let accept = self.accept(state)?;
            accept.from_string.then_some(accept.symbol)
        })
    }

    pub(crate) fn string_token_at(&self, symbol: SymbolId, byte: usize, work: Work<'_>) -> bool {
        let string = |accept: &Accept| accept.symbol == symbol && accept.from_string;
        match &self.packed {
            Some(packed) => work.rows(packed.pool(), byte).any(string),
            None => work.rows(&self.accepts, byte).flatten().any(string),
        }
    }

    /// Number of DFA states, for either backing.
    pub(crate) fn state_count(&self) -> usize {
        self.packed
            .as_ref()
            .map_or(self.accepts.len(), |packed| packed.state_count())
    }

    pub(crate) fn has_unified_dfa(&self) -> bool {
        self.unified_partition_count() > 0
    }

    pub(crate) fn unified_partition_count(&self) -> usize {
        self.packed
            .as_ref()
            .map_or(self.unified.partitions.len(), |p| {
                p.unified_partition_count()
            })
    }

    /// Number of unified masked DFA partitions (used by compiler/lexer tests).
    #[doc(hidden)]
    #[must_use]
    pub fn unified_partitions_len(&self) -> usize {
        self.unified_partition_count()
    }

    pub(crate) fn unified_partition_meta(&self, partition: usize) -> Option<(u32, u32, u32, u32)> {
        if let Some(p) = &self.packed {
            return p.unified_partition_meta(partition);
        }
        self.unified.partitions.get(partition).map(|part| {
            (
                part.start,
                part.after_separator,
                part.mode_bitset_id,
                part.state_count,
            )
        })
    }

    fn unified_cell(&self, partition: usize, state: u32, class: usize) -> (u32, bool) {
        if let Some(p) = &self.packed {
            return p.unified_cell(partition, state, class);
        }
        let Some(part) = self.unified.partitions.get(partition) else {
            return (DEAD, false);
        };
        let Some(cell) = (state as usize)
            .checked_mul(self.class_count)
            .and_then(|row| row.checked_add(class))
        else {
            return (DEAD, false);
        };
        (
            part.transitions.get(cell).copied().unwrap_or(DEAD),
            part.skips.get(cell).copied().unwrap_or(false),
        )
    }

    fn unified_accept_len(&self, partition: usize, state: u32) -> usize {
        if let Some(p) = &self.packed {
            return p.unified_accept_len(partition, state);
        }
        let Some(part) = self.unified.partitions.get(partition) else {
            return 0;
        };
        let s = state as usize;
        let (Some(&start), Some(&end)) = (part.accept_index.get(s), part.accept_index.get(s + 1)) else {
            return 0;
        };
        (end as usize).saturating_sub(start as usize)
    }

    fn unified_accept_get(&self, partition: usize, state: u32, index: usize) -> Option<UnifiedAccept> {
        if let Some(p) = &self.packed {
            return p.unified_accept_get(partition, state, index);
        }
        let part = self.unified.partitions.get(partition)?;
        let s = state as usize;
        let start = *part.accept_index.get(s)? as usize;
        let end = *part.accept_index.get(s + 1)? as usize;
        let pos = start.checked_add(index)?;
        (pos < end).then(|| part.accepts.get(pos).copied()).flatten()
    }

    pub(crate) fn unified_accept_total(&self, partition: usize) -> usize {
        if let Some(p) = &self.packed {
            return p.unified_accept_total(partition);
        }
        self.unified
            .partitions
            .get(partition)
            .map_or(0, |part| part.accepts.len())
    }

    pub(crate) fn unified_accept_at(&self, partition: usize, index: usize) -> Option<UnifiedAccept> {
        if let Some(p) = &self.packed {
            return p.unified_accept_at(partition, index);
        }
        self.unified
            .partitions
            .get(partition)
            .and_then(|part| part.accepts.get(index).copied())
    }

    pub(crate) fn unified_accept_index_at(&self, partition: usize, state: usize) -> Option<u32> {
        if let Some(p) = &self.packed {
            return p.unified_accept_index_at(partition, state);
        }
        self.unified
            .partitions
            .get(partition)
            .and_then(|part| part.accept_index.get(state).copied())
    }

    pub(crate) fn unified_mode_words(&self) -> usize {
        self.packed
            .as_ref()
            .map_or(self.unified.mode_words, |p| p.unified_mode_words())
    }

    pub(crate) fn unified_bitset_count(&self) -> usize {
        if let Some(p) = &self.packed {
            return p.unified_bitset_count();
        }
        self.unified
            .mode_bitsets
            .len()
            .checked_div(self.unified.mode_words)
            .unwrap_or(0)
    }

    pub(crate) fn unified_bitset_word(&self, bitset_id: u32, word: usize) -> u64 {
        if let Some(p) = &self.packed {
            return p.unified_bitset_word(bitset_id, word);
        }
        if word >= self.unified.mode_words {
            return 0;
        }
        let idx = (bitset_id as usize)
            .saturating_mul(self.unified.mode_words)
            .saturating_add(word);
        self.unified.mode_bitsets.get(idx).copied().unwrap_or(0)
    }

    fn unified_bitsets_intersect(&self, a: u32, b: u32) -> bool {
        if let Some(p) = &self.packed {
            return p.unified_bitsets_intersect(a, b);
        }
        let count = self.unified_bitset_count();
        if (a as usize) >= count || (b as usize) >= count {
            return false;
        }
        let words = self.unified_mode_words();
        (0..words).any(|w| (self.unified_bitset_word(a, w) & self.unified_bitset_word(b, w)) != 0)
    }

    pub(crate) fn unified_direct_masks_len(&self) -> usize {
        self.packed
            .as_ref()
            .map_or(self.unified.direct_masks.len(), |p| {
                p.unified_direct_masks_len()
            })
    }

    pub(crate) fn unified_direct_mask(&self, mode: u16) -> Option<u32> {
        let m = usize::from(mode);
        if let Some(p) = &self.packed {
            return p.unified_direct_mask(m);
        }
        self.unified.direct_masks.get(m).copied()
    }

    pub(crate) fn unified_recovery_masks_len(&self) -> usize {
        self.packed
            .as_ref()
            .map_or(self.unified.recovery_mode_masks.len(), |p| {
                p.unified_recovery_masks_len()
            })
    }

    pub(crate) fn unified_recovery_mask(&self, mode: u16) -> Option<u32> {
        let m = usize::from(mode);
        if let Some(p) = &self.packed {
            return p.unified_recovery_mask(m);
        }
        self.unified.recovery_mode_masks.get(m).copied()
    }

    pub(crate) fn unified_external_arb_len(&self) -> usize {
        self.packed
            .as_ref()
            .map_or(self.unified.external_arb.len(), |p| {
                p.unified_external_arb_len()
            })
    }

    pub(crate) fn unified_external_arb(&self, mode: u16) -> ExternalArb {
        let m = usize::from(mode);
        if let Some(p) = &self.packed {
            return p.unified_external_arb(m).unwrap_or_default();
        }
        self.unified
            .external_arb
            .get(m)
            .copied()
            .unwrap_or_default()
    }

    pub(crate) fn word_contains_pattern(
        &self,
        mode: u16,
        pattern: SymbolId,
        pos: u32,
        work: Work<'_>,
    ) -> Result<bool, crate::control::Refusal> {
        let Some(mask) = self.unified_direct_mask(mode) else {
            return Ok(false);
        };
        let entries = self
            .contained_words
            .get_or_try_init(|| self.index_contained_words(pos, work))?;
        work.require(
            pos as usize,
            1 + entries.len().checked_ilog2().unwrap_or(0) as usize,
        )?;
        let first = entries.partition_point(|entry| entry.pattern < pattern);
        for entry in entries[first..]
            .iter()
            .take_while(|entry| entry.pattern == pattern)
        {
            work.require(pos as usize, 1 + self.unified_mode_words() * 2)?;
            if self.unified_bitsets_intersect(mask, entry.pattern_modes)
                && self.unified_bitsets_intersect(mask, entry.word_modes)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Unified states retain all accepts, including lower-ranked matches. For
    /// two widened groups present at both starts, strict containment means no
    /// pattern-only state and at least one word-only state in their partition.
    fn index_contained_words(
        &self,
        pos: u32,
        work: Work<'_>,
    ) -> Result<Box<[ContainedWord]>, crate::control::Refusal> {
        const WIDENED_PATTERN: u8 = UnifiedAccept::FLAG_WIDENED_PORTABLE
            | UnifiedAccept::FLAG_START_CTX
            | UnifiedAccept::FLAG_AFTER_SEP_CTX;
        let mut entries = Vec::new();
        'partitions: for part in 0..self.unified_partition_count() {
            work.require(pos as usize, 1)?;
            let Some((_, _, _, states)) = self.unified_partition_meta(part) else {
                continue;
            };
            let mut word_modes = None;
            let mut word_states = 0;
            let mut coverage = crate::fasthash::FastMap::default();
            let mut patterns = Vec::new();
            for state in 0..states {
                work.require(pos as usize, 1)?;
                let mut has_word = false;
                for i in 0..self.unified_accept_len(part, state) {
                    work.require(pos as usize, 1)?;
                    let Some(a) = self.unified_accept_get(part, state, i) else {
                        continue 'partitions;
                    };
                    if a.flags != WIDENED_PATTERN {
                        continue;
                    }
                    if Some(a.symbol) == self.word {
                        if word_modes
                            .replace(a.mode_bitset_id)
                            .is_some_and(|m| m != a.mode_bitset_id)
                        {
                            continue 'partitions;
                        }
                        has_word = true;
                    } else {
                        patterns.push((a.symbol, a.mode_bitset_id));
                    }
                }
                word_states += usize::from(has_word);
                for key in patterns.drain(..) {
                    let (hits, escapes) = coverage.entry(key).or_insert((0, false));
                    *hits += 1;
                    *escapes |= !has_word;
                }
            }
            let Some(word_modes) = word_modes else {
                continue;
            };
            for ((pattern, pattern_modes), (hits, escapes)) in coverage {
                work.require(pos as usize, 1)?;
                if !escapes && hits < word_states {
                    entries.push(ContainedWord {
                        pattern,
                        pattern_modes,
                        word_modes,
                    });
                }
            }
        }
        let levels = entries.len().checked_ilog2().map_or(0, |n| 1 + n as usize);
        work.require(pos as usize, levels.saturating_mul(entries.len()))?;
        work.require_checkpoint(pos as usize)?;
        entries.sort_unstable_by_key(|entry| entry.pattern);
        work.require_checkpoint(pos as usize)?;
        Ok(entries.into_boxed_slice())
    }

    #[inline]
    pub(crate) fn is_external_arb_symbol(&self, symbol: SymbolId) -> bool {
        if let Some(p) = &self.packed {
            return p.unified_is_external_arb_symbol(symbol);
        }
        self.unified.partitions.iter().any(|p| {
            p.accepts
                .iter()
                .any(|a| a.external_arb() && a.symbol == symbol)
        })
    }
}

/// Outcome of masked recovery lexing across [`UnifiedDfa`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MaskedRecoveryMatch {
    pub(crate) token: Token,
    pub(crate) from_string: bool,
    pub(crate) from_direct: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UnifiedCandidate {
    pub(crate) accept: UnifiedAccept,
    pub(crate) partition: usize,
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) state: u32,
}

impl UnifiedCandidate {
    #[inline]
    fn rank_key(self) -> (i32, usize, (i32, bool, std::cmp::Reverse<u16>)) {
        (
            self.accept.precedence,
            self.end,
            rank(
                self.accept.precedence,
                self.accept.is_from_string(),
                self.accept.order,
            ),
        )
    }
}

fn unified_state_allows_symbol(
    tables: &LexTables,
    partition: usize,
    state: u32,
    ctx_flag: u8,
    symbol: SymbolId,
    allow_mask: u32,
) -> bool {
    let len = tables.unified_accept_len(partition, state);
    for idx in 0..len {
        let Some(b) = tables.unified_accept_get(partition, state, idx) else {
            break;
        };
        if b.symbol == symbol
            && (b.flags & ctx_flag) != 0
            && !b.external_arb()
            && tables.unified_bitsets_intersect(b.mode_bitset_id, allow_mask)
        {
            return true;
        }
    }
    false
}

#[inline]
fn unified_external_arb_allowed(
    tables: &LexTables,
    partition: usize,
    state: u32,
    ctx_flag: u8,
    accept: UnifiedAccept,
    allow_mask: u32,
) -> bool {
    !accept.external_arb()
        || tables.unified_bitsets_intersect(accept.mode_bitset_id, allow_mask)
        || unified_state_allows_symbol(tables, partition, state, ctx_flag, accept.symbol, allow_mask)
}

fn unified_state_best_non_kw(
    tables: &LexTables,
    partition: usize,
    state: u32,
    ctx_flag: u8,
    mask_bitset: u32,
    filter_isolated_mask: Option<u32>,
    outlive: Option<(SymbolId, i32)>,
) -> Option<UnifiedAccept> {
    let len = tables.unified_accept_len(partition, state);
    for idx in 0..len {
        let Some(a) = tables.unified_accept_get(partition, state, idx) else {
            break;
        };
        if a.is_separator() || a.is_keyword() || (a.flags & ctx_flag) == 0 {
            continue;
        }
        if !tables.unified_bitsets_intersect(a.mode_bitset_id, mask_bitset) {
            continue;
        }
        if let Some(allow_mask) = filter_isolated_mask
            && !unified_external_arb_allowed(tables, partition, state, ctx_flag, a, allow_mask)
        {
            continue;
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

fn unified_state_best_kw(
    tables: &LexTables,
    partition: usize,
    state: u32,
    ctx_flag: u8,
    mask_bitset: u32,
    filter_isolated_mask: Option<u32>,
) -> Option<UnifiedAccept> {
    let len = tables.unified_accept_len(partition, state);
    let mut best: Option<UnifiedAccept> = None;
    for idx in 0..len {
        let Some(a) = tables.unified_accept_get(partition, state, idx) else {
            break;
        };
        if !a.is_keyword() || (a.flags & ctx_flag) == 0 {
            continue;
        }
        if !tables.unified_bitsets_intersect(a.mode_bitset_id, mask_bitset) {
            continue;
        }
        if let Some(allow_mask) = filter_isolated_mask
            && !unified_external_arb_allowed(tables, partition, state, ctx_flag, a, allow_mask)
        {
            continue;
        }
        if best.is_none_or(|prev| {
            rank(a.precedence, !a.is_from_string(), a.order)
                > rank(prev.precedence, !prev.is_from_string(), prev.order)
        }) {
            best = Some(a);
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn resolve_unified_keyword(
    tables: &LexTables,
    cand: UnifiedCandidate,
    ctx_flag: u8,
    mask_bitset: u32,
    allow_word: bool,
    filter_isolated_mask: Option<u32>,
    src: &[u8],
    work: Work<'_>,
) -> Result<UnifiedAccept, Option<Token>> {
    if Some(cand.accept.symbol) != tables.word {
        return Ok(cand.accept);
    }
    if let Some(kw) = unified_state_best_kw(
        tables,
        cand.partition,
        cand.state,
        ctx_flag,
        mask_bitset,
        filter_isolated_mask,
    ) {
        return Ok(kw);
    }
    // In partitioned DFAs, check any other partition intersecting `mask_bitset`
    // for an exact keyword match on `src[cand.start..cand.end]`.
    if tables.unified_partition_count() > 1 {
        let slice = &src[cand.start..cand.end];
        let mut best_kw: Option<UnifiedAccept> = None;
        for pi in 0..tables.unified_partition_count() {
            if pi == cand.partition {
                continue;
            }
            let Some((p_start, p_after, p_bitset, _)) = tables.unified_partition_meta(pi) else {
                continue;
            };
            if !tables.unified_bitsets_intersect(p_bitset, mask_bitset) {
                continue;
            }
            let mut st = if ctx_flag == UnifiedAccept::FLAG_START_CTX {
                p_start
            } else {
                p_after
            };
            if st == DEAD {
                continue;
            }
            for (_, byte) in work.atoms(slice, cand.start) {
                st = tables.unified_cell(pi, st, tables.byte_class(byte)).0;
                if st == DEAD {
                    break;
                }
            }
            if st != DEAD
                && !work.denied()
                && let Some(kw) = unified_state_best_kw(
                    tables,
                    pi,
                    st,
                    ctx_flag,
                    mask_bitset,
                    filter_isolated_mask,
                )
                && best_kw.is_none_or(|prev| {
                    rank(kw.precedence, !kw.is_from_string(), kw.order)
                        > rank(prev.precedence, !prev.is_from_string(), prev.order)
                })
            {
                best_kw = Some(kw);
            }
        }
        if let Some(kw) = best_kw {
            return Ok(kw);
        }
    }
    if allow_word {
        Ok(cand.accept)
    } else if cand.end > cand.start && !work.denied() && work.finish(cand.end) {
        Err(Some(Token {
            symbol: cand.accept.symbol,
            start: u32::try_from(cand.start).unwrap_or(u32::MAX),
            end: u32::try_from(cand.end).unwrap_or(u32::MAX),
        }))
    } else {
        Err(None)
    }
}

/// Walk length from which a masked walk checks, at each power of two, that an
/// admitted accept is still reachable. Shorter walks skip the search.
pub(crate) const LONG_WALK: usize = 256;

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn accept_reachable(
    tables: &LexTables,
    pi: usize,
    state: u32,
    ctx_flag: u8,
    mask: u32,
    budget: usize,
    byte: usize,
    work: Work<'_>,
) -> Option<bool> {
    ReachMemo::default().walk_accept_reachable(tables, pi, state, ctx_flag, mask, budget, byte, work)
}
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn walk_unified_mask_outliving(
    tables: &LexTables,
    src: &[u8],
    token_start: usize,
    ctx_flag: u8,
    mask_bitset: u32,
    allow_empty_direct: bool,
    filter_isolated_mask: Option<u32>,
    outlive: Option<(SymbolId, i32)>,
    work: Work<'_>,
    reach: &mut ReachMemo<'_>,
) -> Option<UnifiedCandidate> {
    let mut best: Option<UnifiedCandidate> = None;

    let part_count = tables.unified_partition_count();
    for pi in 0..part_count {
        let Some((p_start, p_after, p_bitset, _)) = tables.unified_partition_meta(pi) else {
            continue;
        };
        if !tables.unified_bitsets_intersect(p_bitset, mask_bitset) {
            continue;
        }
        let mut state = if ctx_flag == UnifiedAccept::FLAG_START_CTX {
            p_start
        } else {
            p_after
        };
        if state == DEAD {
            continue;
        }
        let part_best = if let Some(packed) = &tables.packed {
            let mut check = |st: u32, budget: usize, end: usize| {
                reach.walk_accept_reachable(tables, pi, st, ctx_flag, mask_bitset, budget, end, work)
            };
            packed.walk_unified_partition(
                &tables.byte_classes,
                pi,
                state,
                src,
                token_start,
                ctx_flag,
                mask_bitset,
                allow_empty_direct,
                filter_isolated_mask,
                outlive,
                work,
                &mut check,
            )
        } else {
            let mut part_best: Option<UnifiedCandidate> = None;
            if allow_empty_direct
                && let Some(a) = unified_state_best_non_kw(
                    tables,
                    pi,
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
                let class = tables.byte_class(byte);
                state = tables.unified_cell(pi, state, class).0;
                if state == DEAD {
                    break;
                }
                if let Some(a) = unified_state_best_non_kw(
                    tables,
                    pi,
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
                let budget = walked.saturating_mul(8);
                if walked >= LONG_WALK
                    && walked.is_power_of_two()
                    && !reach.walk_accept_reachable(
                        tables,
                        pi,
                        state,
                        ctx_flag,
                        mask_bitset,
                        budget,
                        end,
                        work,
                    )?
                {
                    break;
                }
            }
            part_best
        };
        if work.denied() {
            return None;
        }
        if let Some(c) = part_best
            && best.is_none_or(|prev| c.rank_key() > prev.rank_key())
        {
            best = Some(c);
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn walk_unified_mask(
    tables: &LexTables,
    src: &[u8],
    token_start: usize,
    ctx_flag: u8,
    mask_bitset: u32,
    allow_empty_direct: bool,
    filter_isolated_mask: Option<u32>,
    work: Work<'_>,
    reach: &mut ReachMemo<'_>,
) -> Option<UnifiedCandidate> {
    walk_unified_mask_outliving(
        tables,
        src,
        token_start,
        ctx_flag,
        mask_bitset,
        allow_empty_direct,
        filter_isolated_mask,
        None,
        work,
        reach,
    )
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct PrefixCursor {
    partition: usize,
    state: u32,
    ctx_flag: u8,
}

struct SmallCursors {
    len: usize,
    inline: [PrefixCursor; 8],
    heap: Vec<PrefixCursor>,
}

impl SmallCursors {
    #[inline]
    fn new() -> Self {
        Self {
            len: 0,
            inline: [PrefixCursor::default(); 8],
            heap: Vec::new(),
        }
    }
    #[inline]
    fn as_slice(&self) -> &[PrefixCursor] {
        if self.heap.is_empty() {
            &self.inline[..self.len]
        } else {
            &self.heap
        }
    }
    #[inline]
    fn as_mut_slice(&mut self) -> &mut [PrefixCursor] {
        if self.heap.is_empty() {
            &mut self.inline[..self.len]
        } else {
            &mut self.heap
        }
    }
    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }
    #[inline]
    fn clear(&mut self) {
        self.len = 0;
        self.heap.clear();
    }
    #[inline]
    fn truncate(&mut self, len: usize) {
        self.len = len;
        if !self.heap.is_empty() {
            self.heap.truncate(len);
        }
    }
    #[inline]
    fn push_unique(&mut self, item: PrefixCursor) {
        if self.as_slice().contains(&item) {
            return;
        }
        if self.heap.is_empty() && self.len < 8 {
            self.inline[self.len] = item;
            self.len += 1;
            return;
        }
        if self.heap.is_empty() {
            self.heap.extend_from_slice(&self.inline[..self.len]);
        }
        self.heap.push(item);
        self.len = self.heap.len();
    }
    #[inline]
    fn copy_from(&mut self, other: &Self) {
        if other.heap.is_empty() {
            self.inline[..other.len].copy_from_slice(&other.inline[..other.len]);
            self.len = other.len;
            self.heap.clear();
        } else {
            self.heap.clear();
            self.heap.extend_from_slice(&other.heap);
            self.len = other.len;
        }
    }
}

type ReachUnions = std::collections::HashMap<(usize, u32, u8), Box<[u64]>>;

/// Whether a unified state can still reach an admitted accept. Answers depend
/// only on the tables, so one memo may serve every lex of a parse.
#[derive(Default)]
pub(crate) struct ReachMemo<'a> {
    cache: Option<crate::fasthash::FastMap<(usize, u32, u8, u32), bool>>,
    /// Separate memo for `walk_accept_reachable`, which traverses `skip`
    /// edges that `reaches_accept` ignores.
    walk_cache: Option<crate::fasthash::FastMap<(usize, u32, u8, u32), bool>>,
    /// Union of the qualifying accepts' mode bitsets over every state reachable
    /// from a fully searched start state, keyed by (partition, state, context
    /// flag); a mask meets it exactly when the search would find an accept.
    /// Only the compile-time verifier keeps it (`Some`): it asks a few start
    /// states under many masks, and each mask would otherwise walk the whole
    /// reachable partition again.
    unions: Option<ReachUnions>,
    meter: Option<&'a dyn Fn(usize, usize) -> bool>,
    stopped: bool,
    /// Reusable BFS scratch buffers for `walk_accept_reachable` and `reaches_accept`.
    seen: Vec<u64>,
    visited: Vec<u32>,
}

/// The exact reach answer for a fully searched start state, if one is kept.
fn union_answer(
    unions: Option<&ReachUnions>,
    tables: &LexTables,
    key: (usize, u32, u8),
    mask: u32,
) -> Option<bool> {
    let union = unions?.get(&key)?;
    Some(
        (mask as usize) < tables.unified_bitset_count()
            && union
                .iter()
                .enumerate()
                .any(|(w, &word)| word & tables.unified_bitset_word(mask, w) != 0),
    )
}

impl ReachMemo<'_> {
    const MAX_ENTRIES: usize = 1 << 16;

    fn entries(&mut self) -> &mut crate::fasthash::FastMap<(usize, u32, u8, u32), bool> {
        let map = self.cache.get_or_insert_with(Default::default);
        if map.len() >= Self::MAX_ENTRIES {
            map.clear();
        }
        map
    }

    fn walk_entries(&mut self) -> &mut crate::fasthash::FastMap<(usize, u32, u8, u32), bool> {
        let map = self.walk_cache.get_or_insert_with(Default::default);
        if map.len() >= Self::MAX_ENTRIES {
            map.clear();
        }
        map
    }

    /// Whether `state` may still reach a non-separator, non-keyword accept for
    /// `ctx_flag` whose modes meet `mask`: a superset of the accepts a masked walk
    /// keeps. Breadth-first over every live transition, charged per visited state;
    /// a search that would spend more than `budget` units answers true without
    /// caching so a check costs at most a fixed multiple of the walk it may end.
    #[allow(clippy::too_many_arguments)]
    fn walk_accept_reachable(
        &mut self,
        tables: &LexTables,
        pi: usize,
        state: u32,
        ctx_flag: u8,
        mask: u32,
        budget: usize,
        byte: usize,
        work: Work<'_>,
    ) -> Option<bool> {
        if let Some(&cached) = self
            .walk_cache
            .as_ref()
            .and_then(|map| map.get(&(pi, state, ctx_flag, mask)))
        {
            work.ticks(byte, 1)?;
            return Some(cached);
        }
        let states = tables.unified_partition_meta(pi).map_or(0, |meta| meta.3);
        let row = 1 + tables.class_count;
        let words = (states as usize).div_ceil(64);
        if state >= states || budget < row + words {
            return Some(true);
        }
        work.ticks(byte, words)?;
        let mut remaining = budget - words;
        self.seen.clear();
        self.seen.resize(words, 0);
        self.seen[state as usize / 64] |= 1 << (state % 64);
        self.visited.clear();
        self.visited.push(state);
        let mut index = 0;
        let per_accept = 1 + tables.unified_mode_words();
        while let Some(&cur) = self.visited.get(index) {
            index += 1;
            let accepts = tables.unified_accept_len(pi, cur);
            let Some(cost) = accepts.checked_mul(per_accept).and_then(|n| row.checked_add(n))
            else {
                return Some(true);
            };
            if cost > remaining {
                return Some(true);
            }
            remaining -= cost;
            work.ticks(byte, cost)?;
            if unified_state_best_non_kw(tables, pi, cur, ctx_flag, mask, None, None).is_some() {
                work.ticks(byte, 1)?;
                self.walk_entries().insert((pi, state, ctx_flag, mask), true);
                return Some(true);
            }
            for class in 0..tables.class_count {
                let next = tables.unified_cell(pi, cur, class).0;
                if next == DEAD {
                    continue;
                }
                if next >= states {
                    return Some(true);
                }
                let (slot, flag) = (next as usize / 64, 1 << (next % 64));
                if self.seen[slot] & flag == 0 {
                    self.seen[slot] |= flag;
                    self.visited.push(next);
                }
            }
        }
        let existing = self.walk_cache.as_ref().map_or(0, |map| {
            if map.len() >= Self::MAX_ENTRIES {
                0
            } else {
                map.len()
            }
        });
        let to_store = self.visited.len().min(Self::MAX_ENTRIES - existing);
        work.ticks(byte, to_store)?;
        let map = self.walk_cache.get_or_insert_with(Default::default);
        if map.len() >= Self::MAX_ENTRIES {
            map.clear();
        }
        for &v in self.visited.iter().take(to_store) {
            map.insert((pi, v, ctx_flag, mask), false);
        }
        Some(false)
    }

    #[allow(clippy::too_many_lines)]
    fn reaches_accept(
        &mut self,
        tables: &LexTables,
        pi: usize,
        st: u32,
        ctx_flag: u8,
        mask: u32,
        (work, at): (Work<'_>, usize),
    ) -> bool {
        let accept_cost = |state| {
            tables.unified_accept_len(pi, state)
                .saturating_mul(1 + tables.unified_mode_words())
        };
        let mut pay = |units, bytes| {
            self.stopped |= work.ticks(at, units).is_none()
                || self.meter.is_some_and(|charge| !charge(units, bytes));
            !self.stopped
        };
        let initial = accept_cost(st).saturating_add(1);
        if !pay(initial, 0) {
            return false;
        }
        if unified_state_best_non_kw(tables, pi, st, ctx_flag, mask, None, None).is_some() {
            return true;
        }
        if let Some(map) = &self.cache
            && let Some(&cached) = map.get(&(pi, st, ctx_flag, mask))
        {
            return cached;
        }
        if let Some(answer) = union_answer(self.unions.as_ref(), tables, (pi, st, ctx_flag), mask) {
            return answer;
        }
        let Some((_, _, _, p_states)) = tables.unified_partition_meta(pi) else {
            return false;
        };
        let n_states = (p_states as usize).max(1);
        let classes = tables.class_count;
        if !pay(n_states, n_states.saturating_add(16 * size_of::<u32>())) {
            return false;
        }
        let words = n_states.div_ceil(64);
        self.seen.clear();
        self.seen.resize(words, 0);
        self.visited.clear();
        let mut union = self
            .unions
            .is_some()
            .then(|| vec![0_u64; tables.unified_mode_words()]);
        if (st as usize) < n_states {
            self.seen[st as usize / 64] |= 1_u64 << (st % 64);
            self.visited.push(st);
            if let Some(union) = &mut union {
                add_reach_modes(tables, pi, st, ctx_flag, union);
            }
        }
        let mut index = 0;
        while let Some(&cur) = self.visited.get(index) {
            if !pay(classes + 1, 0) {
                return false;
            }
            index += 1;
            for c in 0..classes {
                let (nxt, skip) = tables.unified_cell(pi, cur, c);
                let ni = nxt as usize;
                if skip || ni >= n_states {
                    continue;
                }
                let (slot, flag) = (ni / 64, 1_u64 << (ni % 64));
                if self.seen[slot] & flag != 0 {
                    continue;
                }
                self.seen[slot] |= flag;
                if !pay(
                    accept_cost(nxt),
                    usize::from(self.visited.len() >= 16) * size_of::<u32>(),
                ) {
                    return false;
                }
                if unified_state_best_non_kw(tables, pi, nxt, ctx_flag, mask, None, None).is_some()
                {
                    if !pay(1, 64) {
                        return false;
                    }
                    // The accepting state itself bypasses the cache on every lookup.
                    self.entries().insert((pi, st, ctx_flag, mask), true);
                    return true;
                }
                if let Some(union) = &mut union {
                    add_reach_modes(tables, pi, nxt, ctx_flag, union);
                }
                self.visited.push(nxt);
            }
        }
        let stored = self.visited.len().min(Self::MAX_ENTRIES);
        if !pay(stored, stored.saturating_mul(64)) {
            return false;
        }
        if let Some(union) = &union
            && !pay(
                union.len().saturating_add(1),
                union.len().saturating_mul(8).saturating_add(64),
            )
        {
            return false;
        }
        let map = self.cache.get_or_insert_with(Default::default);
        if map.len() >= Self::MAX_ENTRIES {
            map.clear();
        }
        // One failed search can visit a whole partition. Cache the queried
        // state first and stop at the cap, not at the next cache miss.
        let room = Self::MAX_ENTRIES - map.len();
        for &v in self.visited.iter().take(room) {
            map.insert((pi, v, ctx_flag, mask), false);
        }
        if let (Some(union), Some(unions)) = (union, &mut self.unions) {
            unions.insert((pi, st, ctx_flag), union.into_boxed_slice());
        }
        false
    }
}

/// Adds the mode bitsets of `state`'s accepts that the reach search counts
/// (not a separator, not a keyword, allowed in `ctx_flag`) to `union`.
fn add_reach_modes(tables: &LexTables, pi: usize, state: u32, ctx_flag: u8, union: &mut [u64]) {
    let count = tables.unified_bitset_count();
    for idx in 0..tables.unified_accept_len(pi, state) {
        let Some(a) = tables.unified_accept_get(pi, state, idx) else {
            break;
        };
        if a.is_separator()
            || a.is_keyword()
            || (a.flags & ctx_flag) == 0
            || (a.mode_bitset_id as usize) >= count
        {
            continue;
        }
        for (w, word) in union.iter_mut().enumerate() {
            *word |= tables.unified_bitset_word(a.mode_bitset_id, w);
        }
    }
}

fn seed_cursors(tables: &LexTables, mask: u32, start_only: bool, out: &mut SmallCursors) {
    let part_count = tables.unified_partition_count();
    for pi in 0..part_count {
        let Some((p_start, p_after, p_bitset, _)) = tables.unified_partition_meta(pi) else {
            continue;
        };
        if !tables.unified_bitsets_intersect(p_bitset, mask) {
            continue;
        }
        if start_only {
            if p_start != DEAD {
                out.push_unique(PrefixCursor {
                    partition: pi,
                    state: p_start,
                    ctx_flag: UnifiedAccept::FLAG_START_CTX,
                });
            }
        } else if p_after != DEAD {
            out.push_unique(PrefixCursor {
                partition: pi,
                state: p_after,
                ctx_flag: UnifiedAccept::FLAG_AFTER_SEP_CTX,
            });
        }
    }
}

fn advance_cursors(tables: &LexTables, cursors: &mut SmallCursors, class: usize) {
    let mut write = 0usize;
    let slice = cursors.as_mut_slice();
    for read in 0..slice.len() {
        let mut c = slice[read];
        let (nxt, skip) = tables.unified_cell(c.partition, c.state, class);
        if nxt != DEAD && !skip {
            c.state = nxt;
            if !slice[..write].contains(&c) {
                slice[write] = c;
                write += 1;
            }
        }
    }
    cursors.truncate(write);
}

fn eval_cursors(
    tables: &LexTables,
    cursors: &[PrefixCursor],
    mask: u32,
    next_class: Option<usize>,
    reach: &mut ReachMemo<'_>,
    meter: (Work<'_>, usize),
) -> (bool, Option<(SymbolId, i32)>) {
    let mut consumes = false;
    let mut best_accept: Option<(UnifiedAccept, bool)> = None;
    for &c in cursors {
        if reach.stopped {
            break;
        }
        if let Some(a) =
            unified_state_best_non_kw(tables, c.partition, c.state, c.ctx_flag, mask, None, None)
        {
            consumes = true;
            let is_immediate = c.ctx_flag == UnifiedAccept::FLAG_START_CTX
                && (a.flags & UnifiedAccept::FLAG_AFTER_SEP_CTX) == 0;
            let continues = !is_immediate
                && next_class.is_some_and(|nc| {
                    let (nxt, skip) = tables.unified_cell(c.partition, c.state, nc);
                    nxt != DEAD
                        && !skip
                        && reach.reaches_accept(tables, c.partition, nxt, c.ctx_flag, mask, meter)
                });
            if best_accept.is_none_or(|(prev, _)| {
                rank(a.precedence, a.is_from_string(), a.order)
                    > rank(prev.precedence, prev.is_from_string(), prev.order)
            }) {
                best_accept = Some((a, continues));
            }
        } else if !consumes
            && reach.reaches_accept(tables, c.partition, c.state, c.ctx_flag, mask, meter)
        {
            consumes = true;
        }
    }
    let outlive = best_accept.and_then(|(a, continues)| (!continues).then_some((a.symbol, a.precedence)));
    (consumes, outlive)
}

#[inline]
fn after_ctx_has_start_edge(
    tables: &LexTables,
    mask_bitset: u32,
    byte: u8,
) -> bool {
    let class = tables.byte_class(byte);
    let part_count = tables.unified_partition_count();
    for pi in 0..part_count {
        let Some((_, p_after, p_bitset, _)) = tables.unified_partition_meta(pi) else {
            continue;
        };
        if p_after == DEAD || !tables.unified_bitsets_intersect(p_bitset, mask_bitset) {
            continue;
        }
        if tables.unified_cell(pi, p_after, class).0 != DEAD {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
enum SeparatorSearch {
    Direct { allow_empty: bool, skip: bool },
    Recovery { isolated: Option<u32> },
}

/// Walk `tables.separator_start` across consecutive separator segments in O(L) time
/// and query `FLAG_AFTER_SEP_CTX` at accepting separator boundaries where an `after`
/// transition can begin (matching `dfa.rs::separated_start` + `run::<true>`).
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn walk_after_separators(
    reach: &mut ReachMemo<'_>,
    tables: &LexTables,
    src: &[u8],
    original: usize,
    mask_bitset: u32,
    search: SeparatorSearch,
    work: Work<'_>,
) -> (Option<UnifiedCandidate>, usize) {
    if tables.separator_start == DEAD || !in_bounds(src, original) {
        return (None, original);
    }
    let mut best: Option<UnifiedCandidate> = None;
    let (allow_empty_direct, allow_skip_advance, filter_isolated_mask) = match search {
        SeparatorSearch::Direct { allow_empty, skip } => (allow_empty, skip, None),
        SeparatorSearch::Recovery { isolated } => (false, true, isolated),
    };
    let mut seg_start = original;
    let mut sep_end = original;
    let mut cursors = SmallCursors::new();
    seed_cursors(tables, mask_bitset, true, &mut cursors);
    let mut snap_sep_end = sep_end;
    let mut snap_cursors = SmallCursors::new();

    while seg_start < src.len() {
        let mut sep_state = tables.separator_start;
        let mut last_accept_end = None;
        let mut last_step_end = seg_start;
        let mut reached_eof_live = false;
        for (end, byte) in work.atoms(&src[seg_start..], seg_start) {
            sep_state = step(tables, sep_state, byte);
            if sep_state == DEAD || work.denied() {
                break;
            }
            last_step_end = end;
            let class = tables.byte_class(byte);
            if !cursors.is_empty() {
                advance_cursors(tables, &mut cursors, class);
            }
            if end == src.len() {
                reached_eof_live = true;
            }
            if tables.accept(sep_state).is_some() {
                let token_start = sep_end;
                let (prefix_consumes, outlive) = match search {
                    SeparatorSearch::Direct { .. } => (
                        cursors.as_slice().iter().any(|c| {
                            reach.stopped || reach.reaches_accept(
                                tables,
                                c.partition,
                                c.state,
                                c.ctx_flag,
                                mask_bitset,
                                (work, end),
                            )
                        }),
                        None,
                    ),
                    SeparatorSearch::Recovery { .. } => {
                        let next = src.get(end).map(|&b| tables.byte_class(b));
                        eval_cursors(
                            tables,
                            cursors.as_slice(),
                            mask_bitset,
                            next,
                            reach,
                            (work, end),
                        )
                    }
                };
                if reach.stopped {
                    return (None, original);
                }
                if !allow_skip_advance && !prefix_consumes {
                    break;
                }
                last_accept_end = Some(end);
                if !prefix_consumes {
                    sep_end = end;
                    cursors.clear();
                    seed_cursors(tables, mask_bitset, true, &mut cursors);
                }
                seed_cursors(tables, mask_bitset, false, &mut cursors);
                snap_sep_end = sep_end;
                snap_cursors.copy_from(&cursors);
                if end < src.len() && after_ctx_has_start_edge(tables, mask_bitset, src[end]) {
                    let mut cand = walk_unified_mask_outliving(
                        tables,
                        src,
                        end,
                        UnifiedAccept::FLAG_AFTER_SEP_CTX,
                        mask_bitset,
                        allow_empty_direct,
                        filter_isolated_mask,
                        outlive,
                        work,
                        reach,
                    );
                    if work.denied() {
                        return (None, original);
                    }
                    // Per `dfa.rs::outlives` + `consuming`: if an ordinary token
                    // already consumed `token_start..end`, an outliving restart
                    // inherits `start = token_start`.
                    if let Some(ref mut c) = cand
                        && prefix_consumes
                    {
                        c.start = token_start;
                    }
                    update_best_ranked(&mut best, cand);
                }
            }
        }
        if work.denied() {
            return (None, original);
        }
        if allow_skip_advance
            && reached_eof_live
            && !(eval_cursors(
                tables,
                cursors.as_slice(),
                mask_bitset,
                None,
                reach,
                (work, src.len()),
            )
            .0
                || reach.stopped)
        {
            sep_end = src.len();
            break;
        }
        if reach.stopped {
            return (None, original);
        }
        match last_accept_end {
            Some(end) if end > seg_start => {
                if last_step_end != end {
                    sep_end = snap_sep_end;
                    cursors.copy_from(&snap_cursors);
                }
                seg_start = end;
            }
            _ => break,
        }
    }

    if allow_skip_advance && sep_end > original && best.is_none() && allow_empty_direct {
        let cand = walk_unified_mask(
            tables,
            src,
            sep_end,
            UnifiedAccept::FLAG_AFTER_SEP_CTX,
            mask_bitset,
            true,
            filter_isolated_mask,
            work,
            reach,
        );
        if work.denied() {
            return (None, original);
        }
        update_best_empty_precedence(&mut best, cand);
    }
    (best, sep_end)
}

#[inline]
fn update_best_ranked(best: &mut Option<UnifiedCandidate>, cand: Option<UnifiedCandidate>) {
    if let Some(c) = cand
        && best.is_none_or(|prev| {
            c.accept.precedence > prev.accept.precedence
                || (c.accept.precedence == prev.accept.precedence
                    && (c.end > prev.end
                        || (c.end == prev.end && c.rank_key() > prev.rank_key())))
        })
    {
        *best = Some(c);
    }
}

#[inline]
fn update_best_empty_precedence(
    best: &mut Option<UnifiedCandidate>,
    cand: Option<UnifiedCandidate>,
) {
    if let Some(c) = cand
        && best.is_none_or(|prev| c.accept.precedence >= prev.accept.precedence)
    {
        *best = Some(c);
    }
}

#[inline]
fn choose_unified_candidate(
    start_cand: Option<UnifiedCandidate>,
    after_cand: Option<UnifiedCandidate>,
    sep_end: usize,
    word_allowed: bool,
    word_allowed_after_sep: bool,
) -> Option<(UnifiedCandidate, u8, bool)> {
    match (start_cand, after_cand) {
        (Some(s), Some(a)) => {
            if start_beats_after(s, a, sep_end) {
                Some((s, UnifiedAccept::FLAG_START_CTX, word_allowed))
            } else {
                Some((a, UnifiedAccept::FLAG_AFTER_SEP_CTX, word_allowed_after_sep))
            }
        }
        (Some(s), None) => Some((s, UnifiedAccept::FLAG_START_CTX, word_allowed)),
        (None, Some(a)) => Some((a, UnifiedAccept::FLAG_AFTER_SEP_CTX, word_allowed_after_sep)),
        (None, None) => None,
    }
}

#[inline]
fn start_beats_after(start: UnifiedCandidate, after: UnifiedCandidate, sep_end: usize) -> bool {
    if after.start == start.start
        && (after.rank_key() > start.rank_key()
            || (after.accept.symbol == start.accept.symbol && after.end > start.end))
    {
        return false;
    }
    if start.end > sep_end && start.accept.precedence >= after.accept.precedence {
        true
    } else if start.accept.precedence >= 0 && start.end >= start.start {
        start.end > start.start || after.accept.precedence <= start.accept.precedence
    } else {
        !(after.accept.precedence > start.accept.precedence
            || after.accept.symbol == start.accept.symbol
            || (start.end == start.start && after.end > sep_end))
    }
}

#[cfg(feature = "compiler")]
pub(crate) fn direct_probes<'a>(
    tables: &'a LexTables,
    meter: &'a dyn Fn(usize, usize) -> bool,
) -> impl FnMut(u16, &[u8], &mut Option<Token>) -> Option<(Token, bool)> + 'a {
    let mut reach = ReachMemo {
        unions: Some(std::collections::HashMap::new()),
        meter: Some(meter),
        ..ReachMemo::default()
    };
    move |mode_id, src, boundary| {
        next_token_unified_direct_detail(tables, mode_id, src, 0, None, Some(boundary), &mut reach)
            .map(|(token, from_string, _)| (token, from_string))
    }
}

#[cfg(all(test, feature = "compiler"))]
pub(crate) fn next_token_unified_direct(
    tables: &LexTables,
    mode_id: u16,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
    word_boundary: Option<&mut Option<Token>>,
) -> Option<(Token, bool)> {
    next_token_unified_direct_detail(
        tables,
        mode_id,
        src,
        pos,
        control,
        word_boundary,
        &mut ReachMemo::default(),
    )
    .map(|(token, from_string, _)| (token, from_string))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn unified_direct_is_widened_portable(
    tables: &LexTables,
    mode_id: u16,
    src: &[u8],
    pos: u32,
    expected: Token,
    control: Option<&dyn Control>,
    reach: &mut ReachMemo,
) -> bool {
    next_token_unified_direct_detail(tables, mode_id, src, pos, control, None, reach)
        .is_some_and(|(token, _, widened)| widened && token == expected)
}

fn direct_window<'s>(
    tables: &LexTables,
    mode: &Mode,
    src: &'s [u8],
    start: usize,
    work: Work<'_>,
) -> &'s [u8] {
    if let Some(packed) = &tables.packed {
        let end = packed.direct_window_end(
            &tables.byte_classes,
            mode.start,
            tables.separator_start,
            src,
            start,
            work,
        );
        return &src[..end];
    }
    let mut state = mode.start;
    let mut separator = tables.separator_start;
    if state == DEAD || (separator == DEAD && tables.accept(state).is_none()) {
        return src;
    }
    for (end, byte) in work.atoms(&src[start..], start) {
        let next = step(tables, state, byte);
        if next == DEAD {
            if tables.accept(state).is_some() {
                return &src[..end - 1];
            }
            break;
        }
        if separator == DEAD {
            break;
        }
        let advanced = step(tables, separator, byte);
        separator = if advanced == DEAD && tables.accept(separator).is_some() {
            step(tables, tables.separator_start, byte)
        } else {
            advanced
        };
        if separator == DEAD {
            break;
        }
        state = next;
    }
    src
}

#[allow(clippy::too_many_lines)]
fn next_token_unified_direct_detail(
    tables: &LexTables,
    mode_id: u16,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
    word_boundary: Option<&mut Option<Token>>,
    reach: &mut ReachMemo<'_>,
) -> Option<(Token, bool, bool)> {
    let work = Work::new(control, Phase::Lex);
    if !work.finish(pos as usize) {
        return None;
    }
    let mode = tables.modes.get(usize::from(mode_id))?;
    let direct_mask = tables.unified_direct_mask(mode_id)?;
    let original = usize::try_from(pos).ok()?;
    if !in_bounds(src, original) {
        return None;
    }
    let allow_empty_direct = mode_id != tables.error_mode;
    let window = direct_window(tables, mode, src, original, work);
    let start_cand = walk_unified_mask_outliving(
        tables,
        window,
        original,
        UnifiedAccept::FLAG_START_CTX,
        direct_mask,
        allow_empty_direct,
        None,
        None,
        work,
        reach,
    );
    if work.denied() {
        return None;
    }
    let nullable_blocks_skip =
        start_cand.is_some_and(|c| c.end == original && c.accept.precedence >= 0);
    let allow_after_sep = tables.word_mode != Some(mode_id) && tables.separator_start != DEAD;
    let (after_cand, sep_end) = if allow_after_sep && !nullable_blocks_skip {
        let (a, sep_end) = walk_after_separators(
            reach,
            tables,
            window,
            original,
            direct_mask,
            SeparatorSearch::Direct {
                allow_empty: allow_empty_direct,
                skip: mode.separators,
            },
            work,
        );
        if reach.stopped || work.denied() {
            return None;
        }
        (a, sep_end)
    } else {
        (None, original)
    };

    let chosen = choose_unified_candidate(
        start_cand,
        after_cand,
        sep_end,
        mode.word_allowed,
        mode.word_allowed_after_separator,
    );

    let final_start = if mode.separators { sep_end } else { original };
    let Some((cand, ctx_flag, allow_word)) = chosen else {
        if final_start != src.len() || !work.finish(final_start) {
            return None;
        }
        let symbol = eof_symbol(tables, mode, mode.eof, final_start != original)?;
        let pos_at = u32::try_from(final_start).unwrap_or(u32::MAX);
        return Some((
            Token {
                symbol,
                start: pos_at,
                end: pos_at,
            },
            false,
            false,
        ));
    };

    let accept = match resolve_unified_keyword(
        tables,
        cand,
        ctx_flag,
        direct_mask,
        allow_word,
        None,
        src,
        work,
    ) {
        Ok(a) => a,
        Err(wb) => {
            if let (Some(out), Some(tok)) = (word_boundary, wb) {
                *out = Some(tok);
            }
            return None;
        }
    };
    if work.denied() || !work.finish(cand.end) {
        return None;
    }
    let (token, from_string) = unified_match(cand, accept);
    Some((token, from_string, accept.is_widened_portable()))
}

#[inline]
fn unified_match(cand: UnifiedCandidate, accept: UnifiedAccept) -> (Token, bool) {
    let from_string = if accept.is_keyword() {
        !accept.is_from_string()
    } else {
        accept.is_from_string()
    };
    (
        Token {
            symbol: accept.symbol,
            start: u32::try_from(cand.start).unwrap_or(u32::MAX),
            end: u32::try_from(cand.end).unwrap_or(u32::MAX),
        },
        from_string,
    )
}

#[inline]
fn eof_symbol(tables: &LexTables, mode: &Mode, eof: Eof, after_sep: bool) -> Option<SymbolId> {
    match eof {
        Eof::End => Some(tables.end),
        Eof::Reject => None,
        Eof::LiteralNul => {
            let start = if after_sep {
                mode.after_separator
            } else {
                mode.start
            };
            let target = step(tables, start, 0);
            if target == DEAD {
                return None;
            }
            Some(tables.accept(target).filter(|a| a.from_string)?.symbol)
        }
    }
}

#[inline]
fn unified_eof_token(
    tables: &LexTables,
    mode: &Mode,
    err_mode: &Mode,
    original: usize,
    sep_end: usize,
) -> Option<Token> {
    let eof_kind = match mode.eof {
        Eof::LiteralNul => Eof::LiteralNul,
        Eof::End => Eof::End,
        Eof::Reject => err_mode.eof,
    };
    let symbol = eof_symbol(tables, mode, eof_kind, sep_end != original)?;
    let pos_at = u32::try_from(sep_end).unwrap_or(u32::MAX);
    Some(Token {
        symbol,
        start: pos_at,
        end: pos_at,
    })
}

/// Masked recovery lexing over [`UnifiedDfa`] using `error_mode` (`rec_mask`)
/// filtered against cross-mode isolated delimiters (`FLAG_EXTERNAL_ARB`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn next_token_unified_recovery(
    tables: &LexTables,
    mode_id: u16,
    src: &[u8],
    pos: u32,
    direct_valid: impl Fn(SymbolId) -> bool,
    allow_empty: bool,
    control: Option<&dyn Control>,
    reach: &mut ReachMemo<'_>,
) -> Option<MaskedRecoveryMatch> {
    next_token_unified_recovery_detailed(
        tables,
        mode_id,
        src,
        pos,
        direct_valid,
        allow_empty,
        control,
        reach,
    )
    .map(|(m, _)| m)
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) fn next_token_unified_recovery_detailed(
    tables: &LexTables,
    mode_id: u16,
    src: &[u8],
    pos: u32,
    direct_valid: impl Fn(SymbolId) -> bool,
    allow_empty: bool,
    control: Option<&dyn Control>,
    reach: &mut ReachMemo<'_>,
) -> Option<(MaskedRecoveryMatch, bool)> {
    if !tables.has_unified_dfa() {
        return None;
    }
    let work = Work::new(control, Phase::Lex);
    if !work.finish(pos as usize) {
        return None;
    }
    let mode = tables.modes.get(usize::from(mode_id))?;
    let original = usize::try_from(pos).ok()?;
    if !in_bounds(src, original) {
        return None;
    }
    let is_error_mode = mode_id == tables.error_mode;
    let err_mode = tables.modes.get(usize::from(tables.error_mode)).unwrap_or(mode);
    let has_fast_err = err_mode.start != DEAD || err_mode.after_separator != DEAD;
    let has_fast_mode = is_error_mode || mode.start != DEAD || mode.after_separator != DEAD;

    if has_fast_err && has_fast_mode {
        if let Some((e_tok, e_from_str)) =
            next_token_with_word_boundary(tables, tables.error_mode, src, pos, control, None)
        {
            if !is_error_mode && tables.is_external_arb_symbol(e_tok.symbol) {
                // O(1) admissibility fast path: only trust `e_tok` without `UnifiedDfa`
                // when `direct_valid(e_tok.symbol)` confirms it is strictly expected in
                // this state (widened modes can otherwise carry isolated delimiters).
                if direct_valid(e_tok.symbol) {
                    return Some((
                        MaskedRecoveryMatch {
                            token: e_tok,
                            from_string: e_from_str,
                            from_direct: false,
                        },
                        true,
                    ));
                }
            } else if e_tok.start as usize == src.len() {
                if !is_error_mode && mode.eof == Eof::LiteralNul {
                    if let Some(tok) =
                        unified_eof_token(tables, mode, err_mode, original, e_tok.start as usize)
                    {
                        return Some((
                            MaskedRecoveryMatch {
                                token: tok,
                                from_string: false,
                                from_direct: true,
                            },
                            true,
                        ));
                    }
                    return None;
                }
                return Some((
                    MaskedRecoveryMatch {
                        token: e_tok,
                        from_string: e_from_str,
                        from_direct: is_error_mode,
                    },
                    !is_error_mode,
                ));
            } else if e_tok.end > e_tok.start || allow_empty {
                return Some((
                    MaskedRecoveryMatch {
                        token: e_tok,
                        from_string: e_from_str,
                        from_direct: is_error_mode,
                    },
                    false,
                ));
            }
        } else {
            if work.denied() {
                return None;
            }
            if !is_error_mode && mode.eof != Eof::Reject && err_mode.eof == Eof::Reject {
                let sep_end = if err_mode.separators {
                    separator_end_with_control(tables, src, pos, control) as usize
                } else {
                    original
                };
                if sep_end == src.len()
                    && work.finish(sep_end)
                    && let Some(tok) = unified_eof_token(tables, mode, err_mode, original, sep_end)
                {
                    return Some((
                        MaskedRecoveryMatch {
                            token: tok,
                            from_string: false,
                            from_direct: true,
                        },
                        true,
                    ));
                }
            }
            return None;
        }
    }

    let direct_mask = tables.unified_direct_mask(mode_id)?;
    let rec_mask = tables.unified_recovery_mask(mode_id)?;
    let filter_mask = (!is_error_mode).then_some(direct_mask);

    let r_start = walk_unified_mask(
        tables,
        src,
        original,
        UnifiedAccept::FLAG_START_CTX,
        rec_mask,
        allow_empty && !is_error_mode,
        filter_mask,
        work,
        reach,
    );
    if work.denied() {
        return None;
    }

    let (r_after, r_sep_end) = if err_mode.separators && tables.separator_start != DEAD {
        walk_after_separators(
            reach,
            tables,
            src,
            original,
            rec_mask,
            SeparatorSearch::Recovery {
                isolated: filter_mask,
            },
            work,
        )
    } else {
        (None, original)
    };
    if reach.stopped || work.denied() {
        return None;
    }

    let rec_choice = choose_unified_candidate(
        r_start,
        if err_mode.separators { r_after } else { None },
        r_sep_end,
        err_mode.word_allowed,
        err_mode.word_allowed_after_separator,
    );

    if let Some((cand, ctx_flag, allow_word)) = rec_choice
        && let Ok(accept) = resolve_unified_keyword(
            tables,
            cand,
            ctx_flag,
            rec_mask,
            allow_word,
            filter_mask,
            src,
            work,
        )
        && !work.denied()
        && work.finish(cand.end)
    {
        let (token, from_string) = unified_match(cand, accept);
        return Some((
            MaskedRecoveryMatch {
                token,
                from_string,
                from_direct: is_error_mode,
            },
            !is_error_mode,
        ));
    }

    let eof_sep_end = if err_mode.separators {
        r_sep_end
    } else {
        original
    };
    if eof_sep_end == src.len()
        && work.finish(eof_sep_end)
        && let Some(tok) = unified_eof_token(tables, mode, err_mode, original, eof_sep_end)
    {
        return Some((
            MaskedRecoveryMatch {
                token: tok,
                from_string: false,
                from_direct: true,
            },
            !is_error_mode || mode.eof == Eof::LiteralNul,
        ));
    }
    None
}

/// Skip only grammar-declared pure-token extras, without choosing a token.
/// Invalid positions or input larger than the byte-coordinate space are unchanged.
#[must_use]
pub fn separator_end(tables: &LexTables, src: &[u8], pos: u32) -> u32 {
    separator_end_with_control(tables, src, pos, None)
}

/// Skip separators under the caller's shared invocation permission.
/// Denial returns the original `pos`, never a partially skipped prefix; inspect
/// [`Control::failure`] before treating that position as an ordinary result.
#[must_use]
pub fn separator_end_with_control(
    tables: &LexTables,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
) -> u32 {
    let work = Work::new(control, Phase::Lex);
    if !work.finish(pos as usize) {
        return pos;
    }
    let mut start = pos as usize;
    if !in_bounds(src, start) {
        return pos;
    }
    while let (Some((_, _, end)), _) =
        run::<false>(tables, tables.separator_start, src, start, false, work)
    {
        if work.denied() {
            return pos;
        }
        start = end;
    }
    if work.denied() || !work.finish(start) {
        pos
    } else {
        u32::try_from(start).unwrap_or(u32::MAX)
    }
}

/// A lexed token: separators before `start` were skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Token {
    /// Public symbol id.
    pub symbol: SymbolId,
    /// Inclusive start byte.
    pub start: u32,
    /// Exclusive end byte.
    pub end: u32,
}

#[inline]
fn step(tables: &LexTables, state: u32, byte: u8) -> u32 {
    tables.transition(state, tables.byte_class(byte)).0
}

#[inline]
fn run<const SEPARATORS: bool>(
    tables: &LexTables,
    state: u32,
    src: &[u8],
    start: usize,
    empty: bool,
    work: Work<'_>,
) -> Walk {
    let classes = &tables.byte_classes;
    match &tables.packed {
        Some(packed) => packed.walk(classes, state, src, start, empty, SEPARATORS, work),
        None => walk::<_, SEPARATORS>(&Dense(tables), classes, state, src, start, empty, work),
    }
}

/// The longest-token walk shared by both backings.
#[inline]
pub(crate) fn walk<R: DfaRows, const SEPARATORS: bool>(
    rows: &R,
    classes: &[u8; 256],
    mut state: u32,
    src: &[u8],
    start: usize,
    empty: bool,
    work: Work<'_>,
) -> Walk {
    if state == DEAD {
        return (None, start);
    }
    let mut token_start = start;
    let mut best = if empty {
        rows.accept(state).map(|accept| (accept, start, start))
    } else {
        None
    };
    for (end, byte) in work.atoms(&src[start..], start) {
        let (next, skip, accepted) = rows.step(state, usize::from(classes[usize::from(byte)]));
        state = next;
        if state == DEAD {
            break;
        }
        if SEPARATORS && skip {
            token_start = end;
        }
        if let Some(accept) = accepted {
            // State acceptance resolves specificity/order; across positions,
            // precedence outranks length. Keep the start of the winning path.
            if (empty || end > token_start)
                && best.is_none_or(|(previous, _, _): (Accept, usize, usize)| {
                    accept.precedence >= previous.precedence
                })
            {
                best = Some((accept, token_start, end));
            }
        }
    }
    if work.denied() {
        (None, start)
    } else {
        (best, token_start)
    }
}

fn exact(
    tables: &LexTables,
    state: u32,
    bytes: &[u8],
    start: usize,
    work: Work<'_>,
) -> Option<Accept> {
    let classes = &tables.byte_classes;
    match &tables.packed {
        Some(packed) => packed.walk_exact(classes, state, bytes, start, work),
        None => walk_exact(&Dense(tables), classes, state, bytes, start, work),
    }
}

/// Find a longer spelling of an observed literal at exactly its start.
pub(crate) fn literal_extension(
    tables: &LexTables,
    src: &[u8],
    from: u32,
    prefix: Token,
    control: Option<&dyn Control>,
) -> Option<Token> {
    let from = from as usize;
    let start = prefix.start as usize;
    let end = prefix.end as usize;
    if from > start || start >= end || end >= src.len() {
        return None;
    }
    let work = Work::new(control, Phase::Lex);
    let error = tables.modes.get(usize::from(tables.error_mode))?;
    let (found, _) = if error.separators {
        run::<true>(tables, error.start, src, from, false, work)
    } else {
        run::<false>(tables, error.start, src, from, false, work)
    };
    let (long, first, last) = found?;
    (long.from_string
        && Some(long.symbol) != tables.word
        && first == start
        && last > end
        && work.finish(last))
    .then_some(Token {
        symbol: long.symbol,
        start: prefix.start,
        end: u32::try_from(last).unwrap_or(u32::MAX),
    })
}

/// The accept reached by consuming exactly `bytes`, over either backing.
pub(crate) fn walk_exact<R: DfaRows>(
    rows: &R,
    classes: &[u8; 256],
    mut state: u32,
    bytes: &[u8],
    start: usize,
    work: Work<'_>,
) -> Option<Accept> {
    if state == DEAD {
        return None;
    }
    let mut consumed = 0;
    for (end, byte) in work.atoms(bytes, start) {
        consumed = end - start;
        state = rows.cell(state, usize::from(classes[usize::from(byte)])).0;
        if state == DEAD {
            return None;
        }
    }
    if work.denied() || consumed != bytes.len() {
        None
    } else {
        rows.accept(state)
    }
}

/// Run the shared byte DFA for a query regex, accepting only permitted ends.
/// Query predicates share their caller's permission and retain source-relative
/// offsets. A refused DFA never reports a match from an earlier accepting state.
pub(crate) fn pattern_matches_with_control(
    tables: &LexTables,
    mut state: u32,
    source: &[u8],
    from: usize,
    accept: impl Fn(usize) -> bool,
    control: Option<&dyn Control>,
) -> bool {
    let work = Work::new(control, Phase::Query);
    if !work.finish(from) {
        return false;
    }
    if state == DEAD || from > source.len() {
        return false;
    }
    if tables.accept(state).is_some() && accept(from) {
        return work.finish(from);
    }
    for (offset, byte) in source[from..].iter().enumerate() {
        if !work.allowed(from + offset) {
            return false;
        }
        let byte = *byte;
        state = step(tables, state, byte);
        if state == DEAD {
            break;
        }
        if tables.accept(state).is_some() && accept(from + offset + 1) {
            return work.finish(from + offset + 1);
        }
    }
    false
}

/// Whether `symbol` is the keyword the word extracts from `src[start..end]`
/// (the error mode admits every keyword).
pub(crate) fn extracted_keyword(
    tables: &LexTables,
    src: &[u8],
    symbol: SymbolId,
    start: usize,
    end: usize,
    control: Option<&dyn Control>,
) -> bool {
    keyword_for_word(tables, src, start, end, control) == Some(symbol)
}

/// Identify a complete observed word in the error mode's keyword set.
pub(crate) fn keyword_for_word(
    tables: &LexTables,
    src: &[u8],
    start: usize,
    end: usize,
    control: Option<&dyn Control>,
) -> Option<SymbolId> {
    let mode = tables.modes.get(usize::from(tables.error_mode))?;
    if start >= end {
        return None;
    }
    exact(
        tables,
        mode.keywords,
        src.get(start..end)?,
        start,
        Work::new(control, Phase::Lex),
    )
    .map(|accept| accept.symbol)
}

/// An observed spelling also exists without adjacency to its lexical context.
/// Recovery's union can omit or shadow a contextual token. An exact match in
/// an ordinary mode's after-separator entry proves the same non-immediate use.
pub(crate) fn ordinary_token_with_control(
    tables: &LexTables,
    src: &[u8],
    token: Token,
    control: Option<&dyn Control>,
) -> bool {
    let work = Work::new(control, Phase::Lex);
    let (start, end) = (token.start as usize, token.end as usize);
    let Some(error) = tables.modes.get(usize::from(tables.error_mode)) else {
        return false;
    };
    if start >= end || end > src.len() || !work.finish(start) {
        return false;
    }
    for mode in std::iter::once(error).chain(&tables.modes) {
        if work.tick(start).is_none() {
            return false;
        }
        let Some(mut accept) = exact(tables, mode.after_separator, &src[start..end], start, work)
        else {
            continue;
        };
        if Some(accept.symbol) == tables.word {
            if let Some(keyword) = exact(
                tables,
                mode.keywords_after_separator,
                &src[start..end],
                start,
                work,
            ) {
                accept = keyword;
            } else if !mode.word_allowed_after_separator {
                continue;
            }
        }
        if accept.symbol == token.symbol {
            return !work.denied() && work.finish(end);
        }
    }
    false
}

/// Longest word-token prefix at `pos` in error mode. Remainder patterns that
/// share those bytes are ignored, so a named rest-of-line token cannot steal
/// the word (or the unknown run that follows a non-word).
#[must_use]
pub fn word_at(tables: &LexTables, src: &[u8], pos: u32) -> Option<Token> {
    word_at_with_control(tables, src, pos, None)
}

/// [`word_at`] under the caller's invocation permission.
#[must_use]
pub fn word_at_with_control(
    tables: &LexTables,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Token> {
    let word_sym = tables.word?;
    let work = Work::new(control, Phase::Lex);
    if !work.finish(pos as usize) {
        return None;
    }
    let mode = tables
        .modes
        .get(usize::from(tables.word_mode.unwrap_or(tables.error_mode)))?;
    let start = usize::try_from(pos).ok()?;
    if !in_bounds(src, start) {
        return None;
    }
    let mut state = mode.start;
    if state == DEAD {
        return None;
    }
    let mut end = None;
    for (at, byte) in work.atoms(&src[start..], start) {
        state = step(tables, state, byte);
        if state == DEAD {
            break;
        }
        match tables.accept(state) {
            Some(accept) if accept.symbol == word_sym => end = Some(at),
            Some(_) if end.is_none() => return None,
            Some(_) => break,
            None => {}
        }
    }
    if work.denied() {
        return None;
    }
    let end = end?;
    if end <= start || !work.finish(end) {
        return None;
    }
    Some(Token {
        symbol: word_sym,
        start: pos,
        end: u32::try_from(end).unwrap_or(u32::MAX),
    })
}

/// Where the error-mode DFA dies when it walks from `pos` without accepting:
/// the bytes it consumed belong to the unknown run, which resumes there. For
/// example, a leading-whitespace keyword prefix followed by mismatched bytes
/// consumes the short prefix, skips the unrecognized run, and retries on the
/// trailing byte so recovery emits one ERROR leaf rather than an empty slice.
/// Denial or no progress returns `pos`.
#[must_use]
pub fn error_dead_end_with_control(
    tables: &LexTables,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
) -> u32 {
    let work = Work::new(control, Phase::Lex);
    let Some(mode) = tables.modes.get(usize::from(tables.error_mode)) else {
        return pos;
    };
    let start = pos as usize;
    if start == src.len() || !in_bounds(src, start) || mode.start == DEAD {
        return pos;
    }
    let (mut state, mut end) = (mode.start, start);
    for (at, byte) in work.atoms(&src[start..], start) {
        state = step(tables, state, byte);
        if state == DEAD {
            break;
        }
        if tables.accept(state).is_some() {
            return pos;
        }
        end = at;
    }
    if work.denied() {
        return pos;
    }
    while end < src.len() && crate::is_utf8_continuation(src[end]) {
        end += 1;
    }
    u32::try_from(end).unwrap_or(u32::MAX)
}

/// Lex the next token in `mode` at `pos`, including valid nullable tokens at
/// EOF; otherwise EOF returns the end token. `None`: no valid token matches.
#[must_use]
pub fn next_token(tables: &LexTables, mode: u16, src: &[u8], pos: u32) -> Option<Token> {
    next_token_with_control(tables, mode, src, pos, None)
}

/// Lex without renewing or hiding the caller's invocation permission.
/// `None` is either a mismatch or refusal. Inspect [`Control::failure`] before
/// trying another lexical mode; nullable and EOF tokens require permission too.
#[must_use]
pub fn next_token_with_control(
    tables: &LexTables,
    mode: u16,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Token> {
    next_token_with_word_boundary(tables, mode, src, pos, control, None).map(|(token, _)| token)
}

/// Return the token and whether its accept came from a string. Report a word
/// recognized solely as a keyword boundary to the receiver that owns recovery.
pub(crate) fn next_token_with_word_boundary(
    tables: &LexTables,
    mode: u16,
    src: &[u8],
    pos: u32,
    control: Option<&dyn Control>,
    word_boundary: Option<&mut Option<Token>>,
) -> Option<(Token, bool)> {
    let work = Work::new(control, Phase::Lex);
    if !work.finish(pos as usize) {
        return None;
    }
    let mode = tables.modes.get(usize::from(mode))?;
    let original = usize::try_from(pos).ok()?;
    if !in_bounds(src, original) {
        return None;
    }
    let (best, final_start) = if mode.separators {
        run::<true>(tables, mode.start, src, original, true, work)
    } else {
        run::<false>(tables, mode.start, src, original, true, work)
    };
    if work.denied() {
        return None;
    }
    let Some((mut accept, start, end)) = best else {
        if final_start != src.len() || !work.finish(final_start) {
            return None;
        }
        let symbol = eof_symbol(tables, mode, mode.eof, final_start != original)?;
        let pos_at = u32::try_from(final_start).unwrap_or(u32::MAX);
        return Some((
            Token {
                symbol,
                start: pos_at,
                end: pos_at,
            },
            false,
        ));
    };
    let (keywords, allow_word) = if start == original {
        (mode.keywords, mode.word_allowed)
    } else {
        (
            mode.keywords_after_separator,
            mode.word_allowed_after_separator,
        )
    };
    if Some(accept.symbol) == tables.word {
        // Even a mode containing only a keyword must scan the *whole* word:
        // `ifx` must not become `if` followed by `x`. Invalid keywords never
        // steal an identifier from a mode where only the identifier is valid.
        // The error mode admits every keyword; a caller retrying a failed
        // state's lexing keeps the word where that state cannot use the keyword.
        if let Some(keyword) = exact(tables, keywords, &src[start..end], start, work) {
            accept = keyword;
        } else if !allow_word {
            if let Some(boundary) = word_boundary
                && end > start
                && !work.denied()
                && work.finish(end)
            {
                *boundary = Some(Token {
                    symbol: accept.symbol,
                    start: u32::try_from(start).unwrap_or(u32::MAX),
                    end: u32::try_from(end).unwrap_or(u32::MAX),
                });
            }
            return None;
        }
    }
    if work.denied() || !work.finish(end) {
        return None;
    }
    Some((
        Token {
            symbol: accept.symbol,
            start: u32::try_from(start).unwrap_or(u32::MAX),
            end: u32::try_from(end).unwrap_or(u32::MAX),
        },
        accept.from_string,
    ))
}

#[cfg(test)]
#[path = "../../tests/lexer/accept_budget.rs"]
mod accept_budget;
#[cfg(all(test, feature = "compiler"))]
#[path = "../../tests/lexer/reach_memo.rs"]
mod reach_memo_tests;
