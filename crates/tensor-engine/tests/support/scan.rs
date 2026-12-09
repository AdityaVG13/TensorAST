//! Shared helpers for the scanner tests (`scan.rs`, `scan_eof.rs`, `scan_heredoc.rs`).
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use super::lang_cache;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tensor_engine::compile::control::Budget;
use tensor_engine::grammar::{External, PreparedGrammar, Sym, Visibility};
use tensor_engine::lexer::Token;
use tensor_engine::scan::{configure, scan as scan_with, PositionOrigin, ScanState, ScannerConfig};
use tensor_engine::vocab::Vocab;
use tensor_engine::Language;

pub use lang_cache::compile_grammar_json;

pub fn compile_pair(grammar_json: &str, scanner_json: Option<&str>) -> (Language, Language) {
    lang_cache::compile_pair(grammar_json, scanner_json)
}

pub fn assert_pair_dump_digests(langs: &[&Language], cases: &[(&str, &str)], label: &str) {
    lang_cache::assert_pair_dump_digests(langs, cases, label);
}

pub fn assert_pair_dumps_and_controlled(langs: &[&Language], cases: &[(&[u8], &str)], label: &str) {
    lang_cache::assert_pair_dumps_and_controlled(langs, cases, label);
}

type ScannerBundle = (PreparedGrammar, Vocab, ScannerConfig);

type ScannerSlot = Arc<OnceLock<Arc<ScannerBundle>>>;
static SCANNERS: OnceLock<Mutex<HashMap<String, ScannerSlot>>> = OnceLock::new();

/// Scan at the default origin without a caller budget.
pub fn scan(
    config: &ScannerConfig,
    state: &mut ScanState,
    valid: &[bool],
    src: &[u8],
    pos: u32,
) -> Option<Token> {
    scan_with(
        config,
        state,
        valid,
        src,
        pos,
        PositionOrigin::default(),
        None,
    )
}

/// Read `(grammar_json, scanner_json)` for `grammars/<name>`.
pub fn fixtures(name: &str) -> (String, String) {
    lang_cache::with_repo_scanner(name, |grammar, scanner| (grammar.to_owned(), scanner.to_owned()))
}

/// Return a cached `(compiled, loaded)` language pair for `grammars/<name>`.
pub fn language_pair(name: &str) -> Arc<(Language, Language)> {
    lang_cache::with_repo_scanner(name, |_, _| lang_cache::cached_repo_pair(name))
}

/// Parse `source` with both compiled and roundtripped `Language`s, asserting identical `dump2`.
pub fn dump_pair(pair: &(Language, Language), source: &[u8]) -> String {
    let fresh = tensor_engine::dump::dump2(&tensor_engine::parse::parse(&pair.0, source));
    let decoded = tensor_engine::dump::dump2(&tensor_engine::parse::parse(&pair.1, source));
    assert_eq!(decoded, fresh, "loaded language must match compiled");
    fresh
}

/// Assert exact `dump2` output for every `(source, expected)` across compiled and loaded `Language`s.
pub fn assert_pair_dumps(label: &str, pair: &(Language, Language), cases: &[(&[u8], &str)]) {
    for &(source, expected) in cases {
        assert_eq!(
            dump_pair(pair, source),
            expected,
            "{label}: {:?}",
            String::from_utf8_lossy(source)
        );
    }
}

/// Prepare and configure a scanner directly from inline grammar and scanner JSON strings.
pub fn scanner_from_str(grammar_json: &str, scanner_json: &str) -> ScannerBundle {
    let budget = Budget::default();
    let input = tensor_engine::grammar::load::from_json(grammar_json, &budget).unwrap();
    let grammar = tensor_engine::grammar::prepare::prepare(&input, &budget).unwrap();
    let vocab = tensor_engine::vocab::number(&grammar, &budget).unwrap();
    let config = configure(&grammar, &vocab, Some(scanner_json), &budget).unwrap();
    (grammar, vocab, config)
}

/// Compile (via cache) and parse `source` with `grammars/<name>`, returning `dump2`.
pub fn dump(name: &str, source: &[u8]) -> String {
    let pair = language_pair(name);
    tensor_engine::dump::dump2(&tensor_engine::parse::parse(&pair.0, source))
}

/// Return an independently owned scanner bundle for callers that need one.
pub fn scanner(name: &str) -> ScannerBundle {
    shared_scanner(name).as_ref().clone()
}

/// Share fixture preparation without holding the registry lock during compilation.
pub fn shared_scanner(name: &str) -> Arc<ScannerBundle> {
    let slot = {
        let mut scanners = SCANNERS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(scanners.entry(name.to_owned()).or_default())
    };
    Arc::clone(slot.get_or_init(|| {
        Arc::new(lang_cache::with_repo_scanner(name, scanner_from_str))
    }))
}

/// Build an external-token validity mask enabling exactly `names`.
pub fn valid(grammar: &PreparedGrammar, names: &[&str]) -> Vec<bool> {
    grammar
        .externals
        .iter()
        .map(|e| names.contains(&&*e.name))
        .collect()
}

/// A one-external grammar whose only external is `payload`.
pub fn single(scanner_json: &str) -> ScannerConfig {
    named(scanner_json, &["payload"])
}

/// A grammar carrying exactly `names` as externals, configured by `scanner_json`.
pub fn named(scanner_json: &str, names: &[&str]) -> ScannerConfig {
    let grammar = PreparedGrammar {
        externals: names
            .iter()
            .map(|name| External {
                name: (*name).into(),
                visibility: Visibility::Named,
                internal: None,
            })
            .collect(),
        ..PreparedGrammar::default()
    };
    let mut vocab = Vocab::default();
    for index in 0..u16::try_from(names.len()).expect("external count fits u16") {
        vocab.ids.insert(Sym::external(index), 41 + index);
    }
    configure(&grammar, &vocab, Some(scanner_json), &Budget::default()).unwrap()
}
