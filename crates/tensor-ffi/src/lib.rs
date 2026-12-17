#![doc = include_str!("../CONTRACT.md")]

mod language;
mod parser;
mod query;
mod tags;
mod tree;
mod types;

pub use language::{
    ta_language_abi_version_of, ta_language_count, ta_language_free, ta_language_from_bytes,
    ta_language_from_path, ta_language_from_source, ta_language_is_parseable,
    ta_language_load_installed, ta_language_name, ta_language_name_at, ta_language_named,
    ta_language_query_pack, ta_language_selection_name,
};
pub use parser::{
    ta_parser_free, ta_parser_new, ta_parser_parse, ta_parser_reset, ta_parser_set_included_ranges,
    ta_parser_set_language, ta_parser_set_timeout_micros,
};
pub use query::{
    ta_query_capture_count, ta_query_capture_index_for_name, ta_query_capture_name,
    ta_query_disable_capture, ta_query_disable_pattern, ta_query_exec, ta_query_free, ta_query_new,
    ta_query_pattern_count, ta_query_result_free,
};
pub use tags::{
    ta_tags_config_free, ta_tags_config_new, ta_tags_generate, ta_tags_result_free, ta_tree_tags,
};
pub use tree::{
    ta_node_child, ta_node_child_by_field_name, ta_node_descendant_for_byte_range,
    ta_node_field_name_for_child, ta_node_named_child, ta_node_named_descendant_for_byte_range,
    ta_node_next_named_sibling, ta_node_next_sibling, ta_node_parent, ta_node_prev_named_sibling,
    ta_node_prev_sibling, ta_node_to_sexp, ta_node_walk_preorder, ta_tree_changed_ranges,
    ta_tree_clone, ta_tree_edit, ta_tree_free, ta_tree_has_error, ta_tree_included_ranges,
    ta_tree_language, ta_tree_reparse, ta_tree_root_node, ta_tree_source, ta_walk_nodes_free,
};
pub use types::{
    TA_ERR_INVALID_ARG, TA_ERR_INVALID_RANGE, TA_ERR_INVALID_UTF8, TA_ERR_LANGUAGE_LOAD,
    TA_ERR_NULL_ARG, TA_ERR_OUT_OF_RANGE, TA_ERR_PANIC, TA_ERR_PARSE_REFUSED, TA_ERR_QUERY,
    TA_ERR_TAGS, TA_ERR_UNKNOWN_LANGUAGE, TA_NODE_FLAG_ERROR, TA_NODE_FLAG_EXTRA,
    TA_NODE_FLAG_HAS_CHANGES, TA_NODE_FLAG_HAS_ERROR, TA_NODE_FLAG_MISSING, TA_NODE_FLAG_NAMED,
    TA_OK, TA_WALK_NONE, TaInputEdit, TaLanguage, TaNode, TaOwnedStr, TaParser, TaPoint, TaQuery,
    TaQueryCapture, TaQueryMatch, TaQueryOptions, TaQueryResult, TaRange, TaStatus, TaStrView,
    TaTag, TaTagsConfig, TaTagsResult, TaTree, TaWalkNode,
};

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use types::usize_to_u32;

/// C FFI ABI version constant returned by [`ta_abi_version`].
pub const TA_ABI_VERSION: u32 = 1;

/// Return the `tensor-ffi` C ABI version (`1`).
#[unsafe(no_mangle)]
pub extern "C" fn ta_abi_version() -> u32 {
    TA_ABI_VERSION
}

/// Return the grammar language ABI version supported by `tensor-syntax` (`15`).
#[unsafe(no_mangle)]
pub extern "C" fn ta_language_abi_version() -> u32 {
    usize_to_u32(tensor_syntax::LANGUAGE_VERSION)
}

/// Internal test hook that unconditionally panics inside [`catch_ffi_status`] to verify
/// [`TA_ERR_PANIC`] unwinding across the C FFI boundary (e.g. under `release-ffi`).
///
/// # Safety
/// `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[doc(hidden)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_test_trigger_panic(err_out: *mut TaOwnedStr) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        panic!("intentional FFI panic test");
    })
}

/// Free a heap-owned [`TaOwnedStr`]. Safe no-op if `s.ptr` is `NULL` or `s.len == 0`.
///
/// # Safety
/// `s` must be empty or a value previously allocated by `tensor-ffi` that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_string_free(s: TaOwnedStr) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `s.ptr`/`s.len` came from `TaOwnedStr` allocation.
        unsafe { free_boxed_slice(s.ptr, s.len) };
    });
}

/// Free a heap-owned [`TaRange`] array returned by `ta_tree_changed_ranges` or
/// `ta_tree_included_ranges`. Safe no-op if `ptr` is `NULL` or `len == 0`.
///
/// # Safety
/// `ptr` and `len` must be empty/null or a pair previously returned by `tensor-ffi` that has not
/// been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_ranges_free(ptr: *mut TaRange, len: usize) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `ptr`/`len` came from `boxed_slice_into_raw`.
        unsafe { free_boxed_slice(ptr, len) };
    });
}

/// Catch any Rust panic across an `extern "C"` boundary, returning `fallback` on panic.
pub(crate) fn catch_ffi<T, F: FnOnce() -> T>(fallback: T, f: F) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Catch any Rust panic across a `TaStatus`-returning `extern "C"` boundary.
pub(crate) fn catch_ffi_status<F: FnOnce() -> Result<TaStatus, TaStatus>>(
    err_out: *mut TaOwnedStr,
    f: F,
) -> TaStatus {
    if let Ok(Ok(status) | Err(status)) = catch_unwind(AssertUnwindSafe(f)) {
        status
    } else {
        // SAFETY: Caller contract for all status-returning fns ensures `err_out` is null or writable.
        unsafe { write_err(err_out, "internal panic across FFI boundary".to_owned()) };
        TA_ERR_PANIC
    }
}

/// Reset `err_out` to empty if non-null.
///
/// # Safety
/// `err_out` must be `NULL` or a valid, writable pointer to a `TaOwnedStr`.
pub(crate) unsafe fn clear_err(err_out: *mut TaOwnedStr) {
    if !err_out.is_null() {
        // SAFETY: `err_out` is non-null and caller guarantees it is writable.
        unsafe { *err_out = TaOwnedStr::empty() };
    }
}

/// Write an owned error message to `err_out` if non-null.
///
/// # Safety
/// `err_out` must be `NULL` or a valid, writable pointer to a `TaOwnedStr`.
pub(crate) unsafe fn write_err(err_out: *mut TaOwnedStr, msg: String) {
    if !err_out.is_null() {
        // SAFETY: `err_out` is non-null and caller guarantees it is writable.
        unsafe { *err_out = TaOwnedStr::from_string(msg) };
    }
}

/// Validate `out` is non-null and initialize it to `default_val`.
///
/// # Safety
/// `out` and `err_out` must each be `NULL` or valid writable pointers.
pub(crate) unsafe fn write_out_ptr<T>(
    out: *mut T,
    default_val: T,
    err_out: *mut TaOwnedStr,
) -> Result<(), TaStatus> {
    if out.is_null() {
        // SAFETY: `err_out` is null or writable per caller contract.
        unsafe { write_err(err_out, "output pointer is null".to_owned()) };
        return Err(TA_ERR_NULL_ARG);
    }
    // SAFETY: `out` is non-null and writable per caller contract.
    unsafe { *out = default_val };
    Ok(())
}

/// Convert a C `(ptr, len)` byte buffer into a Rust slice.
///
/// `len == 0` accepts `ptr == NULL` (returning `&[]`); `len > 0 && ptr == NULL` fails with
/// [`TA_ERR_NULL_ARG`].
///
/// # Safety
/// When `len > 0`, `ptr` must be valid for reads of `len` bytes for `'a`.
pub(crate) unsafe fn input_bytes<'a>(
    ptr: *const u8,
    len: usize,
    err_out: *mut TaOwnedStr,
) -> Result<&'a [u8], TaStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        // SAFETY: `err_out` is null or writable per caller contract.
        unsafe { write_err(err_out, "input buffer pointer is null with non-zero len".to_owned()) };
        return Err(TA_ERR_NULL_ARG);
    }
    // SAFETY: `ptr` is non-null and caller guarantees `len` readable bytes.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Convert a C `(ptr, len)` UTF-8 buffer into a Rust `&str`.
///
/// # Safety
/// When `len > 0`, `ptr` must be valid for reads of `len` bytes for `'a`.
pub(crate) unsafe fn input_str<'a>(
    ptr: *const u8,
    len: usize,
    err_out: *mut TaOwnedStr,
) -> Result<&'a str, TaStatus> {
    // SAFETY: Forwarded from caller.
    let bytes = unsafe { input_bytes(ptr, len, err_out)? };
    std::str::from_utf8(bytes).map_err(|err| {
        // SAFETY: `err_out` is null or writable per caller contract.
        unsafe { write_err(err_out, format!("invalid UTF-8: {err}")) };
        TA_ERR_INVALID_UTF8
    })
}

/// Leak a `Box<[T]>` as `(ptr, len)`, returning `(NULL, 0)` when empty.
pub(crate) fn boxed_slice_into_raw<T>(slice: Box<[T]>) -> (*mut T, usize) {
    let len = slice.len();
    if len == 0 {
        return (ptr::null_mut(), 0);
    }
    let raw = Box::into_raw(slice).cast::<T>();
    (raw, len)
}

/// Reclaim a `(ptr, len)` pair produced by [`boxed_slice_into_raw`].
///
/// # Safety
/// Either `ptr` is `NULL` / `len == 0`, or `(ptr, len)` was created by `boxed_slice_into_raw`
/// and has not already been freed.
pub(crate) unsafe fn free_boxed_slice<T>(ptr: *mut T, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    // SAFETY: Caller guarantees `(ptr, len)` came from `Box<[T]>::into_raw`.
    let _ = unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(ptr, len)) };
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]
mod tests {
    use super::*;
    use std::ptr;

    unsafe fn view_to_str<'a>(v: TaStrView) -> &'a str {
        if v.ptr.is_null() || v.len == 0 {
            return "";
        }
        // SAFETY: Test helper called on valid borrowed views.
        let bytes = unsafe { std::slice::from_raw_parts(v.ptr, v.len) };
        std::str::from_utf8(bytes).unwrap()
    }

    unsafe fn owned_to_string(s: TaOwnedStr) -> String {
        if s.ptr.is_null() || s.len == 0 {
            return String::new();
        }
        // SAFETY: Test helper called on valid owned strings.
        let bytes = unsafe { std::slice::from_raw_parts(s.ptr, s.len) };
        let out = std::str::from_utf8(bytes).unwrap().to_owned();
        // SAFETY: `s` is owned by this test helper.
        unsafe { ta_string_free(s) };
        out
    }

    #[test]
    fn abi_and_catalog() {
        assert_eq!(ta_abi_version(), 1);
        assert_eq!(ta_language_abi_version(), 15);
        let count = ta_language_count();
        assert!(count >= 30, "expected full catalog, got {count}");

        // Out-of-range catalog lookup returns empty view.
        let oob = ta_language_name_at(count + 10);
        assert!(oob.ptr.is_null());
        assert_eq!(oob.len, 0);

        let mut names = Vec::new();
        for i in 0..count {
            let v = ta_language_name_at(i);
            // SAFETY: Catalog views are static UTF-8 strings.
            names.push(unsafe { view_to_str(v) }.to_owned());
        }
        assert!(names.iter().any(|n| n == "go"));
        assert!(names.iter().any(|n| n == "rust"));
    }

    #[test]
    fn language_lookup_and_errors() {
        let mut lang: *mut TaLanguage = ptr::null_mut();
        let mut err = TaOwnedStr::empty();

        // Unknown language returns TA_ERR_UNKNOWN_LANGUAGE with error message.
        let bad = b"not_a_real_lang";
        // SAFETY: Valid pointers for test call.
        let st = unsafe { ta_language_named(bad.as_ptr(), bad.len(), &raw mut lang, &raw mut err) };
        assert_eq!(st, TA_ERR_UNKNOWN_LANGUAGE);
        assert!(lang.is_null());
        // SAFETY: `err` was populated by `ta_language_named`.
        let msg = unsafe { owned_to_string(err) };
        assert!(msg.contains("not_a_real_lang"));

        // Invalid UTF-8 returns TA_ERR_INVALID_UTF8.
        let invalid = [0xff_u8, 0xfe_u8];
        // SAFETY: Valid pointers for test call.
        let st = unsafe {
            ta_language_named(invalid.as_ptr(), invalid.len(), &raw mut lang, &raw mut err)
        };
        assert_eq!(st, TA_ERR_INVALID_UTF8);
        // SAFETY: `err` was populated by `ta_language_named`.
        unsafe { ta_string_free(err) };

        // NULL buffer with len > 0 returns TA_ERR_NULL_ARG.
        // SAFETY: Testing null-arg handling.
        let st = unsafe { ta_language_named(ptr::null(), 4, &raw mut lang, &raw mut err) };
        assert_eq!(st, TA_ERR_NULL_ARG);
        // SAFETY: `err` was populated by `ta_language_named`.
        unsafe { ta_string_free(err) };

        // Valid Go language via path and name.
        let path = b"cmd/main.go";
        // SAFETY: Valid pointers for test call.
        let st =
            unsafe { ta_language_from_path(path.as_ptr(), path.len(), &raw mut lang, &raw mut err) };
        assert_eq!(st, TA_OK);
        assert!(!lang.is_null());
        assert!(err.ptr.is_null());
        // SAFETY: `lang` is live.
        unsafe {
            assert_eq!(view_to_str(ta_language_selection_name(lang)), "go");
            assert_eq!(ta_language_abi_version_of(lang), 15);
            assert!(ta_language_is_parseable(lang));
            let pack = b"tags";
            let tags_pack = ta_language_query_pack(lang, pack.as_ptr(), pack.len());
            assert!(!tags_pack.ptr.is_null() && tags_pack.len > 0);
            ta_language_free(lang);
        }
    }

    #[test]
    fn parse_navigate_edit_reparse_query_and_tags_go() {
        let mut lang: *mut TaLanguage = ptr::null_mut();
        let mut err = TaOwnedStr::empty();
        let go_name = b"go";
        // SAFETY: Valid pointers for test call.
        let st =
            unsafe { ta_language_named(go_name.as_ptr(), go_name.len(), &raw mut lang, &raw mut err) };
        assert_eq!(st, TA_OK);

        let parser = ta_parser_new();
        assert!(!parser.is_null());

        // Parsing before set_language returns TA_ERR_PARSE_REFUSED.
        let mut tree: *mut TaTree = ptr::null_mut();
        let src = b"package main\n\nfunc Hello(x int) int {\n\treturn x + 1\n}\n";
        // SAFETY: Valid pointers for test call.
        let st = unsafe {
            ta_parser_parse(
                parser,
                src.as_ptr(),
                src.len(),
                ptr::null(),
                &raw mut tree,
                &raw mut err,
            )
        };
        assert_eq!(st, TA_ERR_PARSE_REFUSED);
        // SAFETY: Free error string.
        unsafe { ta_string_free(err) };

        // Bind language and parse.
        // SAFETY: Valid pointers for test call.
        let st = unsafe { ta_parser_set_language(parser, lang, &raw mut err) };
        assert_eq!(st, TA_OK);
        // SAFETY: Valid pointers for test call.
        let st = unsafe {
            ta_parser_parse(
                parser,
                src.as_ptr(),
                src.len(),
                ptr::null(),
                &raw mut tree,
                &raw mut err,
            )
        };
        assert_eq!(st, TA_OK);
        assert!(!tree.is_null());

        // Inspect root and navigate children.
        // SAFETY: `tree` is live.
        unsafe {
            assert!(!ta_tree_has_error(tree));
            assert_eq!(view_to_str(ta_tree_source(tree)).as_bytes(), src);

            let root = ta_tree_root_node(tree);
            assert!(!root.tree.is_null());
            assert_eq!(root.descendant_idx, 0);
            assert_eq!(
                view_to_str(TaStrView {
                    ptr: root.kind_ptr,
                    len: root.kind_len
                }),
                "source_file"
            );
            assert_ne!(root.flags & TA_NODE_FLAG_NAMED, 0);
            assert!(root.named_child_count >= 2);

            let fn_decl = ta_node_named_child(tree, root.descendant_idx, 1);
            assert!(!fn_decl.tree.is_null());
            assert_eq!(
                view_to_str(TaStrView {
                    ptr: fn_decl.kind_ptr,
                    len: fn_decl.kind_len
                }),
                "function_declaration"
            );

            let field = b"name";
            let fn_name = ta_node_child_by_field_name(
                tree,
                fn_decl.descendant_idx,
                field.as_ptr(),
                field.len(),
            );
            assert!(!fn_name.tree.is_null());
            assert_eq!(
                view_to_str(TaStrView {
                    ptr: fn_name.field_ptr,
                    len: fn_name.field_len
                }),
                "name"
            );
            assert_eq!(&src[fn_name.start_byte as usize..fn_name.end_byte as usize], b"Hello");

            // Parent round-trip.
            let parent = ta_node_parent(tree, fn_name.descendant_idx);
            assert_eq!(parent.descendant_idx, fn_decl.descendant_idx);

            // Out-of-bounds descendant index safely returns null TaNode.
            let oob = ta_node_child(tree, 999_999, 0);
            assert!(oob.tree.is_null());
            let oob_sexp = ta_node_to_sexp(tree, 999_999);
            assert!(oob_sexp.ptr.is_null());

            // Valid s-expression.
            let sexp = owned_to_string(ta_node_to_sexp(tree, root.descendant_idx));
            assert!(sexp.contains("function_declaration"));

            // Descendant for byte range locates "Hello".
            let found = ta_node_named_descendant_for_byte_range(
                tree,
                root.descendant_idx,
                fn_name.start_byte,
                fn_name.end_byte,
            );
            assert_eq!(found.descendant_idx, fn_name.descendant_idx);

            // Query execution.
            let q_src = b"(function_declaration name: (identifier) @fn.name)";
            let mut query: *mut TaQuery = ptr::null_mut();
            assert_eq!(
                ta_query_new(lang, q_src.as_ptr(), q_src.len(), &raw mut query, &raw mut err),
                TA_OK
            );
            assert_eq!(ta_query_pattern_count(query), 1);
            assert_eq!(ta_query_capture_count(query), 1);
            assert_eq!(view_to_str(ta_query_capture_name(query, 0)), "fn.name");
            let mut cap_idx = 99_u32;
            let cap_name = b"fn.name";
            assert!(ta_query_capture_index_for_name(
                query,
                cap_name.as_ptr(),
                cap_name.len(),
                &raw mut cap_idx
            ));
            assert_eq!(cap_idx, 0);

            let mut q_res = TaQueryResult::empty();
            assert_eq!(
                ta_query_exec(
                    query,
                    tree,
                    0,
                    src.as_ptr(),
                    src.len(),
                    ptr::null(),
                    &raw mut q_res,
                    &raw mut err,
                ),
                TA_OK
            );
            assert_eq!(q_res.match_count, 1);
            assert_eq!(q_res.capture_count, 1);
            let cap = *q_res.captures;
            assert_eq!(cap.capture_index, 0);
            assert_eq!(cap.node.descendant_idx, fn_name.descendant_idx);
            ta_query_result_free(q_res);

            // Out-of-range root_desc_idx in ta_query_exec returns TA_ERR_OUT_OF_RANGE.
            assert_eq!(
                ta_query_exec(
                    query,
                    tree,
                    999_999,
                    src.as_ptr(),
                    src.len(),
                    ptr::null(),
                    &raw mut q_res,
                    &raw mut err,
                ),
                TA_ERR_OUT_OF_RANGE
            );
            ta_string_free(err);
            ta_query_free(query);

            // Shipped tags extraction.
            let mut tags_res = TaTagsResult::empty();
            assert_eq!(ta_tree_tags(tree, &raw mut tags_res, &raw mut err), TA_OK);
            assert!(!tags_res.has_error);
            assert!(tags_res.count >= 1);
            let tags_slice = std::slice::from_raw_parts(tags_res.tags, tags_res.count);
            assert!(tags_slice.iter().any(|t| {
                t.is_definition
                    && &src[t.name_start_byte as usize..t.name_end_byte as usize] == b"Hello"
            }));
            ta_tags_result_free(tags_res);

            // Incremental edit + reparse + changed_ranges.
            let cloned = ta_tree_clone(tree);
            assert!(!cloned.is_null());
            let new_src = b"package main\n\nfunc World(x int) int {\n\treturn x + 1\n}\n";
            let edit = TaInputEdit {
                start_byte: fn_name.start_byte,
                old_end_byte: fn_name.end_byte,
                new_end_byte: fn_name.end_byte,
                start_point: fn_name.start_point,
                old_end_point: fn_name.end_point,
                new_end_point: fn_name.end_point,
            };
            ta_tree_edit(cloned, &raw const edit);
            let mut reparsed: *mut TaTree = ptr::null_mut();
            assert_eq!(
                ta_tree_reparse(
                    cloned,
                    new_src.as_ptr(),
                    new_src.len(),
                    &raw mut reparsed,
                    &raw mut err,
                ),
                TA_OK
            );
            assert!(!reparsed.is_null());

            let mut ranges_ptr: *mut TaRange = ptr::null_mut();
            let mut ranges_len = 0_usize;
            assert_eq!(
                ta_tree_changed_ranges(
                    cloned,
                    reparsed,
                    &raw mut ranges_ptr,
                    &raw mut ranges_len,
                    &raw mut err,
                ),
                TA_OK
            );
            ta_ranges_free(ranges_ptr, ranges_len);

            let mut inc_ptr: *mut TaRange = ptr::null_mut();
            let mut inc_len = 0_usize;
            assert_eq!(
                ta_tree_included_ranges(
                    reparsed,
                    &raw mut inc_ptr,
                    &raw mut inc_len,
                    &raw mut err,
                ),
                TA_OK
            );
            assert!(inc_len >= 1);
            ta_ranges_free(inc_ptr, inc_len);

            // Null-safe frees.
            ta_tree_free(reparsed);
            ta_tree_free(cloned);
            ta_tree_free(tree);
            ta_tree_free(ptr::null_mut());
            ta_parser_free(parser);
            ta_parser_free(ptr::null_mut());
            ta_language_free(lang);
            ta_language_free(ptr::null_mut());
        }
    }

    #[test]
    fn custom_tags_query_options_ranges_and_siblings() {
        let mut lang: *mut TaLanguage = ptr::null_mut();
        let mut err = TaOwnedStr::empty();
        // SAFETY: Valid pointers for test call.
        unsafe {
            // Invalid .tlang bytes return TA_ERR_LANGUAGE_LOAD.
            let junk = b"not-a-tlang";
            assert_eq!(
                ta_language_from_bytes(junk.as_ptr(), junk.len(), &raw mut lang, &raw mut err),
                TA_ERR_LANGUAGE_LOAD
            );
            ta_string_free(err);

            // Shebang detection via ta_language_from_source.
            let shebang = b"#!/usr/bin/env python3\nprint(1)\n";
            assert_eq!(
                ta_language_from_source(
                    shebang.as_ptr(),
                    shebang.len(),
                    &raw mut lang,
                    &raw mut err,
                ),
                TA_OK
            );
            assert_eq!(view_to_str(ta_language_selection_name(lang)), "python");
            assert!(!view_to_str(ta_language_name(lang)).is_empty());
            ta_language_free(lang);

            // Go setup.
            let go = b"go";
            assert_eq!(
                ta_language_named(go.as_ptr(), go.len(), &raw mut lang, &raw mut err),
                TA_OK
            );
            let parser = ta_parser_new();
            ta_parser_set_timeout_micros(parser, 5_000_000);
            ta_parser_reset(parser);
            assert_eq!(ta_parser_set_language(parser, lang, &raw mut err), TA_OK);

            // Invalid reversed range fails with TA_ERR_INVALID_RANGE.
            let bad_range = TaRange {
                start_byte: 10,
                end_byte: 5,
                start_point: TaPoint { row: 0, column: 10 },
                end_point: TaPoint { row: 0, column: 5 },
            };
            assert_eq!(
                ta_parser_set_included_ranges(parser, &raw const bad_range, 1, &raw mut err),
                TA_ERR_INVALID_RANGE
            );
            ta_string_free(err);
            assert_eq!(
                ta_parser_set_included_ranges(parser, ptr::null(), 0, &raw mut err),
                TA_OK
            );

            let src = b"package p\nfunc A() {}\nfunc B() {}\n";
            let mut tree: *mut TaTree = ptr::null_mut();
            assert_eq!(
                ta_parser_parse(
                    parser,
                    src.as_ptr(),
                    src.len(),
                    ptr::null(),
                    &raw mut tree,
                    &raw mut err,
                ),
                TA_OK
            );

            // Clone language from tree.
            let tree_lang = ta_tree_language(tree);
            assert!(!tree_lang.is_null());
            assert_eq!(view_to_str(ta_language_selection_name(tree_lang)), "go");
            ta_language_free(tree_lang);

            // Sibling navigation & field_name_for_child.
            let root = ta_tree_root_node(tree);
            let fn_a = ta_node_named_child(tree, root.descendant_idx, 1);
            let fn_b = ta_node_next_named_sibling(tree, fn_a.descendant_idx);
            assert!(!fn_b.tree.is_null());
            let back_a = ta_node_prev_named_sibling(tree, fn_b.descendant_idx);
            assert_eq!(back_a.descendant_idx, fn_a.descendant_idx);

            let first_tok = ta_node_child(tree, fn_a.descendant_idx, 0);
            let second_tok = ta_node_next_sibling(tree, first_tok.descendant_idx);
            assert!(!second_tok.tree.is_null());
            let back_first = ta_node_prev_sibling(tree, second_tok.descendant_idx);
            assert_eq!(back_first.descendant_idx, first_tok.descendant_idx);
            assert_eq!(
                view_to_str(ta_node_field_name_for_child(tree, fn_a.descendant_idx, 1)),
                "name"
            );

            // Query options (byte range + disable_capture + disable_pattern).
            let q_src = b"(function_declaration name: (identifier) @fn)\n(package_clause) @pkg";
            let mut query: *mut TaQuery = ptr::null_mut();
            assert_eq!(
                ta_query_new(lang, q_src.as_ptr(), q_src.len(), &raw mut query, &raw mut err),
                TA_OK
            );
            ta_query_disable_pattern(query, 1);
            let opts = TaQueryOptions {
                start_byte: fn_b.start_byte,
                end_byte: fn_b.end_byte,
                match_limit: 16,
                max_start_depth: u32::MAX,
            };
            let mut q_res = TaQueryResult::empty();
            assert_eq!(
                ta_query_exec(
                    query,
                    tree,
                    0,
                    src.as_ptr(),
                    src.len(),
                    &raw const opts,
                    &raw mut q_res,
                    &raw mut err,
                ),
                TA_OK
            );
            assert_eq!(q_res.match_count, 1);
            ta_query_result_free(q_res);

            // Disable capture @fn -> 0 captures.
            let fn_cap = b"fn";
            ta_query_disable_capture(query, fn_cap.as_ptr(), fn_cap.len());
            assert_eq!(
                ta_query_exec(
                    query,
                    tree,
                    0,
                    src.as_ptr(),
                    src.len(),
                    ptr::null(),
                    &raw mut q_res,
                    &raw mut err,
                ),
                TA_OK
            );
            assert_eq!(q_res.capture_count, 0);
            ta_query_result_free(q_res);
            ta_query_free(query);

            // Custom TagsConfig + ta_tags_generate.
            let tags_q = b"(function_declaration name: (identifier) @name) @definition.function";
            let mut cfg: *mut TaTagsConfig = ptr::null_mut();
            assert_eq!(
                ta_tags_config_new(
                    lang,
                    tags_q.as_ptr(),
                    tags_q.len(),
                    ptr::null(),
                    0,
                    &raw mut cfg,
                    &raw mut err,
                ),
                TA_OK
            );
            let mut t_res = TaTagsResult::empty();
            assert_eq!(
                ta_tags_generate(cfg, src.as_ptr(), src.len(), &raw mut t_res, &raw mut err),
                TA_OK
            );
            assert!(!t_res.has_error);
            assert_eq!(t_res.count, 2);
            ta_tags_result_free(t_res);
            ta_tags_config_free(cfg);

            ta_tree_free(tree);
            ta_parser_free(parser);
            ta_language_free(lang);
        }
    }

    #[test]
    fn walk_preorder_full_subtree_leaf_and_errors() {
        let mut lang: *mut TaLanguage = ptr::null_mut();
        let mut err = TaOwnedStr::empty();
        // SAFETY: Valid pointers for test call.
        unsafe {
            let go = b"go";
            assert_eq!(
                ta_language_named(go.as_ptr(), go.len(), &raw mut lang, &raw mut err),
                TA_OK
            );
            let parser = ta_parser_new();
            assert_eq!(ta_parser_set_language(parser, lang, &raw mut err), TA_OK);
            let src = b"package p\nfunc A() {}\nfunc B() {}\n";
            let mut tree: *mut TaTree = ptr::null_mut();
            assert_eq!(
                ta_parser_parse(
                    parser,
                    src.as_ptr(),
                    src.len(),
                    ptr::null(),
                    &raw mut tree,
                    &raw mut err,
                ),
                TA_OK
            );

            // Null / out-of-range error checks.
            let mut ptr_out: *mut TaWalkNode = ptr::null_mut();
            let mut len_out = 0_usize;
            assert_eq!(
                ta_node_walk_preorder(
                    ptr::null(),
                    0,
                    &raw mut ptr_out,
                    &raw mut len_out,
                    &raw mut err,
                ),
                TA_ERR_NULL_ARG
            );
            ta_string_free(err);
            assert_eq!(
                ta_node_walk_preorder(tree, 0, ptr::null_mut(), &raw mut len_out, &raw mut err),
                TA_ERR_NULL_ARG
            );
            ta_string_free(err);
            assert_eq!(
                ta_node_walk_preorder(tree, 0, &raw mut ptr_out, ptr::null_mut(), &raw mut err),
                TA_ERR_NULL_ARG
            );
            ta_string_free(err);
            assert_eq!(
                ta_node_walk_preorder(
                    tree,
                    999_999,
                    &raw mut ptr_out,
                    &raw mut len_out,
                    &raw mut err,
                ),
                TA_ERR_OUT_OF_RANGE
            );
            assert!(ptr_out.is_null());
            assert_eq!(len_out, 0);
            ta_string_free(err);

            // Full-tree preorder walk.
            assert_eq!(
                ta_node_walk_preorder(tree, 0, &raw mut ptr_out, &raw mut len_out, &raw mut err),
                TA_OK
            );
            assert!(!ptr_out.is_null() && len_out > 5);
            let full = std::slice::from_raw_parts(ptr_out, len_out);
            assert_eq!(full[0].parent_idx, TA_WALK_NONE);
            assert_eq!(full[0].next_sibling_idx, TA_WALK_NONE);
            assert_eq!(full[0].node.descendant_idx, 0);
            for (i, entry) in full.iter().enumerate() {
                assert_eq!(entry.node.descendant_idx as usize, i);
                let mut child_cnt = 0_u32;
                let mut c = entry.first_child_idx;
                while c != TA_WALK_NONE {
                    assert_eq!(full[c as usize].parent_idx as usize, i);
                    child_cnt += 1;
                    c = full[c as usize].next_sibling_idx;
                }
                assert_eq!(child_cnt, entry.node.child_count);
            }
            ta_walk_nodes_free(ptr_out, len_out);

            // Subtree walk on `func A() {}` must not leak into sibling `func B() {}`.
            let root = ta_tree_root_node(tree);
            let fn_a = ta_node_named_child(tree, root.descendant_idx, 1);
            let fn_b = ta_node_next_named_sibling(tree, fn_a.descendant_idx);
            assert_eq!(
                ta_node_walk_preorder(
                    tree,
                    fn_a.descendant_idx,
                    &raw mut ptr_out,
                    &raw mut len_out,
                    &raw mut err,
                ),
                TA_OK
            );
            let sub = std::slice::from_raw_parts(ptr_out, len_out);
            assert_eq!(sub[0].parent_idx, TA_WALK_NONE);
            assert_eq!(sub[0].next_sibling_idx, TA_WALK_NONE);
            assert_eq!(sub[0].node.descendant_idx, fn_a.descendant_idx);
            assert!(sub.iter().all(|n| n.node.descendant_idx < fn_b.descendant_idx));
            assert!(sub.iter().any(|n| {
                view_to_str(TaStrView {
                    ptr: n.node.field_ptr,
                    len: n.node.field_len,
                }) == "name"
            }));
            ta_walk_nodes_free(ptr_out, len_out);

            // Leaf walk returns a single node with no children/siblings.
            let field = b"name";
            let fn_a_name = ta_node_child_by_field_name(
                tree,
                fn_a.descendant_idx,
                field.as_ptr(),
                field.len(),
            );
            assert_eq!(
                ta_node_walk_preorder(
                    tree,
                    fn_a_name.descendant_idx,
                    &raw mut ptr_out,
                    &raw mut len_out,
                    &raw mut err,
                ),
                TA_OK
            );
            assert_eq!(len_out, 1);
            let leaf = *ptr_out;
            assert_eq!(leaf.parent_idx, TA_WALK_NONE);
            assert_eq!(leaf.first_child_idx, TA_WALK_NONE);
            assert_eq!(leaf.next_sibling_idx, TA_WALK_NONE);
            assert_eq!(leaf.node.descendant_idx, fn_a_name.descendant_idx);
            assert_eq!(
                view_to_str(TaStrView {
                    ptr: leaf.node.field_ptr,
                    len: leaf.node.field_len,
                }),
                "name"
            );
            ta_walk_nodes_free(ptr_out, len_out);
            ta_walk_nodes_free(ptr::null_mut(), 0);

            ta_tree_free(tree);
            ta_parser_free(parser);
            ta_language_free(lang);
        }
    }
}
