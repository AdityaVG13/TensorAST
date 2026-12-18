//! The shipped roster: selection keys per language, generated from
//! `crates/tensor-syntax/catalog.tsv` by `build.rs`. A roster entry carries no
//! syntax; parsing uses the embedded language file of the same name, compiled
//! from `grammars/<grammar>/grammar.json` (+ `scanner.json`). Selection itself
//! is [`super::LanguageBundle`]'s.

/// Selection keys of one shipped language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageSpec {
    /// Canonical name, equal to the embedded language file name (`"rust"`).
    pub name: &'static str,
    /// Grammar directory under `grammars/`.
    pub grammar: &'static str,
    /// File suffixes without the leading dot.
    pub extensions: &'static [&'static str],
    /// Exact basenames.
    pub filenames: &'static [&'static str],
    /// Interpreter names recognized on a `#!` line.
    pub interpreters: &'static [&'static str],
    /// Leading text (after whitespace) that selects this language when the
    /// source has no `#!` line.
    pub openers: &'static [&'static str],
}

include!(concat!(env!("OUT_DIR"), "/catalog_roster.rs"));
