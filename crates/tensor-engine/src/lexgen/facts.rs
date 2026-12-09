//! Token-language facts shared by the lexer generator and LR state merging:
//! one NFA/DFA over every token and separator, each token's standalone start,
//! and the keywords the word token extracts.

use super::dfa::{Config, Dfa};
use super::nfa::Nfa;
use super::{error, named_error};
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Rule, SymKind};
use crate::language::SymbolId;
use crate::lexer::{Accept, DEAD};

pub(super) struct TokenFacts {
    pub dfa: Dfa,
    /// Accept symbol of each internal token.
    pub symbols: Vec<SymbolId>,
    pub seeds: Vec<Config>,
    /// Standalone start of each token's language.
    pub starts: Vec<u32>,
    pub separator_seeds: Vec<Config>,
    /// The word token's internal index.
    pub word: Option<usize>,
    /// Keyword candidates: spelled only by the word and outranking it.
    pub word_like: Vec<bool>,
    /// Candidates no other candidate shadows.
    pub keywords: Vec<bool>,
}

/// The lexer's equal-length tie rule with a token's declaration index as order.
fn rank(grammar: &PreparedGrammar, index: usize) -> (i32, bool, std::cmp::Reverse<usize>) {
    let token = &grammar.tokens[index];
    crate::lexer::rank(token.precedence, token.from_string, index)
}

/// Lexical rank of a seed: `(immediate, context preference)` compared
/// lexicographically, encoded in base three because a seed carries one byte.
/// A context preference is 0..=2 (`preferred`, `root/named`, other), so the
/// encoding is order-isomorphic to the pair and no comparison site needs to
/// know the base.
pub(in crate::lexgen) fn preference(immediate: bool, context: u8) -> u8 {
    u8::from(immediate) * IMMEDIATE_PREFERENCE + context
}

const IMMEDIATE_PREFERENCE: u8 = 3;

pub(super) fn is_immediate(preference: u8) -> bool {
    preference >= IMMEDIATE_PREFERENCE
}

/// Whether every spelling of a token begins like an identifier.
pub(super) fn identifier_start(
    rule: &Rule,
    dfa: &Dfa,
    start: u32,
    budget: &Budget,
    stage: &'static str,
) -> Result<bool, CompileError> {
    if let Rule::String(text) = rule {
        return Ok(text
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_alphabetic()));
    }
    budget.work(stage, 256)?;
    if start == DEAD {
        return Ok(false);
    }
    let first = dfa.first_bytes(start);
    Ok((0..=255u8).all(|byte| {
        first[usize::from(byte) / 64] >> (byte % 64) & 1 == 0
            || byte == b'_'
            || byte.is_ascii_alphabetic()
            || byte >= 0x80
    }))
}

impl TokenFacts {
    /// `symbol` names each token's accept symbol; separators accept `end`.
    pub fn new(
        grammar: &PreparedGrammar,
        budget: &Budget,
        stage: &'static str,
        symbol: impl Fn(usize) -> Result<SymbolId, CompileError>,
        end: SymbolId,
    ) -> Result<Self, CompileError> {
        budget.work(stage, 1)?;
        if grammar.tokens.len() > usize::from(u16::MAX) {
            return Err(error("more than 65535 internal tokens"));
        }
        let word = match grammar.word {
            Some(sym)
                if sym.kind == SymKind::Terminal
                    && usize::from(sym.index) < grammar.tokens.len() =>
            {
                Some(usize::from(sym.index))
            }
            Some(sym) => return Err(error(format!("word {sym:?} is not an internal token"))),
            None => None,
        };
        budget.alloc(
            stage,
            grammar.tokens.len(),
            size_of::<Config>() + size_of::<u16>() + size_of::<u32>() + size_of::<bool>(),
        )?;
        budget.alloc(stage, grammar.separators.len(), size_of::<Config>())?;
        let mut nfa = Nfa::new(budget, stage);
        // Equal precedence and specificity: an immediate token outranks a plain
        // one, then earlier rows win (CLI 0.25.10: `token.immediate('!')` beats a
        // plain `'!'` declared before it, but not `prec(1, '!')`, and an
        // immediate PATTERN still loses to a plain STRING). `order` is only a
        // compile-time tie rank, so immediates are ranked first.
        let immediates = grammar.tokens.iter().filter(|t| t.immediate).count();
        let (mut next_immediate, mut next_plain) = (0usize, immediates);
        let mut seeds = Vec::with_capacity(grammar.tokens.len());
        let mut symbols = Vec::with_capacity(grammar.tokens.len());
        for (index, token) in grammar.tokens.iter().enumerate() {
            let symbol = symbol(index)?;
            let fragment = nfa
                .rule(&token.rule)
                .map_err(|e| named_error(&token.name, e))?;
            let rank = if token.immediate {
                &mut next_immediate
            } else {
                &mut next_plain
            };
            *rank += 1;
            nfa.nodes[fragment.end].accept = Some(Accept {
                symbol,
                precedence: token.precedence,
                order: u16::try_from(*rank - 1).unwrap_or(u16::MAX),
                from_string: token.from_string,
            });
            seeds.push(Config {
                node: fragment.start,
                token: symbol,
                preference: preference(token.immediate, 0),
                keyword: false,
                separator: None,
                nonempty: false,
                restart: false,
            });
            symbols.push(symbol);
        }
        let mut separator_seeds = Vec::new();
        for (index, rule) in grammar.separators.iter().enumerate() {
            let fragment = nfa.rule(rule).map_err(|e| named_error("<separator>", e))?;
            let order = u16::try_from(index).map_err(|_| error("more than 65536 separators"))?;
            nfa.nodes[fragment.end].accept = Some(Accept {
                symbol: end,
                precedence: 0,
                order,
                from_string: false,
            });
            separator_seeds.push(Config {
                node: fragment.start,
                token: end,
                preference: 0,
                keyword: false,
                separator: None,
                nonempty: false,
                restart: false,
            });
        }
        // Nullable tokens are admitted: the oracle lexes CSS `''` with the
        // required `string_value_token1` matching zero bytes.
        let mut dfa = Dfa::new(nfa)?;
        let mut starts = Vec::with_capacity(seeds.len());
        for &seed in &seeds {
            budget.alloc(stage, 1, size_of::<Config>())?;
            starts.push(dfa.start(vec![seed])?);
        }
        dfa.finish()?;
        let mut facts = Self {
            dfa,
            symbols,
            word_like: vec![false; seeds.len()],
            keywords: vec![false; seeds.len()],
            seeds,
            starts,
            separator_seeds,
            word,
        };
        facts.extract_keywords(grammar, budget, stage)?;
        Ok(facts)
    }

    fn extract_keywords(
        &mut self,
        grammar: &PreparedGrammar,
        budget: &Budget,
        stage: &'static str,
    ) -> Result<(), CompileError> {
        let Some(word) = self.word else {
            return Ok(());
        };
        let (dfa, starts) = (&self.dfa, &self.starts);
        // Keyword candidates: spellable by the word as a keyword would be. A
        // candidate shadowed by another (below) is no keyword but is no word
        // conflict either (scratch: `val` stays a keyword beside immediate
        // /[a-z]+/ flags where the word is invalid).
        // Inclusion is evaluated on full byte languages. A pattern /if|else/
        // is a keyword just like a literal, but /if!/ is not. A merely shared
        // prefix is insufficient, and lexical precedence cannot cut a word.
        // A pre-ABI-15 generated description extracts literal keywords only:
        // C++ `primitive_type`, a token(choice(...strings)), stays a plain
        // token after a failed lex, while C (`reserved: {}`) extracts it.
        // Only an identifier-like spelling is extracted: its first character
        // is alphabetic or `_` (CLI 0.25.10 scratch grammars: `a1`, `x-`,
        // `λx`, `Ⓐx` are keywords; `=`, `-x`, `1a`, `٣x`, `@x` are not, even
        // though the word token matches them all). A pattern's first bytes
        // are checked instead: ASCII letters, `_`, or a non-ASCII lead byte.
        // A candidate must also outrank the word on their shared spellings, as
        // the lexer ranks equal-length matches: lexical precedence, then a
        // string over a pattern, then the earlier token (CLI 0.25.10 scratch,
        // `"\tnb"` with esc `seq('\\', P)`: P = /tn|ab/ declared before the word
        // is a keyword (ERROR `\` + identifier `tnb`), declared after it lexes
        // esc `\tn`; `'tn'` is a keyword in either order; token(prec(1, P))
        // after the word is one, token(prec(-1, 'tn')) is not, and P before a
        // token(prec(-1, word)) is one). Perl `"\tb"`: `[tnrfbae]` follows
        // `identifier`, so it lexes `t` (oracle escape_sequence 1-3).
        for index in 0..starts.len() {
            if index != word
                && rank(grammar, index) > rank(grammar, word)
                && (!grammar.generator.literal_keywords_only() || grammar.tokens[index].from_string)
                && identifier_start(
                    &grammar.tokens[index].rule,
                    dfa,
                    starts[index],
                    budget,
                    stage,
                )?
            {
                self.word_like[index] = dfa.subset_of(starts[index], starts[word])?;
            }
        }
        // A candidate that shares a complete spelling with a higher-ranked
        // candidate (same rank as above) is shadowed: it is no keyword in any
        // state, word valid or not; finiteness is irrelevant. The reference
        // CLI's `generate --log` names each exclusion ("exclude kw because it
        // matches the same string as val"). Scratch evidence (CLI 0.25.10, word
        // /[a-z$][a-z$0-9]*/, kw valid only after `B`): kw = /[a-z][a-z0-9]*/
        // alone is a keyword (`B y$z` = ERROR(B, identifier `y$z`)); beside
        // the string 'val' it is shadowed (`B y$z` = kw `y` `$` kw `z`, the
        // Scala `s"$y$z"` shape); token(prec(5, /[a-z][a-m]*/)) shadows 'val'
        // instead (`A val` = val through the plain lexer, `B ax` = ERROR word);
        // /if|of/ beside 'if' lexes `B ifx` as kw `if` + ERROR; beside a valid
        // word, token(prec(5, /[a-m]+/)) shadowed by token(prec(6, 'mal'))
        // lexes `A abx` as kw `ab` + ERROR, unshadowed as identifier `abx`.
        let candidates: Vec<usize> = (0..starts.len()).filter(|&i| self.word_like[i]).collect();
        for &index in &candidates {
            let mut shadowed = false;
            for &other in &candidates {
                budget.work(stage, 1)?;
                if other == index || rank(grammar, other) <= rank(grammar, index) {
                    continue;
                }
                let (a, b) = (&grammar.tokens[index].rule, &grammar.tokens[other].rule);
                shadowed = match (a, b) {
                    (Rule::String(a), Rule::String(b)) => a == b,
                    _ => dfa.intersects(starts[index], starts[other])?,
                };
                if shadowed {
                    break;
                }
            }
            self.keywords[index] = !shadowed;
        }
        Ok(())
    }
}
