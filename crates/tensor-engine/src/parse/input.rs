//! Token buffering with immutable scanner snapshots. Main parsing replays one
//! queue; resolver streams share a cache but never overwrite each other's modes.
use super::deferred::{self, DecisionCache, ProbeCursor, ProbeToken};
use super::frames::{self, StackOps, Stepped};
use crate::control::{Control, Phase, RefusalKind, Work};
use crate::language::{ERROR, Language, SymbolId};
use crate::lexer::{self, Token};
use crate::scan::{self, ScanState};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::Range;
use std::cell::{Cell, RefCell};

pub(super) mod coordinates;
mod decisions;
mod receiver;
mod symbolic;
use coordinates::ProjectedControl;
use receiver::{Buffered, DirectLexMemo};

#[derive(Clone)]
struct Segment {
    start: u32,
    end: u32,
    joined: u32,
    point: crate::tree::Point,
}

/// Concatenation only changes the lexer's byte view. Public tokens, the driver
/// and the tree always carry original source coordinates. Two mappings are
/// needed: a token's start jumps over an excluded gap; its end stays to the left.
#[derive(Clone)]
struct Included {
    bytes: Vec<u8>,
    segments: Vec<Segment>,
    start: u32,
    end: u32,
}

impl Included {
    #[allow(clippy::cast_possible_truncation)]
    fn new(source: &[u8], ranges: &[Range], control: Option<&dyn Control>) -> Option<Self> {
        let source_end = u32::try_from(source.len()).unwrap_or(u32::MAX);
        let mut bytes = Vec::new();
        let mut segments = Vec::new();
        for range in ranges {
            if !permit(control, Phase::Ranges, range.start_byte, 1) {
                return None;
            }
            let end = range.end_byte.min(source_end).max(range.start_byte);
            let joined = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
            if let Some(part) = source.get(range.start_byte as usize..end as usize) {
                for (index, chunk) in part.chunks(256).enumerate() {
                    let byte = range.start_byte.saturating_add((index * 256) as u32);
                    if !permit(control, Phase::Ranges, byte, chunk.len()) {
                        return None;
                    }
                    bytes.extend_from_slice(chunk);
                }
            }
            segments.push(Segment {
                start: range.start_byte,
                end,
                joined,
                point: range.start_point,
            });
        }
        Some(Self {
            bytes,
            start: segments.first().map_or(0, |s| s.start),
            end: segments.last().map_or(0, |s| s.end),
            segments,
        })
    }
    fn local(&self, byte: u32) -> u32 {
        if let Some(s) = self
            .segments
            .get(self.segments.partition_point(|s| byte >= s.end))
        {
            return s.joined.saturating_add(byte.saturating_sub(s.start));
        }
        u32::try_from(self.bytes.len()).unwrap_or(u32::MAX)
    }
    fn original(&self, byte: u32, end: bool) -> u32 {
        if byte as usize >= self.bytes.len() {
            return self.end;
        }
        let boundary = |s: &Segment| s.joined.saturating_add(s.end.saturating_sub(s.start));
        let mut index = self
            .segments
            .partition_point(|s| byte > boundary(s) || (!end && byte == boundary(s)));
        // At zero, leading empty windows have no left-hand token extent. Else
        // the first equal boundary is the nonempty segment ending the token.
        if self.segments.get(index).is_some_and(|s| s.start == s.end) {
            index = self.segments.partition_point(|s| byte >= boundary(s));
        }
        if let Some(s) = self.segments.get(index) {
            return s.start.saturating_add(byte.saturating_sub(s.joined));
        }
        self.end
    }
}

pub(super) fn permit(control: Option<&dyn Control>, phase: Phase, byte: u32, work: usize) -> bool {
    control.is_none_or(|control| control.charge(phase, byte, work))
}

// Initial hash-slot counts. Both tables memoize pure lexer and scanner results
// keyed by position, modes and scanner snapshot, so a full table doubles and
// rehashes: capacity is never a reason to refuse an input. Load stays <= 1/2.
const TOKEN_SLOTS: usize = 16384;
const SNAPSHOT_SLOTS: usize = 8192;

/// Open-addressing slot table of `len` (a power of two) holding ids `0..keys`.
fn rehash(
    slots: &mut Vec<u32>,
    len: usize,
    keys: impl Iterator<Item = usize>,
    control: Option<&dyn Control>,
    phase: Phase,
    pos: u32,
) -> Option<()> {
    if !permit(control, phase, pos, len) {
        return None;
    }
    slots.clear();
    slots.resize(len, u32::MAX);
    let mask = len - 1;
    for (id, hash) in keys.enumerate() {
        let mut slot = hash & mask;
        while slots[slot] != u32::MAX {
            slot = (slot + 1) & mask;
        }
        slots[slot] = u32::try_from(id).ok()?;
    }
    Some(())
}

/// Slot count keeping `entries` at load <= 1/2, never below `floor`.
fn slot_len(entries: usize, floor: usize) -> usize {
    entries
        .saturating_add(1)
        .saturating_mul(2)
        .next_power_of_two()
        .max(floor)
}

#[derive(Clone, Copy)]
struct CachedToken {
    entry: Buffered,
    cache_state: Option<StateId>,
}

#[derive(Default)]
struct TokenCache {
    entries: Vec<CachedToken>,
    slots: Vec<u32>,
    farthest: u32,
}
impl TokenCache {
    #[allow(clippy::cast_possible_truncation)]
    fn hash(
        from: ProbeCursor,
        modes: (u16, u16),
        error: bool,
        cache_state: Option<StateId>,
    ) -> usize {
        let mut key = u64::from(from.pos) | (u64::from(modes.0) << 32) | (u64::from(modes.1) << 48);
        key ^= if error { 0xd6e8_feb8_6659_fd93 } else { 0 };
        if let Some(state) = cache_state {
            key ^= (u64::from(state) ^ 0xa076_1d64_78bd_642f).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        key ^= (from.snapshot as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        key ^= key >> 30;
        key = key.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        (key ^ (key >> 27)) as usize
    }
    fn get(
        &self,
        from: ProbeCursor,
        modes: (u16, u16),
        error: bool,
        cache_state: Option<StateId>,
        control: Option<&dyn Control>,
    ) -> Option<Buffered> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut slot = Self::hash(from, modes, error, cache_state) & mask;
        for _ in 0..self.slots.len() {
            if !permit(control, Phase::Lex, from.pos, 1) {
                return None;
            }
            let id = self.slots[slot];
            if id == u32::MAX {
                return None;
            }
            let cached = self.entries[id as usize];
            let entry = cached.entry;
            if entry.from == from
                && entry.modes == modes
                && entry.error == error
                && cached.cache_state == cache_state
            {
                return Some(entry);
            }
            slot = (slot + 1) & mask;
        }
        None
    }
    #[allow(clippy::cast_possible_truncation)]
    fn insert(
        &mut self,
        entry: Buffered,
        cache_state: Option<StateId>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        if self.entries.len() >= u32::MAX as usize - 1 {
            if let Some(control) = control {
                control.refuse(RefusalKind::Resource, Phase::Lex, entry.from.pos);
            }
            return None;
        }
        let wanted = slot_len(self.entries.len(), TOKEN_SLOTS);
        if self.slots.len() < wanted {
            let keys = self
                .entries
                .iter()
                .map(|e| Self::hash(e.entry.from, e.entry.modes, e.entry.error, e.cache_state));
            rehash(
                &mut self.slots,
                wanted,
                keys,
                control,
                Phase::Lex,
                entry.from.pos,
            )?;
        }
        let mask = self.slots.len() - 1;
        let mut slot = Self::hash(entry.from, entry.modes, entry.error, cache_state) & mask;
        while self.slots[slot] != u32::MAX {
            if !permit(control, Phase::Lex, entry.from.pos, 1) {
                return None;
            }
            slot = (slot + 1) & mask;
        }
        let id = u32::try_from(self.entries.len()).ok()?;
        self.slots[slot] = id;
        self.farthest = self.farthest.max(entry.after.pos);
        self.entries.push(CachedToken { entry, cache_state });
        Some(())
    }
    // Reset only the slots this generation wrote. Dropping the table instead
    // made every probe burst re-fill all TOKEN_SLOTS slots (64 KB): 11% of
    // decision time on kotlin perf_40k. An emptied table is indistinguishable
    // from a fresh one to `get`/`insert`, so lookups are unchanged.
    #[allow(clippy::cast_possible_truncation)]
    fn clear(&mut self) {
        if !self.slots.is_empty() && self.entries.len() * 16 <= self.slots.len() {
            let mask = self.slots.len() - 1;
            for (id, cached) in self.entries.iter().enumerate() {
                let mut slot = Self::hash(
                    cached.entry.from,
                    cached.entry.modes,
                    cached.entry.error,
                    cached.cache_state,
                ) & mask;
                // Every entry sits on its own probe run; a missing one means
                // the table is inconsistent, so fall back to a full reset.
                let mut found = false;
                for _ in 0..self.slots.len() {
                    if self.slots[slot] == id as u32 {
                        self.slots[slot] = u32::MAX;
                        found = true;
                        break;
                    }
                    slot = (slot + 1) & mask;
                }
                if !found {
                    self.slots.clear();
                    break;
                }
            }
        } else {
            self.slots.clear();
        }
        self.entries.clear();
        self.farthest = 0;
    }
}

#[derive(Default)]
struct Buffers {
    snapshots: Vec<ScanState>,
    snapshot_slots: Vec<u32>,
    tokens: TokenCache,
    decisions: Option<DecisionCache>,
}
// One spare buffer set per thread. The slot is borrowed only inside the two
// `BUFFERS.with` closures below, which never call out, so `borrow_mut` cannot
// fail. A nested parse on the same thread (started from a progress or logger
// callback) finds the slot already emptied by the outer `Input` and starts with
// fresh buffers; whichever `Input` drops last with the larger set refills it.
thread_local! {
    static BUFFERS: RefCell<Buffers> = RefCell::new(Buffers::default());
}

#[allow(clippy::struct_excessive_bools)]
pub(super) struct Input<'s, 'l, 'c> {
    language: &'l Language,
    source: &'s [u8],
    included: Option<Included>,
    committed: usize,
    scanner_enabled: bool,
    checkpoints: Option<scan::reuse::Checkpoints>,
    pending: Option<Buffered>,
    /// Public owner and local reduction lookahead for a widened pending literal.
    pending_literal_prefix: Option<(PublicState, SymbolId)>,
    pending_receiver: Option<StateId>,
    caching: bool,
    buffers: Buffers,
    decision_pool: Vec<DecisionCache>,
    direct_lex_memo: DirectLexMemo,
    reach_memo: Cell<lexer::ReachMemo<'static>>,
    control: Option<&'c dyn Control>,
    repairing: Option<(ProbeCursor, usize)>,
    repair_memo: decisions::RepairMemo,
    repair_uncertain: bool,
    prepared: Vec<super::recovery::PreparedPlan>,
    /// Failed frontier proved by the enclosing recovery decision, scoped to its caller.
    pub(in crate::parse) repair_width: Option<(ProbeCursor, Token, ProbeCursor, usize)>,
    pub(super) normal_path: deferred::normal::Path,
    /// Stack head reached by an EOF-only contextual reduction at this checkpoint.
    pub(in crate::parse) contextual_end: Option<(ProbeCursor, StateId, SymbolId)>,
    pub(super) recovery_accepted: bool,
    pub(super) recovery_final_at: Option<u32>,
}

pub(super) struct KeywordStack<'a> {
    pub origin: PublicState,
    pub pos: u32,
    pub entries: &'a mut dyn Iterator<Item = Option<(StateId, PublicState)>>,
}

impl<'s, 'l, 'c> Input<'s, 'l, 'c> {
    pub(super) fn with_reach_memo<R>(&self, f: impl FnOnce(&mut lexer::ReachMemo<'static>) -> R) -> R {
        let mut reach = self.reach_memo.take();
        let result = f(&mut reach);
        self.reach_memo.set(reach);
        result
    }
    pub(super) fn repair_certain(&self) -> bool {
        !self.repair_uncertain
    }
    pub fn with_ranges_and_control(
        language: &'l Language,
        source: &'s [u8],
        ranges: &[Range],
        control: Option<&'c dyn Control>,
    ) -> Option<Self> {
        if !permit(control, Phase::Ranges, 0, 1) {
            return None;
        }
        let included = if ranges.is_empty() || ranges == [Range::FULL] {
            None
        } else {
            Some(Included::new(source, ranges, control)?)
        };
        let scanner_enabled = !language.scanner.is_empty();
        let mut buffers = BUFFERS.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
        if scanner_enabled {
            buffers.snapshots.push(ScanState::default());
        }
        Some(Self {
            language,
            source,
            included,
            committed: 0,
            scanner_enabled,
            checkpoints: (ranges.is_empty() && language.scanner.supports_checkpoint_reuse(control))
                .then(scan::reuse::Checkpoints::default),
            pending: None,
            pending_literal_prefix: None,
            pending_receiver: None,
            caching: false,
            buffers,
            decision_pool: Vec::new(),
            direct_lex_memo: DirectLexMemo::default(),
            reach_memo: Cell::default(),
            control,
            repairing: None,
            repair_memo: decisions::RepairMemo::default(),
            repair_uncertain: false,
            prepared: Vec::new(),
            repair_width: None,
            normal_path: deferred::normal::Path::default(),
            contextual_end: None,
            recovery_accepted: false,
            recovery_final_at: None,
        })
    }

    pub fn charge(&self, phase: Phase, pos: u32, work: usize) -> bool {
        permit(self.control, phase, pos, work)
    }
    pub fn control(&self) -> Option<&'c dyn Control> {
        self.control
    }
    pub fn refused(&self) -> bool {
        self.control.is_some_and(|c| c.failure().is_some())
    }
    fn projected_control(&self) -> Option<ProjectedControl<'_>> {
        self.control.map(|control| ProjectedControl {
            control,
            included: self.included.as_ref(),
            pinned: None,
        })
    }

    pub fn start_byte(&self) -> u32 {
        self.included.as_ref().map_or(0, |r| r.start)
    }
    pub fn end_byte(&self) -> u32 {
        self.included.as_ref().map_or_else(
            || u32::try_from(self.source.len()).unwrap_or(u32::MAX),
            |r| r.end,
        )
    }

    pub(super) fn raw_source(&self) -> Option<&'s [u8]> {
        self.included.is_none().then_some(self.source)
    }

    /// The held EOF follows a syntax token through horizontal padding.
    /// A shifted line boundary itself cannot certify such a handle.
    pub(super) fn eof_after_observed_syntax(&self, start: u32, end: u32) -> bool {
        let first = self.local(start) as usize;
        let boundary = self.local(end) as usize;
        let last = self.local(self.end_byte()) as usize;
        let Some((token, padding)) = self
            .bytes()
            .get(first..last)
            .and_then(|tail| tail.split_at_checked(boundary.checked_sub(first)?))
        else {
            return false;
        };
        self.charge(
            Phase::Recover,
            end,
            token.len().saturating_add(padding.len()),
        ) && !token.iter().all(u8::is_ascii_whitespace)
            && padding.iter().all(|byte| matches!(byte, b' ' | b'\t'))
    }

    pub(in crate::parse) fn word_before_hidden_pattern(&self, held: Token) -> Option<SymbolId> {
        let token = self.language.symbol(held.symbol)?;
        (token.role == crate::language::SymbolRole::Terminal && !token.visible)
            .then_some(self.language.lexer.word?)
    }

    pub(in crate::parse) fn can_replay_word_pattern(
        &self,
        state: StateId,
        projected: StateId,
    ) -> bool {
        let table = &self.language.table;
        let modes = &self.language.lexer.modes;
        let (Some((source, scanner)), Some((target, next_scanner))) =
            (table.modes(state), table.modes(projected))
        else {
            return false;
        };
        if source == target || scanner != next_scanner {
            return false;
        }
        let (Some(a), Some(b)) = (
            modes.get(usize::from(source)),
            modes.get(usize::from(target)),
        ) else {
            return false;
        };
        a.keywords != lexer::DEAD
            && a.keywords == b.keywords
            && a.keywords_after_separator == b.keywords_after_separator
            && a.word_allowed == b.word_allowed
            && a.word_allowed_after_separator == b.word_allowed_after_separator
    }

    pub(in crate::parse) fn caller_pattern(
        &mut self,
        state: StateId,
        caller: StateId,
        end: u32,
        held: Token,
    ) -> Option<Token> {
        let language = self.language;
        let table = &language.table;
        let lexer = &language.lexer;
        let word = lexer.word?;
        let entry = self.pending?;
        if self.pending_literal_prefix.is_some()
            || entry.token != held
            || entry.from != self.recovery_start(end)
            || entry.after.snapshot != entry.from.snapshot
            || entry.after.pos != held.end
            || entry.literal
            || !matches!(entry.acquisition, receiver::Acquisition::StateLexer(_))
            || !table.actions(state, held.symbol).is_empty()
            || !matches!(table.actions(caller, word), [Action::Shift { state: to, extra: false }] if *to == state)
        {
            return None;
        }
        let charge = |n| self.charge(Phase::Recover, end, n);
        let step @ Action::Reduce {
            production,
            child_count: 1,
        } = table.eager_candidate(state, Some(&charge))?
        else {
            return None;
        };
        let rule = &language.productions[production as usize];
        if !super::actions::transparent_unit(language, step)
            || *rule.rhs != [word]
            || rule.dynamic_precedence != 0
        {
            return None;
        }
        let projected = table.goto(caller, rule.lhs)?;
        if !self.can_replay_word_pattern(state, projected) {
            return None;
        }
        let peer = self.lex(projected, entry.from)?;
        let token = peer.token;
        if token.start != held.start
            || token.end < held.end
            || token.symbol == held.symbol
            || !language.is_visible(token.symbol)
            || peer.after.snapshot != entry.from.snapshot
            || peer.after.pos != token.end
            || !matches!(peer.acquisition, receiver::Acquisition::StateLexer(_))
            || !table.actions(projected, token.symbol).is_empty()
            || !table.actions(state, token.symbol).is_empty()
            || !matches!(
                table.actions(caller, token.symbol),
                [Action::Shift { extra: false, .. }]
            )
        {
            return None;
        }
        let error = self.error_observation(entry.from, true, Some(state), Phase::Recover)?;
        if error.token != token
            || error.after != peer.after
            || error.acquisition != receiver::Acquisition::ErrorLexer
            || self.refused()
        {
            return None;
        }
        self.pending = Some(Buffered {
            modes: entry.modes,
            receiver: std::num::NonZeroU32::new(state + 1),
            ..peer
        });
        Some(token)
    }

    pub(super) fn observes_required_token(
        &self,
        state: StateId,
        from: ProbeCursor,
        token: Token,
    ) -> bool {
        let lexer = &self.language.lexer;
        let Some((id, _)) = self.language.table.modes(state) else {
            return false;
        };
        if !lexer
            .modes
            .get(usize::from(id))
            .is_some_and(|mode| mode.eof == lexer::Eof::Reject)
        {
            return false;
        }
        let projected = self.projected_control();
        lexer::next_token_with_control(
            lexer,
            id,
            self.bytes(),
            self.local(from.pos),
            projected.as_ref().map(ProjectedControl::view),
        )
        .is_some_and(|held| self.map_token(held) == token)
    }

    pub(super) fn can_restart_as_visible(&self, state: StateId, token: Token) -> bool {
        if self.language.is_visible(token.symbol) {
            return false;
        }
        let Some((mode, _)) = self.language.table.modes(state) else {
            return false;
        };
        let projected = self.projected_control();
        let start = self.local(token.start);
        lexer::next_token_with_control(
            &self.language.lexer,
            mode,
            self.bytes(),
            start,
            projected.as_ref().map(ProjectedControl::view),
        )
        .is_some_and(|other| {
            other.start == start
                && other.end == self.local(token.end)
                && self.language.is_visible(other.symbol)
                && !self.language.table.actions(state, other.symbol).is_empty()
        })
    }

    pub(super) fn shifted_line_break(&self, start: u32, end: u32) -> bool {
        let first = self.local(start) as usize;
        let last = self.local(end) as usize;
        self.bytes().get(first..last).is_some_and(|bytes| {
            self.charge(Phase::Recover, end, bytes.len())
                && bytes.contains(&b'\n')
                && bytes.iter().all(u8::is_ascii_whitespace)
        })
    }

    fn bytes(&self) -> &[u8] {
        self.included
            .as_ref()
            .map_or(self.source, |r| r.bytes.as_slice())
    }
    fn local(&self, pos: u32) -> u32 {
        self.included.as_ref().map_or(pos, |r| r.local(pos))
    }
    fn original(&self, pos: u32, end: bool) -> u32 {
        self.included.as_ref().map_or(pos, |r| r.original(pos, end))
    }
    fn map_token(&self, mut token: Token) -> Token {
        token.start = self.original(token.start, false);
        token.end = self.original(token.end, true);
        token
    }

    /// An observed word or context-independent non-quote token. Recovery uses
    /// this same certificate for retaining a past and publishing its ERROR.
    pub fn ordinary_token(&self, symbol: SymbolId, start: u32, end: u32) -> bool {
        if start >= end {
            return false;
        }
        if Some(symbol) == self.language.lexer.word {
            return true;
        }
        if !self
            .language
            .symbol(symbol)
            .is_some_and(|info| info.role == crate::language::SymbolRole::Terminal)
            || super::facts::quote_terminal(self.language, symbol)
        {
            return false;
        }
        let projected = self.projected_control();
        lexer::ordinary_token_with_control(
            &self.language.lexer,
            self.bytes(),
            Token {
                symbol,
                start: self.local(start),
                end: self.local(end),
            },
            projected.as_ref().map(ProjectedControl::view),
        )
    }

    /// Whether a bounded source span belongs entirely to grammar extras.
    pub fn separator_span(&self, start: u32, end: u32) -> bool {
        let local_start = self.local(start);
        let local_end = self.local(end);
        let Some(source) = self.bytes().get(..local_end as usize) else {
            return false;
        };
        let projected = self.projected_control();
        lexer::separator_end_with_control(
            &self.language.lexer,
            source,
            local_start,
            projected.as_ref().map(ProjectedControl::view),
        ) == local_end
    }
    pub fn separator_end(&self, pos: u32) -> u32 {
        let projected = self.projected_control();
        self.original(
            lexer::separator_end_with_control(
                &self.language.lexer,
                self.bytes(),
                self.local(pos),
                projected.as_ref().map(ProjectedControl::view),
            ),
            false,
        )
    }

    pub(super) fn fallback_word(&self, state: StateId, mut token: Token) -> Token {
        if let Some(word) = self.word_for_rejected_keyword(state, token) {
            token.symbol = word;
        }
        token
    }

    fn word_for_rejected_keyword(&self, state: StateId, token: Token) -> Option<SymbolId> {
        let word = self.language.lexer.word?;
        if token.symbol == word || !self.language.table.actions(state, token.symbol).is_empty() {
            return None;
        }
        let view = self.projected_control();
        lexer::extracted_keyword(
            &self.language.lexer,
            self.bytes(),
            token.symbol,
            self.local(token.start) as usize,
            self.local(token.end) as usize,
            view.as_ref().map(ProjectedControl::view),
        )
        .then_some(word)
    }

    /// A completion cannot cross failed lexing, an invalid keyword, or an extra.
    /// If refreshing would demote an observed keyword to its word, retain it
    /// for the normal reduction path: only an actual word action may switch it.
    pub(super) fn reduction_lookahead(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        action: Action,
        below: StateId,
        subject: Token,
        phase: Phase,
    ) -> bool {
        self.lex(state, from).is_some_and(|entry| {
            let Some((lhs, _)) = super::actions::node(self.language, action) else {
                return false;
            };
            let table = &self.language.table;
            if let Some(follow) =
                super::actions::ReductionFollow::direct(self.language, state, action, entry.token)
            {
                return follow.rejecting_target(below).is_none();
            }
            table.actions(state, entry.token.symbol).contains(&action)
                && (self
                    .language
                    .lexer
                    .word
                    .is_none_or(|word| word == entry.token.symbol)
                    || table.goto(below, lhs).is_some_and(|target| {
                        self.word_for_rejected_keyword(target, entry.token)
                            .is_none()
                    }))
                && super::actions::unit_continues(
                    self.language,
                    self,
                    state,
                    below,
                    action,
                    subject,
                    entry.token,
                    self.control,
                    phase,
                )
        })
    }

    /// The word reading of a keyword lookahead that `state` cannot use but whose
    /// word it can (reference log `switch from_keyword`): Java
    /// `void f(int permits)` lexes `permits` where a superclass type may end,
    /// reduces `int`, and then names the parameter. The caller has found no
    /// action for the keyword itself. A completed row may also have lexed a
    /// widened keyword that only its word can own. Verify the same full word
    /// before reducing; never borrow a shift from another receiver.
    pub fn keyword_as_word(
        &self,
        lexed_in: StateId,
        state: StateId,
        token: Token,
        live: Option<KeywordStack<'_>>,
    ) -> Option<Token> {
        let word = self.language.lexer.word?;
        let table = &self.language.table;
        let word_cell = table.actions(state, word);
        if token.symbol == word || word_cell.is_empty() {
            return None;
        }
        if state == lexed_in {
            if live.is_none()
                || !matches!(
                    word_cell,
                    [Action::Reduce {
                        child_count: 1..,
                        ..
                    }]
                )
                || !table.actions(state, token.symbol).is_empty()
            {
                return None;
            }
        } else if table.actions(lexed_in, token.symbol).is_empty()
            && live.as_ref().is_none_or(|owner| {
                self.language
                    .public_states
                    .transition(owner.origin, token.symbol)
                    != PublicState::ERROR
            })
        {
            return None;
        }
        let (start, end) = (self.local(token.start), self.local(token.end));
        if !self.charge(
            Phase::Recognize,
            token.start,
            (end.saturating_sub(start) as usize)
                .saturating_mul(2)
                .saturating_add(1),
        ) {
            return None;
        }
        let lexer = &self.language.lexer;
        let view = self.projected_control();
        let control = view.as_ref().map(ProjectedControl::view);
        let word = (lexer::extracted_keyword(
            lexer,
            self.bytes(),
            token.symbol,
            start as usize,
            end as usize,
            control,
        ) && lexer::word_at_with_control(lexer, self.bytes(), start, control)
            .is_some_and(|w| w.start == start && w.end == end))
        .then_some(Token {
            symbol: word,
            ..token
        })?;
        if state == lexed_in {
            self.verify_word_receiver(&mut live?, state, token, word)?;
        }
        Some(word)
    }

    fn verify_word_receiver(
        &self,
        live: &mut KeywordStack<'_>,
        state: StateId,
        keyword: Token,
        word: Token,
    ) -> Option<()> {
        let table = &self.language.table;
        let states = &self.language.public_states;
        let charge = |n| self.charge(Phase::Recognize, keyword.start, n);
        let mut stack = live.entries.take_while(|_| charge(1)).flatten().peekable();
        let (mut row, mut public) = stack.next()?;
        if (row, public) != (state, live.origin) {
            return None;
        }
        let mut owner = None;
        for _ in 0..table.state_count() {
            if !charge(1)
                || matches!(public, PublicState::INVALID | PublicState::ERROR)
                || public != states.origin(row)
                || !table.actions(row, keyword.symbol).is_empty()
                || states.transition(public, keyword.symbol) != PublicState::INVALID
                || !super::actions::scanner_free(
                    self.language,
                    row,
                    live.pos,
                    self.control,
                    Phase::Recognize,
                )
            {
                return None;
            }
            let cell = table.actions(row, word.symbol);
            let next = states.transition(public, word.symbol);
            let mode = table.modes(row)?.0;
            if owner.is_some_and(|previous| previous != (next, mode)) {
                return None;
            }
            if let [
                Action::Shift {
                    state: target,
                    extra: false,
                },
            ] = cell
            {
                if matches!(next, PublicState::ERROR | PublicState::INVALID)
                    || next != states.origin(*target)
                {
                    return None;
                }
                let view = self.projected_control();
                let actual = lexer::next_token_with_control(
                    &self.language.lexer,
                    mode,
                    self.bytes(),
                    self.local(live.pos),
                    view.as_ref().map(ProjectedControl::view),
                )?;
                return (self.map_token(actual) == word).then_some(());
            }
            let [
                action @ Action::Reduce {
                    child_count: count @ 1..,
                    ..
                },
            ] = cell
            else {
                return None;
            };
            // A private repeat fold can precede an already admitted public shift.
            if next != PublicState::ERROR {
                if row == state || next == PublicState::INVALID {
                    return None;
                }
                owner = Some((next, mode));
            }
            if table.actions(row, crate::language::END) != cell
                || table.eager_candidate(row, Some(&charge)) != Some(*action)
            {
                return None;
            }
            // The simulated result replaces the top, so only the other children consume callers.
            for _ in 1..*count {
                stack.next()?;
            }
            let &(below, caller) = stack.peek()?;
            let (lhs, _) = super::actions::node(self.language, *action)?;
            row = table.goto(below, lhs)?;
            public = states.transition(caller, lhs);
        }
        None
    }

    pub fn peek(&self) -> Option<Token> {
        self.pending.map(|entry| entry.token)
    }

    pub fn consume(&mut self) {
        self.pending_literal_prefix = None;
        if let Some(entry) = self.pending.take() {
            if let Some(history) = &mut self.checkpoints
                && entry.after.snapshot != self.committed
            {
                history.record(
                    entry.token.start,
                    entry.token.end,
                    &self.buffers.snapshots[entry.after.snapshot],
                );
            }
            self.commit_cursor(entry.after);
        }
    }

    fn commit_cursor(&mut self, cursor: ProbeCursor) {
        self.committed = cursor.snapshot;
        self.normal_path.expire(cursor.pos);
        self.prepared.retain(|proof| proof.position() >= cursor.pos);
        if self.caching && cursor.pos >= self.buffers.tokens.farthest {
            self.buffers.tokens.clear();
            self.caching = false;
        }
        // Only the driver can recycle snapshot IDs. Both decision caches
        // use those IDs in their keys and must follow the same generation.
        if !self.caching
            && self.prepared.is_empty()
            && !self.normal_path.pending()
            && self.buffers.snapshots.len() >= 64
        {
            let state = self.buffers.snapshots.swap_remove(self.committed);
            self.buffers.snapshots.clear();
            self.buffers.snapshots.push(state);
            self.buffers.snapshot_slots.clear();
            self.committed = 0;
            self.repair_memo.clear();
            if let Some(cache) = &mut self.buffers.decisions {
                cache.clear();
            }
        }
    }
    pub fn reset(&mut self) {
        self.pending = None;
        self.pending_literal_prefix = None;
    }

    fn origin(&self, local: u32) -> scan::PositionOrigin {
        self.included
            .as_ref()
            .and_then(|r| {
                r.segments.get(
                    r.segments
                        .partition_point(|s| local >= s.joined)
                        .checked_sub(1)?,
                )
            })
            .map_or_else(scan::PositionOrigin::default, |s| scan::PositionOrigin {
                byte: s.joined,
                row: s.point.0,
                column: s.point.1,
            })
    }
    fn start_caching(&mut self) -> Option<()> {
        if !self.charge(Phase::Recognize, self.start_byte(), 1) {
            return None;
        }
        if !self.caching {
            self.caching = true;
            if let Some(entry) = self
                .pending
                .filter(|entry| entry.receiver.is_none() && self.pending_receiver.is_none())
            {
                self.buffers.tokens.insert(entry, None, self.control)?;
            }
        }
        Some(())
    }
    #[allow(clippy::cast_possible_truncation)]
    fn intern(&mut self, before: usize, state: ScanState, pos: u32) -> Option<usize> {
        if !self.charge(Phase::Scan, pos, 1) {
            return None;
        }
        if self.buffers.snapshots.get(before)?.equivalent(&state) {
            return Some(before);
        }
        let wanted = slot_len(self.buffers.snapshots.len(), SNAPSHOT_SLOTS);
        let slots = &mut self.buffers.snapshot_slots;
        if slots.len() < wanted {
            let keys = self
                .buffers
                .snapshots
                .iter()
                .map(|s| s.fingerprint() as usize);
            if !permit(self.control, Phase::Scan, pos, self.buffers.snapshots.len()) {
                return None;
            }
            rehash(slots, wanted, keys, self.control, Phase::Scan, pos)?;
        }
        let mut slot = state.fingerprint() as usize & (slots.len() - 1);
        while slots[slot] != u32::MAX {
            if !permit(self.control, Phase::Scan, pos, 1) {
                return None;
            }
            let id = slots[slot] as usize;
            if self.buffers.snapshots[id].equivalent(&state) {
                return Some(id);
            }
            slot = (slot + 1) & (slots.len() - 1);
        }
        if self.buffers.snapshots.len() >= u32::MAX as usize - 1 {
            if let Some(control) = self.control {
                control.refuse(RefusalKind::Resource, Phase::Scan, pos);
            }
            return None;
        }
        let id = self.buffers.snapshots.len();
        self.buffers.snapshots.push(state);
        slots[slot] = id as u32;
        Some(id)
    }

    fn lex(&mut self, state: StateId, from: ProbeCursor) -> Option<Buffered> {
        self.lex_with_word_boundary(state, from, None)
    }

    #[allow(clippy::too_many_lines)]
    fn lex_with_word_boundary(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        word_boundary: Option<&mut Option<Token>>,
    ) -> Option<Buffered> {
        if !self.charge(Phase::Lex, from.pos, 1) {
            return None;
        }
        let modes = self.language.table.modes(state)?;

        if let Some(entry) = self.buffers.tokens.get(from, modes, false, None, self.control) {
            return Some(entry);
        }
        if self.refused() {
            return None;
        }
        let local = self.local(from.pos);
        if local as usize > self.bytes().len() {
            return None;
        }
        let valid = self.language.table.external_valid.get(usize::from(modes.1));
        let mut after = from.snapshot;

        let scan_row = valid.filter(|row| {
            self.scanner_enabled
                && (self.language.scanner.unconditional() || row.iter().any(|v| *v))
        });
        if let Some(valid) = scan_row
            && !self.charge(Phase::Scan, from.pos, valid.len())
        {
            return None;
        }
        let separators = self
            .language
            .lexer
            .modes
            .get(usize::from(modes.0))
            .is_some_and(|mode| mode.separators);
        let scan_at = |input: &mut Self, at: u32, separated: bool| {
            let valid = scan_row?;
            // The successor is built from the shared snapshot, never a copy of it.
            let before = input.buffers.snapshots.get(from.snapshot)?;
            let projected = input.projected_control();
            let (token, next, row, offside) = scan::scan_next(
                &input.language.scanner,
                before,
                valid,
                input.bytes(),
                at,
                input.origin(at),
                projected.as_ref().map(ProjectedControl::view),
                Some((
                    usize::from(modes.1),
                    input.language.table.external_valid.len(),
                )),
                separated,
            )?;
            if offside && input.literal_continues_offside(state, modes.0, token.end) {
                return None;
            }
            if input.refused() {
                return None;
            }
            Some((token, next, row))
        };
        // Indent/newline scanners match at the raw position. After extras, a
        // non-empty scanner token wins when it covers at least the lexer token,
        // so a longer external is not stolen by a shorter DFA prefix. Empty
        // scanner tokens keep their own skip; rejected retries are not interned.
        let scanned = scan_at(self, local, false);
        if self.refused() {
            return None;
        }
        let mut scanner_row = None;
        let mut raw = if let Some((token, state, row)) = scanned {
            scanner_row = Some(row);
            after = self.intern(from.snapshot, state, from.pos)?;
            Some((token, false))
        } else {
            None
        };
        if raw.is_none() {
            let projected = self.projected_control();
            let lexed = lexer::next_token_with_word_boundary(
                &self.language.lexer,
                modes.0,
                self.bytes(),
                local,
                projected.as_ref().map(ProjectedControl::view),
                word_boundary,
            );
            if self.refused() {
                return None;
            }
            let skipped = if separators && scan_row.is_some() {
                let projected = self.projected_control();
                lexer::separator_end_with_control(
                    &self.language.lexer,
                    self.bytes(),
                    local,
                    projected.as_ref().map(ProjectedControl::view),
                )
            } else {
                local
            };
            if self.refused() {
                return None;
            }
            let retry = if separators && skipped > local && (skipped as usize) < self.bytes().len()
            {
                if let Some(valid) = scan_row
                    && !self.charge(Phase::Scan, self.original(skipped, false), valid.len())
                {
                    return None;
                }
                scan_at(self, skipped, true).filter(|(token, _, _)| token.end > skipped)
            } else {
                None
            };
            if self.refused() {
                return None;
            }
            raw = match (retry, lexed) {
                (Some((token, state, row)), None) => {
                    scanner_row = Some(row);
                    after = self.intern(from.snapshot, state, from.pos)?;
                    Some((token, false))
                }
                (Some((token, state, row)), Some((lexed, _)))
                    if token.start <= lexed.start && token.end > lexed.end =>
                {
                    scanner_row = Some(row);
                    after = self.intern(from.snapshot, state, from.pos)?;
                    Some((token, false))
                }
                (_, lexed) => lexed,
            };
        }
        if self.refused() {
            return None;
        }
        let (raw, literal) = raw?;
        if self.refused() {
            return None;
        }
        if raw.start < local || raw.end < raw.start || raw.end as usize > self.bytes().len() {
            return None;
        }
        let token = self.map_token(raw);
        let entry = Buffered {
            from,
            modes,
            error: false,
            literal,
            receiver: None,
            recovery_row: None,
            acquisition: scanner_row.map_or(receiver::Acquisition::StateLexer(modes.0), |row| {
                receiver::Acquisition::Scanner(row, Some(modes.1))
            }),
            token,
            after: ProbeCursor {
                pos: token.end,
                snapshot: after,
            },
        };
        if self.caching {
            self.buffers.tokens.insert(entry, None, self.control)?;
        }
        Some(entry)
    }

    /// The scanner's own end verdict at `pos`, when its data declares one:
    /// a zero-width external it reports before the last byte because ordinary
    /// content still follows. The builtin end symbol is not such a verdict.
    pub(super) fn scanner_end(&mut self, pos: u32) -> Option<SymbolId> {
        self.scanner_end_at(self.recovery_start(pos))
    }
    pub(in crate::parse) fn scanner_end_at(&self, cursor: ProbeCursor) -> Option<SymbolId> {
        let pos = self.local(cursor.pos);
        if !self.charge(Phase::Lex, cursor.pos, 1) {
            return None;
        }
        let before = self.buffers.snapshots.get(cursor.snapshot)?;
        let projected = self.projected_control();
        let (token, _) = scan::scan_next_exhausted(
            &self.language.scanner,
            before,
            self.bytes(),
            pos,
            self.origin(pos),
            projected.as_ref().map(ProjectedControl::view),
        )?;
        if self.refused() {
            return None;
        }
        Some(token.symbol)
    }

    /// Start after the main lookahead, including its uncommitted scanner change.
    pub(super) fn begin_probe(&self, pos: u32) -> Option<ProbeCursor> {
        self.pending
            .as_ref()
            .filter(|entry| entry.token.end == pos)
            .map(|entry| entry.after)
    }

    /// Resolve with the real LR caller path, excluding extra frames. Each
    /// candidate follows its own lex mode; the token-cache key includes the
    /// immutable scanner snapshot, position and both modes, so unequal-length
    /// candidates never truncate each other.
    pub(super) fn decide_with_stack(
        &mut self,
        decision: u32,
        pos: u32,
        caller: &[StateId],
        context: Option<&[super::facts::State]>,
    ) -> Option<Action> {
        let start = self.begin_probe(pos)?;
        let initial = self.pending.map(|entry| decisions::DecisionLook {
            token: entry.token,
            after_insertion: false,
        });
        let mut path = std::mem::take(&mut self.normal_path);
        let action =
            self.decide_context(decision, start, caller, context, initial, Some(&mut path));
        self.normal_path = path;
        action
    }

    pub fn recovery_start(&self, pos: u32) -> ProbeCursor {
        ProbeCursor {
            pos,
            snapshot: self.committed,
        }
    }
    pub fn recovery_token(&mut self, state: StateId, from: ProbeCursor) -> Option<ProbeToken> {
        self.start_caching()?;
        let entry = self.lex(state, from)?;

        Some(ProbeToken {
            token: entry.token,
            after: entry.after,
            extras: 0,
        })
    }

    /// Word-token prefix at `from`, ignoring error-mode remainder patterns.
    pub(super) fn recovery_word(&mut self, from: ProbeCursor) -> Option<ProbeToken> {
        if !self.charge(Phase::Recover, from.pos, 1) {
            return None;
        }
        let projected = self.projected_control();
        let token = lexer::word_at_with_control(
            &self.language.lexer,
            self.bytes(),
            self.local(from.pos),
            projected.as_ref().map(ProjectedControl::view),
        )?;
        let token = self.map_token(token);
        if token.end <= from.pos {
            return None;
        }

        Some(ProbeToken {
            token,
            after: ProbeCursor {
                pos: token.end,
                snapshot: from.snapshot,
            },
            extras: 0,
        })
    }
    /// The driver's failed lookahead keeps its identity across reductions.
    /// Future recovery units have no such committed lexical classification.
    pub(super) fn recovery_known(&self, from: ProbeCursor) -> Option<ProbeToken> {
        if !self.charge(Phase::Recover, from.pos, 1) {
            return None;
        }
        self.pending
            .filter(|entry| entry.from == from)
            .map(|entry| ProbeToken {
                token: entry.token,
                after: entry.after,
                extras: 0,
            })
    }
    pub(super) fn use_unified_dfa(&self) -> bool {
        #[cfg(feature = "shadow_audit")]
        if crate::parse::recovery::shadow::legacy_masked_dfa_active() {
            return false;
        }
        self.language.lexer.has_unified_dfa()
    }

    pub(super) fn internal_error_literal(&self, from: ProbeCursor) -> Option<ProbeToken> {
        let projected = self.projected_control();
        let control = projected.as_ref().map(ProjectedControl::view);
        let (token, from_string) = if self.use_unified_dfa() {
            let matched = self.with_reach_memo(|reach| {
                lexer::next_token_unified_recovery(
                    &self.language.lexer,
                    self.language.lexer.error_mode,
                    self.bytes(),
                    self.local(from.pos),
                    |_| false,
                    false,
                    control,
                    reach,
                )
            })?;
            (matched.token, matched.from_string)
        } else {
            let token = lexer::next_token_with_control(
                &self.language.lexer,
                self.language.lexer.error_mode,
                self.bytes(),
                self.local(from.pos),
                control,
            )?;
            (token, false)
        };
        let literal = token.end > token.start
            && (from_string
                || self.language.lexer.string_token_at(
                    token.symbol,
                    token.start as usize,
                    Work::new(control, Phase::Lex),
                ));
        let token = self.map_token(token);
        literal.then_some(ProbeToken {
            token,
            after: ProbeCursor {
                pos: token.end,
                ..from
            },
            extras: 0,
        })
    }

    pub(super) fn opens_heredoc(&self, before: ProbeCursor, after: ProbeCursor) -> bool {
        before.snapshot != after.snapshot
            && self
                .buffers
                .snapshots
                .get(after.snapshot)
                .zip(self.buffers.snapshots.get(before.snapshot))
                .is_some_and(|(next, prior)| next.opened_heredoc(prior))
    }

    pub(super) fn remembers_empty_answer(&self, before: ProbeCursor, after: ProbeCursor) -> bool {
        before.pos == after.pos
            && before.snapshot != after.snapshot
            && self
                .buffers
                .snapshots
                .get(after.snapshot)
                .zip(self.buffers.snapshots.get(before.snapshot))
                .is_some_and(|(next, prior)| next.only_remembers_zero_width_answer(prior))
    }

    pub fn recovery_error(
        &mut self,
        from: ProbeCursor,
        quote_content: bool,
        expected: Option<StateId>,
    ) -> Option<ProbeToken> {
        self.error_observation(from, quote_content, expected, Phase::Recover)
            .map(|entry| ProbeToken {
                token: entry.token,
                after: entry.after,
                extras: 0,
            })
    }

    fn error_observation(
        &mut self,
        from: ProbeCursor,
        quote_content: bool,
        expected: Option<StateId>,
        phase: Phase,
    ) -> Option<Buffered> {
        self.error_observation_with_mode(from, quote_content, expected, expected, phase)
    }

    #[allow(clippy::too_many_lines)]
    fn error_observation_with_mode(
        &mut self,
        from: ProbeCursor,
        quote_content: bool,
        scanner_state: Option<StateId>,
        lex_state: Option<StateId>,
        phase: Phase,
    ) -> Option<Buffered> {
        if !self.charge(phase, from.pos, 1) {
            return None;
        }
        self.start_caching()?;
        // Error mode has its own scanner capability set, even when its numeric
        // modes equal a normal state's modes. Keep that distinction in the key.
        // The second mode word records quote splitting and whether the failed
        // state enabled externals (plus active lexical mode when unified DFA
        // recovery masks are enabled). Empty fallback tokens are not progress in
        // a state that never asked the external scanner to recognize anything.
        let caller_mode = scanner_state.and_then(|state| self.language.table.modes(state));
        let valid = caller_mode
            .and_then(|(_, mode)| self.language.table.valid_externals(mode))
            .unwrap_or(&[]);
        if !self.charge(phase, from.pos, valid.len()) {
            return None;
        }
        let allow_empty = valid.iter().any(|&enabled| enabled);
        let splits = quote_content && self.language.scanner.splits_quote_content();
        let error_mode = self.language.lexer.error_mode;
        let has_unified = self.use_unified_dfa();
        let lex_mode = if has_unified {
            lex_state
                .and_then(|state| self.language.table.modes(state))
                .map_or(error_mode, |(mode, _)| mode)
        } else {
            error_mode
        };
        let ext_flags = u16::from(splits) | (u16::from(allow_empty) << 1);
        let uses_caller = self.language.scanner.recovery_uses_caller();
        let base_cache_mode = if uses_caller {
            caller_mode.map_or(u16::MAX, |(_, mode)| mode)
        } else {
            error_mode
        };
        let base_modes = (base_cache_mode, ext_flags);
        let needs_lex_mode_key = has_unified && lex_mode != error_mode;
        let has_fast_err = self
            .language
            .lexer
            .modes
            .get(usize::from(error_mode))
            .is_some_and(|m| m.start != lexer::DEAD || m.after_separator != lexer::DEAD);
        let has_fast_mode = !needs_lex_mode_key
            || self
                .language
                .lexer
                .modes
                .get(usize::from(lex_mode))
                .is_some_and(|m| m.start != lexer::DEAD || m.after_separator != lexer::DEAD);
        let bytes_len = u32::try_from(self.bytes().len()).unwrap_or(u32::MAX);
        if needs_lex_mode_key {
            if let Some(e) =
                self.buffers
                    .tokens
                    .get(from, base_modes, true, lex_state, self.control)
            {
                return Some(e);
            }
            if let Some(e) = self
                .buffers
                .tokens
                .get(from, base_modes, true, None, self.control)
                && (matches!(e.acquisition, receiver::Acquisition::Scanner(..))
                    || (has_fast_err
                        && has_fast_mode
                        && !self.language.lexer.is_external_arb_symbol(e.token.symbol)
                        && e.token.symbol != self.language.lexer.end
                        && e.token.start < e.token.end
                        && self.local(e.token.start) < bytes_len))
            {
                return Some(e);
            }
        } else if let Some(e) = self
            .buffers
            .tokens
            .get(from, base_modes, true, None, self.control)
        {
            return Some(e);
        }
        if self.refused() {
            return None;
        }
        let local = self.local(from.pos);
        let mut snapshot = from.snapshot;
        let external = if self.scanner_enabled {
            let length = self.language.table.external_valid.first()?.len();
            if !self.charge(phase, from.pos, length) {
                return None;
            }
            let before = self.buffers.snapshots.get(from.snapshot)?;
            let mut next = before.clone();
            let projected = self.projected_control();
            let token = scan::recovery_scan_with_control(
                &self.language.scanner,
                &mut next,
                length,
                valid,
                self.bytes(),
                local,
                self.origin(local),
                projected.as_ref().map(ProjectedControl::view),
                quote_content,
            )
            .filter(|(token, _)| {
                // An explicit recovery row can change a layout frame after
                // padding. Its zero-width token must still make real progress.
                allow_empty
                    || next.opened_heredoc(before)
                    || token.end > local && token.end > token.start
                    || self.language.scanner.is_layout(token.symbol) && !before.equivalent(&next)
            });
            if self.refused() {
                return None;
            }
            if token.is_some() {
                snapshot = self.intern(from.snapshot, next, from.pos)?;
            }
            token
        } else {
            None
        };
        if self.refused() {
            return None;
        }
        let projected = self.projected_control();
        let control = projected.as_ref().map(ProjectedControl::view);
        let (raw_token, mode_specific) = if let Some((token, _)) = external {
            (token, false)
        } else if has_unified {
            let (matched, mode_specific) = self.with_reach_memo(|reach| {
                lexer::next_token_unified_recovery_detailed(
                    &self.language.lexer,
                    lex_mode,
                    self.bytes(),
                    local,
                    |sym| {
                        lex_state
                            .is_some_and(|st| !self.language.table.actions(st, sym).is_empty())
                    },
                    false,
                    control,
                    reach,
                )
            })?;
            (matched.token, mode_specific)
        } else {
            let token = lexer::next_token_with_control(
                &self.language.lexer,
                error_mode,
                self.bytes(),
                local,
                control,
            )?;
            (token, false)
        };
        let token = self.map_token(raw_token);
        if self.refused() {
            return None;
        }
        let after = ProbeCursor {
            pos: token.end,
            snapshot,
        };
        let acquisition = external.map_or(receiver::Acquisition::ErrorLexer, |(_, row)| {
            receiver::Acquisition::Scanner(row, caller_mode.map(|(_, mode)| mode))
        });
        let mut entry = Buffered {
            from,
            modes: base_modes,
            error: true,
            literal: false,
            receiver: None,
            recovery_row: external.and_then(|(_, row)| row),
            acquisition,
            token,
            after,
        };
        let shareable_base = matches!(entry.acquisition, receiver::Acquisition::Scanner(..))
            || (has_fast_err
                && has_fast_mode
                && !self.language.lexer.is_external_arb_symbol(entry.token.symbol)
                && entry.token.symbol != self.language.lexer.end
                && entry.token.start < entry.token.end
                && self.local(entry.token.start) < bytes_len);
        let cache_state = if !needs_lex_mode_key || (!mode_specific && shareable_base) {
            None
        } else {
            lex_state
        };
        entry.modes = base_modes;
        self.buffers.tokens.insert(entry, cache_state, self.control)?;
        Some(entry)
    }

    pub fn recovery_missing(&mut self, from: ProbeCursor, symbol: SymbolId) -> Option<ProbeCursor> {
        if !self.charge(Phase::Recover, from.pos, 1) {
            return None;
        }
        if !self.scanner_enabled {
            return Some(from);
        }
        let mut state = self.buffers.snapshots.get(from.snapshot)?.clone();
        let pinned = self.control.map(|control| ProjectedControl {
            control,
            included: None,
            pinned: Some(from.pos),
        });
        if !scan::missing(
            &self.language.scanner,
            &mut state,
            symbol,
            pinned.as_ref().map(ProjectedControl::view),
        ) {
            return None;
        }
        Some(ProbeCursor {
            pos: from.pos,
            snapshot: self.intern(from.snapshot, state, from.pos)?,
        })
    }
    pub(crate) fn closes_scanner_scope(&self, from: ProbeCursor, after: ProbeCursor) -> bool {
        self.buffers
            .snapshots
            .get(from.snapshot)
            .zip(self.buffers.snapshots.get(after.snapshot))
            .is_some_and(|(before, after)| before.context_depth() > after.context_depth())
    }

    pub fn recovery_commit(&mut self, cursor: ProbeCursor) {
        self.committed = cursor.snapshot;
        self.reset();
        self.checkpoints = None;
    }

    /// Recovery and normal parsing share exact scanner cursors and caller keys.
    fn decide_from_with_stack(
        &mut self,
        decision: u32,
        start: ProbeCursor,
        caller: &[StateId],
    ) -> Option<Action> {
        self.decide_context(decision, start, caller, None, None, None)
    }

    pub(super) fn probe_from(&mut self, state: StateId, mut from: ProbeCursor) -> Option<ProbeToken> {
        let language = self.language;
        let mut extras = 0u16;
        for _ in 0..super::step_budget(language, self.bytes().len()) {
            if !self.charge(Phase::Recognize, from.pos, 1) {
                return None;
            }
            let entry = self.observation(state, from, Phase::Recognize)?;
            match language.table.actions(state, entry.token.symbol) {
                [
                    Action::Shift {
                        state: target,
                        extra: true,
                    },
                ] if *target == state => {
                    extras = extras.saturating_add(1);
                    from = entry.after;
                }
                [
                    Action::Shift {
                        state: target,
                        extra: true,
                    },
                ] => {
                    extras = extras.saturating_add(1);
                    from = self.extra(*target, from, None)?;
                }
                _ => {
                    return Some(ProbeToken {
                        token: entry.token,
                        after: entry.after,
                        extras,
                    });
                }
            }
        }
        if let Some(control) = self.control {
            control.refuse(RefusalKind::Resource, Phase::Recognize, from.pos);
        }
        None
    }

    /// Recognize a nonterminal extra without building its tree. A single
    /// frame with one result can also supply its symbol and consumed extent.
    pub(super) fn extra(
        &mut self,
        entry: StateId,
        mut from: ProbeCursor,
        mut summary: Option<&mut Option<Token>>,
    ) -> Option<ProbeCursor> {
        let language = self.language;
        let mut states = vec![entry];
        let mut frames = vec![0_usize];
        let mut lookahead = None;
        let mut first = None;
        let mut root = None;
        for _ in 0..super::step_budget(language, self.bytes().len()) {
            if !self.charge(Phase::Recognize, from.pos, 1) {
                return None;
            }
            let state = *states.last()?;
            let token = if let Some(token) = lookahead {
                token
            } else {
                let token = self.lex(state, from)?;
                lookahead = Some(token);
                token
            };
            let [action] = language.table.actions(state, token.token.symbol) else {
                return None;
            };
            let mut action = *action;
            if let Action::Deferred { decision } = action {
                // Same decision machinery and caller convention as the main
                // parse: the extra frame's own stack, from its entry state.
                let caller = states.get(*frames.last()?..)?.to_vec();
                action = self.decide_from_with_stack(decision, token.after, &caller)?;
            }
            let summarize = summary.is_some() && frames.len() == 1 && states.len() == 2;
            let mut probing = Probing {
                language,
                states: &mut states,
                frames: &mut frames,
                pos: from.pos,
                control: self.control,
            };
            match frames::step(&mut probing, state, action, ()) {
                Stepped::Entered => summary = None,
                Stepped::Left => lookahead = None,
                Stepped::Shifted => {
                    if summary.is_some() {
                        if matches!(action, Action::Shift { extra: false, .. }) {
                            first.get_or_insert(token.token.start);
                            root = Some(token.token.symbol);
                        } else {
                            summary = None;
                        }
                    }
                    from = token.after;
                    lookahead = None;
                }
                Stepped::Reduced => {
                    if summary.is_some()
                        && let Action::Reduce { production, .. } = action
                    {
                        root = language.productions.get(production as usize).map(|p| p.lhs);
                    }
                }
                Stepped::Finished(()) => {
                    if summarize && let Some(summary) = summary {
                        *summary = first.zip(root).filter(|(start, _)| *start < from.pos).map(
                            |(start, symbol)| Token {
                                symbol,
                                start,
                                end: from.pos,
                            },
                        );
                    }
                    return Some(from);
                }
                Stepped::Stuck | Stepped::Refused => return None,
            }
        }
        if let Some(control) = self.control {
            control.refuse(RefusalKind::Resource, Phase::Recognize, from.pos);
        }
        None
    }
}

/// A lookahead probe's stack: states only, and an extra inside a frame leaves
/// no entry. Its outermost frame is the probed extra itself.
struct Probing<'a> {
    language: &'a Language,
    states: &'a mut Vec<StateId>,
    frames: &'a mut Vec<usize>,
    pos: u32,
    control: Option<&'a dyn Control>,
}

impl StackOps for Probing<'_> {
    type Token = ();
    type Root = ();
    fn frames(&mut self) -> &mut Vec<usize> {
        self.frames
    }
    fn depth(&self) -> usize {
        self.states.len()
    }
    fn enter(&mut self, target: StateId) {
        self.states.push(target);
    }
    fn shift(&mut self, _: StateId, target: StateId, extra: bool, (): ()) {
        if !extra {
            self.states.push(target);
        }
    }
    fn reduce(&mut self, action: Action) -> Stepped<()> {
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            return Stepped::Stuck;
        };
        let Some(&base) = self.frames.last() else {
            return Stepped::Stuck;
        };
        let count = usize::from(child_count);
        if self.states.len().saturating_sub(base + 1) < count {
            return Stepped::Stuck;
        }
        if !permit(self.control, Phase::Recognize, self.pos, count) {
            return Stepped::Refused;
        }
        self.states.truncate(self.states.len() - count);
        let Some(production) = self.language.productions.get(production as usize) else {
            return Stepped::Stuck;
        };
        let target = self
            .states
            .last()
            .and_then(|&top| self.language.table.goto(top, production.lhs));
        let Some(target) = target else {
            return Stepped::Stuck;
        };
        self.states.push(target);
        Stepped::Reduced
    }
    fn root(&mut self, _: usize) -> Result<(), Stepped<()>> {
        Ok(())
    }
    fn leave(&mut self, base: usize) -> Stepped<()> {
        let work = self.states.len().saturating_sub(base);
        if !permit(self.control, Phase::Recognize, self.pos, work) {
            return Stepped::Refused;
        }
        self.states.truncate(base);
        if self.frames.is_empty() {
            Stepped::Finished(())
        } else {
            Stepped::Left
        }
    }
}

impl Input<'_, '_, '_> {
    pub(in crate::parse) fn take_checkpoints(&mut self) -> Option<crate::scan::reuse::Checkpoints> {
        self.checkpoints.take()
    }

    pub(in crate::parse) fn reuse_snapshot(
        &mut self,
        at: u32,
        state: &crate::scan::reuse::Checkpoint,
    ) -> Option<ProbeCursor> {
        let snapshot = self.intern(self.committed, state.restore(), at)?;
        Some(ProbeCursor { pos: at, snapshot })
    }

    pub(in crate::parse) fn scanner_matches(
        &self,
        cursor: ProbeCursor,
        state: &crate::scan::reuse::Checkpoint,
    ) -> bool {
        self.buffers
            .snapshots
            .get(cursor.snapshot)
            .is_some_and(|live| live.equivalent(&state.restore()))
    }

    pub(in crate::parse) fn reuse_pending(&self) -> Option<(ProbeCursor, Token, ProbeCursor)> {
        self.pending
            .map(|entry| (entry.from, entry.token, entry.after))
    }

    pub(in crate::parse) fn reuse_ready(&self) -> bool {
        self.checkpoints.is_some()
            && self.prepared.is_empty()
            && !self.normal_path.pending()
    }

    pub(in crate::parse) fn commit_reuse(
        &mut self,
        past: &crate::scan::reuse::Checkpoints,
        start: u32,
        cursor: ProbeCursor,
    ) -> Option<()> {
        self.checkpoints
            .as_mut()?
            .retain(past, start, cursor.pos, self.control)?;
        self.reset();
        self.commit_cursor(cursor);
        Some(())
    }
}

impl Drop for Input<'_, '_, '_> {
    fn drop(&mut self) {
        self.buffers.snapshots.clear();
        self.buffers.snapshot_slots.clear();
        self.buffers.tokens.clear();
        if let Some(cache) = &mut self.buffers.decisions {
            cache.clear();
        }
        BUFFERS.with(|slot| {
            let mut spare = slot.borrow_mut();
            if spare.snapshots.capacity() <= self.buffers.snapshots.capacity() {
                *spare = std::mem::take(&mut self.buffers);
            }
        });
    }
}

#[cfg(test)]
#[cfg(feature = "compiler")]
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::assert_is_empty
)]
mod token_cache_tests {
    use super::*;
    use crate::table::ParseState;

    #[test]
    fn error_observation_with_mode_does_not_poison_token_cache_across_lex_states() {
        // <15-token grammar with isolated delimiter `'` in `m2` (so `'` is `external_arb`).
        let grammar = r#"{
            "name": "token_cache_isolation",
            "extras": [{ "type": "PATTERN", "value": "[ \\t\\n]+" }],
            "rules": {
                "root": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "m1" },
                                { "type": "SYMBOL", "name": "id" },
                                { "type": "STRING", "value": ";" }
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "m2" },
                                { "type": "STRING", "value": "'" },
                                { "type": "STRING", "value": "a" },
                                { "type": "STRING", "value": "'" }
                            ]
                        }
                    ]
                },
                "id": { "type": "PATTERN", "value": "[x-z]+" }
            }
        }"#;
        let base_lang = crate::compile::compile_grammar_json(grammar, None).expect("compile");
        let quote_sym = base_lang
            .symbols
            .iter()
            .position(|s| &*s.name == "'")
            .and_then(|i| SymbolId::try_from(i).ok())
            .expect("quote symbol");
        assert!(base_lang.lexer.is_external_arb_symbol(quote_sym));

        // Find a state expecting `id` after `m1` (whose `lex_mode != error_mode` and rejects `'`).
        let (state_m1, state_m2) = {
            let mut probe_input =
                Input::with_ranges_and_control(&base_lang, b"m1 ' ;", &[], None).expect("input m1");
            let entry_m1 = probe_input
                .lex(base_lang.table.start(), probe_input.recovery_start(0))
                .expect("lex m1");
            let &[Action::Shift { state: state_m1, .. }] =
                base_lang.table.actions(base_lang.table.start(), entry_m1.token.symbol)
            else {
                panic!("expected shift after m1");
            };
            let mode_m1 = base_lang.table.modes(state_m1).expect("modes m1").0;
            assert_ne!(mode_m1, base_lang.lexer.error_mode);
            assert!(base_lang.table.actions(state_m1, quote_sym).is_empty());

            // Find a state expecting `'` after `m2`.
            let mut probe_m2 =
                Input::with_ranges_and_control(&base_lang, b"m2 ' a '", &[], None).expect("input m2");
            let entry_m2 = probe_m2
                .lex(base_lang.table.start(), probe_m2.recovery_start(0))
                .expect("lex m2");
            let &[Action::Shift { state: state_m2, .. }] =
                base_lang.table.actions(base_lang.table.start(), entry_m2.token.symbol)
            else {
                panic!("expected shift after m2");
            };
            assert!(!base_lang.table.actions(state_m2, quote_sym).is_empty());
            (state_m1, state_m2)
        };

        let src = b"m1 ' ;";
        let at = ProbeCursor { pos: 3, snapshot: 0 };

        // Bug 1 check: `lex_state = None` MUST NOT poison a subsequent `lex_state = Some(state_m1)`.
        {
            let mut input =
                Input::with_ranges_and_control(&base_lang, src, &[], None).expect("input");
            let unmasked = input
                .error_observation_with_mode(at, true, None, None, Phase::Recover)
                .expect("unmasked error mode matches isolated quote");
            assert_eq!(unmasked.token.symbol, quote_sym);

            let masked = input.error_observation_with_mode(
                at,
                true,
                None,
                Some(state_m1),
                Phase::Recover,
            );
            assert!(
                masked.is_none_or(|e| e.token.symbol != quote_sym),
                "TokenCache poisoned: state_m1 received unfiltered quote from lex_state=None"
            );
        }

        // Reverse ordering: `Some(state_m1)` then `None` then `Some(state_m2)`.
        {
            let mut input =
                Input::with_ranges_and_control(&base_lang, src, &[], None).expect("input");
            let masked = input.error_observation_with_mode(
                at,
                true,
                None,
                Some(state_m1),
                Phase::Recover,
            );
            assert!(masked.is_none_or(|e| e.token.symbol != quote_sym));

            let unmasked = input
                .error_observation_with_mode(at, true, None, None, Phase::Recover)
                .expect("unmasked error mode must still match isolated quote");
            assert_eq!(unmasked.token.symbol, quote_sym);

            let m2_obs = input
                .error_observation_with_mode(at, true, None, Some(state_m2), Phase::Recover)
                .expect("state_m2 must observe its valid quote");
            assert_eq!(m2_obs.token.symbol, quote_sym);
        }

        // Bug 2 check: two parse states sharing `lex_mode == mode_m1` where `state_a`
        // accepts `quote_sym` and `state_b` does not must NEVER cross-contaminate.
        let mut lang = base_lang;
        let state_b = state_m1;
        let state_a = u32::try_from(lang.table.states.len()).expect("state_a");
        let mut cloned_state: ParseState = lang.table.states[state_m1 as usize].clone();
        cloned_state.actions.push((
            quote_sym,
            vec![Action::Shift {
                state: state_m1,
                extra: false,
            }]
            .into(),
        ));
        cloned_state.actions.sort_by_key(|(sym, _)| *sym);
        lang.table.states.push(cloned_state);
        lang.table = lang.table.indexed();

        // Order 1: `Some(state_a)` then `Some(state_b)`.
        {
            let mut input =
                Input::with_ranges_and_control(&lang, src, &[], None).expect("input");
            let obs_a = input
                .error_observation_with_mode(at, true, None, Some(state_a), Phase::Recover)
                .expect("state_a admits quote via direct_valid");
            assert_eq!(obs_a.token.symbol, quote_sym);

            let obs_b = input.error_observation_with_mode(
                at,
                true,
                None,
                Some(state_b),
                Phase::Recover,
            );
            assert!(
                obs_b.is_none_or(|e| e.token.symbol != quote_sym),
                "TokenCache cross-contaminated state_b from state_a sharing lex_mode"
            );
        }

        // Order 2: `Some(state_b)` then `Some(state_a)`.
        {
            let mut input =
                Input::with_ranges_and_control(&lang, src, &[], None).expect("input");
            let obs_b = input.error_observation_with_mode(
                at,
                true,
                None,
                Some(state_b),
                Phase::Recover,
            );
            assert!(obs_b.is_none_or(|e| e.token.symbol != quote_sym));

            let obs_a = input
                .error_observation_with_mode(at, true, None, Some(state_a), Phase::Recover)
                .expect("state_a must not be poisoned by state_b sharing lex_mode");
            assert_eq!(obs_a.token.symbol, quote_sym);
        }
    }
}
