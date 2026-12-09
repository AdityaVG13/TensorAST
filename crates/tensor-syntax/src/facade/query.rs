//! Query compilation and cursor execution over the public tree.
use super::types::abi_u32;
use super::{Language, Node, Point};
use crate::capture_names::CaptureNames;
use tensor_engine::query;

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::marker::PhantomData;

use std::rc::Rc;
pub use streaming_iterator::StreamingIterator;
pub use tensor_engine::query::{
    CaptureQuantifier, QueryError, QueryErrorKind, QueryPredicate, QueryPredicateArg, QueryProperty,
};

/// Compiled query against one activated language.
#[derive(Clone, Debug)]
pub struct Query {
    inner: query::Query,
    names: CaptureNames,
}

impl Query {
    /// Compile `source` against `language`. The language must have a language file.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] if `language` has no language file or `source` is invalid.
    pub fn new(language: &Language, source: &str) -> Result<Self, QueryError> {
        let engine = language.activated_engine().map_err(|error| QueryError {
            kind: QueryErrorKind::Language,
            row: 0,
            column: 0,
            offset: 0,
            message: error.to_string(),
        })?;
        let inner = query::Query::new(&engine, source)?;
        Ok(Self::from_engine(inner))
    }

    /// Wrap an engine query (a language file's prepared pack).
    pub(super) fn from_engine(inner: query::Query) -> Self {
        let names = CaptureNames::new(inner.capture_names().to_vec());
        Self { inner, names }
    }

    /// Capture names in first-declaration order.
    #[must_use]
    pub const fn capture_names(&self) -> &[&str] {
        self.names.get()
    }

    /// Resolve a capture name.
    #[must_use]
    pub fn capture_index_for_name(&self, name: &str) -> Option<u32> {
        self.inner.capture_index_for_name(name)
    }

    /// Number of top-level patterns.
    #[must_use]
    pub fn pattern_count(&self) -> usize {
        self.inner.pattern_count()
    }

    /// Capture name at `index`.
    #[must_use]
    pub fn capture_name(&self, index: u32) -> Option<&str> {
        self.inner.capture_names().get(index as usize).map(|s| &**s)
    }

    /// First source byte of pattern `index`.
    #[must_use]
    pub fn start_byte_for_pattern(&self, index: usize) -> usize {
        self.inner.start_byte_for_pattern(index)
    }

    /// Byte after pattern `index`, including trailing whitespace and comments.
    #[must_use]
    pub fn end_byte_for_pattern(&self, index: usize) -> usize {
        self.inner.end_byte_for_pattern(index)
    }

    /// Whether pattern `index` is anchored to one root node. A standalone
    /// top-level predicate has no root.
    #[must_use]
    pub fn is_pattern_rooted(&self, index: usize) -> bool {
        self.inner.pattern_is_rooted(index)
    }

    /// Whether pattern `index` can match outside one root. Every pinned shape
    /// measured false; a standalone predicate is unrooted but still local.
    #[must_use]
    pub fn is_pattern_non_local(&self, index: usize) -> bool {
        self.inner.pattern_is_non_local(index)
    }

    /// Capture multiplicities of pattern `index`, by capture id.
    #[must_use]
    pub const fn capture_quantifiers(&self, index: usize) -> &[CaptureQuantifier] {
        self.inner.capture_quantifiers(index)
    }

    /// `#is?`/`#is-not?` properties of pattern `index` with their polarity.
    #[must_use]
    pub const fn property_predicates(&self, index: usize) -> &[(QueryProperty, bool)] {
        self.inner.property_predicates(index)
    }

    /// `#set!` properties of pattern `index`.
    #[must_use]
    pub const fn property_settings(&self, index: usize) -> &[QueryProperty] {
        self.inner.property_settings(index)
    }

    /// Predicates of pattern `index` that are not built-in text or property operations.
    #[must_use]
    pub const fn general_predicates(&self, index: usize) -> &[QueryPredicate] {
        self.inner.general_predicates(index)
    }

    /// Omit capture `name` from results; its id is unchanged.
    pub fn disable_capture(&mut self, name: &str) {
        self.inner.disable_capture(name);
    }

    /// Omit pattern `index` from execution.
    pub fn disable_pattern(&mut self, index: usize) {
        self.inner.disable_pattern(index);
    }

    /// Independent mutable copy of this query.
    #[must_use]
    pub fn deep_clone(&self) -> Self {
        Self::from_engine(self.inner.clone())
    }

    /// Whether the pattern is guaranteed at this source step.
    #[must_use]
    pub fn is_pattern_guaranteed_at_step(&self, byte_offset: usize) -> bool {
        self.inner.is_pattern_guaranteed_at_step(byte_offset)
    }
}

/// Caller-owned source text for query predicates.
pub trait TextProvider<I: AsRef<[u8]>> {
    /// Iterator over byte chunks covering the node.
    type I: Iterator<Item = I>;
    /// Whether this provider is the direct source buffer rather than a custom view.
    #[doc(hidden)]
    const DIRECT_SOURCE: bool = false;
    /// Direct source bytes, when this provider is a plain buffer.
    #[doc(hidden)]
    fn source_bytes(&self) -> Option<&[u8]> {
        None
    }
    /// Supply the node's text in caller coordinates.
    fn text(&mut self, node: Node<'_>) -> Self::I;
}

impl<'a> TextProvider<&'a [u8]> for &'a [u8] {
    const DIRECT_SOURCE: bool = true;
    fn source_bytes(&self) -> Option<&[u8]> {
        Some(self)
    }
    type I = std::iter::Once<&'a [u8]>;
    fn text(&mut self, node: Node<'_>) -> Self::I {
        std::iter::once(self.get(node.byte_range()).unwrap_or_default())
    }
}

impl<'a> TextProvider<&'a [u8]> for &'a str {
    const DIRECT_SOURCE: bool = true;
    fn source_bytes(&self) -> Option<&[u8]> {
        Some(self.as_bytes())
    }
    type I = std::iter::Once<&'a [u8]>;
    fn text(&mut self, node: Node<'_>) -> Self::I {
        std::iter::once(self.as_bytes().get(node.byte_range()).unwrap_or_default())
    }
}

impl<'a> TextProvider<&'a [u8]> for &'a String {
    const DIRECT_SOURCE: bool = true;
    fn source_bytes(&self) -> Option<&[u8]> {
        Some(self.as_bytes())
    }
    type I = std::iter::Once<&'a [u8]>;
    fn text(&mut self, node: Node<'_>) -> Self::I {
        std::iter::once(self.as_bytes().get(node.byte_range()).unwrap_or_default())
    }
}

impl<'a> TextProvider<&'a [u8]> for &'a Vec<u8> {
    const DIRECT_SOURCE: bool = true;
    fn source_bytes(&self) -> Option<&[u8]> {
        Some(self.as_slice())
    }
    type I = std::iter::Once<&'a [u8]>;
    fn text(&mut self, node: Node<'_>) -> Self::I {
        std::iter::once(self.as_slice().get(node.byte_range()).unwrap_or_default())
    }
}

impl<F, R, I> TextProvider<I> for F
where
    F: FnMut(Node<'_>) -> R,
    R: Iterator<Item = I>,
    I: AsRef<[u8]>,
{
    type I = R;
    fn text(&mut self, node: Node<'_>) -> Self::I {
        self(node)
    }
}

/// One captured node.
#[derive(Clone, Copy, Debug)]
pub struct QueryCapture<'a> {
    /// Matched node.
    pub node: Node<'a>,
    /// Capture-name index.
    pub index: u32,
}

/// One match.
#[derive(Clone)]
pub struct QueryMatch<'query, 'tree, C = &'query [QueryCapture<'tree>]> {
    /// Index of the top-level pattern.
    pub pattern_index: usize,
    /// Captured nodes.
    pub captures: C,
    names: CaptureNames,
    directive: bool,
    id: u32,
    root: Node<'tree>,
    removed: Rc<RefCell<BTreeSet<u32>>>,
    lifetime: PhantomData<&'query Query>,
}

/// Snapshot of query execution progress.
#[derive(Clone, Copy, Debug, Default)]
pub struct QueryCursorState {
    current_byte_offset: usize,
}

impl QueryCursorState {
    /// Current source byte offset.
    #[must_use]
    pub const fn current_byte_offset(&self) -> usize {
        self.current_byte_offset
    }
}

/// Query execution progress permission.
pub type QueryCursorOptions<'a> = super::types::ProgressOptions<'a, QueryCursorState>;

/// A result of `Tree::query`, which outlives its temporary execution cursor.
pub type OwnedQueryMatch<'tree> = QueryMatch<'static, 'tree, Box<[QueryCapture<'tree>]>>;

impl<C: std::fmt::Debug> std::fmt::Debug for QueryMatch<'_, '_, C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "QueryMatch {{ id: {}, pattern_index: {}, captures: {:?} }}",
            self.id, self.pattern_index, self.captures
        )
    }
}

impl<'tree, C> QueryMatch<'_, 'tree, C> {
    fn project(
        m: query::QueryMatch<'tree, 'static>,
        query: &Query,
        root: Node<'tree>,
        removed: &Rc<RefCell<BTreeSet<u32>>>,
        store: impl FnOnce(std::vec::IntoIter<query::QueryCapture<'tree, 'static>>) -> C,
    ) -> Self {
        Self {
            pattern_index: m.pattern_index,
            captures: store(m.captures.into_iter()),
            directive: query.inner.pattern_is_directive(m.pattern_index),
            names: query.names.clone(),
            id: m.id,
            root: root.with_inner(m.root),
            removed: Rc::clone(removed),
            lifetime: PhantomData,
        }
    }
}

fn project_captures<'tree>(
    root: Node<'tree>,
    captures: std::vec::IntoIter<query::QueryCapture<'tree, 'static>>,
) -> impl ExactSizeIterator<Item = QueryCapture<'tree>> {
    captures.map(move |c| QueryCapture {
        node: root.with_inner(c.node),
        index: c.index,
    })
}

impl<'tree> OwnedQueryMatch<'tree> {
    /// Captures retained by this owned match.
    #[must_use]
    pub const fn captures(&self) -> &[QueryCapture<'tree>] {
        &self.captures
    }
}

impl<'query, 'tree> QueryMatch<'query, 'tree> {
    /// Captures retained until the cursor can execute another query.
    #[must_use]
    pub const fn captures(&self) -> &'query [QueryCapture<'tree>] {
        self.captures
    }
}

impl<'tree, C: AsRef<[QueryCapture<'tree>]>> QueryMatch<'_, 'tree, C> {
    /// Stable identity within this execution.
    #[must_use]
    pub const fn id(&self) -> u32 {
        self.id
    }

    /// Remove this match from subsequent results.
    pub fn remove(&self) {
        self.removed.borrow_mut().insert(self.id);
    }

    /// Recheck this match's text predicates with a caller-provided source.
    pub fn satisfies_text_predicates<I: AsRef<[u8]>>(
        &self,
        query: &Query,
        _buffer1: &mut Vec<u8>,
        _buffer2: &mut Vec<u8>,
        text_provider: &mut impl TextProvider<I>,
    ) -> bool {
        let captures: Vec<_> = self
            .captures
            .as_ref()
            .iter()
            .map(|capture| query::QueryCapture {
                node: capture.node.inner(),
                index: capture.index,
            })
            .collect();
        let mut text = |node: tensor_engine::NodeRef<'tree, 'static>| {
            let node = self
                .captures
                .as_ref()
                .first()
                .map(|capture| capture.node)?
                .with_inner(node);
            Some(provider_text(text_provider, node))
        };
        query
            .inner
            .satisfies_text_predicates(self.pattern_index, &captures, &mut text)
    }

    /// Nodes captured under capture id `capture_ix`, in capture order.
    pub fn nodes_for_capture_index(
        &self,
        capture_ix: u32,
    ) -> impl Iterator<Item = Node<'tree>> + '_ {
        self.captures
            .as_ref()
            .iter()
            .filter(move |c| c.index == capture_ix)
            .map(|c| c.node)
    }

    /// A directive-only pattern matches every node under the cursor and no
    /// cursor window filters it (`lane06-json-standalone-*`).
    fn is_directive(&self) -> bool {
        self.directive
    }

    /// First capture named `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Node<'tree>> {
        let index = self.names.get().iter().position(|n| *n == name)?;
        self.captures
            .as_ref()
            .iter()
            .find(|c| c.index as usize == index)
            .map(|c| c.node)
    }
}

fn intersects_bytes(node: Node<'_>, range: &std::ops::Range<usize>) -> bool {
    let start = node.start_byte();
    let end = node.end_byte();
    (end > range.start || (end == start && end == range.start)) && start < range.end
}

fn intersects_points(node: Node<'_>, range: &std::ops::Range<Point>) -> bool {
    let start = node.start_position();
    let end = node.end_position();
    (end > range.start || (end == start && end == range.start)) && start < range.end
}

struct Rows<'q, 't, 'options, T> {
    walk: query::QueryWalk<'q, 't, 'static>,
    options: QueryCursorOptions<'options>,
    root: Node<'t>,
    query: &'q Query,
    arena: &'q bumpalo::Bump,
    removed: Rc<RefCell<BTreeSet<u32>>>,
    provider: T,
}

fn provider_text<I: AsRef<[u8]>>(provider: &mut impl TextProvider<I>, node: Node<'_>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for chunk in provider.text(node) {
        bytes.extend_from_slice(chunk.as_ref());
    }
    bytes
}

fn with_text<'t, T: TextProvider<I>, I: AsRef<[u8]>, R>(
    root: Node<'t>,
    provider: &mut T,
    run: impl FnOnce(&[u8], query::QueryText<'_, 't, 'static>) -> R,
) -> R {
    let inner = root.inner();
    if T::DIRECT_SOURCE {
        run(
            provider
                .source_bytes()
                .unwrap_or_else(|| inner.tree_source_bytes()),
            query::QueryText::Source,
        )
    } else {
        let mut lookup = |node| Some(provider_text(provider, root.with_inner(node)));
        run(
            root.inner().tree_source_bytes(),
            query::QueryText::Provider(&mut lookup),
        )
    }
}

impl<'q, 't, T> Rows<'q, 't, '_, T> {
    fn next<I: AsRef<[u8]>>(&mut self) -> Option<(QueryMatch<'q, 't>, usize)>
    where
        T: TextProvider<I>,
    {
        let callback = &mut self.options.progress_callback;
        let (matched, index) = with_text(self.root, &mut self.provider, |source, text| {
            if let Some(callback) = callback {
                self.walk.next_with_progress(source, text, &mut |byte| {
                    callback(&QueryCursorState {
                        current_byte_offset: byte as usize,
                    })
                    .is_continue()
                })
            } else {
                self.walk.next_with(source, text)
            }
        })?;
        let row = QueryMatch::project(matched, self.query, self.root, &self.removed, |captures| {
            &*self
                .arena
                .alloc_slice_fill_iter(project_captures(self.root, captures))
        });
        Some((row, index))
    }
}

/// Iterator over matches.
pub struct QueryMatches<'query, 'tree, 'options, T: TextProvider<I>, I: AsRef<[u8]>> {
    inner: Rows<'query, 'tree, 'options, T>,
    current: Option<QueryMatch<'query, 'tree>>,
    range: Option<std::ops::Range<usize>>,
    points: Option<std::ops::Range<Point>>,
    provider: PhantomData<(T, I, &'options ())>,
}

impl<'query, 'tree, T: TextProvider<I>, I: AsRef<[u8]>> StreamingIterator
    for QueryMatches<'query, 'tree, '_, T, I>
{
    type Item = QueryMatch<'query, 'tree>;
    fn advance(&mut self) {
        loop {
            self.current = self.inner.next().map(|(matched, _)| matched);
            let Some(matched) = &self.current else { break };
            let windowed = !matched.is_directive()
                && (self
                    .range
                    .as_ref()
                    .is_some_and(|r| !intersects_bytes(matched.root, r))
                    || self
                        .points
                        .as_ref()
                        .is_some_and(|r| !intersects_points(matched.root, r)));
            if matched.removed.borrow().contains(&matched.id) || windowed {
                continue;
            }
            break;
        }
    }
    fn get(&self) -> Option<&Self::Item> {
        self.current.as_ref()
    }
}

impl<T: TextProvider<I>, I: AsRef<[u8]>> streaming_iterator::StreamingIteratorMut
    for QueryMatches<'_, '_, '_, T, I>
{
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.current.as_mut()
    }
}

impl<T: TextProvider<I>, I: AsRef<[u8]>> QueryMatches<'_, '_, '_, T, I> {
    /// Restrict subsequent matches to intersecting roots.
    pub fn set_byte_range(&mut self, range: std::ops::Range<usize>) {
        let range = super::types::abi_byte_range(range);
        if self
            .current
            .as_ref()
            .is_some_and(|m| !m.is_directive() && !intersects_bytes(m.root, &range))
        {
            self.current = None;
        }
        self.range = Some(range);
    }

    /// Restrict subsequent matches to roots intersecting the point range.
    pub fn set_point_range(&mut self, range: std::ops::Range<Point>) {
        let range = super::types::abi_point_range(range);
        if self
            .current
            .as_ref()
            .is_some_and(|m| !m.is_directive() && !intersects_points(m.root, &range))
        {
            self.current = None;
        }
        self.points = Some(range);
    }
}

/// Iterator over captures in capture order: each item is a match and the
/// position of the capture within that match's capture list.
pub struct QueryCaptures<'query, 'tree, 'options, T: TextProvider<I>, I: AsRef<[u8]>> {
    inner: Rows<'query, 'tree, 'options, T>,
    current: Option<(QueryMatch<'query, 'tree>, usize)>,
    range: Option<std::ops::Range<usize>>,
    points: Option<std::ops::Range<Point>>,
    provider: PhantomData<(T, I, &'options ())>,
}

impl<'query, 'tree, T: TextProvider<I>, I: AsRef<[u8]>> StreamingIterator
    for QueryCaptures<'query, 'tree, '_, T, I>
{
    type Item = (QueryMatch<'query, 'tree>, usize);
    fn advance(&mut self) {
        loop {
            self.current = self.inner.next();
            let Some((matched, index)) = &mut self.current else {
                break;
            };
            let in_range = self.range.as_ref().is_none_or(|range| {
                matched
                    .captures
                    .get(*index)
                    .is_some_and(|capture| intersects_bytes(capture.node, range))
            }) && self.points.as_ref().is_none_or(|range| {
                matched
                    .captures
                    .get(*index)
                    .is_some_and(|capture| intersects_points(capture.node, range))
            });
            if !in_range || matched.removed.borrow().contains(&matched.id) {
                continue;
            }
            break;
        }
    }
    fn get(&self) -> Option<&Self::Item> {
        self.current.as_ref()
    }
}

impl<T: TextProvider<I>, I: AsRef<[u8]>> streaming_iterator::StreamingIteratorMut
    for QueryCaptures<'_, '_, '_, T, I>
{
    fn get_mut(&mut self) -> Option<&mut Self::Item> {
        self.current.as_mut()
    }
}

impl<T: TextProvider<I>, I: AsRef<[u8]>> QueryCaptures<'_, '_, '_, T, I> {
    /// Restrict subsequent captures to the selected capture's extent.
    pub fn set_byte_range(&mut self, range: std::ops::Range<usize>) {
        let range = super::types::abi_byte_range(range);
        let keep = self.current.as_ref().is_none_or(|(matched, index)| {
            matched
                .captures
                .get(*index)
                .is_some_and(|capture| intersects_bytes(capture.node, &range))
        });
        self.range = Some(range);
        if !keep {
            self.current = None;
        }
    }

    /// Restrict subsequent captures to the selected capture's point extent.
    pub fn set_point_range(&mut self, range: std::ops::Range<Point>) {
        let range = super::types::abi_point_range(range);
        let keep = self.current.as_ref().is_none_or(|(matched, index)| {
            matched
                .captures
                .get(*index)
                .is_some_and(|capture| intersects_points(capture.node, &range))
        });
        self.points = Some(range);
        if !keep {
            self.current = None;
        }
    }
}

/// Query execution settings.
#[derive(Debug, Default)]
pub struct QueryCursor {
    inner: query::QueryCursor,
    // Heterogeneous lifetimes, not erased references: allocation borrows the
    // cursor and every stored capture is Copy. Only exclusive access resets it.
    captures: std::sync::Mutex<bumpalo::Bump>,
}

impl Clone for QueryCursor {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            captures: std::sync::Mutex::default(),
        }
    }
}

impl QueryCursor {
    /// Unrestricted cursor.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: query::QueryCursor::new(),
            captures: std::sync::Mutex::default(),
        }
    }

    fn execute<'q, 't, 'options, T: TextProvider<I>, I: AsRef<[u8]>>(
        &'q mut self,
        query: &'q Query,
        root: Node<'t>,
        provider: T,
        options: QueryCursorOptions<'options>,
        order: query::Order,
    ) -> Rows<'q, 't, 'options, T> {
        let arena = self
            .captures
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        arena.reset();
        let native = T::DIRECT_SOURCE
            && provider
                .source_bytes()
                .is_some_and(|bytes| root.inner().is_retained_source(bytes));
        self.inner.set_text_mode(if native {
            query::TextMode::Native
        } else {
            query::TextMode::Provided
        });
        let walk = if options.progress_callback.is_some() {
            self.inner
                .walk_with_cursor_progress(&query.inner, root.inner(), order)
        } else {
            self.inner.walk(&query.inner, root.inner(), order)
        };
        Rows {
            walk,
            options,
            query,
            root,
            provider,
            arena,
            removed: Rc::new(RefCell::new(BTreeSet::new())),
        }
    }

    pub(super) fn matches_owned<'tree>(
        &mut self,
        query: &Query,
        root: Node<'tree>,
        source: &[u8],
    ) -> Vec<OwnedQueryMatch<'tree>> {
        self.inner
            .set_text_mode(if root.inner().is_retained_source(source) {
                query::TextMode::Native
            } else {
                query::TextMode::Provided
            });
        let removed = Rc::new(RefCell::new(BTreeSet::new()));
        self.inner
            .matches(&query.inner, root.inner(), source)
            .into_iter()
            .map(|m| {
                QueryMatch::project(m, query, root, &removed, |captures| {
                    project_captures(root, captures).collect()
                })
            })
            .collect()
    }

    /// Execute in match-completion order.
    pub fn matches<'query, 'cursor: 'query, 'tree, T, I>(
        &'cursor mut self,
        query: &'query Query,
        root: Node<'tree>,
        source: T,
    ) -> QueryMatches<'query, 'tree, 'static, T, I>
    where
        T: TextProvider<I>,
        I: AsRef<[u8]>,
    {
        self.matches_with_options(query, root, source, QueryCursorOptions::new())
    }

    /// Execute in match-completion order with progress options.
    pub fn matches_with_options<'query, 'cursor: 'query, 'tree, 'options, T, I>(
        &'cursor mut self,
        query: &'query Query,
        root: Node<'tree>,
        source: T,
        options: QueryCursorOptions<'options>,
    ) -> QueryMatches<'query, 'tree, 'options, T, I>
    where
        T: TextProvider<I>,
        I: AsRef<[u8]>,
    {
        QueryMatches {
            inner: self.execute(query, root, source, options, query::Order::Match),
            current: None,
            range: None,
            points: None,
            provider: PhantomData,
        }
    }

    /// Execute in capture order with progress options.
    pub fn captures_with_options<'query, 'cursor: 'query, 'tree, 'options, T, I>(
        &'cursor mut self,
        query: &'query Query,
        root: Node<'tree>,
        source: T,
        options: QueryCursorOptions<'options>,
    ) -> QueryCaptures<'query, 'tree, 'options, T, I>
    where
        T: TextProvider<I>,
        I: AsRef<[u8]>,
    {
        QueryCaptures {
            inner: self.execute(query, root, source, options, query::Order::Capture),
            current: None,
            range: None,
            points: None,
            provider: PhantomData,
        }
    }

    /// Execute in capture order.
    pub fn captures<'query, 'cursor: 'query, 'tree, T, I>(
        &'cursor mut self,
        query: &'query Query,
        root: Node<'tree>,
        source: T,
    ) -> QueryCaptures<'query, 'tree, 'static, T, I>
    where
        T: TextProvider<I>,
        I: AsRef<[u8]>,
    {
        self.captures_with_options(query, root, source, QueryCursorOptions::new())
    }

    /// Restrict matches to intersecting roots.
    pub fn set_byte_range(&mut self, range: std::ops::Range<usize>) -> &mut Self {
        self.inner
            .set_byte_range(abi_u32(range.start)..abi_u32(range.end));
        self
    }

    /// Restrict matches to roots intersecting the point range.
    pub fn set_point_range(&mut self, range: std::ops::Range<Point>) -> &mut Self {
        self.inner
            .set_point_range(range.start.to_engine()..range.end.to_engine());
        self
    }

    /// Keep only matches whose root is contained in the byte range. `0..0`
    /// clears the setting.
    pub fn set_containing_byte_range(&mut self, range: std::ops::Range<usize>) -> &mut Self {
        self.inner
            .set_containing_byte_range(abi_u32(range.start)..abi_u32(range.end));
        self
    }

    /// Keep only matches whose root is contained in the point range.
    pub fn set_containing_point_range(&mut self, range: std::ops::Range<Point>) -> &mut Self {
        self.inner
            .set_containing_point_range(range.start.to_engine()..range.end.to_engine());
        self
    }

    /// Keep only matches whose root starts at most `depth` below the search root.
    pub fn set_max_start_depth(&mut self, depth: Option<u32>) -> &mut Self {
        self.inner.set_max_start_depth(depth);
        self
    }

    /// Whether the previous execution discarded states at the match limit.
    #[must_use]
    pub fn did_exceed_match_limit(&self) -> bool {
        self.inner.did_exceed_match_limit()
    }

    /// Configured match limit.
    #[must_use]
    pub fn match_limit(&self) -> u32 {
        self.inner.match_limit()
    }

    /// Bound incomplete states.
    pub fn set_match_limit(&mut self, limit: u32) {
        self.inner.set_match_limit(limit);
    }
}
