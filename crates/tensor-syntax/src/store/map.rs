//! The single owner-approved `unsafe` leaf: mapping an installed language file.
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Map the store file at `path` for the rest of the process, once per path, so
/// repeated loads reuse one mapping instead of leaking another.
pub(super) fn map(path: &Path) -> std::io::Result<&'static [u8]> {
    static MAPS: Mutex<Vec<(PathBuf, &'static [u8])>> = Mutex::new(Vec::new());
    let mut maps = MAPS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, bytes)) = maps.iter().find(|(mapped, _)| mapped == path) {
        return Ok(bytes);
    }
    let file = std::fs::File::open(path)?;
    // SAFETY: a mapping is undefined behaviour only if the file changes while
    // mapped. Store files are written to a unique temporary path, synced, made
    // read-only before hard-linking into place, and never rewritten or
    // truncated by any installer; an existing file is only ever re-verified.
    // The mapping is leaked, so the returned slice outlives every reader.
    #[allow(unsafe_code)]
    let mapping = unsafe { memmap2::Mmap::map(&file)? };
    let bytes: &'static [u8] = Box::leak(Box::new(mapping));
    maps.push((path.to_path_buf(), bytes));
    Ok(bytes)
}
