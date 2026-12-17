//! The compiled language file: vocabulary, parse table, lexer, scanner
//! configuration and deferred-decision tables for one grammar. Everything the
//! runtime needs; nothing here is specific to a language.

use crate::lexer::LexTables;
use crate::parse::deferred::DeferredTables;
use crate::scan::ScannerConfig;
use crate::table::ParseTable;

/// Caller-observable symbol id (index into [`Language::symbols`]).
pub type SymbolId = u16;
/// Caller-observable field id; `0` means "no field".
pub type FieldId = u16;

/// Symbol `0`: end of input.
pub const END: SymbolId = 0;
/// The caller-observable kind id of `ERROR` nodes.
pub const ERROR: SymbolId = u16::MAX;
/// Size of every u16 id space a language stores (symbols, fields, tokens,
/// variables, modes): the compiler refuses and the language-file reader rejects
/// anything larger.
pub const MAX_IDS: usize = 1 << 16;

/// Field id of `name` in a field table whose slot 0 is unused.
pub(crate) fn field_id(fields: &[Box<str>], name: &str) -> Option<FieldId> {
    fields
        .iter()
        .skip(1)
        .position(|f| &**f == name)
        .and_then(|i| FieldId::try_from(i + 1).ok())
}

/// What a symbol is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymbolRole {
    /// End of input.
    End,
    /// Lexical token.
    Terminal,
    /// External token.
    External,
    /// Grammar rule.
    NonTerminal,
    /// Compiler-generated helper.
    Auxiliary,
    /// Alias-only name.
    Alias,
}

impl SymbolRole {
    pub(crate) const fn to_byte(self) -> u8 {
        match self {
            Self::End => 0,
            Self::Terminal => 1,
            Self::External => 2,
            Self::NonTerminal => 3,
            Self::Auxiliary => 4,
            Self::Alias => 5,
        }
    }

    pub(crate) const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::End),
            1 => Some(Self::Terminal),
            2 => Some(Self::External),
            3 => Some(Self::NonTerminal),
            4 => Some(Self::Auxiliary),
            5 => Some(Self::Alias),
            _ => None,
        }
    }
}

/// One entry of the public symbol table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolInfo {
    /// Kind name.
    pub name: Box<str>,
    /// Named node.
    pub named: bool,
    /// Visible in the public tree.
    pub visible: bool,
    /// Declared supertype.
    pub supertype: bool,
    /// Symbol role.
    pub role: SymbolRole,
}

/// Per-child data of a production.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChildInfo {
    /// Public alias symbol applied to this child.
    pub alias: Option<SymbolId>,
    /// Field on this child (0 = none).
    pub field: FieldId,
}

/// Inline width of [`Steps`]: most productions have at most this many steps.
const INLINE_STEPS: usize = 6;

/// The per-step array of one production: inline up to [`INLINE_STEPS`]
/// entries, boxed beyond. Loading a language then allocates only for long
/// productions instead of two boxes per production (scala: ~5k productions,
/// most of a language-file load and its drop). Dereferences to the slice;
/// equality and hashing are by content.
#[derive(Clone)]
pub struct Steps<T: Copy + Default>(StepsRepr<T>);

#[derive(Clone)]
enum StepsRepr<T: Copy + Default> {
    Inline(u8, [T; INLINE_STEPS]),
    Boxed(Box<[T]>),
    /// `len` steps from `start` of an arena shared by every long production of
    /// one loaded language: one allocation per language instead of one per
    /// long production (moonbit: ~70% of productions exceed the inline width).
    /// Same size as `Inline`, so `ProductionInfo` does not grow.
    Shared(std::sync::Arc<Vec<T>>, u32, u16),
}

impl<T: Copy + Default> Steps<T> {
    /// Longest step count stored inline.
    pub(crate) const INLINE: usize = INLINE_STEPS;

    /// Steps from a slice.
    pub(crate) fn from_slice(values: &[T]) -> Self {
        if values.len() <= INLINE_STEPS {
            let mut inline = [T::default(); INLINE_STEPS];
            inline[..values.len()].copy_from_slice(values);
            Self(StepsRepr::Inline(
                u8::try_from(values.len()).unwrap_or(0),
                inline,
            ))
        } else {
            Self(StepsRepr::Boxed(values.into()))
        }
    }

    /// The first `len <= INLINE` entries of a window of exactly `INLINE`.
    #[inline]
    pub(crate) fn from_window(window: &[T], len: usize) -> Self {
        let mut inline = [T::default(); INLINE_STEPS];
        // Entries past `len` are unobservable: every view is `[..len]`.
        inline.copy_from_slice(window);
        Self(StepsRepr::Inline(u8::try_from(len).unwrap_or(0), inline))
    }

    /// Steps `start..start + len` of a shared arena; the caller proved the
    /// range lies inside it.
    pub(crate) fn shared(arena: &std::sync::Arc<Vec<T>>, start: usize, len: usize) -> Self {
        debug_assert!(start + len <= arena.len());
        Self(StepsRepr::Shared(
            arena.clone(),
            u32::try_from(start).unwrap_or(u32::MAX),
            u16::try_from(len).unwrap_or(u16::MAX),
        ))
    }
}

impl<T: Copy + Default> std::ops::Deref for Steps<T> {
    type Target = [T];
    #[inline]
    fn deref(&self) -> &[T] {
        match &self.0 {
            StepsRepr::Inline(len, values) => &values[..usize::from(*len)],
            StepsRepr::Boxed(values) => values,
            StepsRepr::Shared(arena, start, len) => {
                let start = *start as usize;
                &arena[start..start + usize::from(*len)]
            }
        }
    }
}

impl<T: Copy + Default> Default for Steps<T> {
    fn default() -> Self {
        Self::from_slice(&[])
    }
}

impl<T: Copy + Default> From<Vec<T>> for Steps<T> {
    fn from(values: Vec<T>) -> Self {
        if values.len() <= INLINE_STEPS {
            Self::from_slice(&values)
        } else {
            Self(StepsRepr::Boxed(values.into_boxed_slice()))
        }
    }
}

impl<T: Copy + Default + PartialEq> PartialEq for Steps<T> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Copy + Default + Eq> Eq for Steps<T> {}

impl<T: Copy + Default + std::hash::Hash> std::hash::Hash for Steps<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: Copy + Default + std::fmt::Debug> std::fmt::Debug for Steps<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl<'a, T: Copy + Default> IntoIterator for &'a Steps<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Runtime data of one production.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProductionInfo {
    /// Produced symbol.
    pub lhs: SymbolId,
    /// Dynamic precedence.
    pub dynamic_precedence: i32,
    /// One entry per production step.
    pub children: Steps<ChildInfo>,
    /// Grammar symbol at each production step, before aliases.
    pub rhs: Steps<SymbolId>,
}

impl ProductionInfo {
    /// Whether step `index` keeps its grammar symbol's node: no field, and no
    /// alias other than a simple one that keeps the child's own symbol id.
    /// The reference eliminates a hidden unit reduction over such a step even
    /// when aliased (`corpora/engine-recovery-v1/unit-alias.json`).
    #[must_use]
    pub fn plain_step(&self, index: usize) -> bool {
        self.children.get(index).is_some_and(|child| {
            child.field == 0
                && child
                    .alias
                    .is_none_or(|alias| self.rhs.get(index) == Some(&alias))
        })
    }
}

/// A compiled language.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Language {
    /// Grammar name.
    pub name: Box<str>,
    /// SHA-256 of the exact source grammar.json bytes; zero for manually assembled languages.
    pub grammar_digest: [u8; 32],
    /// Source grammar version, independent of its enclosing package version.
    pub metadata: Option<[u8; 3]>,
    /// Declared source grammar generation ABI; absent uses the current authoring ABI.
    pub grammar_abi: Option<std::num::NonZeroU16>,
    /// Public symbol table.
    pub symbols: Vec<SymbolInfo>,
    /// Field names; index 0 unused.
    pub fields: Vec<Box<str>>,
    /// Supertype symbols, by kind name.
    pub supertypes: Vec<SymbolId>,
    /// Ordered subtypes per supertype, parallel to [`Language::supertypes`].
    /// Compiled from the grammar's alternatives (alias spellings first, then the
    /// named kinds by name); empty means no table was compiled.
    pub subtypes: Vec<Vec<SymbolId>>,
    /// Canonical public aliases; empty means identity for manually assembled data.
    #[doc(hidden)]
    pub public_symbols: Vec<SymbolId>,
    /// Kind-name lookup identities, separate from node canonical identities.
    #[doc(hidden)]
    pub lookup_symbols: Vec<SymbolId>,
    /// Visibility before canonical alias substitution; empty uses symbol metadata.
    #[doc(hidden)]
    pub grammar_visible: Vec<bool>,
    /// Productions referenced by reduce actions.
    pub productions: Vec<ProductionInfo>,
    /// Stable grammar-state observations, not execution indices.
    pub public_states: crate::states::PublicStates,
    /// Parse table.
    pub table: ParseTable,
    /// Lexer tables.
    pub lexer: LexTables,
    /// External scanner configuration.
    pub scanner: ScannerConfig,
    /// Deferred-decision tables for declared conflicts.
    pub deferred: DeferredTables,
    /// Prepared query packs (`highlights`, `tags`, ...) the language file carries.
    pub queries: crate::langfile::QueryPacks,
    /// Runtime facts derived from this language on first use.
    #[doc(hidden)]
    pub derived: Derived,
}

/// Facts derived from the other fields on first use: recovery shapes, built on
/// the first syntax error in O(productions + symbols), and the reuse table
/// facts (an O(states x cells) sweep), built on the first incremental reparse
/// instead of on every one. They are a pure function of the other fields:
/// clones start empty and comparisons ignore them.
#[derive(Default)]
pub struct Derived(
    pub(crate) std::sync::OnceLock<crate::parse::Shapes>,
    /// Reuse table facts: any entry-frame extra shift, deferred-cell terminals.
    pub(crate) std::sync::OnceLock<(bool, Vec<bool>)>,
    pub(crate) std::sync::OnceLock<RecoveryFacts>,
    pub(crate) std::sync::OnceLock<crate::parse::recovery::RecoveryIndex>,
    pub(crate) std::sync::OnceLock<Box<[Option<SymbolId>]>>,
    pub(crate) std::sync::OnceLock<Box<crate::query::QueryStructureIndex>>,
);

const OPENER: u8 = 1;
const QUOTE: u8 = 2;

/// Cached delimiter roles from literal accepts and grammar productions.
/// A token's public label can be an alias.
pub(crate) struct RecoveryFacts {
    flags: Box<[u8]>,
    inferred_closers: Box<[Option<SymbolId>]>,
    quote_bytes: [bool; 256],
}

impl RecoveryFacts {
    fn derive(language: &Language) -> Self {
        let count = language.symbols.len();
        let public = |s: SymbolId| language.public_symbol(s);
        let punctuation = Self::punctuation_literals(language);
        let external: Vec<_> = language.scanner.literal_bytes().collect();
        let mut spellings = vec![None; count];
        for &(byte, symbol) in punctuation.iter().chain(&external) {
            let spelling = &mut spellings[usize::from(symbol)];
            // Zero keeps ambiguous spellings outside the punctuation class.
            *spelling = match *spelling {
                Some(old) if old != byte => Some(0),
                _ => Some(byte),
            };
        }
        let mut quote_bytes = [false; 256];
        for &byte in language.scanner.quote_bytes() {
            quote_bytes[usize::from(byte)] = true;
        }
        // Scanner open and close terminals may have distinct IDs for the same
        // public delimiter. Require each side to accept its fixed spelling.
        for production in &language.productions {
            if let [first, body @ .., last] = &*production.rhs
                && !body.is_empty()
                && public(*first) == public(*last)
                && let Some(byte) = spellings[usize::from(*first)]
                && byte.is_ascii_punctuation()
                && spellings[usize::from(*last)] == Some(byte)
            {
                quote_bytes[usize::from(byte)] = true;
            }
        }
        let mut flags = vec![0; count];
        let mut mark = |symbol, bit| {
            for id in [symbol, public(symbol)] {
                if let Some(flag) = flags.get_mut(usize::from(id)) {
                    *flag |= bit;
                }
            }
        };
        if quote_bytes.iter().any(|&declared| declared) {
            let starts = language.lexer.unique_start_states();
            for (byte, &declared) in (0_u8..=u8::MAX).zip(&quote_bytes) {
                if declared {
                    for symbol in language.lexer.byte_literals(&starts, byte) {
                        mark(symbol, QUOTE);
                    }
                }
            }
        }
        // Named scanner commands retain their own transactional recovery.
        for (byte, symbol) in external {
            if quote_bytes[usize::from(byte)]
                && language.is_visible(symbol)
                && !language.is_named(symbol)
            {
                mark(symbol, QUOTE);
            }
        }
        let inferred_closers = Self::infer_closers(language, &flags, &punctuation);
        for (symbol, closer) in inferred_closers.iter().enumerate() {
            if closer.is_some() {
                let sym_id = SymbolId::try_from(symbol).unwrap_or(SymbolId::MAX);
                for id in [symbol, usize::from(public(sym_id))] {
                    if let Some(flag) = flags.get_mut(id) {
                        *flag |= OPENER;
                    }
                }
            }
        }
        for id in 0..count {
            let sym_id = SymbolId::try_from(id).unwrap_or(SymbolId::MAX);
            if let Some(&flag) = flags.get(usize::from(public(sym_id))) {
                flags[id] |= flag & QUOTE;
            }
        }
        Self {
            flags: flags.into_boxed_slice(),
            inferred_closers,
            quote_bytes,
        }
    }

    fn punctuation_literals(language: &Language) -> Vec<(u8, SymbolId)> {
        let mut punctuation = Vec::new();
        let _ = language.for_each_punct_literal(|byte, symbol| {
            if language
                .symbol(symbol)
                .is_some_and(|info| info.role == SymbolRole::Terminal && !info.named)
            {
                punctuation.push((byte, symbol));
            }
            Ok::<(), std::convert::Infallible>(())
        });
        punctuation
    }

    /// A production can establish a delimiter pair when single-byte non-word
    /// literal terminals surround a grammar rule or generated helper.
    /// Every qualifying production must agree on the opener's mate.
    fn infer_closers(
        language: &Language,
        flags: &[u8],
        literals: &[(u8, SymbolId)],
    ) -> Box<[Option<SymbolId>]> {
        let mut closers = vec![None; flags.len()].into_boxed_slice();
        let mut punctuation = vec![false; flags.len()];
        for &(_, symbol) in literals {
            punctuation[usize::from(symbol)] = true;
        }
        let candidate = |open: SymbolId, close: SymbolId| {
            let open = usize::from(open);
            let close = usize::from(close);
            open != close
                && punctuation.get(open) == Some(&true)
                && punctuation.get(close) == Some(&true)
                && flags[open] == 0
        };
        for rule in &language.productions {
            if let [open, ref body @ .., close] = *rule.rhs
                && candidate(open, close)
                && body.iter().any(|&slot| {
                    language.symbol(slot).is_some_and(|symbol| {
                        matches!(symbol.role, SymbolRole::NonTerminal | SymbolRole::Auxiliary)
                    })
                })
            {
                let mate = &mut closers[usize::from(open)];
                *mate = Some(if mate.is_none_or(|previous| previous == close) {
                    close
                } else {
                    ERROR
                });
            }
        }
        for mate in closers.iter_mut().filter(|mate| **mate == Some(ERROR)) {
            *mate = None;
        }
        closers
    }

    pub(crate) fn inferred_closer(&self, opener: SymbolId) -> Option<SymbolId> {
        self.inferred_closers
            .get(usize::from(opener))
            .copied()
            .flatten()
    }

    fn has(&self, symbol: SymbolId, bit: u8) -> bool {
        self.flags
            .get(usize::from(symbol))
            .is_some_and(|flag| flag & bit != 0)
    }

    /// `symbol` opens a bracket group.
    pub(crate) fn is_opener(&self, symbol: SymbolId) -> bool {
        self.has(symbol, OPENER)
    }

    /// `symbol` delimits quoted text.
    pub(crate) fn is_quote(&self, symbol: SymbolId) -> bool {
        self.has(symbol, QUOTE)
    }
}

impl Clone for Derived {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for Derived {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Derived {}

impl std::fmt::Debug for Derived {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Derived")
    }
}

impl Language {
    /// Serialize all runtime tables into a deterministic, versioned binary language file.
    /// Grammar compilation and language file writing are build-time operations only.
    #[cfg(feature = "compiler")]
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        crate::langfile::encode(self)
    }

    /// Grammar package semantic version as `(major, minor, patch)`.
    #[must_use]
    pub fn metadata(&self) -> Option<[u8; 3]> {
        self.metadata
    }

    /// Load a language without the compiler, validating bounds and references.
    ///
    /// # Errors
    /// Rejects unsupported versions and malformed tables before the runtime can
    /// observe them. The returned language owns its tables; `bytes` may be freed.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, crate::langfile::LangFileError> {
        crate::langfile::decode(bytes)
    }

    /// Load an owned language file buffer without copying its parser or DFA payload.
    /// Validation, including all bounds and references, is part of this call.
    ///
    /// # Errors
    /// Rejects unsupported versions and malformed tables before runtime use.
    pub fn from_owned_bytes(bytes: Vec<u8>) -> Result<Self, crate::langfile::LangFileError> {
        crate::langfile::decode_storage(crate::langfile::compact::Bytes::owned(bytes))
    }

    /// Load a shared language file buffer without copying it. The caller may keep
    /// its own handle on the same bytes (to hash them only when asked, say).
    ///
    /// # Errors
    /// Rejects unsupported versions and malformed tables before runtime use.
    pub fn from_shared_bytes(
        bytes: std::sync::Arc<Vec<u8>>,
    ) -> Result<Self, crate::langfile::LangFileError> {
        crate::langfile::decode_storage(crate::langfile::compact::Bytes::Owned(bytes))
    }

    /// Load a statically embedded language file without copying its parser or DFA payload.
    ///
    /// # Errors
    /// Rejects unsupported versions and malformed tables before runtime use.
    pub fn from_static_bytes(bytes: &'static [u8]) -> Result<Self, crate::langfile::LangFileError> {
        crate::langfile::decode_storage(crate::langfile::compact::Bytes::Static(bytes))
    }

    /// Prepared-behavior identity for cache and consumer binding, without the
    /// compiler, oracle or network. A std-only SHA-256 over every input that
    /// can change runtime behavior: vocabulary, productions, parse tables,
    /// lexer tables, scanner configuration and deferred plans, plus the
    /// grammar-source digest and display labels. Identical labels with
    /// different behavior hash differently; derived lookup accelerators,
    /// allocator behavior and validation scratch are excluded. Key caches,
    /// prepared queries and ownership checks on this value (the query packs a
    /// language file carries never change parsing and are excluded), never on the
    /// display name or grammar text alone.
    ///
    /// Version 2 binds effective kind lookups. Rebuild caches and identity
    /// indexes keyed by version 1 prepared identities. Language file bytes
    /// and artifact digests are unchanged.
    #[must_use]
    pub fn prepared_identity(&self) -> [u8; 32] {
        crate::langfile::prepared_identity(self)
    }

    /// Opener and quote terminals, derived on first use.
    pub(crate) fn recovery_facts(&self) -> &RecoveryFacts {
        self.derived.2.get_or_init(|| RecoveryFacts::derive(self))
    }

    /// Sole plain unary rule target for `owner` when all nonempty rules are `[target]`.
    pub(crate) fn bare_repeat_target(&self, owner: SymbolId) -> Option<SymbolId> {
        #[derive(Clone, Copy)]
        enum BareRepeatState {
            Unseen,
            Single(SymbolId),
            Rejected,
        }

        let targets = self.derived.4.get_or_init(|| {
            let mut states = vec![BareRepeatState::Unseen; self.symbols.len()];
            for production in &self.productions {
                if production.rhs.is_empty() {
                    continue;
                }
                let Some(slot) = states.get_mut(usize::from(production.lhs)) else {
                    continue;
                };
                *slot = if production.rhs.len() == 1 && production.plain_step(0) {
                    match *slot {
                        BareRepeatState::Unseen => BareRepeatState::Single(production.rhs[0]),
                        BareRepeatState::Single(prev) if prev == production.rhs[0] => {
                            BareRepeatState::Single(prev)
                        }
                        _ => BareRepeatState::Rejected,
                    }
                } else {
                    BareRepeatState::Rejected
                };
            }
            states
                .into_iter()
                .map(|state| match state {
                    BareRepeatState::Single(target) => Some(target),
                    BareRepeatState::Unseen | BareRepeatState::Rejected => None,
                })
                .collect()
        });
        targets.get(usize::from(owner)).copied().flatten()
    }

    /// The iterable subtype relation was introduced with grammar ABI 15.
    /// Older ABIs still expose each symbol's supertype flag and parse ancestry.
    pub(crate) fn has_subtype_table(&self) -> bool {
        self.grammar_abi.is_none_or(|abi| abi.get() >= 15)
    }

    /// Supertypes in the source ABI's public subtype table.
    #[must_use]
    pub fn supertypes(&self) -> &[SymbolId] {
        if self.has_subtype_table() {
            &self.supertypes
        } else {
            &[]
        }
    }

    /// Ordered subtypes of one declared supertype.
    ///
    /// Distinct original declarations can display the same alias. The stored
    /// order is by original declaration, never by numeric ID or display name.
    #[must_use]
    pub fn subtypes_for_supertype(&self, supertype: SymbolId) -> &[SymbolId] {
        let Some(index) = self.supertypes().iter().position(|&id| id == supertype) else {
            return &[];
        };
        self.subtypes.get(index).map_or(&[], Vec::as_slice)
    }

    /// A byte spelling quoted text in the grammar or scanner.
    pub(crate) fn is_quote_byte(&self, byte: u8) -> bool {
        self.recovery_facts().quote_bytes[usize::from(byte)]
    }

    /// Visit each single-byte ASCII punctuation string literal accepted in error mode.
    fn for_each_punct_literal<E>(
        &self,
        mut visit: impl FnMut(u8, SymbolId) -> Result<(), E>,
    ) -> Result<(), E> {
        let lexer = &self.lexer;
        let Some(mode) = lexer.modes.get(usize::from(lexer.error_mode)) else {
            return Ok(());
        };
        for byte in 1..=127u8 {
            if byte.is_ascii_alphanumeric() || byte.is_ascii_whitespace() || byte == b'_' {
                continue;
            }
            let class = lexer.byte_class(byte);
            for start in [mode.start, mode.after_separator] {
                if start == crate::lexer::DEAD {
                    continue;
                }
                let (next, skipped) = lexer.transition(start, class);
                if !skipped
                    && next != crate::lexer::DEAD
                    && let Some(accept) = lexer.accept(next)
                    && accept.from_string
                {
                    visit(byte, accept.symbol)?;
                }
            }
        }
        Ok(())
    }

    /// Caller-observable symbol for an original grammar symbol, including aliases.
    #[must_use]
    pub fn public_symbol(&self, id: SymbolId) -> SymbolId {
        self.public_symbols
            .get(usize::from(id))
            .copied()
            .unwrap_or(id)
    }

    /// Original grammar visibility before canonical alias substitution.
    #[must_use]
    pub fn grammar_is_visible(&self, id: SymbolId) -> bool {
        self.grammar_visible
            .get(usize::from(id))
            .copied()
            .unwrap_or_else(|| self.is_visible(id))
    }

    /// Kind name of a symbol (`ERROR` for [`ERROR`]).
    #[must_use]
    pub fn symbol_name(&self, id: SymbolId) -> &str {
        if id == ERROR {
            return "ERROR";
        }
        self.symbols.get(usize::from(id)).map_or("", |s| &s.name)
    }

    /// Symbol table entry.
    #[must_use]
    pub fn symbol(&self, id: SymbolId) -> Option<&SymbolInfo> {
        self.symbols.get(usize::from(id))
    }

    /// Whether a symbol is a named node (`ERROR` is named).
    #[must_use]
    pub fn is_named(&self, id: SymbolId) -> bool {
        id == ERROR || self.symbol(id).is_some_and(|s| s.named)
    }

    /// Whether a symbol is visible (`ERROR` is visible).
    #[must_use]
    pub fn is_visible(&self, id: SymbolId) -> bool {
        id == ERROR || self.symbol(id).is_some_and(|s| s.visible)
    }

    /// Whether a symbol is a declared supertype (`ERROR` is not).
    #[must_use]
    pub fn is_supertype(&self, id: SymbolId) -> bool {
        self.symbol(id).is_some_and(|s| s.supertype)
    }

    /// Number of public symbol-table entries, excluding the special `ERROR` id.
    #[must_use]
    pub fn symbol_count(&self) -> usize {
        self.symbols.len()
    }

    /// Number of field ids, excluding the unused zero slot.
    #[must_use]
    pub fn field_count(&self) -> usize {
        self.fields.len().saturating_sub(1)
    }

    /// Field name of a field id.
    #[must_use]
    pub fn field_name(&self, id: FieldId) -> Option<&str> {
        if id == 0 {
            return None;
        }
        self.fields.get(usize::from(id)).map(|f| &**f)
    }

    /// Resolve an original public spelling before canonical alias fallback.
    #[must_use]
    pub fn id_for_kind(&self, name: &str, named: bool) -> Option<SymbolId> {
        // A prefix of `ERROR` resolves to the error node: the reference accepts
        // `(ERR) @x` and `(E) @x` with zero matches while it refuses `(error)`
        // (`ta-query-observer`: `E NodeType 1 0 1`), so the prefix test is the
        // reference's observed behaviour.
        if named && "ERROR".starts_with(name) {
            return Some(ERROR);
        }
        self.symbols
            .iter()
            .position(|s| {
                &*s.name == name && (s.named || s.supertype) == named && (s.visible || s.supertype)
            })
            .and_then(|i| {
                self.lookup_symbols
                    .get(i)
                    .copied()
                    .or_else(|| SymbolId::try_from(i).ok())
            })
    }

    /// Public id of a field name.
    #[must_use]
    pub fn field_id(&self, name: &str) -> Option<FieldId> {
        field_id(&self.fields, name)
    }
}
