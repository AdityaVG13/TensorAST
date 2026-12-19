//! Shared query AST, compilation-plan, and cursor data definitions.
//!
//! Kept as a leaf module under `crate::query` so `text`, `structure`,
//! `compile`, `codec`, and `exec` form a strict DAG without cycling back
//! through the `query` facade.

pub(in crate::query) use crate::NodeRef;
use crate::control::{Control, Phase};
pub(in crate::query) use crate::language::FieldId;
use crate::language::{Language, SymbolId};
use crate::lexer::regex::Regex;
use std::ops::Range;

/// Ordering mode for query execution.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub enum Order {
    /// Emit matches in completion order.
    Match,
    /// Emit captures in tree/exposure order.
    Capture,
}

/// Classification of a query compilation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryErrorKind {
    /// Malformed query syntax.
    Syntax,
    /// Unknown named or anonymous node kind.
    NodeType,
    /// Unknown field name.
    Field,
    /// Undeclared capture used in a predicate.
    Capture,
    /// A child constraint cannot occur in the language.
    Structure,
    /// Incompatible language.
    Language,
    /// Invalid standard predicate arguments or regular expression.
    Predicate,
}

/// A compilation failure, with a byte offset and zero-based byte coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    /// Failure classification.
    pub kind: QueryErrorKind,
    /// Byte offset into the query source.
    pub offset: usize,
    /// Zero-based row.
    pub row: usize,
    /// Zero-based byte column.
    pub column: usize,
    /// Human-readable explanation.
    pub message: String,
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The reference renders one message shape with one-based coordinates:
        // `(not_a_kind) @x` reports offset 1 (row 0, column 1) and prints
        // `Query error at 1:2. Invalid node type "not_a_kind"`.
        let label = match self.kind {
            QueryErrorKind::NodeType => "Invalid node type ",
            QueryErrorKind::Field => "Invalid field name ",
            QueryErrorKind::Capture => "Invalid capture name ",
            QueryErrorKind::Syntax => "Invalid syntax:\n",
            QueryErrorKind::Structure => "Impossible pattern:\n",
            QueryErrorKind::Predicate => "Invalid predicate: ",
            QueryErrorKind::Language => "",
        };
        write!(
            f,
            "Query error at {}:{}. {label}{}",
            self.row + 1,
            self.column + 1,
            self.message
        )
    }
}
impl std::error::Error for QueryError {}

/// Multiplicity of a capture in one pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureQuantifier {
    /// The pattern does not contain the capture.
    Zero,
    /// Optional capture.
    ZeroOrOne,
    /// Repeated, possibly absent capture.
    ZeroOrMore,
    /// Exactly one capture.
    One,
    /// One or more captures.
    OneOrMore,
}

/// An argument in a predicate or directive call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryPredicateArg {
    /// Capture id, indexing [`Query::capture_names`].
    Capture(u32),
    /// A string (quoted or unquoted in the query).
    String(Box<str>),
}

/// A predicate or directive, without the leading `#`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryPredicate {
    /// Operator, including its `?` or `!` suffix.
    pub operator: Box<str>,
    /// Ordered arguments.
    pub args: Box<[QueryPredicateArg]>,
}

/// A property used by `#set!`, `#is?` or `#is-not?`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryProperty {
    /// Property name.
    pub key: Box<str>,
    /// Optional property value.
    pub value: Option<Box<str>>,
    /// Capture the property applies to, or the whole match.
    pub capture_id: Option<usize>,
}

impl QueryProperty {
    /// Construct a property used by a query predicate or setting.
    #[must_use]
    pub fn new(key: &str, value: Option<&str>, capture_id: Option<usize>) -> Self {
        Self {
            key: key.into(),
            value: value.map(Into::into),
            capture_id,
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::query) enum Selector {
    Any,
    Named,
    Symbol(SymbolId),
    Super(SymbolId, Option<SymbolId>),
    Missing {
        kind: Option<SymbolId>,
        supertype: Option<SymbolId>,
    },
}

#[derive(Clone, Debug, Default)]
pub(in crate::query) struct Sequence {
    pub(in crate::query) steps: Vec<Step>,
    pub(in crate::query) trailing_anchor: bool,
}

#[derive(Clone, Debug)]
pub(in crate::query) struct Step {
    pub(in crate::query) expr: Expr,
    pub(in crate::query) captures: Vec<u32>,
    pub(in crate::query) quant: CaptureQuantifier,
    pub(in crate::query) field: Option<FieldId>,
    pub(in crate::query) anchor: bool,
    pub(in crate::query) offset: usize,
}

#[derive(Clone, Debug)]
pub(in crate::query) enum Expr {
    Node(Selector, Sequence, Vec<FieldId>),
    Alternation(Vec<Step>),
    Group(Sequence),
}

impl Expr {
    pub(in crate::query) fn accepts(&self, symbol: SymbolId, language: &Language) -> bool {
        match self {
            Self::Node(selector, _, _) => match selector {
                Selector::Any
                | Selector::Missing { kind: None, .. }
                | Selector::Super(_, None) => true,
                Selector::Named => language.is_named(symbol),
                Selector::Symbol(id) | Selector::Missing { kind: Some(id), .. } => {
                    language.symbol_name(*id) == language.symbol_name(symbol)
                        && language.is_named(*id) == language.is_named(symbol)
                }
                Selector::Super(_, Some(id)) => {
                    language.symbol_name(*id) == language.symbol_name(symbol)
                }
            },
            Self::Alternation(steps) => steps.iter().any(|s| s.expr.accepts(symbol, language)),
            Self::Group(sequence) => sequence
                .steps
                .first()
                .is_none_or(|s| s.expr.accepts(symbol, language)),
        }
    }
}

/// A predicate call's standard text meaning, classified once by the compiler.
#[derive(Clone, Debug)]
pub(in crate::query) enum TextPredicate {
    /// No capture to read, or an any-equality or any-match with a string RHS.
    Vacuous,
    /// A caller-owned call on a capture: its text is read but never filters.
    Opaque { capture: u32 },
    /// `eq?` / `not-eq?` and their capture-pair `any-` forms.
    Eq {
        capture: u32,
        rhs: Operand,
        negate: bool,
        any: bool,
    },
    /// `match?` / `not-match?`; the program is the pattern's regex at the same index.
    Match { capture: u32, negate: bool },
    /// `any-of?` / `not-any-of?`.
    AnyOf {
        capture: u32,
        values: Box<[Box<str>]>,
        negate: bool,
    },
}

/// Right-hand side of an equality predicate.
#[derive(Clone, Debug)]
pub(in crate::query) enum Operand {
    Capture(u32),
    Text(Box<str>),
}

pub(in crate::query) type Item2 = (SymbolId, FieldId);

/// Grammar facts for one pattern's capture exposure.
#[derive(Clone, Debug, Default)]
pub(in crate::query) struct Plan {
    /// Canonical kind of the `Symbol` root node step.
    pub(in crate::query) top: Option<SymbolId>,
    /// The same kind when that root step carries captures.
    pub(in crate::query) root: Option<SymbolId>,
    /// The `Symbol` root step's child steps (recursively, below `Symbol` arms).
    pub(in crate::query) steps: Vec<ChildStep>,
    /// Spine level (0 = root, then each level's last step) -> sorted
    /// canonical kinds on whose entry the rest of the pattern is definite.
    pub(in crate::query) definite: Vec<Vec<SymbolId>>,
}

/// One child step under a node step of known kind.
#[derive(Clone, Debug, Default)]
pub(in crate::query) struct ChildStep {
    /// Unanchored: matching a child leaves a waiting copy behind.
    pub(in crate::query) waits: bool,
    pub(in crate::query) anchor: bool,
    /// The step requires a field.
    pub(in crate::query) field: bool,
    /// Sorted (canonical kind, field) child items the step accepts.
    pub(in crate::query) accepted: Vec<Item2>,
    /// Sorted child items after which the step can still match a sibling.
    pub(in crate::query) live: Vec<Item2>,
    /// Per `Symbol` node arm: (canonical kind, its child steps).
    pub(in crate::query) arms: Vec<(SymbolId, Vec<ChildStep>)>,
}

impl ChildStep {
    pub(in crate::query) fn arm(&self, kind: SymbolId) -> Option<&[ChildStep]> {
        self.arms
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, steps)| steps.as_slice())
    }
    pub(in crate::query) fn accepts(&self, item: Item2) -> bool {
        self.accepted.binary_search(&item).is_ok()
    }
    pub(in crate::query) fn live_after(&self, item: Item2) -> bool {
        self.live.binary_search(&item).is_ok()
    }
}

#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub(in crate::query) struct Pattern {
    pub(in crate::query) step: Step,
    pub(in crate::query) bytes: Range<usize>,
    pub(in crate::query) predicates: Vec<QueryPredicate>,
    // Parallel to `predicates`: each call's standard text meaning.
    pub(in crate::query) text: Vec<TextPredicate>,
    pub(in crate::query) general: Vec<QueryPredicate>,
    pub(in crate::query) settings: Vec<QueryProperty>,
    pub(in crate::query) properties: Vec<(QueryProperty, bool)>,
    pub(in crate::query) quantifiers: Vec<CaptureQuantifier>,
    pub(in crate::query) regexes: Vec<Option<Regex>>,
    pub(in crate::query) disabled: bool,
    /// The whole body is a predicate/directive call. Such a pattern is
    /// unrooted, carries no captures, and emits one capture-free match per
    /// visited node (frozen probe: `corpora/engine-query-v1/lane06.tsv`).
    pub(in crate::query) directive: bool,
    /// Anchored to one root node. A top-level standalone predicate has no root.
    pub(in crate::query) rooted: bool,
    /// The pattern can complete within an auxiliary repetition node.
    pub(in crate::query) non_local: bool,
    /// Source intervals beginning at steps whose required continuation is
    /// definite, bounded by the pattern's own source extent.
    pub(in crate::query) definite_steps: Vec<Range<usize>>,
    // Grammar facts for capture exposure (exec/exposure.rs).
    pub(in crate::query) exposure: Plan,
}

/// A compiled query, independent of a particular tree or source buffer.
#[derive(Clone, Debug)]
pub struct Query {
    #[cfg(feature = "compiler")]
    pub(in crate::query) source: Box<str>,
    #[cfg(feature = "compiler")]
    pub(in crate::query) grammar_digest: [u8; 32],
    pub(in crate::query) patterns: Vec<Pattern>,
    pub(in crate::query) capture_names: Vec<Box<str>>,
    pub(in crate::query) disabled_captures: Vec<bool>,
    pub(in crate::query) kinds: Vec<(Box<str>, bool)>,
    // Symbol id -> first id with the same public name and namedness.
    pub(in crate::query) canon: Vec<SymbolId>,
}

/// A captured tree node.
#[derive(Clone, Copy, Debug)]
pub struct QueryCapture<'t, 'l> {
    /// Matched node.
    pub node: NodeRef<'t, 'l>,
    /// Capture-name index.
    pub index: u32,
}

/// One match. Capture order follows tree order, not declaration order.
#[derive(Clone, Debug)]
pub struct QueryMatch<'t, 'l> {
    /// Stable identity within one execution.
    pub id: u32,
    /// Index of the top-level pattern.
    pub pattern_index: usize,
    /// Captured nodes, including repeated occurrences of a capture.
    pub captures: Vec<QueryCapture<'t, 'l>>,
    /// Root whose extent selects this match, independent of its captures.
    #[doc(hidden)]
    pub root: NodeRef<'t, 'l>,
}

/// Caller-provided text lookup for one captured node.
pub type QueryTextProvider<'a, 't, 'l> = &'a mut dyn FnMut(NodeRef<'t, 'l>) -> Option<Vec<u8>>;

/// Predicate text authority; provider misses never fall back to source bytes.
pub enum QueryText<'a, 't, 'l> {
    /// Read bytes using the cursor's configured source coordinate domain.
    Source,
    /// Read exclusively through this caller-owned lookup.
    Provider(QueryTextProvider<'a, 't, 'l>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Coordinate domain used to obtain predicate text.
pub enum TextMode {
    /// Native queries may read the retained decoded text of an encoded tree.
    #[default]
    Native,
    /// Read supplied bytes using the node's original source coordinates.
    Provided,
}

/// Query execution settings and match-limit status.
#[derive(Clone, Debug)]
pub struct QueryCursor {
    pub(in crate::query) bytes: Range<u32>,
    pub(in crate::query) points: Range<(u32, u32)>,
    // Match roots must be contained in these, not merely intersect them.
    pub(in crate::query) containing_bytes: Option<Range<u32>>,
    pub(in crate::query) containing_points: Option<Range<(u32, u32)>>,
    // Match roots may start no deeper than this from the search root.
    pub(in crate::query) max_start_depth: Option<u32>,
    pub(in crate::query) limit: u32,
    pub(in crate::query) exceeded: bool,
    pub(in crate::query) text_mode: TextMode,
}

impl Default for QueryCursor {
    fn default() -> Self {
        Self::new()
    }
}

impl QueryCursor {
    /// Create an unrestricted cursor, with the reference's default limit.
    #[must_use]
    pub fn new() -> Self {
        Self {
            bytes: 0..u32::MAX,
            points: (0, 0)..(u32::MAX, u32::MAX),
            containing_bytes: None,
            containing_points: None,
            max_start_depth: None,
            limit: u32::MAX,
            exceeded: false,
            text_mode: TextMode::Native,
        }
    }
    /// Whether the search root may start a match: it must intersect the byte and
    /// point windows and be contained in both containing ranges.
    pub(in crate::query) fn admits_start(&self, node: NodeRef<'_, '_>) -> bool {
        self.intersects(node)
            && self.containing_bytes.as_ref().is_none_or(|range| {
                range.start <= node.start_byte() && node.end_byte() <= range.end
            })
            && self.containing_points.as_ref().is_none_or(|range| {
                range.start <= node.start_point() && node.end_point() <= range.end
            })
    }
    /// Live capture lists one execution may hold. `None` is the reference's
    /// default limit (`u32::MAX`), under which no list is ever reclaimed.
    pub(in crate::query) fn budget(&self) -> Option<usize> {
        (self.limit != u32::MAX).then_some(self.limit as usize)
    }
    pub(in crate::query) fn intersects(&self, node: NodeRef<'_, '_>) -> bool {
        self.intersects_span(
            node.start_byte(),
            node.end_byte(),
            node.start_point(),
            node.end_point(),
        )
    }
    pub(in crate::query) fn has_window(&self) -> bool {
        self.bytes != (0..u32::MAX) || self.points != ((0, 0)..(u32::MAX, u32::MAX))
    }
    pub(in crate::query) fn intersects_bytes(&self, start: u32, end: u32) -> bool {
        !self.bytes.is_empty()
            && (end > self.bytes.start || end == start && end == self.bytes.start)
            && start < self.bytes.end
    }
    pub(in crate::query) fn intersects_for_descent(&self, node: NodeRef<'_, '_>) -> bool {
        if node.has_declared_range_origins() {
            self.intersects_bytes(node.start_byte(), node.end_byte())
        } else {
            self.intersects(node)
        }
    }
    pub(in crate::query) fn intersects_span_for_descent(
        &self,
        range: crate::tree::Range,
        non_monotonic_points: bool,
    ) -> bool {
        if non_monotonic_points {
            self.intersects_bytes(range.start_byte, range.end_byte)
        } else {
            self.intersects_span(
                range.start_byte,
                range.end_byte,
                range.start_point,
                range.end_point,
            )
        }
    }
    pub(in crate::query) fn intersects_span(
        &self,
        start: u32,
        end: u32,
        start_point: (u32, u32),
        end_point: (u32, u32),
    ) -> bool {
        self.intersects_bytes(start, end)
            && !self.points.is_empty()
            && (end_point > self.points.start || end == start && end_point == self.points.start)
            && start_point < self.points.end
    }
}

/// Reference window normalization (`ta-query-observer --bytes`): an `end` of 0
/// means the domain maximum, a reversed window is unrestricted, and an empty
/// (equal) window selects nothing.
pub(in crate::query) fn window(start: u32, end: u32, max: u32) -> Range<u32> {
    let end = if end == 0 { max } else { end };
    if start > end { 0..max } else { start..end }
}

pub(in crate::query) fn charge(control: Option<&dyn Control>, byte: u32, work: usize) -> bool {
    crate::control::charge(control, Phase::Query, byte, work)
}

pub(in crate::query) fn order<T, K: Ord>(
    values: &mut [T],
    key: impl FnMut(&T) -> K,
    control: Option<&dyn Control>,
    byte: u32,
) -> bool {
    crate::control::sort_charged(values, key, control, Phase::Query, byte)
}
