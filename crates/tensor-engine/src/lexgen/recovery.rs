//! Error-recovery token set, derived from token languages and the automaton's
//! follow relation (reference-observed by black-box error-mode lexing).
//!
//! T *conflicts* with U when the two never share a lexical context and T can
//! swallow U's longest nonempty match plus a byte that may begin a follower of
//! U (a token, extra or separator valid after U): TOML float over `bare_key`
//! then `.`, C `system_lib_string` over `<` then an identifier, C#
//! `preproc_arg` over an identifier then a separator. Immediate tokens still
//! establish boundaries: excluding a token from error-mode admission must not
//! let another token swallow its spelling and a valid follower.
//!
//! A *conflict-free* token conflicts with nothing and cannot begin with
//! separator text; the word token, which loses ties to its keywords, is never
//! conflict-free (JS `${` beside an identifier then `{`). The error mode
//! admits every token except those conflicting with a conflict-free token.
//! A token beginning with separator text (Go and C newline tokens) conflicts
//! with every conflict-free token it never shares a parse state with, unless
//! that token is immediate and so has no separator text before it. So a
//! swallowing content token never evicts operators (C `!=` over
//! `char_literal_token1`), while TOML `bare_key` still evicts float and dates.
//! Keywords and the word token lex through the word and are always admitted.

use super::dfa::{Config, Dfa, Visit};
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Rule};
use crate::lexer::DEAD;
use crate::scan::ScannerConfig;
use std::collections::{HashMap, HashSet};

pub(super) struct Inputs<'x> {
    pub tokens: &'x [crate::grammar::TokenRule],
    pub separator_tokens: &'x [bool],
    pub starts: &'x [u32],
    pub separator_seeds: &'x [Config],
    pub keywords: &'x [bool],
    pub word: Option<usize>,
    pub following: &'x [HashSet<usize>],
    pub extras: &'x [usize],
    pub sets: &'x [&'x super::TokenSet],
}

impl Inputs<'_> {
    fn word_lookup(&self, token: usize) -> bool {
        Some(token) == self.word || self.keywords[token]
    }
}

/// Only a terminal spelling with a real shorter grammar literal can have
/// its boundary changed by an unguarded compound observation.
pub(super) fn guarded_terminals(
    grammar: &PreparedGrammar,
    scanner: Option<&ScannerConfig>,
    budget: &Budget,
) -> Result<Vec<u16>, CompileError> {
    let Some(scanner) = scanner else {
        return Ok(Vec::new());
    };
    let compounds = scanner.guarded_compounds(budget)?;
    if compounds.is_empty() {
        return Ok(Vec::new());
    }
    let mut prefixes = [false; 256];
    budget.work("lexgen", grammar.tokens.len())?;
    for token in &grammar.tokens {
        if let Rule::String(spelling) = &token.rule
            && let [byte] = spelling.as_bytes()
        {
            prefixes[usize::from(*byte)] = true;
        }
    }
    let mut scoped = Vec::new();
    for (index, token) in grammar.tokens.iter().enumerate() {
        budget.work("lexgen", 1)?;
        let Rule::String(spelling) = &token.rule else {
            continue;
        };
        let bytes = spelling.as_bytes();
        if bytes.len() < 2 || !prefixes[usize::from(bytes[0])] {
            continue;
        }
        budget.work("lexgen", compounds.len().saturating_mul(bytes.len()))?;
        if compounds.contains(&bytes) {
            let id = u16::try_from(index).map_err(|_| super::error("token exceeds u16"))?;
            budget.alloc("lexgen", 1, size_of::<u16>())?;
            scoped.push(id);
        }
    }
    Ok(scoped)
}

/// A mode still recognizes every guarded literal with a local action.
/// Widening and the global error DFA carry no such guard context.
pub(super) fn restrict_guarded_literals(
    tokens: &mut Vec<u16>,
    scoped: &[u16],
    admitted: &[u16],
    budget: &Budget,
) -> Result<(), CompileError> {
    if !scoped.is_empty() {
        let searches = 2 + scoped.len().ilog2() + admitted.len().checked_ilog2().unwrap_or(0);
        budget.work("lexgen", tokens.len().saturating_mul(searches as usize))?;
        tokens.retain(|id| scoped.binary_search(id).is_err() || admitted.binary_search(id).is_ok());
    }
    Ok(())
}

pub(super) struct Alphabet {
    pub recovery: Vec<u16>,
    pub prefixes: Vec<u16>,
}

pub(super) fn error_tokens(
    dfa: &mut Dfa,
    inputs: &Inputs<'_>,
    budget: &Budget,
) -> Result<Alphabet, CompileError> {
    let count = inputs.starts.len();

    let nonnullable = |i: usize| {
        let start = inputs.starts[i];
        start != DEAD && dfa.accepts[start as usize].is_none()
    };
    // A token excluded from recovery by nullability cannot certify a boundary
    // or invalidate another one. CLI 0.25.10 nullable-boundary-probe: '#*|:'
    // leaves '::' whole in error mode, whereas '#+|:' splits it into colons.
    budget.alloc("lexgen", count, size_of::<bool>())?;
    budget.work("lexgen", count)?;
    let eligible: Vec<bool> = (0..count).map(nonnullable).collect();
    let checked = |i: usize| eligible[i] && !inputs.word_lookup(i);
    // (T, U) states after a complete nonempty U match, for pairs that never
    // share a lexical context.
    let mut pending = Vec::new();
    for t in (0..count).filter(|&t| checked(t)) {
        let tid = u16::try_from(t).unwrap_or(u16::MAX);
        for (u, &admitted) in eligible.iter().enumerate() {
            budget.work("lexgen", 1)?;
            if u == t || !admitted {
                continue;
            }
            let after = after_prefix(dfa, inputs, t, u)?;
            let uid = u16::try_from(u).unwrap_or(u16::MAX);

            if after.is_empty()
                || super::coexists(inputs.sets.iter().copied(), tid, uid, budget)?
            {
                continue;
            }
            pending.push((t, u, after));
        }
    }
    let separator = dfa.start(inputs.separator_seeds.to_vec())?;
    dfa.finish()?;
    let mut frontiers: HashMap<usize, Vec<bool>> = HashMap::new();
    for &(_, u, _) in &pending {
        if frontiers.contains_key(&u) {
            continue;
        }
        // Only the follower's first byte is observed. A union has a transition
        // iff one member has it; constructing all derivatives of that union
        // wastes DFA states without adding any information to this proof.
        budget.alloc("lexgen", dfa.width, size_of::<bool>())?;
        budget.alloc("lexgen", 1, size_of::<(usize, Vec<bool>)>() + 32)?;
        let mut first = vec![false; dfa.width];
        let starts = std::iter::once(separator).chain(
            inputs.following[u]
                .iter()
                .chain(inputs.extras)
                .map(|&m| inputs.starts[m]),
        );
        for start in starts {
            budget.work("lexgen", dfa.width + 1)?;
            if start != DEAD {
                for (class, live) in first.iter_mut().enumerate() {
                    *live |= dfa.rows[start as usize][class] != DEAD;
                }
            }
        }
        frontiers.insert(u, first);
    }
    let mut live = HashMap::new();
    let mut separated = vec![false; count];
    let mut prefixes = Vec::new();
    for t in (0..count).filter(|&t| checked(t)) {
        separated[t] = inputs.starts[t] != DEAD
            && continues(dfa, &[inputs.starts[t]], separator, &mut live, budget)?;
        if separated[t] && !inputs.tokens[t].immediate && !inputs.separator_tokens[t] {
            budget.alloc("lexgen", 1, size_of::<u16>())?;
            prefixes.push(u16::try_from(t).unwrap_or(u16::MAX));
        }
    }
    let mut conflicts: Vec<(usize, usize)> = Vec::new();
    for (t, u, after) in &pending {
        if steals(dfa, after, &frontiers[u], budget)? {
            budget.alloc("lexgen", 1, size_of::<(usize, usize)>())?;
            conflicts.push((*t, *u));
        }
    }
    let mut free: Vec<bool> = (0..count).map(|i| eligible[i] && !separated[i]).collect();
    if let Some(word) = inputs.word {
        free[word] &= !inputs.keywords.iter().any(|&k| k);
    }
    for &(t, u) in &conflicts {
        // A token that can begin with separator text cannot disqualify an
        // otherwise independent boundary (for example an escape).
        if !separated[u] {
            free[t] = false;
        }
    }

    let mut excluded = separated;
    budget.work("lexgen", excluded.len())?;
    for (t, slot) in excluded.iter_mut().enumerate().filter(|(_, s)| **s) {
        *slot = separator_conflict(inputs, t, &free, budget)?;
    }
    for &(t, u) in &conflicts {
        excluded[t] |= free[u];
    }
    // A nullable token is never admitted, even for a nonempty match (CLI
    // 0.25.10 scratch, n = /[0-9]*/ or token(prec(-1, /[0-9]*/)) after `$`, t =
    // /[a-z]+/ after `$`/`#`: `#12` and `12` give ERROR with an unrecognized
    // ERROR leaf over `12`, never n). Most nullable content tokens (comment or
    // string bodies) can begin with separator text and are excluded anyway.
    let recovery = (0..count)
        .filter(|&i| {
            let start = inputs.starts[i];
            !excluded[i] && start != DEAD && dfa.accepts[start as usize].is_none()
        })
        .map(|i| u16::try_from(i).unwrap_or(u16::MAX))
        .collect();
    Ok(Alphabet { recovery, prefixes })
}

/// T, which can begin with separator text, never shares a parse state with
/// some conflict-free token that separator text can precede.
fn separator_conflict(
    inputs: &Inputs<'_>,
    t: usize,
    free: &[bool],
    budget: &Budget,
) -> Result<bool, CompileError> {
    budget.work("lexgen", free.len())?;
    let tid = u16::try_from(t).unwrap_or(u16::MAX);
    for (u, _) in free.iter().enumerate().filter(|&(u, &f)| f && u != t) {
        if inputs.tokens[u].immediate {
            continue;
        }
        let uid = u16::try_from(u).unwrap_or(u16::MAX);
        if !super::coexists(inputs.sets.iter().copied(), tid, uid, budget)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Boundaries at which U can still win before T continues.
fn after_prefix(
    dfa: &Dfa,
    inputs: &Inputs<'_>,
    t: usize,
    u: usize,
) -> Result<Vec<(u32, u32)>, CompileError> {
    let comparable = !inputs.word_lookup(u)
        && (inputs.separator_seeds.is_empty()
            || !inputs.tokens[t].immediate
            || inputs.tokens[u].immediate);
    let mut out = Vec::new();
    dfa.search(vec![(inputs.starts[t], inputs.starts[u])], |dfa, a, b| {
        if b == DEAD {
            return Ok(Visit::Skip);
        }
        if let Some(short) = dfa.accepts[b as usize]
            && !(comparable && dfa.accepts[a as usize].is_some_and(|long| long.outranks(short)))
        {
            out.push((a, b));
        }
        Ok(Visit::Enter)
    })?;
    Ok(out)
}

/// From U's complete match, T continues with a byte that can begin a follower
/// of U (`following` marks those initial classes) and reaches acceptance while U never
/// accepts a longer prefix: U's longest match would have stopped there.
fn steals(
    dfa: &Dfa,
    after: &[(u32, u32)],
    following: &[bool],
    budget: &Budget,
) -> Result<bool, CompileError> {
    let extends = |dfa: &Dfa, u: u32| u != DEAD && dfa.accepts[u as usize].is_some();
    let mut seen = HashSet::new();
    let mut first = Vec::new();
    for &(t, u) in after {
        budget.work("lexgen", dfa.width)?;
        for (class, &follows) in following.iter().enumerate() {
            if !follows {
                continue;
            }
            let (nt, nu) = (dfa.rows[t as usize][class], dfa.rows[u as usize][class]);
            if nt != DEAD && !extends(dfa, nu) && seen.insert((nt, nu)) {
                if dfa.accepts[nt as usize].is_some() {
                    return Ok(true);
                }
                first.push((nt, nu));
            }
        }
    }
    dfa.search(first, |dfa, t, u| {
        Ok(if extends(dfa, u) {
            Visit::Skip
        } else if dfa.accepts[t as usize].is_some() {
            Visit::Found
        } else {
            Visit::Enter
        })
    })
}

/// Some nonempty word accepted by `w` leads a `from` state of the token to a
/// state that can still accept.
fn continues(
    dfa: &Dfa,
    from: &[u32],
    w: u32,
    live: &mut HashMap<u32, bool>,
    budget: &Budget,
) -> Result<bool, CompileError> {
    if w == DEAD {
        return Ok(false);
    }
    dfa.search(from.iter().map(|&t| (t, w)).collect(), |dfa, a, b| {
        Ok(if b == DEAD {
            Visit::Skip
        } else if dfa.accepts[b as usize].is_some() && is_live(dfa, a, live, budget)? {
            Visit::Found
        } else {
            Visit::Enter
        })
    })
}

/// The token state can still reach acceptance. A failed exhaustive search
/// proves every state it visited dead.
fn is_live(
    dfa: &Dfa,
    state: u32,
    live: &mut HashMap<u32, bool>,
    budget: &Budget,
) -> Result<bool, CompileError> {
    if let Some(&known) = live.get(&state) {
        return Ok(known);
    }
    let mut seen = HashSet::from([state]);
    let mut stack = vec![state];
    while let Some(s) = stack.pop() {
        budget.work("lexgen", dfa.width)?;
        if dfa.accepts[s as usize].is_some() || live.get(&s) == Some(&true) {
            live.insert(state, true);
            return Ok(true);
        }
        for &next in &dfa.rows[s as usize][..dfa.width] {
            if next != DEAD && live.get(&next) != Some(&false) && seen.insert(next) {
                stack.push(next);
            }
        }
    }
    for s in seen {
        live.insert(s, false);
    }
    Ok(false)
}
