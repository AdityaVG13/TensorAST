//! Retained parser configuration; all mutable work belongs to an Invocation.
use std::sync::{Arc, atomic::AtomicUsize};
use std::time::{Duration, Instant};

use super::encoding::SourceMap;
use super::reuse::ReuseTrace;
use super::{Endian, Text};
use crate::control::{Invocation, Progress, Refusal};
use crate::language::Language;
use crate::tree::{IncludedRangesError, Range, Tree, validate_ranges};

/// A call-boundary observer retained independently of a particular invocation.
pub type Logger = Arc<dyn Fn(&Progress) + Send + Sync>;

/// How a [`Parser`] retains its grammar: a caller-owned borrow or a
/// reference-counted owner that outlives every caller binding.
#[derive(Clone)]
enum Grammar<'l> {
    /// Caller keeps the prepared grammar alive; zero copy, pointer-stable.
    Borrowed(&'l Language),
    /// The parser holds an owner; parsed trees borrow this allocation.
    Shared(Arc<Language>),
}

impl Grammar<'_> {
    fn as_ref(&self) -> &Language {
        match self {
            Grammar::Borrowed(language) => language,
            Grammar::Shared(owner) => owner,
        }
    }
}

/// Retained grammar and caller configuration, not a suspended parser stack.
///
/// [`Parser::new`] borrows a caller-owned grammar without copying, so
/// [`Parser::language`] stays pointer-equal to the caller's value.
/// [`Parser::new_shared`] retains a reference-counted owner instead: dropping
/// every caller `Arc` keeps parsed trees and compiled queries usable.
/// Every parse of a shared parser clones that owner into the tree, so the tree
/// can outlive the parser; dropping the last tree, query, and parser releases it.
#[derive(Clone)]
pub struct Parser<'l> {
    language: Grammar<'l>,
    ranges: Vec<Range>,
    timeout_micros: u64,
    fuel: u64,
    cancellation: Option<Arc<AtomicUsize>>,
    logger: Option<Logger>,
}
impl<'l> Parser<'l> {
    /// Use a prepared grammar. Preparation is never hidden behind this handle.
    /// The grammar is borrowed without copying; the caller keeps it alive.
    #[must_use]
    pub fn new(language: &'l Language) -> Self {
        Self::retaining(Grammar::Borrowed(language))
    }
    fn retaining(language: Grammar<'l>) -> Self {
        Self {
            language,
            ranges: Vec::new(),
            timeout_micros: 0,
            fuel: u64::MAX,
            cancellation: None,
            logger: None,
        }
    }
    /// The exact retained grammar, not a lookup by name. Pointer-stable while
    /// the grammar is borrowed; owned while shared.
    #[must_use]
    pub fn language(&self) -> &Language {
        self.language.as_ref()
    }
    /// Retain a reference-counted grammar owner instead of borrowing. With no
    /// other `Arc` clones, this parser is the final handle: dropping it
    /// releases the grammar.
    #[must_use]
    pub fn new_shared(owner: Arc<Language>) -> Parser<'static> {
        Parser::retaining(Grammar::Shared(owner))
    }
    /// Select another already prepared grammar, preserving caller configuration.
    /// The grammar is borrowed without copying; the caller keeps it alive.
    pub fn set_language(&mut self, language: &'l Language) {
        self.language = Grammar::Borrowed(language);
    }
    /// Retain a new reference-counted owner, replacing any borrowed grammar.
    pub fn set_language_shared(&mut self, owner: Arc<Language>) {
        self.language = Grammar::Shared(owner);
    }
    /// Store ordered source-byte windows. Empty selects the entire source.
    ///
    /// # Errors
    ///
    /// Returns [`IncludedRangesError`] if `ranges` is unordered or inverted.
    pub fn set_included_ranges(&mut self, ranges: &[Range]) -> Result<(), IncludedRangesError> {
        validate_ranges(ranges)?;
        self.ranges = ranges.to_vec();
        Ok(())
    }
    /// Configured windows, independent of the most recent call.
    #[must_use]
    pub fn included_ranges(&self) -> &[Range] {
        &self.ranges
    }
    /// Maximum duration of each new invocation; zero disables this limit.
    pub fn set_timeout_micros(&mut self, micros: u64) {
        self.timeout_micros = micros;
    }
    /// Configured duration, never a refreshed helper deadline.
    #[must_use]
    pub fn timeout_micros(&self) -> u64 {
        self.timeout_micros
    }
    /// Total allowance of each new invocation, including decoding/publication.
    pub fn set_fuel(&mut self, fuel: u64) {
        self.fuel = fuel;
    }
    /// Retain the caller-owned cancellation flag.
    pub fn set_cancellation_flag(&mut self, flag: Option<Arc<AtomicUsize>>) {
        self.cancellation = flag;
    }
    /// The same configured flag, not a copy of its current value.
    #[must_use]
    pub fn cancellation_flag(&self) -> Option<&Arc<AtomicUsize>> {
        self.cancellation.as_ref()
    }
    /// Retain a progress observer. It cannot grant or renew permission.
    pub fn set_logger(&mut self, logger: Option<Logger>) {
        self.logger = logger;
    }
    /// Configured observer.
    #[must_use]
    pub fn logger(&self) -> Option<&Logger> {
        self.logger.as_ref()
    }
    /// No invocation-local work is retained here; configuration survives reset.
    pub fn reset(&mut self) {}

    fn is_uncontrolled(&self) -> bool {
        self.fuel == u64::MAX
            && self.timeout_micros == 0
            && self.cancellation.is_none()
            && self.logger.is_none()
    }

    fn finish_uncontrolled_source(
        &self,
        source: Arc<SourceMap>,
        old: Option<&Tree<'_>>,
    ) -> Result<(Tree<'l>, ReuseTrace), Refusal> {
        match self.language {
            Grammar::Borrowed(language) => {
                super::parse_source_uncontrolled(language, source, &self.ranges, old)
            }
            Grammar::Shared(ref owner) => {
                let (tree, trace) =
                    super::parse_source_uncontrolled(owner, source, &self.ranges, old)?;
                Ok((tree.with_shared_owner(Arc::clone(owner)), trace))
            }
        }
    }

    /// One parse under the retained configuration; a shared owner moves into the tree.
    fn run<'a>(
        &'a self,
        text: Text<'_>,
        old: Option<&Tree<'_>>,
        progress: Option<&'a mut dyn FnMut(&Progress) -> bool>,
    ) -> Result<(Tree<'l>, ReuseTrace), Refusal> {
        if progress.is_none()
            && self.is_uncontrolled()
            && let Text::Utf8(bytes) = text
            && let Ok(utf8) = std::str::from_utf8(bytes)
        {
            let source = SourceMap::utf8_unobserved(utf8)?;
            return self.finish_uncontrolled_source(source, old);
        }
        let invocation = self.invocation(progress);
        self.run_controlled(text, old, &invocation)
    }

    fn run_controlled(
        &self,
        text: Text<'_>,
        old: Option<&Tree<'_>>,
        invocation: &Invocation<'_>,
    ) -> Result<(Tree<'l>, ReuseTrace), Refusal> {
        let source = match text {
            Text::Utf8(bytes) => SourceMap::utf8(bytes, invocation)?,
            Text::Utf16(units, endian) => SourceMap::utf16(units, endian, invocation)?,
        };
        self.run_source(source, old, invocation)
    }

    fn run_source(
        &self,
        source: Arc<SourceMap>,
        old: Option<&Tree<'_>>,
        invocation: &Invocation<'_>,
    ) -> Result<(Tree<'l>, ReuseTrace), Refusal> {
        match self.language {
            Grammar::Borrowed(language) => {
                super::parse_source(language, source, &self.ranges, old, invocation)
            }
            Grammar::Shared(ref owner) => {
                let (tree, trace) =
                    super::parse_source(owner, source, &self.ranges, old, invocation)?;
                Ok((tree.with_shared_owner(Arc::clone(owner)), trace))
            }
        }
    }

    /// Use an explicit whole-call permission instead of retained per-call controls.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_with_control(
        &self,
        source: &[u8],
        old: Option<&Tree<'_>>,
        control: &Invocation<'_>,
    ) -> Result<Tree<'l>, Refusal> {
        self.run_controlled(Text::Utf8(source), old, control)
            .map(|(tree, _)| tree)
    }

    /// Decode original-order UTF-16 under an explicit whole-call permission.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_utf16_with_control(
        &self,
        source: &[u16],
        endian: Endian,
        old: Option<&Tree<'_>>,
        control: &Invocation<'_>,
    ) -> Result<Tree<'l>, Refusal> {
        self.run_controlled(Text::Utf16(source, endian), old, control)
            .map(|(tree, _)| tree)
    }

    /// Acquire callback chunks, decode and publish under one permission.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_with_reader_and_control<T: AsRef<[u8]>>(
        &self,
        read: impl FnMut(u32, crate::tree::Point) -> T,
        old: Option<&Tree<'_>>,
        control: &Invocation<'_>,
    ) -> Result<Tree<'l>, Refusal> {
        let source = SourceMap::utf8_chunks(read, control)?;
        self.run_source(source, old, control).map(|(tree, _)| tree)
    }

    /// Custom decoding, original-coordinate acquisition and one publication permission.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_with_decoder_and_control<D: super::Decode, T: AsRef<[u8]>>(
        &self,
        read: impl FnMut(u32, crate::tree::Point) -> T,
        old: Option<&Tree<'_>>,
        control: &Invocation<'_>,
    ) -> Result<Tree<'l>, Refusal> {
        let source = SourceMap::custom_chunks::<D, T>(read, control)?;
        self.run_source(source, old, control).map(|(tree, _)| tree)
    }

    /// UTF-16 callback offsets and Points count original-encoding bytes.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_utf16_with_reader_and_control<T: AsRef<[u16]>>(
        &self,
        read: impl FnMut(u32, crate::tree::Point) -> T,
        endian: Endian,
        old: Option<&Tree<'_>>,
        control: &Invocation<'_>,
    ) -> Result<Tree<'l>, Refusal> {
        let source = SourceMap::utf16_chunks(read, endian, control)?;
        self.run_source(source, old, control).map(|(tree, _)| tree)
    }

    fn invocation<'a>(
        &'a self,
        progress: Option<&'a mut dyn FnMut(&Progress) -> bool>,
    ) -> Invocation<'a> {
        let mut invocation = Invocation::new(self.fuel);
        if let Some(flag) = &self.cancellation {
            invocation = invocation.with_cancellation(flag);
        }
        if self.timeout_micros != 0 {
            let now = Instant::now();
            invocation = invocation.with_deadline(
                now.checked_add(Duration::from_micros(self.timeout_micros))
                    .unwrap_or(now),
            );
        }
        if let Some(logger) = &self.logger {
            invocation = invocation.with_logger(logger.as_ref());
        }
        if let Some(progress) = progress {
            invocation = invocation.with_progress(progress);
        }
        invocation
    }
    /// Validate and parse UTF-8, keeping any old tree read-only.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse(&self, source: &[u8], old: Option<&Tree<'l>>) -> Result<Tree<'l>, Refusal> {
        self.run(Text::Utf8(source), old, None)
            .map(|(tree, _)| tree)
    }
    /// [`Parser::parse`] plus the reuse trace of the run that produced the tree.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_with_trace(
        &self,
        source: &[u8],
        old: Option<&Tree<'l>>,
    ) -> Result<(Tree<'l>, ReuseTrace), Refusal> {
        self.run(Text::Utf8(source), old, None)
    }
    /// Parse under the retained configuration and a call-local progress callback.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_with_progress<'a>(
        &'a self,
        source: &[u8],
        old: Option<&Tree<'l>>,
        progress: Option<&'a mut dyn FnMut(&Progress) -> bool>,
    ) -> Result<Tree<'l>, Refusal> {
        self.run(Text::Utf8(source), old, progress)
            .map(|(tree, _)| tree)
    }
    /// Decode units stored in little-endian byte order and retain source-byte coordinates.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_utf16_le(
        &self,
        source: &[u16],
        old: Option<&Tree<'l>>,
    ) -> Result<Tree<'l>, Refusal> {
        self.parse_utf16(source, Endian::Little, old)
    }
    /// Decode units stored in big-endian byte order and retain source-byte coordinates.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_utf16_be(
        &self,
        source: &[u16],
        old: Option<&Tree<'l>>,
    ) -> Result<Tree<'l>, Refusal> {
        self.parse_utf16(source, Endian::Big, old)
    }
    fn parse_utf16(
        &self,
        source: &[u16],
        endian: Endian,
        old: Option<&Tree<'l>>,
    ) -> Result<Tree<'l>, Refusal> {
        self.run(Text::Utf16(source, endian), old, None)
            .map(|(tree, _)| tree)
    }
}

impl Parser<'static> {
    /// Validate and parse UTF-8 into a tree that can outlive the parser: a
    /// shared owner is cloned into it, a borrowed grammar is already `'static`.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when decoding, range checks, or the invocation permission fail.
    pub fn parse_shared(
        &self,
        source: &[u8],
        old: Option<&Tree<'_>>,
    ) -> Result<Tree<'static>, Refusal> {
        self.run(Text::Utf8(source), old, None)
            .map(|(tree, _)| tree)
    }
}
