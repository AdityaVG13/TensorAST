//! One recipe compiler: grammar data in, language-file bytes out.
//!
//! Every distributed language file is the output of [`build`] over the inputs a
//! recipe pins (grammar.json, optional scanner.json, source ABI/version, query
//! packs). The offline repository writer (`examples/dump.rs`) and the
//! `tensor-syntax` store installer both call it, so the same inputs give the
//! same bytes on every machine; a recipe's pinned output digest is checked
//! against those bytes by the caller. Nothing here is specific to a language.

use crate::compile::{CompileError, CompileLimits, CompileStats};
use crate::language::Language;
use std::num::NonZeroU16;
use std::time::Duration;

/// The inputs of one language file. Query pack order does not matter: packs
/// are attached in sorted name order.
#[derive(Clone, Copy, Debug)]
pub struct Recipe<'a> {
    /// Exact grammar.json text.
    pub grammar_json: &'a str,
    /// The language's scanner configuration (data), when it declares externals.
    pub scanner_json: Option<&'a str>,
    /// Declared source grammar ABI. When present it also replaces the version
    /// metadata with [`Self::version`] (absent means "no version").
    pub abi: Option<NonZeroU16>,
    /// Source grammar version `(major, minor, patch)`.
    pub version: Option<[u8; 3]>,
    /// `(pack name, query text)` pairs prepared into the file.
    pub query_packs: &'a [(&'a str, &'a str)],
}

/// Why a recipe produced no language file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecipeError {
    /// The grammar compiler refused (stage and grammar fact named).
    Compile(CompileError),
    /// A query pack does not compile against the grammar, or is listed twice.
    QueryPack {
        /// Pack name.
        name: String,
        /// Compiler diagnostic.
        detail: String,
    },
}

impl std::fmt::Display for RecipeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Compile(error) => write!(f, "compile refused: {error}"),
            Self::QueryPack { name, detail } => write!(f, "query pack {name}: {detail}"),
        }
    }
}

impl std::error::Error for RecipeError {}

/// Offline-build permission: eight times the public default charged work,
/// four times its table cells and allocation bytes, and 1800 s. Offline builds
/// legitimately charge more than an interactive compile (julia's LR
/// construction charges about 2.6e9 units); this is not a public-default claim.
#[must_use]
pub fn offline_limits() -> CompileLimits {
    let mut limits = CompileLimits::default();
    limits.max_duration = Duration::from_mins(30);
    limits.max_work = limits.max_work.saturating_mul(8);
    limits.max_stage_work = limits.max_stage_work.map(|w| w.saturating_mul(8));
    limits.max_table_cells = limits.max_table_cells.saturating_mul(4);
    limits.max_allocation_bytes = limits.max_allocation_bytes.saturating_mul(4);
    limits
}

/// Build the language-file bytes of `recipe` under [`offline_limits`].
///
/// # Errors
/// A compiler or query-pack refusal; no partial file is returned.
pub fn build(recipe: &Recipe<'_>) -> Result<Vec<u8>, RecipeError> {
    build_with_limits(recipe, offline_limits()).map(|(bytes, _)| bytes)
}

/// [`build`] under explicit limits, also returning the charged totals.
///
/// # Errors
/// A compiler or query-pack refusal.
pub fn build_with_limits(
    recipe: &Recipe<'_>,
    limits: CompileLimits,
) -> Result<(Vec<u8>, CompileStats), RecipeError> {
    let (language, stats) = compile(recipe, limits)?;
    Ok((language.to_bytes(), stats))
}

/// The in-memory language [`build_with_limits`] serializes.
///
/// # Errors
/// A compiler or query-pack refusal.
pub fn compile(
    recipe: &Recipe<'_>,
    limits: CompileLimits,
) -> Result<(Language, CompileStats), RecipeError> {
    let (mut language, stats) =
        crate::compile_grammar_json_with_limits(recipe.grammar_json, recipe.scanner_json, limits)
            .map_err(RecipeError::Compile)?;
    if let Some(abi) = recipe.abi {
        language.grammar_abi = Some(abi);
        language.metadata = recipe.version;
    } else if recipe.version.is_some() {
        language.metadata = recipe.version;
    }
    let mut packs = recipe.query_packs.to_vec();
    packs.sort_by(|a, b| a.0.cmp(b.0));
    if let Some(pair) = packs.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        return Err(RecipeError::QueryPack {
            name: pair[0].0.to_owned(),
            detail: "listed twice".to_owned(),
        });
    }
    for (name, text) in packs {
        language
            .add_query_pack(name, text)
            .map_err(|error| RecipeError::QueryPack {
                name: name.to_owned(),
                detail: error.to_string(),
            })?;
    }
    Ok((language, stats))
}
