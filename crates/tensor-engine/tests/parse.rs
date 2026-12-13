//! Frozen black-box observations, not snapshots of this engine.
//!
//! Each `G` below is the exact JSON used as `src/grammar.json` in
//! `/private/tmp/ta-e4-{shape,alias,boundary,extra,empty}`. Reproduction, in
//! each directory (CLI never read back as source):
//! `~/Downloads/ts-oracles/tree-sitter-macos-arm64-v0.25.10 generate src/grammar.json`
//! `~/Downloads/ts-oracles/tree-sitter-macos-arm64-v0.25.10 build -o probe.dylib`
//! `~/Downloads/ts-oracles/ta-oracle-new --library "$PWD/probe.dylib" e4_NAME --dump2 < sample.txt`
//! Repeated/UTF-8 root observations use `repeat.txt`/`unicode.txt` in `ta-e4-empty`.

#![cfg(feature = "compiler")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use crate::support::lang_cache;
pub(crate) use lang_cache::compile_grammar_json;
use tensor_engine::{control::RefusalKind, dump::dump2, parse::parse};

#[path = "parse/encoding.rs"]
mod encoding;
#[path = "parse/header_observation.rs"]
mod header_observation;
#[path = "parse/invocation.rs"]
mod invocation;
#[path = "parse/layout_recovery.rs"]
mod layout_recovery;
#[path = "parse/line_end.rs"]
mod line_end;
#[path = "parse/malformed_corpus.rs"]
mod malformed_corpus;
#[path = "parse/recovery_cases.rs"]
mod recovery_cases;
#[path = "parse/recovery_gates.rs"]
mod recovery_gates;
#[path = "parse/recovery_literals.rs"]
mod recovery_literals;
#[path = "parse/recovery_selection.rs"]
mod recovery_selection;
#[path = "parse/recovery_transfer.rs"]
mod recovery_transfer;
#[path = "parse/recovery_work.rs"]
mod recovery_work;
#[path = "parse/repeated_owner.rs"]
mod repeated_owner;
#[path = "parse/returns.rs"]
mod returns;
#[path = "parse/tree_shape.rs"]
mod tree_shape;

pub(crate) fn sha256_hex(text: &str) -> String {
    lang_cache::sha256_hex(text.as_bytes())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grammar {
    Bash,
    C,
    CSharp,
    Cpp,
    Css,
    Dart,
    Elixir,
    Go,
    GoV0_20_0,
    Haskell,
    Hcl,
    Html,
    Java,
    Javascript,
    JavascriptV0_20_1,
    Json,
    Julia,
    Kotlin,
    Lua,
    Moonbit,
    Ocaml,
    OcamlInterface,
    OcamlType,
    Perl,
    Php,
    Python,
    PythonV0_20_4,
    R,
    Ruby,
    Rust,
    Scala,
    Swift,
    Toml,
    Tsx,
    Typescript,
    TypescriptV0_20_3,
    Yaml,
    YamlV0_5_0,
    Zig,
}

impl Grammar {
    pub(crate) fn dir(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::C => "c",
            Self::CSharp => "c_sharp",
            Self::Cpp => "cpp",
            Self::Css => "css",
            Self::Dart => "dart",
            Self::Elixir => "elixir",
            Self::Go => "go",
            Self::GoV0_20_0 => "go/v0.20.0",
            Self::Haskell => "haskell",
            Self::Hcl => "hcl",
            Self::Html => "html",
            Self::Java => "java",
            Self::Javascript => "javascript",
            Self::JavascriptV0_20_1 => "javascript/v0.20.1",
            Self::Json => "json",
            Self::Julia => "julia",
            Self::Kotlin => "kotlin",
            Self::Lua => "lua",
            Self::Moonbit => "moonbit",
            Self::Ocaml => "ocaml/ocaml",
            Self::OcamlInterface => "ocaml/ocaml-interface",
            Self::OcamlType => "ocaml/ocaml_type",
            Self::Perl => "perl",
            Self::Php => "php",
            Self::Python => "python",
            Self::PythonV0_20_4 => "python/v0.20.4",
            Self::R => "r",
            Self::Ruby => "ruby",
            Self::Rust => "rust",
            Self::Scala => "scala",
            Self::Swift => "swift",
            Self::Toml => "toml",
            Self::Tsx => "tsx",
            Self::Typescript => "typescript",
            Self::TypescriptV0_20_3 => "typescript/v0.20.3",
            Self::Yaml => "yaml",
            Self::YamlV0_5_0 => "yaml/v0.5.0",
            Self::Zig => "zig",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "json" => Self::Json,
            "lua" => Self::Lua,
            "toml" => Self::Toml,
            "css" => Self::Css,
            "html" => Self::Html,
            "r" => Self::R,
            "rust" => Self::Rust,
            "elixir" => Self::Elixir,
            "julia" => Self::Julia,
            "zig" => Self::Zig,
            "python" => Self::Python,
            "python/v0.20.4" => Self::PythonV0_20_4,
            _ => return None,
        })
    }
}

pub(crate) fn cached_pair(
    grammar: Grammar,
) -> &'static (tensor_engine::Language, tensor_engine::Language) {
    use std::sync::{Arc, OnceLock};
    type Pair = Arc<(tensor_engine::Language, tensor_engine::Language)>;
    static SLOTS: [OnceLock<Pair>; 39] = [const { OnceLock::new() }; 39];
    SLOTS[grammar as usize]
        .get_or_init(|| {
            if grammar != Grammar::PythonV0_20_4 {
                return lang_cache::cached_repo_pair(grammar.dir());
            }
            let mut compiled = (*lang_cache::live_repo_compiled(grammar.dir())).clone();
            compiled.grammar_abi = std::num::NonZeroU16::new(14);
            let loaded = lang_cache::wire_twin(&compiled, &compiled.to_bytes());
            Arc::new((compiled, loaded))
        })
        .as_ref()
}

pub(crate) use lang_cache::compile_pair;

pub(crate) fn cached_language(grammar: Grammar) -> &'static tensor_engine::Language {
    &cached_pair(grammar).0
}

pub(crate) fn assert_pair_dumps_mapped(
    compiled: &tensor_engine::Language,
    loaded: &tensor_engine::Language,
    cases: &[(&str, &str)],
    mut map_dump: impl FnMut(&str, String) -> String,
) {
    for language in [compiled, loaded] {
        for &(source, expected) in cases {
            let dump = map_dump(source, dump2(&parse(language, source.as_bytes())));
            let digest = sha256_hex(&dump);
            assert_eq!(digest, expected, "{source:?}\n{dump}");
        }
    }
}

pub(crate) fn assert_pair_dumps(
    compiled: &tensor_engine::Language,
    loaded: &tensor_engine::Language,
    cases: &[(&str, &str)],
) {
    lang_cache::assert_pair_dump_digests(&[compiled, loaded], cases, "parse");
}

pub(crate) fn assert_cached_dumps(grammar: Grammar, cases: &[(&str, &str)]) {
    let (compiled, loaded) = cached_pair(grammar);
    assert_pair_dumps(compiled, loaded, cases);
}
