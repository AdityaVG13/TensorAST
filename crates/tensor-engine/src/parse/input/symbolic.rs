//! Canonical symbolic observation for the recovery machine (`parse/recovery/`).
//! Separates symbolic recovery lookahead helpers from `receiver.rs`.

use super::receiver::{Acquisition, Buffered};
use super::{Input, ProbeCursor, ProbeToken};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, SymbolId, SymbolRole};
use crate::lexer::Token;
use crate::parse::provenance::ObservedToken;
use crate::parse::recovery::{ObsOrigin, Observation};
use crate::states::PublicState;
use crate::table::{Action, StateId};

impl Input<'_, '_, '_> {
    /// Wrap the driver's already-observed failing lookahead as a canonical `Observation`
    /// without re-lexing it in a fallback/error mode.
    pub(in crate::parse) fn seed_observation(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        actual: ObservedToken,
    ) -> Result<Option<Observation>, Refusal> {
        let work = Work::new(self.control, Phase::Recover);
        work.require(from.pos as usize, 1)?;
        let token = actual.token;
        let after = self
            .recovery_known(from)
            .filter(|probe| probe.token == token)
            .map(|probe| probe.after)
            .or_else(|| self.begin_probe(token.end));
        work.require_checkpoint(from.pos as usize)?;
        let Some(after) = after else {
            return Ok(None);
        };
        self.seed_observation_with_after(state, from, token, after, actual.origin)
    }

    /// Wrap an already-probed deferred lookahead (`ProbeToken`) as a canonical `Observation`.
    pub(in crate::parse) fn seed_probe_observation(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        probe: ProbeToken,
        origin: PublicState,
    ) -> Result<Option<Observation>, Refusal> {
        self.seed_observation_with_after(state, from, probe.token, probe.after, origin)
    }

    fn seed_observation_with_after(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        token: Token,
        after: ProbeCursor,
        origin: PublicState,
    ) -> Result<Option<Observation>, Refusal> {
        let work = Work::new(self.control, Phase::Recover);
        work.require(from.pos as usize, 1)?;
        let local = self.local(token.start) as usize;
        let provenance = if token.symbol == END && token.end == self.end_byte() {
            if self.included.is_some() {
                ObsOrigin::RangeBoundary
            } else {
                ObsOrigin::PhysicalEof
            }
        } else if self.bytes().get(local) == Some(&0) && token.start != token.end {
            ObsOrigin::SourceNul
        } else if token.symbol == ERROR {
            ObsOrigin::UnrecognizedRun
        } else if after.snapshot != from.snapshot || token.start == token.end {
            ObsOrigin::ExternalScanner {
                row: None,
                mask_id: None,
                zero_width: token.start == token.end,
                eof_substituted: false,
            }
        } else if let Some((mode, _)) = self.language.table.modes(state) {
            ObsOrigin::StateLexer(mode)
        } else {
            ObsOrigin::ErrorLexer
        };
        work.require_checkpoint(from.pos as usize)?;
        Ok(Some(self.build_observation(
            state,
            from,
            token,
            after,
            provenance,
            origin,
        )))
    }

    /// Construct an `Observation` with its matching `keyword_fallback`.
    pub(in crate::parse) fn build_observation(
        &self,
        state: StateId,
        from: ProbeCursor,
        token: Token,
        after: ProbeCursor,
        provenance: ObsOrigin,
        origin: PublicState,
    ) -> Observation {
        let keyword_fallback = (from.snapshot == after.snapshot
            && matches!(provenance, ObsOrigin::StateLexer(_) | ObsOrigin::ErrorLexer))
        .then(|| {
            let fallback = self.fallback_word(state, token);
            (fallback != token).then_some(fallback)
        })
        .flatten();
        Observation {
            token,
            after,
            provenance,
            origin,
            receiver: state,
            keyword_fallback,
        }
    }

    /// Canonical Layer-1 observation for both `Normal` (`in_error = false`) and `ErrorMode`
    /// (`in_error = true`) recovery heads.
    pub(in crate::parse) fn symbolic_observation(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        head: Option<SymbolId>,
        origin: PublicState,
        in_error: bool,
    ) -> Result<Option<Observation>, Refusal> {
        let work = Work::new(self.control, Phase::Recover);
        work.require(from.pos as usize, 1)?;
        let (token, after, provenance) = if in_error {
            self.symbolic_error_observation(state, from, work)?
        } else {
            let entry = self
                .start_caching()
                .and_then(|()| self.observe_head(state, from, head));
            if let Some(entry) = entry {
                self.classify_buffered(state, origin, false, entry)
            } else {
                work.require_checkpoint(from.pos as usize)?;
                if let Some(entry) =
                    self.error_observation(from, true, Some(state), Phase::Recover)
                    && (entry.token.symbol == END || entry.token.end >= from.pos)
                {
                    let (raw_token, after, provenance) =
                        self.classify_buffered(state, origin, true, entry);
                    let token = self.fallback_word(state, raw_token);
                    work.require_checkpoint(from.pos as usize)?;
                    (token, after, provenance)
                } else {
                    work.require_checkpoint(from.pos as usize)?;
                    self.symbolic_error_observation(state, from, work)?
                }
            }
        };
        if token.symbol == ERROR && token.start == token.end {
            return Ok(None);
        }
        work.require_checkpoint(from.pos as usize)?;
        Ok(Some(self.build_observation(
            state,
            from,
            token,
            after,
            provenance,
            origin,
        )))
    }

    pub(super) fn classify_buffered(
        &self,
        state: StateId,
        origin: PublicState,
        in_error: bool,
        entry: Buffered,
    ) -> (Token, ProbeCursor, ObsOrigin) {
        let token = if !in_error && entry.from.snapshot == entry.after.snapshot {
            self.public_keyword(state, origin, entry.token)
                .unwrap_or(entry.token)
        } else {
            entry.token
        };
        let local = self.local(token.start) as usize;
        let provenance = if token.symbol == END && token.end == self.end_byte() {
            if self.included.is_some() {
                ObsOrigin::RangeBoundary
            } else {
                ObsOrigin::PhysicalEof
            }
        } else if self.bytes().get(local) == Some(&0) && token.start != token.end {
            ObsOrigin::SourceNul
        } else {
            match entry.acquisition {
                Acquisition::StateLexer(mode) => ObsOrigin::StateLexer(mode),
                Acquisition::ErrorLexer => ObsOrigin::ErrorLexer,
                Acquisition::Scanner(row, mask_id) => ObsOrigin::ExternalScanner {
                    row,
                    mask_id,
                    zero_width: token.start == token.end,
                    eof_substituted: row.is_some_and(|row| {
                        self.language.scanner.substituted_eof(row, token.symbol)
                    }),
                },
            }
        };
        (token, entry.after, provenance)
    }

    /// Exact 5-step `ErrorMode` observation cascade (matching `recover_tokens::read_from`):
    /// 1. `recovery_known(from)`
    /// 2. `error_observation(from, !shifts_quote, ending.then_some(state))`
    /// 3. `restart_candidate(state, from)` for state/external/extra/named tokens (e.g. Bash `))`)
    /// 4. `recovery_word(from)`
    /// 5. Physical EOF (`scan_end_boundary` / `END`), early scanner exhaustion, or coalesced `ERROR`
    #[allow(clippy::too_many_lines)]
    fn symbolic_error_observation(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        work: Work<'_>,
    ) -> Result<(Token, ProbeCursor, ObsOrigin), Refusal> {
        let _ = self.start_caching();
        work.require_checkpoint(from.pos as usize)?;

        let skipped = self.separator_end(from.pos);
        work.require_checkpoint(from.pos as usize)?;
        let after_sep = if skipped > from.pos {
            ProbeCursor {
                pos: skipped,
                snapshot: from.snapshot,
            }
        } else {
            from
        };

        // 1. Previously cached observation at this cursor (before or after separators).
        let known = self.recovery_known(from).or_else(|| {
            (after_sep.pos != from.pos)
                .then(|| self.recovery_known(after_sep))
                .flatten()
        });
        if let Some(probe) = known
            && (probe.token.end > after_sep.pos
                || self.opens_heredoc(from, probe.after)
                || (probe.token.symbol != END
                    && probe.token.end > from.pos
                    && probe.token.end > probe.token.start))
        {
            return Ok((probe.token, probe.after, ObsOrigin::ErrorLexer));
        }
        work.require_checkpoint(from.pos as usize)?;

        // 2. Error-mode lexer + external scanner (never short-circuit on `END`, matching
        //    `recover_tokens.rs:319-340` so state/scanner `recovery_token` still observes
        //    layout tokens like YAML `_bl` at line breaks before EOF fallback).
        let ending = after_sep.pos >= self.end_byte();
        let quote_content = !self.state_shifts_quote(state, from.pos)?;
        if let Some(entry) = self.error_observation_with_mode(
            from,
            quote_content,
            ending.then_some(state),
            Some(state),
            Phase::Recover,
        )
            && entry.token.symbol != END
        {
            let layout_progress = entry.after.snapshot != from.snapshot
                && if ending {
                    self.language
                        .scanner
                        .is_layout_continuation(entry.token.symbol)
                } else {
                    self.language.scanner.is_layout(entry.token.symbol)
                };
            if entry.token.end > from.pos
                || layout_progress
                || self.opens_heredoc(from, entry.after)
            {
                return Ok(self.classify_buffered(state, PublicState::default(), true, entry));
            }
        }
        work.require_checkpoint(from.pos as usize)?;

        // 3. State's own lexer + external scanner (catches context-sensitive multi-char/external
        //    tokens like Bash `))` and YAML `_bl` that the generic error lexer declines).
        if let Some(observed) = self.state_recovery_observation(state, from, true, work)? {
            return Ok(observed);
        }

        // 4. Fallback word token, promoted to its public named terminal when the failed
        //    state admits quotes (`recover_tokens.rs:408-409, 585-640`).
        if let Some(probe) = self.recovery_word(after_sep)
            && probe.token.end > after_sep.pos
        {
            let (tok, after) = self.promote_public_word(state, after_sep, probe.token, probe.after, work)?;
            return Ok((tok, after, ObsOrigin::ErrorLexer));
        }
        work.require_checkpoint(from.pos as usize)?;

        // 5. EOF, scanner exhaustion, or coalesced unrecognized run.
        self.symbolic_eof_or_unknown(state, from, work)
    }

    pub(in crate::parse) fn can_resume_observation(
        &self,
        before: Option<Observation>,
        after: Option<Observation>,
    ) -> bool {
        match (before.map(|l| l.provenance), after.map(|l| l.provenance)) {
            (
                Some(ObsOrigin::UnrecognizedRun),
                Some(ObsOrigin::ExternalScanner { row: Some(row), .. }),
            ) => self.language.scanner.permits_error_restart(row),
            _ => true,
        }
    }

    pub(in crate::parse) fn restart_after_literal(
        &mut self,
        state: StateId,
        cursor: ProbeCursor,
        skipped: (u32, u32),
        open: Observation,
    ) -> Option<Observation> {
        let table = &self.language.table;
        let actions = |symbol| table.actions(state, symbol);
        if !self.opens_heredoc(cursor, open.after) || !actions(open.token.symbol).is_empty() {
            return None;
        }
        let prior = self.internal_error_literal(ProbeCursor {
            pos: skipped.0,
            ..cursor
        })?;
        if (prior.token.start, prior.token.end) != skipped
            || !actions(prior.token.symbol).is_empty()
        {
            return None;
        }
        let anchor = self.internal_restart_step(state, cursor)?;
        if !anchor.literal || anchor.token.start != open.token.start {
            return None;
        }
        let &[
            Action::Shift {
                state: target,
                extra: false,
            },
        ] = actions(anchor.token.symbol)
        else {
            return None;
        };
        self.internal_restart_step(target, anchor.after)?;
        let (token, after, provenance) = self.classify_buffered(state, open.origin, true, anchor);
        Some(self.build_observation(state, cursor, token, after, provenance, open.origin))
    }

    fn internal_restart_step(&mut self, state: StateId, cursor: ProbeCursor) -> Option<Buffered> {
        let mut entry = self.restart_candidate(state, cursor)?;
        loop {
            let token = entry.token;
            if !matches!(entry.acquisition, Acquisition::StateLexer(_))
                || entry.after.snapshot != cursor.snapshot
            {
                return None;
            }
            match self.language.table.actions(state, token.symbol) {
                [
                    Action::Shift {
                        state: to,
                        extra: true,
                    },
                ] if *to == state
                    && token.start < token.end
                    && !self.language.is_visible(token.symbol) =>
                {
                    entry = self.restart_candidate(state, entry.after)?;
                }
                [Action::Shift { extra: false, .. } | Action::Reduce { .. } | Action::Accept]
                    if token.start < token.end
                        || token.symbol == END && token.end == self.end_byte() =>
                {
                    return Some(entry);
                }
                _ => return None,
            }
        }
    }

    fn restart_candidate(&mut self, state: StateId, from: ProbeCursor) -> Option<Buffered> {
        self.start_caching()?;
        let entry = self.lex(state, from)?;
        if let Acquisition::Scanner(Some(row), _) = entry.acquisition
            && !self.language.scanner.permits_error_restart(row)
        {
            return None;
        }
        Some(entry)
    }

    /// Probe the state's own lexer and external scanner for a resumable
    /// or context-sensitive recovery token starting after separators from `from`.
    pub(in crate::parse) fn state_recovery_observation(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        allow_named_skip: bool,
        work: Work<'_>,
    ) -> Result<Option<(Token, ProbeCursor, ObsOrigin)>, Refusal> {
        let skipped = self.separator_end(from.pos);
        work.require_checkpoint(from.pos as usize)?;
        if let Some(probe) = self.restart_candidate(state, from) {
            let token = probe.token;
            let extra = matches!(
                self.language.table.actions(state, token.symbol),
                [Action::Shift { state: target, extra: true }] if *target == state
            );
            let external = self
                .language
                .symbol(token.symbol)
                .is_some_and(|s| s.role == SymbolRole::External);
            let act_some = !self.language.table.actions(state, token.symbol).is_empty();
            let fragment = self
                .language
                .scanner
                .recovery_fragment(token.symbol, None, 0);
            let is_quote = self
                .language
                .recovery_index(work, from.pos as usize)?
                .is_quote_terminal(token.symbol);
            let literal = self.language.is_visible(token.symbol)
                && self
                    .language
                    .symbol(token.symbol)
                    .is_some_and(|info| !info.named);
            let is_word = Some(token.symbol) == self.language.lexer.word;
            let named_skip = !act_some
                && self.language.is_visible(token.symbol)
                && self
                    .language
                    .symbol(token.symbol)
                    .is_some_and(|info| info.named)
                && !is_quote
                && !fragment;
            let resume =
                extra || (external && !fragment) || is_word || named_skip || (literal && !is_quote);
            if token.end > skipped
                && !fragment
                && resume
                && (extra || external || act_some || (allow_named_skip && named_skip))
            {
                let provenance = if external || probe.after.snapshot != from.snapshot {
                    ObsOrigin::ExternalScanner {
                        row: None,
                        mask_id: None,
                        zero_width: false,
                        eof_substituted: false,
                    }
                } else if let Some((mode, _)) = self.language.table.modes(state) {
                    ObsOrigin::StateLexer(mode)
                } else {
                    ObsOrigin::ErrorLexer
                };
                return Ok(Some((token, probe.after, provenance)));
            }
        }
        work.require_checkpoint(from.pos as usize)?;
        Ok(None)
    }

    fn promote_public_word(
        &mut self,
        failed: StateId,
        from: ProbeCursor,
        token: Token,
        after: ProbeCursor,
        work: Work<'_>,
    ) -> Result<(Token, ProbeCursor), Refusal> {
        if !self.state_shifts_quote(failed, from.pos)? {
            return Ok((token, after));
        }
        let index = self.language.recovery_index(work, from.pos as usize)?;
        let origin = self.recovery_start(from.pos);
        work.require_checkpoint(from.pos as usize)?;
        let Some(probe) = self.recovery_token(0, origin) else {
            work.require_checkpoint(from.pos as usize)?;
            return Ok((token, after));
        };
        work.require_checkpoint(from.pos as usize)?;
        if probe.token.start == token.start
            && probe.token.end == token.end
            && self.language.is_visible(probe.token.symbol)
            && self.language.is_named(probe.token.symbol)
            && !index.is_quote_terminal(probe.token.symbol)
            && !self
                .language
                .scanner
                .recovery_fragment(probe.token.symbol, None, 0)
            && !self.language.lexer.string_token(probe.token.symbol)
        {
            Ok((
                probe.token,
                ProbeCursor {
                    pos: probe.token.end,
                    snapshot: origin.snapshot,
                },
            ))
        } else {
            Ok((token, after))
        }
    }

    fn keep_error_token(&self, state: StateId, token: Token, work: Work<'_>) -> Result<bool, Refusal> {
        if token.end <= token.start {
            return Ok(false);
        }
        let index = self.language.recovery_index(work, token.start as usize)?;
        if index.is_quote_terminal(token.symbol)
            || crate::parse::actions::action(self.language, state, token.symbol).is_some()
            || Some(token.symbol) == self.language.lexer.word
        {
            return Ok(true);
        }
        Ok(self.language.symbol(token.symbol).is_some_and(|info| {
            info.role == SymbolRole::External
                || (info.role == SymbolRole::Terminal
                    && (!info.named || self.language.is_visible(token.symbol)))
        }))
    }

    fn state_shifts_quote(&self, state: StateId, pos: u32) -> Result<bool, Refusal> {
        let work = Work::new(self.control, Phase::Recover);
        let index = self.language.recovery_index(work, pos as usize)?;
        for (symbol, _) in self.language.table.action_cells(state) {
            work.require(pos as usize, 1)?;
            if index.is_quote_terminal(symbol)
                && crate::parse::actions::action(self.language, state, symbol).is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn can_end_unknown_run(
        &mut self,
        state: StateId,
        cursor: ProbeCursor,
        quote_content: bool,
        work: Work<'_>,
    ) -> Result<bool, Refusal> {
        let has_error_tok = match self.error_observation_with_mode(
            cursor,
            quote_content,
            None,
            Some(state),
            Phase::Recover,
        ) {
            Some(e) if e.token.symbol != END => self.keep_error_token(state, e.token, work)?,
            _ => false,
        };
        let has_word = !has_error_tok
            && self
                .recovery_word(cursor)
                .is_some_and(|p| p.token.end > cursor.pos);
        let has_rec_tok = !has_error_tok
            && !has_word
            && self.restart_candidate(state, cursor).is_some_and(|p| {
                let sym = p.token.symbol;
                sym != END
                    && p.token.end > cursor.pos
                    && !self.language.scanner.recovery_fragment(sym, None, 0)
                    && match crate::parse::actions::action(self.language, state, sym) {
                        Some(Action::Shift { extra: true, .. }) => true,
                        Some(_) => {
                            Some(sym) == self.language.lexer.word
                                || (self.language.is_visible(sym)
                                    && self.language.symbol(sym).is_some_and(|s| !s.named))
                                || self
                                    .language
                                    .symbol(sym)
                                    .is_some_and(|s| s.role == SymbolRole::External)
                        }
                        None => self
                            .language
                            .symbol(sym)
                            .is_some_and(|s| s.role == SymbolRole::External),
                    }
            });
        Ok(has_error_tok || has_word || has_rec_tok)
    }

    fn unknown_run_end(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        mut end: u32,
        work: Work<'_>,
    ) -> Result<u32, Refusal> {
        // Coalesce consecutive unrecognized bytes into one ERROR leaf, stopping only at a
        // genuine recognized token or physical EOF (matching `recover_tokens::read_from`).
        let end_byte = self.end_byte();
        let quote_content = !self.state_shifts_quote(state, from.pos)?;
        loop {
            work.require(end as usize, 1)?;
            let next = self.separator_end(end);
            work.require_checkpoint(end as usize)?;
            if next > end {
                let before_padding = ProbeCursor { pos: end, ..from };
                if self.can_end_unknown_run(state, before_padding, quote_content, work)? {
                    break;
                }
                work.require_checkpoint(end as usize)?;
            }
            if next >= end_byte {
                break;
            }
            let cursor = ProbeCursor { pos: next, ..from };
            if self.can_end_unknown_run(state, cursor, quote_content, work)? {
                end = next;
                break;
            }
            work.require_checkpoint(next as usize)?;
            let advanced = self.advance_unknown(next);
            if advanced <= next {
                break;
            }
            end = advanced;
        }
        work.require_checkpoint(end as usize)?;
        Ok(end)
    }

    fn symbolic_eof_or_unknown(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        work: Work<'_>,
    ) -> Result<(Token, ProbeCursor, ObsOrigin), Refusal> {
        let skipped = self.separator_end(from.pos);
        work.require_checkpoint(from.pos as usize)?;
        let end_byte = self.end_byte();
        if skipped >= end_byte {
            if let Some((token, after)) = self.scan_end_boundary(from)
                && self.closes_scanner_scope(from, after)
            {
                return Ok((
                    token,
                    after,
                    ObsOrigin::ExternalScanner {
                        row: None,
                        mask_id: None,
                        zero_width: token.start == token.end,
                        eof_substituted: true,
                    },
                ));
            }
            work.require_checkpoint(from.pos as usize)?;
            let provenance = if self.included.is_some() {
                ObsOrigin::RangeBoundary
            } else {
                ObsOrigin::PhysicalEof
            };
            return Ok((
                Token {
                    symbol: END,
                    start: end_byte,
                    end: end_byte,
                },
                ProbeCursor {
                    pos: end_byte,
                    ..from
                },
                provenance,
            ));
        }
        if skipped == from.pos
            && self.scanner_recovery_boundary(state, skipped)
            && self.scanner_requested(state, from.pos) == Some(true)
        {
            work.require_checkpoint(from.pos as usize)?;
            return Ok((
                Token {
                    symbol: END,
                    start: from.pos,
                    end: from.pos,
                },
                from,
                ObsOrigin::ExternalScanner {
                    row: None,
                    mask_id: None,
                    zero_width: true,
                    eof_substituted: true,
                },
            ));
        }
        let end = self.advance_unknown(skipped);
        work.require_checkpoint(skipped as usize)?;
        if end <= skipped {
            return Ok((
                Token {
                    symbol: ERROR,
                    start: skipped,
                    end: skipped,
                },
                from,
                ObsOrigin::UnrecognizedRun,
            ));
        }
        let end = self.unknown_run_end(state, from, end, work)?;
        let local = self.local(skipped);
        let start = self.original(local, true);
        let provenance = if self.bytes().get(local as usize) == Some(&0) {
            ObsOrigin::SourceNul
        } else {
            ObsOrigin::UnrecognizedRun
        };
        Ok((
            Token {
                symbol: ERROR,
                start,
                end,
            },
            ProbeCursor { pos: end, ..from },
            provenance,
        ))
    }

    /// True when `state` accepts an external scanner alias of `held` at `from` with identical
    /// byte span, scanner checkpoint, and public symbol (e.g., Bash `))` vs `)`).
    pub(in crate::parse) fn accepts_scanned_alias(
        &mut self,
        state: StateId,
        from: ProbeCursor,
        held: Token,
        after: ProbeCursor,
    ) -> Result<bool, Refusal> {
        let work = Work::new(self.control, Phase::Recover);
        work.require(from.pos as usize, 1)?;
        if held.start == held.end || after.snapshot != from.snapshot {
            return Ok(false);
        }
        let Some(observed) = self.observe_at(state, from, Phase::Recover) else {
            work.require_checkpoint(from.pos as usize)?;
            return Ok(false);
        };
        work.require_checkpoint(from.pos as usize)?;
        let (token, obs_after) = observed;
        Ok(obs_after == after
            && (token.start, token.end) == (held.start, held.end)
            && self.language.public_symbol(token.symbol) == self.language.public_symbol(held.symbol)
            && self
                .language
                .symbol(token.symbol)
                .is_some_and(|info| info.role == SymbolRole::External)
            && matches!(
                self.language.table.actions(state, token.symbol),
                [Action::Shift { extra: false, .. }]
            ))
    }

    /// True when an already-shifted zero-width layout close owns lexical exhaustion at `at`
    /// (`input/receiver.rs::exhausted_layout_end`), without depending on legacy `recover_search::State`.
    pub(in crate::parse) fn is_exhausted_layout_end(
        &self,
        state: StateId,
        symbol: SymbolId,
        extra: bool,
        has_error: bool,
        span: (u32, u32),
        at: ProbeCursor,
    ) -> bool {
        span.0 == at.pos
            && span.1 == at.pos
            && !extra
            && !has_error
            && self.scanner_owns_recovery()
            && self.language.scanner.is_layout_continuation(symbol)
            && self.language.table.actions(state, END).is_empty()
            && self.charge(Phase::Recover, at.pos, 1)
            && self
                .bytes()
                .get(self.local(at.pos) as usize)
                .is_some_and(|byte| matches!(byte, b'\n' | b'\r'))
    }
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::panic)]
mod substituted_run_tests {
    use super::*;
    use crate::control::{Invocation, RefusalKind};
    use crate::parse::parse_with_control;
    use crate::{
        CompileErrorKind, CompileLimits, Language, compile_grammar_json,
        compile_grammar_json_with_limits,
    };

    const GRAMMAR: &str = r#"{
        "name":"abstract_substituted_run",
        "externals":[{"type":"SYMBOL","name":"q"},{"type":"SYMBOL","name":"s"}],
        "rules":{"root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"STRING","value":"u"},{"type":"STRING","value":"h"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"v"},{"type":"SYMBOL","name":"s"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"w"},{"type":"SYMBOL","name":"q"}]},
            {"type":"STRING","value":"!"}
        ]}}
    }"#;

    const SCANNER: &str = r#"{"version":1,"tokens":[
        {"external":"q","primitive":"until","stops":["!^#"],"eof_external":"s","recovery":true},
        {"external":"s","primitive":"literal","text":"~"}
    ]}"#;

    #[test]
    fn substituted_run_cannot_be_shifted_by_the_rejecting_receiver() {
        let compiled = compile_grammar_json(GRAMMAR, Some(SCANNER)).expect("compile");
        let loaded = Language::from_bytes(&compiled.to_bytes()).expect("load");
        for language in [&compiled, &loaded] {
            for (source, substituted, replaces) in [
                (&b"u!^h"[..], true, true),
                (&b"v!^h"[..], true, false),
                (&b"v!^h!^#"[..], false, true),
            ] {
                let mut input =
                    Input::with_ranges_and_control(language, source, &[], None).expect("input");
                let start = language.table.start();
                let prefix = input
                    .recovery_token(start, input.recovery_start(0))
                    .expect("prefix");
                let [Action::Shift { state, .. }] =
                    language.table.actions(start, prefix.token.symbol)
                else {
                    panic!("expected prefix shift");
                };
                let raw = input.lex(start, prefix.after).expect("literal");
                let modes = language.table.modes(*state).expect("receiver modes");
                let entry = Buffered { modes, ..raw };
                assert_eq!((entry.token.start, entry.token.end), (1, 2));
                assert_eq!(language.table.actions(*state, entry.token.symbol), []);

                let run = input
                    .error_observation(prefix.after, true, Some(*state), Phase::Recover)
                    .expect("recovery run");
                assert_eq!((run.token.start, run.token.end), (1, 4));
                assert_eq!(
                    language
                        .scanner
                        .substituted_eof(run.recovery_row.expect("row"), run.token.symbol),
                    substituted
                );
                assert_eq!(
                    language.table.actions(*state, run.token.symbol).is_empty(),
                    replaces
                );
                let actual = input.arbitrate_external_recovery(*state, entry, Phase::Recover);
                assert_eq!(actual.map(|e| e.token), replaces.then_some(run.token));
            }
        }

        assert!(matches!(
            parse_with_control(&loaded, b"u!^h", &[], None, &Invocation::new(1)),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        let limits = CompileLimits {
            max_work: 1,
            ..CompileLimits::default()
        };
        assert!(matches!(
            compile_grammar_json_with_limits(GRAMMAR, Some(SCANNER), limits),
            Err(err) if matches!(err.kind, CompileErrorKind::Resource)
        ));
    }
}
