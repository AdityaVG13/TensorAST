//! Tree lifecycle, incremental edits, ranges, and bounds-checked node navigation FFI entrypoints.

use crate::types::{
    TA_ERR_NULL_ARG, TA_ERR_OUT_OF_RANGE, TA_ERR_PARSE_REFUSED, TA_NODE_FLAG_ERROR,
    TA_NODE_FLAG_EXTRA, TA_NODE_FLAG_HAS_CHANGES, TA_NODE_FLAG_HAS_ERROR, TA_NODE_FLAG_MISSING,
    TA_NODE_FLAG_NAMED, TA_OK, TA_WALK_NONE, TaInputEdit, TaLanguage, TaNode, TaOwnedStr, TaPoint,
    TaRange, TaStatus, TaStrView, TaTree, TaWalkNode, usize_to_u32, usize_to_u64,
};
use crate::{
    boxed_slice_into_raw, catch_ffi, catch_ffi_status, clear_err, free_boxed_slice, input_str,
    write_err, write_out_ptr,
};
use tensor_syntax::{InputEdit, Language, Node, Tree, TreeCursor};

/// Build a [`TaNode`] snapshot from a [`Node`], preorder `desc_idx`, and optional field name.
#[must_use]
pub(crate) fn make_ta_node(
    tree_ptr: *const TaTree,
    node: Node<'_>,
    desc_idx: u32,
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

    let kind = node.kind();
    let kind_view = TaStrView::from_str(kind);
    let field_view = field_name.map_or(TaStrView::empty(), TaStrView::from_str);

    TaNode {
        tree: tree_ptr,
        descendant_idx: desc_idx,
        child_count: node.child_count(),
        named_child_count: usize_to_u32(node.named_child_count()),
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

/// Build a [`TaNode`] snapshot from the current position of a root-anchored [`TreeCursor`].
#[must_use]
pub(crate) fn node_from_cursor(tree_ptr: *const TaTree, cursor: &TreeCursor<'_>) -> TaNode {
    make_ta_node(
        tree_ptr,
        cursor.node(),
        usize_to_u32(cursor.descendant_index()),
        cursor.field_name(),
    )
}

/// Bounds-check `desc_idx` against `tree`'s descendant count and position a cursor on it.
///
/// Returns `None` if `desc_idx` is out of range.
pub(crate) fn resolve_cursor(tree: &Tree, desc_idx: u32) -> Option<TreeCursor<'_>> {
    if desc_idx == 0 {
        return Some(tree.walk());
    }
    let total = tree.root_node().descendant_count();
    let target = desc_idx as usize;
    if target >= total {
        return None;
    }
    let mut cursor = tree.walk();
    cursor.goto_descendant(target);
    if cursor.descendant_index() != target {
        return None;
    }
    Some(cursor)
}

/// Advance `cursor` (currently at an ancestor of `target`) down to `target`.
fn descend_cursor_to<'a>(cursor: &mut TreeCursor<'a>, target: Node<'a>) -> bool {
    let start = cursor.node();
    if start == target {
        return true;
    }
    let mut path = Vec::new();
    let mut cur = target;
    while cur != start {
        path.push(cur);
        let Some(parent) = cur.parent() else {
            return false;
        };
        cur = parent;
    }
    for step in path.into_iter().rev() {
        if !cursor.goto_first_child() {
            return false;
        }
        while cursor.node() != step {
            if !cursor.goto_next_sibling() {
                return false;
            }
        }
    }
    cursor.node() == target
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
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_clone(tree: *const TaTree) -> *mut TaTree {
    catch_ffi(std::ptr::null_mut(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            return std::ptr::null_mut();
        };
        Box::into_raw(Box::new(TaTree(tree.0.clone())))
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
        make_ta_node(tree, tree_ref.0.root_node(), 0, None)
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
        tree.0.has_error()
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
        TaStrView::from_str(tree.0.source())
    })
}

/// Return a newly allocated [`TaLanguage`] handle cloned from `tree` (free with `ta_language_free`).
///
/// # Safety
/// `tree` must be `NULL` or a valid pointer to a live `TaTree`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_language(tree: *const TaTree) -> *mut TaLanguage {
    catch_ffi(std::ptr::null_mut(), || {
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            return std::ptr::null_mut();
        };
        let lang = Language::from(tree.0.language());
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
        tree.0.edit(&converted);
    });
}

/// Incrementally reparse `src` against an edited `tree`.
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
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
        let src_str = unsafe { input_str(src, len, err_out)? };
        match tree.0.try_reparse(src_str) {
            Ok(new_tree) => {
                let boxed = Box::into_raw(Box::new(TaTree(new_tree)));
                // SAFETY: `out` was verified non-null above.
                unsafe { *out = boxed };
                Ok(TA_OK)
            }
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_PARSE_REFUSED)
            }
        }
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
        unsafe { write_out_ptr(out_ptr, std::ptr::null_mut(), err_out)? };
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
            .0
            .changed_ranges(&new_tree.0)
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
        unsafe { write_out_ptr(out_ptr, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `out_len` is null or writable.
        unsafe { write_out_ptr(out_len, 0, err_out)? };
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let ranges: Box<[TaRange]> = tree
            .0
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        if child_idx >= cursor.node().child_count() || !cursor.goto_first_child() {
            return TaNode::null();
        }
        for _ in 0..child_idx {
            if !cursor.goto_next_sibling() {
                return TaNode::null();
            }
        }
        node_from_cursor(tree, &cursor)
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        if (child_idx as usize) >= cursor.node().named_child_count() || !cursor.goto_first_child() {
            return TaNode::null();
        }
        let mut seen = 0_u32;
        loop {
            if cursor.node().is_named() {
                if seen == child_idx {
                    return node_from_cursor(tree, &cursor);
                }
                seen += 1;
            }
            if !cursor.goto_next_sibling() {
                return TaNode::null();
            }
        }
    })
}

/// Return the first child of node `desc_idx` on the edge named `field`, or a null `TaNode`.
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
        let Ok(field_str) = (unsafe { input_str(field, field_len, std::ptr::null_mut()) }) else {
            return TaNode::null();
        };
        if field_str.is_empty() {
            return TaNode::null();
        }
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        if !cursor.goto_first_child() {
            return TaNode::null();
        }
        loop {
            if cursor.field_name() == Some(field_str) {
                return node_from_cursor(tree, &cursor);
            }
            if !cursor.goto_next_sibling() {
                return TaNode::null();
            }
        }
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
        let Some(cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaStrView::empty();
        };
        cursor
            .node()
            .field_name_for_child(child_idx)
            .map_or(TaStrView::empty(), TaStrView::from_str)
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        if !cursor.goto_parent() {
            return TaNode::null();
        }
        node_from_cursor(tree, &cursor)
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        if !cursor.goto_next_sibling() {
            return TaNode::null();
        }
        node_from_cursor(tree, &cursor)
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        if !cursor.goto_previous_sibling() {
            return TaNode::null();
        }
        // `TreeCursor::goto_previous_sibling` resets its visible `descendant_index()` to 0
        // (reference tree-sitter parity); compute exact preorder index from subtree width.
        let prev = cursor.node();
        let prev_idx = desc_idx.saturating_sub(usize_to_u32(prev.descendant_count()));
        make_ta_node(tree, prev, prev_idx, cursor.field_name())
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        while cursor.goto_next_sibling() {
            if cursor.node().is_named() {
                return node_from_cursor(tree, &cursor);
            }
        }
        TaNode::null()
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        let mut cur_idx = desc_idx;
        while cursor.goto_previous_sibling() {
            let node = cursor.node();
            cur_idx = cur_idx.saturating_sub(usize_to_u32(node.descendant_count()));
            if node.is_named() {
                return make_ta_node(tree, node, cur_idx, cursor.field_name());
            }
        }
        TaNode::null()
    })
}

/// Return the smallest descendant of `desc_idx` covering `[start, end)`, or a null `TaNode`.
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        let Some(target) = cursor
            .node()
            .descendant_for_byte_range(start as usize, end as usize)
        else {
            return TaNode::null();
        };
        if !descend_cursor_to(&mut cursor, target) {
            return TaNode::null();
        }
        node_from_cursor(tree, &cursor)
    })
}

/// Return the smallest named descendant of `desc_idx` covering `[start, end)`, or a null `TaNode`.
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
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaNode::null();
        };
        let Some(target) = cursor
            .node()
            .named_descendant_for_byte_range(start as usize, end as usize)
        else {
            return TaNode::null();
        };
        if !descend_cursor_to(&mut cursor, target) {
            return TaNode::null();
        }
        node_from_cursor(tree, &cursor)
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
        let Some(cursor) = resolve_cursor(&tree_ref.0, desc_idx) else {
            return TaOwnedStr::empty();
        };
        TaOwnedStr::from_string(cursor.node().to_sexp())
    })
}

/// Walk the subtree rooted at `root_desc_idx` in a single preorder pass, returning a flat array
/// of [`TaWalkNode`] entries linked by parent, first-child, and next-sibling indices.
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
        unsafe { write_out_ptr(out_ptr, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `out_len` is null or writable.
        unsafe { write_out_ptr(out_len, 0, err_out)? };
        // SAFETY: Caller guarantees `tree` is null or a valid live `TaTree`.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let Some(mut cursor) = resolve_cursor(&tree_ref.0, root_desc_idx) else {
            // SAFETY: `err_out` is null or writable.
            unsafe {
                write_err(
                    err_out,
                    format!("root_desc_idx {root_desc_idx} out of range"),
                );
            }
            return Err(TA_ERR_OUT_OF_RANGE);
        };

        let mut nodes: Vec<TaWalkNode> = Vec::new();
        nodes.push(TaWalkNode {
            node: node_from_cursor(tree, &cursor),
            parent_idx: TA_WALK_NONE,
            first_child_idx: TA_WALK_NONE,
            next_sibling_idx: TA_WALK_NONE,
            pad: 0,
        });

        if cursor.goto_first_child() {
            let mut stack: Vec<(u32, Option<u32>)> = vec![(0, None)];
            'walk: loop {
                let my_idx = usize_to_u32(nodes.len());
                let parent_idx = if let Some((parent, last_child)) = stack.last_mut() {
                    let parent_val = *parent;
                    if let Some(prev) = *last_child {
                        if let Some(prev_node) = nodes.get_mut(prev as usize) {
                            prev_node.next_sibling_idx = my_idx;
                        }
                    } else if let Some(parent_node) = nodes.get_mut(parent_val as usize) {
                        parent_node.first_child_idx = my_idx;
                    }
                    *last_child = Some(my_idx);
                    parent_val
                } else {
                    TA_WALK_NONE
                };

                nodes.push(TaWalkNode {
                    node: node_from_cursor(tree, &cursor),
                    parent_idx,
                    first_child_idx: TA_WALK_NONE,
                    next_sibling_idx: TA_WALK_NONE,
                    pad: 0,
                });

                if cursor.goto_first_child() {
                    stack.push((my_idx, None));
                    continue;
                }
                loop {
                    if cursor.goto_next_sibling() {
                        break;
                    }
                    stack.pop();
                    if stack.is_empty() || !cursor.goto_parent() {
                        break 'walk;
                    }
                }
            }
        }

        let (ptr, len) = boxed_slice_into_raw(nodes.into_boxed_slice());
        // SAFETY: `out_ptr` and `out_len` were verified non-null above.
        unsafe {
            *out_ptr = ptr;
            *out_len = len;
        }
        Ok(TA_OK)
    })
}

/// Free a [`TaWalkNode`] array returned by [`ta_node_walk_preorder`]. Safe no-op if `ptr` is
/// `NULL` or `len == 0`.
///
/// # Safety
/// `ptr` and `len` must be empty/null or a pair previously returned by [`ta_node_walk_preorder`]
/// that has not already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_walk_nodes_free(ptr: *mut TaWalkNode, len: usize) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `ptr`/`len` came from `boxed_slice_into_raw`.
        unsafe { free_boxed_slice(ptr, len) };
    });
}
