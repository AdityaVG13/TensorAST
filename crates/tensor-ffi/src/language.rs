//! Language catalog, loading, metadata, and query-pack FFI entrypoints.

use crate::types::{
    TA_ERR_LANGUAGE_LOAD, TA_ERR_UNKNOWN_LANGUAGE, TA_OK, TaLanguage, TaOwnedStr, TaStatus,
    TaStrView, usize_to_u32,
};
use crate::{
    catch_ffi, catch_ffi_status, clear_err, input_bytes, input_str, write_err, write_out_ptr,
};
use tensor_syntax::Language;

/// Return the number of languages in the compiled-in catalog.
#[unsafe(no_mangle)]
pub extern "C" fn ta_language_count() -> usize {
    catch_ffi(0, || Language::all().len())
}

/// Return the canonical selection name of catalog language `index`, or empty if out of range.
#[unsafe(no_mangle)]
pub extern "C" fn ta_language_name_at(index: usize) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        Language::all()
            .get(index)
            .map_or(TaStrView::empty(), |lang| {
                TaStrView::from_str(lang.selection_name())
            })
    })
}

/// Resolve a catalog language by exact canonical name (no aliases).
///
/// # Safety
/// - `name` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaLanguage`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_named(
    name: *const u8,
    len: usize,
    out: *mut *mut TaLanguage,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is either null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `name` is valid for `len` bytes if `len > 0`.
        let name_str = unsafe { input_str(name, len, err_out)? };
        let Some(lang) = Language::named(name_str) else {
            // SAFETY: `err_out` was validated by caller contract.
            unsafe { write_err(err_out, format!("unknown language: {name_str}")) };
            return Err(TA_ERR_UNKNOWN_LANGUAGE);
        };
        let boxed = Box::into_raw(Box::new(TaLanguage(lang)));
        // SAFETY: `out` was verified non-null above.
        unsafe { *out = boxed };
        Ok(TA_OK)
    })
}

/// Resolve a catalog language from a file path (extension or basename).
///
/// # Safety
/// - `path` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaLanguage`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_from_path(
    path: *const u8,
    len: usize,
    out: *mut *mut TaLanguage,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is either null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `path` is valid for `len` bytes if `len > 0`.
        let path_str = unsafe { input_str(path, len, err_out)? };
        let Some(lang) = Language::from_path(path_str) else {
            // SAFETY: `err_out` was validated by caller contract.
            unsafe { write_err(err_out, format!("no language matched path: {path_str}")) };
            return Err(TA_ERR_UNKNOWN_LANGUAGE);
        };
        let boxed = Box::into_raw(Box::new(TaLanguage(lang)));
        // SAFETY: `out` was verified non-null above.
        unsafe { *out = boxed };
        Ok(TA_OK)
    })
}

/// Resolve a catalog language by sniffing shebang/opener bytes in `src`.
///
/// # Safety
/// - `src` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaLanguage`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_from_source(
    src: *const u8,
    len: usize,
    out: *mut *mut TaLanguage,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is either null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `src` is valid for `len` bytes if `len > 0`.
        let src_str = unsafe { input_str(src, len, err_out)? };
        let Some(lang) = Language::from_source(src_str) else {
            // SAFETY: `err_out` was validated by caller contract.
            unsafe { write_err(err_out, "no language matched source header".to_owned()) };
            return Err(TA_ERR_UNKNOWN_LANGUAGE);
        };
        let boxed = Box::into_raw(Box::new(TaLanguage(lang)));
        // SAFETY: `out` was verified non-null above.
        unsafe { *out = boxed };
        Ok(TA_OK)
    })
}

/// Load a language directly from serialized `.tlang` bytes.
///
/// # Safety
/// - `bytes` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaLanguage`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_from_bytes(
    bytes: *const u8,
    len: usize,
    out: *mut *mut TaLanguage,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is either null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `bytes` is valid for `len` bytes if `len > 0`.
        let slice = unsafe { input_bytes(bytes, len, err_out)? };
        match Language::from_bytes(slice) {
            Ok(lang) => {
                let boxed = Box::into_raw(Box::new(TaLanguage(lang)));
                // SAFETY: `out` was verified non-null above.
                unsafe { *out = boxed };
                Ok(TA_OK)
            }
            Err(err) => {
                // SAFETY: `err_out` was validated by caller contract.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_LANGUAGE_LOAD)
            }
        }
    })
}

/// Load an installed language by name from the local `TensorAST` store.
///
/// # Safety
/// - `name` must be valid for `len` bytes when `len > 0`.
/// - `out` must be a valid, writable pointer to a `*mut TaLanguage`.
/// - `err_out`, if non-null, must be a valid, writable pointer to a `TaOwnedStr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_load_installed(
    name: *const u8,
    len: usize,
    out: *mut *mut TaLanguage,
    err_out: *mut TaOwnedStr,
) -> TaStatus {
    // SAFETY: Caller guarantees `err_out` is either null or writable.
    unsafe { clear_err(err_out) };
    catch_ffi_status(err_out, || {
        // SAFETY: Caller guarantees `out` is null or writable.
        unsafe { write_out_ptr(out, std::ptr::null_mut(), err_out)? };
        // SAFETY: Caller guarantees `name` is valid for `len` bytes if `len > 0`.
        let name_str = unsafe { input_str(name, len, err_out)? };
        match Language::load_installed(name_str) {
            Ok(lang) => {
                let boxed = Box::into_raw(Box::new(TaLanguage(lang)));
                // SAFETY: `out` was verified non-null above.
                unsafe { *out = boxed };
                Ok(TA_OK)
            }
            Err(err) => {
                // SAFETY: `err_out` was validated by caller contract.
                unsafe { write_err(err_out, err.to_string()) };
                Err(TA_ERR_LANGUAGE_LOAD)
            }
        }
    })
}

/// Free a [`TaLanguage`] handle. No-op if `lang` is `NULL`.
///
/// # Safety
/// `lang` must be `NULL` or a pointer returned by a `ta_language_*` or `ta_tree_language`
/// constructor that has not already been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_free(lang: *mut TaLanguage) {
    if lang.is_null() {
        return;
    }
    catch_ffi((), || {
        // SAFETY: `lang` is non-null and owned by the caller per contract.
        let _ = unsafe { Box::from_raw(lang) };
    });
}

/// Return the canonical selection name of `lang` (borrowed for the lifetime of `lang`).
///
/// # Safety
/// `lang` must be `NULL` or a valid pointer to a live `TaLanguage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_selection_name(lang: *const TaLanguage) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        // SAFETY: Caller guarantees `lang` is null or a valid live `TaLanguage`.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            return TaStrView::empty();
        };
        TaStrView::from_str(lang.0.selection_name())
    })
}

/// Return the grammar's internal name, or empty if unavailable.
///
/// # Safety
/// `lang` must be `NULL` or a valid pointer to a live `TaLanguage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_name(lang: *const TaLanguage) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        // SAFETY: Caller guarantees `lang` is null or a valid live `TaLanguage`.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            return TaStrView::empty();
        };
        lang.0
            .name()
            .map_or(TaStrView::empty(), TaStrView::from_str)
    })
}

/// Return the grammar ABI version of `lang`, or `0` if `lang` is `NULL`.
///
/// # Safety
/// `lang` must be `NULL` or a valid pointer to a live `TaLanguage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_abi_version_of(lang: *const TaLanguage) -> u32 {
    catch_ffi(0, || {
        // SAFETY: Caller guarantees `lang` is null or a valid live `TaLanguage`.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            return 0;
        };
        usize_to_u32(lang.0.abi_version())
    })
}

/// Return whether `lang` has an activatable grammar file and can parse source.
///
/// # Safety
/// `lang` must be `NULL` or a valid pointer to a live `TaLanguage`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_is_parseable(lang: *const TaLanguage) -> bool {
    catch_ffi(false, || {
        // SAFETY: Caller guarantees `lang` is null or a valid live `TaLanguage`.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            return false;
        };
        lang.0.is_parseable()
    })
}

/// Return the `.scm` text of a bundled query pack (e.g. `"highlights"`, `"tags"`, `"locals"`).
///
/// Returns an empty view if `lang` is `NULL`, `pack` is invalid UTF-8, or the pack is absent.
///
/// # Safety
/// - `lang` must be `NULL` or a valid pointer to a live `TaLanguage`.
/// - `pack` must be valid for `pack_len` bytes when `pack_len > 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ta_language_query_pack(
    lang: *const TaLanguage,
    pack: *const u8,
    pack_len: usize,
) -> TaStrView {
    catch_ffi(TaStrView::empty(), || {
        // SAFETY: Caller guarantees `lang` is null or a valid live `TaLanguage`.
        let Some(lang) = (unsafe { lang.as_ref() }) else {
            return TaStrView::empty();
        };
        // SAFETY: Caller guarantees `pack` is valid for `pack_len` bytes if `pack_len > 0`.
        let Ok(pack_str) = (unsafe { input_str(pack, pack_len, std::ptr::null_mut()) }) else {
            return TaStrView::empty();
        };
        match lang.0.query_pack_text(pack_str) {
            Some(Ok(text)) => TaStrView::from_str(text),
            Some(Err(_)) | None => TaStrView::empty(),
        }
    })
}
