//! Tree query compilation and ordered execution over the public node API.
//!
//! Predicate calls remain available as data; the cursor also evaluates standard
//! text predicates. Property predicates and unknown directives are caller-owned.
mod types;
pub use types::{
    CaptureQuantifier, Order, Query, QueryCapture, QueryCursor, QueryError, QueryErrorKind,
    QueryMatch, QueryPredicate, QueryPredicateArg, QueryProperty, QueryText, QueryTextProvider,
    TextMode,
};
use types::window;

mod codec;
use codec::pack_text;
mod compile;
mod exec;
pub use exec::QueryWalk;
mod structure;
pub(crate) use structure::QueryStructureIndex;
pub(crate) mod text;
pub use text::{Regex, RegexHorizon};

use crate::Language;
use crate::NodeRef;
use crate::control::{Control, Phase, Refusal, checkpoint};
use std::ops::Range;

impl Query {
    /// Compile a query against the language's vocabulary and productions.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] when the query syntax, node kinds, fields,
    /// captures, predicates, or structural constraints are invalid, or when
    /// the source's regex programs together exceed 16,777,216 transition cells.
    pub fn new(language: &Language, source: &str) -> Result<Self, QueryError> {
        compile::compile(language, source)
    }
    /// Prepare a query for compiler-free use, including its Unicode regex DFAs.
    /// Disabled patterns and captures are retained. The query file is grammar-bound,
    /// deterministic data, not executable code or a runtime grammar compiler.
    #[cfg(feature = "compiler")]
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        codec::encode(self)
    }
    /// Activate a prepared query without regex-syntax or the grammar compiler.
    /// Query syntax/metadata use the same parser as [`Self::new`]; regex programs
    /// are validated and supplied from the query file, never rebuilt or ignored.
    ///
    /// # Errors
    /// A malformed, over-budget or incompatible query file, naming its wire offset.
    /// The format is versioned independently of prepared language files.
    pub fn from_bytes(language: &Language, bytes: &[u8]) -> Result<Self, crate::LangFileError> {
        codec::decode(language, bytes)
    }
    /// Capture names in first-declaration order.
    #[must_use]
    pub fn capture_names(&self) -> &[Box<str>] {
        &self.capture_names
    }
    /// Resolve a capture name.
    #[must_use]
    pub fn capture_index_for_name(&self, name: &str) -> Option<u32> {
        self.capture_names
            .iter()
            .position(|n| &**n == name)
            .and_then(|i| u32::try_from(i).ok())
    }
    /// Number of top-level patterns.
    #[must_use]
    pub fn pattern_count(&self) -> usize {
        self.patterns.len()
    }
    /// First source byte of a pattern.
    #[must_use]
    pub fn start_byte_for_pattern(&self, index: usize) -> usize {
        self.patterns[index].bytes.start
    }
    /// Byte after the pattern, including trailing whitespace and comments.
    #[must_use]
    pub fn end_byte_for_pattern(&self, index: usize) -> usize {
        self.patterns[index].bytes.end
    }
    /// Whether the pattern is anchored to one root node. A top-level standalone
    /// predicate has no root, and neither does a non-local pattern: the
    /// reference reports `((function_item) @f (let_declaration) @l)` as
    /// `rooted=false nonlocal=true` while a one-node pattern stays rooted
    /// (`p09/rows/reference.rows`, `Q.*.pattern.0`). Execution keeps its own
    /// gate (`Pattern::rooted`), so this is a reported fact only (verified against external
    /// 0.27.1 reference observations).
    #[must_use]
    pub fn pattern_is_rooted(&self, index: usize) -> bool {
        self.patterns
            .get(index)
            .is_some_and(|pattern| pattern.rooted && !pattern.non_local)
    }
    /// Whether the pattern can match inside an auxiliary repetition node.
    #[must_use]
    pub fn pattern_is_non_local(&self, index: usize) -> bool {
        self.patterns
            .get(index)
            .is_some_and(|pattern| pattern.non_local)
    }
    /// All predicate and directive calls, including built-in text predicates.
    #[must_use]
    pub fn predicates_for_pattern(&self, index: usize) -> &[QueryPredicate] {
        &self.patterns[index].predicates
    }
    /// Calls not interpreted as standard text or property operations.
    #[must_use]
    pub const fn general_predicates(&self, index: usize) -> &[QueryPredicate] {
        self.patterns.as_slice()[index].general.as_slice()
    }
    /// Property-setting directives.
    #[must_use]
    pub const fn property_settings(&self, index: usize) -> &[QueryProperty] {
        self.patterns.as_slice()[index].settings.as_slice()
    }
    /// Property predicates and their polarity; evaluated by the caller.
    #[must_use]
    pub const fn property_predicates(&self, index: usize) -> &[(QueryProperty, bool)] {
        self.patterns.as_slice()[index].properties.as_slice()
    }
    /// Capture multiplicities for a pattern.
    #[must_use]
    pub const fn capture_quantifiers(&self, index: usize) -> &[CaptureQuantifier] {
        self.patterns.as_slice()[index].quantifiers.as_slice()
    }
    /// Permanently omit a pattern from execution.
    pub fn disable_pattern(&mut self, index: usize) {
        if let Some(p) = self.patterns.get_mut(index) {
            p.disabled = true;
        }
    }
    /// Whether the pattern owning `byte_offset` is guaranteed to match there.
    /// The owner is the nearest pattern starting at or before the offset; with
    /// several patterns the answer is that one pattern's facts, not a union, and
    /// each pattern's facts stop at its own extent. Independent 0.27.1
    /// observations: `corpora/engine-query-v1/guarantee.tsv`.
    #[must_use]
    pub fn is_pattern_guaranteed_at_step(&self, byte_offset: usize) -> bool {
        self.patterns
            .iter()
            .rev()
            .find(|pattern| pattern.bytes.start <= byte_offset)
            .is_some_and(|pattern| {
                pattern
                    .definite_steps
                    .iter()
                    .any(|range| range.contains(&byte_offset))
            })
    }
    /// Recompute text predicates against a caller-provided node text lookup.
    /// A directive-only pattern filters nothing: the reference emits its
    /// matches regardless of the predicate arguments (`lane06-json-standalone-
    /// earlier-capture-predicate`).
    pub fn satisfies_text_predicates<'t, 'l>(
        &self,
        pattern_index: usize,
        captures: &[QueryCapture<'t, 'l>],
        text: QueryTextProvider<'_, 't, 'l>,
    ) -> bool {
        self.patterns.get(pattern_index).is_some_and(|pattern| {
            pattern.directive
                || text::satisfies(
                    pattern,
                    captures,
                    &[],
                    TextMode::Provided,
                    &mut QueryText::Provider(text),
                    None,
                )
        })
    }
    /// Whether the pattern's whole body is a predicate/directive call. Such a
    /// pattern is unrooted and matches every visited node without captures.
    #[doc(hidden)]
    #[must_use]
    pub fn pattern_is_directive(&self, index: usize) -> bool {
        self.patterns
            .get(index)
            .is_some_and(|pattern| pattern.directive)
    }
    /// Omit a capture from returned matches without changing its numeric id.
    pub fn disable_capture(&mut self, name: &str) {
        if let Some(index) = self.capture_index_for_name(name) {
            self.disabled_captures[index as usize] = true;
        }
    }
}

impl QueryCursor {
    /// Restrict matches to intersecting roots; capture iteration also clips captures.
    pub fn set_byte_range(&mut self, range: Range<u32>) {
        self.bytes = window(range.start, range.end, u32::MAX);
    }
    /// Restrict using zero-based rows and byte columns.
    pub fn set_point_range(&mut self, range: Range<(u32, u32)>) {
        let end = if range.end == (0, 0) {
            (u32::MAX, u32::MAX)
        } else {
            range.end
        };
        self.points = if range.start > end {
            (0, 0)..(u32::MAX, u32::MAX)
        } else {
            range.start..end
        };
    }
    /// Keep only matches whose root is contained in the byte range. An empty
    /// `0..0` clears the setting, matching the pinned runtime.
    pub fn set_containing_byte_range(&mut self, range: Range<u32>) {
        self.containing_bytes = (range.end != 0).then_some(range);
    }
    /// Keep only matches whose root is contained in the point range.
    pub fn set_containing_point_range(&mut self, range: Range<(u32, u32)>) {
        self.containing_points = (range.end != (0, 0)).then_some(range);
    }
    /// Keep only matches whose root starts at most `depth` below the search root.
    pub fn set_max_start_depth(&mut self, depth: Option<u32>) {
        self.max_start_depth = depth;
    }
    /// Bound simultaneous incomplete states, not the number of returned matches.
    pub fn set_match_limit(&mut self, limit: u32) {
        self.limit = limit;
    }
    /// Select the predicate text view without changing traversal or coordinates.
    pub fn set_text_mode(&mut self, mode: TextMode) {
        self.text_mode = mode;
    }
    /// The configured limit.
    #[must_use]
    pub fn match_limit(&self) -> u32 {
        self.limit
    }
    /// Whether the previous execution discarded states at the limit.
    #[must_use]
    pub fn did_exceed_match_limit(&self) -> bool {
        self.exceeded
    }
    /// Execute in match-completion order. The source is used by text predicates.
    pub fn matches<'t, 'l>(
        &mut self,
        query: &Query,
        root: NodeRef<'t, 'l>,
        source: &[u8],
    ) -> Vec<QueryMatch<'t, 'l>> {
        self.execute(query, root, source, Order::Match, None)
            .unwrap_or_default()
            .into_iter()
            .map(|(matched, _)| matched)
            .collect()
    }
    /// Execute in capture order. Each pair contains the match and an index into
    /// its capture list, rather than the capture's declaration id.
    pub fn captures<'t, 'l>(
        &mut self,
        query: &Query,
        root: NodeRef<'t, 'l>,
        source: &[u8],
    ) -> Vec<(QueryMatch<'t, 'l>, usize)> {
        self.execute(query, root, source, Order::Capture, None)
            .unwrap_or_default()
    }
    /// Begin an on-demand traversal without reading predicate text or visiting descendants.
    pub fn walk<'q, 't, 'l>(
        &'q mut self,
        query: &'q Query,
        root: NodeRef<'t, 'l>,
        order: Order,
    ) -> QueryWalk<'q, 't, 'l> {
        QueryWalk::new(self, query, root, order, None)
    }
    /// Begin a public pull traversal with cursor notifications.
    #[doc(hidden)]
    pub fn walk_with_cursor_progress<'q, 't, 'l>(
        &'q mut self,
        query: &'q Query,
        root: NodeRef<'t, 'l>,
        order: Order,
    ) -> QueryWalk<'q, 't, 'l> {
        self.walk(query, root, order).with_cursor_progress(root)
    }

    /// Execute privately using the caller's existing invocation permission.
    /// Refusal publishes no matches and leaves cursor settings/status unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when `control` stops query execution.
    pub fn matches_with_control<'t, 'l>(
        &mut self,
        query: &Query,
        root: NodeRef<'t, 'l>,
        source: &[u8],
        control: &dyn Control,
    ) -> Result<Vec<QueryMatch<'t, 'l>>, Refusal> {
        let matches = self.execute(query, root, source, Order::Match, Some(control))?;
        Ok(matches.into_iter().map(|(matched, _)| matched).collect())
    }
    /// Execute privately in capture order with the same invocation permission.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when `control` stops query execution.
    pub fn captures_with_control<'t, 'l>(
        &mut self,
        query: &Query,
        root: NodeRef<'t, 'l>,
        source: &[u8],
        control: &dyn Control,
    ) -> Result<Vec<(QueryMatch<'t, 'l>, usize)>, Refusal> {
        self.execute(query, root, source, Order::Capture, Some(control))
    }
    fn execute<'t, 'l>(
        &mut self,
        query: &Query,
        root: NodeRef<'t, 'l>,
        source: &[u8],
        order: Order,
        control: Option<&dyn Control>,
    ) -> Result<Vec<(QueryMatch<'t, 'l>, usize)>, Refusal> {
        self.execute_with(query, root, source, order, control, QueryText::Source)
    }
    /// Execute with caller-provided text without materializing a second tree.
    ///
    /// # Errors
    ///
    /// Returns [`Refusal`] when `control` stops query execution.
    #[doc(hidden)]
    pub fn execute_with<'t, 'l>(
        &mut self,
        query: &Query,
        root: NodeRef<'t, 'l>,
        source: &[u8],
        order: Order,
        control: Option<&dyn Control>,
        mut text: QueryText<'_, 't, 'l>,
    ) -> Result<Vec<(QueryMatch<'t, 'l>, usize)>, Refusal> {
        if let Some(control) = control {
            root.bind_control(control);
            if !checkpoint(Some(control), Phase::Query, root.start_byte()) {
                return Err(control.refusal());
            }
        }
        let mut private = self.clone();
        let mut walk = QueryWalk::new(&mut private, query, root, order, control);
        let mut results = Vec::new();
        while let Some(row) = walk.pull(source, &mut text, control) {
            results.push(row);
        }
        if let Some(control) = control
            && !checkpoint(Some(control), Phase::Query, root.end_byte())
        {
            return Err(control.refusal());
        }
        self.exceeded = private.exceeded;
        Ok(results)
    }
}

impl Language {
    /// Activate the prepared query pack `name` (`highlights`, `tags`, `locals`,
    /// `injections`, ...) the language file carries; `None` when it has none.
    /// Decoding validates the source and prepared regex programs against this
    /// language without rebuilding the regexes.
    ///
    /// # Errors
    /// A malformed pack or one prepared for another grammar.
    pub fn query_pack(
        &self,
        name: &str,
    ) -> Option<Result<Query, crate::langfile::LangFileError>> {
        self.queries
            .bytes(name)
            .map(|bytes| Query::from_bytes(self, bytes))
    }

    /// Borrow the original query text, including comments and whitespace. Checks
    /// the pack header, grammar binding and text, not its executable query data.
    pub fn query_pack_text(&self, name: &str) -> Option<Result<&str, crate::langfile::LangFileError>> {
        self.queries
            .bytes(name)
            .map(|bytes| pack_text(self, bytes))
    }

    /// Compile `source` against this language and carry it as query pack
    /// `name` in the language file, replacing a pack of the same name.
    ///
    /// # Errors
    /// The query does not compile against this grammar.
    #[cfg(feature = "compiler")]
    pub fn add_query_pack(&mut self, name: &str, source: &str) -> Result<(), QueryError> {
        let bytes = Query::new(self, source)?.to_bytes();
        self.queries.insert(name, bytes);
        Ok(())
    }
}
