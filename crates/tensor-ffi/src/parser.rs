//! Parser lifecycle and synchronous parsing FFI entrypoints.

use crate::types::{
    TA_ERR_INVALID_RANGE, TA_ERR_LANGUAGE_LOAD, TA_ERR_NULL_ARG, TA_ERR_PARSE_REFUSED, TA_OK,
    TaLanguage, TaOwnedStr, TaParser, TaRange, TaStatus, TaTree,
};
use crate::{
    catch_ffi, catch_ffi_status, clear_err, input_str, write_err, write_out_ptr,
};
use tensor_syntax::{Parser, Range};

/// Allocate a new [`TaParser`]. Free with [`ta_parser_free`].
#[unsafe(no_mangle)]
pub extern "C" fn ta_parser_new() -> *mut TaParser {
    catch_ffi(std::ptr::null_mut(), || {
        Box::into_raw(Box::new(TaParser(Parser::new())))
    })
}

/// Free a [`TaParser`]. No-op if `parser` is `NULL`.
///
/// # Safety
/// `parser` must be `NULL` or a pointer returned by [`ta_parser_new`] that has not been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_parser_free(parser: *mut TaParser) {
    if parser.is_null() {
        return;
    }
    catch_ffi((), || {
        // SAFETY: `parser` is non-null and owned by the caller per contract.
        let _ = unsafe { Box::from_raw(parser) };
    });
}

/// Bind `lang` to `parser`.
///
/// # Safety
/// - `parser` must be a valid, exclusively owned pointer to a `TaParser`.
/// - `lang` must be a valid pointer to a live `TaLanguage`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_parser_set_language(
    parser: *mut TaParser,
    lang: *const TaLanguage,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `parser` is null or exclusively valid.
        let Some(parser) = (unsafe { parser.as_mut() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "parser pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `lang` is null or valid.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "language pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        match parser.0.set_language(&lang.0) {
            Ok(()) => Ok(TA_OK),
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_LANGUAGE_LOAD)
            }
        }
    })
}

/// Set a soft timeout in microseconds (`0` disables the timeout).
///
/// # Safety
/// `parser` must be `NULL` or a valid, exclusively owned pointer to a `TaParser`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_parser_set_timeout_micros(parser: *mut TaParser, micros: u64) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `parser` is null or exclusively valid.
        if let Some(parser) = unsafe { parser.as_mut() } {
            parser.0.set_timeout_micros(micros);
        }
    });
}

/// Restrict parsing to `ranges` (`len == 0` resets to the full input).
///
/// # Safety
/// - `parser` must be a valid, exclusively owned pointer to a `TaParser`.
/// - `ranges` must be valid for `len` elements when `len > 0`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_parser_set_included_ranges(
    parser: *mut TaParser,
    ranges: *const TaRange,
    len: usize,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `parser` is null or exclusively valid.
        let Some(parser) = (unsafe { parser.as_mut() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "parser pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        let converted: Vec<Range> = if len == 0 {
            Vec::new()
        } else {
            if ranges.is_null() {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, "ranges pointer is null with non-zero len".to_owned()) };
                return Err(TA_ERR_NULL_ARG);
            }
            // SAFETY: `ranges` is non-null and caller guarantees `len` valid `TaRange` items.
            let slice = unsafe { std::slice::from_raw_parts(ranges, len) };
            slice.iter().copied().map(Range::from).collect()
        };
        match parser.0.set_included_ranges(&converted) {
            Ok(()) => Ok(TA_OK),
            Err(err) => {
                // SAFETY: `err_out` is null or writable.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_INVALID_RANGE)
            }
        }
    })
}

/// Reset invocation-local parser state while retaining language and options.
///
/// # Safety
/// `parser` must be `NULL` or a valid, exclusively owned pointer to a `TaParser`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_parser_reset(parser: *mut TaParser) {
    catch_ffi((), || {
        // SAFETY: Caller guarantees `parser` is null or exclusively valid.
        if let Some(parser) = unsafe { parser.as_mut() } {
            parser.0.reset();
        }
    });
}

/// Parse UTF-8 `src` bytes, optionally reusing `old_tree` after edits.
///
/// Rejects non-UTF-8 input with [`crate::TA_ERR_INVALID_UTF8`]. Parse timeouts return
/// [`crate::TA_ERR_PARSE_REFUSED`].
///
/// # Safety
/// - `parser` must be a valid, exclusively owned pointer to a `TaParser`.
/// - `src` must be valid for `len` bytes when `len > 0`.
/// - `old_tree`, if non-null, must be a valid pointer to a live `TaTree`.
/// - `out` must be a valid, writable pointer to a `*mut TaTree`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_parser_parse(
    parser: *mut TaParser,
    src: *const u8,
    len: usize,
    old_tree: *const TaTree,
    out: *mut *mut TaTree,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `parser` is null or exclusively valid.
        let Some(parser) = (unsafe { parser.as_mut() }) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "parser pointer is null".to_owned()) };
            return Err(TA_ERR_NULL_ARG);
        };
        // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
        let src_str = unsafe { input_str(src, len, err_out)? };
        // SAFETY: Caller guarantees `old_tree` is null or a valid live `TaTree`.
        let old = unsafe { old_tree.as_ref() }.map(|t| &t.tree);
        if parser.0.language().is_none() {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "parser has no language set".to_owned()) };
            return Err(TA_ERR_PARSE_REFUSED);
        }
        let Some(tree) = parser.0.parse(src_str, old) else {
            // SAFETY: `err_out` is null or writable.
            unsafe { write_err(err_out, "parse refused by engine".to_owned()) };
            return Err(TA_ERR_PARSE_REFUSED);
        };
        let included_ranges = parser.0.included_ranges();
        let timeout_micros = parser.0.timeout_micros();
        let boxed = Box::into_raw(Box::new(TaTree::new(tree, included_ranges, timeout_micros)));
        // SAFETY: `out` was verified non-null above.
        unsafe { *out = boxed };
        Ok(TA_OK)
    })
}
