//! Compiled regular-expression representation shared between token/scanner
//! compilation and runtime query text predicates.

use super::LexTables;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Assertion {
    Any,
    Text,
    Line,
    LineCRLF,
}

#[derive(Clone, Debug)]
pub(crate) struct RegexBranch {
    pub(crate) start: u32,
    pub(crate) begin: Assertion,
    pub(crate) end: Assertion,
}

/// A compiled regular expression evaluated against captured node text.
#[derive(Clone, Debug)]
pub struct Regex {
    pub(crate) tables: LexTables,
    pub(crate) branches: Vec<RegexBranch>,
}
