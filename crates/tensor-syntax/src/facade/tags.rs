//! Code navigation tags: the `tree-sitter-tags` 0.27.1 contract over our query
//! matches.
//!
//! [`TagsConfiguration`], [`TagsContext`], [`Tag`] and [`Error`] mirror the
//! reference crate's shape; [`Tree::tags`](super::Tree::tags) is a convenience
//! over the same core. Behaviour was observed black-box on the reference
//! (`corpora/engine-tags-v1/README.md` records the probes and the transcripts):
//!
//! - Per match, role = last `definition.*`/`reference.*` capture and name = last
//!   `name`/`ignore` capture. No name, or a zero-width name, yields nothing. A
//!   match with an `ignore` capture but no role yields a placeholder entry.
//! - Entries queue by name start; an entry is released once a later name starts
//!   at or after its end; an equal name range keeps the lower pattern.
//! - Syntax types are the role suffixes numbered in capture-declaration order;
//!   id 0 is the first, and the placeholder uses it.
//! - `docs` joins the pattern's `@doc` captures, in match order, with `\n`
//!   after `#strip!` deleted every match of its pattern from each capture (see
//!   [`super::strip`]). `#select-adjacent!` keeps only captures whose text ends
//!   at most one line before the named capture starts; `None` when no capture
//!   survives.
//! - `span` is the name's points, `line_range` the whitespace-trimmed extent of
//!   the line the name starts on, and `utf16_column_range` the name's offsets in
//!   UTF-16 code units from that line's start. Placeholders report zeroes and
//!   `usize::MAX..usize::MAX` for `range`.
//! - The locals query is compiled and validated by the same capture rules but
//!   has no observable effect on the emitted tags (probes: `@local.*` captures
//!   inside the tags query and every shipped `locals.scm`, with and without
//!   definitions in scope, change nothing). The cancellation flag is likewise
//!   inert in the reference's `generate_tags`; both stay in the signature.
use super::types::line_starts;
use super::{Language, LanguageError, Node, Point, Query, QueryCursor, QueryError};
use std::fmt;
use std::ops::Range;
use std::sync::atomic::AtomicUsize;
use crate::StreamingIterator;

/// One tag.
///
/// The eight reference fields come first; `syntax_type` is this crate's
/// extension, the role suffix `syntax_type_id` names, for consumers that build
/// tag output without holding the configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// Matched construct, joined with the name range when the name lies outside.
    pub range: Range<usize>,
    /// The `@name` (or `@ignore`) node.
    pub name_range: Range<usize>,
    /// Whitespace-trimmed extent of the line the name starts on.
    pub line_range: Range<usize>,
    /// The name's start and end points.
    pub span: Range<Point>,
    /// The name's offsets, in UTF-16 code units, from its line's start.
    pub utf16_column_range: Range<usize>,
    /// The joined `@doc` text, before the name when the pack selects adjacency.
    pub docs: Option<String>,
    /// `@definition.*` rather than `@reference.*`.
    pub is_definition: bool,
    /// Index into [`TagsConfiguration::syntax_type_name`].
    pub syntax_type_id: u32,
    /// Role suffix of `syntax_type_id`, e.g. `function`.
    pub syntax_type: Box<str>,
}

/// How one capture names a tag's role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamedCapture {
    /// Syntax type the capture's role suffix was numbered with.
    pub syntax_type_id: u32,
    /// Whether the capture is a definition rather than a reference.
    pub is_definition: bool,
}

/// Why a tags configuration, a locals query or tag generation failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A query did not compile against the language.
    Query(QueryError),
    /// A `#strip!` pattern is outside the supported regular-expression subset
    /// (the reference's full pattern language), carrying its reason.
    Regex(Box<str>),
    /// The reference's cancellation outcome; never produced, as in 0.27.1.
    Cancelled,
    /// The runtime refuses the language (version or parseability).
    InvalidLanguage(LanguageError),
    /// A capture outside the tags contract, naming the first such capture.
    InvalidCapture(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Query(error) => write!(f, "query: {error}"),
            Self::Regex(reason) => write!(f, "strip pattern: {reason}"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::InvalidLanguage(error) => write!(f, "language: {error}"),
            Self::InvalidCapture(name) => write!(f, "invalid capture @{name}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<QueryError> for Error {
    fn from(error: QueryError) -> Self {
        Self::Query(error)
    }
}

impl From<LanguageError> for Error {
    fn from(error: LanguageError) -> Self {
        Self::InvalidLanguage(error)
    }
}

/// Why [`Tree::tags`](super::Tree::tags) produced no tags: the language ships no
/// tags pack, or the engine refused the configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagsError {
    /// The language carries no tags pack.
    NoPack,
    /// The configuration or the parse was refused.
    Refused(Error),
}

impl fmt::Display for TagsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPack => f.write_str("the language carries no tags pack"),
            Self::Refused(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for TagsError {}

/// A tags query and its locals query, compiled against one language.
#[derive(Clone, Debug)]
pub struct TagsConfiguration {
    /// The language the queries were compiled for.
    pub language: Language,
    /// The compiled tags query.
    pub query: Query,
    locals: Option<Query>,
    roles: Vec<Option<NamedCapture>>,
    name: Option<u32>,
    ignore: Option<u32>,
    doc: Option<u32>,
    syntax_types: Vec<Box<str>>,
    patterns: Vec<PatternRules>,
}

/// A compiled tags configuration plus the parser its context owns.
#[derive(Default)]
pub struct TagsContext {
    /// The parser the context parses with, as in the reference.
    pub parser: super::Parser,
}

/// Per-pattern `@doc` handling and the `local` property.
#[derive(Clone, Debug, Default)]
struct PatternRules {
    strips: Vec<(u32, super::strip::Strip)>,
    adjacent: Vec<(u32, u32)>,
    /// `#is-not? local [@capture]`: drop the match when the name (or the named
    /// capture) is a local variable. `#is? local` was measured inert.
    local: LocalRule,
}

/// Which node the `local` property asks about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum LocalRule {
    /// No `#is-not? local` on the pattern.
    #[default]
    Off,
    /// The match's name node.
    Name,
    /// The node of this capture.
    Capture(u32),
}

impl TagsConfiguration {
    /// Compile `tags_query` and `locals_query` for `language`.
    ///
    /// # Errors
    /// A query that does not compile, a capture outside the tags contract, or a
    /// `#strip!` pattern outside the supported subset.
    pub fn new(
        language: Language,
        tags_query: &str,
        locals_query: &str,
    ) -> Result<Self, Error> {
        let query = Query::new(&language, tags_query)?;
        let locals = if locals_query.trim().is_empty() {
            None
        } else {
            let locals = Query::new(&language, locals_query)?;
            validate(&locals)?;
            Some(locals)
        };
        Self::from_queries(language, query, locals)
    }
}

impl TagsConfiguration {
    /// Assemble from compiled queries: the shipped pack route, which must not
    /// recompile query text it already carries. A shipped locals pack the
    /// contract refuses is not supplied — the reference then yields no tags at
    /// all (swift and csharp ship such packs), while the pack's tags query alone
    /// still describes the language.
    pub(super) fn from_queries(
        language: Language,
        query: Query,
        locals: Option<Query>,
    ) -> Result<Self, Error> {
        let locals = locals.filter(|locals| validate(locals).is_ok());
        let mut roles = vec![None; query.capture_names().len()];
        let mut syntax_types: Vec<Box<str>> = Vec::new();
        let (mut name, mut ignore, mut doc) = (None, None, None);
        for (index, capture) in query.capture_names().iter().enumerate() {
            let index = u32::try_from(index).unwrap_or(u32::MAX);
            match *capture {
                "local.scope" | "local.definition" | "local.reference" => {}
                "name" => name = Some(index),
                "ignore" => ignore = Some(index),
                "doc" => doc = Some(index),
                role => {
                    let Some((kind, suffix)) = role.split_once('.') else {
                        return Err(Error::InvalidCapture(role.into()));
                    };
                    if !matches!(kind, "definition" | "reference") || suffix.is_empty() {
                        return Err(Error::InvalidCapture(role.into()));
                    }
                    let id = syntax_types
                        .iter()
                        .position(|known| &**known == suffix)
                        .unwrap_or_else(|| {
                            syntax_types.push(suffix.into());
                            syntax_types.len() - 1
                        });
                    roles[index as usize] = Some(NamedCapture {
                        syntax_type_id: u32::try_from(id).unwrap_or(u32::MAX),
                        is_definition: kind == "definition",
                    });
                }
            }
        }
        let mut patterns = Vec::with_capacity(query.pattern_count());
        for index in 0..query.pattern_count() {
            patterns.push(rules(&query, index)?);
        }
        Ok(Self {
            language,
            query,
            locals,
            roles,
            name,
            ignore,
            doc,
            syntax_types,
            patterns,
        })
    }

    /// The name of syntax type `id`, or `""` outside the table. The reference
    /// panics there; refusing to panic on caller data is the one divergence.
    #[must_use]
    pub fn syntax_type_name(&self, id: u32) -> &str {
        self.syntax_types
            .get(id as usize)
            .map_or("", |name| &**name)
    }
}

/// Reject the first capture name outside the tags contract.
fn validate(query: &Query) -> Result<(), Error> {
    for name in query.capture_names() {
        let role = name
            .split_once('.')
            .is_some_and(|(kind, suffix)| {
                matches!(kind, "definition" | "reference") && !suffix.is_empty()
            });
        if !role
            && !matches!(
                *name,
                "name" | "doc" | "ignore" | "local.scope" | "local.definition" | "local.reference"
            )
        {
            return Err(Error::InvalidCapture((*name).into()));
        }
    }
    Ok(())
}

/// Read a pattern's `#strip!`, `#select-adjacent!` and `#is-not? local`.
fn rules(query: &Query, pattern: usize) -> Result<PatternRules, Error> {
    let mut rules = PatternRules::default();
    for (property, positive) in query.property_predicates(pattern) {
        // `#is? local` filters nothing (probe: a pattern with it keeps both local
        // and non-local names); only the negation suppresses.
        if &*property.key == "local" && !*positive {
            rules.local = match property.capture_id {
                Some(id) => LocalRule::Capture(u32::try_from(id).unwrap_or(u32::MAX)),
                None => LocalRule::Name,
            };
        }
    }
    for predicate in query.general_predicates(pattern) {
        let capture = |index: usize| match predicate.args.get(index) {
            Some(super::QueryPredicateArg::Capture(id)) => Some(*id),
            _ => None,
        };
        match &*predicate.operator {
            "strip!" => {
                let (Some(capture), Some(super::QueryPredicateArg::String(pattern))) =
                    (capture(0), predicate.args.get(1))
                else {
                    continue;
                };
                let strip = super::strip::Strip::compile(pattern)
                    .map_err(|reason| Error::Regex(reason.into()))?;
                rules.strips.push((capture, strip));
            }
            "select-adjacent!" => {
                if let (Some(doc), Some(anchor)) = (capture(0), capture(1)) {
                    rules.adjacent.push((doc, anchor));
                }
            }
            _ => {}
        }
    }
    Ok(rules)
}

impl TagsContext {
    /// A context with no tags configuration state, only its parser.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The context's parser.
    pub const fn parser(&mut self) -> &mut super::Parser {
        &mut self.parser
    }

    /// Parse `source` and generate its tags, with whether the tree had errors.
    ///
    /// `cancellation_flag` is accepted for signature parity; the reference's
    /// `generate_tags` never consults it (probe: a nonzero flag still yields
    /// every tag).
    ///
    /// # Errors
    /// The language is refused or the parse is refused. Tag-level failures
    /// appear in the stream, as in the reference.
    pub fn generate_tags<'a>(
        &'a mut self,
        config: &'a TagsConfiguration,
        source: &'a [u8],
        cancellation_flag: Option<&'a AtomicUsize>,
    ) -> Result<(impl Iterator<Item = Result<Tag, Error>> + 'a, bool), Error> {
        self.parser
            .set_language(&config.language)
            .map_err(Error::InvalidLanguage)?;
        let tree = self
            .parser
            .parse_bytes(source, None)
            .map_err(|_| Error::InvalidLanguage(LanguageError::NotParseable))?;
        // Intentionally ignored: reference `tree-sitter-tags` 0.27.1 accepts
        // `cancellation_flag` for signature parity but never consults it
        // (probe-verified: a nonzero flag still yields every tag).
        let _ = cancellation_flag;
        let has_error = tree.has_error();
        let tags = collect(config, tree.root_node(), source);
        Ok((tags.into_iter().map(Ok), has_error))
    }
}

/// Local scopes, definitions and references of the locals query: what the
/// `local` property asks about.
///
/// A name resolves to a definition in its own scope or in any enclosing scope.
/// Ruby's `local.scope-inherits` property does not gate this: a block inside a
/// method still resolves that method's parameters and body locals (probes
/// `A`/`B`/`s.rb` in `corpora/engine-tags-v1/README.md`).
struct Locals {
    scopes: Vec<Range<usize>>,
    prefix_max_end: Vec<usize>,
    parents: Vec<Option<usize>>,
    def_ranges: std::collections::HashSet<Range<usize>>,
    ref_ranges: std::collections::HashSet<Range<usize>>,
    defs_by_scope: std::collections::HashMap<Option<usize>, std::collections::HashSet<Box<str>>>,
}

impl Locals {
    fn build(query: &Query, root: Node<'_>, src: &[u8]) -> Self {
        let mut scopes = Vec::new();
        let mut definitions = Vec::new();
        let mut ref_ranges = std::collections::HashSet::new();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, root, src);
        while let Some(found) = matches.next() {
            for capture in found.captures {
                let range = capture.node.canonical_range();
                match query.capture_name(capture.index) {
                    Some("local.scope") => scopes.push(range),
                    Some("local.definition") => {
                        let text = String::from_utf8_lossy(
                            src.get(range.start..range.end).unwrap_or_default(),
                        );
                        definitions.push((range, text.into()));
                    }
                    Some("local.reference") => {
                        ref_ranges.insert(range);
                    }
                    _ => {}
                }
            }
        }
        scopes.sort_by_key(|range| (range.start, std::cmp::Reverse(range.end)));
        scopes.dedup();
        let (prefix_max_end, parents) = build_scope_parents(&scopes);
        let mut def_ranges = std::collections::HashSet::with_capacity(definitions.len());
        let mut defs_by_scope: std::collections::HashMap<
            Option<usize>,
            std::collections::HashSet<Box<str>>,
        > = std::collections::HashMap::new();
        for (range, name) in definitions {
            let owner = innermost_scope(&scopes, &prefix_max_end, &range);
            def_ranges.insert(range);
            defs_by_scope.entry(owner).or_default().insert(name);
        }
        Self {
            scopes,
            prefix_max_end,
            parents,
            def_ranges,
            ref_ranges,
            defs_by_scope,
        }
    }

    /// Whether the node at `range` is a local variable: a definition, or a
    /// reference that resolves to one.
    fn is_local(&self, range: &Range<usize>, text: &str) -> bool {
        if self.def_ranges.contains(range) {
            return true;
        }
        if !self.ref_ranges.contains(range) {
            return false;
        }
        let mut scope = innermost_scope(&self.scopes, &self.prefix_max_end, range);
        loop {
            if self
                .defs_by_scope
                .get(&scope)
                .is_some_and(|names| names.contains(text))
            {
                return true;
            }
            match scope.and_then(|index| self.parents[index]) {
                Some(parent) => scope = Some(parent),
                None if scope.is_some() => scope = None,
                None => return false,
            }
        }
    }
}

/// Every tag of one tree, in the reference's order.
#[allow(clippy::too_many_lines)]
pub(super) fn collect(config: &TagsConfiguration, root: Node<'_>, src: &[u8]) -> Vec<Tag> {
    let mut out = Vec::new();
    let starts = line_starts(src);
    let locals = config
        .locals
        .as_ref()
        .filter(|_| config.patterns.iter().any(|rules| rules.local != LocalRule::Off))
        .map(|query| Locals::build(query, root, src));
    let mut queue: Vec<Entry> = Vec::new();
    // A repair root carries no container that could own a documentation
    // comment, and the reference emits no docs for such a tree: every frozen
    // tags transcript whose tree root is an ERROR has none (21 of 21), e.g.
    // moonbit `half_call.mbt`, whose `///|` comment yields `|` under a
    // `structure` root and nothing here.
    let repaired = root.is_error();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&config.query, root, src);
    let mut docs = Vec::new();
    while let Some(found) = matches.next() {
        let rules = config.patterns.get(found.pattern_index);
        let mut role = None;
        let mut name = None;
        let mut ignored = false;
        docs.clear();
        for capture in found.captures {
            let index = capture.index;
            if let Some(named) = config.roles.get(index as usize).copied().flatten() {
                role = Some((named, capture.node));
            }
            if config.name == Some(index) || config.ignore == Some(index) {
                name = Some(capture.node);
            }
            if config.ignore == Some(index) {
                ignored = true;
            }
            if config.doc == Some(index) {
                docs.push((index, capture.node));
            }
        }
        let Some(name) = name else {
            continue;
        };
        let name_range = name.canonical_range();
        if name_range.start >= name_range.end {
            continue;
        }
        let docs = if repaired {
            None
        } else {
            rules.and_then(|rules| docs_of(rules, found, &docs, src, &starts))
        };
        if let Some(rule) = rules
            .map(|rules| rules.local)
            .filter(|rule| *rule != LocalRule::Off)
            && let Some(locals) = &locals
        {
            let range = match rule {
                LocalRule::Capture(capture) => found
                    .captures
                    .iter()
                    .find(|candidate| candidate.index == capture)
                    .map_or_else(
                        || name_range.start..name_range.end,
                        |capture| capture.node.canonical_range(),
                    ),
                _ => name_range.start..name_range.end,
            };
            let text =
                String::from_utf8_lossy(src.get(range.start..range.end).unwrap_or_default());
            if locals.is_local(&range, &text) {
                continue;
            }
        }
        let entry = match role {
            Some((named, node)) => {
                let node_range = node.canonical_range();
                let span = point_of(&starts, name_range.start)..point_of(&starts, name_range.end);
                let line = line_range(src, &starts, span.start.row);
                let columns = utf16_columns(src, &starts, span.start.row, &name_range);
                let range = name_range.start.min(node_range.start)..name_range.end.max(node_range.end);
                Entry {
                    tag: Tag {
                        range,
                        name_range,
                        line_range: line,
                        utf16_column_range: columns,
                        span,
                        docs,
                        is_definition: named.is_definition,
                        syntax_type_id: named.syntax_type_id,
                        syntax_type: config.syntax_type_name(named.syntax_type_id).into(),
                    },
                    placeholder: false,
                    pattern: found.pattern_index,
                }
            }
            None if ignored => Entry {
                tag: Tag {
                    range: usize::MAX..usize::MAX,
                    name_range,
                    line_range: 0..0,
                    span: Point::default()..Point::default(),
                    utf16_column_range: 0..0,
                    docs,
                    is_definition: false,
                    syntax_type_id: 0,
                    syntax_type: config.syntax_type_name(0).into(),
                },
                placeholder: true,
                pattern: found.pattern_index,
            },
            None => continue,
        };
        let done = queue
            .iter()
            .take_while(|queued| queued.tag.name_range.end <= entry.tag.name_range.start)
            .count();
        out.extend(
            queue
                .drain(..done)
                .filter(|queued| !queued.placeholder)
                .map(|queued| queued.tag),
        );
        if let Some(same) = queue
            .iter_mut()
            .find(|queued| queued.tag.name_range == entry.tag.name_range)
        {
            if entry.pattern < same.pattern {
                *same = entry;
            }
            continue;
        }
        let at = queue
            .iter()
            .rposition(|queued| queued.tag.name_range.start <= entry.tag.name_range.start)
            .map_or(0, |index| index + 1);
        queue.insert(at, entry);
    }
    out.extend(queue.into_iter().map(|queued| queued.tag));
    out
}

/// Precompute prefix-maximum end offsets and tightest enclosing parent scopes
/// (lowest index wins equal-length ties).
///
/// Early exit on `prefix_max_end[cand] < scope.end` is fast on disjoint or
/// shallowly-nested scopes, though worst-case quadratic when scopes are deeply
/// nested or enclosed by a file-wide scope that keeps `prefix_max_end` high.
fn build_scope_parents(scopes: &[Range<usize>]) -> (Vec<usize>, Vec<Option<usize>>) {
    let mut prefix_max_end = Vec::with_capacity(scopes.len());
    let mut running_max = 0usize;
    for scope in scopes {
        running_max = running_max.max(scope.end);
        prefix_max_end.push(running_max);
    }
    let mut parents = vec![None; scopes.len()];
    for (index, scope) in scopes.iter().enumerate() {
        let mut best: Option<usize> = None;
        for cand in (0..index).rev() {
            if prefix_max_end[cand] < scope.end {
                break;
            }
            if scopes[cand].start <= scope.start && scope.end <= scopes[cand].end {
                let cand_len = scopes[cand].end - scopes[cand].start;
                if best.is_none_or(|b| cand_len <= scopes[b].end - scopes[b].start) {
                    best = Some(cand);
                }
            }
        }
        parents[index] = best;
    }
    (prefix_max_end, parents)
}

/// Find the tightest scope containing `range` (lowest index wins equal-length
/// ties). Fast on disjoint or shallowly-nested scopes via sorted starts and
/// `prefix_max_end` early exit; worst-case linear per lookup if an outer
/// file-wide scope defeats the early exit.
fn innermost_scope(
    scopes: &[Range<usize>],
    prefix_max_end: &[usize],
    range: &Range<usize>,
) -> Option<usize> {
    let limit = scopes.partition_point(|scope| scope.start <= range.start);
    let mut best: Option<usize> = None;
    for index in (0..limit).rev() {
        if prefix_max_end[index] < range.end {
            break;
        }
        if range.end <= scopes[index].end {
            let len = scopes[index].end - scopes[index].start;
            if best.is_none_or(|b| len <= scopes[b].end - scopes[b].start) {
                best = Some(index);
            }
        }
    }
    best
}

struct Entry {
    tag: Tag,
    placeholder: bool,
    pattern: usize,
}

/// The pattern's surviving `@doc` captures, stripped and joined.
///
/// `#select-adjacent!`/`#set-adjacent!` judge the doc *run*, not one capture:
/// the reference keeps every `@doc` capture of the match while the last of them
/// ends on the anchor's line or the one before it, and drops them all
/// otherwise. Ruby `focus/ruby/docs.rb` keeps both `# Pound-only line follows.`
/// and the `#` above `def stripped` even though the first is two rows higher;
/// javascript `focus/javascript/docs.js` likewise keeps two comment lines.
fn docs_of(
    rules: &PatternRules,
    found: &super::QueryMatch<'_, '_>,
    docs: &[(u32, Node<'_>)],
    src: &[u8],
    starts: &[usize],
) -> Option<String> {
    let (last_index, last) = docs.last()?;
    let adjacent = rules
        .adjacent
        .iter()
        .filter(|(capture, _)| capture == last_index)
        .all(|(_, anchor)| {
            let range = last.canonical_range();
            found
                .captures
                .iter()
                .filter(|capture| capture.index == *anchor)
                .any(|capture| {
                    let start = capture.node.canonical_range().start;
                    start >= range.end && row_of(starts, start) <= row_of(starts, range.end) + 1
                })
        });
    if !adjacent {
        return None;
    }
    let mut out = String::new();
    for (i, (index, doc)) in docs.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let range = doc.canonical_range();
        let text = String::from_utf8_lossy(src.get(range).unwrap_or_default());
        match rules.strips.iter().find(|(capture, _)| capture == index) {
            Some((_, strip)) => out.push_str(&strip.apply(&text)),
            None => out.push_str(&text),
        }
    }
    Some(out)
}

/// Zero-based row of a byte offset in the canonical view.
fn row_of(starts: &[usize], byte: usize) -> usize {
    starts.partition_point(|start| *start <= byte).saturating_sub(1)
}

/// The canonical point of a byte offset: the tag coordinates are the canonical
/// text's, as `canonical_range` is (an encoded tree still reports its tags in
/// the string domain).
fn point_of(starts: &[usize], byte: usize) -> Point {
    let row = row_of(starts, byte);
    Point {
        row,
        column: byte.saturating_sub(starts.get(row).copied().unwrap_or(0)),
    }
}

/// Whitespace-trimmed extent of line `row`.
fn line_range(src: &[u8], starts: &[usize], row: usize) -> Range<usize> {
    let start = starts.get(row).copied().unwrap_or(src.len()).min(src.len());
    let end = starts
        .get(row + 1)
        .map_or(src.len(), |next| next - 1)
        .max(start);
    let head = (start..end)
        .find(|at| !src[*at].is_ascii_whitespace())
        .unwrap_or(start);
    let tail = (head..end)
        .rfind(|at| !src[*at].is_ascii_whitespace())
        .map_or(head, |at| at + 1);
    head..tail
}

/// The name's offsets in UTF-16 code units from the start of line `row`.
fn utf16_columns(
    src: &[u8],
    starts: &[usize],
    row: usize,
    name_range: &Range<usize>,
) -> Range<usize> {
    let start = starts.get(row).copied().unwrap_or(0).min(src.len());
    let units = |byte: usize| {
        let to = byte.clamp(start, src.len());
        let slice = &src[start..to];
        if slice.is_ascii() {
            return slice.len();
        }
        match core::str::from_utf8(slice) {
            Ok(valid) => valid.encode_utf16().count(),
            Err(_) => String::from_utf8_lossy(slice).encode_utf16().count(),
        }
    };
    units(name_range.start)..units(name_range.end)
}

#[cfg(test)]
mod tests {
    use super::{build_scope_parents, innermost_scope};

    #[test]
    fn partially_overlapping_scopes_select_tightest_parent() {
        // Sorted by (start ASC, end DESC): 3..9 (len 6), 4..15 (len 11), 5..8 (len 3).
        let scopes = vec![3..9, 4..15, 5..8];
        let (prefix_max_end, parents) = build_scope_parents(&scopes);
        assert_eq!(parents, vec![None, None, Some(0)]);
        assert_eq!(innermost_scope(&scopes, &prefix_max_end, &(6..7)), Some(2));
        assert_eq!(innermost_scope(&scopes, &prefix_max_end, &(8..9)), Some(0));
        assert_eq!(innermost_scope(&scopes, &prefix_max_end, &(10..12)), Some(1));
    }

    #[test]
    fn equal_length_scopes_preserve_lowest_index_tie_breaking() {
        // Two equal-length scopes both covering 5..8: 2..10 (len 8) and 4..12 (len 8).
        let scopes = vec![2..10, 4..12];
        let (prefix_max_end, parents) = build_scope_parents(&scopes);
        assert_eq!(parents, vec![None, None]);
        assert_eq!(innermost_scope(&scopes, &prefix_max_end, &(5..8)), Some(0));

        // Two equal-span scopes: lowest index wins both parent and innermost_scope.
        let dup_scopes = vec![1..10, 1..10, 3..6];
        let (dup_max, dup_parents) = build_scope_parents(&dup_scopes);
        assert_eq!(dup_parents, vec![None, Some(0), Some(0)]);
        assert_eq!(innermost_scope(&dup_scopes, &dup_max, &(2..9)), Some(0));
    }
}
