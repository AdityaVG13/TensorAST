//! `#[repr(C)]` ABI types, status codes, and opaque handles matching `include/tensorast.h`.

use crate::tree::PreorderIndex;
use std::ptr;
use std::sync::OnceLock;
use tensor_syntax::{InputEdit, Language, Parser, Point, Query, Range, TagsConfiguration, Tree};

/// Status code returned by fallible `ta_*` entrypoints.
pub type TaStatus = i32;

/// Operation succeeded.
pub const TA_OK: TaStatus = 0;
/// A required pointer argument was `NULL` (or `len > 0` with `ptr == NULL`).
pub const TA_ERR_NULL_ARG: TaStatus = 1;
/// An input byte slice was not valid UTF-8.
pub const TA_ERR_INVALID_UTF8: TaStatus = 2;
/// No language matched the requested name, path, or source.
pub const TA_ERR_UNKNOWN_LANGUAGE: TaStatus = 3;
/// Loading a language artifact or installed language failed.
pub const TA_ERR_LANGUAGE_LOAD: TaStatus = 4;
/// Parsing or reparsing was refused by the engine (or no language was set).
pub const TA_ERR_PARSE_REFUSED: TaStatus = 5;
/// An included range or query byte range was invalid.
pub const TA_ERR_INVALID_RANGE: TaStatus = 6;
/// Query compilation or execution failed.
pub const TA_ERR_QUERY: TaStatus = 7;
/// Tags configuration or tag generation failed.
pub const TA_ERR_TAGS: TaStatus = 8;
/// An index (such as `desc_idx`) was out of bounds.
pub const TA_ERR_OUT_OF_RANGE: TaStatus = 9;
/// A Rust panic was caught at the FFI boundary.
pub const TA_ERR_PANIC: TaStatus = 10;
/// A caller-supplied argument violated a precondition (e.g. mismatched query source bytes).
pub const TA_ERR_INVALID_ARG: TaStatus = 11;

/// Bitmask flag on [`TaNode::flags`]: node is named in the grammar.
pub const TA_NODE_FLAG_NAMED: u8 = 1 << 0;
/// Bitmask flag on [`TaNode::flags`]: node is an extra (e.g., comment).
pub const TA_NODE_FLAG_EXTRA: u8 = 1 << 1;
/// Bitmask flag on [`TaNode::flags`]: node is a synthesized `MISSING` token.
pub const TA_NODE_FLAG_MISSING: u8 = 1 << 2;
/// Bitmask flag on [`TaNode::flags`]: node is an `ERROR` node.
pub const TA_NODE_FLAG_ERROR: u8 = 1 << 3;
/// Bitmask flag on [`TaNode::flags`]: node or a descendant contains an error or missing token.
pub const TA_NODE_FLAG_HAS_ERROR: u8 = 1 << 4;
/// Bitmask flag on [`TaNode::flags`]: node was affected by an applied [`TaInputEdit`].
pub const TA_NODE_FLAG_HAS_CHANGES: u8 = 1 << 5;

/// Opaque handle to a [`tensor_syntax::Language`].
pub struct TaLanguage(pub(crate) Language);

/// Opaque handle to a [`tensor_syntax::Parser`].
pub struct TaParser(pub(crate) Parser);

/// Opaque handle to a [`tensor_syntax::Tree`] with cached parser settings and a lazy O(N) preorder index.
pub struct TaTree {
    pub(crate) tree: Tree,
    pub(crate) included_ranges: Vec<Range>,
    pub(crate) timeout_micros: u64,
    pub(crate) index: OnceLock<PreorderIndex>,
}

impl TaTree {
    #[must_use]
    pub(crate) fn new(tree: Tree, included_ranges: Vec<Range>, timeout_micros: u64) -> Self {
        Self {
            tree,
            included_ranges,
            timeout_micros,
            index: OnceLock::new(),
        }
    }
}

/// Opaque handle to a [`tensor_syntax::Query`].
pub struct TaQuery(pub(crate) Query);

/// Opaque handle to a [`tensor_syntax::TagsConfiguration`].
pub struct TaTagsConfig(pub(crate) TagsConfiguration);

/// Borrowed UTF-8 view (not NUL-terminated; valid while the owning handle is alive, or static).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaStrView {
    /// Pointer to UTF-8 bytes, or `NULL` when empty/absent.
    pub ptr: *const u8,
    /// Length in bytes.
    pub len: usize,
}

impl TaStrView {
    /// An empty/absent string view (`NULL`, `0`).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            ptr: ptr::null(),
            len: 0,
        }
    }

    /// Construct a view borrowing `s`.
    #[must_use]
    pub const fn from_str(s: &str) -> Self {
        if s.is_empty() {
            Self::empty()
        } else {
            Self {
                ptr: s.as_ptr(),
                len: s.len(),
            }
        }
    }
}

/// Heap-owned UTF-8 buffer (not NUL-terminated; release with [`crate::ta_string_free`]).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaOwnedStr {
    /// Pointer to heap-allocated UTF-8 bytes, or `NULL` when empty.
    pub ptr: *mut u8,
    /// Length in bytes.
    pub len: usize,
}

impl TaOwnedStr {
    /// An empty owned string (`NULL`, `0`) with no heap allocation.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            ptr: ptr::null_mut(),
            len: 0,
        }
    }

    /// Move `s` into a heap-owned FFI buffer.
    #[must_use]
    pub fn from_string(s: String) -> Self {
        Self::from_boxed_bytes(s.into_bytes().into_boxed_slice())
    }

    /// Move a boxed byte slice into a heap-owned FFI buffer.
    #[must_use]
    pub fn from_boxed_bytes(bytes: Box<[u8]>) -> Self {
        let len = bytes.len();
        if len == 0 {
            return Self::empty();
        }
        let ptr = Box::into_raw(bytes).cast::<u8>();
        Self { ptr, len }
    }
}

/// Zero-based `(row, byte-column)` source position.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaPoint {
    /// Zero-based line number.
    pub row: u32,
    /// Zero-based byte column within the line.
    pub column: u32,
}

impl From<Point> for TaPoint {
    fn from(p: Point) -> Self {
        Self {
            row: usize_to_u32(p.row),
            column: usize_to_u32(p.column),
        }
    }
}

impl From<TaPoint> for Point {
    fn from(p: TaPoint) -> Self {
        Self::new(p.row as usize, p.column as usize)
    }
}

/// Byte and point range.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaRange {
    /// Inclusive start byte offset.
    pub start_byte: u32,
    /// Exclusive end byte offset.
    pub end_byte: u32,
    /// Start position.
    pub start_point: TaPoint,
    /// End position.
    pub end_point: TaPoint,
}

impl From<Range> for TaRange {
    fn from(r: Range) -> Self {
        Self {
            start_byte: usize_to_u32(r.start_byte),
            end_byte: usize_to_u32(r.end_byte),
            start_point: TaPoint::from(r.start_point),
            end_point: TaPoint::from(r.end_point),
        }
    }
}

impl From<TaRange> for Range {
    fn from(r: TaRange) -> Self {
        Self {
            start_byte: r.start_byte as usize,
            end_byte: r.end_byte as usize,
            start_point: Point::from(r.start_point),
            end_point: Point::from(r.end_point),
        }
    }
}

/// Description of an incremental source edit.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaInputEdit {
    /// Byte offset where the edit begins.
    pub start_byte: u32,
    /// Old exclusive end byte offset.
    pub old_end_byte: u32,
    /// New exclusive end byte offset.
    pub new_end_byte: u32,
    /// Start point of the edit.
    pub start_point: TaPoint,
    /// Old end point of the edit.
    pub old_end_point: TaPoint,
    /// New end point of the edit.
    pub new_end_point: TaPoint,
}

impl From<TaInputEdit> for InputEdit {
    fn from(e: TaInputEdit) -> Self {
        Self {
            start_byte: e.start_byte as usize,
            old_end_byte: e.old_end_byte as usize,
            new_end_byte: e.new_end_byte as usize,
            start_position: Point::from(e.start_point),
            old_end_position: Point::from(e.old_end_point),
            new_end_position: Point::from(e.new_end_point),
        }
    }
}

/// Plain-old-data snapshot of a syntax node. `tree == NULL` denotes an absent/null node.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaNode {
    /// Owning tree handle, or `NULL` for a null node.
    pub tree: *const TaTree,
    /// Preorder descendant index from the tree root (`0` for root).
    pub descendant_idx: u32,
    /// Total child count (named + anonymous).
    pub child_count: u32,
    /// Named child count.
    pub named_child_count: u32,
    /// Inclusive start byte offset.
    pub start_byte: u32,
    /// Exclusive end byte offset.
    pub end_byte: u32,
    /// Start position.
    pub start_point: TaPoint,
    /// End position.
    pub end_point: TaPoint,
    /// Grammar symbol ID.
    pub kind_id: u16,
    /// Unaliased grammar symbol ID.
    pub grammar_id: u16,
    /// Bitmask of `TA_NODE_FLAG_*` flags.
    pub flags: u8,
    /// Explicit struct padding.
    pub(crate) pad: [u8; 3],
    /// Borrowed UTF-8 pointer to the node's kind name (valid while `tree` is alive).
    pub kind_ptr: *const u8,
    /// Byte length of `kind_ptr`.
    pub kind_len: usize,
    /// Borrowed UTF-8 pointer to the edge field name, or `NULL` if none.
    pub field_ptr: *const u8,
    /// Byte length of `field_ptr`.
    pub field_len: usize,
    /// Opaque process-local node identity.
    pub node_id: u64,
}

impl TaNode {
    /// A null/absent node (`tree == NULL`).
    #[must_use]
    pub const fn null() -> Self {
        Self {
            tree: ptr::null(),
            descendant_idx: 0,
            child_count: 0,
            named_child_count: 0,
            start_byte: 0,
            end_byte: 0,
            start_point: TaPoint { row: 0, column: 0 },
            end_point: TaPoint { row: 0, column: 0 },
            kind_id: 0,
            grammar_id: 0,
            flags: 0,
            pad: [0; 3],
            kind_ptr: ptr::null(),
            kind_len: 0,
            field_ptr: ptr::null(),
            field_len: 0,
            node_id: 0,
        }
    }
}

/// Sentinel index in [`TaWalkNode`] indicating no parent, child, or sibling.
pub const TA_WALK_NONE: u32 = u32::MAX;

/// One node in a flat preorder walk returned by [`crate::ta_node_walk_preorder`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaWalkNode {
    /// Snapshot of this node (with tree-global `descendant_idx`).
    pub node: TaNode,
    /// Index of the parent in the returned walk slice, or [`TA_WALK_NONE`] for the walk root.
    pub parent_idx: u32,
    /// Index of the first child in the returned walk slice, or [`TA_WALK_NONE`] for a leaf.
    pub first_child_idx: u32,
    /// Index of the next sibling in the returned walk slice, or [`TA_WALK_NONE`] if last.
    pub next_sibling_idx: u32,
    /// Explicit struct padding.
    pub(crate) pad: u32,
}

/// Optional execution bounds for [`crate::ta_query_exec`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaQueryOptions {
    /// Start byte (`0` with `end_byte == 0` means unbounded; `start_byte > 0` with `end_byte == 0` means `start_byte..src_len`).
    pub start_byte: u32,
    /// Exclusive end byte (`0` means end of source when `start_byte > 0`, or unbounded when `start_byte == 0`).
    pub end_byte: u32,
    /// Maximum concurrent in-progress matches (`0` means unlimited).
    pub match_limit: u32,
    /// Maximum start depth (`0` or `u32::MAX` means unlimited, so zero-initialized `{0}` is valid).
    pub max_start_depth: u32,
}

/// One captured node within a [`TaQueryResult`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaQueryCapture {
    /// Captured node snapshot.
    pub node: TaNode,
    /// Capture index in the query's capture table.
    pub capture_index: u32,
    /// Explicit struct padding.
    pub(crate) pad: u32,
}

/// One query match referencing a contiguous slice of [`TaQueryResult::captures`].
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaQueryMatch {
    /// Pattern index that matched.
    pub pattern_index: u32,
    /// Starting index in [`TaQueryResult::captures`].
    pub capture_start: u32,
    /// Number of captures belonging to this match.
    pub capture_count: u32,
    /// Explicit struct padding.
    pub(crate) pad: u32,
}

/// Batch query execution result (release with [`crate::ta_query_result_free`]).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaQueryResult {
    /// Heap-owned array of matches, or `NULL` when `match_count == 0`.
    pub matches: *mut TaQueryMatch,
    /// Number of entries in `matches`.
    pub match_count: usize,
    /// Heap-owned flat array of captures, or `NULL` when `capture_count == 0`.
    pub captures: *mut TaQueryCapture,
    /// Number of entries in `captures`.
    pub capture_count: usize,
    /// Whether query execution hit its match limit.
    pub did_exceed_match_limit: bool,
}

impl TaQueryResult {
    /// An empty query result with no heap allocations.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            matches: ptr::null_mut(),
            match_count: 0,
            captures: ptr::null_mut(),
            capture_count: 0,
            did_exceed_match_limit: false,
        }
    }
}

/// One extracted code-navigation tag.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaTag {
    /// Construct start byte offset.
    pub start_byte: u32,
    /// Construct exclusive end byte offset.
    pub end_byte: u32,
    /// `@name` start byte offset.
    pub name_start_byte: u32,
    /// `@name` exclusive end byte offset.
    pub name_end_byte: u32,
    /// Trimmed line start byte offset.
    pub line_start_byte: u32,
    /// Trimmed line exclusive end byte offset.
    pub line_end_byte: u32,
    /// `@name` start position.
    pub start_point: TaPoint,
    /// `@name` end position.
    pub end_point: TaPoint,
    /// `@name` UTF-16 start column within its line.
    pub utf16_col_start: u32,
    /// `@name` UTF-16 end column within its line.
    pub utf16_col_end: u32,
    /// Syntax type index.
    pub syntax_type_id: u32,
    /// `true` for `@definition.*`, `false` for `@reference.*`.
    pub is_definition: bool,
    /// Explicit struct padding.
    pub(crate) pad: [u8; 3],
    /// Heap-owned UTF-8 syntax type suffix (freed by [`crate::ta_tags_result_free`]).
    pub syntax_type_ptr: *mut u8,
    /// Byte length of `syntax_type_ptr`.
    pub syntax_type_len: usize,
    /// Heap-owned UTF-8 documentation string, or `NULL` if none.
    pub docs_ptr: *mut u8,
    /// Byte length of `docs_ptr`.
    pub docs_len: usize,
}

/// Batch tags result (release with [`crate::ta_tags_result_free`]).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TaTagsResult {
    /// Heap-owned array of tags, or `NULL` when `count == 0`.
    pub tags: *mut TaTag,
    /// Number of entries in `tags`.
    pub count: usize,
    /// Whether the parsed syntax tree contained any error nodes.
    pub has_error: bool,
}

impl TaTagsResult {
    /// An empty tags result with no heap allocations.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            tags: ptr::null_mut(),
            count: 0,
            has_error: false,
        }
    }
}

/// Saturating `usize -> u32` conversion for C ABI coordinates.
#[inline]
pub(crate) fn usize_to_u32(v: usize) -> u32 {
    u32::try_from(v).unwrap_or(u32::MAX)
}

/// Saturating `usize -> u64` conversion for C ABI IDs.
#[inline]
pub(crate) fn usize_to_u64(v: usize) -> u64 {
    u64::try_from(v).unwrap_or(u64::MAX)
}
