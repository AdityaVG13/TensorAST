//! Shipped-pack and custom-configuration code-navigation tags FFI entrypoints.

use crate::types::{
    TA_ERR_NULL_ARG, TA_ERR_TAGS, TA_OK, TaLanguage, TaOwnedStr, TaPoint, TaStatus, TaTag,
    TaTagsConfig, TaTagsResult, TaTree, usize_to_u32,
};
use crate::{
    boxed_slice_into_raw, catch_ffi, catch_ffi_status, clear_err, free_boxed_slice, input_bytes,
    input_str, write_err, write_out_ptr,
};
use tensor_syntax::{Tag, TagsConfiguration, TagsContext};

fn tag_to_ta_tag(tag: Tag) -> TaTag {
    let syntax_type = TaOwnedStr::from_boxed_bytes(tag.syntax_type.into_boxed_bytes());
    let docs = tag
        .docs
        .map_or(TaOwnedStr::empty(), TaOwnedStr::from_string);
    TaTag {
        start_byte: usize_to_u32(tag.range.start),
        end_byte: usize_to_u32(tag.range.end),
        name_start_byte: usize_to_u32(tag.name_range.start),
        name_end_byte: usize_to_u32(tag.name_range.end),
        line_start_byte: usize_to_u32(tag.line_range.start),
        line_end_byte: usize_to_u32(tag.line_range.end),
        start_point: TaPoint::from(tag.span.start),
        end_point: TaPoint::from(tag.span.end),
        utf16_col_start: usize_to_u32(tag.utf16_column_range.start),
        utf16_col_end: usize_to_u32(tag.utf16_column_range.end),
        syntax_type_id: tag.syntax_type_id,
        is_definition: tag.is_definition,
        pad: [0; 3],
        syntax_type_ptr: syntax_type.ptr,
        syntax_type_len: syntax_type.len,
        docs_ptr: docs.ptr,
        docs_len: docs.len,
    }
}

/// Extract tags from `tree` using its language's shipped tags pack.
///
/// Free the returned result with [`ta_tags_result_free`].
///
/// # Safety
/// - `tree` must be a valid pointer to a live `TaTree`.
/// - `out` must be a valid, writable pointer to a `TaTagsResult`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tree_tags(
    tree: *const TaTree,
    out: *mut TaTagsResult,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, TaTagsResult::empty(), err_out)? };
        // SAFETY: Caller guarantees `tree` is null or valid.
        let Some(tree_ref) = (unsafe { tree.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tree pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let tags = match tree_ref.tree.tags() {
            Ok(tags) => tags,
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                return Err(TA_ERR_TAGS);
            }
        };
        let ta_tags: Box<[TaTag]> = tags.into_iter().map(tag_to_ta_tag).collect();
        let (ptr, count) = boxed_slice_into_raw(ta_tags);
        // SAFETY: `out` was verified non-null above.
        unsafe {
            *out = TaTagsResult {
                tags: ptr,
                count,
                has_error: tree_ref.tree.has_error(),
            };
        }
        Ok(TA_OK)
    })
}

/// Compile a custom [`TaTagsConfig`] from tags and optional locals query text.
///
/// # Safety
/// - `lang` must be a valid pointer to a live `TaLanguage`.
/// - `tags_q` must be valid for `tags_len` bytes when `tags_len > 0`.
/// - `locals_q` must be valid for `locals_len` bytes when `locals_len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaTagsConfig`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tags_config_new(
    lang: *const TaLanguage,
    tags_q: *const u8,
    tags_len: usize,
    locals_q: *const u8,
    locals_len: usize,
    out: *mut *mut TaTagsConfig,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `lang` is null or valid.
        let Some(lang_ref) = (unsafe { lang.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "language pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `tags_q` is valid for `tags_len` bytes if `tags_len > 0`.
        let tags_str = unsafe { input_str(tags_q, tags_len, err_out)? };
        // SAFETY: Caller guarantees `locals_q` is valid for `locals_len` bytes if `locals_len > 0`.
        let locals_str = unsafe { input_str(locals_q, locals_len, err_out)? };
        match TagsConfiguration::new(lang_ref.0.clone(), tags_str, locals_str) {
            Ok(cfg) => {
                let boxed = Box::into_raw(Box::new(TaTagsConfig(cfg)));
                // SAFETY: `out` was verified non-null above.
                unsafe { *out = boxed };
                Ok(TA_OK)
            }
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_TAGS)
            }
        }
    })
}

/// Free a [`TaTagsConfig`]. No-op if `cfg` is `NULL`.
///
/// # Safety
/// `cfg` must be `NULL` or a pointer returned by [`ta_tags_config_new`] that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tags_config_free(cfg: *mut TaTagsConfig) {
    if cfg.is_null() {
        return;
    }
    catch_ffi((), || {
        // SAFETY: `cfg` is non-null and owned by the caller per contract.
        let _ = unsafe { Box::from_raw(cfg) };
    });
}

/// Parse `src` and generate tags using `cfg`.
///
/// Free the returned result with [`ta_tags_result_free`].
///
/// # Safety
/// - `cfg` must be a valid pointer to a live `TaTagsConfig`.
/// - `src` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `TaTagsResult`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tags_generate(
    cfg: *const TaTagsConfig,
    src: *const u8,
    len: usize,
    out: *mut TaTagsResult,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, TaTagsResult::empty(), err_out)? };
        // SAFETY: Caller guarantees `cfg` is null or valid.
        let Some(cfg_ref) = (unsafe { cfg.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "tags config pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
        let src_bytes = unsafe { input_bytes(src, len, err_out)? };
        let mut ctx = TagsContext::new();
        let (iter, has_error) = match ctx.generate_tags(&cfg_ref.0, src_bytes, None) {
            Ok(pair) => pair,
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                return Err(TA_ERR_TAGS);
            }
        };
        let mut ta_tags = Vec::new();
        for item in iter {
            match item {
                Ok(tag) => ta_tags.push(tag_to_ta_tag(tag)),
                Err(err) => {
                    // Clean up any already-allocated tag strings before returning error.
                    for partial in ta_tags {
                        // SAFETY: `partial.syntax_type_ptr` was allocated by `TaOwnedStr`.
                        unsafe { free_boxed_slice(partial.syntax_type_ptr, partial.syntax_type_len) };
                        // SAFETY: `partial.docs_ptr` was allocated by `TaOwnedStr`.
                        unsafe { free_boxed_slice(partial.docs_ptr, partial.docs_len) };
                    }
                    // SAFETY: `err_out` is null or writable.
                    unsafe { write_err(err_out, err.to_string()) };
                    return Err(TA_ERR_TAGS);
                }
            }
        }
        let (ptr, count) = boxed_slice_into_raw(ta_tags.into_boxed_slice());
        // SAFETY: `out` was verified non-null above.
        unsafe {
            *out = TaTagsResult {
                tags: ptr,
                count,
                has_error,
            };
        }
        Ok(TA_OK)
    })
}

/// Free a [`TaTagsResult`] returned by [`ta_tree_tags`] or [`ta_tags_generate`].
///
/// # Safety
/// `res` must be empty or a result previously produced by [`ta_tree_tags`] or
/// [`ta_tags_generate`] that has not already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_tags_result_free(res: TaTagsResult) {
    if res.tags.is_null() || res.count == 0 {
        return;
    }
    catch_ffi((), || {
        // SAFETY: `res.tags` and `res.count` were produced by `boxed_slice_into_raw`.
        let tags = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(res.tags, res.count)) };
        for tag in &tags {
            // SAFETY: `tag.syntax_type_ptr`/`len` were produced by `TaOwnedStr::from_boxed_bytes`.
            unsafe { free_boxed_slice(tag.syntax_type_ptr, tag.syntax_type_len) };
            // SAFETY: `tag.docs_ptr`/`len` were produced by `TaOwnedStr::from_string`.
            unsafe { free_boxed_slice(tag.docs_ptr, tag.docs_len) };
        }
    });
}
