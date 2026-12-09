//! `TensorAST` universal syntax engine.
//!
//! One compiler turns a grammar description (`grammar.json`, specification
//! data) into a [`Language`]; one runtime parses every language from it.
//! Nothing in this crate is specific to a language: adding a language costs
//! zero lines of code. Architecture laws and contract:
//! `docs/architecture/README.md` and `crates/tensor-engine/CONTRACT.md`.
//!
//! Pipeline (compiler feature): `grammar::load` -> `grammar::prepare` ->
//! `vocab::number` -> `lr::build` -> `resolve::resolve` -> `scan::configure`
//! -> `lexgen::build` -> `compile::assemble`. Runtime: [`parse::parse`]
//! drives [`table::ParseTable`] with [`lexer::next_token`] and
//! [`scan::scan`], building a [`tree::Tree`]; [`dump::dump2`] renders the
//! complete TSDUMP/2 parity form.

#![forbid(unsafe_code)]

#[cfg(feature = "compiler")]
pub mod compile;
#[cfg(feature = "compiler")]
pub mod grammar;
#[cfg(feature = "compiler")]
pub mod lexgen;
#[cfg(feature = "compiler")]
pub mod lr;
#[cfg(feature = "compiler")]
pub mod recipe;
#[cfg(feature = "compiler")]
pub mod resolve;
#[cfg(feature = "compiler")]
pub mod vocab;

pub mod control;
pub mod crucible;
pub mod kernel;
pub mod dump;
pub(crate) mod derived;
pub(crate) mod fasthash;
pub mod langfile;
pub mod language;
pub mod lexer;
pub mod parse;
pub mod query;
pub mod scan;
/// Shared SHA-256 re-exported from `tensor-digest`.
pub use tensor_digest as sha256;
pub mod states;
pub mod table;
pub mod tree;

/// True when `byte` is a UTF-8 continuation byte (`10xxxxxx`).
#[inline]
pub(crate) const fn is_utf8_continuation(byte: u8) -> bool {
    (byte & 0xc0) == 0x80
}

#[cfg(feature = "compiler")]
pub use compile::{
    CompileError, CompileErrorKind, CompileLimits, CompileStats, compile_grammar_json,
    compile_grammar_json_with_limits,
};
pub use langfile::LangFileError;
/// Language-file wire-format version; distributed stores are keyed by it.
pub use langfile::VERSION as LANGFILE_VERSION;
pub use language::{FieldId, Language, Steps, SymbolId};
pub use tree::{NodeRef, Tree};
