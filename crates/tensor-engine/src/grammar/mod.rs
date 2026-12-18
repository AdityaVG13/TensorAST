//! Grammar descriptions as data: the input form loaded from grammar.json and
//! the prepared form (flat productions plus token rules) every later stage
//! reads. Semantics follow the public grammar DSL documentation and oracle
//! observation, never another implementation's source.

mod accounting;
pub mod load;
pub mod prepare;

/// Associativity of a precedence annotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Assoc {
    /// `prec.left`.
    Left,
    /// `prec.right`.
    Right,
}

/// A precedence value: absent, an integer, or a name ordered by `precedences`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Prec {
    /// No precedence stated.
    #[default]
    None,
    /// Integer precedence.
    Int(i32),
    /// Named precedence (ordered by the grammar's `precedences` lists).
    Name(Box<str>),
}

/// A rule expression exactly as the grammar description states it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Rule {
    /// `BLANK`: matches the empty string.
    Blank,
    /// `STRING`: a literal token.
    String(Box<str>),
    /// `PATTERN`: a regular-expression token.
    Pattern {
        /// Pattern source.
        value: Box<str>,
        /// Pattern flags (for example `i`), empty when absent.
        flags: Box<str>,
    },
    /// `SYMBOL`: reference to a named rule.
    Symbol(Box<str>),
    /// `SEQ`.
    Seq(Vec<Rule>),
    /// `CHOICE`.
    Choice(Vec<Rule>),
    /// `REPEAT` (zero or more).
    Repeat(Box<Rule>),
    /// `REPEAT1` (one or more).
    Repeat1(Box<Rule>),
    /// `FIELD`.
    Field {
        /// Field name.
        name: Box<str>,
        /// Annotated content.
        content: Box<Rule>,
    },
    /// `ALIAS`.
    Alias {
        /// Alias name.
        value: Box<str>,
        /// Whether the alias is a named node.
        named: bool,
        /// Aliased content.
        content: Box<Rule>,
    },
    /// `PREC` (`assoc: None`), `PREC_LEFT`, `PREC_RIGHT`.
    Prec {
        /// Associativity, if any.
        assoc: Option<Assoc>,
        /// Precedence value.
        value: Prec,
        /// Annotated content.
        content: Box<Rule>,
    },
    /// `PREC_DYNAMIC`.
    DynamicPrec {
        /// Dynamic precedence value.
        value: i32,
        /// Annotated content.
        content: Box<Rule>,
    },
    /// `TOKEN` / `IMMEDIATE_TOKEN`.
    Token {
        /// `IMMEDIATE_TOKEN`: no separators may precede it.
        immediate: bool,
        /// Token content.
        content: Box<Rule>,
    },
    /// `RESERVED`: content lexed under a named reserved-word set.
    Reserved {
        /// Reserved-word set name.
        context: Box<str>,
        /// Content.
        content: Box<Rule>,
    },
}

impl Rule {
    /// Direct sub-rules in order; leaves have none.
    #[must_use]
    pub(super) fn children(&self) -> &[Rule] {
        match self {
            Rule::Seq(members) | Rule::Choice(members) => members,
            Rule::Repeat(content)
            | Rule::Repeat1(content)
            | Rule::Field { content, .. }
            | Rule::Alias { content, .. }
            | Rule::Prec { content, .. }
            | Rule::DynamicPrec { content, .. }
            | Rule::Token { content, .. }
            | Rule::Reserved { content, .. } => std::slice::from_ref(&**content),
            Rule::Blank | Rule::String(_) | Rule::Pattern { .. } | Rule::Symbol(_) => &[],
        }
    }
}

/// Generator conventions for a build. Inferred from `$schema` and `reserved`
/// unless the caller selects a target with [`Generator::compile`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Generator {
    /// No `$schema`: a pre-`$schema` generator promotes a hidden rule that is
    /// wholly one literal token to its own hidden terminal instead of wrapping
    /// the anonymous string token. B oracle (python v0.20.4, no `$schema`):
    /// `_not_escape_sequence: token.immediate('\\')` in `"\q"` leaves no visible
    /// `\` child under `string_content`; the A oracle (same rule, `$schema`)
    /// shows an anonymous `\`.
    PreSchema,
    /// `$schema` without `reserved`: a pre-ABI-15 generator, which extracts
    /// only literal keywords.
    PreReserved,
    /// `$schema` and `reserved`.
    #[default]
    Current,
}

impl Generator {
    /// The era of a description with or without `$schema` and `reserved`.
    #[must_use]
    pub(super) const fn of(schema: bool, reserved: bool) -> Self {
        match (schema, reserved) {
            (false, _) => Self::PreSchema,
            (true, false) => Self::PreReserved,
            (true, true) => Self::Current,
        }
    }

    /// Keyword extraction considers only literal-string tokens.
    #[must_use]
    pub(crate) const fn literal_keywords_only(self) -> bool {
        matches!(self, Self::PreReserved)
    }

    /// A hidden rule that is wholly one literal token becomes its own terminal.
    #[must_use]
    pub(super) const fn hidden_literal_terminals(self) -> bool {
        matches!(self, Self::PreSchema)
    }

    /// Pre-schema public rows use the earlier width-sort tie permutation.
    pub(crate) const fn uses_legacy_state_order(self) -> bool {
        matches!(self, Self::PreSchema)
    }

    /// Word-aware generators prune unreachable rules before assigning token ids.
    #[must_use]
    pub(super) const fn prunes_unreachable_tokens(self) -> bool {
        !matches!(self, Self::PreSchema)
    }
}

/// One entry of a `precedences` ordering list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrecOrderEntry {
    /// A named precedence.
    Name(Box<str>),
    /// A symbol (rule) name.
    Symbol(Box<str>),
}

/// A grammar description as loaded, in declaration order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputGrammar {
    /// Grammar name.
    pub name: Box<str>,
    /// Grammar package semantic version `(major, minor, patch)`.
    pub metadata: Option<[u8; 3]>,
    /// Rules in declaration order; the first is the start rule.
    pub rules: Vec<(Box<str>, Rule)>,
    /// `extras`.
    pub extras: Vec<Rule>,
    /// `externals`.
    pub externals: Vec<Rule>,
    /// `conflicts` (declared conflict groups, by rule name).
    pub conflicts: Vec<Vec<Box<str>>>,
    /// `precedences` ordering lists.
    pub precedences: Vec<Vec<PrecOrderEntry>>,
    /// `inline` rule names.
    pub inline: Vec<Box<str>>,
    /// `supertypes` rule names.
    pub supertypes: Vec<Box<str>>,
    /// `word` token rule name.
    pub word: Option<Box<str>>,
    /// `reserved` word sets in declaration order.
    pub reserved: Vec<(Box<str>, Vec<Rule>)>,
    /// Generator era of the description.
    pub generator: Generator,
}

/// Which space a prepared symbol lives in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SymKind {
    /// End of input.
    End,
    /// A lexical token (index into [`PreparedGrammar::tokens`]).
    Terminal,
    /// An external token (index into [`PreparedGrammar::externals`]).
    External,
    /// A syntax variable (index into [`PreparedGrammar::variables`]).
    NonTerminal,
}

/// A compiler-internal symbol. Public ids are assigned later by `crate::vocab`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sym {
    /// Symbol space.
    pub kind: SymKind,
    /// Index within that space.
    pub index: u16,
}

impl Sym {
    /// End of input.
    pub const END: Self = Self {
        kind: SymKind::End,
        index: 0,
    };
    /// Terminal `index`.
    #[must_use]
    pub const fn terminal(index: u16) -> Self {
        Self {
            kind: SymKind::Terminal,
            index,
        }
    }
    /// External `index`.
    #[must_use]
    pub const fn external(index: u16) -> Self {
        Self {
            kind: SymKind::External,
            index,
        }
    }
    /// Non-terminal `index`.
    #[must_use]
    pub const fn non_terminal(index: u16) -> Self {
        Self {
            kind: SymKind::NonTerminal,
            index,
        }
    }

    /// Convert a raw `usize` symbol index into a `u16`, naming `label` on overflow.
    pub(crate) fn checked_index(
        index: usize,
        stage: &'static str,
        label: &str,
    ) -> Result<u16, crate::compile::CompileError> {
        u16::try_from(index).map_err(|_| {
            crate::compile::CompileError::new(stage, format!("{label} index exceeds u16"))
        })
    }
}

/// How a symbol appears in the public tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Visibility {
    /// Named node.
    Named,
    /// Anonymous node (literal tokens).
    Anonymous,
    /// Hidden (`_`-prefixed): children are spliced into the parent.
    Hidden,
    /// Compiler-generated helper (repeat expansion): never visible.
    Auxiliary,
}

impl Visibility {
    /// The symbol is a node of the public tree.
    #[must_use]
    pub const fn visible(self) -> bool {
        matches!(self, Self::Named | Self::Anonymous)
    }
}

/// An alias applied at one production step.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Alias {
    /// Alias name.
    pub value: Box<str>,
    /// Whether the alias is a named node.
    pub named: bool,
}

/// One lexical token rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenRule {
    /// Token name (rule name, or the literal text for anonymous strings).
    pub name: Box<str>,
    /// Public visibility.
    pub visibility: Visibility,
    /// Token-level rule (String/Pattern/Seq/Choice/Repeat/Repeat1/Blank/Prec).
    pub rule: Rule,
    /// Lexical precedence (from `prec` inside `token()`).
    pub precedence: i32,
    /// `IMMEDIATE_TOKEN`.
    pub immediate: bool,
    /// Lowered from a STRING (wins equal-length ties against patterns).
    pub from_string: bool,
}

impl TokenRule {
    pub(crate) fn literal_nul(&self) -> bool {
        matches!(&self.rule, Rule::String(text) if text.as_ref() == "\0")
    }
}

/// One step of a flat production.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Step {
    /// Symbol at this step.
    pub symbol: Sym,
    /// Reduction precedence at this step, including wrappers that close here
    /// (the final step's value controls the production's reduction).
    pub prec: Prec,
    /// Precedence still active after this step, excluding wrappers that end
    /// here; used for shifts at this LR boundary.
    pub shift_prec: Prec,
    /// Associativity in effect at this step.
    pub assoc: Option<Assoc>,
    /// Alias applied to this child, if any.
    pub alias: Option<Alias>,
    /// Field applied to this child, if any.
    pub field: Option<Box<str>>,
    /// Reserved-word context: 0 is unannotated (the default first set);
    /// n > 0 explicitly selects `PreparedGrammar::reserved_sets[n - 1]`.
    pub reserved: u16,
}

/// A flat production (no CHOICE/REPEAT left).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Production {
    /// Steps in order.
    pub steps: Vec<Step>,
    /// Dynamic precedence of this production.
    pub dynamic_prec: i32,
}

/// A syntax variable with its flat productions.
/// Source order retained when an inline expression creates a helper elsewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HelperOrigin {
    /// Original rule index.
    pub rule: usize,
    /// Repetition occurrence within that rule.
    pub occurrence: usize,
}

/// A syntax variable, retaining the source order of generated helpers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Variable {
    /// Declaration provenance of a generated repetition helper.
    pub helper_origin: Option<HelperOrigin>,
    /// Rule name (generated names for auxiliary helpers).
    pub name: Box<str>,
    /// Public visibility.
    pub visibility: Visibility,
    /// Productions.
    pub productions: Vec<Production>,
    /// A hidden rule whose whole body is REPEAT1, lowered as its own
    /// recursion. Like a generated repeat helper, conflict reports name the
    /// rules that reference it, never the rule itself (CLI 0.25.10: dart
    /// `function_type: choice(_tails, seq(name, _tails))`, `_tails:
    /// repeat1(_tail)` asks only for `[function_type]`).
    pub self_repeat: bool,
}

/// An external token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct External {
    /// External name.
    pub name: Box<str>,
    /// Public visibility.
    pub visibility: Visibility,
    /// The internal token with the same identity, if the external names one.
    pub internal: Option<Sym>,
}

/// One declaration-level symbol use for public alias inference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasUse {
    /// Symbol in the final prepared namespace.
    pub symbol: Sym,
    /// Alias at the declaration, before inline expansion.
    pub alias: Option<Alias>,
}



/// A direct subtype declaration, before assigning public IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubtypeMember {
    /// A visible declaration or another supertype.
    Symbol(Sym),
    /// An explicit alias, including its namedness.
    Alias(Alias),
}

/// The grammar after lowering: execution symbols, tokens and the metadata the
/// language file needs, with the original rule AST no longer retained.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreparedGrammar {
    /// Pre-inline uses when execution productions have been expanded.
    pub declared_alias_uses: Option<Vec<AliasUse>>,
    /// Direct members before inline expansion, in the executable symbol space.
    pub subtype_members: Vec<(Sym, Vec<SubtypeMember>)>,
    /// Grammar name.
    pub name: Box<str>,
    /// Grammar package semantic version `(major, minor, patch)`.
    pub metadata: Option<[u8; 3]>,
    /// Syntax variables; index 0 is the start rule.
    pub variables: Vec<Variable>,
    /// Lexical tokens.
    pub tokens: Vec<TokenRule>,
    /// Extras that are pure token rules skipped by the lexer (whitespace).
    pub separators: Vec<Rule>,
    /// Extras that appear in the tree (tokens or non-terminals).
    pub extra_symbols: Vec<Sym>,
    /// External tokens in declaration order.
    pub externals: Vec<External>,
    /// Declared conflict groups.
    pub conflicts: Vec<Vec<Sym>>,
    /// `precedences` ordering lists.
    pub precedence_orders: Vec<Vec<PrecOrderEntry>>,
    /// Supertype symbols.
    pub supertypes: Vec<Sym>,

    /// `word` token.
    pub word: Option<Sym>,
    /// Reserved-word sets (index 0 is the default set).
    pub reserved_sets: Vec<(Box<str>, Vec<Sym>)>,
    /// Generator era of the description.
    pub generator: Generator,
}
