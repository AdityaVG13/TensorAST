//! The syntax tree: an arena of nodes whose stored children are already the
//! public view (hidden nodes spliced, aliases applied, fields resolved).

use crate::control::{Control, Phase, RefusalKind, charge, checkpoint};
use crate::language::{ERROR, FieldId, Language, SymbolId};
use crate::parse::encoding::{Encoding, SourceMap};
use crate::table::StateId;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

// Opaque process-local handles, not persistent semantic identities. One atomic
// reservation per publication retains neither trees nor grammar owners.
static NEXT_NODE_ID: AtomicUsize = AtomicUsize::new(1);

mod cursor;
mod edit;
mod navigation;
mod ranges;
mod sexp;

pub use cursor::TreeCursor;
pub(crate) use edit::{EditFact, EditFacts};
pub(crate) use ranges::Lines;
pub use ranges::{IncludedRangesError, InputEdit, Point, Range, validate_ranges};

impl Range {
    pub(crate) const FULL: Self = ranges::FULL_RANGE;
}

/// Node is an extra.
pub const FLAG_EXTRA: u8 = 1;
/// Node is a MISSING token.
pub const FLAG_MISSING: u8 = 2;
/// Node or a descendant is an error.
pub const FLAG_HAS_ERROR: u8 = 4;
/// Node or its padding intersects an applied edit.
pub const FLAG_HAS_CHANGES: u8 = 8;
/// Node is exposed through a grammar-hidden node below its public parent
/// (a flattened hidden rule, repeat or supertype), not a direct production child.
pub const FLAG_NESTED: u8 = 16;
/// Node is exposed through a hidden extra below its public parent: its field
/// labels the cursor, but the parent's field lookups skip it.
pub const FLAG_EXTRA_SCOPE: u8 = 64;
/// One node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Node {
    /// Public symbol (after aliasing).
    pub symbol: SymbolId,
    /// Original grammar symbol, before aliasing (0 means use `symbol`).
    pub grammar_symbol: SymbolId,
    /// Engine parse state before this node.
    pub parse_state: StateId,
    /// Engine parse state after this node.
    pub next_parse_state: StateId,
    /// Caller-visible state provenance, never used to execute parser actions.
    pub public_states: crate::states::NodeStates,
    /// Field on the edge from the parent (0 = none).
    pub field: FieldId,
    /// `FLAG_*` bits.
    pub flags: u8,
    /// Inclusive start byte.
    pub start: u32,
    /// Exclusive end byte.
    pub end: u32,
    /// Offset of this node's children in the tree's child list.
    pub first_child: u32,
    /// Number of public children.
    pub child_count: u32,
    /// Parent node index (`u32::MAX` for the root).
    pub parent: u32,
}

/// An unexposed raw leaf can win a descendant search before a public child.
/// Keep its position in that child order without making it a public node.
#[derive(Clone, Copy, Debug)]
struct SearchFence {
    parent: u32,
    before_child: u32,
    range: Range,
    symbol: SymbolId,
    /// For an extra, the alias of the next structural sibling, which the
    /// reference changed-range walk lends it.
    alias: Option<SymbolId>,
}

/// Grammar retained by a tree: a caller borrow, or the shared owner a
/// [`crate::parse::Parser::new_shared`] parse cloned into the tree.
#[derive(Clone, Debug)]
enum GrammarRef<'l> {
    Borrowed(&'l Language),
    Shared(Arc<Language>),
}

impl std::ops::Deref for GrammarRef<'_> {
    type Target = Language;
    fn deref(&self) -> &Language {
        match self {
            Self::Borrowed(language) => language,
            Self::Shared(owner) => owner,
        }
    }
}

/// A parsed tree.
#[derive(Clone, Debug)]
pub struct Tree<'l> {
    language: GrammarRef<'l>,
    body: Body,
}

/// Everything a tree owns besides its grammar reference.
#[derive(Clone, Debug)]
struct Body {
    source_len: usize,
    nodes: Vec<Node>,
    geometry: Vec<NodeGeom>,
    // Raw padding spans and spine membership per node; edit attribution needs
    // the sibling order the arena no longer stores.
    edit: EditFacts,
    children: Vec<u32>,
    root: u32,
    lines: Arc<Lines>,
    // (node index, character) for each childless, error-free ERROR node,
    // ascending by index; every other node has none.
    unexpected: Vec<(u32, sexp::Unexpected)>,
    included_ranges: Vec<Range>,
    parsed_whole_input: bool,
    window_points: Vec<(Point, Point)>,
    supertypes: Vec<(u32, SymbolId)>,
    // Cursor fields reached through an inherited supertype entry delegate a
    // single-field lookup into the child instead of returning that child.
    inherited_fields: Vec<(u32, FieldId)>,
    // Direct raw field edges keep their first exposed child independently of
    // Node::field, whose deeper edge wins the cursor projection.
    lookup_fields: Vec<(u32, FieldId, u32)>,
    search_fences: Vec<SearchFence>,
    // (node index, borrowed alias) for each public extra, ascending by index:
    // the alias of the next structural raw sibling, which the reference
    // changed-range walk compares as the extra's alias, visible or not.
    extra_aliases: Vec<(u32, Option<SymbolId>)>,
    // Nearest branching hidden parent spliced out of a public query walk.
    query_parents: Vec<(u32, Range)>,
    query_steps: Vec<(u32, u32)>,
    source: Option<Arc<SourceMap>>,
    scanner_checkpoints: Option<crate::scan::reuse::Checkpoints>,
}

/// Per-node coordinates and precomputed navigation indices, parallel to [`Body::nodes`].
#[derive(Clone, Copy, Debug)]
struct NodeGeom {
    identity: usize,
    points: (Point, Point),
    utf16: (Point, Point),
    /// Decoded-text byte span; node bytes become original offsets once a
    /// source map is attached.
    text: (u32, u32),
    /// Ordinal position within the parent's public child list (`0` for root).
    child_ordinal: u32,
    /// Public descendant count including self (`>= 1`).
    descendant_count: u32,
}

/// A genuinely copied node's identity and its unchanged public projection.
#[derive(Clone, Copy)]
pub(crate) struct ReusedIdentity {
    pub index: u32,
    pub identity: usize,
    pub symbol: SymbolId,
    pub start: u32,
    pub end: u32,
    pub children: u32,
    pub flags: u8,
}

/// Precompute `child_ordinal` and `descendant_count` in one O(N) pass.
fn populate_navigation_indices(
    nodes: &[Node],
    children: &[u32],
    root: u32,
    geometry: &mut [NodeGeom],
) {
    for n in nodes {
        let start = n.first_child as usize;
        let count = n.child_count as usize;
        if let Some(slice) = children.get(start..start.saturating_add(count)) {
            for (ord, &child_idx) in slice.iter().enumerate() {
                if let Some(g) = geometry.get_mut(child_idx as usize) {
                    g.child_ordinal = u32::try_from(ord).unwrap_or(u32::MAX);
                }
            }
        }
    }
    if (root as usize) >= nodes.len() {
        return;
    }
    let mut stack: Vec<(u32, bool)> = Vec::with_capacity(64);
    stack.push((root, false));
    while let Some((idx, expanded)) = stack.pop() {
        let n = &nodes[idx as usize];
        let start = n.first_child as usize;
        let count = n.child_count as usize;
        if !expanded {
            if count == 0 {
                continue;
            }
            stack.push((idx, true));
            if let Some(slice) = children.get(start..start.saturating_add(count)) {
                for &child_idx in slice {
                    if (child_idx as usize) < nodes.len() {
                        stack.push((child_idx, false));
                    }
                }
            }
        } else if let Some(slice) = children.get(start..start.saturating_add(count)) {
            let mut total = 1_u32;
            for &child_idx in slice {
                if let Some(g) = geometry.get(child_idx as usize) {
                    total = total.saturating_add(g.descendant_count);
                }
            }
            geometry[idx as usize].descendant_count = total;
        }
    }
}

/// First target per (parent, field): children of each parent are allocated in
/// source order, so the smallest target is the first direct result even when
/// several raw edges agree.
fn first_field_targets(entries: &mut Vec<(u32, FieldId, u32)>) {
    entries.sort_unstable();
    entries.dedup_by_key(|entry| (entry.0, entry.1));
}

impl<'l> Tree<'l> {
    /// Assemble a tree; `children` holds each node's child indices contiguously.
    ///
    /// # Panics
    /// Panics only if the process-wide node identity counter overflows `usize`.
    #[must_use]
    #[allow(clippy::expect_used)]
    pub fn from_parts(
        language: &'l Language,
        nodes: Vec<Node>,
        children: Vec<u32>,
        root: u32,
        source: &[u8],
    ) -> Self {
        Self::from_parts_with_control(language, nodes, children, root, source, None, None)
            .expect("uncontrolled tree assembly")
    }

    /// `edit` supplies the raw-tree edit facts when the caller built this arena
    /// from a raw one; without it they are derived from `children`.
    pub(crate) fn from_parts_with_control(
        language: &'l Language,
        nodes: Vec<Node>,
        children: Vec<u32>,
        root: u32,
        source: &[u8],
        control: Option<&dyn Control>,
        edit: Option<EditFacts>,
    ) -> Option<Self> {
        if !checkpoint(control, Phase::Publish, 0) {
            return None;
        }
        let Ok(identity) =
            NEXT_NODE_ID.try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                next.checked_add(nodes.len())
            })
        else {
            if let Some(control) = control {
                control.refuse(RefusalKind::Resource, Phase::Publish, 0);
            }
            return None;
        };
        let lines = ranges::Lines::scan(source, control)?;
        let mut geometry = Vec::with_capacity(nodes.len());
        let mut unexpected = Vec::new();
        // Siblings are stored contiguously in source order, so the previous
        // node's start row is a close hint for the next start, and a node's
        // start row for its own end.
        let mut row = 0;
        for (index, n) in nodes.iter().enumerate() {
            if !charge(control, Phase::Publish, n.start, 1) {
                return None;
            }
            let start = lines.point_near(n.start, &mut row);
            let mut end_row = row;
            let points = (start, lines.point_near(n.end, &mut end_row));
            geometry.push(NodeGeom {
                identity: identity + index,
                points,
                utf16: lines.utf16_pair(n.start, n.end, points),
                text: (n.start, n.end),
                child_ordinal: 0,
                descendant_count: 1,
            });
            if n.symbol == ERROR
                && n.flags & FLAG_HAS_ERROR == 0
                && n.child_count == 0
                && let Some(c) = sexp::unexpected_character(language, source, n.start, control)
            {
                unexpected.push((u32::try_from(index).unwrap_or(u32::MAX), c));
            }
        }
        if !charge(
            control,
            Phase::Publish,
            0,
            nodes.len().saturating_add(children.len()),
        ) {
            return None;
        }
        populate_navigation_indices(&nodes, &children, root, &mut geometry);
        let edit = edit.unwrap_or_else(|| EditFacts::from_arena(&nodes, &children, root));
        Some(Self {
            language: GrammarRef::Borrowed(language),
            body: Body {
                source_len: source.len(),
                nodes,
                geometry,
                edit,
                children,
                root,
                lines: Arc::new(lines),
                unexpected,
                included_ranges: vec![Range::FULL],
                parsed_whole_input: true,
                window_points: Vec::new(),
                supertypes: Vec::new(),
                inherited_fields: Vec::new(),
                lookup_fields: Vec::new(),
                search_fences: Vec::new(),
                extra_aliases: Vec::new(),
                query_parents: Vec::new(),
                query_steps: Vec::new(),
                source: None,
                scanner_checkpoints: None,
            },
        })
    }

    pub(crate) fn scanner_checkpoints(&self) -> Option<&crate::scan::reuse::Checkpoints> {
        self.body.scanner_checkpoints.as_ref()
    }

    pub(crate) fn set_scanner_checkpoints(
        &mut self,
        checkpoints: Option<crate::scan::reuse::Checkpoints>,
    ) {
        self.body.scanner_checkpoints = checkpoints;
    }

    pub(crate) fn retain_node_ids(
        &mut self,
        identities: Vec<ReusedIdentity>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let first_new = self.body.geometry.first()?.identity;
        let mut seen = crate::fasthash::FastSet::<usize>::default();
        for old in identities {
            let index = old.index as usize;
            let node = self.body.nodes.get(index)?;
            if !charge(control, Phase::Publish, node.start, 1) {
                return None;
            }
            // Contextual projection or document assembly can change a copied
            // root. Such a view is new, even though its children may be reused.
            // Nesting describes the parent's production, not the copied node.
            if old.identity != 0
                && old.identity < first_new
                && (
                    node.symbol,
                    node.start,
                    node.end,
                    node.child_count,
                    node.flags & !FLAG_NESTED,
                ) == (old.symbol, old.start, old.end, old.children, old.flags)
                && seen.insert(old.identity)
            {
                self.body.geometry[index].identity = old.identity;
            }
        }
        Some(())
    }

    pub(crate) fn attach_source(
        &mut self,
        source: Arc<SourceMap>,
        declared: &[Range],
        control: &dyn Control,
    ) -> Option<()> {
        self.set_unobserved_source(source);
        let source = self.body.source.as_deref()?;
        if source.is_identity_utf8() {
            return Some(());
        }
        let windows = if declared.is_empty() {
            &[Range::FULL]
        } else {
            declared
        };
        self.body.window_points = self.window_points(windows, Some(control))?;
        for (range, &original) in self.body.included_ranges.iter_mut().zip(windows) {
            if !control.charge(Phase::Ranges, range.start_byte, 1) {
                return None;
            }
            *range = original;
        }
        self.body.parsed_whole_input = windows == [Range::FULL];
        let project = |tree: &Self, start, end| {
            if !control.charge(Phase::Publish, start, 1) {
                return None;
            }
            let (start_byte, mut start_point) = source.lexical_location(start);
            let (end_byte, mut end_point) = source.lexical_location(end);
            if !tree.parsed_whole_input() {
                start_point = tree.coordinate(start_byte, false);
                end_point = tree.coordinate(end_byte, true);
            }
            Some(Range {
                start_byte,
                end_byte,
                start_point,
                end_point,
            })
        };
        for i in 0..self.body.nodes.len() {
            let Node { start, end, .. } = self.body.nodes[i];
            let range = project(self, start, end)?;
            let geom = &mut self.body.geometry[i];
            geom.text = (source.canonical_byte(start), source.canonical_byte(end));
            geom.utf16 = (
                source.utf16_point(range.start_byte),
                source.utf16_point(range.end_byte),
            );
            geom.points = (range.start_point, range.end_point);
            self.body.nodes[i].start = range.start_byte;
            self.body.nodes[i].end = range.end_byte;
        }
        // Padding spans bound node coordinates, so they move with them.
        for fact in self.body.edit.iter_mut() {
            if !control.charge(Phase::Publish, fact.padding_start, 1) {
                return None;
            }
            fact.padding_start = source.lexical_location(fact.padding_start).0;
        }
        for i in 0..self.body.search_fences.len() {
            let range = self.body.search_fences[i].range;
            self.body.search_fences[i].range = project(self, range.start_byte, range.end_byte)?;
        }
        for i in 0..self.body.query_parents.len() {
            let range = self.body.query_parents[i].1;
            self.body.query_parents[i].1 = project(self, range.start_byte, range.end_byte)?;
        }
        Some(())
    }

    pub(crate) fn set_unobserved_source(&mut self, source: Arc<SourceMap>) {
        self.body.source_len = source.original_len as usize;
        self.body.source = Some(source);
    }

    pub(crate) fn has_invalid_input(&self) -> bool {
        self.body
            .source
            .as_ref()
            .is_some_and(|s| !s.invalid.is_empty())
    }

    /// Node coordinates are canonical UTF-8 bytes.
    ///
    /// Publication remaps them to original-encoding bytes (and their points) for
    /// a non-UTF-8 encoding or a malformed unit. Reuse certificates compare node
    /// spans against lexed canonical bytes, so only a canonical tree can be an
    /// interpretation hint; anything else is a different coordinate space.
    pub(crate) fn coordinates_are_canonical(&self) -> bool {
        self.body
            .source
            .as_ref()
            .is_none_or(|source| source.encoding == Encoding::Utf8 && source.invalid.is_empty())
    }

    /// Original source length in bytes, including unselected bytes.
    #[must_use]
    pub fn source_len(&self) -> usize {
        self.body.source_len
    }

    /// Validated canonical UTF-8 retained by a controlled parse. Raw arena
    /// assembly and uncontrolled parsing need not retain source text.
    #[must_use]
    pub fn canonical_source(&self) -> Option<&str> {
        self.body.source.as_ref().map(|source| source.text.as_str())
    }

    /// Translate a canonical text position to the original source's byte domain.
    #[must_use]
    pub fn original_byte(&self, canonical: usize) -> Option<usize> {
        let byte = u32::try_from(canonical).ok()?;
        Some(
            self.body
                .source
                .as_ref()
                .map_or(byte, |source| source.location(byte).0) as usize,
        )
    }

    /// The language.
    #[must_use]
    pub fn language(&self) -> &Language {
        &self.language
    }

    /// Keep the shared grammar owner in the tree so it can outlive the parser.
    pub(crate) fn with_shared_owner(self, owner: Arc<Language>) -> Tree<'static> {
        debug_assert!(std::ptr::eq(std::ptr::from_ref::<Language>(&self.language), owner.as_ref()));
        Tree {
            language: GrammarRef::Shared(owner),
            body: self.body,
        }
    }

    /// Root node.
    #[must_use]
    pub fn root(&self) -> NodeRef<'_, 'l> {
        NodeRef {
            tree: self,
            index: self.body.root,
            projection: None,
        }
    }

    /// Root node translated into a containing document's coordinates.
    #[must_use]
    pub fn root_node_with_offset(&self, offset: u32, point: Point) -> NodeRef<'_, 'l> {
        self.root().with_offset(offset, point)
    }

    /// Raw node arena.
    #[must_use]
    pub fn nodes(&self) -> &[Node] {
        &self.body.nodes
    }

    /// Root node (tree-sitter-style spelling).
    #[must_use]
    pub fn root_node(&self) -> NodeRef<'_, 'l> {
        self.root()
    }

    /// Start a cursor at the root.
    #[must_use]
    pub fn walk(&self) -> TreeCursor<'_, 'l> {
        self.root().walk()
    }

    /// Source ranges used for this tree; an empty parser configuration means all input.
    #[must_use]
    pub fn included_ranges(&self) -> &[Range] {
        &self.body.included_ranges
    }

    pub(crate) fn has_declared_range_origins(&self) -> bool {
        self.body.included_ranges.as_slice() != [ranges::FULL_RANGE]
    }

    /// Whether the original parse used the whole-input window. Unlike the
    /// coordinates in [`Self::included_ranges`], this survives edits unchanged.
    #[must_use]
    pub fn parsed_whole_input(&self) -> bool {
        self.body.parsed_whole_input
    }

    pub(crate) fn set_supertypes(&mut self, mut entries: Vec<(u32, SymbolId)>) {
        entries.sort_unstable();
        entries.dedup();
        self.body.supertypes = entries;
    }

    pub(crate) fn set_inherited_fields(&mut self, mut entries: Vec<(u32, FieldId)>) {
        entries.sort_unstable();
        entries.dedup();
        self.body.inherited_fields = entries;
    }

    pub(crate) fn set_lookup_fields(&mut self, mut entries: Vec<(u32, FieldId, u32)>) {
        first_field_targets(&mut entries);
        self.body.lookup_fields = entries;
    }

    pub(crate) fn set_query_parents(&mut self, entries: Vec<(u32, u32, u32)>) {
        let mut row = 0;
        self.body.query_parents = entries
            .into_iter()
            .map(|(child, start_byte, end_byte)| {
                (
                    child,
                    Range {
                        start_byte,
                        end_byte,
                        start_point: self.coordinate_near(start_byte, false, &mut row),
                        end_point: self.coordinate_near(end_byte, true, &mut row),
                    },
                )
            })
            .collect();
    }

    pub(crate) fn set_query_steps(&mut self, steps: Vec<(u32, u32)>) {
        self.body.query_steps = steps;
    }

    pub(crate) fn set_search_fences(
        &mut self,
        entries: Vec<(u32, u32, u32, u32, SymbolId, Option<SymbolId>)>,
    ) {
        let mut row = 0;
        let fences = entries
            .into_iter()
            .map(|(parent, before_child, start_byte, end_byte, symbol, alias)| SearchFence {
                parent,
                before_child,
                range: Range {
                    start_byte,
                    end_byte,
                    start_point: self.coordinate_near(start_byte, false, &mut row),
                    end_point: self.coordinate_near(end_byte, true, &mut row),
                },
                symbol,
                alias,
            })
            .collect();
        self.body.search_fences = fences;
        self.body
            .search_fences
            .sort_by_key(|fence| (fence.parent, fence.before_child));
    }

    /// Entries arrive in publish order, which is ascending node index.
    pub(crate) fn set_extra_aliases(&mut self, entries: Vec<(u32, Option<SymbolId>)>) {
        self.body.extra_aliases = entries;
    }
}

/// Relocation state carried by an edited handle.
///
/// The reference edits only the handle's start coordinates and preserves its
/// payload length. Descendants keep their identity while inheriting the
/// translation from the handle's stored start to its current start, so the
/// state stays constant-size no matter how many descendants are visited.
#[derive(Clone, Copy, Debug)]
struct Projection {
    /// Stored start byte when the projection was created.
    origin_start: u32,
    /// Stored start point when the projection was created.
    origin_point: Point,
    /// Current start byte after the applied edits.
    start: u32,
    /// Current start point after the applied edits.
    start_point: Point,
}

/// A node handle.
#[derive(Clone, Copy, Debug)]
pub struct NodeRef<'t, 'l> {
    tree: &'t Tree<'l>,
    index: u32,
    projection: Option<Projection>,
}

/// Reference point arithmetic: rows add, columns add only within one row.
pub(super) fn ref_add_point(origin: Point, delta: Point) -> Point {
    if delta.0 == 0 {
        (origin.0, origin.1.saturating_add(delta.1))
    } else {
        (origin.0.saturating_add(delta.0), delta.1)
    }
}

/// Reference point arithmetic: subtracting across rows keeps the minuend column.
pub(super) fn ref_sub_point(end: Point, start: Point) -> Point {
    if end.0 > start.0 {
        (end.0 - start.0, end.1)
    } else {
        (0, end.1.saturating_sub(start.1))
    }
}

impl<'t> NodeRef<'t, '_> {
    /// Translate this subtree without changing its identities or structure.
    #[must_use]
    pub fn with_offset(&self, offset: u32, point: Point) -> Self {
        let projection = self.projection.unwrap_or(Projection {
            origin_start: self.stored_start(),
            origin_point: self.stored_start_point(),
            start: self.stored_start(),
            start_point: self.stored_start_point(),
        });
        Self {
            projection: Some(Projection {
                start: projection.start.saturating_add(offset),
                start_point: ref_add_point(projection.start_point, point),
                ..projection
            }),
            ..*self
        }
    }

    fn node(&self) -> &'t Node {
        &self.tree.body.nodes[self.index as usize]
    }

    fn geom(&self) -> &'t NodeGeom {
        &self.tree.body.geometry[self.index as usize]
    }

    /// Stored start byte, before any handle projection.
    fn stored_start(&self) -> u32 {
        self.node().start
    }

    /// Stored end byte, before any handle projection.
    fn stored_end(&self) -> u32 {
        self.node().end
    }

    /// Stored start point, before any handle projection.
    fn stored_start_point(&self) -> Point {
        self.geom().points.0
    }

    /// Stored end point, before any handle projection.
    fn stored_end_point(&self) -> Point {
        self.geom().points.1
    }

    fn project_byte(&self, stored: u32) -> u32 {
        self.projection.map_or(stored, |projection| {
            projection
                .start
                .wrapping_add(stored.wrapping_sub(projection.origin_start))
        })
    }

    pub(crate) fn query_parent_range(&self) -> Option<Range> {
        let entries = &self.tree.body.query_parents;
        let i = entries
            .binary_search_by_key(&self.index, |&(child, _)| child)
            .ok()?;
        Some(self.project_range(entries[i].1))
    }

    pub(crate) fn has_declared_range_origins(&self) -> bool {
        self.tree.has_declared_range_origins()
    }

    pub(crate) fn query_steps(&self) -> (u32, u32) {
        self.tree
            .body
            .query_steps
            .get(self.index as usize)
            .copied()
            .unwrap_or_default()
    }

    fn project_range(&self, range: Range) -> Range {
        Range {
            start_byte: self.project_byte(range.start_byte),
            end_byte: self.project_byte(range.end_byte),
            start_point: self.project_point(range.start_point),
            end_point: self.project_point(range.end_point),
        }
    }

    fn project_point(&self, stored: Point) -> Point {
        self.projection.map_or(stored, |projection| {
            ref_add_point(
                projection.start_point,
                ref_sub_point(stored, projection.origin_point),
            )
        })
    }

    /// A raw child handle sharing this handle's projection.
    fn stored_child(&self, i: u32) -> Option<Self> {
        let n = self.node();
        (i < n.child_count).then(|| Self {
            tree: self.tree,
            index: self.tree.body.children[(n.first_child + i) as usize],
            projection: None,
        })
    }

    fn stored_children(self) -> impl Iterator<Item = Self> + 't {
        let count = self.node().child_count;
        (0..count).filter_map(move |i| self.stored_child(i))
    }

    fn stored_parent(&self) -> Option<Self> {
        let p = self.node().parent;
        (p != u32::MAX).then_some(Self {
            tree: self.tree,
            index: p,
            projection: None,
        })
    }

    fn stored_depth(&self) -> u32 {
        let mut depth = 0;
        let mut node = *self;
        while let Some(parent) = node.stored_parent() {
            depth += 1;
            node = parent;
        }
        depth
    }

    /// Whether `ancestor` is this node or one of its stored ancestors.
    fn is_within(&self, ancestor: &Self) -> bool {
        let mut node = *self;
        loop {
            if node.index == ancestor.index && std::ptr::eq(node.tree, ancestor.tree) {
                return true;
            }
            match node.stored_parent() {
                Some(parent) => node = parent,
                None => return false,
            }
        }
    }

    fn stored_child_index(&self) -> Option<u32> {
        let parent = self.stored_parent()?;
        for i in 0..parent.node().child_count {
            if parent.stored_child(i)?.index == self.index {
                return Some(i);
            }
        }
        None
    }

    /// Arena index.
    #[must_use]
    pub fn index(&self) -> u32 {
        self.index
    }

    /// Opaque process-local identity, preserved for genuinely reused public nodes.
    #[must_use]
    pub fn id(&self) -> usize {
        self.geom().identity
    }

    /// Public symbol id.
    #[must_use]
    pub fn symbol(&self) -> SymbolId {
        self.tree.language.public_symbol(self.node().symbol)
    }

    /// Kind name.
    #[must_use]
    pub fn kind(&self) -> &'t str {
        self.tree.language.symbol_name(self.node().symbol)
    }

    /// Named node.
    #[must_use]
    pub fn is_named(&self) -> bool {
        self.tree.language.is_named(self.node().symbol)
    }

    /// Extra node.
    #[must_use]
    pub fn is_extra(&self) -> bool {
        self.node().flags & FLAG_EXTRA != 0
    }

    pub(crate) fn extra_scoped(&self) -> bool {
        self.node().flags & FLAG_EXTRA_SCOPE != 0
    }

    /// MISSING token.
    #[must_use]
    pub fn is_missing(&self) -> bool {
        self.node().flags & FLAG_MISSING != 0
    }

    /// ERROR node.
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.node().symbol == ERROR
    }

    /// This node or a descendant is an error or missing.
    #[must_use]
    pub fn has_error(&self) -> bool {
        self.node().flags & FLAG_HAS_ERROR != 0 || self.is_missing()
    }

    /// Start byte.
    #[must_use]
    pub fn start_byte(&self) -> u32 {
        self.project_byte(self.stored_start())
    }

    /// End byte.
    #[must_use]
    pub fn end_byte(&self) -> u32 {
        self.project_byte(self.stored_end())
    }

    /// Start (row, column in bytes).
    #[must_use]
    pub fn start_point(&self) -> (u32, u32) {
        self.project_point(self.stored_start_point())
    }

    /// End (row, column in bytes).
    #[must_use]
    pub fn end_point(&self) -> (u32, u32) {
        self.project_point(self.stored_end_point())
    }

    /// Start point in UTF-16 code units, not original-encoding bytes.
    #[must_use]
    pub fn start_point_utf16(&self) -> Point {
        self.utf16_point(self.start_point(), self.geom().utf16.0)
    }

    /// End point in UTF-16 code units, not original-encoding bytes.
    #[must_use]
    pub fn end_point_utf16(&self) -> Point {
        self.utf16_point(self.end_point(), self.geom().utf16.1)
    }

    // A UTF-16 source's byte column is two bytes per unit.
    fn utf16_point(&self, point: Point, utf16: Point) -> Point {
        if self
            .tree
            .body
            .source
            .as_ref()
            .is_some_and(|source| source.encoding == Encoding::Utf16)
        {
            (point.0, point.1 / 2)
        } else {
            utf16
        }
    }

    /// Whether these bytes are the tree's retained canonical source view.
    #[must_use]
    pub fn is_retained_source(&self, source: &[u8]) -> bool {
        self.tree
            .body
            .source
            .as_ref()
            .is_some_and(|map| std::ptr::eq(source, map.text.as_bytes()))
    }

    /// Canonical source bytes retained by the tree, when available.
    #[must_use]
    pub fn tree_source_bytes(&self) -> &[u8] {
        self.tree.canonical_source().unwrap_or("").as_bytes()
    }

    pub(crate) fn query_text<'s>(&self, source: &'s [u8], provided: bool) -> Option<&'s [u8]>
    where
        't: 's,
    {
        if !provided
            && let Some(map) = self
                .tree
                .body
                .source
                .as_ref()
                .filter(|map| map.encoding != Encoding::Utf8 || self.is_retained_source(source))
        {
            let (start, end) = self.geom().text;
            map.text.as_bytes().get(start as usize..end as usize)
        } else {
            source.get(self.start_byte() as usize..self.end_byte() as usize)
        }
    }
    pub(crate) fn query_byte(&self, relative: u32) -> u32 {
        if let Some(map) = &self.tree.body.source {
            let start = self.geom().text.0;
            map.location(start.saturating_add(relative)).0
        } else {
            self.start_byte().saturating_add(relative)
        }
    }

    /// Span in the retained canonical text, before caller-coordinate edits.
    /// Native text projections use this span, not original UTF-16 byte offsets.
    #[must_use]
    pub fn canonical_byte_range(&self) -> std::ops::Range<usize> {
        let (start, end) = self.geom().text;
        start as usize..end as usize
    }
    pub(crate) fn bind_control(&self, control: &dyn Control) {
        if let Some(source) = &self.tree.body.source
            && !source.is_identity_utf8()
        {
            crate::control::sealed::Sealed::bind_source(control, Arc::clone(source));
        } else {
            crate::control::sealed::Sealed::bind_lines(control, Arc::clone(&self.tree.body.lines));
        }
    }

    /// Number of public children.
    #[must_use]
    pub fn child_count(&self) -> u32 {
        self.node().child_count
    }

    /// Child `i`.
    #[must_use]
    pub fn child(&self, i: u32) -> Option<Self> {
        let n = self.node();
        (i < n.child_count).then(|| Self {
            tree: self.tree,
            index: self.tree.body.children[(n.first_child + i) as usize],
            projection: self.projection,
        })
    }

    /// Field name of child `i`.
    #[must_use]
    pub fn field_name_for_child(&self, i: u32) -> Option<&'t str> {
        self.child(i)
            .and_then(|c| self.tree.language.field_name(c.node().field))
    }

    /// Field id on the edge from the parent (0 for no field).
    #[must_use]
    pub fn field_id(&self) -> FieldId {
        self.node().field
    }

    /// Field name on the edge from the parent.
    #[must_use]
    pub fn field_name(&self) -> Option<&'t str> {
        self.tree.language.field_name(self.node().field)
    }

    /// Parent node.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        if self.projection.is_some() {
            return self.projected_parent();
        }
        self.stored_parent()
    }
}

impl PartialEq for NodeRef<'_, '_> {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index && std::ptr::eq(self.tree, other.tree)
    }
}
impl Eq for NodeRef<'_, '_> {}
