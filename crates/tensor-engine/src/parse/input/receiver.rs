//! The compiled receiver chooses one token and scanner effect before recovery.

use super::{Input, ProbeCursor, ProbeToken, ProjectedControl};
use crate::control::{Control, Phase, Refusal, RefusalKind, Work};
use crate::fasthash::FastMap;
use crate::language::{END, ERROR, SymbolId, SymbolRole};
use crate::lexer::{self, Token};
use crate::parse::actions;
use crate::parse::facts as search;
use crate::scan;
use crate::states::PublicState;
use crate::table::{Action, StateId};
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct DirectLexKey {
    mode: u16,
    pos: u32,
    expected: Token,
}

#[derive(Clone, Copy)]
enum DirectLexStep {
    Charge(Phase, u32, usize),
    Checkpoint(Phase, u32),
}

struct DirectLexAnswer {
    widened: bool,
    steps: Vec<DirectLexStep>,
}

impl DirectLexAnswer {
    fn replay(&self, control: Option<&dyn Control>) -> bool {
        control.is_none_or(|control| {
            self.steps.iter().all(|step| match *step {
                DirectLexStep::Charge(phase, byte, work) => control.charge(phase, byte, work),
                DirectLexStep::Checkpoint(phase, byte) => control.checkpoint(phase, byte),
            })
        }) && self.widened
    }
}

struct DirectLexRecorder<'a> {
    control: &'a dyn Control,
    steps: RefCell<Vec<DirectLexStep>>,
    refused: Cell<bool>,
}

impl DirectLexRecorder<'_> {
    const MAX_STEPS: usize = 256;

    fn record(&self, step: DirectLexStep) {
        let mut steps = self.steps.borrow_mut();
        if steps.len() <= Self::MAX_STEPS {
            steps.push(step);
        }
    }
}

impl crate::control::sealed::Sealed for DirectLexRecorder<'_> {
    fn decoded_atoms(&self) -> bool {
        self.control.decoded_atoms()
    }
}

impl Control for DirectLexRecorder<'_> {
    fn charge(&self, phase: Phase, byte: u32, work: usize) -> bool {
        self.record(DirectLexStep::Charge(phase, byte, work));
        self.control.charge(phase, byte, work)
    }

    fn checkpoint(&self, phase: Phase, byte: u32) -> bool {
        self.record(DirectLexStep::Checkpoint(phase, byte));
        self.control.checkpoint(phase, byte)
    }

    fn failure(&self) -> Option<Refusal> {
        self.control.failure()
    }

    fn refuse(&self, kind: RefusalKind, phase: Phase, byte: u32) -> bool {
        self.refused.set(true);
        self.control.refuse(kind, phase, byte)
    }
}

#[derive(Default)]
pub(super) struct DirectLexMemo {
    entries: FastMap<DirectLexKey, DirectLexAnswer>,
    steps: usize,
}

impl DirectLexMemo {
    const MAX_ENTRIES: usize = 4096;
    const MAX_STEPS: usize = 65_536;

    fn remember(&mut self, key: DirectLexKey, answer: DirectLexAnswer) {
        if self.entries.len() == Self::MAX_ENTRIES
            || self.steps + answer.steps.len() > Self::MAX_STEPS
        {
            self.entries.clear();
            self.steps = 0;
        }
        self.steps += answer.steps.len();
        self.entries.insert(key, answer);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Acquisition {
    StateLexer(u16),
    ErrorLexer,
    Scanner(Option<u32>, Option<u16>),
}

enum RecoveryFallback {
    Done(Buffered),
    Normalize(Buffered),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Buffered {
    pub(super) from: ProbeCursor,
    pub(super) modes: (u16, u16),
    pub(super) error: bool,
    pub(super) literal: bool,
    /// State-bound observations may be held by the driver but cannot seed the lexer cache.
    pub(super) receiver: Option<NonZeroU32>,
    /// The matched recovery row, including the row that substituted an EOF symbol.
    pub(super) recovery_row: Option<u32>,
    pub(super) acquisition: Acquisition,
    pub(super) token: Token,
    pub(super) after: ProbeCursor,
}

impl Buffered {
    fn for_receiver(mut self, state: StateId) -> Self {
        self.receiver = NonZeroU32::new(state + 1);
        self.literal = false;
        self
    }
}

impl Input<'_, '_, '_> {
    pub(in crate::parse) fn scanner_requested(&self, state: StateId, pos: u32) -> Option<bool> {
        let valid = self
            .language
            .table
            .modes(state)
            .and_then(|(_, mode)| self.language.table.valid_externals(mode))
            .unwrap_or(&[]);
        self.charge(Phase::Recover, pos, valid.len())
            .then(|| valid.iter().any(|&enabled| enabled))
    }

    /// Start a document at the same byte, leaving the old head untouched.
    pub(in crate::parse) fn fresh_document(&mut self, at: ProbeCursor) -> Option<ProbeCursor> {
        let previous = self.buffers.snapshots.get(at.snapshot)?;
        if !previous.can_restart_document() {
            return None;
        }
        Some(ProbeCursor {
            pos: at.pos,
            snapshot: self.intern(at.snapshot, scan::ScanState::default(), at.pos)?,
        })
    }

    pub fn current(&mut self, state: StateId, pos: u32) -> Option<Token> {
        self.acquire(state, pos, || None)
    }

    /// Keep the word boundary if splitting the tail leaves the same scanner
    /// row, EOF substitution and checkpoint for the resumed caller.
    pub(in crate::parse) fn word_at_recovery_stop(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        marker: Token,
        tail: (Token, ProbeCursor),
    ) -> Option<(ProbeToken, ProbeToken)> {
        let phase = Phase::Recover;
        let at = ProbeCursor {
            pos: marker.start,
            ..from
        };
        let literal = self.error_observation(at, true, None, phase)?;
        if (literal.token, literal.after) != (marker, from) {
            return None;
        }
        let literal_row = literal.recovery_row?;
        let run = self.error_observation(from, true, None, phase)?;
        if (run.token, run.after) != tail || self.lex(state, from).is_some() || self.refused() {
            return None;
        }
        let row = run.recovery_row?;
        let projected = self.projected_control();
        let control = projected.as_ref().map(ProjectedControl::view);
        let word_start = self.local(from.pos);
        let word =
            lexer::word_at_with_control(&self.language.lexer, self.bytes(), word_start, control)?;
        if word.start != word_start
            || word.end <= word.start
            || !self.language.grammar_is_visible(word.symbol)
            || !self
                .bytes()
                .get(word.end as usize)
                .is_some_and(|&byte| self.language.is_quote_byte(byte))
            || !scan::recovery_stop_at_word(
                &self.language.scanner,
                literal_row,
                (row, run.token.symbol),
                self.bytes().get(..word.end as usize)?,
                self.local(marker.start) as usize..word_start as usize,
                Work::new(control, phase),
            )
        {
            return None;
        }
        let token = self.map_token(word);
        let after = ProbeCursor {
            pos: token.end,
            ..from
        };
        let rest = self.error_observation(after, true, None, phase)?;
        if rest.recovery_row != Some(row)
            || rest.token.start != after.pos
            || rest.token.symbol != run.token.symbol
            || rest.after != run.after
        {
            return None;
        }
        Some((
            ProbeToken {
                token,
                after,
                extras: 0,
            },
            ProbeToken {
                token: rest.token,
                after: rest.after,
                extras: 0,
            },
        ))
    }

    pub(in crate::parse) fn scanner_owns_recovery(&self) -> bool {
        self.scanner_enabled
            && self
                .language
                .lexer
                .modes
                .get(usize::from(self.language.lexer.error_mode))
                .is_some_and(|mode| {
                    mode.start == lexer::DEAD && mode.after_separator == lexer::DEAD
                })
    }

    /// A line break can resume a layout caller. An unrecognized same-line
    /// suffix with an explicit scanner end verdict belongs to the exhausted
    /// prefix until a fresh document proves it can consume that suffix.
    pub(in crate::parse) fn scanner_ended_before_line_tail(&self, at: ProbeCursor) -> bool {
        if at.pos >= self.end_byte() || !self.scanner_owns_recovery() {
            return false;
        }
        let source = self.bytes();
        let local = self.local(at.pos) as usize;
        if local >= source.len() {
            return false;
        }
        let projected = self.projected_control();
        let work = Work::new(
            projected.as_ref().map(ProjectedControl::view),
            Phase::Recover,
        );
        work.bytes(source, local, source.len())
            .find(|&&byte| !matches!(byte, b' ' | b'\t'))
            .is_some_and(|&byte| !matches!(byte, b'\n' | b'\r'))
            && self.scanner_end_at(at).is_some()
    }

    /// Test whether scanner exhaustion ends at the current cursor. Document
    /// separators can still resume.
    pub(in crate::parse) fn scanner_recovery_boundary(&self, state: StateId, at: u32) -> bool {
        let language = self.language;
        if !self.scanner_owns_recovery() {
            return false;
        }
        let local = self.local(at);
        let Some(&byte) = self.bytes().get(local as usize) else {
            return false;
        };
        let projected = self.projected_control();
        let work = Work::new(
            projected.as_ref().map(ProjectedControl::view),
            Phase::Recover,
        );
        if matches!(byte, b'\n' | b'\r')
            && language.scanner.has_layout()
            && let Some(facts) = search::potential(language, state, self.control, at)
            && let [
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            ] = &*facts.reductions
        {
            let short = &language.productions[*production as usize];
            if let [marker] = short.rhs.as_ref()
                && search::has_longer_suffix(language, short, at, self.control)
                && language
                    .scanner
                    .declares_inline_literal(*marker, local, work)
            {
                return true;
            }
        }
        language
            .scanner
            .ends_at_recovery_boundary(self.bytes(), local as usize, work)
    }

    fn is_widened_isolated(&self, state: StateId, entry: &Buffered) -> bool {
        self.use_unified_dfa()
            && entry.token.start < entry.token.end
            && matches!(entry.acquisition, Acquisition::StateLexer(_))
            && self
                .language
                .table
                .actions(state, entry.token.symbol)
                .is_empty()
            && self
                .language
                .lexer
                .is_external_arb_symbol(entry.token.symbol)
    }

    fn word_after_rejected_pattern(
        &mut self,
        state: StateId,
        entry: Buffered,
        phase: Phase,
    ) -> Option<Buffered> {
        let Acquisition::StateLexer(mode_id) = entry.acquisition else {
            return None;
        };
        let lexer = &self.language.lexer;
        let word = lexer.word?;
        let mode = lexer.modes.get(usize::from(mode_id))?;
        let owns_word = if self.local(entry.token.start) == self.local(entry.from.pos) {
            mode.word_allowed || mode.keywords != lexer::DEAD
        } else {
            mode.word_allowed_after_separator || mode.keywords_after_separator != lexer::DEAD
        };
        if entry.literal || !mode.recheck_rejected || entry.token.symbol == word {
            return None;
        }
        let other = self.error_observation(entry.from, true, Some(state), phase)?;
        let mut token = other.token;
        if other.acquisition != Acquisition::ErrorLexer
            || other.after.snapshot != entry.from.snapshot
            || token.start != entry.token.start
            || token.start >= token.end
            || !self.language.table.actions(state, token.symbol).is_empty()
        {
            return None;
        }
        if owns_word {
            if token.symbol != word || token.end >= entry.token.end {
                return None;
            }
            let projected = self.projected_control();
            let prefix = self.bytes().get(..self.local(token.end) as usize)?;
            let direct = lexer::next_token_with_control(
                lexer,
                mode_id,
                prefix,
                self.local(entry.from.pos),
                projected.as_ref().map(ProjectedControl::view),
            )?;
            if self.map_token(direct) != token {
                return None;
            }
        } else if token.symbol != word {
            self.word_for_rejected_keyword(state, token)?;
            let projected = self.projected_control();
            if !lexer.string_token_at(
                token.symbol,
                self.local(token.start) as usize,
                Work::new(projected.as_ref().map(ProjectedControl::view), phase),
            ) {
                token.symbol = word;
            }
        }
        Some(
            Buffered {
                modes: entry.modes,
                error: false,
                token,
                ..other
            }
            .for_receiver(state),
        )
    }

    /// Real parsing and decision proofs share tokenization and provenance.
    /// A matched recovery content row may own an inadmissible spelling that
    /// is only an incomplete delimiter in that same lexical program.
    #[allow(clippy::too_many_lines)]
    pub(super) fn observation(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        error_phase: Phase,
    ) -> Option<Buffered> {
        let mut word_boundary = None;
        let raw = self.lex_with_word_boundary(
            state,
            from,
            self.scanner_enabled.then_some(&mut word_boundary),
        );
        if self.refused() {
            return None;
        }
        let mut observed = match raw {
            Some(entry) if entry.token.symbol == self.language.lexer.end => {
                return self.observe_end_boundary(state, entry);
            }
            Some(entry)
                if entry.token.start == entry.token.end
                    || !self
                        .language
                        .table
                        .actions(state, entry.token.symbol)
                        .is_empty() =>
            {
                return Some(entry);
            }
            Some(entry) => {
                let arbitrated = if self.scanner_enabled {
                    let probe = self.arbitrate_external_recovery(state, entry, error_phase);
                    if probe.is_none() && self.refused() {
                        return None;
                    }
                    probe
                } else {
                    None
                };
                match arbitrated {
                    Some(probe) => probe,
                    None if self.is_widened_isolated(state, &entry) => {
                        match self.error_recovery_fallback(state, from, error_phase)? {
                            RecoveryFallback::Done(buf) => return Some(buf),
                            RecoveryFallback::Normalize(buf) => buf,
                        }
                    }
                    None => {
                        let word = self.word_after_rejected_pattern(state, entry, error_phase);
                        return (!self.refused()).then_some(word.unwrap_or(entry));
                    }
                }
            }
            None if word_boundary.is_some() => {
                // The reference's state-mode lexer carries the word token in
                // every state whose keywords it lexes: a word no valid keyword
                // claims is that state's own lookahead, even where the state
                // cannot act on it, so the error mode is never consulted.
                let word = word_boundary?;
                Buffered {
                    token: self.map_token(word),
                    from,
                    modes: self.language.table.modes(state)?,
                    error: false,
                    literal: false,
                    receiver: None,
                    recovery_row: None,
                    acquisition: Acquisition::StateLexer(self.language.table.modes(state)?.0),
                    after: ProbeCursor {
                        pos: word.end,
                        snapshot: from.snapshot,
                    },
                }
            }
            None => match self.error_recovery_fallback(state, from, error_phase)? {
                RecoveryFallback::Done(buf) => return Some(buf),
                RecoveryFallback::Normalize(buf) => buf,
            },
        };
        if observed.token.end < from.pos || observed.token.symbol == self.language.lexer.end {
            return None;
        }
        observed.modes = self.language.table.modes(state)?;
        observed.error = false;
        observed.token = self.fallback_word(state, observed.token);
        Some(observed.for_receiver(state))
    }

    /// A fallback internal token can come from an unrelated lexical context.
    /// Keep a complete public word instead of losing it as hidden grammar syntax.
    fn visible_word_for_hidden_token(&self, state: StateId, entry: Buffered) -> Option<Token> {
        let token = entry.token;
        let word = self.language.lexer.word?;
        if entry.recovery_row.is_some()
            || entry.after.snapshot != entry.from.snapshot
            || token.symbol == ERROR
            || token.symbol == word
            || token.start == token.end
            || !self.terminal_head(Some(token.symbol))
            || self.language.is_visible(token.symbol)
            || !self.language.is_visible(word)
            || !self.language.table.actions(state, token.symbol).is_empty()
        {
            return None;
        }
        let projected = self.projected_control();
        let start = self.local(token.start);
        let matched = lexer::word_at_with_control(
            &self.language.lexer,
            self.bytes(),
            start,
            projected.as_ref().map(ProjectedControl::view),
        )?;
        (matched.start == start && matched.end == self.local(token.end)).then_some(Token {
            symbol: word,
            ..token
        })
    }

    fn rejects_empty_recovery_end(&self, state: StateId, entry: Buffered) -> bool {
        let token = entry.token;
        let scanner = &self.language.scanner;
        entry.recovery_row.is_some()
            && entry.from.pos == self.end_byte()
            && (token.start, token.end) == (entry.from.pos, entry.from.pos)
            && self.language.table.actions(state, token.symbol).is_empty()
            && !scanner.is_layout(token.symbol)
            && !scanner.is_terminator(token.symbol)
            && !scanner.is_suppress(token.symbol)
            && (entry.after == entry.from || self.remembers_empty_answer(entry.from, entry.after))
    }

    /// Guard G1: whether a frame-opening layout recovery verdict is misplaced
    /// in the failed state. A state whose valid set holds ordinary syntax and
    /// no layout at all repairs through its missing-token path; an indent the
    /// state's own scan cannot see would divert that path into skipping or
    /// popping on a token no shift from this state can consume. States that
    /// can act on a layout sentinel keep the verdict (their indents prove
    /// deeper frames), and states with nothing valid keep every reading.
    /// `arbitrate_external_recovery` needs no such guard: `is_recovery_run`
    /// admits `Until` rows only, so a layout row never replaces there. Zero
    /// language or symbol names: layout-ness comes from scanner data, the
    /// valid set from the parse table.
    fn error_recovery_fallback(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        error_phase: Phase,
    ) -> Option<RecoveryFallback> {
        let fallback = self.error_observation(from, true, Some(state), error_phase)?;
        // Guard G1: a misplaced frame-opening layout verdict never reaches the
        // tail. Restore the mode-masked DFA verdict the new recovery row
        // displaced, so the failed state's missing-token path observes exactly
        // what it did before the row existed.
        let fallback = if self.misplaced_layout_recovery(state, &fallback) {
            self.layout_displaced_dfa(state, from, &fallback, error_phase)?
        } else {
            fallback
        };
        if self.rejects_empty_recovery_end(state, fallback) {
            return Some(RecoveryFallback::Done(
                self.end_recovery_fallback(state, fallback, from),
            ));
        }
        // A recovery-only EOF pop can close a layout frame even
        // when the failed state cannot receive it. Preserve the
        // frame so recovery can reach the original caller.
        if fallback.token.start == fallback.token.end
            && fallback.token.end == self.end_byte()
            && fallback.after.snapshot != from.snapshot
            && fallback.recovery_row.is_some_and(|row| {
                self.language
                    .scanner
                    .is_recovery_eof_pop(row, fallback.token.symbol)
            })
            && self
                .language
                .scanner
                .layout_frame_boundary(fallback.token.symbol)
            && self
                .language
                .scanner
                .is_layout_continuation(fallback.token.symbol)
            && self
                .language
                .table
                .actions(state, fallback.token.symbol)
                .is_empty()
            && self.closes_scanner_scope(from, fallback.after)
        {
            return Some(RecoveryFallback::Done(self.end_recovery_fallback(
                state,
                fallback,
                ProbeCursor {
                    pos: fallback.after.pos,
                    ..from
                },
            )));
        }
        let fallback = if fallback.token.symbol == self.language.lexer.end {
            self.observe_end_boundary(state, fallback)?
        } else if let Some(word) = self.visible_word_for_hidden_token(state, fallback) {
            Buffered {
                token: word,
                ..fallback
            }
        } else {
            fallback
        };
        if self.refused() {
            return None;
        }
        Some(RecoveryFallback::Normalize(fallback))
    }

    fn misplaced_layout_recovery(&self, state: StateId, entry: &Buffered) -> bool {
        if !self.language.table.allows_misplaced_layout_fallback(state) {
            return false;
        }
        let symbol = entry.token.symbol;
        if entry.recovery_row.is_none()
            || !self.language.scanner.is_layout(symbol)
            || !self.language.scanner.layout_frame_boundary(symbol)
            || self.language.scanner.is_layout_continuation(symbol)
            || !self.language.table.actions(state, symbol).is_empty()
        {
            return false;
        }
        let mut accepts_other = false;
        let count = u16::try_from(self.language.symbol_count()).unwrap_or(u16::MAX);
        for id in 0..count {
            if self.language.table.actions(state, id).is_empty() {
                continue;
            }
            if self.language.scanner.is_layout(id) {
                return false;
            }
            if id != END && id != ERROR {
                accepts_other = true;
            }
        }
        accepts_other
    }

    /// Re-lex the error-mode DFA verdict a misplaced layout recovery row
    /// displaced. The row is new (or newly flagged) data; before it existed
    /// the error observation at this cursor came from the error-mode DFA
    /// alone. Re-running that DFA tail reproduces it exactly: no scanner row,
    /// no snapshot change, no recovery row. The caller threads the result
    /// through the same tail the displaced verdict would have taken.
    fn layout_displaced_dfa(
        &self,
        state: StateId,
        from: ProbeCursor,
        fallback: &Buffered,
        phase: Phase,
    ) -> Option<Buffered> {
        if !self.charge(phase, from.pos, 1) {
            return None;
        }
        let projected = self.projected_control();
        let control = projected.as_ref().map(ProjectedControl::view);
        let (raw_token, acquisition) = if self.use_unified_dfa() {
            let mode = self
                .language
                .table
                .modes(state)
                .map_or(self.language.lexer.error_mode, |(m, _)| m);
            let matched = lexer::next_token_unified_recovery(
                &self.language.lexer,
                mode,
                self.bytes(),
                self.local(from.pos),
                |sym| !self.language.table.actions(state, sym).is_empty(),
                false,
                control,
            )?;
            let acq = if matched.from_direct {
                Acquisition::StateLexer(mode)
            } else {
                Acquisition::ErrorLexer
            };
            (matched.token, acq)
        } else {
            let token = lexer::next_token_with_control(
                &self.language.lexer,
                self.language.lexer.error_mode,
                self.bytes(),
                self.local(from.pos),
                control,
            )?;
            (token, Acquisition::ErrorLexer)
        };
        let token = self.map_token(raw_token);
        if self.refused() {
            return None;
        }
        Some(Buffered {
            token,
            after: ProbeCursor {
                pos: token.end,
                snapshot: from.snapshot,
            },
            recovery_row: None,
            acquisition,
            ..*fallback
        })
    }

    fn end_recovery_fallback(
        &self,
        state: StateId,
        fallback: Buffered,
        after: ProbeCursor,
    ) -> Buffered {
        Buffered {
            token: Token {
                symbol: self.language.lexer.end,
                ..fallback.token
            },
            after,
            recovery_row: None,
            ..fallback.for_receiver(state)
        }
    }

    fn recovery_external_arb(&self, entry: Buffered, local_start: u32) -> lexer::ExternalArb {
        let mode = self.language.lexer.modes.get(usize::from(entry.modes.0));
        let legacy_prefer_run = |after_sep: bool| {
            mode.is_some_and(|m| {
                let (keywords, word_allowed) = if after_sep {
                    (m.keywords_after_separator, m.word_allowed_after_separator)
                } else {
                    (m.keywords, m.word_allowed)
                };
                keywords != lexer::DEAD && !word_allowed
            })
        };
        let after_sep = local_start != self.local(entry.from.pos);
        if self.use_unified_dfa() {
            let has_legacy_dfa =
                mode.is_some_and(|m| m.start != lexer::DEAD || m.after_separator != lexer::DEAD);
            if after_sep && has_legacy_dfa {
                if legacy_prefer_run(true) {
                    return lexer::ExternalArb::PreferExternalRun;
                }
                let unified = self.language.lexer.unified_external_arb(entry.modes.0);
                if unified == lexer::ExternalArb::PreferInternalDirect
                    && mode.is_some_and(|m| m.keywords_after_separator == lexer::DEAD)
                {
                    return lexer::ExternalArb::PreferInternalDirect;
                }
                return lexer::ExternalArb::LongestWins;
            }
            return self.language.lexer.unified_external_arb(entry.modes.0);
        }
        if legacy_prefer_run(after_sep) {
            lexer::ExternalArb::PreferExternalRun
        } else {
            lexer::ExternalArb::LongestWins
        }
    }

    fn entry_is_widened_portable(
        &mut self,
        entry: &Buffered,
        local_start: u32,
        local_end: u32,
    ) -> bool {
        if !self.use_unified_dfa()
            || local_start >= local_end
            || !matches!(entry.acquisition, Acquisition::StateLexer(_))
        {
            return false;
        }
        let projected = self.projected_control();
        let control = projected.as_ref().map(ProjectedControl::view);
        let key = DirectLexKey {
            mode: entry.modes.0,
            pos: self.local(entry.from.pos),
            expected: Token {
                symbol: entry.token.symbol,
                start: local_start,
                end: local_end,
            },
        };
        if let Some(cached) = self.direct_lex_memo.entries.get(&key) {
            return cached.replay(control);
        }
        let recorder = control.map(|control| DirectLexRecorder {
            control,
            steps: RefCell::default(),
            refused: Cell::default(),
        });
        let widened = lexer::unified_direct_is_widened_portable(
            &self.language.lexer,
            key.mode,
            self.bytes(),
            key.pos,
            key.expected,
            recorder.as_ref().map(|record| record as &dyn Control),
        );
        let (steps, refused) = recorder.map_or_else(
            || (Vec::new(), false),
            |record| (record.steps.into_inner(), record.refused.get()),
        );
        if !refused && steps.len() <= DirectLexRecorder::MAX_STEPS && !self.refused() {
            self.direct_lex_memo
                .remember(key, DirectLexAnswer { widened, steps });
        }
        widened
    }

    pub(super) fn arbitrate_external_recovery(
        &mut self,
        state: StateId,
        entry: Buffered,
        phase: Phase,
    ) -> Option<Buffered> {
        self.covering_run(state, entry, phase, false)
    }

    pub(in crate::parse) fn completed_peer_run(
        &mut self,
        state: StateId,
        origin: PublicState,
        from: ProbeCursor,
        consumed: crate::parse::recovery::Observation,
    ) -> Option<crate::parse::recovery::Observation> {
        if !self.scanner_enabled
            || consumed.receiver == state
            || consumed.after.snapshot != from.snapshot
            || !self
                .language
                .table
                .actions(state, consumed.token.symbol)
                .is_empty()
        {
            return None;
        }
        let entry = self.lex(state, from)?;
        if entry.token != consumed.token
            || entry.after != consumed.after
            || entry.literal
            || !matches!(entry.acquisition, Acquisition::StateLexer(_))
        {
            return None;
        }
        let run = self.covering_run(state, entry, Phase::Recover, true)?;
        if self.local(run.token.start) != self.local(from.pos)
            || run.token.end <= entry.token.end
            || run.token.end != self.end_byte()
            || !matches!(
                self.language.table.actions(state, run.token.symbol),
                [Action::Reduce { .. }]
            )
        {
            return None;
        }
        let (token, after, acquisition) = self.classify_buffered(state, origin, false, run);
        let look = self.build_observation(state, from, token, after, acquisition, origin);
        look.substituted_tail(self.end_byte()).then_some(look)
    }

    fn covering_run(
        &mut self,
        state: StateId,
        entry: Buffered,
        phase: Phase,
        completed: bool,
    ) -> Option<Buffered> {
        let from = entry.from;
        let start = self.local(entry.token.start);
        let end = self.local(entry.token.end);
        let arb = self.recovery_external_arb(entry, start);
        let state_lexer = matches!(entry.acquisition, Acquisition::StateLexer(_));
        let can_cover =
            entry.after.snapshot == from.snapshot && self.terminal_head(Some(entry.token.symbol));
        let widened_portable = state_lexer
            && (self.control.is_some()
                || can_cover && arb != lexer::ExternalArb::PreferInternalDirect)
            && self.entry_is_widened_portable(&entry, start, end);
        if self.refused() {
            return None;
        }
        let policy_covers = match arb {
            lexer::ExternalArb::PreferExternalRun => {
                !self.use_unified_dfa() || !state_lexer || widened_portable
            }
            lexer::ExternalArb::LongestWins => widened_portable,
            lexer::ExternalArb::PreferInternalDirect => false,
        };
        let covering = can_cover && policy_covers;
        let projected = self.projected_control();
        if !scan::recovery_run_may_replace(
            &self.language.scanner,
            None,
            self.bytes(),
            start,
            end,
            covering,
            projected.as_ref().map(ProjectedControl::view),
        ) {
            return None;
        }
        let run = self.error_observation(from, true, Some(state), phase)?;
        let row = run.recovery_row?;
        let scanner = &self.language.scanner;
        let table = &self.language.table;
        let nominal = scan::recovery_run_symbol(scanner, row)?;
        let span_covers = run.after.snapshot == from.snapshot
            && run.token.start <= entry.token.start
            && run.token.end >= entry.token.end;
        if nominal != run.token.symbol
            && (!span_covers
                || !scanner.substituted_eof(row, run.token.symbol)
                || !(table.actions(state, run.token.symbol).is_empty()
                    || completed && covering && widened_portable))
        {
            return None;
        }
        if covering && span_covers {
            return Some(run);
        }
        let projected = self.projected_control();
        scan::recovery_run_may_replace(
            &self.language.scanner,
            Some(row),
            self.bytes(),
            start,
            end,
            false,
            projected.as_ref().map(ProjectedControl::view),
        )
        .then_some(run)
    }

    /// The public row can observe a keyword through a split execution row
    /// that reduces on the word or has a single completed handle at END.
    pub(super) fn public_keyword(
        &self,
        state: StateId,
        public: PublicState,
        token: Token,
    ) -> Option<Token> {
        let language = self.language;
        let word = language.lexer.word?;
        if token.symbol != word {
            return None;
        }
        let table = &language.table;
        let completed = match table.actions(state, word) {
            [Action::Reduce { .. }] => None,
            [] => match table.actions(state, END) {
                &[
                    reduction @ Action::Reduce {
                        child_count: 1.., ..
                    },
                ] => Some(reduction),
                _ => return None,
            },
            _ => return None,
        };
        let projected = self.projected_control();
        let symbol = lexer::keyword_for_word(
            &language.lexer,
            self.bytes(),
            self.local(token.start) as usize,
            self.local(token.end) as usize,
            projected.as_ref().map(ProjectedControl::view),
        )?;
        (language.public_states.transition(public, symbol) == PublicState::ERROR
            && table.actions(state, symbol).is_empty()
            && completed.is_none_or(|reduction| {
                let charge = |work| self.charge(Phase::Lex, token.start, work);
                table.eager_candidate(state, Some(&charge)) == Some(reduction)
            }))
        .then_some(Token { symbol, ..token })
    }

    pub(in crate::parse) fn hold_public_token(
        &mut self,
        state: StateId,
        public: PublicState,
        token: Token,
    ) -> Token {
        let Some(entry) = self
            .pending
            .filter(|entry| entry.token == token && entry.from.snapshot == entry.after.snapshot)
        else {
            return token;
        };
        if let Some(keyword) = self.public_keyword(state, public, token) {
            self.pending = Some(Buffered {
                token: keyword,
                ..entry.for_receiver(state)
            });
            return keyword;
        }
        let Some(long) = self.public_literal_extension(state, public, entry) else {
            return token;
        };
        self.pending_literal_prefix = Some((public, token.symbol));
        self.pending = Some(Buffered {
            token: long,
            after: ProbeCursor {
                pos: long.end,
                ..entry.after
            },
            ..entry.for_receiver(state)
        });
        long
    }

    /// The public row can observe both spellings through split execution
    /// states. The prefix must have a local reduction, so an admitted shift
    /// or a different lookahead can never lend its action.
    fn public_literal_extension(
        &self,
        state: StateId,
        public: PublicState,
        entry: Buffered,
    ) -> Option<Token> {
        let language = self.language;
        let token = entry.token;
        if !entry.literal
            || Some(token.symbol) == language.lexer.word
            || !self.terminal_head(Some(token.symbol))
            || !matches!(
                language.table.actions(state, token.symbol),
                [Action::Reduce { .. }]
            )
            || language.public_states.transition(public, token.symbol) != PublicState::ERROR
        {
            return None;
        }
        let projected = self.projected_control();
        let long = lexer::literal_extension(
            &language.lexer,
            self.bytes(),
            self.local(entry.from.pos),
            Token {
                start: self.local(token.start),
                end: self.local(token.end),
                ..token
            },
            projected.as_ref().map(ProjectedControl::view),
        )?;
        (self.terminal_head(Some(long.symbol))
            && language.public_states.transition(public, long.symbol) == PublicState::ERROR
            && language.table.actions(state, long.symbol).is_empty())
        .then(|| self.map_token(long))
    }

    /// Resolve the execution row and the reduction attached to a held lookahead.
    /// A speculative reader must supply its scanner cursor; the live driver
    /// already owns the pending observation.
    pub(in crate::parse) fn action_for(
        &self,
        state: StateId,
        public: PublicState,
        token: Token,
        after: Option<ProbeCursor>,
    ) -> Option<Action> {
        actions::action(self.language, state, token.symbol)
            .or_else(|| {
                let (owner, prefix) = self.pending_literal_prefix?;
                let entry = self.pending?;
                if owner != public
                    || entry.token != token
                    || entry.receiver?.get() - 1 != state
                    || after.is_some_and(|after| after != entry.after)
                {
                    return None;
                }
                match self.language.table.actions(state, prefix) {
                    [action @ Action::Reduce { .. }] => Some(*action),
                    _ => None,
                }
            })
            .or_else(|| self.public_keyword_reduction(state, public, token))
    }

    /// The currently observed keyword has a reduction in the public row.
    /// Use a local reduction on the word, or its completion at END.
    fn public_keyword_reduction(
        &self,
        state: StateId,
        public: PublicState,
        token: Token,
    ) -> Option<Action> {
        let language = self.language;
        let word = language.lexer.word?;
        if matches!(token.symbol, END | ERROR)
            || token.symbol == word
            || language.public_states.transition(public, token.symbol) != PublicState::ERROR
        {
            return None;
        }
        let action = actions::action(language, state, word)
            .or_else(|| actions::action(language, state, END))
            .filter(|action| matches!(action, Action::Reduce { .. }))?;
        let projected = self.projected_control();
        lexer::extracted_keyword(
            &language.lexer,
            self.bytes(),
            token.symbol,
            self.local(token.start) as usize,
            self.local(token.end) as usize,
            projected.as_ref().map(ProjectedControl::view),
        )
        .then_some(action)
    }

    pub(in crate::parse) fn quote_in_progress(&self, at: ProbeCursor) -> bool {
        self.buffers
            .snapshots
            .get(at.snapshot)
            .is_some_and(scan::ScanState::has_open_quote)
    }

    pub(in crate::parse) fn local_bracket_frame(&self, at: ProbeCursor) -> bool {
        self.buffers
            .snapshots
            .get(at.snapshot)
            .is_some_and(scan::ScanState::inside_layout_bracket)
    }

    fn observe_end_boundary(&mut self, state: StateId, entry: Buffered) -> Option<Buffered> {
        if !self.scanner_enabled {
            return Some(entry);
        }
        let entry = if entry.from.pos < entry.token.start {
            entry.for_receiver(state)
        } else {
            entry
        };
        if !self
            .language
            .table
            .actions(state, entry.token.symbol)
            .is_empty()
        {
            return Some(entry);
        }
        let scanned = self.scan_end_with_row(entry.from);
        if self.refused() {
            return None;
        }
        let Some((token, after, row)) = scanned else {
            return Some(entry);
        };
        Some(Buffered {
            token,
            after,
            acquisition: Acquisition::Scanner(row, None),
            ..entry.for_receiver(state)
        })
    }

    /// Observe a scanner-owned boundary at physical EOF from the held cursor.
    pub(in crate::parse) fn scan_end_boundary(
        &mut self,
        from: ProbeCursor,
    ) -> Option<(Token, ProbeCursor)> {
        self.scan_end_with_row(from)
            .map(|(token, after, _)| (token, after))
    }

    fn scan_end_with_row(
        &mut self,
        from: ProbeCursor,
    ) -> Option<(Token, ProbeCursor, Option<u32>)> {
        if !self.scanner_enabled {
            return None;
        }
        let local = self.local(from.pos);
        let before = self.buffers.snapshots.get(from.snapshot)?;
        let externals = self.language.table.external_valid.first()?.len();
        let projected = self.projected_control();
        let (token, after, row) = scan::scan_end_boundary(
            &self.language.scanner,
            before,
            externals,
            self.bytes(),
            local,
            self.origin(local),
            projected.as_ref().map(ProjectedControl::view),
        )?;
        if self.refused() {
            return None;
        }
        let token = self.map_token(token);
        let snapshot = self.intern(from.snapshot, after, from.pos)?;
        Some((
            token,
            ProbeCursor {
                snapshot,
                pos: token.end,
            },
            row,
        ))
    }

    pub(in crate::parse) fn acquire(
        &mut self,
        state: StateId,
        pos: u32,
        head: impl FnOnce() -> Option<SymbolId>,
    ) -> Option<Token> {
        if self.recovery_final_at == Some(pos) {
            return Some(Token {
                symbol: END,
                start: pos,
                end: pos,
            });
        }
        let modes = self.language.table.modes(state)?;
        let from = self.recovery_start(pos);
        let rechecks = self.rechecks(modes.0);
        let pending = self.pending.filter(|entry| {
            entry.from == from
                && self.pending_literal_prefix.is_none()
                && entry.modes == modes
                && entry
                    .receiver
                    .is_none_or(|receiver| receiver.get() - 1 == state)
        });
        if let Some(entry) = pending
            && self.pending_receiver.is_none()
            && (!rechecks
                || !self
                    .language
                    .table
                    .actions(state, entry.token.symbol)
                    .is_empty())
        {
            return Some(entry.token);
        }
        let head = rechecks.then(head).flatten();
        let receiver = self.terminal_head(head).then_some(state);
        if let Some(entry) = pending
            && self.pending_receiver == receiver
        {
            return Some(entry.token);
        }
        if !self.charge(Phase::Lex, pos, 1) {
            return None;
        }
        let entry = self.observe_head(state, from, head)?;
        self.pending = Some(entry);
        self.pending_literal_prefix = None;
        self.pending_receiver = receiver.filter(|_| {
            self.language
                .table
                .actions(state, entry.token.symbol)
                .is_empty()
        });
        Some(entry.token)
    }

    pub(super) fn literal_continues_offside(&self, state: StateId, mode: u16, start: u32) -> bool {
        let projected = self.projected_control();
        crate::lexer::next_token_with_control(
            &self.language.lexer,
            mode,
            self.bytes(),
            start,
            projected.as_ref().map(ProjectedControl::view),
        )
        .is_some_and(|token| {
            token.start == start
                && token.start < token.end
                && self.language.lexer.string_token_at(
                    token.symbol,
                    token.start as usize,
                    Work::new(projected.as_ref().map(ProjectedControl::view), Phase::Lex),
                )
                && !self.language.table.actions(state, token.symbol).is_empty()
        })
    }

    pub(in crate::parse) fn observe_at(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        phase: Phase,
    ) -> Option<(Token, ProbeCursor)> {
        let entry = self.observation(state, from, phase)?;
        Some((entry.token, entry.after))
    }

    /// A name's tag push belongs to the physical delimiter that introduced it.
    pub(in crate::parse) fn skipped_tag_opener(&self, symbol: SymbolId, skipped: Token) -> bool {
        let projected = self.projected_control();
        let work = Work::new(
            projected.as_ref().map(ProjectedControl::view),
            Phase::Recover,
        );
        let start = self.local(skipped.start) as usize;
        let Some(opener) = self.language.scanner.tag_name_opener(symbol, start, work) else {
            return false;
        };
        let end = self.local(skipped.end) as usize;
        self.charge(Phase::Recover, skipped.start, opener.len())
            && self.bytes().get(start..end) == Some(opener)
    }

    pub(super) fn observe_head(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        head: Option<SymbolId>,
    ) -> Option<Buffered> {
        let entry = self.observation(state, from, Phase::Recover)?;
        let first = state == self.language.table.start && from.pos == 0
            && self.language.lexer.word.is_none();
        let entry = if first || (self.terminal_head(head) && self.rechecks(entry.modes.0)) {
            self.observe_rejected(state, entry, first)
        } else {
            entry
        };
        (!self.refused()).then_some(entry)
    }

    fn rechecks(&self, mode: u16) -> bool {
        self.language
            .lexer
            .modes
            .get(usize::from(mode))
            .is_some_and(|mode| mode.recheck_rejected)
    }

    /// Preserve the failed receiver and checkpoint when a caller or entry row proves a boundary.
    pub(in crate::parse) fn hold_repeated_entry(
        &mut self,
        state: StateId,
        caller: Option<StateId>,
        previous: Token,
        held: Token,
    ) -> Option<Token> {
        let language = self.language;
        let start = language.table.start;
        let entry = self.pending.filter(|entry| {
            self.pending_literal_prefix.is_none()
                && entry.token == held
                && entry.from == self.recovery_start(previous.end)
                && entry.after.pos == held.end
                && entry.after.snapshot == entry.from.snapshot
        })?;
        if let Some(caller) = caller
            && Some(previous.symbol) == language.lexer.word
            && previous.start < previous.end
            && previous.end == held.start
            && held.end == self.end_byte()
            && entry.receiver.is_some_and(|r| r.get() - 1 == state)
            && entry
                .recovery_row
                .is_some_and(|row| language.scanner.substituted_eof(row, held.symbol))
            && let Some(direct) = self.caller_literal(state, caller, previous.symbol, entry)
        {
            self.pending = Some(Buffered {
                modes: entry.modes,
                ..direct.for_receiver(state)
            });
            return Some(direct.token);
        }

        if previous.end > held.start
            || previous.start >= previous.end
            || previous.symbol == held.symbol
            || !self.terminal_head(Some(previous.symbol))
            || !self.terminal_head(Some(held.symbol))
            || !language.table.actions(state, previous.symbol).is_empty()
            || !language.table.actions(state, held.symbol).is_empty()
            || !matches!(
                language.table.actions(start, previous.symbol),
                [Action::Shift { extra: false, .. }]
            )
        {
            return None;
        }
        let first = self.local(previous.start) as usize;
        let middle = self.local(held.start) as usize;
        let split = self.local(held.end) as usize;
        let prefix = self.bytes().get(middle..split)?;
        let end = first.checked_add(prefix.len())?;
        if prefix.is_empty()
            || end > self.local(previous.end) as usize
            || !self.charge(Phase::Recover, held.start, prefix.len())
            || self.bytes().get(first..end)? != prefix
        {
            return None;
        }
        let repeat = self.lex(start, entry.from).filter(|repeat| {
            repeat.token.symbol == previous.symbol
                && repeat.token.start == held.start
                && repeat.token.end > held.end
                && repeat.after.pos == repeat.token.end
                && repeat.after.snapshot == entry.from.snapshot
        })?;
        let projected = self.projected_control();
        let work = Work::new(
            projected.as_ref().map(ProjectedControl::view),
            Phase::Recover,
        );
        if !language.lexer.string_token_at(held.symbol, middle, work)
            || language.lexer.string_token_at(previous.symbol, first, work)
            || self.refused()
        {
            return None;
        }
        self.pending = Some(Buffered {
            token: repeat.token,
            after: repeat.after,
            recovery_row: None,
            ..entry.for_receiver(state)
        });
        Some(repeat.token)
    }

    fn caller_literal(
        &mut self,
        state: StateId,
        caller: StateId,
        word: SymbolId,
        entry: Buffered,
    ) -> Option<Buffered> {
        let table = &self.language.table;
        if !table.actions(state, entry.token.symbol).is_empty()
            || !matches!(
                table.actions(caller, word),
                [Action::Shift { state: to, extra: false }] if *to == state
            )
        {
            return None;
        }
        let direct = self.caller_literal_prefix(state, caller, entry.from, entry.token)?;
        matches!(
            table.actions(caller, direct.token.symbol),
            [Action::Shift { extra: false, .. }]
        )
        .then_some(direct)
    }

    fn caller_literal_prefix(
        &mut self,
        state: StateId,
        caller: StateId,
        from: ProbeCursor,
        held: Token,
    ) -> Option<Buffered> {
        if self.lex(state, from).is_some() || self.refused() {
            return None;
        }
        let direct = self.lex(caller, from)?;
        let token = direct.token;
        (direct.literal
            && matches!(direct.acquisition, Acquisition::StateLexer(_))
            && token.start == held.start
            && token.start < token.end
            && token.end < held.end
            && direct.after.snapshot == from.snapshot
            && direct.after.pos == token.end
            && self.language.table.actions(state, token.symbol).is_empty()
            && !self.refused())
        .then_some(direct)
    }

    pub(in crate::parse) fn completed_return_literal(
        &mut self,
        from: ProbeCursor,
        run: crate::parse::recovery::Observation,
        caller: StateId,
        unit: SymbolId,
    ) -> Option<crate::parse::recovery::Observation> {
        let table = &self.language.table;
        let state = run.receiver;
        let held = run.token;
        let &[
            Action::Shift {
                state: to,
                extra: false,
            },
        ] = table.actions(state, held.symbol)
        else {
            return None;
        };
        if held.start != from.pos
            || held.end != self.end_byte()
            || run.after.pos != held.end
            || run.after.snapshot != from.snapshot
            || table.goto(caller, unit) != Some(state)
            || !self.language.scanner.is_terminator(held.symbol)
        {
            return None;
        }
        let charge = |work| self.charge(Phase::Recover, from.pos, work);
        for (symbol, actions) in table.action_cells(state) {
            if !charge(actions.len() + 1)
                || (symbol != held.symbol
                    && !matches!(actions, [Action::Shift { state: next, extra: true }] if *next == state))
            {
                return None;
            }
        }
        let reduction @ Action::Reduce {
            production,
            child_count: 2,
        } = table.eager_candidate(to, Some(&charge))?
        else {
            return None;
        };
        let rule = self.language.productions.get(production as usize)?;
        let next = table.goto(caller, rule.lhs)?;
        let modes = table.modes(caller)?;
        if table.actions(to, END) != [reduction]
            || rule.rhs.as_ref() != [unit, held.symbol]
            || table.modes(to)? != modes
            || table.modes(next)? != modes
        {
            return None;
        }
        let direct = self.caller_literal_prefix(state, caller, from, held)?;
        let token = direct.token;
        if [caller, to, next]
            .into_iter()
            .any(|s| !table.actions(s, token.symbol).is_empty())
            || self.entry_is_widened_portable(
                &direct,
                self.local(token.start),
                self.local(token.end),
            )
            || self.refused()
        {
            return None;
        }
        Some(self.build_observation(
            state,
            from,
            token,
            direct.after,
            crate::parse::recovery::ObsOrigin::StateLexer(modes.0),
            run.origin,
        ))
    }

    /// When both readings are rejected, the error lexer can complete a
    /// repeated literal the receiver has just shifted. Every constituent must
    /// be the observed prefix, and both reads must preserve the checkpoint.
    pub(in crate::parse) fn complete_rejected_repetition(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        previous: SymbolId,
        held: Token,
        after: ProbeCursor,
    ) -> Option<ProbeToken> {
        let language = self.language;
        if held.start >= held.end
            || held.symbol == previous
            || after.snapshot != from.snapshot
            || !self.terminal_head(Some(held.symbol))
            || !self.terminal_head(Some(previous))
            || !language.table.actions(state, held.symbol).is_empty()
            || !language.table.actions(state, previous).is_empty()
        {
            return None;
        }
        let repeated = self.recovery_error(from, true, None)?;
        if repeated.token.symbol != previous
            || repeated.token.start != held.start
            || repeated.token.end <= held.end
            || repeated.after.snapshot != from.snapshot
        {
            return None;
        }
        let start = self.local(held.start) as usize;
        let split = self.local(held.end) as usize;
        let end = self.local(repeated.token.end) as usize;
        let prefix = self.bytes().get(start..split)?;
        let tail = self.bytes().get(split..end)?;
        if prefix.is_empty()
            || tail.is_empty()
            || !self.charge(Phase::Recover, held.start, end - start)
        {
            return None;
        }
        let parts = tail.chunks_exact(prefix.len());
        let projected = self.projected_control();
        let work = Work::new(
            projected.as_ref().map(ProjectedControl::view),
            Phase::Recover,
        );
        (parts.remainder().is_empty()
            && parts.into_iter().all(|part| part == prefix)
            && [held.symbol, previous]
                .into_iter()
                .all(|symbol| language.lexer.string_token_at(symbol, start, work))
            && !self.ordinary_prefix_receiver(held, end)?)
        .then_some(repeated)
    }

    /// An ordinary action and the mode's exact observation together own the
    /// short boundary. A borrowed token with no action supplies neither proof.
    #[allow(clippy::cast_possible_truncation)]
    fn ordinary_prefix_receiver(&self, held: Token, end: usize) -> Option<bool> {
        let language = self.language;
        let start = self.local(held.start);
        let split = self.local(held.end);
        let bytes = self.bytes().get(..end)?;
        let projected = self.projected_control();
        let control = projected.as_ref().map(ProjectedControl::view);
        for state in 0..language.table.state_count() as StateId {
            if !self.charge(Phase::Recover, held.start, 1) {
                return None;
            }
            if language.table.actions(state, held.symbol).is_empty() {
                continue;
            }
            let Some((mode, _)) = language.table.modes(state) else {
                continue;
            };
            let observed =
                lexer::next_token_with_control(&language.lexer, mode, bytes, start, control);
            if self.refused() {
                return None;
            }
            if observed
                == Some(Token {
                    start,
                    end: split,
                    ..held
                })
            {
                return Some(true);
            }
        }
        Some(false)
    }

    fn terminal_head(&self, head: Option<SymbolId>) -> bool {
        head.and_then(|symbol| self.language.symbol(symbol))
            .is_some_and(|symbol| symbol.role == SymbolRole::Terminal)
    }

    fn observe_rejected(&mut self, state: StateId, entry: Buffered, first: bool) -> Buffered {
        let language = self.language;
        let receiver = &language.lexer;
        let token = entry.token;
        if entry.error
            || token.start == token.end
            || matches!(token.symbol, END | ERROR)
            || Some(token.symbol) == receiver.word
            || !self.terminal_head(Some(token.symbol))
            || !language.table.actions(state, token.symbol).is_empty()
        {
            return entry;
        }
        let Some(other) = self.error_observation(entry.from, true, None, Phase::Recover) else {
            return entry;
        };
        let alternative = other.token;
        let longer_pattern = first && entry.literal && alternative.end > token.end;
        if first && (!matches!(entry.acquisition, Acquisition::StateLexer(_))
            || other.acquisition != Acquisition::ErrorLexer
            || !language.is_named(alternative.symbol)
            || other.literal || entry.after.snapshot != other.after.snapshot)
        {
            return entry;
        }
        if matches!(alternative.symbol, END | ERROR)
            || alternative.symbol == token.symbol
            || (!longer_pattern && other.after != entry.after)
            || alternative.start != token.start
            || (!longer_pattern && alternative.end != token.end)
            || !self.terminal_head(Some(alternative.symbol))
            || !language.table.actions(state, alternative.symbol).is_empty()
        {
            return entry;
        }
        // Guard G1: a misplaced frame-opening layout verdict never displaces
        // the state's own observation; the missing-token path owns this cursor.
        if self.misplaced_layout_recovery(state, &other) {
            return entry;
        }
        let keep_direct = if let Acquisition::StateLexer(mode) = entry.acquisition
            && !entry.literal
            && other.acquisition == Acquisition::ErrorLexer
            && Some(alternative.symbol) == receiver.word
        {
            // A genuine rival owns the tie. A widened subset has no independent spelling.
            !receiver
                .word_contains_pattern(
                    mode,
                    token.symbol,
                    token.start,
                    Work::new(self.control, Phase::Recover),
                )
                .is_ok_and(|contains| contains)
        } else {
            // The error program has no reservation context for competing literals.
            let projected = self.projected_control();
            let work = Work::new(
                projected.as_ref().map(ProjectedControl::view),
                Phase::Recover,
            );
            [token.symbol, alternative.symbol]
                .into_iter()
                .all(|symbol| {
                    receiver.string_token_at(symbol, self.local(token.start) as usize, work)
                })
        };
        if keep_direct {
            return entry;
        }
        Buffered {
            modes: entry.modes,
            error: false,
            ..other
        }
        .for_receiver(state)
    }
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used)]
mod external_recovery_arbitration_tests {
    use crate::control::{Invocation, Refusal, RefusalKind};
    use crate::dump::dump2;
    use crate::parse::parse_with_control;
    use crate::{
        CompileErrorKind, CompileLimits, Language, compile_grammar_json,
        compile_grammar_json_with_limits,
    };

    const GRAMMAR: &str = r##"{
        "name": "abstract_ext_recovery_arb",
        "word": "id",
        "extras": [{"type": "PATTERN", "value": "[ \\t]+"}],
        "externals": [
            {"type": "SYMBOL", "name": "rec"},
            {"type": "SYMBOL", "name": "_sep"}
        ],
        "rules": {
            "doc": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "STRING", "value": "aa"},
                            {"type": "SYMBOL", "name": "kind"}
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "STRING", "value": "bb"},
                            {"type": "STRING", "value": "="},
                            {"type": "SYMBOL", "name": "id"}
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "STRING", "value": "cc"},
                            {"type": "SYMBOL", "name": "rec"},
                            {"type": "STRING", "value": "#"}
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "STRING", "value": "dd"},
                            {"type": "SYMBOL", "name": "id"},
                            {"type": "STRING", "value": "!"}
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "SYMBOL", "name": "blk"},
                            {"type": "STRING", "value": "#"}
                        ]
                    }
                ]
            },
            "kind": {
                "type": "CHOICE",
                "members": [
                    {"type": "STRING", "value": "kw"},
                    {"type": "SYMBOL", "name": "id"}
                ]
            },
            "blk": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "STRING", "value": "{"},
                            {"type": "STRING", "value": "}"}
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "STRING", "value": "{"},
                            {
                                "type": "REPEAT1",
                                "content": {
                                    "type": "SEQ",
                                    "members": [
                                        {"type": "SYMBOL", "name": "member"},
                                        {"type": "SYMBOL", "name": "_sep"}
                                    ]
                                }
                            },
                            {"type": "STRING", "value": "}"}
                        ]
                    }
                ]
            },
            "member": {
                "type": "SEQ",
                "members": [
                    {"type": "STRING", "value": "v"},
                    {"type": "SYMBOL", "name": "id"},
                    {
                        "type": "CHOICE",
                        "members": [
                            {"type": "STRING", "value": "kw"},
                            {"type": "BLANK"}
                        ]
                    }
                ]
            },
            "id": {"type": "PATTERN", "value": "[a-z]+"}
        }
    }"##;

    const SCANNER: &str = r##"{
        "version": 1,
        "tokens": [
            {
                "external": "rec",
                "primitive": "until",
                "recovery": true,
                "eof_external": "_sep",
                "stops": ["#"]
            },
            {
                "external": "_sep",
                "primitive": "literal",
                "text": ";"
            },
            {
                "external": "_sep",
                "primitive": "terminator"
            }
        ]
    }"##;

    #[test]
    fn widened_portable_yields_to_recovery_run_while_controls_preserve_closers_and_direct_words() {
        let compiled = compile_grammar_json(GRAMMAR, Some(SCANNER)).expect("compile");
        let loaded = Language::from_bytes(&compiled.to_bytes()).expect("roundtrip");

        for sample in [&b"aa = tail#"[..], &b"{ v x }#"[..], &b"dd } x!"[..]] {
            let d1 = dump2(
                &parse_with_control(&compiled, sample, &[], None, &Invocation::unlimited())
                    .expect("compiled parse"),
            );
            let d2 = dump2(
                &parse_with_control(&loaded, sample, &[], None, &Invocation::unlimited())
                    .expect("loaded parse"),
            );
            assert_eq!(d1, d2, "compiled vs reloaded mismatch for {sample:?}");
        }

        // Positive: widened `=` in keyword+word mode yields to `rec` (stopped at delimiter).
        let stop_dump = dump2(
            &parse_with_control(&loaded, b"aa = tail#", &[], None, &Invocation::unlimited())
                .expect("stop parse"),
        );
        assert!(stop_dump.contains("\trec\t"), "{stop_dump}");
        assert!(!stop_dump.contains("\t=\t"), "{stop_dump}");

        // Negative control 1: terminator-certified `}` under PreferExternalRun is preserved.
        let closer_dump = dump2(
            &parse_with_control(&loaded, b"{ v x }#", &[], None, &Invocation::unlimited())
                .expect("closer parse"),
        );
        assert!(closer_dump.contains("\t}\t"), "{closer_dump}");
        assert!(!closer_dump.contains("\trec\t"), "{closer_dump}");

        // Negative control 2: pure word mode (!has_keywords && word_allowed) preserves widened `}`.
        let pure_word_dump = dump2(
            &parse_with_control(&loaded, b"dd } x!", &[], None, &Invocation::unlimited())
                .expect("pure word parse"),
        );
        assert!(pure_word_dump.contains("\t}\t"), "{pure_word_dump}");
        assert!(!pure_word_dump.contains("\trec\t"), "{pure_word_dump}");

        // Fuel / budget refusal controls.
        let low_fuel = Invocation::new(1);
        assert!(matches!(
            parse_with_control(&loaded, b"aa = tail#", &[], None, &low_fuel),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        let tight = CompileLimits {
            max_work: 1,
            ..CompileLimits::default()
        };
        assert!(matches!(
            compile_grammar_json_with_limits(GRAMMAR, Some(SCANNER), tight),
            Err(err) if matches!(err.kind, CompileErrorKind::Resource)
        ));
    }
}
