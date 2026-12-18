//! Machine store: compiled language files rebuilt from pinned recipes.
//!
//! `TensorAST` distributes recipes (`recipes/<name>.recipe`), not compiled
//! language files. A recipe pins upstream sources and every input's SHA-256;
//! store entries are keyed deterministically by format version, crate version
//! and those pinned inputs (`<root>/v<LANGFILE_VERSION>/<key>.tlang` beside
//! `<key>.LICENSE`). [`add`] (feature `add`) fetches, verifies, compiles,
//! validates and installs; [`crate::Language::load_installed`] loads an
//! installed file without fetching, compiling or hashing.

pub mod recipe;
mod root;

#[cfg(feature = "add")]
mod add;
#[cfg(feature = "add")]
mod fetch;
#[cfg(feature = "mmap")]
mod map;
#[cfg(feature = "add")]
mod tar;

#[cfg(feature = "add")]
pub use add::{AddOptions, add, add_with};
pub use recipe::{File, Recipe, RecipeError, Role, Source};
pub use root::LANGFILE_VERSION;

use crate::digest::ArtifactDigest;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use tensor_engine::Language as EngineLanguage;

const _: () = assert!(root::LANGFILE_VERSION == tensor_engine::LANGFILE_VERSION);

include!(concat!(env!("OUT_DIR"), "/recipes.rs"));

/// The store root: `TENSORAST_STORE`, else the OS cache directory plus
/// `tensorast`. `None` when the environment names neither.
#[must_use]
pub fn root() -> Option<PathBuf> {
    root::root_from(|name| std::env::var_os(name))
}

/// The directory holding this build's language files under `root`.
#[must_use]
pub fn version_dir(root: &Path) -> PathBuf {
    root::version_dir(root)
}

/// Every recipe this crate ships, sorted by name.
#[must_use]
pub fn recipes() -> &'static [Recipe] {
    static PARSED: OnceLock<Vec<Recipe>> = OnceLock::new();
    PARSED.get_or_init(|| {
        RECIPES
            .iter()
            .filter_map(|(_, text)| Recipe::parse(text).ok())
            .collect()
    })
}

/// The recipe of catalog language `name`.
#[must_use]
pub fn recipe(name: &str) -> Option<&'static Recipe> {
    recipes().iter().find(|recipe| recipe.name == name)
}

/// Deterministic store key of `recipe` for this crate and wire-format version.
#[must_use]
pub fn cache_key(recipe: &Recipe) -> [u8; 32] {
    sha256(&recipe.key_input(env!("CARGO_PKG_VERSION"), root::LANGFILE_VERSION))
}

/// Deterministic receipt key of `recipe` for this wire-format version (omits
/// the crate version so version bumps do not invalidate unchanged images).
#[must_use]
pub fn receipt_key(recipe: &Recipe) -> [u8; 32] {
    sha256(&recipe.receipt_key_input(root::LANGFILE_VERSION))
}

/// The store path of `name`'s language file under `root`, whether or not it
/// is installed.
///
/// # Errors
/// `name` has no recipe.
pub fn language_path(root: &Path, name: &str) -> Result<PathBuf, StoreError> {
    Ok(root::language_file(root, &recipe::hex(&key(name)?)))
}

pub(crate) fn key(name: &str) -> Result<[u8; 32], StoreError> {
    KEYS.binary_search_by(|(row, _)| (*row).cmp(name))
        .map(|index| KEYS[index].1)
        .map_err(|_| unknown(name))
}

/// What a store operation could not do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreErrorKind {
    /// No recipe has this name.
    UnknownLanguage,
    /// No store root is known.
    NoRoot,
    /// The language file is not installed.
    NotInstalled,
    /// A filesystem operation failed.
    Io,
    /// No listed source served bytes with the pinned digest.
    Fetch,
    /// The grammar compiler refused the recipe.
    Compile,
    /// Bytes differ from a pinned digest.
    Digest,
    /// The engine refused a language file.
    Refused,
}

/// A store failure: the broken invariant and the cheapest fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError {
    /// Classification.
    pub kind: StoreErrorKind,
    /// The invariant that failed, with names and paths.
    pub detail: String,
    /// The cheapest fix.
    pub fix: String,
}

impl StoreError {
    pub(crate) fn new(
        kind: StoreErrorKind,
        detail: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            detail: detail.into(),
            fix: fix.into(),
        }
    }

    pub(crate) fn io(path: &Path, error: &std::io::Error) -> Self {
        Self::new(
            StoreErrorKind::Io,
            format!("{}: {error}", path.display()),
            "check the path's permissions and free space, or set TENSORAST_STORE",
        )
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}; fix: {}", self.detail, self.fix)
    }
}

impl std::error::Error for StoreError {}

#[cfg(feature = "add")]
pub(crate) fn known(name: &str) -> Result<&'static Recipe, StoreError> {
    recipe(name).ok_or_else(|| unknown(name))
}

fn unknown(name: &str) -> StoreError {
    StoreError::new(
        StoreErrorKind::UnknownLanguage,
        format!("no recipe named {name:?}"),
        "use a name from `tensorast list` (the catalog rows)",
    )
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    tensor_engine::sha256::sha256(bytes)
}

pub(crate) fn load(root: &Path, name: &str) -> Result<(ArtifactDigest, EngineLanguage), StoreError> {
    let key = key(name)?;
    let path = root::language_file(root, &recipe::hex(&key));
    if !path.is_file() {
        return Err(StoreError::new(
            StoreErrorKind::NotInstalled,
            format!("{name} is not installed at {}", path.display()),
            format!("run `tensorast add {name}` (or `tensor_syntax::store::add`)"),
        ));
    }
    #[cfg(feature = "mmap")]
    let (artifact_digest, loaded) = {
        let bytes = map::map(&path).map_err(|e| StoreError::io(&path, &e))?;
        (
            ArtifactDigest::LazyStatic(bytes, Arc::new(OnceLock::new())),
            EngineLanguage::from_static_bytes(bytes),
        )
    };
    #[cfg(not(feature = "mmap"))]
    let (artifact_digest, loaded) = {
        let payload = Arc::new(std::fs::read(&path).map_err(|e| StoreError::io(&path, &e))?);
        let loaded = EngineLanguage::from_shared_bytes(Arc::clone(&payload));
        (
            ArtifactDigest::LazyShared(Arc::new((payload, OnceLock::new()))),
            loaded,
        )
    };
    let engine = loaded.map_err(|error| {
        StoreError::new(
            StoreErrorKind::Refused,
            format!("{}: {error}", path.display()),
            "the store file is damaged: remove it and run `tensorast add` again",
        )
    })?;
    Ok((artifact_digest, engine))
}

#[cfg(feature = "add")]
pub(crate) fn validate_language_bytes(
    recipe: &Recipe,
    bytes: &[u8],
) -> Result<(), (StoreErrorKind, String)> {
    let engine = EngineLanguage::from_bytes(bytes)
        .map_err(|error| (StoreErrorKind::Refused, error.to_string()))?;
    let grammar = recipe
        .file(&Role::Grammar)
        .ok_or_else(|| (StoreErrorKind::Refused, "recipe has no grammar input".to_owned()))?;
    if engine.grammar_digest != grammar.sha256 {
        return Err((
            StoreErrorKind::Digest,
            format!(
                "grammar digest {} differs from recipe {}",
                recipe::hex(&engine.grammar_digest),
                recipe::hex(&grammar.sha256)
            ),
        ));
    }
    if let Some(abi) = recipe.abi
        && engine.grammar_abi.map(std::num::NonZeroU16::get) != Some(abi)
    {
        return Err((
            StoreErrorKind::Refused,
            format!("grammar ABI {:?} differs from recipe {abi}", engine.grammar_abi),
        ));
    }
    if (recipe.abi.is_some() || recipe.version.is_some()) && engine.metadata != recipe.version {
        return Err((
            StoreErrorKind::Refused,
            format!(
                "grammar version {:?} differs from recipe {:?}",
                engine.metadata, recipe.version
            ),
        ));
    }
    let mut want_packs: Vec<&str> = recipe
        .files
        .iter()
        .filter_map(|file| match &file.role {
            Role::Query(pack) => Some(pack.as_str()),
            _ => None,
        })
        .collect();
    want_packs.sort_unstable();
    let got_packs: Vec<&str> = engine.queries.names().collect();
    if got_packs != want_packs {
        return Err((
            StoreErrorKind::Refused,
            format!("query packs {got_packs:?} differ from recipe {want_packs:?}"),
        ));
    }
    for pack in want_packs {
        if let Some(Err(error)) = engine.query_pack(pack) {
            return Err((StoreErrorKind::Refused, format!("query pack {pack}: {error}")));
        }
    }
    Ok(())
}

#[cfg(feature = "add")]
pub(crate) fn write_once(path: &Path, bytes: &[u8], digest: &[u8; 32]) -> Result<(), StoreError> {
    use std::io::Write as _;
    if path.exists() {
        return verify_existing(path, digest);
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).map_err(|e| StoreError::io(dir, &e))?;
    let (temp, mut file) = temporary(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    #[cfg(unix)]
    let written = written.and_then(|()| {
        let mut permissions = file.metadata()?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&temp, permissions)
    });
    drop(file);
    let placed = written.and_then(|()| match std::fs::hard_link(&temp, path) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => std::fs::rename(&temp, path)
            .or_else(|error| if path.is_file() { Ok(()) } else { Err(error) }),
        Ok(()) => Ok(()),
    });
    let _ = std::fs::remove_file(&temp);
    placed.map_err(|e| StoreError::io(path, &e))?;
    #[cfg(not(unix))]
    {
        let mut permissions = std::fs::metadata(path)
            .map_err(|e| StoreError::io(path, &e))?
            .permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(path, permissions).map_err(|e| StoreError::io(path, &e))?;
    }
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    verify_existing(path, digest)
}

#[cfg(feature = "add")]
pub(crate) fn verify_existing(path: &Path, digest: &[u8; 32]) -> Result<(), StoreError> {
    let bytes = std::fs::read(path).map_err(|e| StoreError::io(path, &e))?;
    let actual = sha256(&bytes);
    if &actual == digest {
        return Ok(());
    }
    Err(StoreError::new(
        StoreErrorKind::Digest,
        format!(
            "{} has SHA-256 {}, expected {}",
            path.display(),
            recipe::hex(&actual),
            recipe::hex(digest)
        ),
        "the store file was altered: remove it and run `tensorast add` again",
    ))
}

#[cfg(feature = "add")]
pub(crate) fn verify_installed(path: &Path, recipe: &Recipe) -> Result<(), StoreError> {
    let bytes = std::fs::read(path).map_err(|e| StoreError::io(path, &e))?;
    validate_language_bytes(recipe, &bytes).map_err(|(kind, reason)| {
        StoreError::new(
            kind,
            format!("{}: {reason}", path.display()),
            "the store file was altered or damaged: remove it and run `tensorast add` again",
        )
    })
}

#[cfg(feature = "add")]
fn temporary(path: &Path) -> Result<(PathBuf, std::fs::File), StoreError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    loop {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".tmp-{}-{nanos}-{sequence}", std::process::id()));
        let temp = path.with_file_name(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
        {
            Ok(file) => return Ok((temp, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(StoreError::io(&temp, &error)),
        }
    }
}

