//! Lexical law for merging two LR states of one core: may a token valid in
//! only one of them (`new`) be added beside a token `existing` of the other?
//! Black-box evidence (CLI 0.25.10 parse-state counts on scratch grammars
//! `stmt: 'a' e X | 'b' e Y`, where `e` has six alternatives of distinct
//! lengths: 34 states when the `e` states merge, 55 when they stay apart):
//! - Same spelling conflicts, whatever the precedence: `'end'`/`/[a-z]+/`,
//!   `'x'`/`/[a-z]+/`, `'ab'`/`/ab[0-9]*/`, `/[#-%]+/`/`/[%-(]+/`,
//!   `token(prec(-1, 'end'))`/`/[a-z]+/` stay apart. A keyword beside the word
//!   token does not (`word: $.id` merges `'end'`/`$.id` and `'x'`/`$.id`),
//!   but `'End'` is no keyword of a lowercase word and stays apart from
//!   `/[A-Z][a-z]*/`. Keywords are exactly the lexer's ([`TokenFacts`]).
//! - Prefixes alone do not: `'+'`/`'++'`, `'='`/`'=>'`, `'end'`/`'endif'`,
//!   `';'`/`/;[0-9]+/`, `/[0-9]+/`/`/[0-9]+\.[0-9]+/`, `'-'`/`/-[0-9]+/` and
//!   `'/'`/`/\/\/[^\n]*/` merge. They conflict only when the longer token
//!   continues an `existing` spelling with a byte that may begin what follows
//!   `existing` (a following token or a separator): `X = '+' '+'` beside
//!   `Y = '++'` stays apart in both orders.
//! - Separators: a token spelled by separators alone conflicts with every
//!   token (`/\n/` beside `';'` stays apart: the other state skipped it),
//!   one which continues past complete separators conflicts with the tokens
//!   that may start there (extra `a`, `ab` in one mode and `b` in the other,
//!   CLI w2d-merge-extra), but `/ x/` beside `';'` merges.
//!   Nullable tokens conflict with everything.

use super::dfa::{Dfa, Visit};
use super::facts::TokenFacts;
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PreparedGrammar, Sym};
use crate::lexer::DEAD;

type Bytes = [u64; 4];
/// Word-token indices are in grammar order (without the LR END column).
pub(crate) struct WordInteractions {
    pub word: usize,
    pub keywords: Vec<bool>,
    pub rivals: Vec<bool>,
}
pub(crate) struct TokenInteractions {
    pub merge_conflicts: Vec<Vec<bool>>,
    pub reuse_rivals: Vec<Vec<usize>>,
    pub bounded: bool,
    pub word: Option<WordInteractions>,
}

struct UnionMatrices {
    same: Vec<Vec<u64>>,
    continues: Vec<Vec<u64>>,
    extends: Vec<Vec<u64>>,
}

struct SeparatorFacts {
    pure: Vec<bool>,
    immediate: Vec<bool>,
    after: Vec<Bytes>,
}

// Union-automaton and separator-walk bound; beyond it the conservative
// FIRST-byte law holds.
const MAX_SETS: usize = 1 << 16;

fn bit(words: &[u64], index: usize) -> bool {
    words[index / 64] >> (index % 64) & 1 != 0
}

fn meets(a: &Bytes, b: &Bytes) -> bool {
    a.iter().zip(b).any(|(x, y)| x & y != 0)
}

fn add(into: &mut [u64], from: &[u64]) {
    for (a, b) in into.iter_mut().zip(from) {
        *a |= b;
    }
}

fn union_follow_bytes(
    follow: &[(Vec<usize>, bool)],
    first: &[Bytes],
    nullable: &[bool],
    separator_first: Bytes,
    count: usize,
    budget: &Budget,
) -> Result<Vec<Bytes>, CompileError> {
    let mut follow_bytes = vec![separator_first; count];
    for (e, (tokens, _)) in follow.iter().enumerate().take(count) {
        budget.work("lr", 1 + tokens.len())?;
        for &f in tokens {
            let bytes = if nullable[f] { [u64::MAX; 4] } else { first[f] };
            add(&mut follow_bytes[e], &bytes);
        }
    }
    Ok(follow_bytes)
}

fn reachable_union_states(
    dfa: &Dfa,
    union: u32,
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    budget.alloc("lr", dfa.rows.len(), size_of::<u32>() + size_of::<bool>())?;
    let mut reached = vec![false; dfa.rows.len()];
    let mut order = vec![union];
    reached[union as usize] = true;
    let mut cursor = 0;
    while cursor < order.len() {
        let state = order[cursor] as usize;
        cursor += 1;
        budget.work("lr", dfa.width)?;
        for &target in &dfa.rows[state] {
            if target != DEAD && !reached[target as usize] {
                reached[target as usize] = true;
                order.push(target);
            }
        }
    }
    Ok(order)
}

type StateMembers = (Vec<Vec<u64>>, Vec<Vec<usize>>);

fn collect_state_members(
    dfa: &Dfa,
    order: &[u32],
    words: usize,
    budget: &Budget,
) -> Result<StateMembers, CompileError> {
    budget.alloc("lr", dfa.rows.len(), 2 * size_of::<Vec<u64>>())?;
    let mut alive: Vec<Vec<u64>> = vec![Vec::new(); dfa.rows.len()];
    let mut accepts: Vec<Vec<usize>> = vec![Vec::new(); dfa.rows.len()];
    for &state in order {
        budget.alloc("lr", words, size_of::<u64>())?;
        let mut live = vec![0u64; words];
        let mut accept = Vec::new();
        for (token, accepting) in dfa.members(state) {
            budget.work("lr", 1)?;
            let token = usize::from(token);
            live[token / 64] |= 1 << (token % 64);
            if accepting {
                accept.push(token);
            }
        }
        accept.sort_unstable();
        accept.dedup();
        alive[state as usize] = live;
        accepts[state as usize] = accept;
    }
    Ok((alive, accepts))
}

fn collect_union_conflicts(
    (dfa, union): (&Dfa, u32),
    bounded: bool,
    follow: &[(Vec<usize>, bool)],
    (first, nullable, separator_first): (&[Bytes], &[bool], Bytes),
    count: usize,
    budget: &Budget,
) -> Result<UnionMatrices, CompileError> {
    let words = count.div_ceil(64);
    budget.alloc("lr", count.saturating_mul(3 * words), size_of::<u64>())?;
    budget.alloc("lr", count, size_of::<Vec<u64>>())?;
    let mut matrices = UnionMatrices {
        same: vec![vec![0u64; words]; count],
        continues: vec![vec![0u64; words]; count],
        extends: vec![vec![0u64; words]; count],
    };
    if !bounded || union == DEAD {
        return Ok(matrices);
    }
    let follow_bytes = union_follow_bytes(follow, first, nullable, separator_first, count, budget)?;
    let order = reachable_union_states(dfa, union, budget)?;
    let (alive, accepts) = collect_state_members(dfa, &order, words, budget)?;
    for &state in &order {
        let accept = &accepts[state as usize];
        budget.work("lr", 1 + accept.len().saturating_mul(accept.len()))?;
        for &a in accept {
            for &b in accept {
                if a != b {
                    matrices.same[a][b / 64] |= 1 << (b % 64);
                }
            }
            budget.work("lr", 256 * (1 + 2 * words))?;
            for byte in 0..256 {
                let target = dfa.rows[state as usize][usize::from(dfa.classes[byte])];
                if target != DEAD {
                    let next = &alive[target as usize];
                    add(&mut matrices.extends[a], next);
                    if bit(&follow_bytes[a], byte) {
                        add(&mut matrices.continues[a], next);
                    }
                }
            }
        }
    }
    Ok(matrices)
}

fn separator_conflicts(
    grammar: &PreparedGrammar,
    dfa: &Dfa,
    (starts, first, nullable): (&[u32], &[Bytes], &[bool]),
    (separators, separator_first): (u32, Bytes),
) -> Result<SeparatorFacts, CompileError> {
    let count = grammar.tokens.len();
    let mut pure = vec![false; count];
    let mut immediate = vec![false; count];
    let mut after = vec![[0u64; 4]; count];
    for n in 0..count {
        if nullable[n] || !meets(&first[n], &separator_first) {
            continue;
        }
        let (mut spelled, mut more) = (false, [0u64; 4]);
        let walked = dfa.walk(
            vec![(starts[n], separators)],
            MAX_SETS,
            |dfa, token, skip| {
                if skip == DEAD {
                    return Ok(Visit::Skip);
                }
                if dfa.completes_separator(skip) {
                    spelled |= dfa.accepts[token as usize].is_some();
                    add(&mut more, &dfa.first_bytes(token));
                }
                Ok(Visit::Enter)
            },
        )?;
        pure[n] = spelled || walked.is_none();
        immediate[n] = spelled && grammar.tokens[n].immediate;
        after[n] = more;
    }
    Ok(SeparatorFacts {
        pure,
        immediate,
        after,
    })
}

fn build_merge_matrix(
    count: usize,
    bounded: bool,
    (first, nullable): (&[Bytes], &[bool]),
    sep: &SeparatorFacts,
    union: &UnionMatrices,
    (word, keywords): (Option<usize>, &[bool]),
    budget: &Budget,
) -> Result<Vec<Vec<bool>>, CompileError> {
    budget.work("lr", count.saturating_mul(count))?;
    budget.alloc("lr", count.saturating_mul(count), size_of::<bool>())?;
    let mut result = vec![vec![false; count]; count];
    for (n, row) in result.iter_mut().enumerate() {
        for (e, cell) in row.iter_mut().enumerate() {
            if n == e {
                continue;
            }
            *cell = if nullable[n] || nullable[e] || sep.pure[n] || meets(&sep.after[n], &first[e]) {
                true
            } else if !bounded {
                meets(&first[n], &first[e])
            } else if word.is_some_and(|w| (n == w && keywords[e]) || (e == w && keywords[n])) {
                false
            } else {
                bit(&union.same[n], e) || bit(&union.continues[e], n)
            };
        }
    }
    Ok(result)
}

fn build_reuse_rivals(
    grammar: &PreparedGrammar,
    sep: &SeparatorFacts,
    union: &UnionMatrices,
    (word, keywords): (Option<usize>, &[bool]),
    budget: &Budget,
) -> Result<Vec<Vec<usize>>, CompileError> {
    let count = grammar.tokens.len();
    budget.alloc("lr", count, size_of::<Vec<usize>>())?;
    budget.work("lr", 2usize.saturating_mul(count).saturating_mul(count))?;
    union
        .extends
        .iter()
        .enumerate()
        .map(|(i, row)| {
            // A lower-precedence rival cannot replace this token's match.
            // A higher-precedence prefix can prevent its longer match.
            // On the same spelling an extracted keyword takes the word's
            // match. A longer word can still take the keyword's prefix.
            // This action identity is independent of LR merge compatibility.
            let precedence = grammar.tokens[i].precedence;
            let conflicts = |j: usize| {
                let rival = grammar.tokens[j].precedence;
                i != j
                    && ((sep.immediate[j] && !grammar.tokens[i].immediate)
                        || (rival >= precedence
                            && (bit(row, j)
                                || (rival > precedence && bit(&union.extends[j], i))
                                || (bit(&union.same[i], j)
                                    && !word.is_some_and(|w| j == w && keywords[i])))))
            };
            let mut rivals = Vec::new();
            for j in 0..count {
                if conflicts(j) {
                    rivals.push(j);
                }
            }
            budget.alloc("lr", rivals.len(), size_of::<usize>())?;
            Ok(rivals)
        })
        .collect()
}

fn build_word_interactions(
    word: Option<usize>,
    count: usize,
    bounded: bool,
    nullable: &[bool],
    sep: &SeparatorFacts,
    (same, keywords): (&[Vec<u64>], Vec<bool>),
    budget: &Budget,
) -> Result<Option<WordInteractions>, CompileError> {
    let Some(word) = word else {
        return Ok(None);
    };
    budget.alloc("lr", count, size_of::<bool>())?;
    budget.work("lr", count)?;
    // A prefix conflict with one word spelling does not transfer to every
    // keyword. Actual keyword-prefix conflicts remain in `merge_conflicts`.
    let rivals = (0..count)
        .map(|i| !bounded || nullable[i] || sep.pure[i] || bit(&same[word], i))
        .collect();
    Ok(Some(WordInteractions {
        word,
        keywords,
        rivals,
    }))
}

/// `result[new][existing]` over internal tokens: whether `new` may not be
/// added to a state whose valid tokens include `existing`. `follow[t]` names
/// the internal tokens that may follow `t`. Also returns the word index and
/// certified keyword membership, so finished-row compaction can retain the
/// borrowed word recognizer's rivals without changing item propagation.
pub(crate) fn merge_conflicts_with_budget(
    grammar: &PreparedGrammar,
    follow: &[(Vec<usize>, bool)],
    budget: &Budget,
) -> Result<TokenInteractions, CompileError> {
    let count = grammar.tokens.len();
    budget.work("lr", 1 + count)?;
    budget.alloc("lr", count, 3 * size_of::<Bytes>() + 3 * size_of::<bool>())?;
    let TokenFacts {
        mut dfa,
        mut seeds,
        starts,
        separator_seeds,
        word,
        keywords,
        ..
    } = TokenFacts::new(
        grammar,
        budget,
        "lr",
        |index| Sym::checked_index(index, "lr", "token"),
        u16::MAX,
    )?;
    let nullable: Vec<bool> = starts
        .iter()
        .map(|&s| s != DEAD && dfa.accepts[s as usize].is_some())
        .collect();
    let first: Vec<Bytes> = starts.iter().map(|&s| dfa.first_bytes(s)).collect();
    let separators = dfa.separated_start(Vec::new(), Vec::new(), &separator_seeds)?;
    dfa.finish()?;
    let separator_first = dfa.first_bytes(separators);

    // A nullable token can still rival another token after consuming bytes.
    // The union describes shared nonempty spellings and prefix extensions.
    for (seed, nullable) in seeds.iter_mut().zip(&nullable) {
        seed.nonempty = *nullable;
    }
    let base = dfa.rows.len();
    let union = dfa.start(seeds)?;
    let bounded = dfa.finish_within(base.saturating_add(MAX_SETS))?;

    let union_matrices = collect_union_conflicts(
        (&dfa, union),
        bounded,
        follow,
        (&first, &nullable, separator_first),
        count,
        budget,
    )?;
    let sep_facts = separator_conflicts(
        grammar,
        &dfa,
        (&starts, &first, &nullable),
        (separators, separator_first),
    )?;
    let merge_conflicts = build_merge_matrix(
        count,
        bounded,
        (&first, &nullable),
        &sep_facts,
        &union_matrices,
        (word, &keywords),
        budget,
    )?;
    let reuse_rivals = build_reuse_rivals(
        grammar,
        &sep_facts,
        &union_matrices,
        (word, &keywords),
        budget,
    )?;
    let word = build_word_interactions(
        word,
        count,
        bounded,
        &nullable,
        &sep_facts,
        (&union_matrices.same, keywords),
        budget,
    )?;
    Ok(TokenInteractions {
        merge_conflicts,
        reuse_rivals,
        bounded,
        word,
    })
}
