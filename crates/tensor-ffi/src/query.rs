//! Query compilation, inspection, disabling, and batch execution FFI entrypoints.

use crate::tree::{make_ta_node, node_key};
use crate::types::{
    TA_ERR_INVALID_ARG, TA_ERR_INVALID_RANGE, TA_ERR_NULL_ARG, TA_ERR_OUT_OF_RANGE, TA_ERR_QUERY,
    TA_OK, TaLanguage, TaOwnedStr, TaQuery, TaQueryCapture, TaQueryMatch, TaQueryOptions,
    TaQueryResult, TaStatus, TaStrView, TaTree, usize_to_u32,
};
use crate::{
    boxed_slice_into_raw, catch_ffi, catch_ffi_status, clear_err, free_boxed_slice, input_bytes,
    input_str, write_err, write_out_ptr,
};
use tensor_syntax::{Node, Query, QueryCursor, StreamingIterator, Tree};

/// Node-visit budget for resolving captures directly before falling back to the cached O(N) index.
const DIRECT_RESOLVE_BUDGET: usize = 2048;

enum ResolveErr {
    BudgetExceeded,
    NotFound,
}

fn count_subtree_budgeted(node: Node<'_>, budget: &mut usize) -> Result<u32, ResolveErr> {
    let mut count = 0_u32;
    let mut stack = vec![node];
    while let Some(cur) = stack.pop() {
        if *budget == 0 {
            return Err(ResolveErr::BudgetExceeded);
        }
        *budget -= 1;
        count = count.saturating_add(1);
        for k in 0..cur.child_count() {
            if let Some(child) = cur.child(k) {
                stack.push(child);
            }
        }
    }
    Ok(count)
}

/// Resolve `target`'s preorder `descendant_idx` and edge `field_name` without building a
/// whole-tree index, aborting with [`ResolveErr::BudgetExceeded`] if more than `*budget` nodes
/// would be visited.
fn resolve_node_budgeted<'a>(
    tree: &'a Tree,
    target: Node<'a>,
    budget: &mut usize,
) -> Result<(u32, Option<&'a str>), ResolveErr> {
    let root = tree.root_node();
    if target == root {
        return Ok((0, None));
    }
    let mut chain = Vec::new();
    let mut cur = target;
    while cur != root {
        chain.push(cur);
        cur = cur.parent().ok_or(ResolveErr::NotFound)?;
    }

    let mut desc_idx = 0_u32;
    let mut parent = root;
    let mut field_name = None;
    for step in chain.into_iter().rev() {
        desc_idx = desc_idx.saturating_add(1);
        let child_count = parent.child_count();
        let mut found = false;
        for k in 0..child_count {
            if *budget == 0 {
                return Err(ResolveErr::BudgetExceeded);
            }
            *budget -= 1;
            let Some(child) = parent.child(k) else {
                continue;
            };
            if child == step {
                field_name = parent.field_name_for_child(k);
                found = true;
                break;
            }
            let width = count_subtree_budgeted(child, budget)?;
            desc_idx = desc_idx.saturating_add(width);
        }
        if !found {
            return Err(ResolveErr::NotFound);
        }
        parent = step;
    }
    Ok((desc_idx, field_name))
}

/// Compile a query against `lang`.
///
/// # Safety
/// - `lang` must be a valid pointer to a live `TaLanguage`.
/// - `src` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaQuery`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_new(
    lang: *const TaLanguage,
    src: *const u8,
    len: usize,
    out: *mut *mut TaQuery,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `lang` is null or valid.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "language pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
        let src_str = unsafe { input_str(src, len, err_out)? };
        match Query::new(&lang.0, src_str) {
            Ok(query) => {
                let boxed = Box::into_raw(Box::new(TaQuery(query)));
                // SAFETY: `out` was verified non-null above.
                unsafe { *out = boxed };
                Ok(TA_OK)
            }
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_QUERY)
            }
        }
    })
}

/// Free a [`TaQuery`]. No-op if `query` is `NULL`.
///
/// # Safety
/// `query` must be `NULL` or a pointer returned by [`ta_query_new`] that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_free(query: *mut TaQuery) {
    if query.is_null() {
        return;
    }
    catch_ffi((), || {
        // SAFETY: `query` is non-null and owned by the caller per contract.
        let _ = unsafe { Box::from_raw(query) };
    });
}

/// Return the number of patterns in `query`, or `0` if `query` is `NULL`.
///
/// # Safety
/// `query` must be `NULL` or a valid pointer to a live `TaQuery`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_pattern_count(query: *const TaQuery) -> usize {
    catch_ffi(0, || {
        // SAFETY: Caller guarantees `query` is null or valid.
        let Some(query) = (unsafe { query.as_ref() }) else {
            return 0;
        };
        query.0.pattern_count()
    })
}

/// Return the number of capture names in `query`, or `0` if `query` is `NULL`.
///
/// # Safety
/// `query` must be `NULL` or a valid pointer to a live `TaQuery`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_capture_count(query: *const TaQuery) -> usize {
    catch_ffi(0, || {
        // SAFETY: Caller guarantees `query` is null or valid.
        let Some(query) = (unsafe { query.as_ref() }) else {
            return 0;
        };
        query.0.capture_names().len()
    })
}

/// Return the capture name at `index` (borrowed for the lifetime of `query`), or empty.
///
/// # Safety
/// `query` must be `NULL` or a valid pointer to a live `TaQuery`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_capture_name(query: *const TaQuery, index: u32) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        // SAFETY: Caller guarantees `query` is null or valid.
        let Some(query) = (unsafe { query.as_ref() }) else {
            return TaStrView::empty();
        };
        query
            .0
            .capture_name(index)
            .map_or(TaStrView::empty(), TaStrView::from_str)
    })
}

/// Look up the capture index for `name`, writing it to `out_idx` and returning `true` if found.
///
/// # Safety
/// - `query` must be `NULL` or a valid pointer to a live `TaQuery`.
/// - `name` must be valid for `len` bytes when `len > 0`.
/// - `out_idx` must be `NULL` or a valid, writable pointer to a `u32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_capture_index_for_name(
    query: *const TaQuery,
    name: *const u8,
    len: usize,
    out_idx: *mut u32,
) -> bool {
    catch_ffi(false, || {
        // SAFETY: Caller guarantees `query` is null or valid.
        let Some(query) = (unsafe { query.as_ref() }) else {
            return false;
        };
        if out_idx.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees `name` is valid for `len` bytes if `len > 0`.
        let Ok(name_str) = (unsafe { input_str(name, len, std::ptr::null_mut()) }) else {
            return false;
        };
        let Some(idx) = query.0.capture_index_for_name(name_str) else {
            return false;
        };
        // SAFETY: `out_idx` was verified non-null above.
        unsafe { *out_idx = idx };
        true
    })
}

/// Disable capture `name` on `query`. No-op if `query` is `NULL` or `name` is invalid UTF-8.
///
/// # Safety
/// - `query` must be `NULL` or a valid, exclusively owned pointer to a `TaQuery`.
/// - `name` must be valid for `len` bytes when `len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_disable_capture(
    query: *mut TaQuery,
    name: *const u8,
    len: usize,
) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `query` is null or exclusively valid.
        let Some(query) = (unsafe { query.as_mut() }) else {
            return;
        };
        // SAFETY: Caller guarantees `name` is valid for `len` bytes if `len > 0`.
        if let Ok(name_str) = unsafe { input_str(name, len, std::ptr::null_mut()) } {
            query.0.disable_capture(name_str);
        }
    });
}

/// Disable pattern `pattern_idx` on `query`. No-op if `query` is `NULL`.
///
/// # Safety
/// `query` must be `NULL` or a valid, exclusively owned pointer to a `TaQuery`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_disable_pattern(query: *mut TaQuery, pattern_idx: usize) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `query` is null or exclusively valid.
        if let Some(query) = unsafe { query.as_mut() } {
            query.0.disable_pattern(pattern_idx);
        }
    });
}

/// Execute `query` against the subtree rooted at `root_desc_idx` in `tree` and return all matches.
///
/// If `src == NULL && len == 0`, uses `tree`'s stored source text; otherwise `src[0..len]` must
/// match `tree`'s stored source bytes or [`TA_ERR_INVALID_ARG`] is returned.
///
/// `#set!` query properties are not exposed by the C ABI.
/// Free the populated result with [`ta_query_result_free`].
///
/// # Safety
/// - `query` must be a valid pointer to a live `TaQuery`.
/// - `tree` must be a valid pointer to a live `TaTree`.
/// - `src` must be valid for `len` bytes when `len > 0`.
/// - `opts`, if non-null, must be a valid pointer to a `TaQueryOptions`.
/// - `out` must be a valid, writable pointer to a `TaQueryResult`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_exec(
    query: *const TaQuery,
    tree: *const TaTree,
    root_desc_idx: u32,
    src: *const u8,
    len: usize,
    opts: *const TaQueryOptions,
    out: *mut TaQueryResult,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, TaQueryResult::empty(), err_out)? };
        // SAFETY: Caller guarantees `query` is null or valid.
        let Some(query_ref) = (unsafe { query.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "query pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `tree` is null or valid.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let tree_src = tree_ref.tree.source().as_bytes();
        let src_bytes = if src.is_null() && len == 0 {
            tree_src
        } else {
            // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
            let passed = unsafe { input_bytes(src, len, err_out)? };
            if passed != tree_src {
                // SAFETY: `err_out` is null or writable.
                unsafe {
                    write_err(
                        err_out,
                        "query source bytes do not match tree source".to_owned(),
                    );
                }
                return Err(TA_ERR_INVALID_ARG);
            }
            passed
        };
        let Some(root_node) = tree_ref.resolve_node(root_desc_idx) else {
            // SAFETY: `err_out` is null or writable.
            unsafe {
                write_err(
                    err_out,
                    format!("root_desc_idx {root_desc_idx} out of range"),
                );
            }
            return Err(TA_ERR_OUT_OF_RANGE);
        };

        let mut cursor = QueryCursor::new();
        // SAFETY: Caller guarantees `opts` is null or valid.
        if let Some(opts) = unsafe { opts.as_ref() } {
            if opts.start_byte != 0 || opts.end_byte != 0 {
                let start = opts.start_byte as usize;
                let end = if opts.end_byte == 0 {
                    src_bytes.len()
                } else {
                    opts.end_byte as usize
                };
                if start > end {
                    // SAFETY: `err_out` is null or writable.
                    unsafe {
                        write_err(err_out, format!("invalid query byte range: {start}..{end}"));
                    }
                    return Err(TA_ERR_INVALID_RANGE);
                }
                cursor.set_byte_range(start..end);
            }
            if opts.match_limit != 0 {
                cursor.set_match_limit(opts.match_limit);
            }
            if opts.max_start_depth != 0 && opts.max_start_depth != u32::MAX {
                cursor.set_max_start_depth(Some(opts.max_start_depth));
            }
        }

        let mut raw_matches: Vec<(usize, Vec<(Node<'_>, u32)>)> = Vec::new();
        let did_exceed = {
            let mut matches_iter = cursor.matches(&query_ref.0, root_node, src_bytes);
            while let Some(m) = matches_iter.next() {
                let caps: Vec<(Node<'_>, u32)> =
                    m.captures.iter().map(|c| (c.node, c.index)).collect();
                raw_matches.push((m.pattern_index, caps));
            }
            cursor.did_exceed_match_limit()
        };

        let mut out_matches = Vec::with_capacity(raw_matches.len());
        let mut out_captures = Vec::new();
        if !raw_matches.is_empty() {
            let mut resolved_directly = false;
            if tree_ref.index.get().is_none() {
                let mut budget = DIRECT_RESOLVE_BUDGET;
                let mut direct_matches = Vec::with_capacity(raw_matches.len());
                let mut direct_captures = Vec::new();
                let mut ok = true;
                'outer: for (pattern_index, caps) in &raw_matches {
                    let capture_start = usize_to_u32(direct_captures.len());
                    let capture_count = usize_to_u32(caps.len());
                    for &(node, capture_index) in caps {
                        match resolve_node_budgeted(&tree_ref.tree, node, &mut budget) {
                            Ok((desc_idx, field_name)) => {
                                direct_captures.push(TaQueryCapture {
                                    node: make_ta_node(tree, node, desc_idx, field_name),
                                    capture_index,
                                    pad: 0,
                                });
                            }
                            Err(ResolveErr::BudgetExceeded) => {
                                ok = false;
                                break 'outer;
                            }
                            Err(ResolveErr::NotFound) => {
                                // SAFETY: `err_out` is null or writable.
                                unsafe {
                                    write_err(
                                        err_out,
                                        "internal error: captured node not found in tree"
                                            .to_owned(),
                                    );
                                }
                                return Err(TA_ERR_QUERY);
                            }
                        }
                    }
                    direct_matches.push(TaQueryMatch {
                        pattern_index: usize_to_u32(*pattern_index),
                        capture_start,
                        capture_count,
                        pad: 0,
                    });
                }
                if ok {
                    out_matches = direct_matches;
                    out_captures = direct_captures;
                    resolved_directly = true;
                }
            }

            if !resolved_directly {
                let index = tree_ref.preorder_index();
                for (pattern_index, caps) in raw_matches {
                    let capture_start = usize_to_u32(out_captures.len());
                    let capture_count = usize_to_u32(caps.len());
                    for (node, capture_index) in caps {
                        let Some(&desc_idx) = index.node_map.get(&node_key(node)) else {
                            // SAFETY: `err_out` is null or writable.
                            unsafe {
                                write_err(
                                    err_out,
                                    "internal error: captured node not found in tree index"
                                        .to_owned(),
                                );
                            }
                            return Err(TA_ERR_QUERY);
                        };
                        let Some(entry) = index.get(desc_idx) else {
                            // SAFETY: `err_out` is null or writable.
                            unsafe {
                                write_err(
                                    err_out,
                                    "internal error: captured node index out of bounds".to_owned(),
                                );
                            }
                            return Err(TA_ERR_QUERY);
                        };
                        out_captures.push(TaQueryCapture {
                            node: entry.stamped(tree),
                            capture_index,
                            pad: 0,
                        });
                    }
                    out_matches.push(TaQueryMatch {
                        pattern_index: usize_to_u32(pattern_index),
                        capture_start,
                        capture_count,
                        pad: 0,
                    });
                }
            }
        }

        let (matches_ptr, match_count) = boxed_slice_into_raw(out_matches.into_boxed_slice());
        let (captures_ptr, capture_count) = boxed_slice_into_raw(out_captures.into_boxed_slice());
        // SAFETY: `out` was verified non-null above.
        unsafe {
            *out = TaQueryResult {
                matches: matches_ptr,
                match_count,
                captures: captures_ptr,
                capture_count,
                did_exceed_match_limit: did_exceed,
            };
        }
        Ok(TA_OK)
    })
}

/// Free a [`TaQueryResult`] returned by [`ta_query_exec`]. Safe no-op on empty results.
///
/// # Safety
/// `res` must be empty or a result previously produced by [`ta_query_exec`] that has not been
/// freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_query_result_free(res: TaQueryResult) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `res.matches`/`res.match_count` came from `boxed_slice_into_raw`.
        unsafe { free_boxed_slice(res.matches, res.match_count) };
        // SAFETY: Caller guarantees `res.captures`/`res.capture_count` came from `boxed_slice_into_raw`.
        unsafe { free_boxed_slice(res.captures, res.capture_count) };
    });
}
