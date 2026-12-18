//! Drop-in parser lifecycle over tensor-engine.
use super::types::{Point, Range};
use super::{Language, LanguageActivationError, LanguageError, LanguageRef, Tree};
use std::cell::RefCell;

use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tensor_engine::control::{Invocation, Phase, Progress, Refusal};
pub use tensor_engine::parse::Decode;
use tensor_engine::parse::{Endian, Parser as EngineParser};
use tensor_engine::tree::Tree as EngineTree;

/// Public parser. Empty until [`Parser::set_language`]. Owns all of its
/// configuration, so it has no lifetime parameter and is `Send + Sync`.
pub struct Parser {
    language: Option<Language>,
    engine: Option<EngineParser<'static>>,
    timeout_micros: u64,
    included_ranges: Vec<tensor_engine::tree::Range>,
    cancellation: Option<Arc<AtomicUsize>>,
    logger: crate::logger::LoggerSlot<'static>,
    #[cfg(any(unix, windows))]
    dot_graph: Option<std::fs::File>,
}

/// Why a facade parse produced no tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseFailure {
    /// No language is set, or its language file was refused.
    Language(LanguageActivationError),
    /// The engine refused the input.
    Refused(Refusal),
}

impl std::fmt::Display for ParseFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Language(error) => error.fmt(f),
            Self::Refused(refusal) => write!(f, "parse refused: {refusal}"),
        }
    }
}

impl std::error::Error for ParseFailure {}

/// Included-range validation error: index of the first invalid range, matching
/// the reference runtime's tuple shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IncludedRangesError(pub usize);

impl std::fmt::Display for IncludedRangesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Incorrect range by index: {}", self.0)
    }
}

impl std::error::Error for IncludedRangesError {}

/// Call-boundary parse and lexical progress observer.
pub type Logger<'a> = Box<dyn FnMut(LogType, &str) + Send + 'a>;

/// Log channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogType {
    /// Parse.
    Parse,
    /// Lex.
    Lex,
}

enum LookaheadRow {
    Public(u16),
    Legacy(Vec<u16>),
}

/// Symbols admitted by a grammar state. The iterator retains its language.
pub struct LookaheadIterator {
    language: Language,
    symbols: LookaheadRow,
    next: usize,
    current: Option<u16>,
}

/// Invocation-local progress permission.
pub type ParseOptions<'a> = super::types::ProgressOptions<'a, ParseState>;

/// Snapshot of parser progress.
#[derive(Clone, Copy, Debug, Default)]
pub struct ParseState {
    /// Current byte offset.
    pub current_byte_offset: usize,
    /// Whether the last step recovered.
    pub has_error: bool,
}

impl ParseState {
    /// Current byte offset.
    #[must_use]
    pub const fn current_byte_offset(&self) -> usize {
        self.current_byte_offset
    }

    /// Whether the parse has recovered from an error.
    #[must_use]
    pub const fn has_error(&self) -> bool {
        self.has_error
    }
}

impl Parser {
    /// Empty parser. Call [`Parser::set_language`] before parse.
    #[must_use]
    pub fn new() -> Self {
        Self {
            language: None,
            engine: None,
            timeout_micros: 0,
            included_ranges: Vec::new(),
            cancellation: None,
            logger: crate::logger::LoggerSlot::default(),
            #[cfg(any(unix, windows))]
            dot_graph: None,
        }
    }

    /// Bind a language. Uncompiled spec handles fail.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageError`] if `lang` has no language file or an incompatible ABI version.
    pub fn set_language(&mut self, lang: &Language) -> Result<(), LanguageError> {
        let language = lang.activate().map_err(|_| LanguageError::NotParseable)?;
        let version = language.abi_version();
        if !(crate::MIN_COMPATIBLE_LANGUAGE_VERSION..=crate::LANGUAGE_VERSION).contains(&version) {
            return Err(LanguageError::Version(version));
        }
        self.bind_language(&language)
            .map_err(|_| LanguageError::NotParseable)
    }

    pub(super) fn bind_language(&mut self, lang: &Language) -> Result<(), LanguageActivationError> {
        let language = lang.clone().activate()?;
        let mut engine = EngineParser::new_shared(language.activated_engine()?);
        // Invariant: `self.included_ranges` is always empty or pre-validated by
        // `Parser::set_included_ranges`, so re-applying it to a fresh engine
        // parser cannot fail.
        let _ = engine.set_included_ranges(&self.included_ranges);
        self.language = Some(language);
        self.engine = Some(engine);
        Ok(())
    }

    /// Active language, if any.
    #[must_use]
    pub fn language(&self) -> Option<LanguageRef<'_>> {
        self.language.as_ref().map(LanguageRef)
    }

    fn is_uncontrolled(&self) -> bool {
        self.cancellation.is_none()
            && self.timeout_micros == 0
            && self.logger.as_ref().is_none()
    }

    #[cfg(any(unix, windows))]
    fn write_dot(
        parsed: &EngineTree<'static>,
        dot_graph: Option<&mut std::fs::File>,
    ) -> Result<(), ParseFailure> {
        if let Some(output) = dot_graph {
            Tree::append_dot_engine(parsed, output).map_err(|_| {
                ParseFailure::Refused(Refusal {
                    kind: tensor_engine::control::RefusalKind::Resource,
                    phase: Phase::Publish,
                    byte: 0,
                    point: (0, 0),
                    work: 0,
                })
            })?;
        }
        Ok(())
    }

    fn parse_target<'a, 'b>(
        language: Option<&Language>,
        engine: Option<&'b EngineParser<'static>>,
        old: Option<&'a Tree>,
    ) -> Result<(Language, &'b EngineParser<'static>, Option<&'a EngineTree<'static>>), ParseFailure>
    {
        let language = language
            .cloned()
            .ok_or(ParseFailure::Language(LanguageActivationError::MISSING))?;
        let engine = engine.ok_or(ParseFailure::Language(LanguageActivationError::MISSING))?;
        let old = old
            .filter(|tree| tree.language() == language)
            .map(Tree::inner);
        Ok((language, engine, old))
    }

    fn parse_utf8_fast(
        &mut self,
        src: &[u8],
        old: Option<&Tree>,
    ) -> Result<Tree, ParseFailure> {
        let (language, engine, old) =
            Self::parse_target(self.language.as_ref(), self.engine.as_ref(), old)?;
        let parsed = engine.parse(src, old).map_err(ParseFailure::Refused)?;
        #[cfg(any(unix, windows))]
        Self::write_dot(&parsed, self.dot_graph.as_mut())?;
        Ok(Tree::from_engine(language, parsed))
    }

    /// Parse `src`. `None` when no language is set or the engine refused.
    pub fn parse(&mut self, src: impl AsRef<[u8]>, old: Option<&Tree>) -> Option<Tree> {
        self.parse_bytes(src.as_ref(), old).ok()
    }

    /// Native text parsing uses the same validated owner as the safe API.
    pub(super) fn parse_bytes(
        &mut self,
        src: &[u8],
        old: Option<&Tree>,
    ) -> Result<Tree, ParseFailure> {
        if self.is_uncontrolled() {
            return self.parse_utf8_fast(src, old);
        }
        self.invoke(old, None, |engine, old, control| {
            engine.parse_with_control(src, old, control)
        })
    }

    fn invoke(
        &mut self,
        old: Option<&Tree>,
        mut options: Option<ParseOptions<'_>>,
        run: impl FnOnce(
            &EngineParser<'static>,
            Option<&EngineTree<'static>>,
            &Invocation<'_>,
        ) -> Result<EngineTree<'static>, Refusal>,
    ) -> Result<Tree, ParseFailure> {
        let now = Instant::now();
        let (language, engine, old) =
            Self::parse_target(self.language.as_ref(), self.engine.as_ref(), old)?;
        let logger = RefCell::new(self.logger.as_mut());
        let report_progress = options
            .as_ref()
            .is_some_and(|options| options.progress_callback.is_some());
        let observe = |progress: &Progress| {
            if let Some(logger) = logger.borrow_mut().as_mut() {
                let channel = if matches!(progress.phase, Phase::Lex | Phase::Scan) {
                    LogType::Lex
                } else {
                    LogType::Parse
                };
                logger(
                    channel,
                    &format!(
                        "{:?} byte={} work={}",
                        progress.phase, progress.byte, progress.work
                    ),
                );
            }
        };
        let mut progress = |progress: &Progress| {
            options
                .as_mut()
                .and_then(|options| options.progress_callback.as_mut())
                .is_none_or(|callback| {
                    callback(&ParseState {
                        current_byte_offset: progress.byte as usize,
                        has_error: progress.phase == Phase::Recover,
                    })
                    .is_continue()
                })
        };
        let mut control = Invocation::unlimited();
        if let Some(flag) = self.cancellation.as_deref() {
            control = control.with_cancellation(flag);
        }
        if self.timeout_micros != 0 {
            control = control.with_deadline(
                now.checked_add(Duration::from_micros(self.timeout_micros))
                    .unwrap_or(now),
            );
        }
        if logger.borrow().is_some() {
            control = control.with_logger(&observe);
        }
        if report_progress {
            control = control.with_parser_progress(&mut progress);
        }
        let parsed = run(engine, old, &control).map_err(ParseFailure::Refused)?;
        let tree = Tree::from_engine(language, parsed);
        if !control.checkpoint_source_end()
            && let Some(failure) = control.failure()
        {
            return Err(ParseFailure::Refused(failure));
        }
        #[cfg(any(unix, windows))]
        Self::write_dot(tree.inner(), self.dot_graph.as_mut())?;
        Ok(tree)
    }

    /// UTF-16 source whose units are little-endian in memory.
    pub fn parse_utf16_le(&mut self, src: impl AsRef<[u16]>, old: Option<&Tree>) -> Option<Tree> {
        self.invoke(old, None, |engine, old, control| {
            engine.parse_utf16_with_control(src.as_ref(), Endian::Little, old, control)
        })
        .ok()
    }

    /// UTF-16 source whose units are big-endian in memory.
    pub fn parse_utf16_be(&mut self, src: impl AsRef<[u16]>, old: Option<&Tree>) -> Option<Tree> {
        self.invoke(old, None, |engine, old, control| {
            engine.parse_utf16_with_control(src.as_ref(), Endian::Big, old, control)
        })
        .ok()
    }

    /// Callback parse: chunks are requested at increasing offsets until the
    /// callback returns an empty chunk.
    pub fn parse_with<T: AsRef<[u8]>, F: FnMut(usize, Point) -> T>(
        &mut self,
        mut callback: F,
        old: Option<&Tree>,
    ) -> Option<Tree> {
        self.parse_with_options(&mut callback, old, None)
    }

    fn adapt_callback<R>(
        mut callback: impl FnMut(usize, Point) -> R,
    ) -> impl FnMut(u32, tensor_engine::tree::Point) -> R {
        move |offset, point| callback(offset as usize, Point::from_engine(point))
    }

    /// Callback acquisition, decoding and publication share the options' permission.
    pub fn parse_with_options<T: AsRef<[u8]>, F: FnMut(usize, Point) -> T>(
        &mut self,
        callback: F,
        old: Option<&Tree>,
        options: Option<ParseOptions<'_>>,
    ) -> Option<Tree> {
        self.invoke(old, options, |engine, old, control| {
            engine.parse_with_reader_and_control(Self::adapt_callback(callback), old, control)
        })
        .ok()
    }

    /// Decode caller bytes under the same permission used for parsing/publication.
    /// Callback offsets and Points count original-encoding bytes.
    pub fn parse_custom_encoding<D: Decode, T: AsRef<[u8]>, F: FnMut(usize, Point) -> T>(
        &mut self,
        callback: F,
        old: Option<&Tree>,
        options: Option<ParseOptions<'_>>,
    ) -> Option<Tree> {
        self.invoke(old, options, |engine, old, control| {
            engine.parse_with_decoder_and_control::<D, T>(
                Self::adapt_callback(callback),
                old,
                control,
            )
        })
        .ok()
    }

    /// Callback UTF-16 LE parse with options; offsets count bytes.
    pub fn parse_utf16_le_with_options<T: AsRef<[u16]>, F: FnMut(usize, Point) -> T>(
        &mut self,
        callback: F,
        old: Option<&Tree>,
        options: Option<ParseOptions<'_>>,
    ) -> Option<Tree> {
        self.parse_utf16_callback(callback, Endian::Little, old, options)
    }

    /// Callback UTF-16 BE parse with options; offsets count bytes.
    pub fn parse_utf16_be_with_options<T: AsRef<[u16]>, F: FnMut(usize, Point) -> T>(
        &mut self,
        callback: F,
        old: Option<&Tree>,
        options: Option<ParseOptions<'_>>,
    ) -> Option<Tree> {
        self.parse_utf16_callback(callback, Endian::Big, old, options)
    }

    fn parse_utf16_callback<T: AsRef<[u16]>, F: FnMut(usize, Point) -> T>(
        &mut self,
        callback: F,
        endian: Endian,
        old: Option<&Tree>,
        options: Option<ParseOptions<'_>>,
    ) -> Option<Tree> {
        self.invoke(old, options, |engine, old, control| {
            engine.parse_utf16_with_reader_and_control(
                Self::adapt_callback(callback),
                endian,
                old,
                control,
            )
        })
        .ok()
    }

    /// Discard invocation-local work, retaining language, windows and controls.
    pub fn reset(&mut self) {}

    /// Soft timeout in microseconds. Zero is unlimited.
    pub fn set_timeout_micros(&mut self, timeout: u64) {
        self.timeout_micros = timeout;
    }

    /// Configured timeout.
    #[must_use]
    pub fn timeout_micros(&self) -> u64 {
        self.timeout_micros
    }

    /// Restrict parse to `ranges`.
    ///
    /// # Errors
    ///
    /// Returns [`IncludedRangesError`] if `ranges` are overlapping, out of order, or reversed.
    pub fn set_included_ranges(&mut self, ranges: &[Range]) -> Result<(), IncludedRangesError> {
        let converted: Vec<tensor_engine::tree::Range> = ranges
            .iter()
            .enumerate()
            .map(|(index, r)| r.to_engine().ok_or(IncludedRangesError(index)))
            .collect::<Result<_, _>>()?;
        tensor_engine::tree::validate_ranges(&converted)
            .map_err(|err| IncludedRangesError(err.0))?;
        if let Some(engine) = &mut self.engine {
            engine
                .set_included_ranges(&converted)
                .map_err(|err| IncludedRangesError(err.0))?;
        }
        self.included_ranges = converted;
        Ok(())
    }

    /// Current included ranges. An unset parser reports the whole u32 input
    /// window, as reference 0.27.1 does; `set_included_ranges(&[])` restores it.
    #[must_use]
    pub fn included_ranges(&self) -> Vec<Range> {
        if self.included_ranges.is_empty() {
            return vec![Range {
                start_byte: 0,
                end_byte: u32::MAX as usize,
                start_point: Point::new(0, 0),
                end_point: Point::new(u32::MAX as usize, u32::MAX as usize),
            }];
        }
        self.included_ranges
            .iter()
            .copied()
            .map(Range::from_engine)
            .collect()
    }

    /// Retain a shared flag, polled through the final publication check. A nonzero
    /// value cancels the parse. Extension: the reference has no such method.
    pub fn set_cancellation_flag(&mut self, flag: Option<Arc<AtomicUsize>>) {
        self.cancellation = flag;
    }

    /// The same configured flag, not a copy of its current value.
    #[must_use]
    pub fn cancellation_flag(&self) -> Option<&Arc<AtomicUsize>> {
        self.cancellation.as_ref()
    }

    /// Retain an owned, `Send + 'static` observer, as the reference requires.
    /// Messages describe engine progress, not a reference-internal trace.
    pub fn set_logger(&mut self, logger: Option<Logger<'static>>) {
        self.logger.set(logger);
    }

    /// Configured observer.
    #[must_use]
    pub fn logger(&self) -> Option<&Logger<'static>> {
        self.logger.as_ref()
    }

    /// Print the resulting syntax tree as DOT after each subsequent parse,
    /// appended to the end of a seekable file. A descriptor that refuses
    /// writes, such as a read-only file, prints nothing, as in the reference.
    /// Writing starts only after the parse passes its final cancellation,
    /// timeout, progress and work check, so a refused parse writes nothing.
    /// Once writing starts it cannot be revoked. A write error refuses the
    /// parse but may leave partial output. Parsers sharing a destination must
    /// take turns: concurrent graphs interleave, and writers holding separately
    /// opened descriptors without append mode can overwrite each other.
    #[cfg(unix)]
    pub fn print_dot_graphs(&mut self, file: &impl std::os::fd::AsFd) {
        self.dot_graph = std::os::fd::AsFd::as_fd(file)
            .try_clone_to_owned()
            .ok()
            .map(std::fs::File::from)
            .filter(|output| std::io::Write::write(&mut &*output, &[]).is_ok());
    }

    /// Print the resulting syntax tree as DOT after each subsequent parse,
    /// appended to the end of a seekable file. A handle that refuses writes,
    /// such as a read-only file, prints nothing, as in the reference.
    /// Writing starts only after the parse passes its final cancellation,
    /// timeout, progress and work check, so a refused parse writes nothing.
    /// Once writing starts it cannot be revoked. A write error refuses the
    /// parse but may leave partial output. Parsers sharing a destination must
    /// take turns: concurrent graphs interleave, and writers holding separately
    /// opened handles without append mode can overwrite each other.
    #[cfg(windows)]
    pub fn print_dot_graphs(&mut self, file: &impl std::os::windows::io::AsHandle) {
        self.dot_graph = std::os::windows::io::AsHandle::as_handle(file)
            .try_clone_to_owned()
            .ok()
            .map(std::fs::File::from)
            .filter(|output| std::io::Write::write(&mut &*output, &[]).is_ok());
    }

    /// Stop printing DOT graphs.
    pub fn stop_printing_dot_graphs(&mut self) {
        #[cfg(any(unix, windows))]
        {
            self.dot_graph = None;
        }
    }
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

fn state_symbols(language: &Language, state: u16) -> Option<LookaheadRow> {
    let engine = language.engine()?;
    if !engine.public_states.is_empty() {
        return (usize::from(state) < engine.public_states.len())
            .then_some(LookaheadRow::Public(state));
    }
    let state = u32::from(state);
    if state as usize >= engine.table.state_count() {
        return None;
    }
    Some(LookaheadRow::Legacy(
        engine
            .table
            .action_cells(state)
            .filter(|(_, actions)| !actions.is_empty())
            .map(|(symbol, _)| symbol)
            .chain(engine.table.goto_cells(state).map(|(symbol, _)| symbol))
            .collect(),
    ))
}

impl LookaheadIterator {
    /// Iterator over the symbols valid in engine `state` (engine numbering).
    ///
    /// # Errors
    ///
    /// Returns [`LanguageActivationError`] if `language` cannot be activated or `state` is invalid.
    pub fn new(language: &Language, state: u16) -> Result<Self, LanguageActivationError> {
        let language = language.activate()?;
        let symbols = state_symbols(&language, state).ok_or(LanguageActivationError::MISSING)?;
        Ok(Self {
            language,
            symbols,
            next: 0,
            current: None,
        })
    }

    /// The retained language.
    #[must_use]
    pub fn language(&self) -> LanguageRef<'_> {
        LanguageRef(&self.language)
    }

    /// Symbol the iterator is positioned on; `None` before the first `next`,
    /// after exhaustion and after a reset.
    #[must_use]
    pub fn current_symbol(&self) -> Option<u16> {
        self.current
    }

    /// Name of [`Self::current_symbol`].
    #[must_use]
    pub fn current_symbol_name(&self) -> Option<&str> {
        let engine = self.language.engine()?;
        Some(engine.symbol_name(self.current?))
    }

    /// Restart on `language` at `state`; false (unchanged) when either is invalid.
    pub fn reset(&mut self, language: &Language, state: u16) -> bool {
        let Ok(language) = language.activate() else {
            return false;
        };
        let Some(symbols) = state_symbols(&language, state) else {
            return false;
        };
        *self = Self {
            language,
            symbols,
            next: 0,
            current: None,
        };
        true
    }

    /// Restart at `state` on the same language; false (unchanged) when invalid.
    pub fn reset_state(&mut self, state: u16) -> bool {
        let Some(symbols) = state_symbols(&self.language, state) else {
            return false;
        };
        self.symbols = symbols;
        self.next = 0;
        self.current = None;
        true
    }

    /// Consume the remaining symbols as names.
    pub fn iter_names(&mut self) -> impl std::iter::FusedIterator<Item = &str> + '_ {
        let engine = self.language.engine();
        let symbols = &self.symbols;
        let next = &mut self.next;
        let current = &mut self.current;
        std::iter::from_fn(move || {
            let engine = engine?;
            next_lookahead_symbol(engine, symbols, next, current)
                .map(|symbol| engine.symbol_name(symbol))
        })
        .fuse()
    }
}

fn next_lookahead_symbol(
    engine: &tensor_engine::Language,
    symbols: &LookaheadRow,
    next: &mut usize,
    current: &mut Option<u16>,
) -> Option<u16> {
    *current = match symbols {
        LookaheadRow::Public(state) => engine.public_states.symbols(*state)?.nth(*next),
        LookaheadRow::Legacy(row) => row.get(*next).copied(),
    };
    if current.is_some() {
        *next += 1;
    }
    *current
}

impl Iterator for LookaheadIterator {
    type Item = u16;

    fn next(&mut self) -> Option<u16> {
        next_lookahead_symbol(
            self.language.engine()?,
            &self.symbols,
            &mut self.next,
            &mut self.current,
        )
    }
}

impl std::iter::FusedIterator for LookaheadIterator {}
