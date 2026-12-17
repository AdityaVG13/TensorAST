//! Tree lifecycle, incremental edits, ranges, and O(1)/O(N) bounds-checked node navigation FFI.

use crate::types::{
    TA_ERR_INVALID_RANGE, TA_ERR_NULL_ARG, TA_ERR_OUT_OF_RANGE, TA_ERR_PARSE_REFUSED,
    TA_NODE_FLAG_ERROR, TA_NODE_FLAG_EXTRA, TA_NODE_FLAG_HAS_CHANGES, TA_NODE_FLAG_HAS_ERROR,
    TA_NODE_FLAG_MISSING, TA_NODE_FLAG_NAMED, TA_OK, TA_WALK_NONE, TaInputEdit, TaLanguage, TaNode,
    TaOwnedStr, TaPoint, TaRange, TaStatus, TaStrView, TaTree, TaWalkNode, usize_to_u32,
    usize_to_u64,
};
use crate::{
    boxed_slice_into_raw, catch_ffi, catch_ffi_status, clear_err, free_boxed_slice, input_str,
    write_err, write_out_ptr,
};
use std::collections::HashMap;
use std::ptr;
use std::sync::OnceLock;
use tensor_syntax::{InputEdit, Language, Node, Parser, Tree};

/// Stable POD key identifying a node within a single tree.
pub(crate) type NodeKey = (usize, usize, usize, u16);

/// Compute the stable [`NodeKey`] for `node`.
#[must_use]
pub(crate) fn node_key(node: Node<'_>) -> NodeKey {
    (node.id(), node.start_byte(), node.end_byte(), node.kind_id())
}

/// Build a [`TaNode`] snapshot with a precomputed `named_child_count`.
#[must_use]
pub(crate) fn make_ta_node_with_named_count(
    tree_ptr: *const TaTree,
    node: Node<'_>,
    desc_idx: u32,
    named_child_count: u32,
    field_name: Option<&str>,
) -> TaNode {
    let mut flags = 0_u8;
    if node.is_named() {
        flags |= TA_NODE_FLAG_NAMED;
    }
    if node.is_extra() {
        flags |= TA_NODE_FLAG_EXTRA;
    }
    if node.is_missing() {
        flags |= TA_NODE_FLAG_MISSING;
    }
    if node.is_error() {
        flags |= TA_NODE_FLAG_ERROR;
    }
    if node.has_error() {
        flags |= TA_NODE_FLAG_HAS_ERROR;
    }
    if node.has_changes() {
        flags |= TA_NODE_FLAG_HAS_CHANGES;
    }

    let kind_view = TaStrView::from_str(node.kind());
    let field_view = field_name.map_or(TaStrView::empty(), TaStrView::from_str);

    TaNode {
        tree: tree_ptr,
        descendant_idx: desc_idx,
        child_count: node.child_count(),
        named_child_count,
        start_byte: usize_to_u32(node.start_byte()),
        end_byte: usize_to_u32(node.end_byte()),
        start_point: TaPoint::from(node.start_position()),
        end_point: TaPoint::from(node.end_position()),
        kind_id: node.kind_id(),
        grammar_id: node.grammar_id(),
        flags,
        pad: [0; 3],
        kind_ptr: kind_view.ptr,
        kind_len: kind_view.len,
        field_ptr: field_view.ptr,
        field_len: field_view.len,
        node_id: usize_to_u64(node.id()),
    }
}

/// Build a [`TaNode`] snapshot from a [`Node`], preorder `desc_idx`, and optional field name.
#[must_use]
pub(crate) fn make_ta_node(
    tree_ptr: *const TaTree,
    node: Node<'_>,
    desc_idx: u32,
    field_name: Option<&str>,
) -> TaNode {
    let named_count = usize_to_u32(node.named_child_count());
    make_ta_node_with_named_count(tree_ptr, node, desc_idx, named_count, field_name)
}

/// One entry in a lazily constructed, strictly O(N) preorder node table for a [`TaTree`].
#[derive(Clone, Copy)]
pub(crate) struct IndexedNode {
    /// Cached node snapshot (`tree` is stored as `NULL` and stamped on return).
    pub(crate) node: TaNode,
    /// Parent preorder index, or [`TA_WALK_NONE`] for root.
    pub(crate) parent: u32,
    /// Ordinal index within parent's children (`0` for root).
    pub(crate) child_ordinal: u32,
    /// First child preorder index, or [`TA_WALK_NONE`].
    pub(crate) first_child: u32,
    /// Next sibling preorder index, or [`TA_WALK_NONE`].
    pub(crate) next_sibling: u32,
    /// Previous sibling preorder index, or [`TA_WALK_NONE`].
    pub(crate) prev_sibling: u32,
    /// Next named sibling preorder index, or [`TA_WALK_NONE`].
    pub(crate) next_named_sibling: u32,
    /// Previous named sibling preorder index, or [`TA_WALK_NONE`].
    pub(crate) prev_named_sibling: u32,
    /// Number of nodes in this subtree including self (`>= 1`).
    pub(crate) subtree_size: u32,
    /// Start offset in [`PreorderIndex::all_children`].
    pub(crate) children_start: u32,
    /// Start offset in [`PreorderIndex::named_children`].
    pub(crate) named_children_start: u32,
}

impl IndexedNode {
    #[inline]
    pub(crate) const fn stamped(self, tree_ptr: *const TaTree) -> TaNode {
        let mut out = self.node;
        out.tree = tree_ptr;
        out
    }
}

pub(crate) struct PreorderIndex {
    pub(crate) nodes: Vec<IndexedNode>,
    pub(crate) all_children: Vec<u32>,
    pub(crate) named_children: Vec<u32>,
    node_map: OnceLock<HashMap<NodeKey, u32>>,
}

// SAFETY: `PreorderIndex` lives inside `TaTree` alongside the `tensor_syntax::Tree` whose
// `Arc`-backed `Language` owns all immutable symbol/field strings referenced by `TaNode.kind_ptr`
// and `TaNode.field_ptr`. `TaNode.tree` is stored as `NULL` and stamped on return. The index is
// never exposed outside `TaTree` and is dropped on `ta_tree_edit` / `ta_tree_free`.
unsafe impl Send for PreorderIndex {}
// SAFETY: Shared references only read immutable vectors/maps and static/Arc-backed UTF-8 pointers.
unsafe impl Sync for PreorderIndex {}

struct BuildFrame<'a> {
    node: Node<'a>,
    desc_idx: u32,
    next_child: u32,
    child_count: u32,
    prev_sibling: u32,
    children_start: u32,
}

struct IndexBuilder<'a> {
    nodes: Vec<IndexedNode>,
    all_children: Vec<u32>,
    named_children: Vec<u32>,
    stack: Vec<BuildFrame<'a>>,
}

impl<'a> IndexBuilder<'a> {
    fn push_node(
        &mut self,
        node: Node<'a>,
        parent: u32,
        child_ordinal: u32,
        prev_sibling: u32,
        field_name: Option<&'a str>,
    ) -> u32 {
        let desc_idx = usize_to_u32(self.nodes.len());
        let child_count = node.child_count();

        let children_start = usize_to_u32(self.all_children.len());
        self.all_children
            .resize(self.all_children.len() + child_count as usize, TA_WALK_NONE);

        // named_child_count and named_children_start are filled when this frame finishes.
        let snapshot = make_ta_node_with_named_count(ptr::null(), node, desc_idx, 0, field_name);
        self.nodes.push(IndexedNode {
            node: snapshot,
            parent,
            child_ordinal,
            first_child: TA_WALK_NONE,
            next_sibling: TA_WALK_NONE,
            prev_sibling,
            next_named_sibling: TA_WALK_NONE,
            prev_named_sibling: TA_WALK_NONE,
            subtree_size: 1,
            children_start,
            named_children_start: 0,
        });

        if child_count > 0 {
            self.stack.push(BuildFrame {
                node,
                desc_idx,
                next_child: 0,
                child_count,
                prev_sibling: TA_WALK_NONE,
                children_start,
            });
        }
        desc_idx
    }
}

impl PreorderIndex {
    #[must_use]
    pub(crate) fn build(tree: &Tree) -> Self {
        let est = (tree.source().len() / 8).clamp(64, 65536);
        let mut b = IndexBuilder {
            nodes: Vec::with_capacity(est),
            all_children: Vec::with_capacity(est),
            named_children: Vec::with_capacity(est / 2),
            stack: Vec::with_capacity(64),
        };

        let root = tree.root_node();
        b.push_node(root, TA_WALK_NONE, 0, TA_WALK_NONE, None);

        while let Some(frame) = b.stack.last_mut() {
            if frame.next_child < frame.child_count {
                let k = frame.next_child;
                frame.next_child += 1;
                let parent_desc = frame.desc_idx;
                let prev_sib = frame.prev_sibling;
                let children_start = frame.children_start;
                let parent_node = frame.node;

                let Some(child) = parent_node.child(k) else {
                    continue;
                };
                let field_name = parent_node.field_name_for_child(k);
                let child_desc = usize_to_u32(b.nodes.len());

                b.all_children[(children_start + k) as usize] = child_desc;
                if prev_sib == TA_WALK_NONE {
                    b.nodes[parent_desc as usize].first_child = child_desc;
                } else {
                    b.nodes[prev_sib as usize].next_sibling = child_desc;
                }
                frame.prev_sibling = child_desc;

                b.push_node(child, parent_desc, k, prev_sib, field_name);
            } else {
                let Some(done) = b.stack.pop() else {
                    break;
                };
                let end_desc = usize_to_u32(b.nodes.len());
                let c_start = done.children_start as usize;
                let c_end = c_start + done.child_count as usize;
                let named_start = usize_to_u32(b.named_children.len());

                let mut prev_named = TA_WALK_NONE;
                for &c_idx in &b.all_children[c_start..c_end] {
                    if c_idx == TA_WALK_NONE {
                        continue;
                    }
                    b.nodes[c_idx as usize].prev_named_sibling = prev_named;
                    if (b.nodes[c_idx as usize].node.flags & TA_NODE_FLAG_NAMED) != 0 {
                        b.named_children.push(c_idx);
                        prev_named = c_idx;
                    }
                }

                let named_count = usize_to_u32(b.named_children.len()) - named_start;
                let parent_entry = &mut b.nodes[done.desc_idx as usize];
                parent_entry.subtree_size = end_desc.saturating_sub(done.desc_idx);
                parent_entry.named_children_start = named_start;
                parent_entry.node.named_child_count = named_count;

                let mut next_named = TA_WALK_NONE;
                for &c_idx in b.all_children[c_start..c_end].iter().rev() {
                    if c_idx == TA_WALK_NONE {
                        continue;
                    }
                    b.nodes[c_idx as usize].next_named_sibling = next_named;
                    if (b.nodes[c_idx as usize].node.flags & TA_NODE_FLAG_NAMED) != 0 {
                        next_named = c_idx;
                    }
                }
            }
        }

        Self {
            nodes: b.nodes,
            all_children: b.all_children,
            named_children: b.named_children,
            node_map: OnceLock::new(),
        }
    }

    #[must_use]
    pub(crate) fn node_map(&self) -> &HashMap<NodeKey, u32> {
        self.node_map.get_or_init(|| {
            let mut map = HashMap::with_capacity(self.nodes.len());
            for (i, entry) in self.nodes.iter().enumerate() {
                let n = &entry.node;
                let key = (
                    usize::try_from(n.node_id).unwrap_or(usize::MAX),
                    n.start_byte as usize,
                    n.end_byte as usize,
                    n.kind_id,
                );
                map.insert(key, usize_to_u32(i));
            }
            map
        })
    }

    #[must_use]
    pub(crate) fn resolve_node<'a>(&self, tree: &'a Tree, desc_idx: u32) -> Option<Node<'a>> {
        let mut cur = desc_idx as usize;
        if cur >= self.nodes.len() {
            return None;
        }
        if cur == 0 {
            return Some(tree.root_node());
        }
        let mut stack_buf = [0_u32; 64];
        let mut stack_len = 0_usize;
        let mut overflow: Vec<u32> = Vec::new();
        while cur != 0 {
            let entry = self.nodes[cur];
            if stack_len < stack_buf.len() {
                stack_buf[stack_len] = entry.child_ordinal;
                stack_len += 1;
            } else {
                overflow.push(entry.child_ordinal);
            }
            if entry.parent == TA_WALK_NONE {
                return None;
            }
            cur = entry.parent as usize;
        }
        let mut node = tree.root_node();
        for &ordinal in overflow.iter().rev() {
            node = node.child(ordinal)?;
        }
        for &ordinal in stack_buf[..stack_len].iter().rev() {
            node = node.child(ordinal)?;
        }
        Some(node)
    }

    /// Look up an indexed node by `desc_idx`.
    #[inline]
    #[must_use]
    pub(crate) fn get(&self, desc_idx: u32) -> Option<&IndexedNode> {
        self.nodes.get(desc_idx as usize)
    }
}

impl TaTree {
    /// Return (lazily initializing in O(N) on first call) this tree's preorder index.
    #[must_use]
    pub(crate) fn preorder_index(&self) -> &PreorderIndex {
        self.index.get_or_init(|| PreorderIndex::build(&self.tree))
    }

    /// Resolve `desc_idx` to a [`Node`] without forcing index construction for root (`0`).
    #[must_use]
    pub(crate) fn resolve_node(&self, desc_idx: u32) -> Option<Node<'_>> {
        if desc_idx == 0 {
            return Some(self.tree.root_node());
        }
        self.preorder_index().resolve_node(&self.tree, desc_idx)
    }
}

/// Free a [`TaTree`]. No-op if `tree` is `NULL`.
///
/// # Safety
/// `tree` must be `NULL` or a pointer returned by `ta_parser_parse`, `ta_tree_clone`, or
/// `ta_tree_reparse` that has not already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_free(tree: *mut TaTree) {
    if tree.is_null() {
        return;
    }
    catch_ffi((), || {
        // SAFETY: `tree` is non-null and owned by the caller per contract.
        let _ = unsafe { Box::from_raw(tree) };
    });
}

/// Clone `tree`, returning a new owned [`TaTree`] or `NULL` if `tree` is `NULL`.
///
/// Preserves the parser `included_ranges` and `timeout_micros` carried by `tree`.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_clone(tree: *const TaTree) -> *mut TaTree {
    catch_ffi(ptr::null_mut(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            return ptr::null_mut();
        };
        Box::into_raw(Box::new(TaTree::new(
            tree.tree.clone(),
            tree.included_ranges.clone(),
            tree.timeout_micros,
        )))
    })
}

/// Return the root [`TaNode`] of `tree`, or a null `TaNode` if `tree` is `NULL`.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_root_node(tree: *const TaTree) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        if let Some(idx) = tree_ref.index.get() {
            return idx
                .get(0)
                .map_or(TaNode::null(), |entry| entry.stamped(tree));
        }
        make_ta_node(tree, tree_ref.tree.root_node(), 0, None)
    })
}

/// Return whether `tree` contains any syntax error or missing token.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_has_error(tree: *const TaTree) -> bool {
    catch_ffi(false, || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            return false;
        };
        tree.tree.has_error()
    })
}

/// Return a borrowed view of the source text retained by `tree`.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_source(tree: *const TaTree) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            return TaStrView::empty();
        };
        TaStrView::from_str(tree.tree.source())
    })
}

/// Return a newly allocated [`TaLanguage`] handle cloned from `tree` (free with `ta_language_free`).
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_language(tree: *const TaTree) -> *mut TaLanguage {
    catch_ffi(ptr::null_mut(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            return ptr::null_mut();
        };
        let lang = Language::from(tree.tree.language());
        Box::into_raw(Box::new(TaLanguage(lang)))
    })
}

/// Apply an incremental edit in place to `tree`. No-op if `tree` or `edit` is `NULL`.
///
/// # Safety
/// - `tree` must be `NULL` or a valid, exclusively owned pointer to a `TaTree`.
/// - `edit` must be `NULL` or a valid pointer to a `TaInputEdit`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_edit(tree: *mut TaTree, edit: *const TaInputEdit) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `tree` is null or exclusively valid.
        let Some(tree) = (unsafe { tree.as_mut() }) else {
            return;
        };
        // SAFETY: Caller guarantees `edit` is null or valid.
        let Some(edit) = (unsafe { edit.as_ref() }) else {
            return;
        };
        let converted = InputEdit::from(*edit);
        tree.tree.edit(&converted);
        let _ = tree.index.take();
    });
}

/// Incrementally reparse `src` against an edited `tree`, preserving its included ranges and timeout.
///
/// # Safety
/// - `tree` must be a valid pointer to a live `TaTree`.
/// - `src` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaTree`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_reparse(
    tree: *const TaTree,
    src: *const u8,
    len: usize,
    out: *mut *mut TaTree,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
        let src_str = unsafe { input_str(src, len, err_out)? };
        let lang = Language::from(tree.tree.language());
        let mut parser = Parser::new();
        if let Err(err) = parser.set_language(&lang) {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, err.to_string()) };
            return Err(TA_ERR_PARSE_REFUSED);
        }
        if !tree.included_ranges.is_empty()
            && let Err(err) = parser.set_included_ranges(&tree.included_ranges)
        {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, err.to_string()) };
            return Err(TA_ERR_INVALID_RANGE);
        }
        if tree.timeout_micros != 0 {
            parser.set_timeout_micros(tree.timeout_micros);
        }
        let Some(new_tree) = parser.parse(src_str, Some(&tree.tree)) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "reparse refused by engine".to_owned()) };
            return Err(TA_ERR_PARSE_REFUSED);
        };
        let boxed = Box::into_raw(Box::new(TaTree::new(
            new_tree,
            tree.included_ranges.clone(),
            tree.timeout_micros,
        )));
        // SAFETY: `out` was verified non-null above.
        unsafe { *out = boxed };
        Ok(TA_OK)
    })
}

/// Compute the byte/point ranges that changed between `old_tree` and `new_tree`.
///
/// Free the returned array with [`crate::ta_ranges_free`].
///
/// # Safety
/// - `old_tree` and `new_tree` must be valid pointers to live `TaTree`s.
/// - `out_ptr` and `out_len` must be valid, writable pointers.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_changed_ranges(
    old_tree: *const TaTree,
    new_tree: *const TaTree,
    out_ptr: *mut *mut TaRange,
    out_len: *mut usize,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out_ptr` is null or writable.
        unsafe { write_out_ptr(out_ptr, ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `out_len` is null or writable.
        unsafe { write_out_ptr(out_len, 0, err_out)? };
        // SAFETY: Caller guarantees `old_tree` is null or a valid live `TaTree`.
        let Some(old_tree) = (unsafe { old_tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "old_tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `new_tree` is null or a valid live `TaTree`.
        let Some(new_tree) = (unsafe { new_tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "new_tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let ranges: Box<[TaRange]> = old_tree
            .tree
            .changed_ranges(&new_tree.tree)
            .map(TaRange::from)
            .collect();
        let (ptr, len) = boxed_slice_into_raw(ranges);
        // SAFETY: `out_ptr` and `out_len` were verified non-null above.
        unsafe {
            *out_ptr = ptr;
            *out_len = len;
        }
        Ok(TA_OK)
    })
}

/// Return the included ranges used when parsing `tree`.
///
/// Free the returned array with [`crate::ta_ranges_free`].
///
/// # Safety
/// - `tree` must be a valid pointer to a live `TaTree`.
/// - `out_ptr` and `out_len` must be valid, writable pointers.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_included_ranges(
    tree: *const TaTree,
    out_ptr: *mut *mut TaRange,
    out_len: *mut usize,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out_ptr` is null or writable.
        unsafe { write_out_ptr(out_ptr, ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `out_len` is null or writable.
        unsafe { write_out_ptr(out_len, 0, err_out)? };
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let ranges: Box<[TaRange]> = tree
            .tree
            .included_ranges()
            .into_iter()
            .map(TaRange::from)
            .collect();
        let (ptr, len) = boxed_slice_into_raw(ranges);
        // SAFETY: `out_ptr` and `out_len` were verified non-null above.
        unsafe {
            *out_ptr = ptr;
            *out_len = len;
        }
        Ok(TA_OK)
    })
}

/// Return the `child_idx`-th child of node `desc_idx`, or a null `TaNode` if absent/out of bounds.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_child(
    tree: *const TaTree,
    desc_idx: u32,
    child_idx: u32,
) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if child_idx >= entry.node.child_count {
            return TaNode::null();
        }
        let Some(&child_desc) = index
            .all_children
            .get((entry.children_start + child_idx) as usize)
        else {
            return TaNode::null();
        };
        index
            .get(child_desc)
            .map_or(TaNode::null(), |child| child.stamped(tree))
    })
}

/// Return the `child_idx`-th named child of node `desc_idx`, or a null `TaNode` if absent.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_named_child(
    tree: *const TaTree,
    desc_idx: u32,
    child_idx: u32,
) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if child_idx >= entry.node.named_child_count {
            return TaNode::null();
        }
        let Some(&child_desc) = index
            .named_children
            .get((entry.named_children_start + child_idx) as usize)
        else {
            return TaNode::null();
        };
        index
            .get(child_desc)
            .map_or(TaNode::null(), |child| child.stamped(tree))
    })
}

/// Return the first child of node `desc_idx` on the edge named `field`, or a null `TaNode`.
///
/// Delegates directly to `tensor_syntax::Node::child_by_field_name` for exact core parity
/// (including hidden/inherited fields and `ERROR` node behavior).
///
/// # Safety
/// - `tree` must be `NULL` or a valid pointer to a live `TaTree`.
/// - `field` must be valid for `field_len` bytes when `field_len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_child_by_field_name(
    tree: *const TaTree,
    desc_idx: u32,
    field: *const u8,
    field_len: usize,
) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        // SAFETY: Caller guarantees `field` is valid for `field_len` bytes if `field_len > 0`.
        let Ok(field_str) = (unsafe { input_str(field, field_len, ptr::null_mut()) }) else {
            return TaNode::null();
        };
        if field_str.is_empty() {
            return TaNode::null();
        }
        let index = tree_ref.preorder_index();
        let Some(node) = index.resolve_node(&tree_ref.tree, desc_idx) else {
            return TaNode::null();
        };
        let Some(target) = node.child_by_field_name(field_str) else {
            return TaNode::null();
        };
        let Some(&target_desc) = index.node_map().get(&node_key(target)) else {
            return TaNode::null();
        };
        index
            .get(target_desc)
            .map_or(TaNode::null(), |entry| entry.stamped(tree))
    })
}

/// Return the field name on the edge to `child_idx`-th child of node `desc_idx`, or empty.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_field_name_for_child(
    tree: *const TaTree,
    desc_idx: u32,
    child_idx: u32,
) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaStrView::empty();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaStrView::empty();
        };
        if child_idx >= entry.node.child_count {
            return TaStrView::empty();
        }
        let Some(&child_desc) = index
            .all_children
            .get((entry.children_start + child_idx) as usize)
        else {
            return TaStrView::empty();
        };
        index.get(child_desc).map_or(TaStrView::empty(), |child| {
            TaStrView {
                ptr: child.node.field_ptr,
                len: child.node.field_len,
            }
        })
    })
}

/// Return the parent of node `desc_idx`, or a null `TaNode` if `desc_idx` is root or out of bounds.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_parent(tree: *const TaTree, desc_idx: u32) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if entry.parent == TA_WALK_NONE {
            return TaNode::null();
        }
        index
            .get(entry.parent)
            .map_or(TaNode::null(), |parent| parent.stamped(tree))
    })
}

/// Return the next sibling of node `desc_idx`, or a null `TaNode` if absent.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_next_sibling(tree: *const TaTree, desc_idx: u32) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if entry.next_sibling == TA_WALK_NONE {
            return TaNode::null();
        }
        index
            .get(entry.next_sibling)
            .map_or(TaNode::null(), |sib| sib.stamped(tree))
    })
}

/// Return the previous sibling of node `desc_idx`, or a null `TaNode` if absent.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_prev_sibling(tree: *const TaTree, desc_idx: u32) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if entry.prev_sibling == TA_WALK_NONE {
            return TaNode::null();
        }
        index
            .get(entry.prev_sibling)
            .map_or(TaNode::null(), |sib| sib.stamped(tree))
    })
}

/// Return the next named sibling of node `desc_idx`, or a null `TaNode` if absent.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_next_named_sibling(tree: *const TaTree, desc_idx: u32) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if entry.next_named_sibling == TA_WALK_NONE {
            return TaNode::null();
        }
        index
            .get(entry.next_named_sibling)
            .map_or(TaNode::null(), |sib| sib.stamped(tree))
    })
}

/// Return the previous named sibling of node `desc_idx`, or a null `TaNode` if absent.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_prev_named_sibling(tree: *const TaTree, desc_idx: u32) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(entry) = index.get(desc_idx) else {
            return TaNode::null();
        };
        if entry.prev_named_sibling == TA_WALK_NONE {
            return TaNode::null();
        }
        index
            .get(entry.prev_named_sibling)
            .map_or(TaNode::null(), |sib| sib.stamped(tree))
    })
}

/// Return the smallest descendant of `desc_idx` covering half-open `[start, end)`, or null.
///
/// `start > end` returns null; an empty range (`start == end`) prefers the child on its right.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_descendant_for_byte_range(
    tree: *const TaTree,
    desc_idx: u32,
    start: u32,
    end: u32,
) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(node) = index.resolve_node(&tree_ref.tree, desc_idx) else {
            return TaNode::null();
        };
        let Some(target) = node.descendant_for_byte_range(start as usize, end as usize) else {
            return TaNode::null();
        };
        let Some(&target_desc) = index.node_map().get(&node_key(target)) else {
            return TaNode::null();
        };
        index
            .get(target_desc)
            .map_or(TaNode::null(), |entry| entry.stamped(tree))
    })
}

/// Return the smallest named descendant of `desc_idx` covering half-open `[start, end)`, or null.
///
/// `start > end` returns null; an empty range (`start == end`) prefers the child on its right.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_named_descendant_for_byte_range(
    tree: *const TaTree,
    desc_idx: u32,
    start: u32,
    end: u32,
) -> TaNode {
    catch_ffi(TaNode::null(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaNode::null();
        };
        let index = tree_ref.preorder_index();
        let Some(node) = index.resolve_node(&tree_ref.tree, desc_idx) else {
            return TaNode::null();
        };
        let Some(target) = node.named_descendant_for_byte_range(start as usize, end as usize)
        else {
            return TaNode::null();
        };
        let Some(&target_desc) = index.node_map().get(&node_key(target)) else {
            return TaNode::null();
        };
        index
            .get(target_desc)
            .map_or(TaNode::null(), |entry| entry.stamped(tree))
    })
}

/// Format node `desc_idx` as an S-expression. Free with [`crate::ta_string_free`].
///
/// Returns an empty `TaOwnedStr` if `tree` is `NULL` or `desc_idx` is out of bounds.
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_to_sexp(tree: *const TaTree, desc_idx: u32) -> TaOwnedStr {
    catch_ffi(TaOwnedStr::empty(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            return TaOwnedStr::empty();
        };
        let Some(node) = tree_ref.resolve_node(desc_idx) else {
            return TaOwnedStr::empty();
        };
        TaOwnedStr::from_string(node.to_sexp())
    })
}

/// Walk the subtree rooted at `root_desc_idx` in a single O(subtree) preorder pass, returning a
/// flat array of [`TaWalkNode`] entries linked by parent, first-child, and next-sibling indices.
///
/// Free the returned array with [`ta_walk_nodes_free`].
///
/// # Safety
/// - `tree` must be a valid pointer to a live `TaTree`.
/// - `out_ptr` and `out_len` must be valid, writable pointers.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_node_walk_preorder(
    tree: *const TaTree,
    root_desc_idx: u32,
    out_ptr: *mut *mut TaWalkNode,
    out_len: *mut usize,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out_ptr` is null or writable.
        unsafe { write_out_ptr(out_ptr, ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `out_len` is null or writable.
        unsafe { write_out_ptr(out_len, 0, err_out)? };
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let index = tree_ref.preorder_index();
        let Some(root_entry) = index.get(root_desc_idx) else {
            // SAFETY: `err_out` is null or writable.
            unsafe {
                write_err(
                    err_out,
                    format!("root_desc_idx {root_desc_idx} out of range"),
                );
            }
            return Err(TA_ERR_OUT_OF_RANGE);
        };

        let start = root_desc_idx as usize;
        let count = root_entry.subtree_size as usize;
        let slice = &index.nodes[start..start + count];
        let mut nodes: Vec<TaWalkNode> = Vec::with_capacity(count);
        for (offset, entry) in slice.iter().enumerate() {
            let (parent_idx, next_sibling_idx) = if offset == 0 {
                (TA_WALK_NONE, TA_WALK_NONE)
            } else {
                let p = entry.parent.saturating_sub(root_desc_idx);
                let ns = if entry.next_sibling == TA_WALK_NONE {
                    TA_WALK_NONE
                } else {
                    entry.next_sibling.saturating_sub(root_desc_idx)
                };
                (p, ns)
            };
            let first_child_idx = if entry.first_child == TA_WALK_NONE {
                TA_WALK_NONE
            } else {
                entry.first_child.saturating_sub(root_desc_idx)
            };
            nodes.push(TaWalkNode {
                node: entry.stamped(tree),
                parent_idx,
                first_child_idx,
                next_sibling_idx,
                pad: 0,
            });
        }

        let (raw_ptr, len) = boxed_slice_into_raw(nodes.into_boxed_slice());
        // SAFETY: `out_ptr` and `out_len` were verified non-null above.
        unsafe {
            *out_ptr = raw_ptr;
            *out_len = len;
        }
        Ok(TA_OK)
    })
}

/// Free a [`TaWalkNode`] array returned by [`ta_node_walk_preorder`].
///
/// Safe no-op if `ptr` is `NULL` or `len == 0`.
///
/// # Safety
/// `ptr` and `len` must be empty/null or a pair previously returned by [`ta_node_walk_preorder`]
/// that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_walk_nodes_free(ptr: *mut TaWalkNode, len: usize) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `ptr`/`len` came from `boxed_slice_into_raw`.
        unsafe { free_boxed_slice(ptr, len) };
    });
}
