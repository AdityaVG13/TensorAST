//! `add`: fetch, verify, compile, validate and install recipes.
use super::fetch::Fetcher;
use super::recipe::{File, Recipe, Role, hex};
use super::{
    StoreError, StoreErrorKind, key, known, root, sha256, validate_language_bytes, verify_existing,
    verify_installed, write_once,
};
use std::path::{Path, PathBuf};

/// How [`add_with`] finds inputs and where it installs.
#[derive(Clone, Debug)]
pub struct AddOptions {
    /// Store root; `None` uses [`super::root`].
    pub store: Option<PathBuf>,
    /// Mirror locations tried before the recipe sources: directories, `file://`
    /// or `https://` URLs holding inputs named by their SHA-256,
    /// or compiled files as `<key>.tlang` / `<key>.LICENSE` (another store's
    /// `v<N>` directory works as is).
    pub from: Vec<String>,
    /// Whether the recipe sources (and URL mirrors other than `file://`) may be
    /// downloaded.
    pub fetch: bool,
}

impl AddOptions {
    /// Default store, no mirrors, downloads allowed unless `TENSORAST_NO_FETCH`
    /// is set.
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            store: None,
            from: Vec::new(),
            fetch: std::env::var_os("TENSORAST_NO_FETCH").is_none_or(|value| value.is_empty()),
        }
    }
}

/// Install every named language into the default store; see [`add_with`].
///
/// # Errors
/// As [`add_with`].
pub fn add(names: &[&str]) -> Result<Vec<PathBuf>, StoreError> {
    add_with(names, &AddOptions::from_env())
}

/// Install every named language (duplicates once) and return their store paths
/// in request order. Existing files are validated and kept; otherwise a
/// validated mirrored `.tlang` is installed, else the pinned inputs are
/// fetched, SHA-256-verified and compiled with [`tensor_engine::recipe::build`].
///
/// # Errors
/// The first language that fails, naming the failed invariant and its fix.
pub fn add_with(names: &[&str], options: &AddOptions) -> Result<Vec<PathBuf>, StoreError> {
    let store = match &options.store {
        Some(store) => store.clone(),
        None => root().ok_or_else(|| {
            StoreError::new(
                StoreErrorKind::NoRoot,
                "no store directory: neither TENSORAST_STORE nor a user cache directory is set",
                "set TENSORAST_STORE to a writable directory",
            )
        })?,
    };
    let mut fetcher = Fetcher::new(&options.from, options.fetch);
    let mut paths: Vec<PathBuf> = Vec::new();
    for name in names {
        let path = add_one(&store, known(name)?, &mut fetcher)?;
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn add_one(store: &Path, recipe: &Recipe, fetcher: &mut Fetcher<'_>) -> Result<PathBuf, StoreError> {
    let result = add_one_inner(store, recipe, fetcher);
    fetcher.clear_recipe_cache();
    result
}

fn add_one_inner(
    store: &Path,
    recipe: &Recipe,
    fetcher: &mut Fetcher<'_>,
) -> Result<PathBuf, StoreError> {
    let key_hex = hex(&key(&recipe.name)?);
    let license_file = recipe.file(&Role::License);
    let license_path = license_file.map(|_| super::root::license_file(store, &key_hex));
    let need_license = match (&license_file, &license_path) {
        (Some(file), Some(path)) if path.exists() => {
            verify_existing(path, &file.sha256)?;
            false
        }
        (Some(_), Some(_)) => true,
        _ => false,
    };
    let installed = super::root::language_file(store, &key_hex);
    let need_install = if installed.exists() {
        verify_installed(&installed, recipe)?;
        false
    } else {
        true
    };
    let mirrored_tlang = if need_install {
        fetcher.mirrored_language(recipe, &key_hex)
    } else {
        None
    };
    let mirrored_license = if need_license
        && let Some(file) = license_file
        && !file.bundled
    {
        fetcher.mirrored(&file.sha256, &[format!("{key_hex}.LICENSE")])
    } else {
        None
    };
    let need_compile = need_install && mirrored_tlang.is_none();
    let mut to_prefetch: Vec<&File> = Vec::new();
    if need_license
        && mirrored_license.is_none()
        && let Some(file) = license_file
        && !file.bundled
    {
        to_prefetch.push(file);
    }
    if need_compile {
        for file in &recipe.files {
            if !file.bundled && file.role != Role::License {
                to_prefetch.push(file);
            }
        }
    }
    fetcher.prefetch(recipe, &to_prefetch);

    if need_license
        && let (Some(file), Some(path)) = (license_file, license_path)
    {
        let text = match mirrored_license {
            Some(bytes) => bytes,
            None => input(recipe, file, fetcher, &[format!("{key_hex}.LICENSE")])?,
        };
        write_once(&path, &text, &file.sha256)?;
    }
    if !need_install {
        return Ok(installed);
    }
    let bytes = match mirrored_tlang {
        Some(bytes) => bytes,
        None => compile(recipe, fetcher)?,
    };
    let digest = sha256(&bytes);
    write_once(&installed, &bytes, &digest)?;
    Ok(installed)
}

fn compile(recipe: &Recipe, fetcher: &mut Fetcher<'_>) -> Result<Vec<u8>, StoreError> {
    let mut grammar = None;
    let mut scanner = None;
    let mut packs: Vec<(String, String)> = Vec::new();
    for file in &recipe.files {
        let mut text = || -> Result<String, StoreError> {
            String::from_utf8(input(recipe, file, fetcher, &[])?).map_err(|_| {
                StoreError::new(
                    StoreErrorKind::Fetch,
                    format!("{}: {} is not UTF-8 text", recipe.name, file.path),
                    "the recipe pins a binary file as text: fix the recipe",
                )
            })
        };
        match &file.role {
            Role::Grammar => grammar = Some(text()?),
            Role::Scanner => scanner = Some(text()?),
            Role::Query(pack) => packs.push((pack.clone(), text()?)),
            Role::License => {}
        }
    }
    let grammar = grammar.unwrap_or_default();
    let pairs: Vec<(&str, &str)> = packs.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
    let built = tensor_engine::recipe::build(&tensor_engine::recipe::Recipe {
        grammar_json: &grammar,
        scanner_json: scanner.as_deref(),
        abi: recipe.abi.and_then(std::num::NonZeroU16::new),
        version: recipe.version,
        query_packs: &pairs,
    })
    .map_err(|error| {
        StoreError::new(
            StoreErrorKind::Compile,
            format!("{}: {error}", recipe.name),
            "use the tensor-syntax version this recipe was written for",
        )
    })?;
    validate_language_bytes(recipe, &built).map_err(|(kind, reason)| {
        StoreError::new(
            kind,
            format!("{}: compiled language file failed validation: {reason}", recipe.name),
            "rebuild tensor-syntax from a clean workspace",
        )
    })?;
    Ok(built)
}

fn input(
    recipe: &Recipe,
    file: &File,
    fetcher: &mut Fetcher<'_>,
    alternates: &[String],
) -> Result<Vec<u8>, StoreError> {
    if !file.bundled {
        if let Some(bytes) = fetcher.prefetched(&file.sha256) {
            return Ok(bytes);
        }
        if let Some(bytes) = fetcher.mirrored(&file.sha256, alternates) {
            return Ok(bytes);
        }
        return fetcher.upstream(recipe, file);
    }
    let bytes = super::BUNDLED
        .iter()
        .find(|(name, path, _)| *name == recipe.name && *path == file.path)
        .map(|(_, _, bytes)| *bytes)
        .ok_or_else(|| {
            StoreError::new(
                StoreErrorKind::Fetch,
                format!(
                    "{}: bundled file @{} is not in this build",
                    recipe.name, file.path
                ),
                "rebuild tensor-syntax with the `add` feature from a complete package",
            )
        })?;
    if sha256(bytes) != file.sha256 {
        return Err(StoreError::new(
            StoreErrorKind::Digest,
            format!("{}: bundled file {} differs from its recipe line", recipe.name, file.path),
            "rerun scripts/generate-recipes.py so recipe and bundled file agree",
        ));
    }
    Ok(bytes.to_vec())
}
