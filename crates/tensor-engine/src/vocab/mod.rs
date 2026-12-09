//! Caller-observable vocabulary: symbol ids, names, flags, canonical public
//! ids, grammar visibility and field ids.

mod numbering;

pub use numbering::number;

use crate::grammar::Sym;
use crate::language::{FieldId, SymbolId, SymbolInfo};
use std::collections::HashMap;

/// Public numbering of every symbol and field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Vocab {
    /// Public symbol table; index is the observable symbol id.
    pub symbols: Vec<SymbolInfo>,
    /// Internal symbol -> public id.
    pub ids: HashMap<Sym, SymbolId>,
    /// Alias (name, named) -> public id.
    pub alias_ids: HashMap<(Box<str>, bool), SymbolId>,
    /// Field names; index is the observable field id, index 0 is unused.
    pub fields: Vec<Box<str>>,
    /// Canonical public id of every symbol id (see [`crate::Language::public_symbol`]).
    pub public_symbols: Vec<SymbolId>,
    /// Kind-name lookup identities prepared from original declarations.
    pub lookup_symbols: Vec<SymbolId>,
    /// Visibility of every symbol id before canonical alias substitution.
    pub grammar_visible: Vec<bool>,
}

impl Vocab {
    /// Public id of an internal symbol.
    #[must_use]
    pub fn id(&self, sym: Sym) -> Option<SymbolId> {
        self.ids.get(&sym).copied()
    }

    /// Public id of a field name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<FieldId> {
        crate::language::field_id(&self.fields, name)
    }
}
