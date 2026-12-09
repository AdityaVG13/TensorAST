//! The shipped roster: selection keys per language, expanded from
//! [`catalog!`](super::catalog). A roster entry carries no syntax; parsing uses
//! the embedded language file of the same name, compiled from
//! `grammars/<grammar>/grammar.json` (+ `scanner.json`). Selection itself is
//! [`super::LanguageBundle`]'s.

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

macro_rules! roster {
    ($($id:ident $name:literal $grammar:literal [$($ext:literal)*] [$($file:literal)*] [$($interp:literal)*] [$($open:literal)*];)*) => {
        $(
            #[doc = concat!("Roster entry `", $name, "`.")]
            pub static $id: LanguageSpec = LanguageSpec {
                name: $name,
                grammar: $grammar,
                extensions: &[$($ext),*],
                filenames: &[$($file),*],
                interpreters: &[$($interp),*],
                openers: &[$($open),*],
            };
        )*
        /// Every shipped language: 26 programming-language families (TypeScript
        /// ships `typescript` and `tsx`; OCaml its three grammars), five formats,
        /// and the six older-schema B pins (selected by name only).
        pub static SPECS: &[&LanguageSpec] = &[$(&$id),*];
    };
}

catalog!(roster);
