//! grammar.json -> [`Language`]: the whole compiler pipeline in one place.

use crate::grammar::Generator;
use crate::language::Language;

mod assemble;
pub mod control;
pub(crate) mod partition;
pub use assemble::assemble;
pub use control::{CompileLimits, CompileStats, StageUsage};

/// Resource refusal is not evidence that a grammar fact is unsupported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileErrorKind {
    /// An invalid or currently unsupported grammar fact.
    Unsupported,
    /// Explicit compiler resource permission was exhausted.
    Resource,
}

/// A structured compile refusal: the stage that refused and the exact grammar
/// fact it could not represent. Never a silent omission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileError {
    /// Distinguishes unsupported grammar facts from exhausted resources.
    pub kind: CompileErrorKind,
    /// Pipeline stage that refused (`load`, `prepare`, `vocab`, `lr`, ...).
    pub stage: &'static str,
    /// The grammar fact that could not be represented, with names.
    pub detail: String,
}

pub(crate) type CompileResult<T> = Result<T, CompileError>;

type JsonFields = serde_json::Map<String, serde_json::Value>;
type RawFields<'a, const N: usize> = [Option<&'a serde_json::value::RawValue>; N];

/// Keep declaration tables in source order without changing the host's JSON map type.
/// Ordinary properties are decoded by name; selected tables retain their original JSON.
pub(crate) fn split_json_object<'a, const N: usize>(
    text: &'a str,
    tables: [&str; N],
) -> serde_json::Result<(JsonFields, RawFields<'a, N>)> {
    let mut source: std::collections::BTreeMap<String, &serde_json::value::RawValue> =
        serde_json::from_str(text)?;
    let raw = tables.map(|name| source.remove(name));
    let fields = source
        .into_iter()
        .map(|(name, raw)| Ok((name, serde_json::from_str(raw.get())?)))
        .collect::<serde_json::Result<_>>()?;
    Ok((fields, raw))
}

pub(crate) fn ordered_members(
    raw: &serde_json::value::RawValue,
) -> serde_json::Result<indexmap::IndexMap<String, serde_json::Value>> {
    serde_json::from_str(raw.get())
}

impl CompileError {
    /// Build a refusal for `stage`.
    pub fn new(stage: &'static str, detail: impl Into<String>) -> Self {
        Self {
            kind: CompileErrorKind::Unsupported,
            stage,
            detail: detail.into(),
        }
    }

    pub(crate) fn resource(stage: &'static str, limit: &str) -> Self {
        Self {
            kind: CompileErrorKind::Resource,
            stage,
            detail: format!("compilation resource budget exhausted: {limit}"),
        }
    }
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.stage, self.detail)
    }
}

impl std::error::Error for CompileError {}

/// Compile with one invocation's limits and return its charged resource totals.
///
/// # Errors
/// A named semantic or resource refusal; no partial language is returned.
pub fn compile_grammar_json_with_limits(
    grammar: &str,
    scanner: Option<&str>,
    limits: CompileLimits,
) -> Result<(Language, CompileStats), CompileError> {
    compile_target(grammar, scanner, limits, None)
}

impl Generator {
    /// Compile with this target's generator conventions instead of the ones
    /// inferred from `$schema` and `reserved`. The source digest still
    /// identifies the unmodified bytes.
    ///
    /// # Errors
    /// A semantic or resource refusal, as for [`compile_grammar_json_with_limits`].
    pub fn compile(
        self,
        grammar: &str,
        scanner: Option<&str>,
        limits: CompileLimits,
    ) -> Result<(Language, CompileStats), CompileError> {
        compile_target(grammar, scanner, limits, Some(self))
    }

    /// Inspect the vocabulary that [`Self::compile`] would use.
    ///
    /// # Errors
    /// A load, preparation or vocabulary refusal.
    pub fn vocabulary_of(self, grammar: &str) -> Result<crate::vocab::Vocab, CompileError> {
        vocabulary(grammar, Some(self), &control::Budget::default()).map(|(_, vocab)| vocab)
    }
}

fn compile_target(
    grammar: &str,
    scanner: Option<&str>,
    limits: CompileLimits,
    target: Option<Generator>,
) -> Result<(Language, CompileStats), CompileError> {
    let budget = control::Budget::new(limits);
    budget.input_bound(
        "load",
        grammar.len().checked_add(scanner.map_or(0, str::len)),
    )?;
    let result = compile_with_budget(grammar, scanner, target, &budget);
    // Optional sufficient proofs may catch unsupported facts, but they may not
    // hide a resource refusal or publish a result after the caller's deadline.
    budget.check("assemble")?;
    let language = result?;
    budget.alloc("assemble", control::STAGES.len(), size_of::<StageUsage>())?;
    Ok((language, budget.stats()))
}

/// Obtain the caller-observable vocabulary without building parser or scanner
/// tables. This keeps vocabulary inspection available even when a later stage
/// refuses a grammar.
///
/// # Errors
/// A load, preparation or vocabulary refusal, named by stage and grammar fact.
pub fn vocabulary_of(grammar_json: &str) -> Result<crate::vocab::Vocab, CompileError> {
    vocabulary(grammar_json, None, &control::Budget::default()).map(|(_, vocab)| vocab)
}

/// The pipeline prefix every later stage reads: load, prepare, number.
fn vocabulary(
    grammar: &str,
    target: Option<Generator>,
    budget: &control::Budget,
) -> Result<(crate::grammar::PreparedGrammar, crate::vocab::Vocab), CompileError> {
    let mut input = crate::grammar::load::from_json(grammar, budget)?;
    if let Some(generator) = target {
        input.generator = generator;
    }
    let prepared = crate::grammar::prepare::prepare(&input, budget)?;
    let vocab = crate::vocab::number(&prepared, budget)?;
    Ok((prepared, vocab))
}

/// Compile a grammar description. `scanner` is the optional per-language
/// scanner configuration (data, see [`crate::scan`]) for grammars that
/// declare externals.
///
/// # Errors
/// Any stage refusal, named by stage and grammar fact.
pub fn compile_grammar_json(
    grammar: &str,
    scanner: Option<&str>,
) -> Result<Language, CompileError> {
    compile_grammar_json_with_limits(grammar, scanner, CompileLimits::default())
        .map(|(language, _)| language)
}

/// Compile a grammar with a reduced `UnifiedDfa` per-partition `MAX_STATES` cap
/// (used by partitioned-mask fallback tests).
///
/// # Errors
/// Any stage refusal, named by stage and grammar fact.
#[doc(hidden)]
pub fn compile_grammar_json_with_unified_max_states(
    grammar: &str,
    scanner: Option<&str>,
    max_states: usize,
) -> Result<Language, CompileError> {
    let budget = control::Budget::default();
    budget.input_bound(
        "load",
        grammar.len().checked_add(scanner.map_or(0, str::len)),
    )?;
    let (prepared, vocab) = vocabulary(grammar, None, &budget)?;
    let (automaton, deferred) = crate::resolve::build_with_vocab(&prepared, &vocab, &budget)?;
    let scanner = crate::scan::configure(&prepared, &vocab, scanner, &budget)?;
    let lex = crate::lexgen::build_with_unified_max_states(
        &prepared,
        &automaton,
        &vocab,
        Some(&scanner),
        Some(&deferred),
        max_states,
        &budget,
    )?;
    budget.work("assemble", grammar.len())?;
    let digest = crate::sha256::sha256(grammar.as_bytes());
    assemble(
        &prepared, vocab, &automaton, lex, scanner, deferred, digest, &budget,
    )
}

fn compile_with_budget(
    grammar: &str,
    scanner: Option<&str>,
    target: Option<Generator>,
    budget: &control::Budget,
) -> Result<Language, CompileError> {
    let (prepared, vocab) = vocabulary(grammar, target, budget)?;
    let (automaton, deferred) = crate::resolve::build_with_vocab(&prepared, &vocab, budget)?;
    let scanner = crate::scan::configure(&prepared, &vocab, scanner, budget)?;
    let lex = crate::lexgen::build(
        &prepared,
        &automaton,
        &vocab,
        Some(&scanner),
        Some(&deferred),
        budget,
    )?;
    budget.work("assemble", grammar.len())?;
    let digest = crate::sha256::sha256(grammar.as_bytes());
    assemble(
        &prepared, vocab, &automaton, lex, scanner, deferred, digest, budget,
    )
}
