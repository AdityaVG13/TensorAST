//! Shared external tokens, described by data rather than language hooks.
//!
//! `scanner.json` version 1 binds every external name to one primitive. The
//! configured order is significant (or `selection: "longest"`); invalid tokens
//! never run. Failure is transactional. The caller caches a successful token
//! through reductions and commits its scanner snapshot only on shift.
//! See `INVENTORY.md` for specification/oracle provenance and remaining limits.

mod borrow;
#[cfg(feature = "compiler")]
mod config;
mod delimited;
mod families;
mod geometry;
mod guard;
mod heads;
pub(crate) mod langfile;
mod layout;
mod lexical;
mod markup;
mod model;
pub(crate) mod reuse;
mod runs;
mod stack;

use crate::control::Work;
use crate::language::SymbolId;
use crate::lexer::Token;

/// The scanner's data model lives in its own file; this module owns the scan
/// loop. The public re-export and the private glob keep every existing path
/// (`scan::Entry`, `scan::Primitive`, the public
/// `ScannerConfig`/`ScanState`) exactly where it was.
use families::{Heredoc, Region};
use model::{
    BlockPhase, CommentPair, Context, Delimiter, Effect, Entry, Frame, Guard, HeredocPhase,
    HoldAction, Indent, LayoutAction, LineBoundary, Lookahead, Matched, Phase, Position,
    Primitive, QuoteFrame, Quotes, Relation, Skip, Span, StackOp, TagAction, Tags,
};
pub use model::{PositionOrigin, ScanState, ScannerConfig};

/// Frames per scanner stack. The reference keeps an external scanner's whole
/// state in a 1024-byte serialization buffer and every frame costs at least one
/// byte there, so no reference scanner nests deeper; a fixed smaller bound
/// would refuse input the reference accepts.
const DEPTH: usize = 1024;

impl ScannerConfig {
    pub(crate) fn substituted_eof(&self, row: u32, symbol: SymbolId) -> bool {
        self.entries.get(row as usize).is_some_and(|entry| {
            entry.symbol != symbol
                && matches!(
                    &entry.primitive,
                    Primitive::Until { eof: Some((_, eof)), .. } if *eof == symbol
                )
        })
    }

    /// Whether this grammar declares no external tokens (no snapshot is needed).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn unconditional(&self) -> bool {
        self.unconditional
    }

    /// A scoped, balanced peek can distinguish a compound from a stop byte
    /// with the same prefix. Pass that lexical boundary to the compiler.
    #[cfg(feature = "compiler")]
    pub(crate) fn guarded_compounds(
        &self,
        budget: &crate::compile::control::Budget,
    ) -> Result<Vec<&[u8]>, crate::compile::CompileError> {
        let mut compounds = Vec::new();
        for entry in &self.entries {
            budget.work("lexgen", 1)?;
            let Some(look) = &entry.guard.lookahead else {
                continue;
            };
            if !entry.peek || entry.recovery || entry.context.unconditional || look.nest.is_empty()
            {
                continue;
            }
            for literal in &look.accept_prefixes {
                budget.work("lexgen", literal.len().saturating_add(look.stops.len()))?;
                if literal.len() > 1
                    && look.stops.contains(&literal[0])
                    && literal.iter().all(u8::is_ascii_punctuation)
                {
                    budget.alloc("lexgen", 1, size_of::<&[u8]>())?;
                    compounds.push(literal.as_ref());
                }
            }
        }
        Ok(compounds)
    }

    pub(crate) fn recovery_uses_caller(&self) -> bool {
        self.receiver_recovery
    }

    #[cfg(feature = "compiler")]
    pub(crate) fn non_word_external(&self, external: usize) -> bool {
        heads::non_word_external(&self.entries, external)
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Whether any scanner row for `symbol` may match at physical EOF or
    /// trailing padding without requiring a physical opening byte.
    #[cfg(feature = "compiler")]
    pub(crate) fn external_can_match_eof(&self, symbol: SymbolId) -> bool {
        let mut seen = false;
        let has_quotes = !self.quotes.quotes.is_empty();
        for entry in &self.entries {
            if entry.symbol != symbol {
                continue;
            }
            seen = true;
            let opener_only = match &entry.primitive {
                Primitive::Quoted { phase: Phase::Open } => has_quotes,
                Primitive::Literal { text, .. } => !text.is_empty(),
                Primitive::Never
                | Primitive::Delimiter { phase: Phase::Open, .. }
                | Primitive::Region { phase: Phase::Open, .. }
                | Primitive::Heredoc { phase: HeredocPhase::Open, .. }
                | Primitive::Tag { action: TagAction::Open, .. } => true,
                _ => false,
            };
            if !opener_only {
                return true;
            }
        }
        !seen
    }

    pub(crate) fn tag_name_opener(
        &self,
        symbol: SymbolId,
        at: usize,
        work: Work<'_>,
    ) -> Option<&[u8]> {
        if self.tags.open.is_empty() {
            return None;
        }
        work.rows(&self.entries, at)
            .any(|entry| {
                entry.symbol == symbol
                    && matches!(
                        entry.primitive,
                        Primitive::Tag {
                            action: TagAction::Open,
                            ..
                        }
                    )
            })
            .then_some(self.tags.open.as_ref())
    }

    pub(crate) fn permits_error_restart(&self, row: u32) -> bool {
        self.sentinel.is_none()
            || self.entries.get(row as usize).is_some_and(|entry| {
                entry.recovery
                    || !matches!(entry.primitive, Primitive::Literal { stack, .. } if stack != StackOp::None)
            })
    }

    /// An explicit EOF pop unwinds a frame through the recovery scanner.
    /// A layout dedent can independently observe a boundary at the same byte.
    pub(crate) fn is_recovery_eof_pop(&self, row: u32, symbol: SymbolId) -> bool {
        self.entries.get(row as usize).is_some_and(|entry| {
            entry.symbol == symbol
                && entry.recovery
                && matches!(entry.primitive, Primitive::Eof)
                && entry.context.stack == StackOp::Pop
        })
    }

    pub(crate) fn explicit_end_terminals(
        &self,
        pos: u32,
        include_exhausted: bool,
        work: Work<'_>,
    ) -> impl Iterator<Item = SymbolId> {
        work.rows(&self.entries, pos as usize)
            .filter(move |entry| match entry.primitive {
                Primitive::Eof => !include_exhausted,
                Primitive::EofExhausted => include_exhausted,
                _ => false,
            })
            .map(|entry| entry.symbol)
    }

    fn has_layout_action(&self, symbol: SymbolId, pred: impl Fn(LayoutAction) -> bool) -> bool {
        self.entries.iter().any(|entry| {
            entry.symbol == symbol
                && matches!(entry.primitive, Primitive::Layout { action, .. } if pred(action))
        })
    }

    /// Indent/newline/dedent sentinels, not ASI or other zero-width externals.
    #[must_use]
    pub(crate) fn is_layout(&self, symbol: SymbolId) -> bool {
        // Bracket frames (`frame`/`unframe`) are commands, not boundaries.
        self.has_layout_action(symbol, |action| {
            !matches!(action, LayoutAction::Frame | LayoutAction::Unframe)
        })
    }

    pub(crate) fn closes_scanner_frame(&self, symbol: SymbolId) -> bool {
        self.has_layout_action(symbol, |action| action == LayoutAction::Unframe)
    }

    pub(crate) fn is_layout_separator(&self, symbol: SymbolId) -> bool {
        self.has_layout_action(symbol, |action| action == LayoutAction::Align)
    }

    /// A block-stack transition belongs to discarded syntax even at an empty
    /// byte span. A statement separator merely fences adjacent padding.
    pub(crate) fn layout_frame_boundary(&self, symbol: SymbolId) -> bool {
        self.has_layout_action(symbol, |action| {
            matches!(action, LayoutAction::Indent | LayoutAction::Dedent)
        })
    }

    /// An EOF resume can finish a layout context, but cannot open a new one.
    pub(crate) fn is_layout_continuation(&self, symbol: SymbolId) -> bool {
        self.has_layout_action(symbol, |action| {
            !matches!(
                action,
                LayoutAction::Open
                    | LayoutAction::Indent
                    | LayoutAction::Frame
                    | LayoutAction::Unframe
            )
        })
    }

    /// A grammar terminator may occupy no source while witnessing a boundary.
    pub(crate) fn is_terminator(&self, symbol: SymbolId) -> bool {
        self.entries.iter().any(|entry| {
            entry.symbol == symbol && matches!(entry.primitive, Primitive::Terminator { .. })
        })
    }

    /// Every row for this symbol observes a line end without consuming it.
    pub(crate) fn is_line_boundary(&self, symbol: SymbolId, pos: u32, work: Work<'_>) -> bool {
        let mut rows = work
            .rows(&self.entries, pos as usize)
            .filter(|entry| entry.symbol == symbol);
        let observes =
            |entry: &Entry| matches!(entry.primitive, Primitive::LineEnd { consume: false, .. });
        rows.next().is_some_and(observes) && rows.all(observes) && !work.denied()
    }

    /// Newline/punctuation externals that do not occupy source (`suppress`).
    #[must_use]
    pub(crate) fn is_suppress(&self, symbol: SymbolId) -> bool {
        self.entries.iter().any(|entry| {
            entry.symbol == symbol
                && match entry.primitive {
                    Primitive::LineEnd { suppress, .. } | Primitive::Literal { suppress, .. } => {
                        suppress
                    }
                    _ => false,
                }
        })
    }

    #[must_use]
    pub(crate) fn has_layout(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.primitive, Primitive::Layout { .. }))
    }

    pub(crate) fn has_empty_heredoc(&self) -> bool {
        self.heredocs.iter().any(|spec| spec.empty_name)
    }

    #[must_use]
    pub(crate) fn has_dedent_eof(&self) -> bool {
        self.entries.iter().any(|entry| {
            matches!(
                entry.primitive,
                Primitive::Layout {
                    action: LayoutAction::DedentEof,
                    ..
                }
            )
        })
    }

    pub(crate) fn quote_bytes(&self) -> &[u8] {
        &self.quotes.quotes
    }

    pub(crate) fn literal_bytes(&self) -> impl Iterator<Item = (u8, SymbolId)> + '_ {
        self.entries
            .iter()
            .filter_map(|entry| match &entry.primitive {
                Primitive::Literal { text, .. } if let [byte] = **text => {
                    Some((byte, entry.symbol))
                }
                _ => None,
            })
    }

    pub(crate) fn declares_inline_literal(
        &self,
        symbol: SymbolId,
        pos: u32,
        work: Work<'_>,
    ) -> bool {
        work.rows(&self.entries, pos as usize).any(|entry| {
            entry.symbol == symbol
                && matches!(entry.primitive, Primitive::Literal { .. })
                && !entry.context.terminator
                && !entry.context.separator
        })
    }

    /// After both scanner readings decline, a same-line suffix can end at
    /// the cursor before horizontal padding. A declared layout separator
    /// can still start a document from the caller.
    pub(crate) fn ends_at_recovery_boundary(
        &self,
        source: &[u8],
        pos: usize,
        work: Work<'_>,
    ) -> bool {
        let Some(&first) = source.get(pos) else {
            return false;
        };
        let mut declared = false;
        let (mut byte, mut at) = (first, pos);
        if matches!(first, b' ' | b'\t')
            && let Some((offset, &next)) = work
                .bytes(source, pos, source.len())
                .enumerate()
                .find(|(_, next)| !matches!(next, b' ' | b'\t'))
            && !matches!(next, b'\n' | b'\r')
        {
            byte = next;
            at += offset;
            declared = true;
        }
        for entry in work.rows(&self.entries, at) {
            if matches!(&entry.primitive, Primitive::Literal { text, .. } if **text == [byte]) {
                // A layout separator can belong to the next document.
                if entry.context.separator {
                    return false;
                }
                declared = true;
            }
        }
        declared && work.finish(at)
    }

    /// Whether error-mode scanning depends on the caller's `quote_content`
    /// flag: some row is a non-recovery `QuoteRun { end: false }`.
    pub(crate) fn splits_quote_content(&self) -> bool {
        self.entries
            .iter()
            .any(|e| recovers(e, true) != recovers(e, false))
    }

    /// A finite content fragment can begin a fresh syntax entry; a physical
    /// closer cannot. Recovery asks about this capability, never token names.
    pub(crate) fn recovery_fragment(
        &self,
        symbol: SymbolId,
        control: Option<&dyn crate::control::Control>,
        byte: u32,
    ) -> bool {
        let work = Work::new(control, crate::control::Phase::Scan);
        let found = work.rows(&self.entries, byte as usize).any(|entry| {
            entry.symbol == symbol
                && matches!(entry.primitive, Primitive::QuoteRun { end: false, .. })
        });
        !work.denied() && work.finish(byte as usize) && found
    }
}

/// Apply only source-independent effects of an inserted external token, with
/// permission. Internal symbols and missing openers whose delimiter needs source
/// are successful no-ops; `false` is refusal. This source-free operation reports
/// byte zero; a caller's coordinate view can pin it to the insertion location
/// without creating a new permission.
#[must_use]
pub fn missing(
    config: &ScannerConfig,
    state: &mut ScanState,
    symbol: SymbolId,
    control: Option<&dyn crate::control::Control>,
) -> bool {
    let work = Work::new(control, crate::control::Phase::Scan);
    if !work.finish(0) {
        return false;
    }
    if config.missing_stateless {
        return !work.denied() && work.finish(0);
    }
    let Some(entry) = work.rows(&config.entries, 0).find(|e| e.symbol == symbol) else {
        return !work.denied() && work.finish(0);
    };
    let effect = match &entry.primitive {
        Primitive::Literal {
            stack, suppress, ..
        } => match *stack {
            StackOp::Pop if state.punctuation.len() > 0 => Effect::Punctuation(*stack, *suppress),
            StackOp::Push if state.punctuation.len() < DEPTH => {
                Effect::Punctuation(*stack, *suppress)
            }
            StackOp::LayoutPush if state.indents.len() < DEPTH => Effect::Indent(layout::EXPLICIT),
            StackOp::LayoutPop if layout::explicit(state) => Effect::Dedent,
            StackOp::None
            | StackOp::Pop
            | StackOp::Push
            | StackOp::LayoutPush
            | StackOp::LayoutPop => Effect::None,
        },
        Primitive::Delimiter {
            phase: Phase::Close,
            ..
        } if state.frames.len() > 0 => Effect::Pop,
        Primitive::Quoted {
            phase: Phase::Close,
        } if state.strings.len() > 0 => Effect::QuotePop,
        Primitive::Region {
            phase: Phase::Close,
            ..
        } if state.regions.len() > 0 => Effect::RegionPop,
        Primitive::Heredoc {
            phase: HeredocPhase::Close,
            ..
        } if state.pending.len() > 0 => Effect::Dequeue,
        Primitive::Tag {
            action: TagAction::Close | TagAction::Implicit | TagAction::SelfClose,
            ..
        } if state.tags.len() > 0 => Effect::TagPop,
        // Synthesized `MISSING` implicit dedents close only the grammatical boundary;
        // physical source indentation remains unchanged for trailing lines.
        Primitive::Layout {
            action: LayoutAction::DedentEof,
            ..
        } if state.indents.len() > 1 => Effect::Dedent,
        Primitive::Layout {
            action: LayoutAction::Close,
            ..
        } if state.indents.len() > 1 && !layout::framed(state) => Effect::Dedent,
        Primitive::Layout {
            action: LayoutAction::Offside,
            ..
        } if layout::implicit(state) => Effect::Dedent,
        Primitive::Layout {
            action: LayoutAction::CloseFramed,
            ..
        } if layout::implicit(state) && layout::in_frame(state) => Effect::Dedent,
        Primitive::Layout {
            action: LayoutAction::Frame,
            ..
        } if state.indents.len() < DEPTH => Effect::Indent(layout::FRAME),
        Primitive::Layout {
            action: LayoutAction::Unframe,
            ..
        } if layout::framed(state) => Effect::Dedent,
        _ => Effect::None,
    };
    if work.denied() || !work.finish(0) {
        return false;
    }
    apply(state, effect);
    true
}

/// Build/validate scanner data and nested pattern tables with the compiler's
/// budget. Every declared external must have exactly one primitive; missing,
/// unknown or malformed entries name the external/path.
///
/// # Errors
///
/// Returns [`CompileError`](crate::compile::CompileError) when scanner
/// configuration is invalid or exceeds the compile budget.
#[cfg(feature = "compiler")]
pub fn configure(
    grammar: &crate::grammar::PreparedGrammar,
    vocab: &crate::vocab::Vocab,
    data: Option<&str>,
    budget: &crate::compile::control::Budget,
) -> Result<ScannerConfig, crate::compile::CompileError> {
    config::configure(grammar, vocab, data, budget)
}

fn claimed_by_line_literal(
    config: &ScannerConfig,
    entry: &Entry,
    found: &Matched,
    src: &[u8],
    origin: PositionOrigin,
    work: Work<'_>,
) -> bool {
    if entry.context.position == Position::Line || found.start > found.end || found.end > src.len()
    {
        return false;
    }
    let span = &src[found.start..found.end];
    if span.is_empty() {
        return false;
    }
    // A span that opens with the marker is claimed too, at the marker's
    // column 0 (YAML `a: b\n--- c`: no plain key `--- c`; `k: --- x` keeps it).
    work.rows(&config.entries, found.start).any(|other| {
        other.context.position == Position::Line
            && matches!(
                &other.primitive,
                Primitive::Literal { text, .. } if span.starts_with(text)
                    && (span.len() == text.len()
                        || layout::point(src, found.start, origin, work)
                            .is_some_and(|(_, column)| column == 0))
                    && guard::accepts(
                        &other.guard,
                        &[],
                        src,
                        found.start,
                        &Matched::plain(found.start, found.start + text.len()),
                        origin,
                        work,
                    )
            )
    })
}

/// Scan only valid externals, transactionally under the same permission as
/// recognition and lexing. No allocation, and on `None` the snapshot is
/// unchanged, including when a later candidate or commit refuses after an
/// earlier match. Check [`crate::control::Control::failure`] before falling
/// back to internal lexing. Empty content, indent/dedent and implicit
/// delimiters can be zero-width. `origin` is the physical point of the current
/// included range: token spans stay projected (slice-relative); only
/// position-sensitive predicates read it.
#[must_use]
pub fn scan(
    config: &ScannerConfig,
    state: &mut ScanState,
    valid: &[bool],
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
) -> Option<Token> {
    scan_rows(config, state, valid, src, pos, origin, control)
}

/// [`scan`] that leaves `state` untouched and returns the successor snapshot:
/// a caller probing from a shared snapshot needs no private copy of it (the
/// per-attempt clone was 6% of haskell `perf_10k`), and a refused attempt
/// copies nothing. The flag marks a separator observed below the active
/// block column, where the receiving grammar can still continue a literal.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_next(
    config: &ScannerConfig,
    state: &ScanState,
    valid: &[bool],
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
    mode: Option<(usize, usize)>,
    separated: bool,
) -> Option<(Token, ScanState, Option<u32>, bool)> {
    if separated && state.strings.last().is_some() {
        let work = Work::new(control, crate::control::Phase::Scan);
        let reading_quote = work.rows(&config.entries, pos as usize).any(|row| {
            matches!(
                row.primitive,
                Primitive::Quoted {
                    phase: Phase::Content | Phase::Close | Phase::Escape
                }
            ) && valid.get(row.external) == Some(&true)
        });
        if reading_quote || control.is_some_and(|c| c.failure().is_some()) {
            return None;
        }
    }
    scan_core(
        config,
        state,
        valid,
        ScanRequest::Normal,
        src,
        pos,
        origin,
        control,
        mode,
    )
}

/// The scanner's own answer when nothing else lexes at `pos`: a row whose
/// primitive is the end verdict may answer here, and a zero-width answer is
/// the only shape such a verdict has.
pub(crate) fn scan_next_exhausted(
    config: &ScannerConfig,
    state: &ScanState,
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
) -> Option<(Token, ScanState)> {
    // The reference asks this question in its error lexing mode, where every
    // external is valid; the answer is the scanner's own.
    let externals = config
        .entries
        .iter()
        .map(|entry| entry.external)
        .max()
        .map_or(0, |index| index + 1);
    let all = vec![true; externals];
    // No mode row list either: an exhausted request is state-independent.
    let (token, next, _, _) = scan_core(
        config,
        state,
        &all,
        ScanRequest::Exhausted,
        src,
        pos,
        origin,
        control,
        None,
    )?;
    (token.end == token.start).then_some((token, next))
}

/// Which rows answer in the error lexing mode. The reference lexes ERROR with
/// every external valid (`--log`: `lex_external state:1`, the sentinel too),
/// so the token is the scanner's own answer to the all-valid set, which no
/// grammar property predicts: `x = ) ) "a...` gives kotlin `string_content`,
/// dart `template_chars_double`, lua `string_content`, ruby `"`; scala `_outdent`
/// at EOF despite its sentinel; javascript, typescript, `c_sharp`, cpp, elixir,
/// julia, perl, php, haskell, rust, r and moonbit emit nothing where their
/// rows match. So the answer is per-row data (`recovery`), plus counted-quote
/// closers, whose identity survives ERROR, and content runs where the caller
/// allows them (this state cannot shift a quote opener).
fn recovers(entry: &Entry, quote_content: bool) -> bool {
    entry.recovery
        || match entry.primitive {
            Primitive::QuoteRun { end: true, .. } => true,
            Primitive::QuoteRun { end: false, .. } => quote_content,
            _ => false,
        }
}

pub(crate) fn is_recovery_run(config: &ScannerConfig, row: u32, symbol: SymbolId) -> bool {
    recovery_run_symbol(config, row) == Some(symbol)
}

pub(crate) fn recovery_run_symbol(config: &ScannerConfig, row: u32) -> Option<SymbolId> {
    let entry = config.entries.get(row as usize)?;
    (entry.recovery
        && matches!(&entry.primitive, Primitive::Until { stops, .. } if !stops.is_empty()))
    .then_some(entry.symbol)
}

/// An EOF substitution can begin immediately after a marker that was itself
/// an incomplete stop for that row. Prove the stop across the word boundary.
pub(crate) fn recovery_stop_at_word(
    config: &ScannerConfig,
    literal: u32,
    tail: (u32, SymbolId),
    src: &[u8],
    marker: std::ops::Range<usize>,
    work: Work<'_>,
) -> bool {
    let Some(Entry {
        primitive: Primitive::Literal { text, .. },
        ..
    }) = config.entries.get(literal as usize)
    else {
        return false;
    };
    let Some(Entry {
        primitive:
            Primitive::Until {
                stops,
                eof: Some((_, end)),
                ..
            },
        recovery: true,
        ..
    }) = config.entries.get(tail.0 as usize)
    else {
        return false;
    };
    *end == tail.1
        && text.len() == marker.len()
        && work
            .rows(stops, marker.start)
            .any(|stop| stop.len() > text.len() && work.starts(src, marker.start, stop))
}

/// A content row can replace an incomplete delimiter. An unrestricted run
/// may also cover a foreign token when the receiver permits that comparison.
/// With no row yet, this is a preflight before scanning the payload.
pub(crate) fn recovery_run_may_replace(
    config: &ScannerConfig,
    row: Option<u32>,
    src: &[u8],
    start: u32,
    end: u32,
    covering: bool,
    control: Option<&dyn crate::control::Control>,
) -> bool {
    let work = Work::new(control, crate::control::Phase::Scan);
    let width = end.saturating_sub(start) as usize;
    if width == 0 {
        return false;
    }
    let rows = row.map_or(0..config.entries.len(), |row| {
        row as usize..row as usize + 1
    });
    for index in rows {
        if work.tick(start as usize).is_none() {
            return false;
        }
        let Some(entry) = config.entries.get(index) else {
            return false;
        };
        let Primitive::Until { stops, .. } = &entry.primitive else {
            continue;
        };
        if entry.recovery
            && (covering && !stops.is_empty()
                || work.rows(stops, start as usize).any(|stop| {
                    stop.len() > width && work.starts(src, start as usize, &stop[..=width])
                }))
        {
            return work.finish(end as usize);
        }
    }
    false
}

/// Error-mode scan. Each row admitted by [`recovers`] sees every external
/// as valid unless the row asks for the failed caller's set. Kotlin's
/// string-content row in `val a = 1 ]\nval b = 2\n` runs to EOF and returns
/// `_semi`. The sibling newline terminator row stays out of recovery.
/// Dart's content row can decline via its `not_valid` guard.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn recovery_scan_with_control(
    config: &ScannerConfig,
    state: &mut ScanState,
    externals: usize,
    caller: &[bool],
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
    quote_content: bool,
) -> Option<(Token, Option<u32>)> {
    let work = Work::new(control, crate::control::Phase::Scan);
    if !config
        .entries
        .iter()
        .any(|entry| recovers(entry, quote_content))
        || !work.finish(pos as usize)
    {
        return None;
    }
    let valid = vec![true; externals];
    let request = ScanRequest::Recovery {
        quote_content,
        caller,
    };
    let (mut token, mut next, mut row, _) = scan_core(
        config, state, &valid, request, src, pos, origin, control, None,
    )?;

    // A recovery row that skipped padding can expose an earlier literal
    // starting at the same byte. A stateless fragment must match its extent.
    // An empty frame opener can yield to a literal that advances instead.
    if token.start > pos
        && let Some(index) = row
    {
        let empty_open = token.start == token.end && next.opened_heredoc(state);
        let fragment = state.equivalent(&next)
            && config
                .entries
                .get(index as usize)
                .is_some_and(|entry| matches!(&entry.primitive, Primitive::Pattern { .. }));
        if empty_open || fragment {
            let aligned = scan_core(
                config,
                state,
                &valid,
                request,
                src,
                token.start,
                origin,
                control,
                None,
            );
            if work.denied() {
                return None;
            }
            if let Some((literal, successor, Some(winner), _)) = aligned
                && winner < index
                && literal.start == token.start
                && (literal.end == token.end || empty_open && literal.end > literal.start)
                && successor.equivalent(state)
                && config
                    .entries
                    .get(winner as usize)
                    .is_some_and(|entry| matches!(&entry.primitive, Primitive::Literal { .. }))
            {
                (token, next, row) = (literal, successor, Some(winner));
            }
        }
    }
    *state = next;
    Some((token, row))
}

#[allow(clippy::too_many_arguments)]
fn scan_rows(
    config: &ScannerConfig,
    state: &mut ScanState,
    valid: &[bool],
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
) -> Option<Token> {
    let (token, next, _, _) = scan_core(
        config,
        state,
        valid,
        ScanRequest::Normal,
        src,
        pos,
        origin,
        control,
        None,
    )?;
    *state = next;
    Some(token)
}

#[derive(Clone, Copy)]
enum ScanRequest<'a> {
    Normal,
    Exhausted,
    Recovery {
        quote_content: bool,
        caller: &'a [bool],
    },
    PaddedEnd,
    ScopeEnd,
}

/// A rejected internal EOF can expose a real scope close or a line boundary
/// after horizontal padding. Each scan uses the recovery valid set.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_end_boundary(
    config: &ScannerConfig,
    state: &ScanState,
    externals: usize,
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
) -> Option<(Token, ScanState, Option<u32>)> {
    let padded = (pos as usize) < src.len();
    let open_scope = state.has_source_scope();
    if !padded && !open_scope {
        return None;
    }
    let work = Work::new(control, crate::control::Phase::Scan);
    work.ticks(pos as usize, externals)?;
    let valid = vec![true; externals];
    let probe = |request| {
        scan_core(
            config, state, &valid, request, src, pos, origin, control, None,
        )
    };
    if open_scope
        && let Some((token, next, row, _)) = probe(ScanRequest::ScopeEnd)
        && next.context_depth() < state.context_depth()
    {
        return Some((token, next, row));
    }
    if !padded || work.denied() {
        return None;
    }
    let (token, next, row, _) = probe(ScanRequest::PaddedEnd)?;
    (token.start == token.end && token.end as usize == src.len()).then_some((token, next, row))
}

struct ScanInputs<'a> {
    config: &'a ScannerConfig,
    state: &'a ScanState,
    request: ScanRequest<'a>,
    src: &'a [u8],
    pos: usize,
    origin: PositionOrigin,
    work: Work<'a>,
}

enum RowStart {
    Ready(usize),
    Skip,
    Denied,
}

enum MatchVerdict {
    Accept(Matched, SymbolId),
    Reject,
    Abort,
}

fn row_eligible(
    inputs: &ScanInputs<'_>,
    entry: &Entry,
    valid: &[bool],
    measure: &mut layout::Measure,
) -> bool {
    let &ScanInputs { config, state, request, pos, work, .. } = inputs;
    let eligible = match request {
        ScanRequest::Exhausted => matches!(entry.primitive, Primitive::EofExhausted),
        ScanRequest::Recovery { quote_content, .. } => recovers(entry, quote_content),
        ScanRequest::PaddedEnd => {
            entry.skip == Skip::Horizontal
                && matches!(entry.primitive, Primitive::LineEnd { eof: true, consume: false, .. })
        }
        ScanRequest::ScopeEnd => matches!(
            entry.primitive,
            Primitive::Tag { action: TagAction::Implicit, .. }
                | Primitive::Delimiter { phase: Phase::Close, .. }
                | Primitive::Quoted { phase: Phase::Close }
                | Primitive::Region { phase: Phase::Close, .. }
                | Primitive::Heredoc { phase: HeredocPhase::Close, .. }
        ),
        ScanRequest::Normal => {
            valid.get(entry.external) == Some(&true)
                || entry.context.unconditional
                || layout::eager(config, &entry.primitive, state, valid, pos, measure, work)
        }
    };
    // A `not_valid` guard reads only the valid set, so it refuses before
    // any byte is scanned (swift's unanchored raw-string continuation rows
    // otherwise run to EOF at every expression start).
    let on = |i: &usize| valid.get(*i) == Some(&true);
    eligible
        && !entry.guard.absent.iter().any(on)
        && (entry.guard.present.is_empty() || entry.guard.present.iter().any(on))
}

fn row_start(
    inputs: &ScanInputs<'_>,
    head: &heads::Head,
    entry: &Entry,
    skipped: &mut [usize; 4],
) -> RowStart {
    let &ScanInputs { config, state, request, src, pos, origin, work } = inputs;
    let memo = &mut skipped[head.skip as usize];
    if *memo == usize::MAX {
        *memo = if head.skip == Skip::Joined {
            skip_joined(src, pos, config.layout_continuation, work)
        } else {
            skip(src, pos, head.skip, work)
        };
    }
    let mut start = *memo;
    if matches!(request, ScanRequest::ScopeEnd) && start != src.len() {
        return RowStart::Skip;
    }
    if src.get(start).is_some_and(|&byte| !head.admits(byte)) {
        return RowStart::Skip;
    }
    // An open block body is opaque: until its closing layout row, no
    // other row begins on a later line (oracle `|\n  text\n\n # c`: the
    // comment follows the closed block_scalar).
    if state.block_open
        && !matches!(entry.primitive, Primitive::Block { .. } | Primitive::Layout { .. })
        && work.bytes(src, pos, start).any(|b| *b == b'\n')
    {
        return RowStart::Skip;
    }
    // Bytes consumed before skipped trivia leave the token, as skipping
    // after consuming moves the token start (Perl `s{a} {b}`: oracle
    // separator `{` 11-12; `s{a}{b}` keeps `}{`). The row needs its lead.
    if let Some((tables, root)) = &entry.lead {
        match runs::pattern(tables, *root, src, start, work) {
            Some(end) if end > start => start = end,
            _ => return if work.denied() { RowStart::Denied } else { RowStart::Skip },
        }
    }
    // A row inspects its start and declines before consuming anything,
    // leaving the bytes to later rows and the internal lexer. Bash oracle
    // (shell regex rows): `x=${l#"a"}` -> string, `x=${l#'a'}` ->
    // raw_string, but `x=${l#a"b"}` and `x=${l#$a}` -> regex; `x=${l#
    // "a"}` skips the space, declines at `"` and lexes regex ` ` internally.
    if let Some((tables, root)) = &entry.refuse {
        if runs::pattern(tables, *root, src, start, work).is_some_and(|end| end > start) {
            return RowStart::Skip;
        }
        if work.denied() {
            return RowStart::Denied;
        }
    }
    if !layout::context(entry.context, state, src, start, origin, work) {
        return RowStart::Skip;
    }
    RowStart::Ready(start)
}

fn record_quote_dedent(
    inputs: &ScanInputs<'_>,
    entry: &Entry,
    valid: &[bool],
    start: usize,
) -> Option<Matched> {
    let &ScanInputs { state, request, src, pos, origin, work, .. } = inputs;
    if !matches!(request, ScanRequest::Normal) || pos >= src.len() {
        return None;
    }
    let found = layout::after_exhausted_quote(entry, state, pos)?;
    let probe = Matched { end: start, ..found };
    guard::accepts(&entry.guard, valid, src, pos, &probe, origin, work).then_some(found)
}

fn match_primitive(
    inputs: &ScanInputs<'_>,
    entry: &Entry,
    valid: &[bool],
    start: usize,
    measure: &mut layout::Measure,
    quote_exhausted: &mut bool,
) -> Option<Matched> {
    let &ScanInputs { config, state, src, pos, origin, work, .. } = inputs;
    match &entry.primitive {
        Primitive::Indented { .. } => {
            runs::indented(config, &entry.primitive, state, src, start, origin, work)
        }
        Primitive::Balanced { .. } => runs::balanced(&entry.primitive, src, start, work),
        Primitive::Delimiter { group, phase } => {
            delimited::counted(config, state, *group, *phase, src, start, work)
        }
        Primitive::Quoted { phase } => {
            match delimited::quoted(config, state, *phase, src, start, work) {
                Some(delimited::Quoted::Matched(found)) => Some(found),
                Some(delimited::Quoted::Exhausted) => {
                    *quote_exhausted |= start == pos;
                    None
                }
                None => None,
            }
        }
        Primitive::Layout { action, same_column } => layout::indent(
            config,
            state,
            valid,
            (*action, *same_column),
            entry.skip != Skip::None,
            src,
            pos,
            origin,
            measure,
            work,
        ),
        Primitive::Tag { action, names } => {
            markup::tag(config, state, *action, names, src, pos..start, work)
        }
        Primitive::Region { group, phase } => {
            families::region(config, state, *group, *phase, src, start, work)
        }
        Primitive::Heredoc { group, phase } => {
            families::heredoc(config, state, *group, *phase, src, start, work)
        }
        Primitive::Block { phase, markers, indicators } => {
            layout::block(config, state, *phase, markers, indicators, src, start, origin, work)
        }
        primitive => lexical::scan(primitive, state, src, pos, start, work),
    }
}

fn accept_match(
    inputs: &ScanInputs<'_>,
    entry: &Entry,
    valid: &[bool],
    start: usize,
    mut found: Matched,
) -> MatchVerdict {
    let &ScanInputs { config, state, request, src, pos, origin, work } = inputs;
    if entry.lead.is_some() {
        // A consumed prefix stays outside the token, but cannot be
        // undone by a primitive returning the original cursor.
        found.start = found.start.max(start);
        found.end = found.end.max(start);
    }
    // A row that consumed a byte must not look zero-width after trim.
    let matched = found;
    if entry.trim_break && found.end > found.start && src.get(found.end - 1) == Some(&b'\n') {
        found.end -= 1;
    }
    // An empty match owns no skipped trivia (see `borrow`).
    let mut probe = found;
    if let Some(at) = borrow::position(entry, matched, pos) {
        found.start = at;
        found.end = at;
    }
    if matches!(request, ScanRequest::ScopeEnd)
        && (matched.start != matched.end
            || found.start != src.len()
            || found.end != src.len()
            || !matches!(
                found.effect,
                Effect::TagPop | Effect::Pop | Effect::QuotePop | Effect::RegionPop | Effect::Dequeue
            ))
    {
        return MatchVerdict::Reject;
    }
    // A layout row's guard likewise peeks from its skipped cursor
    // (Haskell `do a else c` closes before ` else`).
    if matches!(entry.primitive, Primitive::Layout { .. }) {
        probe.end = probe.end.max(start);
    }
    if !guard::accepts(&entry.guard, valid, src, pos, &probe, origin, work) {
        return MatchVerdict::Reject;
    }
    // A comment keeps a pending statement boundary (layout law).
    if matches!(entry.primitive, Primitive::Delimiter { phase: Phase::Whole, .. })
        && let Some(end) = layout::comment_break(config, state, valid, src, pos, &found, work)
    {
        let Ok(break_end) = u32::try_from(end) else {
            return MatchVerdict::Abort;
        };
        found.end = end;
        found.effect = Effect::Break(break_end);
    }
    // Kotlin (oracle): string content that runs to EOF is `_semi` where
    // `_semi` is valid (error mode), and no token inside a string
    // (`val s = """abc\n` lexes no content).
    let mut symbol = entry.symbol;
    if let Primitive::Until { eof: Some((eof, eof_symbol)), .. } = &entry.primitive
        && found.end == src.len()
        && found.end > found.start
    {
        if valid.get(*eof) != Some(&true) {
            return MatchVerdict::Reject;
        }
        symbol = *eof_symbol;
    }
    // Line-anchored literals (`---` / `...`) keep those spans even when
    // the LR state does not expect them yet, so a later `_bl` can close
    // the open block instead of a plain-scalar key eating the marker.
    if claimed_by_line_literal(config, entry, &found, src, origin, work) {
        return MatchVerdict::Reject;
    }
    MatchVerdict::Accept(found, symbol)
}

fn commit_winner(
    inputs: &ScanInputs<'_>,
    index: usize,
    found: Matched,
    symbol: SymbolId,
    measure: &layout::Measure,
) -> Option<(Token, ScanState, Option<u32>, bool)> {
    let &ScanInputs { config, state, src, origin, work, .. } = inputs;
    let entry = config.entries.get(index)?;
    let start = u32::try_from(found.start).ok()?;
    let end = u32::try_from(found.end).ok()?;
    // Position-sensitive commit can rescan source. Keep its effects private
    // until the last permission poll; denial cannot alter the caller snapshot.
    let mut next = state.clone();
    next.checkpoint |= config.neutral_checkpoint;
    apply(&mut next, found.effect);
    if matches!(entry.primitive, Primitive::Layout { .. }) {
        next.block_open = false;
    }
    match entry.hold {
        HoldAction::Arm => next.hold = Some(end),
        HoldAction::Clear => next.hold = None,
        HoldAction::Keep => {}
    }
    layout::commit(
        entry.context,
        opener(entry),
        &mut next,
        src,
        found.start,
        found.end,
        origin,
        config.tab.max(1),
        work,
    )?;
    if !work.finish(found.end) {
        return None;
    }
    // Progress-or-refuse (see `borrow`).
    let answered = borrow::key(entry, found, index);
    if borrow::repeated(state, &next, answered) {
        return None;
    }
    next.borrowed = borrow::advance(state.borrowed, start, answered);
    Some((
        Token { symbol, start, end },
        next,
        u32::try_from(index).ok(),
        matches!(entry.primitive, Primitive::Layout { action: LayoutAction::Align, .. })
            && layout::offside_alignment(state, measure),
    ))
}

struct ScanAcc {
    skipped: [usize; 4],
    measure: layout::Measure,
    winner: Option<(usize, Matched, SymbolId)>,
    quote_dedent: Option<(usize, Matched, SymbolId)>,
    quote_exhausted: bool,
}

fn scan_row(
    inputs: &ScanInputs<'_>,
    index: usize,
    valid: &[bool],
    from_list: bool,
    acc: &mut ScanAcc,
) -> std::ops::ControlFlow<bool> {
    let &ScanInputs { config, state, request, src, pos, work, .. } = inputs;
    if !work.allowed(pos) {
        return std::ops::ControlFlow::Break(false);
    }
    let Some(entry) = config.entries.get(index) else {
        return std::ops::ControlFlow::Break(false);
    };
    let valid = if !from_list && entry.context.recovery_from_caller {
        let ScanRequest::Recovery { caller, .. } = request else {
            return std::ops::ControlFlow::Continue(());
        };
        caller
    } else {
        valid
    };
    let Some(head) = heads::head(&config.starts, &config.entries, index) else {
        return std::ops::ControlFlow::Break(false);
    };
    // A listed row that is not `align` has a valid external and passes
    // its valid-set guards by construction (`heads::mode_rows`), so the
    // checks below would all pass: they are skipped, and a row its first
    // byte declines never touches its entry.
    if (!from_list || head.align) && !row_eligible(inputs, entry, valid, &mut acc.measure) {
        return std::ops::ControlFlow::Continue(());
    }
    let start = match row_start(inputs, head, entry, &mut acc.skipped) {
        RowStart::Ready(start) => start,
        RowStart::Skip => return std::ops::ControlFlow::Continue(()),
        RowStart::Denied => return std::ops::ControlFlow::Break(true),
    };
    if layout::inside(
        config,
        state,
        &entry.primitive,
        valid,
        matches!(request, ScanRequest::Normal),
        &mut acc.measure,
        pos,
        pos == src.len(),
        work,
    ) {
        if acc.quote_dedent.is_none()
            && let Some(found) = record_quote_dedent(inputs, entry, valid, start)
        {
            acc.quote_dedent = Some((index, found, entry.symbol));
        }
        return std::ops::ControlFlow::Continue(());
    }
    let found =
        match_primitive(inputs, entry, valid, start, &mut acc.measure, &mut acc.quote_exhausted);
    if work.denied() {
        return std::ops::ControlFlow::Break(true);
    }
    let Some(found) = found else {
        return std::ops::ControlFlow::Continue(());
    };
    let (found, symbol) = match accept_match(inputs, entry, valid, start, found) {
        MatchVerdict::Accept(found, symbol) => (found, symbol),
        MatchVerdict::Reject => return std::ops::ControlFlow::Continue(()),
        MatchVerdict::Abort => return std::ops::ControlFlow::Break(true),
    };
    if !config.longest {
        acc.winner = Some((index, found, symbol));
        return std::ops::ControlFlow::Break(false);
    }
    if acc.winner.is_none_or(|(_, prior, _)| found.end > prior.end) {
        acc.winner = Some((index, found, symbol));
    }
    std::ops::ControlFlow::Continue(())
}

/// Returns the token, successor state, and the matching row, even when
/// that row substitutes a different symbol at EOF.
#[allow(clippy::too_many_arguments)]
fn scan_core(
    config: &ScannerConfig,
    state: &ScanState,
    valid: &[bool],
    request: ScanRequest<'_>,
    src: &[u8],
    pos: u32,
    origin: PositionOrigin,
    control: Option<&dyn crate::control::Control>,
    mode: Option<(usize, usize)>,
) -> Option<(Token, ScanState, Option<u32>, bool)> {
    let work = if matches!(request, ScanRequest::Exhausted) {
        Work::exhausted(control, crate::control::Phase::Scan)
    } else {
        Work::new(control, crate::control::Phase::Scan)
    };
    if !work.finish(pos as usize) || origin.byte > pos {
        return None;
    }
    let pos = usize::try_from(pos).ok()?;
    // Recovery rows are the answers a sentinel scanner gives before it
    // checks its sentinel, so the error mode is not refused here.
    if pos > src.len()
        || (matches!(request, ScanRequest::Normal)
            && config.sentinel.is_some_and(|i| valid.get(i) == Some(&true)))
    {
        return None;
    }
    let inputs = ScanInputs { config, state, request, src, pos, origin, work };
    let mut acc = ScanAcc {
        skipped: [usize::MAX; 4],
        measure: layout::Measure::default(),
        winner: None,
        quote_dedent: None,
        quote_exhausted: false,
    };
    // Normal lexing walks only the rows this valid set can make eligible.
    let listed = match (request, mode) {
        (ScanRequest::Normal, Some((mode, modes))) => {
            heads::mode_rows(&config.modes, &config.entries, valid, mode, modes)
        }
        _ => None,
    };
    let from_list = listed.is_some();
    let all = listed.is_none().then_some(0..config.entries.len());
    let indices = listed
        .into_iter()
        .flatten()
        .map(|&i| usize::from(i))
        .chain(all.into_iter().flatten());
    for index in indices {
        if let std::ops::ControlFlow::Break(abort) =
            scan_row(&inputs, index, valid, from_list, &mut acc)
        {
            if abort {
                return None;
            }
            break;
        }
    }
    if work.denied() {
        return None;
    }
    let (index, found, symbol) = acc.winner.or(acc.quote_dedent.filter(|_| acc.quote_exhausted))?;
    commit_winner(&inputs, index, found, symbol, &acc.measure)
}

/// The spelling a literal row's pushed indent frame remembers.
fn opener(entry: &Entry) -> u8 {
    match &entry.primitive {
        Primitive::Literal { text, .. } => text.first().copied().unwrap_or(0),
        Primitive::Block { markers, .. } => markers.first().copied().unwrap_or(0),
        _ => 0,
    }
}

fn apply(state: &mut ScanState, effect: Effect) {
    match effect {
        Effect::None => {}
        Effect::RegionPush(frame) => state.regions.push(frame),
        Effect::RegionUpdate(frame) => {
            let top = state.regions.len() - 1;
            state.regions[top] = frame;
        }
        Effect::RegionPop => {
            state.regions.pop();
        }
        Effect::Enqueue(frame) => state.pending.push(frame),
        Effect::Activate => state.pending[0].active = true,
        Effect::Dequeue => state.pending.remove_first(),
        Effect::BlockHeader(column, indent) => {
            state.block_column = column;
            state.block_indent = indent;
            state.block_open = true;
        }
        Effect::BlockIndent(indent) => state.block_indent = indent,
        Effect::Start => state.started = true,
        Effect::Push(frame) => state.frames.push(frame),
        Effect::Content => {
            let top = state.frames.len() - 1;
            state.frames[top].stage = 1;
        }
        Effect::Pop => {
            state.frames.pop();
        }
        Effect::QuotePush(frame) => {
            state.inside_interpolated_quote = frame.interpolate;
            state.strings.push(frame);
        }
        Effect::QuotePop => {
            state.inside_interpolated_quote = false;
            state.strings.pop();
        }
        Effect::TagPush(span) => state.tags.push(span),
        Effect::TagPop => {
            state.tags.pop();
        }
        Effect::Indent(column) => state.indents.push(Indent { column, opener: 0 }),
        Effect::Dedent => {
            state.block_open = false;
            state.indents.pop();
        }
        Effect::Newline(pos) => state.newline_at = Some(pos),
        Effect::Break(pos) => state.break_at = Some(pos),
        Effect::Punctuation(stack, suppress) => {
            if stack == StackOp::Push {
                state.punctuation.push(suppress);
            } else if stack == StackOp::Pop {
                state.punctuation.pop();
            }
        }
    }
}

fn skip(src: &[u8], mut pos: usize, mode: Skip, work: Work<'_>) -> usize {
    while src.get(pos).is_some_and(|b| match mode {
        Skip::None => false,
        Skip::Horizontal => matches!(*b, b' ' | b'\t' | b'\x0c'),
        Skip::Space | Skip::Joined => b.is_ascii_whitespace(),
    }) {
        if !work.allowed(pos) {
            break;
        }
        pos += 1;
    }
    pos
}

/// Whitespace and line joins (`join` directly before an optional `\r` and a
/// `\n`): the joined line break is padding of the row's token, so no
/// `line_continuation` extra is left before it. Python oracles (A and B):
/// `x = "a" \\\n "b"` and `x = [a, \\\n "b"]` -> no `line_continuation`, the
/// `string_start` sits at the quote; `x = (a \\\n# c\n)`, `x = a \\\n .b` and
/// `f(a, \\\n b)` keep it (comment and grammar tokens do not cross joins).
fn skip_joined(src: &[u8], mut pos: usize, join: u8, work: Work<'_>) -> usize {
    loop {
        pos = skip(src, pos, Skip::Space, work);
        if join == 0 || src.get(pos) != Some(&join) {
            return pos;
        }
        let lf = pos + 1 + usize::from(src.get(pos + 1) == Some(&b'\r'));
        if src.get(lf) != Some(&b'\n') || !work.allowed(lf) {
            return pos;
        }
        pos = lf + 1;
    }
}

fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || (b >= 0x80 && b != 0xff)
}
