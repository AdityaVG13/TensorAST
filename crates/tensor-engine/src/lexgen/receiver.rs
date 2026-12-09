//! Lexical arbitration for receivers whose grammar actions require punctuation.

use super::dfa::{Dfa, Visit};
use super::facts::{TokenFacts, identifier_start};
use super::{Follow, PrefixCompatibility, SeparatorCloseContext, TokenSet, donors, recovery};
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PreparedGrammar, Rule, Sym, SymKind};
use crate::language::SymbolId;
use crate::lexer::{DEAD, Eof, Mode};
use crate::lr::{Automaton, LrAction};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The suffix remaining after a strict, nonempty literal prefix.
pub(super) fn residual<'t>(text: &'t str, other: &Rule) -> Option<&'t str> {
    let Rule::String(prefix) = other else {
        return None;
    };
    let suffix = text.strip_prefix(prefix.as_ref())?;
    (!prefix.is_empty() && !suffix.is_empty()).then_some(suffix)
}

pub(super) fn adjacent_literals(
    grammar: &PreparedGrammar,
    budget: &Budget,
) -> Result<HashSet<(u16, u16)>, CompileError> {
    let mut adjacent = HashSet::new();
    for production in grammar.variables.iter().flat_map(|var| &var.productions) {
        budget.work("lexgen", production.steps.len().saturating_add(1))?;
        for pair in production.steps.windows(2) {
            let [first, second] = [pair[0].symbol, pair[1].symbol];
            if [first, second].into_iter().all(|symbol| {
                symbol.kind == SymKind::Terminal
                    && matches!(
                        &grammar.tokens[usize::from(symbol.index)].rule,
                        Rule::String(_)
                    )
            }) && !adjacent.contains(&(first.index, second.index))
            {
                budget.alloc("lexgen", 1, size_of::<(u16, u16)>() * 2)?;
                adjacent.insert((first.index, second.index));
            }
        }
    }
    Ok(adjacent)
}

/// A competing word lexer can finish after the short continuation without
/// admitting the compound. Retain that punctuation boundary when this
/// receiver has no ordinary donor for either spelling.
fn word_retains_prefix(
    dfa: &Dfa,
    start: u32,
    prefix: &[u8],
    residual: &[u8],
    budget: &Budget,
) -> Result<bool, CompileError> {
    if start == DEAD {
        return Ok(false);
    }
    dfa.search(vec![(start, start)], |dfa, state, _| {
        if dfa.accepts[state as usize].is_none() {
            return Ok(Visit::Enter);
        }
        budget.work("lexgen", prefix.len() + residual.len())?;
        let advance = |from: u32, bytes: &[u8]| {
            bytes.iter().fold(from, |state, &byte| {
                if state == DEAD {
                    DEAD
                } else {
                    dfa.rows[state as usize][usize::from(dfa.classes[usize::from(byte)])]
                }
            })
        };
        let short = advance(state, prefix);
        Ok(
            if short != DEAD
                && dfa.accepts[short as usize].is_some()
                && advance(short, residual) == DEAD
            {
                Visit::Found
            } else {
                Visit::Enter
            },
        )
    })
}

/// Whether a mode lexes its keywords as plain literals: the word is not valid
/// there but another valid token shares a complete spelling with the word.
pub(super) fn literal_keywords(
    valid: &[u16],
    word: Option<usize>,
    word_conflicts: &[bool],
) -> bool {
    word.is_some_and(|word| {
        !u16::try_from(word).is_ok_and(|w| valid.contains(&w))
            && valid
                .iter()
                .any(|&token| word_conflicts[usize::from(token)])
    })
}

#[derive(Clone, Copy)]
pub(super) enum Punctuation {
    Unobserved,
    Sole(u16),
    Several,
    NonWord,
    Mixed,
}

impl Punctuation {
    fn only_punctuation(self) -> bool {
        matches!(self, Self::Sole(_) | Self::Several)
    }

    fn widens_spellings(self) -> bool {
        matches!(self, Self::Sole(_) | Self::Several | Self::NonWord)
    }
}

fn token_first_bytes(facts: &TokenFacts, token: u16) -> [u64; 4] {
    let start = facts.starts[usize::from(token)];
    if start == DEAD {
        [0; 4]
    } else {
        facts.dfa.first_bytes(start)
    }
}

fn donor_covers_without_conflict(
    facts: &TokenFacts,
    valid: &[u16],
    valid_bytes: &[u64; 4],
    tokens: &[u16],
    long: u16,
) -> bool {
    valid.iter().all(|v| tokens.binary_search(v).is_ok())
        && tokens.iter().all(|&t| {
            t == long
                || valid.binary_search(&t).is_ok()
                || valid_bytes
                    .iter()
                    .zip(token_first_bytes(facts, t))
                    .all(|(&vb, tb)| vb & tb == 0)
        })
}

fn donor_coadmits_double(
    facts: &TokenFacts,
    exact_mask: bool,
    (valid, mask, valid_bytes): (&[u16], &[u16], &[u64; 4]),
    (sets, observing): (&[TokenSet], &[bool]),
    (short, long): (u16, u16),
    budget: &Budget,
) -> Result<bool, CompileError> {
    for ((tokens, _, externals), &observes) in sets.iter().zip(observing) {
        budget.work(
            "lexgen",
            1 + mask.len() + 2 * (1 + tokens.len().checked_ilog2().unwrap_or(0) as usize),
        )?;
        if !observes
            || tokens.binary_search(&short).is_err()
            || tokens.binary_search(&long).is_err()
        {
            continue;
        }
        let donor_ok = if exact_mask {
            externals == mask
        } else {
            (externals == mask
                || (!mask.is_empty()
                    && mask.iter().all(|id| externals.binary_search(id).is_ok())))
                && {
                    budget.work("lexgen", (valid.len() + tokens.len()).saturating_mul(5))?;
                    donor_covers_without_conflict(facts, valid, valid_bytes, tokens, long)
                }
        };
        if donor_ok {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A longer spelling may cover a punctuation-only receiver's short expectation
/// when an observing donor admits both: a sole-punctuation boundary requires an
/// identical scanner mask, while a multi-punctuation receiver requires a donor
/// that covers the receiver's mask and all of its valid tokens without adding
/// other tokens on the receiver's starting bytes.
pub(super) fn shared_doubles(
    punctuation: Punctuation,
    (facts, separator_tokens, extras): (&TokenFacts, &[bool], &[usize]),
    (valid, mask, available, portable): (&[u16], &[u16], &[u16], &[u16]),
    (sets, observing): (&[TokenSet], &[bool]),
    compatible: &HashMap<(u16, u16), PrefixCompatibility>,
    budget: &Budget,
) -> Result<Vec<u16>, CompileError> {
    let mut shared = Vec::new();
    let exact_mask = match punctuation {
        Punctuation::Sole(_) => true,
        Punctuation::Several | Punctuation::NonWord => false,
        _ => return Ok(shared),
    };
    let mut valid_bytes = [0u64; 4];
    if !exact_mask {
        budget.work("lexgen", valid.len().saturating_mul(5 + extras.len()))?;
        for &token in valid {
            let index = usize::from(token);
            if separator_tokens[index] || extras.contains(&index) {
                continue;
            }
            for (slot, bits) in valid_bytes.iter_mut().zip(token_first_bytes(facts, token)) {
                *slot |= bits;
            }
        }
    }
    for &long in available
        .iter()
        .chain(portable.iter().filter(|id| !available.contains(id)))
    {
        budget.work("lexgen", 1 + valid.len())?;
        for &short in valid {
            if compatible.get(&(long, short)) != Some(&PrefixCompatibility::SinglePunctuation) {
                continue;
            }
            if donor_coadmits_double(
                facts,
                exact_mask,
                (valid, mask, &valid_bytes),
                (sets, observing),
                (short, long),
                budget,
            )? {
                budget.alloc("lexgen", 1, size_of::<u16>())?;
                shared.push(long);
                break;
            }
        }
    }
    Ok(shared)
}

/// Use ordinary actions to distinguish required syntax from lexical extras.
pub(super) fn punctuation_modes(
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    separator_tokens: &[bool],
    scanner: Option<&crate::scan::ScannerConfig>,
    (automaton, state_modes): (&Automaton, &[u16]),
    count: usize,
    budget: &Budget,
) -> Result<Vec<Punctuation>, CompileError> {
    let ext_count = grammar.externals.len();
    budget.alloc("lexgen", ext_count, size_of::<bool>())?;
    budget.work(
        "lexgen",
        ext_count.saturating_mul(scanner.map_or(1, |s| s.entry_count().saturating_add(1))),
    )?;
    let non_word_ext: Vec<bool> = (0..ext_count)
        .map(|ext| scanner.is_some_and(|s| s.non_word_external(ext)))
        .collect();
    let ascii_word_free = |first: [u64; 4]| {
        !(0..=127u8).any(|byte| {
            (byte.is_ascii_alphanumeric() || byte == b'_')
                && first[usize::from(byte >> 6)] >> (byte & 63) & 1 == 1
        })
    };
    budget.alloc("lexgen", count, size_of::<Punctuation>())?;
    let mut modes = vec![Punctuation::Unobserved; count];
    for (state, &mode) in automaton.states.iter().zip(state_modes) {
        let punctuation = &mut modes[usize::from(mode)];
        for (symbol, actions) in &state.actions {
            budget.work("lexgen", actions.len().saturating_add(1))?;
            if !matches!(symbol.kind, SymKind::Terminal | SymKind::External)
                || actions
                    .iter()
                    .all(|action| matches!(action, LrAction::Shift { extra: true, .. }))
            {
                continue;
            }
            let index = usize::from(symbol.index);
            let literal = symbol.kind == SymKind::Terminal
                && grammar.tokens.get(index).is_some_and(|token| {
                    matches!(&token.rule, Rule::String(text) if !text.is_empty()
                        && text.chars().all(|c| !c.is_alphanumeric() && c != '_'))
                });
            let non_word = literal
                || match symbol.kind {
                    SymKind::Terminal => grammar.tokens.get(index).is_some_and(|token| {
                        let start = facts.starts[index];
                        !token.visibility.visible()
                            && !separator_tokens[index]
                            && start != DEAD
                            && facts.dfa.accepts[start as usize].is_none()
                            && ascii_word_free(facts.dfa.first_bytes(start))
                    }),
                    SymKind::External => non_word_ext.get(index).copied().unwrap_or(false),
                    _ => false,
                };
            *punctuation = match (*punctuation, literal, non_word) {
                (Punctuation::Mixed, _, _) | (_, _, false) => Punctuation::Mixed,
                (Punctuation::Unobserved, true, _) => Punctuation::Sole(symbol.index),
                (Punctuation::Sole(id), true, _) if id == symbol.index => Punctuation::Sole(id),
                (Punctuation::Sole(_) | Punctuation::Several, true, _) => Punctuation::Several,
                _ => Punctuation::NonWord,
            };
        }
    }
    Ok(modes)
}

/// Hidden lexical rules that can claim a foreign spelling. An LR reduction
/// shared by a literal and its wider pattern gives each a continuation in
/// the same already-recognized production.
pub(super) struct Spellings(Vec<Option<Rival>>);

#[derive(Clone, Copy)]
struct Rival {
    pattern: u16,
    shared_reduction: bool,
}

#[derive(Default)]
pub(super) struct Borrowed {
    pub widened: bool,
    pub continuations: Vec<u16>,
}

impl Spellings {
    pub(super) fn build(
        grammar: &PreparedGrammar,
        facts: &TokenFacts,
        automaton: &Automaton,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let count = grammar.tokens.len();
        budget.alloc(
            "lexgen",
            count,
            size_of::<Option<Rival>>() + size_of::<u16>(),
        )?;
        if facts.word.is_some() {
            return Ok(Self(vec![None; count]));
        }
        budget.work("lexgen", count)?;
        let word_start = |index: usize| {
            let start = facts.starts[index];
            if start == DEAD || facts.dfa.accepts[start as usize].is_some() {
                return Ok(false);
            }
            identifier_start(
                &grammar.tokens[index].rule,
                &facts.dfa,
                start,
                budget,
                "lexgen",
            )
        };
        let mut candidates = Vec::new();
        for (index, token) in grammar.tokens.iter().enumerate() {
            if !token.from_string && !token.visibility.visible() && word_start(index)? {
                candidates
                    .push(u16::try_from(index).map_err(|_| super::error("token exceeds u16"))?);
            }
        }
        let rank = |id: u16| {
            let token = &grammar.tokens[usize::from(id)];
            crate::lexer::rank(token.precedence, token.from_string, usize::from(id))
        };
        let mut owners: Vec<Option<Rival>> = vec![None; count];
        for (index, token) in grammar.tokens.iter().enumerate() {
            if !token.from_string || token.immediate || !word_start(index)? {
                continue;
            }
            for &other in &candidates {
                budget.work("lexgen", 1)?;
                if owners[index].is_none_or(|current| rank(other) > rank(current.pattern))
                    && facts
                        .dfa
                        .subset_of(facts.starts[index], facts.starts[usize::from(other)])?
                {
                    owners[index] = Some(Rival {
                        pattern: other,
                        shared_reduction: false,
                    });
                }
            }
        }
        if owners.iter().any(Option::is_some) {
            for state in &automaton.states {
                budget.work("lexgen", state.actions.len().saturating_add(1))?;
                for (literal, actions) in &state.actions {
                    if literal.kind != SymKind::Terminal
                        || !matches!(actions.as_slice(), [LrAction::Reduce { .. }])
                    {
                        continue;
                    }
                    let owner = &mut owners[usize::from(literal.index)];
                    let Some(owner) = owner.as_mut() else {
                        continue;
                    };
                    if owner.shared_reduction {
                        continue;
                    }
                    budget.work(
                        "lexgen",
                        state.actions.len().checked_ilog2().unwrap_or(0) as usize + 1,
                    )?;
                    if state
                        .actions
                        .binary_search_by_key(&Sym::terminal(owner.pattern), |(symbol, _)| *symbol)
                        .is_ok_and(|index| state.actions[index].1 == *actions)
                    {
                        owner.shared_reduction = true;
                    }
                }
            }
        }
        Ok(Self(owners))
    }

    /// Retain the receiver's admissions and reservations. A wider borrowed
    /// token cannot start on any byte that one of those tokens uses.
    #[allow(clippy::too_many_lines)]
    pub(super) fn apply(
        &self,
        punctuation: Punctuation,
        receiver: &TokenSet,
        donors: (&[TokenSet], &[bool]),
        (facts, separator_start): (&TokenFacts, u32),
        recognized: &mut Vec<u16>,
        budget: &Budget,
    ) -> Result<Borrowed, CompileError> {
        if !punctuation.widens_spellings() || self.0.iter().all(Option::is_none) {
            return Ok(Borrowed::default());
        }
        let (valid, reserved, externals) = (&receiver.0, &receiver.1, &receiver.2);
        let mut first_bytes_cache: HashMap<u16, [u64; 4]> = HashMap::new();
        let mut occupied = if separator_start == DEAD {
            [0; 4]
        } else {
            facts.dfa.first_bytes(separator_start)
        };
        budget.work("lexgen", (valid.len() + reserved.len()).saturating_mul(5))?;
        for &token in valid.iter().chain(reserved) {
            for (mask, first) in occupied
                .iter_mut()
                .zip(cached_first_bytes(&mut first_bytes_cache, facts, token, budget)?)
            {
                *mask |= first;
            }
        }
        let superset = if matches!(punctuation, Punctuation::NonWord) {
            let mut best: Option<&[u16]> = None;
            for ((donor_valid, donor_reserved, donor_externals), &observes) in
                donors.0.iter().zip(donors.1)
            {
                budget.work("lexgen", 1 + externals.len())?;
                if !observes
                    || donor_valid.len() <= valid.len()
                    || best.is_some_and(|cur| donor_valid.len() >= cur.len())
                    || donor_externals != externals
                {
                    continue;
                }
                budget.work(
                    "lexgen",
                    (valid.len() + reserved.len() + donor_valid.len())
                        .saturating_mul(donor_valid.len().checked_ilog2().unwrap_or(0) as usize + 5),
                )?;
                if !valid.iter().all(|t| donor_valid.binary_search(t).is_ok())
                    || !reserved.iter().all(|t| {
                        donor_valid.binary_search(t).is_ok()
                            || donor_reserved.binary_search(t).is_ok()
                    })
                {
                    continue;
                }
                let mut owns_pattern = false;
                let mut disjoint = true;
                for &token in donor_valid {
                    if valid.binary_search(&token).is_ok() {
                        continue;
                    }
                    if occupied
                        .iter()
                        .zip(cached_first_bytes(&mut first_bytes_cache, facts, token, budget)?)
                        .any(|(&admitted, extra)| admitted & extra != 0)
                    {
                        disjoint = false;
                        break;
                    }
                    owns_pattern |= self
                        .0
                        .iter()
                        .flatten()
                        .any(|owner| owner.pattern == token);
                }
                if disjoint && owns_pattern {
                    best = Some(donor_valid);
                }
            }
            best
        } else {
            None
        };
        budget.work(
            "lexgen",
            recognized
                .len()
                .saturating_mul(5 + valid.len() + reserved.len()),
        )?;
        let mut borrowed = Borrowed::default();
        for token in recognized.iter_mut() {
            if valid.binary_search(token).is_ok() || reserved.binary_search(token).is_ok() {
                continue;
            }
            if let Some(owner) = self.0[usize::from(*token)] {
                let keep = superset
                    .map_or(owner.shared_reduction, |dv| dv.binary_search(token).is_ok());
                if !keep
                    && occupied
                        .iter()
                        .zip(cached_first_bytes(
                            &mut first_bytes_cache,
                            facts,
                            owner.pattern,
                            budget,
                        )?)
                        .all(|(&admitted, wider)| admitted & wider == 0)
                {
                    *token = owner.pattern;
                    borrowed.widened = true;
                }
            }
        }
        if !borrowed.widened {
            let mut active = occupied;
            budget.work("lexgen", recognized.len().saturating_mul(5) + self.0.len())?;
            for &token in recognized.iter() {
                for (mask, first) in active
                    .iter_mut()
                    .zip(cached_first_bytes(&mut first_bytes_cache, facts, token, budget)?)
                {
                    *mask |= first;
                }
            }
            for (token_idx, owner) in self.0.iter().enumerate() {
                let Some(owner) = owner else {
                    continue;
                };
                let token =
                    u16::try_from(token_idx).map_err(|_| super::error("token exceeds u16"))?;
                let keep = superset.map_or(owner.shared_reduction, |dv| {
                    dv.binary_search(&token).is_ok() || dv.binary_search(&owner.pattern).is_err()
                });
                if !keep
                    && valid.binary_search(&owner.pattern).is_err()
                    && reserved.binary_search(&owner.pattern).is_err()
                    && !recognized.contains(&owner.pattern)
                    && active
                        .iter()
                        .zip(cached_first_bytes(
                            &mut first_bytes_cache,
                            facts,
                            owner.pattern,
                            budget,
                        )?)
                        .all(|(&admitted, wider)| admitted & wider == 0)
                {
                    budget.alloc("lexgen", 1, size_of::<u16>())?;
                    recognized.push(owner.pattern);
                    borrowed.widened = true;
                }
            }
        }
        if borrowed.widened {
            super::canonicalize(recognized, budget)?;
            budget.work("lexgen", self.0.len())?;
            for (token, owner) in self.0.iter().enumerate() {
                let Some(owner) = owner else {
                    continue;
                };
                let token = u16::try_from(token).map_err(|_| super::error("token exceeds u16"))?;
                let keep = superset
                    .map_or(owner.shared_reduction, |dv| dv.binary_search(&token).is_ok());
                if keep
                    && recognized.binary_search(&owner.pattern).is_ok()
                    && occupied
                        .iter()
                        .zip(cached_first_bytes(
                            &mut first_bytes_cache,
                            facts,
                            owner.pattern,
                            budget,
                        )?)
                        .all(|(&admitted, wider)| admitted & wider == 0)
                {
                    budget.alloc("lexgen", 1, size_of::<u16>())?;
                    borrowed.continuations.push(token);
                }
            }
            budget.alloc("lexgen", borrowed.continuations.len(), size_of::<u16>())?;
            recognized.extend_from_slice(&borrowed.continuations);
            super::canonicalize(recognized, budget)?;
        }
        Ok(borrowed)
    }
}

/// Memoized first-byte class mask for `token`: `Spellings::apply` probes the
/// same token across phases, so one 256-byte walk per distinct token within a
/// mode replaces repeated walks.
fn cached_first_bytes(
    cache: &mut HashMap<u16, [u64; 4]>,
    facts: &TokenFacts,
    token: u16,
    budget: &Budget,
) -> Result<[u64; 4], CompileError> {
    if let Some(&bytes) = cache.get(&token) {
        return Ok(bytes);
    }
    let start = facts.starts[usize::from(token)];
    let bytes = if start == DEAD {
        [0; 4]
    } else {
        facts.dfa.first_bytes(start)
    };
    budget.alloc("lexgen", 1, size_of::<(u16, [u64; 4])>())?;
    cache.insert(token, bytes);
    Ok(bytes)
}

fn widen_literal_prefixes(
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    compatible: &HashMap<(u16, u16), PrefixCompatibility>,
    (valid, error_tokens, word_conflicts): (&[u16], &[u16], &[bool]),
    available: &mut Vec<u16>,
    budget: &Budget,
) -> Result<(), CompileError> {
    let mut prefixes = Vec::new();
    for (&(compound, prefix), &relation) in compatible {
        budget.work("lexgen", 1 + available.len())?;
        if relation != PrefixCompatibility::SeparateModes
            || error_tokens.binary_search(&compound).is_err()
            || available.contains(&compound)
            || available.contains(&prefix)
        {
            continue;
        }
        let (Rule::String(short), Rule::String(long)) = (
            &grammar.tokens[usize::from(prefix)].rule,
            &grammar.tokens[usize::from(compound)].rule,
        ) else {
            continue;
        };
        for &token in valid {
            budget.work("lexgen", 1)?;
            let word = usize::from(token);
            if word_conflicts[word]
                && word_retains_prefix(
                    &facts.dfa,
                    facts.starts[word],
                    short.as_bytes(),
                    &long.as_bytes()[short.len()..],
                    budget,
                )?
            {
                budget.alloc("lexgen", 1, size_of::<u16>())?;
                prefixes.push(prefix);
                break;
            }
        }
    }
    if !prefixes.is_empty() {
        available.extend(prefixes);
        super::canonicalize(available, budget)?;
    }
    Ok(())
}

pub(super) struct ModeProvenance {
    literals: Vec<bool>,
    extras: Vec<bool>,
    closers: Vec<bool>,
    separator_closes: donors::SeparatorCloses,
    closer_donors: Vec<usize>,
}

impl ModeProvenance {
    pub(super) fn build(
        ctx: SeparatorCloseContext<'_>,
        facts: &TokenFacts,
        sets: &[TokenSet],
        observing: &[bool],
        portable: &[u16],
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let grammar = ctx.grammar;
        let n = grammar.tokens.len();
        budget.alloc("lexgen", n, 3 * size_of::<bool>())?;
        budget.work(
            "lexgen",
            grammar.extra_symbols.len() + portable.len() + grammar.externals.len(),
        )?;
        let mut literals = vec![false; n];
        let mut extras = vec![false; n];
        for symbol in &grammar.extra_symbols {
            if symbol.kind == SymKind::Terminal {
                extras[usize::from(symbol.index)] = true;
            }
        }
        for &id in portable {
            let i = usize::from(id);
            literals[i] = grammar.tokens[i].from_string;
        }
        for ext in &grammar.externals {
            if let Some(sym) = ext.internal
                && sym.kind == SymKind::Terminal
            {
                literals[usize::from(sym.index)] = false;
            }
        }
        let closers = paired_closers(grammar, &literals, facts, budget)?;
        let separator_closes = donors::separator_closes(&ctx, &closers, budget)?;
        budget.work("lexgen", sets.len())?;
        let mut closer_donors = Vec::new();
        for (idx, ((valid, _, externals), &observes)) in sets.iter().zip(observing).enumerate() {
            budget.work("lexgen", valid.len() + 1)?;
            if observes
                && !externals.is_empty()
                && valid.iter().any(|&id| closers[usize::from(id)])
            {
                budget.alloc("lexgen", 1, size_of::<usize>())?;
                closer_donors.push(idx);
            }
        }
        Ok(Self {
            literals,
            extras,
            closers,
            separator_closes,
            closer_donors,
        })
    }

    fn separator_loan(
        &self,
        externals: &[SymbolId],
        budget: &Budget,
    ) -> Result<Option<u16>, CompileError> {
        if self.separator_closes.is_empty() {
            return Ok(None);
        }
        let lookup_work = 1 + self.separator_closes.len().checked_ilog2().unwrap_or(0) as usize;
        budget.work("lexgen", externals.len().saturating_mul(lookup_work))?;
        let mut loan = None;
        for id in externals {
            match self.separator_closes.get(id) {
                None => {}
                Some(Some(closer)) if loan.is_none_or(|seen| seen == *closer) => {
                    loan = Some(*closer);
                }
                Some(_) => return Ok(None),
            }
        }
        Ok(loan)
    }

    fn closer_loans(
        &self,
        index: usize,
        sets: &[TokenSet],
        facts: &TokenFacts,
        budget: &Budget,
    ) -> Result<BTreeSet<u16>, CompileError> {
        let mut borrowed = BTreeSet::new();
        let (valid, reserved, externals) = &sets[index];
        budget.work("lexgen", valid.len() + 1)?;
        if externals.len() <= 1 || valid.iter().all(|&id| self.extras[usize::from(id)]) {
            return Ok(borrowed);
        }
        for &donor in &self.closer_donors {
            let (other, other_reserved, mask) = &sets[donor];
            budget.work("lexgen", 1 + reserved.len())?;
            if other_reserved != reserved {
                continue;
            }
            let subset_donor = mask.len() < externals.len()
                && other.len() > valid.len()
                && {
                    budget.work(
                        "lexgen",
                        mask.len().saturating_mul(16) + valid.len().saturating_mul(16),
                    )?;
                    mask.iter().all(|id| externals.binary_search(id).is_ok())
                        && valid.iter().all(|id| other.binary_search(id).is_ok())
                };
            let same_mask_donor = !subset_donor && mask == externals && {
                budget.work(
                    "lexgen",
                    other
                        .len()
                        .saturating_mul(valid.len().checked_ilog2().unwrap_or(0) as usize + 2),
                )?;
                other.iter().all(|&tok| {
                    let ti = usize::from(tok);
                    (self.literals[ti] && !facts.keywords[ti] && !facts.word_like[ti])
                        || valid.binary_search(&tok).is_ok()
                })
            };
            if !subset_donor && !same_mask_donor {
                continue;
            }
            let search = 1
                + borrowed
                    .len()
                    .saturating_add(other.len())
                    .checked_ilog2()
                    .unwrap_or(0) as usize;
            budget.work("lexgen", other.len().saturating_mul(search))?;
            for &id in other {
                if self.closers[usize::from(id)] && !borrowed.contains(&id) {
                    budget.alloc("lexgen", 1, 64)?;
                    borrowed.insert(id);
                }
            }
        }
        Ok(borrowed)
    }

    fn widened_tokens(
        &self,
        index: usize,
        ctx: &ModeInputs<'_>,
        shared_doubles: &[u16],
        recognized: &[u16],
        budget: &Budget,
    ) -> Result<Vec<u16>, CompileError> {
        let (valid, _, externals) = &ctx.sets[index];
        let sep_loan = self.separator_loan(externals, budget)?;
        let borrowed = self.closer_loans(index, ctx.sets, ctx.facts, budget)?;
        budget.alloc("lexgen", recognized.len(), size_of::<u16>())?;
        budget.work(
            "lexgen",
            recognized.len().saturating_mul(
                2 + shared_doubles.len()
                    + valid.len()
                    + (valid.len().checked_ilog2().unwrap_or(0) as usize)
                    + (borrowed.len().checked_ilog2().unwrap_or(0) as usize),
            ),
        )?;
        let mut widened = Vec::new();
        for &tok in recognized {
            if valid.binary_search(&tok).is_err()
                && !shared_doubles.contains(&tok)
                && sep_loan != Some(tok)
                && !borrowed.contains(&tok)
                && !is_prefix_of_valid(ctx.grammar, valid, tok)
            {
                widened.push(tok);
            }
        }
        widened.sort_unstable();
        widened.dedup();
        Ok(widened)
    }
}

fn is_prefix_of_valid(grammar: &PreparedGrammar, valid: &[u16], tok: u16) -> bool {
    let borrowed = &grammar.tokens[usize::from(tok)];
    if !matches!(&borrowed.rule, Rule::String(_)) {
        return false;
    }
    valid.iter().any(|&local_id| {
        let local = &grammar.tokens[usize::from(local_id)];
        local.precedence >= borrowed.precedence
            && local.immediate == borrowed.immediate
            && matches!(
                &local.rule,
                Rule::String(other_text) if residual(other_text, &borrowed.rule).is_some()
            )
    })
}

fn paired_closers(
    grammar: &PreparedGrammar,
    literals: &[bool],
    facts: &TokenFacts,
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    budget.alloc("lexgen", literals.len(), size_of::<bool>())?;
    let mut closers = vec![false; literals.len()];
    let pair = |open: Sym, close: Sym| {
        if open.kind != SymKind::Terminal || close.kind != SymKind::Terminal || open == close {
            return None;
        }
        let (open, close) = (usize::from(open.index), usize::from(close.index));
        (literals[open]
            && literals[close]
            && !facts.word_like[open]
            && !facts.word_like[close])
            .then_some((open, close))
    };
    for variable in &grammar.variables {
        let mut pairs = BTreeSet::new();
        for production in &variable.productions {
            budget.work(
                "lexgen",
                1 + pairs.len().checked_ilog2().unwrap_or(0) as usize,
            )?;
            if let [open, close] = production.steps.as_slice()
                && let Some(p) = pair(open.symbol, close.symbol)
            {
                budget.alloc("lexgen", 1, 64)?;
                pairs.insert(p);
            }
        }
        if pairs.is_empty() {
            continue;
        }
        for production in &variable.productions {
            budget.work(
                "lexgen",
                1 + pairs.len().checked_ilog2().unwrap_or(0) as usize,
            )?;
            if let [open, _, .., close] = production.steps.as_slice()
                && let Some(p) = pair(open.symbol, close.symbol)
                && pairs.contains(&p)
            {
                closers[p.1] = true;
            }
        }
    }
    Ok(closers)
}

pub(super) struct ModeInputs<'a> {
    pub(super) grammar: &'a PreparedGrammar,
    pub(super) facts: &'a mut TokenFacts,
    pub(super) sets: &'a [TokenSet],
    pub(super) follow: &'a Follow,
    pub(super) compatible: &'a HashMap<(u16, u16), PrefixCompatibility>,
    pub(super) adjacent: &'a HashSet<(u16, u16)>,
    pub(super) separator_start: u32,
    pub(super) separator_tokens: &'a [bool],
    pub(super) word_conflicts: &'a [bool],
    pub(super) spellings: &'a Spellings,
    pub(super) punctuation: &'a [Punctuation],
    pub(super) guarded: &'a [u16],
    pub(super) error_tokens: &'a [u16],
    pub(super) portable: &'a [u16],
    pub(super) caller_bound: &'a [u16],
    pub(super) literal_twins: &'a donors::LiteralTwins,
    pub(super) cohorts: &'a [donors::Cohort],
    pub(super) donors: &'a donors::Restricted<'a>,
    pub(super) pattern_loans: &'a super::pattern_loans::PatternLoans,
    pub(super) provenance: &'a ModeProvenance,
    pub(super) root_tokens: &'a [u16],
    pub(super) unconditional_scanning: bool,
    pub(super) has_nul: bool,
}

fn mode_boundary(
    (recognized, reserved): (&[u16], &[u16]),
    (keywords, separator_tokens, portable): (&[bool], &[bool], &[u16]),
    word: Option<usize>,
    budget: &Budget,
) -> Result<Vec<u16>, CompileError> {
    let mut boundary = Vec::new();
    let mut extracted = false;
    for &id in recognized.iter().chain(reserved) {
        budget.work("lexgen", 1 + portable.len())?;
        let index = usize::from(id);
        extracted |= keywords[index];
        if !keywords[index]
            && (separator_tokens[index] || word == Some(index) || !portable.contains(&id))
        {
            boundary.push(id);
        }
    }
    if extracted && let Some(word) = word {
        boundary.push(u16::try_from(word).unwrap_or(u16::MAX));
    }
    super::canonicalize(&mut boundary, budget)?;
    Ok(boundary)
}

fn mode_eof(
    grammar: &PreparedGrammar,
    valid: &[u16],
    admits_end: bool,
    cohort: Option<&donors::Cohort>,
    has_nul: bool,
    budget: &Budget,
) -> Result<Eof, CompileError> {
    // At physical EOF an admitted END preempts the zero byte. Otherwise a
    // local literal NUL may observe EOF without consuming a source byte.
    // Borrow END only from the same conflict-compatible lexical cohort.
    if has_nul {
        budget.work("lexgen", valid.len())?;
    }
    Ok(
        if !admits_end
            && cohort.is_some_and(|c| !c.admits_end)
            && has_nul
            && valid
                .iter()
                .any(|&id| grammar.tokens[usize::from(id)].literal_nul())
        {
            Eof::LiteralNul
        } else if !grammar.externals.is_empty() && !admits_end {
            Eof::Reject
        } else {
            Eof::End
        },
    )
}

pub(super) fn build_ordinary_mode(
    index: usize,
    admits_end: bool,
    plain: &[bool],
    ctx: &mut ModeInputs<'_>,
    budget: &Budget,
) -> Result<(Mode, donors::BoundaryKey, super::unified_dfa::ModeTokenSpec), CompileError> {
    let (valid, _, externals) = &ctx.sets[index];
    budget.alloc("lexgen", ctx.portable.len(), size_of::<u16>())?;
    budget.work("lexgen", ctx.portable.len())?;
    let mut available = ctx.portable.to_vec();
    ctx.donors
        .filter(index, externals, &mut available, ctx.cohorts.get(index), budget)?;
    budget.work("lexgen", ctx.caller_bound.len())?;
    let mode_id = u16::try_from(index).unwrap_or(u16::MAX);
    for &compound in ctx.caller_bound {
        if ctx.follow.shifted.contains(&(compound, mode_id)) {
            budget.alloc("lexgen", 1, size_of::<u16>())?;
            available.push(compound);
        }
    }
    let literal = literal_keywords(valid, ctx.facts.word, ctx.word_conflicts);
    if literal {
        widen_literal_prefixes(
            ctx.grammar,
            ctx.facts,
            ctx.compatible,
            (valid, ctx.error_tokens, ctx.word_conflicts),
            &mut available,
            budget,
        )?;
    }
    let keywords = if literal { plain } else { &ctx.facts.keywords };
    // Scanner observations after separators can cover the same extent.
    let prefix_extras = if externals.is_empty() && !ctx.unconditional_scanning {
        ctx.follow.extras.as_slice()
    } else {
        &[]
    };
    let shared_doubles = shared_doubles(
        ctx.punctuation[index],
        (ctx.facts, ctx.separator_tokens, &ctx.follow.extras),
        (valid, externals, &available, ctx.portable),
        (ctx.sets, &ctx.follow.observing),
        ctx.compatible,
        budget,
    )?;
    if !shared_doubles.is_empty() {
        for &sd in &shared_doubles {
            if !available.contains(&sd) {
                available.push(sd);
            }
        }
        super::canonicalize(&mut available, budget)?;
    }
    let mut recognized = super::recognized(
        ctx.grammar,
        &ctx.facts.dfa,
        &ctx.facts.starts,
        ctx.separator_start,
        valid,
        &available,
        ctx.facts.word,
        ctx.compatible,
        ctx.adjacent,
        &ctx.follow.shifted,
        mode_id,
        &shared_doubles,
        ctx.cohorts.get(index),
        prefix_extras,
        budget,
    )?;
    ctx.literal_twins.retain(
        ctx.cohorts.get(index),
        ctx.error_tokens,
        valid,
        &mut recognized,
        budget,
    )?;
    // Widening can make the word recognizable in an error context, but
    // only actually admitted keywords (plus explicit reserved sets below)
    // may replace it. Recognition is not syntactic acceptance.
    budget.work(
        "lexgen",
        recognized
            .len()
            .saturating_mul(valid.len().checked_ilog2().unwrap_or(0) as usize + 1),
    )?;
    recognized.retain(|token| !keywords[usize::from(*token)] || valid.binary_search(token).is_ok());
    let borrowed = ctx.spellings.apply(
        ctx.punctuation[index],
        &ctx.sets[index],
        (ctx.sets, &ctx.follow.observing),
        (ctx.facts, ctx.separator_start),
        &mut recognized,
        budget,
    )?;
    let pattern_widened = ctx.pattern_loans.apply(index, &mut recognized, budget)?;
    finalize_ordinary_mode(
        index,
        admits_end,
        &mut recognized,
        (&borrowed.continuations, &shared_doubles, borrowed.widened || pattern_widened),
        (plain, literal),
        ctx,
        budget,
    )
}

fn finalize_ordinary_mode(
    index: usize,
    admits_end: bool,
    recognized: &mut Vec<u16>,
    (continuations, shared_doubles, widened): (&[u16], &[u16], bool),
    (plain, literal): (&[bool], bool),
    ctx: &mut ModeInputs<'_>,
    budget: &Budget,
) -> Result<(Mode, donors::BoundaryKey, super::unified_dfa::ModeTokenSpec), CompileError> {
    let (valid, reserved, externals) = &ctx.sets[index];
    // Match the ordinary recognizer actually assembled below, including
    // implicit word boundaries introduced by extraction or reservations.
    // Portable terminals may differ; contextual and separator tokens may not.
    budget.alloc(
        "lexgen",
        recognized.len() + reserved.len() + 1,
        size_of::<u16>(),
    )?;
    recovery::restrict_guarded_literals(recognized, ctx.guarded, valid, budget)?;
    let facts = &mut *ctx.facts;
    let keywords = if literal { plain } else { &facts.keywords };
    let boundary = mode_boundary(
        (recognized, reserved),
        (keywords, ctx.separator_tokens, ctx.portable),
        facts.word,
        budget,
    )?;
    let (mut mode, mut spec) = super::assemble(
        ctx.grammar,
        &mut facts.dfa,
        &facts.seeds,
        &facts.separator_seeds,
        facts.word,
        (
            recognized,
            reserved,
            Some(super::RecognitionPriority {
                admitted: valid,
                entry: ctx.root_tokens,
                continuations,
            }),
        ),
        keywords,
        false,
        budget,
    )?;
    spec.strict_valid.clone_from(valid);
    spec.external_mask.clone_from(externals);
    spec.only_punctuation = ctx.punctuation[index].only_punctuation();
    spec.widened_tokens =
        ctx.provenance
            .widened_tokens(index, ctx, shared_doubles, recognized, budget)?;
    mode.recheck_rejected = ctx.punctuation[index].only_punctuation() && !widened;
    mode.eof = mode_eof(
        ctx.grammar,
        valid,
        admits_end,
        ctx.cohorts.get(index),
        ctx.has_nul,
        budget,
    )?;
    let key = (
        boundary,
        mode.word_allowed,
        mode.word_allowed_after_separator,
    );
    Ok((mode, key, spec))
}
