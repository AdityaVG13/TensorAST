//! Machine store layout. Std-only: `build.rs` includes this file through
//! `#[path]`, so build-time lookup and the library share one path rule.
//!
//! `<root>/v<LANGFILE_VERSION>/<key>.tlang` and `<key>.LICENSE`, keyed by the
//! deterministic SHA-256 derived from format version, package version and
//! pinned recipe inputs. `<root>/tools/` holds the bootstrapped installer.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The language-file wire-format version the store directory is keyed by.
pub const LANGFILE_VERSION: u32 = 11;

/// Store root: `TENSORAST_STORE`, else the OS cache directory plus `tensorast`.
pub fn root_from(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let set = |name: &str| var(name).filter(|value| !value.is_empty());
    if let Some(root) = set("TENSORAST_STORE") {
        return Some(PathBuf::from(root));
    }
    let cache = if cfg!(windows) {
        PathBuf::from(set("LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(set("HOME")?).join("Library/Caches")
    } else if let Some(xdg) = set("XDG_CACHE_HOME") {
        PathBuf::from(xdg)
    } else {
        PathBuf::from(set("HOME")?).join(".cache")
    };
    Some(cache.join("tensorast"))
}

/// The versioned directory holding language files.
pub fn version_dir(root: &Path) -> PathBuf {
    root.join(format!("v{LANGFILE_VERSION}"))
}

/// The store path of the language file for store key `hex`.
pub fn language_file(root: &Path, hex: &str) -> PathBuf {
    version_dir(root).join(format!("{hex}.tlang"))
}

/// The store path of the licence text installed beside store key `hex`.
// Used by `build.rs` (via `#[path = "src/store/root.rs"]`) and by the library under feature `add`.
#[cfg_attr(not(feature = "add"), allow(dead_code))]
pub fn license_file(root: &Path, hex: &str) -> PathBuf {
    version_dir(root).join(format!("{hex}.LICENSE"))
}

/// Environment variables the store root depends on.
// Read by `build.rs` (via `#[path = "src/store/root.rs"]`) for `rerun-if-env-changed`;
// unused by the library crate itself.
#[allow(dead_code)]
pub const ROOT_VARS: &[&str] = &["TENSORAST_STORE", "XDG_CACHE_HOME", "HOME", "LOCALAPPDATA"];
