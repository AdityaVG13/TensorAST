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

fn skip_json_ws(mut text: &str) -> &str {
    while let Some(first) = text.as_bytes().first() {
        if matches!(first, b' ' | b'\t' | b'\r' | b'\n') {
            text = &text[1..];
        } else {
            break;
        }
    }
    text
}

fn map_decode_error(text: &str) -> serde_json::Error {
    match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(text) {
        Err(error) => error,
        Ok(_) => serde_json::Error::io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid JSON object",
        )),
    }
}

/// Decode a JSON object's members in source order without `indexmap`.
/// Duplicate keys overwrite their value in place at the first-seen position.
pub(crate) fn ordered_members(
    raw: &serde_json::value::RawValue,
) -> serde_json::Result<Vec<(String, serde_json::Value)>> {
    ordered_members_str(raw.get())
}

fn ordered_members_str(text: &str) -> serde_json::Result<Vec<(String, serde_json::Value)>> {
    let Some(after_open) = skip_json_ws(text).strip_prefix('{') else {
        return Err(map_decode_error(text));
    };
    let mut rest = skip_json_ws(after_open);
    if let Some(after_close) = rest.strip_prefix('}') {
        return if skip_json_ws(after_close).is_empty() {
            Ok(Vec::new())
        } else {
            Err(map_decode_error(text))
        };
    }

    let mut entries: Vec<(String, serde_json::Value)> = Vec::new();
    let mut positions: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    loop {
        if !rest.starts_with('"') {
            return Err(map_decode_error(text));
        }
        let mut key_stream = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let key = match key_stream.next() {
            Some(Ok(key)) => key,
            Some(Err(error)) => return Err(error),
            None => return Err(map_decode_error(text)),
        };
        rest = skip_json_ws(&rest[key_stream.byte_offset()..]);
        let Some(after_colon) = rest.strip_prefix(':') else {
            return Err(map_decode_error(text));
        };
        rest = skip_json_ws(after_colon);

        let mut value_stream =
            serde_json::Deserializer::from_str(rest).into_iter::<serde_json::Value>();
        let value = match value_stream.next() {
            Some(Ok(value)) => value,
            Some(Err(error)) => return Err(error),
            None => return Err(map_decode_error(text)),
        };
        rest = skip_json_ws(&rest[value_stream.byte_offset()..]);

        if let Some(&index) = positions.get(&key) {
            entries[index].1 = value;
        } else {
            let index = entries.len();
            positions.insert(key.clone(), index);
            entries.push((key, value));
        }

        if let Some(after_comma) = rest.strip_prefix(',') {
            rest = skip_json_ws(after_comma);
        } else if let Some(after_close) = rest.strip_prefix('}') {
            return if skip_json_ws(after_close).is_empty() {
                Ok(entries)
            } else {
                Err(map_decode_error(text))
            };
        } else {
            return Err(map_decode_error(text));
        }
    }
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

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::{ordered_members, ordered_members_str};
    use serde_json::value::RawValue;

    fn raw(json: &str) -> Box<RawValue> {
        RawValue::from_string(json.to_owned()).expect("valid raw json")
    }

    #[test]
    fn ordered_members_preserves_source_order_and_overwrites_duplicates_in_place() {
        let input = raw(
            r#" { "zebra": 1, "alpha": [true, null, -2.5e1], "middle": {"k": "v"}, "zebra": "replaced", "esc\"key": "\u0041" } "#,
        );
        let members = ordered_members(&input).expect("valid object");
        let keys: Vec<&str> = members.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["zebra", "alpha", "middle", "esc\"key"]);
        assert_eq!(members[0].1, serde_json::json!("replaced"));
        assert_eq!(members[1].1, serde_json::json!([true, null, -25.0]));
        assert_eq!(members[2].1, serde_json::json!({"k": "v"}));
        assert_eq!(members[3].1, serde_json::json!("A"));
    }

    #[test]
    fn ordered_members_handles_empty_object() {
        assert_eq!(ordered_members(&raw("{}")).expect("empty"), Vec::new());
        assert_eq!(
            ordered_members(&raw(" \t\r\n{\n\t}\r\n ")).expect("ws"),
            Vec::new()
        );
    }

    #[test]
    fn ordered_members_rejects_non_objects_and_malformed_json() {
        for bad in [
            "[]",
            "123",
            "\"str\"",
            "true",
            "null",
            "{\"a\": 1,}",
            "{\"a\" 1}",
            "{\"a\": 1} extra",
            "{\"a\":}",
            "{",
            "{} extra",
        ] {
            assert!(
                ordered_members_str(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }
}
