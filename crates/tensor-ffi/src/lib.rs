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

/// Convert a C `(ptr, len)` typed buffer into a Rust slice.
///
/// `len == 0` accepts `ptr == NULL` (returning `&[]`); `len > 0 && ptr == NULL` fails with
/// [`TA_ERR_NULL_ARG`]. Lengths exceeding `isize::MAX / size_of::<T>()` or unaligned pointers
/// fail with [`TA_ERR_INVALID_ARG`].
///
/// # Safety
/// When `len > 0`, `ptr` must be valid for reads of `len` elements of `T` for `'a`.
pub(crate) unsafe fn input_slice<'a, T>(
    ptr: *const T,
    len: usize,
    err_out: *mut TaOwnedStr,
) -> Result<&'a [T], TaStatus> {
    if len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        // SAFETY: `err_out` is null or writable per caller contract.
        unsafe { write_err(err_out, "input buffer pointer is null with non-zero len".to_owned()) };
        return Err(TA_ERR_NULL_ARG);
    }
    let elem_size = core::mem::size_of::<T>().max(1);
    let max_len = (isize::MAX as usize) / elem_size;
    if len > max_len {
        // SAFETY: `err_out` is null or writable per caller contract.
        unsafe {
            write_err(
                err_out,
                format!("input buffer length {len} exceeds maximum slice size {max_len}"),
            );
        }
        return Err(TA_ERR_INVALID_ARG);
    }
    if !ptr.is_aligned() {
        // SAFETY: `err_out` is null or writable per caller contract.
        unsafe { write_err(err_out, "input buffer pointer is not properly aligned".to_owned()) };
        return Err(TA_ERR_INVALID_ARG);
    }
    // SAFETY: `ptr` is non-null, aligned, `len * size_of::<T>() <= isize::MAX`, and caller
    // guarantees `len` readable elements.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
}

/// Convert a C `(ptr, len)` byte buffer into a Rust slice.
///
/// `len == 0` accepts `ptr == NULL` (returning `&[]`); `len > 0 && ptr == NULL` fails with
/// [`TA_ERR_NULL_ARG`]. Lengths exceeding `isize::MAX` fail with [`TA_ERR_INVALID_ARG`].
///
/// # Safety
/// When `len > 0`, `ptr` must be valid for reads of `len` bytes for `'a`.
pub(crate) unsafe fn input_bytes<'a>(
    ptr: *const u8,
    len: usize,
    err_out: *mut TaOwnedStr,
) -> Result<&'a [u8], TaStatus> {
    // SAFETY: Forwarded from caller.
    unsafe { input_slice(ptr, len, err_out) }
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
