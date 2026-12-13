//! Context-aware UTF-8 token compiler. Unicode HIR -> byte NFA ->
//! globally shared DFA modes -> bounded minimization -> dense runtime tables.
//! No regular-expression library or Unicode table is needed by the runtime.

mod dfa;
mod donors;
mod facts;
mod nfa;
mod pattern;
mod pattern_loans;
mod receiver;
mod recovery;
pub(crate) mod regex;
mod separators;
mod unified_dfa;
pub(crate) use separators::{WordInteractions, merge_conflicts_with_budget};

use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Rule, Sym, SymKind};
use crate::language::SymbolId;
use crate::lexer::{DEAD, Eof, LexTables, Mode};
use crate::lr::{Automaton, LrAction};
use crate::parse::deferred::DeferredTables;
use crate::scan::ScannerConfig;
use crate::table::Action;
use crate::vocab::Vocab;
use dfa::{Config, Dfa};
use facts::TokenFacts;
use receiver::residual;
use std::collections::{HashMap, HashSet};

/// Lexer build output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LexBuild {
    /// Runtime lexer tables (accepting public symbol ids).
    pub tables: LexTables,
    /// Lex mode of each automaton state (same indexing as `Automaton::states`).
    pub state_modes: Vec<u16>,
    /// Public symbols admitted during recovery, including END and externals.
    pub recovery_symbols: Vec<SymbolId>,
}

fn error(detail: impl Into<String>) -> CompileError {
    CompileError::new("lexgen", detail)
}

fn named_error(name: &str, error: CompileError) -> CompileError {
    if error.kind == crate::compile::CompileErrorKind::Resource {
        return error;
    }
    CompileError::new("lexgen", format!("token {name:?}: {}", error.detail))
}

// Admitted terminals, reserved keywords, and the external-validity signature.
type TokenSet = (Vec<u16>, Vec<u16>, Vec<u16>);

fn coexists<'a>(
    sets: impl IntoIterator<Item = &'a TokenSet>,
    a: u16,
    b: u16,
    budget: &Budget,
) -> Result<bool, CompileError> {
    for (valid, _, _) in sets {
        budget.work(
            "lexgen",
            1 + 2 * (valid.len().checked_ilog2().unwrap_or(0) as usize + 1),
        )?;
        if valid.binary_search(&a).is_ok() && valid.binary_search(&b).is_ok() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn intern_set(
    set: &TokenSet,
    sets: &mut Vec<TokenSet>,
    indices: &mut HashMap<TokenSet, u16>,
    budget: &Budget,
) -> Result<u16, CompileError> {
    let width = set
        .0
        .len()
        .saturating_add(set.1.len())
        .saturating_add(set.2.len());
    // Hash and compare the complete key; the map is never iterated for output.
    // Mode numbers still follow first occurrence in automaton state order.
    budget.work("lexgen", width.saturating_mul(2).saturating_add(1))?;
    if let Some(&mode) = indices.get(set) {
        return Ok(mode);
    }
    let mode = u16::try_from(sets.len()).map_err(|_| error("more than 65536 lexical modes"))?;
    budget.work("lexgen", width.saturating_mul(3))?;
    budget.alloc("lexgen", width.saturating_mul(2), size_of::<u16>())?;
    if indices.len() == indices.capacity() {
        budget.work("lexgen", indices.len())?;
        for key in indices.keys() {
            budget.work(
                "lexgen",
                key.0
                    .len()
                    .saturating_add(key.1.len())
                    .saturating_add(key.2.len()),
            )?;
        }
        budget.alloc(
            "lexgen",
            indices.len().max(4).saturating_mul(2),
            size_of::<(TokenSet, u16)>() * 2,
        )?;
        indices.reserve(1);
    }
    if sets.len() == sets.capacity() {
        let additional = sets.capacity().max(4);
        budget.alloc(
            "lexgen",
            sets.len().saturating_add(additional),
            size_of::<TokenSet>(),
        )?;
        sets.reserve_exact(additional);
    }
    indices.insert(set.clone(), mode);
    sets.push(set.clone());
    Ok(mode)
}

fn canonicalize(tokens: &mut Vec<u16>, budget: &Budget) -> Result<(), CompileError> {
    // LR action/reservation maps already yield distinct ascending token ids.
    budget.work("lexgen", tokens.len())?;
    if tokens.windows(2).all(|pair| pair[0] < pair[1]) {
        return Ok(());
    }
    budget.work(
        "lexgen",
        tokens
            .len()
            .saturating_mul(tokens.len().checked_ilog2().unwrap_or(0) as usize + 2),
    )?;
    tokens.sort_unstable();
    tokens.dedup();
    Ok(())
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn variant(
    grammar: &PreparedGrammar,
    valid: &[u16],
    reserved: &[u16],
    seeds: &[Config],
    keywords: &[bool],
    word: Option<usize>,
    preferred: Option<RecognitionPriority<'_>>,
    skipped: bool,
    budget: &Budget,
) -> Result<
    (
        Vec<Config>,
        Vec<Config>,
        bool,
        Vec<unified_dfa::ModeTokenEntry>,
    ),
    CompileError,
> {
    budget.work(
        "lexgen",
        reserved
            .len()
            .saturating_mul(valid.len())
            .saturating_add(valid.len()),
    )?;
    budget.alloc(
        "lexgen",
        valid.len().saturating_add(reserved.len()).saturating_add(1),
        size_of::<Config>(),
    )?;
    budget.work(
        "lexgen",
        preferred
            .map_or(0, |p| {
                p.admitted.len() + p.entry.len() + p.continuations.len()
            })
            .saturating_mul(valid.len() + reserved.len() + 1),
    )?;
    let context_rank_of = |index: usize| -> u8 {
        if let Some(p) = preferred {
            let tid = u16::try_from(index).unwrap_or(u16::MAX);
            if p.admitted.contains(&tid) {
                2
            } else {
                u8::from(
                    p.entry.contains(&tid)
                        || p.continuations.contains(&tid)
                        || matches!(
                            grammar.tokens[index].visibility,
                            crate::grammar::Visibility::Named | crate::grammar::Visibility::Hidden
                        ),
                )
            }
        } else {
            0
        }
    };
    let ranked = |index: usize| {
        let mut seed = seeds[index];
        if preferred.is_some() {
            seed.preference =
                facts::preference(grammar.tokens[index].immediate, context_rank_of(index));
        }
        seed
    };
    let mut ordinary = Vec::new();
    let mut extracted = Vec::new();
    let mut entries = Vec::new();
    let mut word_allowed = false;
    for &index in valid
        .iter()
        .chain(reserved.iter().filter(|index| !valid.contains(index)))
    {
        let token_idx = index;
        let index = usize::from(index);
        if skipped && grammar.tokens[index].immediate {
            continue;
        }
        if Some(index) == word {
            word_allowed = true;
        }
        if keywords[index] {
            extracted.push(Config {
                keyword: true,
                ..seeds[index]
            });
            entries.push(unified_dfa::ModeTokenEntry {
                token_idx,
                is_keyword: true,
                context_rank: 0,
            });
        } else {
            ordinary.push(ranked(index));
            entries.push(unified_dfa::ModeTokenEntry {
                token_idx,
                is_keyword: false,
                context_rank: context_rank_of(index),
            });
        }
    }
    if !extracted.is_empty()
        && !word_allowed
        && let Some(word) = word
    {
        // The word is a boundary recognizer even in a keyword-only state.
        ordinary.push(ranked(word));
        entries.push(unified_dfa::ModeTokenEntry {
            token_idx: u16::try_from(word).unwrap_or(u16::MAX),
            is_keyword: false,
            context_rank: context_rank_of(word),
        });
    }
    Ok((ordinary, extracted, word_allowed, entries))
}

/// Lexical observations include the exact external-validity context.
fn intern_modes(
    automaton: &Automaton,
    tokens: usize,
    vocab: &Vocab,
    raw_external_ids: &[SymbolId],
    budget: &Budget,
) -> Result<(Vec<TokenSet>, Vec<u16>), CompileError> {
    budget.alloc("lexgen", automaton.states.len(), size_of::<u16>())?;
    budget.alloc("lexgen", raw_external_ids.len(), size_of::<u16>())?;
    let mut external_ids = raw_external_ids.to_vec();
    canonicalize(&mut external_ids, budget)?;
    let mut sets = Vec::new();
    let mut set_indices = HashMap::new();
    let mut state_modes = Vec::with_capacity(automaton.states.len());
    let mut set = (Vec::new(), Vec::new(), Vec::new());
    for state in &automaton.states {
        set.0.clear();
        set.1.clear();
        set.2.clear();
        budget.work(
            "lexgen",
            state.actions.len().saturating_add(state.reserved.len()),
        )?;
        for (tokens, len) in [
            (&mut set.0, state.actions.len()),
            (&mut set.1, state.reserved.len()),
            (&mut set.2, external_ids.len()),
        ] {
            if tokens.capacity() < len {
                budget.alloc("lexgen", len, size_of::<u16>())?;
                tokens.reserve_exact(len);
            }
        }
        for (sym, actions) in &state.actions {
            if actions.is_empty() {
                continue;
            }
            if sym.kind == SymKind::Terminal {
                if usize::from(sym.index) >= tokens {
                    return Err(error(format!("automaton references missing token {sym:?}")));
                }
                set.0.push(sym.index);
            }
            budget.work(
                "lexgen",
                1 + external_ids.len().checked_ilog2().unwrap_or(0) as usize,
            )?;
            if let Some(id) = vocab.id(*sym)
                && external_ids.binary_search(&id).is_ok()
            {
                budget.work("lexgen", set.2.len().saturating_add(1))?;
                if !set.2.contains(&id) {
                    set.2.push(id);
                }
            }
        }
        set.1.extend(
            state
                .reserved
                .iter()
                .filter(|s| s.kind == SymKind::Terminal)
                .map(|s| s.index),
        );
        canonicalize(&mut set.0, budget)?;
        canonicalize(&mut set.1, budget)?;
        canonicalize(&mut set.2, budget)?;
        state_modes.push(intern_set(&set, &mut sets, &mut set_indices, budget)?);
    }
    Ok((sets, state_modes))
}

/// What may follow each token in the automaton.
struct Follow {
    /// Modes whose real-state terminal actions observe a token choice.
    observing: Vec<bool>,
    /// Tokens spelled like punctuation: literals and visible anonymous ones.
    punctuation: Vec<usize>,
    /// Per token: the tokens valid in the modes its shifts lead to.
    following: Vec<HashSet<usize>>,
    /// Lexical rivals in parser successors and in the resolver's probe scopes.
    rivals: Vec<HashSet<usize>>,
    /// Lexical modes reachable by an actual shift of each token.
    shifted: HashSet<(u16, u16)>,
    /// Tokens shifted as extras.
    extras: Vec<usize>,
}

#[allow(clippy::too_many_lines)]
fn follow_relation(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    vocab: &Vocab,
    symbols: &[SymbolId],
    (sets, state_modes): (&[TokenSet], &[u16]),
    deferred: Option<&DeferredTables>,
    budget: &Budget,
) -> Result<Follow, CompileError> {
    budget.work("lexgen", grammar.tokens.len())?;
    budget.alloc(
        "lexgen",
        grammar.tokens.len(),
        size_of::<usize>() + 2 * size_of::<HashSet<usize>>(),
    )?;
    let punctuation: Vec<_> = grammar
        .tokens
        .iter()
        .enumerate()
        .filter_map(|(i, token)| {
            let info = &vocab.symbols[usize::from(symbols[i])];
            (!token.immediate && (token.from_string || (info.visible && !info.named))).then_some(i)
        })
        .collect();
    let mut following = vec![HashSet::new(); grammar.tokens.len()];
    let mut rivals = vec![HashSet::new(); grammar.tokens.len()];
    let mut followed_modes = HashSet::new();
    let mut probed_modes = HashSet::new();
    let mut extras = Vec::new();
    budget.alloc("lexgen", sets.len(), size_of::<bool>())?;
    let mut observing = vec![false; sets.len()];
    for (index, state) in automaton.states.iter().enumerate() {
        // Resolver-only rows describe a single lexical context. Their
        // self-shifts only select a lexer mode and establish no token adjacency.
        let probe = automaton.decision_base != 0 && index >= automaton.decision_base as usize;
        budget.work("lexgen", state.actions.len().saturating_add(1))?;
        let mut common = None;
        for (symbol, actions) in &state.actions {
            budget.work("lexgen", actions.len())?;
            if symbol.kind != SymKind::Terminal {
                continue;
            }
            for action in actions {
                // A common reduction or extra-frame return does not observe
                // which lookahead matched. Such rows cannot establish that
                // conflicting token languages coexist in an ordinary context.
                if !probe {
                    observing[usize::from(state_modes[index])] |=
                        matches!(action, LrAction::Shift { .. } | LrAction::Deferred { .. })
                            || common.is_some_and(|previous| previous != *action);
                    common = Some(*action);
                }
                let shift = match *action {
                    LrAction::Shift { state, extra } => Some((state, extra)),
                    LrAction::Deferred { decision } if let Some(deferred) = deferred => {
                        let plan = deferred
                            .plans
                            .get(decision as usize)
                            .map_err(|_| error("missing lexical follower decision"))?;
                        budget.work("lexgen", plan.actions.len())?;
                        plan.actions.iter().find_map(|action| match action {
                            Action::Shift { state, extra } => Some((*state, *extra)),
                            _ => None,
                        })
                    }
                    _ => None,
                };
                if !probe && let Some((_, true)) = shift {
                    let index = usize::from(symbol.index);
                    if !extras.contains(&index) {
                        budget.alloc("lexgen", 1, size_of::<usize>())?;
                        extras.push(index);
                    }
                }
                if let Some((target, false)) = shift {
                    let pair = (symbol.index, state_modes[target as usize]);
                    let observed = if probe {
                        &mut probed_modes
                    } else {
                        &mut followed_modes
                    };
                    budget.work("lexgen", 1)?;
                    if observed.contains(&pair) {
                        continue;
                    }
                    if observed.len() == observed.capacity() {
                        budget.work("lexgen", observed.len())?;
                        budget.alloc(
                            "lexgen",
                            observed.len().max(4).saturating_mul(2),
                            size_of::<(u16, u16)>() * 2,
                        )?;
                        observed.reserve(1);
                    }
                    observed.insert(pair);
                    let valid = &sets[usize::from(pair.1)].0;
                    let count = valid.len().saturating_mul(1 + usize::from(!probe));
                    budget.work("lexgen", count)?;
                    budget.alloc("lexgen", count, size_of::<usize>() * 2)?;
                    if !probe {
                        following[usize::from(symbol.index)]
                            .extend(valid.iter().map(|&token| usize::from(token)));
                    }
                    rivals[usize::from(symbol.index)]
                        .extend(valid.iter().map(|&token| usize::from(token)));
                }
            }
        }
    }
    Ok(Follow {
        observing,
        punctuation,
        following,
        rivals,
        shifted: followed_modes,
        extras,
    })
}

/// Some token that may follow `other` accepts a nonempty prefix of the
/// residual: splitting the compound after `other` is a legal route.
fn splits(
    facts: &TokenFacts,
    following: &HashSet<usize>,
    suffix: &str,
) -> Result<bool, CompileError> {
    for &next in following {
        if facts
            .dfa
            .overlaps_nonempty_prefix(facts.starts[next], suffix.as_bytes())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Tokens a compatible lexical mode may recognize beside its own valid ones.
fn portable_tokens(
    grammar: &PreparedGrammar,
    vocab: &Vocab,
    facts: &TokenFacts,
    sets: &[&TokenSet],
    follow: &Follow,
    budget: &Budget,
) -> Result<(Vec<u16>, Vec<u16>), CompileError> {
    // A contextual regexp must not swallow punctuation from an unrelated
    // lexical mode during recovery. Visibility/aliases do not describe this
    // relation: a disjoint hidden newline is recoverable, a named greedy run
    // overlapping an isolated delimiter is not. Word tokens retain keyword
    // extraction. All relations are computed from grammar data, before pruning.
    for variable in &grammar.variables {
        budget.work("lexgen", variable.productions.len())?;
        for production in &variable.productions {
            budget.work("lexgen", production.steps.len())?;
            budget.alloc("lexgen", production.steps.len(), size_of::<Sym>() * 2)?;
        }
    }
    let anonymous_aliases: HashSet<_> = grammar
        .variables
        .iter()
        .flat_map(|variable| &variable.productions)
        .flat_map(|production| &production.steps)
        .filter(|step| step.alias.as_ref().is_some_and(|alias| !alias.named))
        .map(|step| step.symbol)
        .collect();
    let starts = &facts.starts;
    let mut portable = Vec::new();
    let mut caller_bound = Vec::new();
    for (i, token) in grammar.tokens.iter().enumerate() {
        budget.work("lexgen", 1)?;
        budget.alloc("lexgen", 1, size_of::<u16>())?;
        let info = &vocab.symbols[usize::from(facts.symbols[i])];
        // Literal immediacy gates separator transitions, not mode sharing.
        // Regex content remains contextual: exporting it can steal a newline
        // from another mode's separator token.
        if (token.immediate && !token.from_string)
            || (!token.from_string
                && token.visibility != crate::grammar::Visibility::Named
                && info.visible
                && info.named)
        {
            continue;
        }
        let mut contextual = false;
        let mut probe_rival = false;
        let tid = u16::try_from(i).unwrap_or(u16::MAX);
        if (info.named || !info.visible)
            && Some(i) != facts.word
            && !anonymous_aliases.contains(&Sym::terminal(tid))
            && !token.from_string
        {
            for &other in &follow.punctuation {
                let oid = u16::try_from(other).unwrap_or(u16::MAX);
                if i == other || info.visible && coexists(sets.iter().copied(), tid, oid, budget)? {
                    continue;
                }
                if facts.dfa.intersects(starts[i], starts[other])? {
                    contextual = true;
                    break;
                }
            }
        }
        if let Rule::String(text) = &token.rule {
            // A compound delimiter from an unrelated lexical mode must not
            // erase a valid boundary between adjacent grammar tokens. A mode
            // admitting both spellings still uses ordinary longest-match:
            // recover_nested_compound pins both the opener and closer cases.
            for &other in &follow.punctuation {
                budget.work("lexgen", text.len())?;
                let Some(suffix) = residual(text, &grammar.tokens[other].rule) else {
                    continue;
                };
                let oid = u16::try_from(other).unwrap_or(u16::MAX);
                if coexists(sets.iter().copied(), tid, oid, budget)? {
                    continue;
                }
                if splits(facts, &follow.following[other], suffix)? {
                    contextual = true;
                    break;
                }
                probe_rival |= splits(facts, &follow.rivals[other], suffix)?;
            }
        }
        if !contextual {
            if probe_rival {
                caller_bound.push(tid);
            } else {
                portable.push(tid);
            }
        }
    }
    Ok((portable, caller_bound))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrefixCompatibility {
    /// No follower can consume the residual after the short spelling.
    Shared,
    /// A doubled spelling can be borrowed by an unrelated word mode.
    /// A receiver admitting the short spelling retains that observation.
    ForeignOnly,
    /// A doubled token whose split has no ordinary parser continuation.
    SinglePunctuation,
    /// The two spellings never share a mode and the short token has no
    /// grammar follower that can start the compound's residual.
    SeparateModes,
}

/// Classify coadmitted strict prefixes by the tokens that can split them.
fn compatible_prefixes(
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    sets: &[TokenSet],
    follow: &Follow,
    portable: &[u16],
    caller_bound: &[u16],
    budget: &Budget,
) -> Result<HashMap<(u16, u16), PrefixCompatibility>, CompileError> {
    let mut compatible = HashMap::new();
    for (&token, bound) in portable
        .iter()
        .map(|token| (token, false))
        .chain(caller_bound.iter().map(|token| (token, true)))
    {
        let Rule::String(text) = &grammar.tokens[usize::from(token)].rule else {
            continue;
        };
        'pair: for &other in &follow.punctuation {
            budget.work("lexgen", text.len())?;
            let Some(suffix) = residual(text, &grammar.tokens[other].rule) else {
                continue;
            };
            let oid = u16::try_from(other).unwrap_or(u16::MAX);
            if !coexists(sets, token, oid, budget)? {
                if bound {
                    budget.alloc(
                        "lexgen",
                        1,
                        size_of::<((u16, u16), PrefixCompatibility)>() * 2,
                    )?;
                    compatible.insert((token, oid), PrefixCompatibility::SeparateModes);
                }
                continue;
            }
            let doubled = text.strip_suffix(suffix) == Some(suffix);
            let follow_short = &follow.following[other];
            let admission = if !doubled {
                PrefixCompatibility::Shared
            } else if follow_short.contains(&other) || follow_short.contains(&usize::from(token)) {
                PrefixCompatibility::ForeignOnly
            } else {
                PrefixCompatibility::SinglePunctuation
            };
            for &next in &follow.rivals[other] {
                if !facts
                    .dfa
                    .overlaps_nonempty_prefix(facts.starts[next], suffix.as_bytes())?
                {
                    continue;
                }
                if !doubled || (next != other && next != usize::from(token)) {
                    continue 'pair;
                }
            }
            budget.alloc(
                "lexgen",
                1,
                size_of::<((u16, u16), PrefixCompatibility)>() * 2,
            )?;
            compatible.insert((token, oid), admission);
        }
    }
    Ok(compatible)
}

/// Tokens other than keyword candidates that share a complete spelling with
/// the word. Pattern candidates needed by a literal-keyword mode are plain
/// tokens globally. String keywords remain extractable in other modes.
fn demote_keywords(
    grammar: &PreparedGrammar,
    facts: &mut TokenFacts,
    sets: &[TokenSet],
    separator_tokens: &[bool],
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    // A state where the word is not valid lexes its keywords through the
    // word only if no other valid token shares a complete spelling with the
    // word; otherwise its keywords are plain literals there (CLI 0.25.10:
    // `run` beside `=`, `/=[0-9]/` or `/\d+/` lexes `runx` as `run` `x`; beside
    // `=;` or `;=`, which the word cannot spell, `runx` stays one word).
    let mut word_conflicts = vec![false; facts.starts.len()];
    let Some(word) = facts.word else {
        return Ok(word_conflicts);
    };
    for (index, conflict) in word_conflicts.iter_mut().enumerate() {
        budget.work("lexgen", 1)?;
        // An immediate token is no word conflict: it ties the word, keywords
        // still lex through the word and the immediate token outranks it (CLI
        // 0.25.10 scratch: `s/ge` with flags token.immediate(/[a-z]+/) lexes the
        // flags beside keyword `ge` with a word, the literal `ge` without one;
        // perl `s/a/b/ge` regex_option_for_substitution).
        if index != word && !facts.word_like[index] && !grammar.tokens[index].immediate {
            *conflict = facts
                .dfa
                .intersects(facts.starts[index], facts.starts[word])?;
        }
    }
    // Evidence (bg-250 scratch `kwf`, oracle): `/[tn]/` valid after `%` beside
    // `/[0-9]+/` and alone after `\`; `\tcol` lexes `\` `t` + identifier `col`,
    // not ERROR. The full Perl grammar built by the reference CLI agrees
    // (`"\tcol"`).
    for (valid, _, _) in sets {
        budget.work("lexgen", valid.len())?;
        // Introducing the word can consume a separator that a plain peer
        // would skip. Keep these keywords as ordinary tokens in every mode.
        if separator_tokens[word]
            && !u16::try_from(word).is_ok_and(|w| valid.contains(&w))
            && valid.iter().any(|&token| {
                let token = usize::from(token);
                !facts.word_like[token] && !grammar.tokens[token].immediate
            })
        {
            budget.work("lexgen", valid.len())?;
            for &token in valid {
                facts.keywords[usize::from(token)] = false;
            }
        }
        if receiver::literal_keywords(valid, Some(word), &word_conflicts) {
            for &token in valid {
                if !grammar.tokens[usize::from(token)].from_string {
                    facts.keywords[usize::from(token)] = false;
                }
            }
        }
    }
    Ok(word_conflicts)
}

/// Extend the mode's vocabulary without changing which tokens it can shift.
#[allow(clippy::too_many_lines)]
fn recognized(
    ctx: &receiver::ModeInputs<'_>,
    mode: u16,
    portable: &[u16],
    shared_doubles: &[u16],
    budget: &Budget,
) -> Result<Vec<u16>, CompileError> {
    let index = usize::from(mode);
    let (valid, _, externals) = &ctx.sets[index];
    let grammar = ctx.grammar;
    let (dfa, starts, word) = (&ctx.facts.dfa, &ctx.facts.starts, ctx.facts.word);
    let separator_start = ctx.separator_start;
    let (compatible, adjacent, shifted) = (ctx.compatible, ctx.adjacent, &ctx.follow.shifted);
    let cohort = ctx.cohorts.get(index);
    let extras = if externals.is_empty() && !ctx.unconditional_scanning {
        ctx.follow.extras.as_slice()
    } else {
        &[]
    };
    let mut recognized = valid.clone();
    budget.work("lexgen", valid.len())?;
    let word_allowed = word.is_some_and(|w| u16::try_from(w).is_ok_and(|w| valid.contains(&w)));

    if !valid.iter().all(|&token| {
        starts[usize::from(token)] != DEAD
            && dfa.accepts[starts[usize::from(token)] as usize].is_none()
    }) {
        return Ok(recognized);
    }
    // A context requiring an error-excluded token remains isolated.
    for &token in portable {
        budget.work("lexgen", valid.len().saturating_add(1))?;
        let start = starts[usize::from(token)];
        if valid.contains(&token) || start == DEAD || dfa.accepts[start as usize].is_some() {
            continue;
        }
        // Keep a foreign prefix that the observing modes carry on its own.
        // When a foreign prefix exposes an admitted suffix, let the compound
        // compete below unless a production declares those literals adjacent.
        if word_allowed && let Rule::String(text) = &grammar.tokens[usize::from(token)].rule {
            let mut has_prefix = false;
            'prefixes: for &other in portable {
                budget.work(
                    "lexgen",
                    text.len().saturating_add(valid.len()).saturating_add(1),
                )?;
                if !valid.contains(&other)
                    && let Some(suffix) = residual(text, &grammar.tokens[usize::from(other)].rule)
                    && match compatible.get(&(token, other)) {
                        None => true,
                        Some(PrefixCompatibility::Shared) => cohort.is_some_and(|cohort| {
                            cohort.keeps_prefix(token, other, shifted.contains(&(token, mode)))
                        }),
                        Some(
                            PrefixCompatibility::ForeignOnly
                            | PrefixCompatibility::SinglePunctuation,
                        ) => false,
                        Some(PrefixCompatibility::SeparateModes) => {
                            !shifted.contains(&(token, mode))
                        }
                    }
                {
                    for &local in valid {
                        budget.work("lexgen", suffix.len().saturating_add(1))?;
                        if matches!(&grammar.tokens[usize::from(local)].rule,
                            Rule::String(literal) if literal.as_ref() == suffix)
                            && !adjacent.contains(&(other, local))
                        {
                            continue 'prefixes;
                        }
                    }
                    has_prefix = true;
                    break;
                }
            }
            if has_prefix {
                continue;
            }
        }
        let mut compatible_token = true;
        'classes: for class in 0..dfa.width {
            budget.work("lexgen", 1)?;
            if dfa.rows[start as usize][class] == DEAD {
                continue;
            }
            if separator_start != DEAD && dfa.rows[separator_start as usize][class] != DEAD {
                compatible_token = false;
                break;
            }
            for &other in valid {
                budget.work("lexgen", 1)?;
                if dfa.rows[starts[usize::from(other)] as usize][class] == DEAD {
                    continue;
                }
                let local = &grammar.tokens[usize::from(other)];
                let borrowed = &grammar.tokens[usize::from(token)];
                if !local.from_string
                    && borrowed.from_string
                    && borrowed.precedence <= local.precedence
                    && let Rule::String(text) = &borrowed.rule
                {
                    budget.work("lexgen", extras.len())?;
                    if extras.contains(&usize::from(other))
                        && strict_extra_prefix(
                            dfa,
                            starts[usize::from(other)],
                            text.as_bytes(),
                            budget,
                        )?
                    {
                        continue;
                    }
                }
                let (Rule::String(text), Rule::String(other_text)) = (
                    &grammar.tokens[usize::from(token)].rule,
                    &grammar.tokens[usize::from(other)].rule,
                ) else {
                    compatible_token = false;
                    break 'classes;
                };
                budget.work("lexgen", text.len().min(other_text.len()).saturating_mul(2))?;
                // An admitted longer literal still wins by length when it
                // matches at the same boundary with at least this precedence.
                if local.precedence >= borrowed.precedence
                    && local.immediate == borrowed.immediate
                    && residual(other_text, &borrowed.rule).is_some()
                {
                    continue;
                }
                if !(text.starts_with(other_text.as_ref()) || other_text.starts_with(text.as_ref()))
                {
                    continue;
                }
                let compatible_prefix = match compatible.get(&(token, other)) {
                    Some(PrefixCompatibility::Shared) => true,
                    Some(PrefixCompatibility::SinglePunctuation) => {
                        budget.work("lexgen", shared_doubles.len())?;
                        shared_doubles.contains(&token)
                            && !adjacent.contains(&(other, other))
                            && !adjacent.contains(&(other, token))
                    }
                    _ => false,
                };
                if !compatible_prefix {
                    compatible_token = false;
                    break 'classes;
                }
            }
        }
        if compatible_token {
            recognized.push(token);
        }
    }
    if !valid.is_empty()
        && ctx.follow.observing[index]
        && let Some(cohort) = cohort
    {
        cohort.include_prefixes(&ctx.alphabet.prefixes, &mut recognized, budget)?;
    }
    canonicalize(&mut recognized, budget)?;
    Ok(recognized)
}

/// The caller checks lexical precedence so a complete extra wins by length.
/// The shorter literal gives the receiver a token when continuation fails.
fn strict_extra_prefix(
    dfa: &Dfa,
    mut state: u32,
    bytes: &[u8],
    budget: &Budget,
) -> Result<bool, CompileError> {
    for &byte in bytes {
        budget.work("lexgen", 1)?;
        state = dfa.rows[state as usize][usize::from(dfa.classes[usize::from(byte)])];
        if state == DEAD || dfa.accepts[state as usize].is_some() {
            return Ok(false);
        }
    }
    dfa.intersects(state, state)
}

/// One lexical mode's starts. A `nonempty` mode (recovery) never accepts an
/// empty token: it could not progress.
type ModeTokens<'a> = (&'a [u16], &'a [u16], Option<RecognitionPriority<'a>>);

#[derive(Clone, Copy)]
struct RecognitionPriority<'a> {
    admitted: &'a [u16],
    entry: &'a [u16],
    continuations: &'a [u16],
}

#[allow(clippy::too_many_arguments)]
fn assemble(
    grammar: &PreparedGrammar,
    dfa: &mut Dfa,
    seeds: &[Config],
    separator_seeds: &[Config],
    word: Option<usize>,
    (valid, reserved, preferred): ModeTokens<'_>,
    keywords: &[bool],
    nonempty: bool,
    budget: &Budget,
) -> Result<(Mode, unified_dfa::ModeTokenSpec), CompileError> {
    let (mut ordinary, extracted, word_allowed, start_tokens) = variant(
        grammar, valid, reserved, seeds, keywords, word, preferred, false, budget,
    )?;
    let (mut after, extracted_after, word_allowed_after_separator, after_tokens) = variant(
        grammar, valid, reserved, seeds, keywords, word, preferred, true, budget,
    )?;
    let has_keywords = !extracted.is_empty();
    if nonempty {
        for config in ordinary.iter_mut().chain(&mut after) {
            config.nonempty = true;
        }
    }
    budget.alloc("lexgen", after.len(), size_of::<Config>())?;
    let start = dfa.separated_start(ordinary, after.clone(), separator_seeds)?;
    let mode = Mode {
        start,
        after_separator: dfa.start(after)?,
        keywords: dfa.start(extracted)?,
        keywords_after_separator: dfa.start(extracted_after)?,
        word_allowed,
        word_allowed_after_separator,
        separators: false,
        eof: Eof::End,
        invalid_atoms: true,
        recheck_rejected: false,
    };
    let spec = unified_dfa::ModeTokenSpec {
        start_tokens,
        after_tokens,
        strict_valid: Vec::new(),
        widened_tokens: Vec::new(),
        external_mask: Vec::new(),
        has_keywords,
        word_allowed,
        only_punctuation: false,
        is_error_mode: nonempty,
        is_word_mode: false,
    };
    Ok((mode, spec))
}

/// Minimize the DFA and lay out the runtime tables.
#[allow(clippy::too_many_arguments)]
fn compact(
    mut dfa: Dfa,
    mut modes: Vec<Mode>,
    separator_start: u32,
    word: Option<SymbolId>,
    end: SymbolId,
    error_mode: u16,
    word_mode: Option<u16>,
    budget: &Budget,
) -> Result<LexTables, CompileError> {
    dfa.finish()?;
    dfa.prune_priorities()?;
    budget.alloc(
        "lexgen",
        modes.len().saturating_mul(4).saturating_add(1),
        size_of::<u32>(),
    )?;
    let mut roots = vec![separator_start];
    for mode in &modes {
        roots.extend([
            mode.start,
            mode.after_separator,
            mode.keywords,
            mode.keywords_after_separator,
        ]);
    }
    dfa.compact(&mut roots)?;
    let skipping = dfa.skipping_states()?;
    for (mode, roots) in modes.iter_mut().zip(roots[1..].as_chunks::<4>().0) {
        mode.start = roots[0];
        mode.after_separator = roots[1];
        mode.keywords = roots[2];
        mode.keywords_after_separator = roots[3];
        mode.separators = mode.start != DEAD && skipping[mode.start as usize];
    }
    budget.work(
        "lexgen",
        dfa.rows.len().saturating_mul(dfa.width).saturating_mul(2),
    )?;
    budget.alloc(
        "lexgen",
        dfa.rows.len().saturating_mul(dfa.width),
        size_of::<u32>() + size_of::<bool>(),
    )?;
    Ok(LexTables {
        modes,
        byte_classes: dfa.classes,
        class_count: dfa.width,
        transitions: dfa.rows.into_iter().flatten().collect(),
        skips: dfa.skips.into_iter().flatten().collect(),
        accepts: dfa.accepts,
        packed: None,
        separator_start: roots[0],
        word,
        end,
        error_mode,
        word_mode,
        ..LexTables::default()
    })
}

/// Build lexer tables using the complete compilation's shared permission.
/// A grammar with external symbols can have a scanner at assembly time, so
/// this entry point uses conservative receiver selection for those grammars.
/// # Errors
/// An unsupported token pattern, missing public id or bounded NFA/DFA
/// construction refusal, always naming the stage and offending fact, or the
/// original shared resource refusal.
pub fn build_with_budget(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    vocab: &Vocab,
    budget: &Budget,
) -> Result<LexBuild, CompileError> {
    build(grammar, automaton, vocab, None, None, budget)
}

fn compute_admits_end(
    automaton: &Automaton,
    state_modes: &[u16],
    set_count: usize,
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    budget.alloc("lexgen", set_count, size_of::<bool>())?;
    let mut admits_end = vec![false; set_count];
    for (state, &mode) in automaton.states.iter().zip(state_modes) {
        budget.work(
            "lexgen",
            state.actions.len().checked_ilog2().unwrap_or(0) as usize + 1,
        )?;
        if state
            .actions
            .binary_search_by_key(&Sym::END, |(symbol, _)| *symbol)
            .is_ok_and(|index| !state.actions[index].1.is_empty())
        {
            admits_end[usize::from(mode)] = true;
        }
    }
    Ok(admits_end)
}

fn build_word_mode(
    grammar: &PreparedGrammar,
    facts: &mut TokenFacts,
    modes: &mut Vec<Mode>,
    mode_specs: &mut Vec<unified_dfa::ModeTokenSpec>,
    budget: &Budget,
) -> Result<Option<u16>, CompileError> {
    // A union DFA keeps only its highest-ranked accept. It cannot answer
    // membership in the word language when a competing token shadows it.
    let Some(index) = facts.word else {
        return Ok(None);
    };
    let mode = u16::try_from(modes.len())
        .ok()
        .filter(|&m| m < u16::MAX)
        .ok_or_else(|| error("word lexical mode exceeds u16"))?;
    budget.alloc("lexgen", 1, size_of::<Config>())?;
    let start = facts.dfa.start(vec![facts.seeds[index]])?;
    modes.push(Mode {
        start,
        after_separator: start,
        keywords: DEAD,
        keywords_after_separator: DEAD,
        word_allowed: true,
        word_allowed_after_separator: true,
        separators: false,
        eof: Eof::Reject,
        invalid_atoms: true,
        recheck_rejected: false,
    });
    let token_idx = u16::try_from(index).unwrap_or(u16::MAX);
    let entry = unified_dfa::ModeTokenEntry {
        token_idx,
        is_keyword: false,
        context_rank: 2,
    };
    let after_tokens = if grammar.tokens[index].immediate {
        Vec::new()
    } else {
        vec![entry]
    };
    mode_specs.push(unified_dfa::ModeTokenSpec {
        start_tokens: vec![entry],
        after_tokens,
        strict_valid: vec![token_idx],
        widened_tokens: Vec::new(),
        external_mask: Vec::new(),
        has_keywords: false,
        word_allowed: true,
        only_punctuation: false,
        is_error_mode: false,
        is_word_mode: true,
    });
    Ok(Some(mode))
}

fn collect_recovery_symbols(
    end: SymbolId,
    error_tokens: &[u16],
    symbols: &[SymbolId],
    external_ids: &[SymbolId],
    budget: &Budget,
) -> Result<Vec<SymbolId>, CompileError> {
    let count = error_tokens.len() + external_ids.len() + 1;
    budget.alloc("lexgen", count, size_of::<SymbolId>())?;
    budget.work(
        "lexgen",
        count.saturating_mul(usize::BITS as usize - count.leading_zeros() as usize + 1),
    )?;
    let mut recovery_symbols = Vec::with_capacity(count);
    recovery_symbols.push(end);
    recovery_symbols.extend(error_tokens.iter().map(|&i| symbols[usize::from(i)]));
    recovery_symbols.extend_from_slice(external_ids);
    recovery_symbols.sort_unstable();
    recovery_symbols.dedup();
    Ok(recovery_symbols)
}

type PrefixMap = HashMap<(u16, u16), PrefixCompatibility>;
type TokenFlags<'a> = (
    &'a [u16],
    &'a recovery::Alphabet,
    &'a [u16],
    &'a [u16],
    &'a [bool],
    &'a [bool],
);

#[derive(Clone, Copy)]
pub(super) struct SeparatorCloseContext<'a> {
    pub(super) grammar: &'a PreparedGrammar,
    pub(super) automaton: &'a Automaton,
    pub(super) scanner: Option<&'a ScannerConfig>,
    pub(super) external_ids: &'a [SymbolId],
}

#[allow(clippy::type_complexity, clippy::too_many_lines)]
fn assemble_lex_modes(
    ctx: SeparatorCloseContext<'_>,
    (facts, state_modes): (&mut TokenFacts, &mut Vec<u16>),
    (sets, follow, admits_end): (&[TokenSet], &Follow, &[bool]),
    (compatible, adjacent, spellings, punctuation): (
        &PrefixMap,
        &HashSet<(u16, u16)>,
        &receiver::Spellings,
        &[receiver::Punctuation],
    ),
    (guarded, alphabet, portable, caller_bound, separator_tokens, word_conflicts): TokenFlags<'_>,
    (separator_start, root_tokens, unconditional_scanning): (u32, &[u16], bool),
    budget: &Budget,
) -> Result<(Vec<Mode>, Option<u16>, Vec<unified_dfa::ModeTokenSpec>), CompileError> {
    let (grammar, automaton) = (ctx.grammar, ctx.automaton);
    let error_tokens = &alphabet.recovery;
    budget.alloc("lexgen", sets.len(), size_of::<(Vec<u16>, bool, bool)>())?;
    let mut boundary_keys = Vec::with_capacity(sets.len());
    let mode_count = sets.len() + 1 + usize::from(facts.word.is_some());
    budget.alloc("lexgen", mode_count, size_of::<Mode>())?;
    let mut modes = Vec::with_capacity(mode_count);
    let mut mode_specs = Vec::with_capacity(mode_count);
    let plain = vec![false; grammar.tokens.len()];
    {
        let literal_twins = donors::LiteralTwins::build(grammar, budget)?;
        budget.work("lexgen", grammar.tokens.len())?;
        let has_nul = grammar
            .tokens
            .iter()
            .any(crate::grammar::TokenRule::literal_nul);
        let portable_literals = literal_twins.portable_literals(
            grammar,
            facts,
            error_tokens,
            &follow.extras,
            budget,
        )?;
        budget.work("lexgen", compatible.len() + grammar.tokens.len())?;
        let borrowed_prefixes = facts.word.is_some()
            && grammar.tokens.iter().any(|t| t.immediate && t.from_string)
            && compatible
                .values()
                .any(|pair| *pair == PrefixCompatibility::Shared);
        let cohorts = literal_twins.cohorts(
            sets,
            (automaton, state_modes),
            &follow.observing,
            has_nul.then_some(admits_end),
            borrowed_prefixes,
            &portable_literals,
            alphabet,
            facts.word,
            budget,
        )?;
        let donors = donors::Restricted::build(
            ctx,
            sets,
            &follow.observing,
            portable,
            error_tokens,
            facts,
            budget,
        )?;
        let pattern_loans = pattern_loans::PatternLoans::build(
            ctx,
            facts,
            (sets, state_modes),
            follow,
            (error_tokens, word_conflicts),
            separator_start,
            budget,
        )?;
        let provenance =
            receiver::ModeProvenance::build(ctx, facts, sets, &follow.observing, portable, budget)?;
        let mut mode_ctx = receiver::ModeInputs {
            grammar,
            facts,
            sets,
            follow,
            compatible,
            adjacent,
            separator_start,
            separator_tokens,
            word_conflicts,
            spellings,
            punctuation,
            guarded,
            alphabet,
            portable,
            caller_bound,
            literal_twins: &literal_twins,
            cohorts: &cohorts,
            donors: &donors,
            pattern_loans: &pattern_loans,
            provenance: &provenance,
            root_tokens,
            unconditional_scanning,
            has_nul,
        };
        for (index, &end_allowed) in admits_end.iter().enumerate() {
            let (mode, key, spec) =
                receiver::build_ordinary_mode(index, end_allowed, &plain, &mut mode_ctx, budget)?;
            boundary_keys.push(key);
            modes.push(mode);
            mode_specs.push(spec);
        }
    }
    let accepting = donors::collect_accepting_donors(&modes, &boundary_keys, sets, budget)?;
    donors::borrow_eof_from_donors(&mut modes, &boundary_keys, sets, &accepting, budget)?;
    let (err_mode, err_spec) = assemble(
        grammar,
        &mut facts.dfa,
        &facts.seeds,
        &facts.separator_seeds,
        facts.word,
        (error_tokens, &[], None),
        &facts.keywords,
        true,
        budget,
    )?;
    modes.push(err_mode);
    mode_specs.push(err_spec);
    let word_mode = build_word_mode(grammar, facts, &mut modes, &mut mode_specs, budget)?;
    donors::completed_eof(
        automaton,
        (state_modes, &mut modes, &mut mode_specs),
        sets,
        (&boundary_keys, &accepting),
        facts,
        separator_start,
        budget,
    )?;
    Ok((modes, word_mode, mode_specs))
}

#[allow(clippy::too_many_lines)]
pub(crate) fn build(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    vocab: &Vocab,
    scanner: Option<&crate::scan::ScannerConfig>,
    deferred: Option<&DeferredTables>,
    budget: &Budget,
) -> Result<LexBuild, CompileError> {
    build_with_unified_limits(
        grammar,
        automaton,
        vocab,
        scanner,
        deferred,
        unified_dfa::PartitionLimits::default(),
        budget,
    )
    .map(|output| output.lex)
}

#[allow(clippy::too_many_lines)]
pub(crate) fn build_with_unified_max_states(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    vocab: &Vocab,
    scanner: Option<&crate::scan::ScannerConfig>,
    deferred: Option<&DeferredTables>,
    max_states: usize,
    budget: &Budget,
) -> Result<LexBuild, CompileError> {
    build_with_unified_limits(
        grammar,
        automaton,
        vocab,
        scanner,
        deferred,
        unified_dfa::PartitionLimits {
            max_states,
            ..unified_dfa::PartitionLimits::default()
        },
        budget,
    )
    .map(|output| output.lex)
}

struct ModeBuild {
    lex: LexBuild,
    #[cfg(test)]
    mode_specs: Vec<unified_dfa::ModeTokenSpec>,
}

#[allow(clippy::too_many_lines)]
fn build_with_unified_limits(
    grammar: &PreparedGrammar,
    automaton: &Automaton,
    vocab: &Vocab,
    scanner: Option<&crate::scan::ScannerConfig>,
    deferred: Option<&DeferredTables>,
    unified_limits: unified_dfa::PartitionLimits,
    budget: &Budget,
) -> Result<ModeBuild, CompileError> {
    let unconditional_scanning = scanner.map_or(
        !grammar.externals.is_empty(),
        crate::scan::ScannerConfig::unconditional,
    );
    let guarded = recovery::guarded_terminals(grammar, scanner, budget)?;
    let end = vocab
        .id(Sym::END)
        .ok_or_else(|| error("vocabulary has no END symbol"))?;
    let mut facts = TokenFacts::new(
        grammar,
        budget,
        "lexgen",
        |index| {
            let tid = u16::try_from(index).unwrap_or(u16::MAX);
            vocab.id(Sym::terminal(tid)).ok_or_else(|| {
                error(format!(
                    "no public id for token {:?}",
                    grammar.tokens[index].name
                ))
            })
        },
        end,
    )?;
    let external_ids =
        crate::lr::external_symbol_ids(grammar.externals.len(), vocab, "lexgen", budget)?;
    let (sets, mut state_modes) = intern_modes(
        automaton,
        grammar.tokens.len(),
        vocab,
        &external_ids,
        budget,
    )?;
    let entry = usize::from(
        *state_modes
            .first()
            .ok_or_else(|| error("lexer has no start mode"))?,
    );
    let root_tokens = &sets
        .get(entry)
        .ok_or_else(|| error("lexer start mode is out of range"))?
        .0;
    let admits_end = compute_admits_end(automaton, &state_modes, sets.len(), budget)?;
    let follow = follow_relation(
        grammar,
        automaton,
        vocab,
        &facts.symbols,
        (&sets, &state_modes),
        deferred,
        budget,
    )?;
    budget.work("lexgen", sets.len())?;
    budget.alloc("lexgen", sets.len(), size_of::<&TokenSet>())?;
    let recovery_sets: Vec<_> = sets
        .iter()
        .zip(&follow.observing)
        .filter_map(|(set, &observing)| observing.then_some(set))
        .collect();
    let (portable, caller_bound) =
        portable_tokens(grammar, vocab, &facts, &recovery_sets, &follow, budget)?;
    let compatible = compatible_prefixes(
        grammar,
        &facts,
        &sets,
        &follow,
        &portable,
        &caller_bound,
        budget,
    )?;
    let adjacent = receiver::adjacent_literals(grammar, budget)?;
    budget.alloc("lexgen", facts.separator_seeds.len(), size_of::<Config>())?;
    let separator_start = facts.dfa.start(facts.separator_seeds.clone())?;
    facts.dfa.finish()?;
    budget.alloc("lexgen", grammar.tokens.len(), size_of::<bool>())?;
    let mut separator_tokens = Vec::with_capacity(grammar.tokens.len());
    for &start in &facts.starts {
        separator_tokens.push(facts.dfa.intersects(start, separator_start)?);
    }
    let word_conflicts = demote_keywords(grammar, &mut facts, &sets, &separator_tokens, budget)?;
    let spellings = receiver::Spellings::build(grammar, &facts, automaton, budget)?;
    let punctuation = receiver::punctuation_modes(
        grammar,
        &facts,
        &separator_tokens,
        scanner,
        (automaton, &state_modes),
        sets.len(),
        budget,
    )?;
    let mut alphabet = recovery::error_tokens(
        &mut facts.dfa,
        &recovery::Inputs {
            tokens: &grammar.tokens,
            separator_tokens: &separator_tokens,
            starts: &facts.starts,
            separator_seeds: &facts.separator_seeds,
            keywords: &facts.keywords,
            word: facts.word,
            following: &follow.following,
            extras: &follow.extras,
            sets: &recovery_sets,
        },
        budget,
    )?;
    if !automaton.lexical_rivals_bounded {
        alphabet.prefixes.clear();
    }
    recovery::restrict_guarded_literals(&mut alphabet.recovery, &guarded, &[], budget)?;
    let error_tokens = &alphabet.recovery;
    let error_mode =
        u16::try_from(sets.len()).map_err(|_| error("more than 65536 lexical modes"))?;
    budget.alloc("lexgen", error_tokens.len(), size_of::<u16>())?;
    let (mut modes, word_mode, mode_specs) = assemble_lex_modes(
        SeparatorCloseContext {
            grammar,
            automaton,
            scanner,
            external_ids: &external_ids,
        },
        (&mut facts, &mut state_modes),
        (&sets, &follow, &admits_end),
        (&compatible, &adjacent, &spellings, &punctuation),
        (
            &guarded,
            &alphabet,
            &portable,
            &caller_bound,
            &separator_tokens,
            &word_conflicts,
        ),
        (separator_start, root_tokens, unconditional_scanning),
        budget,
    )?;
    borrow_entry_eof_without_rivals(
        (grammar, automaton, scanner),
        (entry, &sets, &admits_end, &follow.observing),
        (&facts, &separator_tokens, &word_conflicts),
        &mut modes,
        budget,
    )?;
    let unified = unified_dfa::build_unified_dfa_with_limits(
        grammar,
        &facts,
        &mode_specs,
        error_mode,
        scanner,
        unified_limits,
        budget,
    )?;
    let recovery_symbols =
        collect_recovery_symbols(end, error_tokens, &facts.symbols, &external_ids, budget)?;
    let word = facts.word.map(|i| facts.symbols[i]);
    let mut tables = compact(
        facts.dfa,
        modes,
        separator_start,
        word,
        end,
        error_mode,
        word_mode,
        budget,
    )?;
    tables.unified = unified;
    unified_dfa::verify_fast_path_equivalence(&tables, budget)?;
    // Compaction preserves the EOF observations assigned to each lexical context.
    Ok(ModeBuild {
        lex: LexBuild {
            tables,
            state_modes,
            recovery_symbols,
        },
        #[cfg(test)]
        mode_specs,
    })
}

fn same_eof_externals(
    scanner: &crate::scan::ScannerConfig,
    external: &[SymbolId],
    donor_eof_externals: &[SymbolId],
) -> bool {
    external
        .iter()
        .copied()
        .filter(|&sym| scanner.external_can_match_eof(sym))
        .eq(donor_eof_externals.iter().copied())
}

fn mode_compatible_with_entry(
    (grammar, automaton): (&PreparedGrammar, &Automaton),
    (facts, separator_tokens): (&TokenFacts, &[bool]),
    base_eff: &[u16],
    (rx_eff, valid, map_kw): (&[u16], &[u16], Option<u16>),
    budget: &Budget,
) -> Result<bool, CompileError> {
    let has_special_boundary = |ti: usize| {
        grammar.tokens[ti].immediate
            || separator_tokens[ti]
            || (facts.starts[ti] != DEAD && facts.dfa.accepts[facts.starts[ti] as usize].is_some())
    };
    let base_log = 1 + base_eff.len().checked_ilog2().unwrap_or(0) as usize;
    let rx_log = 1 + rx_eff.len().checked_ilog2().unwrap_or(0) as usize;

    budget.work("lexgen", base_eff.len().saturating_mul(rx_log))?;
    for &b in base_eff {
        if rx_eff.binary_search(&b).is_err() && has_special_boundary(usize::from(b)) {
            return Ok(false);
        }
    }

    let has_entry_only_rival = |rivals: &[usize], ignore: Option<usize>| {
        rivals.iter().any(|&r| {
            Some(r) != ignore
                && u16::try_from(r).is_ok_and(|ru| {
                    base_eff.binary_search(&ru).is_ok() && rx_eff.binary_search(&ru).is_err()
                })
        })
    };

    for &eff in rx_eff {
        let ti = usize::from(eff);
        let rivals_t = &automaton.lexical_reuse_rivals[ti];
        budget.work(
            "lexgen",
            1 + rivals_t.len().saturating_mul(base_log + rx_log),
        )?;
        if has_entry_only_rival(rivals_t, None) {
            return Ok(false);
        }
        if base_eff.binary_search(&eff).is_err() {
            if has_special_boundary(ti) {
                return Ok(false);
            }
            for &b in base_eff {
                let rivals_b = &automaton.lexical_reuse_rivals[usize::from(b)];
                budget.work("lexgen", 1 + rivals_b.len())?;
                if rivals_b.contains(&ti) {
                    return Ok(false);
                }
            }
        }
    }

    if let Some(word) = map_kw {
        for &t in valid {
            if facts.keywords[usize::from(t)] && t != word {
                let rivals_k = &automaton.lexical_reuse_rivals[usize::from(t)];
                budget.work(
                    "lexgen",
                    1 + rivals_k.len().saturating_mul(base_log + rx_log),
                )?;
                if has_entry_only_rival(rivals_k, Some(usize::from(word))) {
                    return Ok(false);
                }
            }
        }
    }

    Ok(true)
}

fn borrow_entry_eof_without_rivals(
    (grammar, automaton, scanner): (
        &PreparedGrammar,
        &Automaton,
        Option<&crate::scan::ScannerConfig>,
    ),
    (entry, sets, admits_end, observing): (usize, &[TokenSet], &[bool], &[bool]),
    (facts, separator_tokens, word_conflicts): (&TokenFacts, &[bool], &[bool]),
    modes: &mut [Mode],
    budget: &Budget,
) -> Result<(), CompileError> {
    let Some(scanner) = scanner else {
        return Ok(());
    };
    if !admits_end[entry]
        || !observing[entry]
        || sets[entry].0.is_empty()
        || !automaton.lexical_rivals_bounded
        || automaton.lexical_reuse_rivals.len() < grammar.tokens.len()
    {
        return Ok(());
    }
    let (entry_valid, entry_reserved, entry_external) = &sets[entry];
    let word_in_base = facts
        .word
        .and_then(|w| u16::try_from(w).ok())
        .filter(|w| entry_valid.binary_search(w).is_ok());
    budget.alloc("lexgen", entry_valid.len(), size_of::<u16>())?;
    budget.work("lexgen", entry_valid.len())?;
    let mut base_eff: Vec<u16> = entry_valid
        .iter()
        .map(|&t| {
            if facts.keywords[usize::from(t)] {
                word_in_base.unwrap_or(t)
            } else {
                t
            }
        })
        .collect();
    canonicalize(&mut base_eff, budget)?;

    let scan_entries = scanner.entry_count();
    budget.work(
        "lexgen",
        entry_external
            .len()
            .saturating_mul(scan_entries.saturating_add(1)),
    )?;
    budget.alloc("lexgen", entry_external.len(), size_of::<SymbolId>())?;
    let donor_eof_externals: Vec<SymbolId> = entry_external
        .iter()
        .copied()
        .filter(|&sym| scanner.external_can_match_eof(sym))
        .collect();

    let max_valid = sets.iter().map(|set| set.0.len()).max().unwrap_or(0);
    budget.work("lexgen", sets.len())?;
    budget.alloc("lexgen", max_valid, size_of::<u16>())?;
    let mut rx_eff = Vec::with_capacity(max_valid);

    for (mode, (valid, reserved, external)) in modes.iter_mut().zip(sets) {
        budget.work("lexgen", 1 + reserved.len())?;
        if mode.eof != Eof::Reject
            || valid.is_empty()
            || external.is_empty()
            || reserved != entry_reserved
        {
            continue;
        }
        budget.work(
            "lexgen",
            external
                .len()
                .saturating_mul(scan_entries.saturating_add(1))
                + valid.len().saturating_mul(2),
        )?;
        if !same_eof_externals(scanner, external, &donor_eof_externals) {
            continue;
        }
        let literal_kw = receiver::literal_keywords(valid, facts.word, word_conflicts);
        if literal_kw
            && word_in_base.is_some()
            && valid.iter().any(|&t| facts.keywords[usize::from(t)])
        {
            continue;
        }
        let map_kw = word_in_base.filter(|_| !literal_kw);
        rx_eff.clear();
        rx_eff.extend(valid.iter().map(|&t| {
            if facts.keywords[usize::from(t)] {
                map_kw.unwrap_or(t)
            } else {
                t
            }
        }));
        canonicalize(&mut rx_eff, budget)?;
        if mode_compatible_with_entry(
            (grammar, automaton),
            (facts, separator_tokens),
            &base_eff,
            (&rx_eff, valid, map_kw),
            budget,
        )? {
            mode.eof = Eof::End;
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "compiler"))]
#[path = "../../tests/lexer/wave1b_rank3.rs"]
mod wave1b_tests;
