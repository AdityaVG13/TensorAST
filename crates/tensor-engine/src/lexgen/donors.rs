//! Borrowing is a relation between complete lexical modes, not individual tokens.
//! Another observing mode must carry the identical restricted terminal set and
//! cover the receiver's external mask. A closing delimiter can also borrow from
//! a mode with a narrower scanner mask and a superset of its ordinary vocabulary.
//! External-backed spellings are not portable under either proof.
use super::{SeparatorCloseContext, TokenSet, facts::TokenFacts};
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PreparedGrammar, Sym, SymKind};
use crate::language::SymbolId;
use crate::lr::{Automaton, LrAction, LrState};
use crate::scan::ScannerConfig;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

/// Equal-precedence immediate and ordinary spellings. A mode may borrow either
/// alone, but it cannot invent an adjacency requirement when it borrows both.
pub(super) struct LiteralTwins(Vec<(u16, u16)>);

pub(super) struct Cohort {
    members: Vec<u64>,
    internal_members: Vec<u64>,
    shares_error: bool,
    pub(super) admits_end: bool,
}

impl Cohort {
    fn observes(&self, token: u16) -> bool {
        let token = usize::from(token);
        self.members[token / 64] & (1 << (token % 64)) != 0
    }

    pub(super) fn include_prefixes(
        &self,
        prefixes: &[u16],
        recognized: &mut Vec<u16>,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        budget.work("lexgen", prefixes.len())?;
        for &id in prefixes {
            if self.observes(id) {
                budget.alloc("lexgen", 1, size_of::<u16>())?;
                recognized.push(id);
            }
        }
        Ok(())
    }

    fn observes_internal(&self, token: u16) -> bool {
        let token = usize::from(token);
        self.internal_members
            .get(token / 64)
            .is_some_and(|bits| bits & (1 << (token % 64)) != 0)
    }

    /// A cohort supplies the short observation. A longer foreign spelling
    /// in the same pool can cover it when a real shift of the compound leads
    /// to the receiver's mode.
    pub(super) fn keeps_prefix(&self, compound: u16, prefix: u16, follows_compound: bool) -> bool {
        !self.shares_error
            && self.observes(prefix)
            && (!self.observes(compound) || !follows_compound)
    }
}

struct CohortPool {
    owner: usize,
    members: Vec<u64>,
    conflicts: Vec<u64>,
    admits_end: bool,
}

impl CohortPool {
    fn row(
        automaton: &Automaton,
        owner: usize,
        tokens: impl ExactSizeIterator<Item = usize>,
        prefixes: &[u16],
        admits_end: bool,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let blockers = &automaton.lexical_blockers;
        let words = blockers.len().div_ceil(64);
        budget.alloc("lexgen", words, 2 * size_of::<u64>())?;
        budget.work("lexgen", words.saturating_mul(2 + tokens.len()))?;
        let mut members = vec![0u64; words];
        let mut conflicts = vec![0u64; words];
        for t in tokens {
            let row = blockers
                .get(t)
                .filter(|r| r.len() == words)
                .ok_or_else(|| super::error("invalid lexical conflict row"))?;
            members[t / 64] |= 1 << (t % 64);
            if let Some(rivals) = automaton.lexical_reuse_rivals.get(t) {
                let search = 1 + rivals.len().checked_ilog2().unwrap_or(0) as usize;
                budget.work("lexgen", prefixes.len().saturating_mul(search))?;
                for &id in prefixes {
                    let j = usize::from(id);
                    if rivals.binary_search(&j).is_ok() {
                        conflicts[j / 64] |= 1 << (j % 64);
                    }
                }
            }
            for (dst, src) in conflicts.iter_mut().zip(row) {
                *dst |= src;
            }
        }
        Ok(Self {
            owner,
            members,
            conflicts,
            admits_end,
        })
    }

    fn place(
        &self,
        pools: &mut Vec<Self>,
        sets: &[TokenSet],
        observing: bool,
        match_external: bool,
        budget: &Budget,
    ) -> Result<usize, CompileError> {
        let (_, reserved, external) = &sets[self.owner];
        let words = self.members.len();
        for (index, pool) in pools.iter_mut().enumerate() {
            budget.work("lexgen", 1 + words + reserved.len() + external.len())?;
            let (_, peer_reserved, peer_external) = &sets[pool.owner];
            if peer_reserved != reserved || match_external && peer_external != external {
                continue;
            }
            if (0..words).any(|w| {
                self.members[w] & !pool.members[w] & pool.conflicts[w] != 0
                    || pool.members[w] & !self.members[w] & self.conflicts[w] != 0
            }) {
                continue;
            }
            if observing {
                budget.work("lexgen", words.saturating_mul(2))?;
                for w in 0..words {
                    pool.members[w] |= self.members[w];
                    pool.conflicts[w] |= self.conflicts[w];
                }
            }
            pool.admits_end |= self.admits_end;
            return Ok(index);
        }
        budget.alloc("lexgen", words, 2 * size_of::<u64>())?;
        budget.work("lexgen", words.saturating_mul(2))?;
        let index = pools.len();
        pools.push(Self {
            owner: self.owner,
            members: self.members.clone(),
            conflicts: self.conflicts.clone(),
            admits_end: self.admits_end,
        });
        Ok(index)
    }
}

fn widest_first(order: &mut [usize], sets: &[TokenSet], observing: &[bool]) {
    order.sort_unstable_by_key(|&i| (!observing[i], std::cmp::Reverse(sets[i].0.len()), i));
}

pub(super) fn pattern_groups(
    automaton: &Automaton,
    election: Option<(&[u16], &[bool])>,
    sets: &[TokenSet],
    observing: &[bool],
    facts: &TokenFacts,
    word_conflicts: &[bool],
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    budget.alloc(
        "lexgen",
        sets.len(),
        (3 + usize::from(election.is_some())) * size_of::<usize>() + size_of::<CohortPool>(),
    )?;
    budget.work(
        "lexgen",
        sets.len()
            .saturating_mul(3 + sets.len().checked_ilog2().unwrap_or(0) as usize),
    )?;
    let mut order: Vec<_> = (0..sets.len()).collect();
    if let Some((modes, _)) = election {
        budget.work("lexgen", modes.len())?;
        let mut widths = vec![0; sets.len()];
        for (state, &mode) in automaton
            .states
            .iter()
            .zip(modes)
            .take(automaton.decision_base as usize)
        {
            let width = &mut widths[usize::from(mode)];
            *width = (*width).max(state.actions.len() + state.gotos.len());
        }
        order.sort_unstable_by_key(|&i| {
            (
                !observing[i],
                i != 0,
                std::cmp::Reverse(widths[i]),
                sets[i].0.first().copied(),
                i,
            )
        });
    } else {
        widest_first(&mut order, sets, observing);
    }
    let mut pools = Vec::with_capacity(sets.len());
    let mut groups = vec![0; sets.len()];
    let mut owners = vec![usize::MAX; sets.len()];
    for index in order {
        let valid = &sets[index].0;
        budget.work("lexgen", 3 * valid.len())?;
        let literal = super::receiver::literal_keywords(valid, facts.word, word_conflicts);
        let tokens = valid.iter().map(|&t| {
            let id = usize::from(t);
            if !literal && facts.keywords[id] {
                facts.word.unwrap_or(id)
            } else {
                id
            }
        });
        let row = CohortPool::row(automaton, index, tokens, &[], false, budget)?;
        let group = row.place(&mut pools, sets, observing[index], true, budget)?;
        if owners[group] == usize::MAX && election.is_none_or(|(_, eligible)| eligible[index]) {
            owners[group] = index;
        }
        groups[index] = group;
    }
    budget.work("lexgen", groups.len())?;
    for group in &mut groups {
        *group = owners[*group];
    }
    Ok(groups)
}

fn caller_ranks(
    automaton: &Automaton,
    modes: &[u16],
    mode_count: usize,
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    let count = (automaton.decision_base as usize).min(automaton.states.len());
    budget.alloc("lexgen", count + 1 + mode_count, size_of::<usize>())?;
    budget.work(
        "lexgen",
        mode_count + (count + 1).saturating_mul(2 + (count + 1).ilog2() as usize),
    )?;
    let mut rows = Vec::with_capacity(count + 1);
    rows.push(count);
    rows.extend(0..count);
    let key = crate::compile::partition::row_priority(count, 0, |id| {
        let row = &automaton.states[id];
        row.actions.len() + row.gotos.len()
    });
    rows.sort_unstable_by_key(|&id| key(id));
    let mut ranks = vec![usize::MAX; mode_count];
    for (rank, &id) in rows.iter().enumerate().skip(1) {
        let slot = &mut ranks[usize::from(modes[id])];
        *slot = (*slot).min(rank);
    }
    Ok(ranks)
}

impl LiteralTwins {
    pub(super) fn build(grammar: &PreparedGrammar, budget: &Budget) -> Result<Self, CompileError> {
        let mut adjacent = BTreeMap::<_, Vec<u16>>::new();
        let mut pairs = Vec::new();
        for immediate in [true, false] {
            for (id, token) in grammar.tokens.iter().enumerate() {
                budget.work("lexgen", 1)?;
                if token.immediate != immediate {
                    continue;
                }
                let crate::grammar::Rule::String(text) = &token.rule else {
                    continue;
                };
                let key = (text.as_ref(), token.precedence);
                budget.work(
                    "lexgen",
                    (1 + text.len())
                        .saturating_mul(1 + adjacent.len().checked_ilog2().unwrap_or(0) as usize),
                )?;
                let tid = u16::try_from(id).unwrap_or(u16::MAX);
                if immediate {
                    budget.alloc("lexgen", 1, 80)?;
                    adjacent.entry(key).or_default().push(tid);
                } else if let Some(ids) = adjacent.get(&key) {
                    budget.alloc("lexgen", ids.len(), size_of::<(u16, u16)>())?;
                    pairs.extend(ids.iter().map(|&other| (other, tid)));
                }
            }
            if adjacent.is_empty() {
                break;
            }
        }
        Ok(Self(pairs))
    }

    /// Literal-only modes can use the error lexer when none of their spellings
    /// starts a longer recovery pattern. A skipped extra is not local syntax.
    pub(super) fn portable_literals(
        &self,
        grammar: &PreparedGrammar,
        facts: &TokenFacts,
        recovery: &[u16],
        extras: &[usize],
        budget: &Budget,
    ) -> Result<Vec<bool>, CompileError> {
        if self.0.is_empty() || facts.word.is_none() {
            return Ok(Vec::new());
        }
        let count = grammar.tokens.len();
        budget.alloc("lexgen", count, size_of::<bool>())?;
        budget.work("lexgen", count + extras.len())?;
        let mut portable = vec![false; count];
        for &id in extras {
            portable[id] = true;
        }
        for (i, token) in grammar.tokens.iter().enumerate() {
            let crate::grammar::Rule::String(text) = &token.rule else {
                continue;
            };
            if portable[i] || text.is_empty() {
                continue;
            }
            portable[i] = true;
            for &id in recovery {
                let id = usize::from(id);
                budget.work("lexgen", 1)?;
                if grammar.tokens[id].from_string || facts.keywords[id] || facts.word == Some(id) {
                    continue;
                }
                let mut state = facts.starts[id];
                for byte in text.bytes() {
                    if state == crate::lexer::DEAD {
                        break;
                    }
                    budget.work("lexgen", 1)?;
                    state = facts.dfa.rows[state as usize]
                        [usize::from(facts.dfa.classes[usize::from(byte)])];
                }
                if state != crate::lexer::DEAD {
                    budget.work("lexgen", facts.dfa.width)?;
                    if facts.dfa.rows[state as usize]
                        .iter()
                        .any(|&target| target != crate::lexer::DEAD)
                    {
                        portable[i] = false;
                        break;
                    }
                }
            }
        }
        Ok(portable)
    }

    /// A foreign spelling shared by two identities needs one consistent donor
    /// context. Pairwise compatibility is not transitive: partition the widest
    /// valid sets first so a small receiver cannot bridge incompatible donors.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) fn cohorts(
        &self,
        sets: &[TokenSet],
        (automaton, modes): (&Automaton, &[u16]),
        observing: &[bool],
        ends: Option<&[bool]>,
        borrowed_prefixes: bool,
        portable_literals: &[bool],
        alphabet: &super::recovery::Alphabet,
        word: Option<usize>,
        budget: &Budget,
    ) -> Result<Vec<Cohort>, CompileError> {
        let super::recovery::Alphabet { recovery, prefixes } = alphabet;
        let blockers = &automaton.lexical_blockers;
        if blockers.is_empty()
            || self.0.is_empty() && ends.is_none() && !borrowed_prefixes && prefixes.is_empty()
        {
            return Ok(Vec::new());
        }
        let words = blockers.len().div_ceil(64);
        budget.alloc("lexgen", words, size_of::<u64>())?;
        budget.work("lexgen", words.saturating_add(recovery.len()))?;
        let mut error = vec![0_u64; words];
        for &symbol in recovery {
            let id = usize::from(symbol);
            error[id / 64] |= 1 << (id % 64);
        }
        budget.work(
            "lexgen",
            sets.iter().map(|(_, _, mask)| mask.len() + 1).sum(),
        )?;
        let shares_internal = word.is_some() && sets.windows(2).any(|pair| pair[0].2 != pair[1].2);
        budget.alloc(
            "lexgen",
            sets.len(),
            size_of::<usize>()
                + size_of::<(usize, bool, Option<usize>)>()
                + (1 + usize::from(shares_internal)) * size_of::<CohortPool>()
                + size_of::<Cohort>(),
        )?;
        budget.work(
            "lexgen",
            sets.len().saturating_mul(2 + sets.len().ilog2() as usize),
        )?;
        let mut order: Vec<_> = (0..sets.len()).collect();
        if prefixes.is_empty() {
            widest_first(&mut order, sets, observing);
        } else {
            let ranks = caller_ranks(automaton, modes, sets.len(), budget)?;
            order.sort_unstable_by_key(|&i| (!observing[i], ranks[i], i));
        }
        let mut pools = Vec::with_capacity(sets.len());
        let mut internal_pools = shares_internal.then(|| Vec::with_capacity(sets.len()));
        let mut membership = vec![(0, false, None); sets.len()];
        for i in order {
            let (valid, _, external) = &sets[i];
            let row = CohortPool::row(
                automaton,
                i,
                valid.iter().copied().map(usize::from),
                prefixes,
                ends.is_some_and(|ends| ends[i]),
                budget,
            )?;
            // A word-reading mode can share the failed observation without
            // borrowing keyword admission. Its ordinary tokens must all be in
            // the error vocabulary, and no new token may shadow a local one.
            budget.work("lexgen", words + 1 + valid.len())?;
            let shares_error = external.is_empty()
                && word.is_some_and(|id| {
                    u16::try_from(id).is_ok_and(|id| valid.binary_search(&id).is_ok())
                        || !portable_literals.is_empty()
                            && valid.iter().all(|&id| portable_literals[usize::from(id)])
                })
                && (0..words).all(|w| {
                    row.members[w] & !error[w] == 0
                        && (error[w] & !row.members[w]) & row.conflicts[w] == 0
                });
            let index = row.place(&mut pools, sets, observing[i], true, budget)?;
            let internal = internal_pools
                .as_mut()
                .map(|pools| row.place(pools, sets, observing[i], false, budget))
                .transpose()?;
            membership[i] = (index, shares_error, internal);
        }
        let member_words = words
            .saturating_mul(sets.len())
            .saturating_mul(1 + usize::from(shares_internal));
        budget.alloc("lexgen", member_words, size_of::<u64>())?;
        budget.work("lexgen", member_words)?;
        Ok(membership
            .into_iter()
            .map(|(p, shares_error, internal)| Cohort {
                members: pools[p].members.clone(),
                internal_members: internal
                    .and_then(|index| internal_pools.as_ref()?.get(index))
                    .map_or_else(Vec::new, |pool| pool.members.clone()),
                admits_end: pools[p].admits_end,
                shares_error,
            })
            .collect())
    }

    pub(super) fn retain(
        &self,
        cohort: Option<&Cohort>,
        keyword_peers: Option<&[bool]>,
        recovery: &[u16],
        valid: &[u16],
        recognized: &mut Vec<u16>,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let search = 1 + recognized.len().checked_ilog2().unwrap_or(0) as usize;
        for &(adjacent, ordinary) in &self.0 {
            if let Some(cohort) = cohort {
                if let Some(peers) = keyword_peers {
                    budget.work("lexgen", 2 + search)?;
                    if peers[usize::from(ordinary)]
                        && !peers[usize::from(adjacent)]
                        && recognized.binary_search(&adjacent).is_err()
                    {
                        continue;
                    }
                }
                budget.work(
                    "lexgen",
                    4 * search + 2 * (1 + recovery.len().checked_ilog2().unwrap_or(0) as usize),
                )?;
                if cohort.shares_error
                    && [ordinary, adjacent].iter().all(|id| {
                        valid.binary_search(id).is_err()
                            && recognized.binary_search(id).is_ok()
                            && recovery.binary_search(id).is_ok()
                    })
                {
                    continue;
                }
                for id in [ordinary, adjacent] {
                    budget.work("lexgen", 2 * search)?;
                    if valid.binary_search(&id).is_err()
                        && !cohort.observes(id)
                        && let Ok(index) = recognized.binary_search(&id)
                    {
                        budget.work("lexgen", recognized.len() - index)?;
                        recognized.remove(index);
                    }
                }
            }
            budget.work("lexgen", 3 * search)?;
            if valid.binary_search(&adjacent).is_err()
                && recognized.binary_search(&ordinary).is_ok()
                && let Ok(index) = recognized.binary_search(&adjacent)
            {
                budget.work("lexgen", recognized.len() - index)?;
                recognized.remove(index);
            }
        }
        Ok(())
    }
}

type Mask<'a> = BTreeMap<&'a [u16], Vec<bool>>;
fn donor_mask<'a, K: Ord>(
    masks: &'a mut BTreeMap<K, Vec<bool>>,
    key: K,
    tokens: usize,
    budget: &Budget,
) -> Result<&'a mut Vec<bool>, CompileError> {
    Ok(match masks.entry(key) {
        Entry::Occupied(e) => e.into_mut(),
        Entry::Vacant(e) => {
            budget.alloc("lexgen", 1, tokens + 128)?;
            e.insert(vec![false; tokens])
        }
    })
}
pub(super) type SeparatorCloses = BTreeMap<SymbolId, Option<u16>>;

pub(super) struct Restricted<'a> {
    sets: &'a [TokenSet],
    classes: Vec<usize>,
    donors: Vec<Mask<'a>>,
    literals: Vec<bool>,
    closers: Vec<bool>,
    separator_closes: SeparatorCloses,
    extras: Vec<bool>,
    closing_donors: Vec<Vec<usize>>,
    keyword_peers: BTreeMap<usize, Vec<bool>>,
    word: Option<u16>,
    word_literals: Vec<WordLiteral>,
}

struct WordLiteral {
    token: u16,
    extensions: Vec<u16>,
}

fn word_literals(
    grammar: &PreparedGrammar,
    facts: &TokenFacts,
    literals: &[bool],
    recovery: &[u16],
    budget: &Budget,
) -> Result<Vec<WordLiteral>, CompileError> {
    let mut prefixes = Vec::new();
    if facts.word.is_none() {
        return Ok(prefixes);
    }
    for &token in recovery {
        budget.work("lexgen", 1)?;
        let index = usize::from(token);
        if !literals[index] || !facts.word_like[index] || facts.keywords[index] {
            continue;
        }
        let crate::grammar::Rule::String(prefix) = &grammar.tokens[index].rule else {
            continue;
        };
        let mut extensions = Vec::new();
        for (other, spec) in grammar.tokens.iter().enumerate() {
            budget.work("lexgen", 1 + prefix.len())?;
            if matches!(&spec.rule, crate::grammar::Rule::String(text)
                if text.len() > prefix.len() && text.starts_with(prefix.as_ref()))
            {
                budget.alloc("lexgen", 1, size_of::<u16>())?;
                extensions.push(u16::try_from(other).unwrap_or(u16::MAX));
            }
        }
        budget.alloc("lexgen", 1, size_of::<WordLiteral>())?;
        prefixes.push(WordLiteral { token, extensions });
    }
    Ok(prefixes)
}

/// A pure closing literal ends both the empty and populated forms of the
/// same production group. The lexer can recognize its bytes after scanning
/// in the receiver's own external context.
pub(super) fn paired_closing_literals(
    grammar: &PreparedGrammar,
    literals: &[bool],
    facts: &TokenFacts,
    budget: &Budget,
) -> Result<Vec<bool>, CompileError> {
    budget.alloc("lexgen", literals.len(), size_of::<bool>())?;
    let mut closes = vec![false; literals.len()];
    let pair = |open: crate::grammar::Sym, close: crate::grammar::Sym| {
        if open.kind != SymKind::Terminal || close.kind != SymKind::Terminal || open == close {
            return None;
        }
        let (open, close) = (usize::from(open.index), usize::from(close.index));
        (literals[open] && literals[close] && !facts.word_like[open] && !facts.word_like[close])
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
                && let Some(pair) = pair(open.symbol, close.symbol)
            {
                budget.alloc("lexgen", 1, 64)?;
                pairs.insert(pair);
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
                && let Some((left, right)) = pair(open.symbol, close.symbol)
                && pairs.contains(&(left, right))
            {
                closes[right] = true;
            }
        }
    }
    Ok(closes)
}

pub(super) fn separator_closes(
    ctx: &SeparatorCloseContext<'_>,
    paired_portable: &[bool],
    budget: &Budget,
) -> Result<SeparatorCloses, CompileError> {
    let mut closes = SeparatorCloses::new();
    let Some(scanner) = ctx.scanner.filter(|scanner| scanner.entry_count() != 0) else {
        return Ok(closes);
    };
    let native_count = match ctx.automaton.decision_base {
        0 => ctx.automaton.states.len(),
        base => base as usize,
    };
    for row in ctx.automaton.states.iter().take(native_count) {
        budget.work("lexgen", row.actions.len().saturating_add(1))?;
        for (symbol, actions) in &row.actions {
            let Some((id, target)) = separator_shift(ctx, scanner, (*symbol, actions), budget)?
            else {
                continue;
            };
            let successor = &ctx.automaton.states[target as usize];
            let evidence = successor_close(ctx.grammar, successor, paired_portable, budget)?;
            record_separator_close(&mut closes, id, evidence, budget)?;
        }
    }
    Ok(closes)
}

fn separator_shift(
    ctx: &SeparatorCloseContext<'_>,
    scanner: &ScannerConfig,
    (symbol, actions): (Sym, &[LrAction]),
    budget: &Budget,
) -> Result<Option<(SymbolId, u32)>, CompileError> {
    let [
        LrAction::Shift {
            state,
            extra: false,
        },
    ] = actions
    else {
        return Ok(None);
    };
    let index = usize::from(symbol.index);
    if symbol.kind != SymKind::External || ctx.grammar.externals[index].internal.is_some() {
        return Ok(None);
    }
    budget.work("lexgen", ctx.grammar.extra_symbols.len())?;
    if ctx.grammar.extra_symbols.contains(&symbol) {
        return Ok(None);
    }
    let id = ctx.external_ids[index];
    budget.work("lexgen", scanner.entry_count())?;
    Ok(scanner.is_terminator(id).then_some((id, *state)))
}

#[derive(Clone, Copy)]
enum CloseEvidence {
    Unrelated,
    Unique(u16),
    Blocked,
}

fn successor_close(
    grammar: &PreparedGrammar,
    row: &LrState,
    paired_portable: &[bool],
    budget: &Budget,
) -> Result<CloseEvidence, CompileError> {
    budget.work("lexgen", row.actions.len().saturating_add(1))?;
    let mut closer = None;
    for (symbol, actions) in &row.actions {
        if symbol.kind == SymKind::End {
            return Ok(CloseEvidence::Blocked);
        }
        let index = usize::from(symbol.index);
        if symbol.kind != SymKind::Terminal
            || !paired_portable[index]
            || grammar.tokens[index].immediate
            || !matches!(
                actions.as_slice(),
                [LrAction::Shift { extra: false, .. } | LrAction::Reduce { .. }]
            )
        {
            continue;
        }
        if closer
            .replace(symbol.index)
            .is_some_and(|seen| seen != symbol.index)
        {
            return Ok(CloseEvidence::Blocked);
        }
    }
    Ok(closer.map_or(CloseEvidence::Unrelated, CloseEvidence::Unique))
}

fn separator_lookup_work(closes: &SeparatorCloses) -> usize {
    1 + closes.len().checked_ilog2().unwrap_or(0) as usize
}

fn record_separator_close(
    closes: &mut SeparatorCloses,
    id: SymbolId,
    evidence: CloseEvidence,
    budget: &Budget,
) -> Result<(), CompileError> {
    let candidate = match evidence {
        CloseEvidence::Unrelated => return Ok(()),
        CloseEvidence::Unique(token) => Some(token),
        CloseEvidence::Blocked => None,
    };
    budget.work("lexgen", separator_lookup_work(closes))?;
    match closes.entry(id) {
        Entry::Vacant(entry) => {
            budget.alloc("lexgen", 1, size_of::<(SymbolId, Option<u16>)>())?;
            entry.insert(candidate);
        }
        Entry::Occupied(mut entry) if *entry.get() != candidate => {
            *entry.get_mut() = None;
        }
        Entry::Occupied(_) => {}
    }
    Ok(())
}

struct RestrictedAlphabet {
    shared: Vec<bool>,
    literals: Vec<bool>,
    extras: Vec<bool>,
}

impl RestrictedAlphabet {
    fn new(
        grammar: &PreparedGrammar,
        portable: &[u16],
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let n = grammar.tokens.len();
        budget.alloc("lexgen", n, 3)?;
        let mut shared = vec![false; n];
        let mut literals = vec![false; n];
        let mut extras = vec![false; n];
        budget.work("lexgen", grammar.extra_symbols.len())?;
        for symbol in &grammar.extra_symbols {
            if symbol.kind == SymKind::Terminal {
                extras[usize::from(symbol.index)] = true;
            }
        }
        budget.work(
            "lexgen",
            portable.len().saturating_add(grammar.externals.len()),
        )?;
        for &id in portable {
            let i = usize::from(id);
            shared[i] = true;
            literals[i] = grammar.tokens[i].from_string;
        }
        for ext in &grammar.externals {
            if let Some(s) = ext.internal
                && s.kind == SymKind::Terminal
            {
                literals[usize::from(s.index)] = false;
            }
        }
        Ok(Self {
            shared,
            literals,
            extras,
        })
    }
}

fn independent_literal(
    (token, restricted): (u16, &[u16]),
    facts: &TokenFacts,
    overlaps: &mut BTreeMap<(u16, u16), bool>,
    budget: &Budget,
) -> Result<bool, CompileError> {
    for &contextual in restricted {
        budget.work(
            "lexgen",
            1 + overlaps.len().checked_ilog2().unwrap_or(0) as usize,
        )?;
        let clash = match overlaps.entry((token, contextual)) {
            Entry::Occupied(e) => *e.get(),
            Entry::Vacant(e) => {
                budget.alloc("lexgen", 1, 32)?;
                *e.insert(facts.dfa.intersects(
                    facts.starts[usize::from(token)],
                    facts.starts[usize::from(contextual)],
                )?)
            }
        };
        if clash {
            return Ok(false);
        }
    }
    Ok(true)
}

fn lend_independent_literals(
    (valid, restricted): (&[u16], &[u16]),
    shared: &[bool],
    mask: &mut [bool],
    facts: &TokenFacts,
    overlaps: &mut BTreeMap<(u16, u16), bool>,
    budget: &Budget,
) -> Result<(), CompileError> {
    for &token in valid {
        let i = usize::from(token);
        if shared[i] && !mask[i] {
            mask[i] = independent_literal((token, restricted), facts, overlaps, budget)?;
        }
    }
    Ok(())
}

impl<'a> Restricted<'a> {
    pub(super) fn build(
        ctx: SeparatorCloseContext<'_>,
        sets: &'a [TokenSet],
        observing: &[bool],
        portable: &[u16],
        recovery: &[u16],
        facts: &TokenFacts,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        let grammar = ctx.grammar;
        let RestrictedAlphabet {
            shared,
            literals,
            extras,
        } = RestrictedAlphabet::new(grammar, portable, budget)?;
        let closers = paired_closing_literals(grammar, &literals, facts, budget)?;
        let separator_closes = separator_closes(&ctx, &closers, budget)?;
        let word_literals = word_literals(grammar, facts, &literals, recovery, budget)?;
        budget.alloc("lexgen", sets.len(), size_of::<usize>())?;
        budget.alloc("lexgen", 1, size_of::<Vec<usize>>())?;
        let mut restricted = Self {
            sets,
            classes: Vec::with_capacity(sets.len()),
            donors: vec![BTreeMap::new()],
            literals,
            closers,
            separator_closes,
            extras,
            closing_donors: vec![Vec::new()],
            keyword_peers: BTreeMap::new(),
            word: facts.word.and_then(|word| u16::try_from(word).ok()),
            word_literals,
        };
        restricted.index_modes(grammar, observing, &shared, facts, budget)?;
        restricted.index_keyword_peers(&ctx, observing, facts, budget)?;
        Ok(restricted)
    }

    /// A failed keyword boundary can turn an entire recovery run into an
    /// admitted terminator. Use the word context without that terminator to
    /// distinguish other group endings from unrelated expression spellings.
    fn index_keyword_peers(
        &mut self,
        ctx: &SeparatorCloseContext<'_>,
        observing: &[bool],
        facts: &TokenFacts,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let (Some(scanner), Some(word)) = (ctx.scanner, self.word) else {
            return Ok(());
        };
        let rows = u32::try_from(scanner.entry_count())
            .map_err(|_| super::error("scanner rows exceed u32"))?;
        for &end in ctx.external_ids {
            budget.work("lexgen", 1 + scanner.entry_count().saturating_mul(2))?;
            if !scanner.is_terminator(end)
                || !(0..rows).any(|row| {
                    scanner.substituted_eof(row, end)
                        && crate::scan::recovery_run_symbol(scanner, row).is_some()
                })
            {
                continue;
            }
            for (i, (valid, reserved, external)) in self.sets.iter().enumerate() {
                budget.work("lexgen", 1 + external.len() + valid.len() * 3)?;
                if !observing[i]
                    || external.len() <= 1
                    || !external.contains(&end)
                    || valid.contains(&word)
                    || !valid.iter().any(|&id| facts.keywords[usize::from(id)])
                    || !valid.iter().any(|&id| self.closers[usize::from(id)])
                {
                    continue;
                }
                for &donor in &self.closing_donors[self.classes[i]] {
                    let (other, held, mask) = &self.sets[donor];
                    budget.work("lexgen", 1 + external.len() + reserved.len())?;
                    if held != reserved || !external.iter().filter(|&&id| id != end).eq(mask) {
                        continue;
                    }
                    budget.work("lexgen", (valid.len() + other.len()).saturating_mul(18))?;
                    if !other.contains(&word)
                        || !valid.iter().all(|&id| {
                            self.closers[usize::from(id)] || other.binary_search(&id).is_ok()
                        })
                        || !other.iter().any(|&id| {
                            self.closers[usize::from(id)] && valid.binary_search(&id).is_err()
                        })
                    {
                        continue;
                    }
                    budget.work(
                        "lexgen",
                        1 + self.keyword_peers.len().checked_ilog2().unwrap_or(0) as usize,
                    )?;
                    let peers =
                        donor_mask(&mut self.keyword_peers, i, self.literals.len(), budget)?;
                    for &id in other {
                        peers[usize::from(id)] = self.literals[usize::from(id)];
                    }
                }
            }
        }
        Ok(())
    }

    fn index_modes(
        &mut self,
        grammar: &PreparedGrammar,
        observing: &[bool],
        shared: &[bool],
        facts: &TokenFacts,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let mut keys = BTreeMap::from([(Vec::new(), 0)]);
        let mut overlaps = BTreeMap::new();
        let sets = self.sets;
        for (index, ((valid, _, external), &observe)) in sets.iter().zip(observing).enumerate() {
            budget.work("lexgen", 1 + valid.len().saturating_mul(16))?;
            budget.alloc("lexgen", valid.len(), size_of::<u16>())?;
            let key: Vec<u16> = valid
                .iter()
                .copied()
                .filter(|&id| !shared[usize::from(id)])
                .collect();
            let portable_only = key.is_empty();
            if observe && !portable_only {
                // A portable token can leave its restricted class only when none
                // of the omitted lexical programs recognizes the same spelling.
                let mask = donor_mask(&mut self.donors[0], external, shared.len(), budget)?;
                lend_independent_literals(
                    (valid, &key),
                    shared,
                    mask,
                    facts,
                    &mut overlaps,
                    budget,
                )?;
            }
            let class = self.intern_class(&mut keys, key, budget)?;
            self.classes.push(class);
            if observe {
                self.observe_mode(
                    (class, index),
                    (valid, external),
                    (grammar, shared),
                    portable_only,
                    budget,
                )?;
            }
        }
        Ok(())
    }

    fn intern_class(
        &mut self,
        keys: &mut BTreeMap<Vec<u16>, usize>,
        key: Vec<u16>,
        budget: &Budget,
    ) -> Result<usize, CompileError> {
        match keys.entry(key) {
            Entry::Occupied(entry) => Ok(*entry.get()),
            Entry::Vacant(entry) => {
                budget.alloc("lexgen", 1, 128 + size_of::<Vec<usize>>())?;
                let class = self.donors.len();
                self.donors.push(BTreeMap::new());
                self.closing_donors.push(Vec::new());
                entry.insert(class);
                Ok(class)
            }
        }
    }

    fn observe_mode(
        &mut self,
        (class, index): (usize, usize),
        (valid, external): (&[u16], &'a [u16]),
        (grammar, shared): (&PreparedGrammar, &[bool]),
        portable_only: bool,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let mask = donor_mask(&mut self.donors[class], external, shared.len(), budget)?;
        for &id in valid {
            let token = usize::from(id);
            mask[token] |= portable_only
                || self.literals[token]
                || shared[token] && !grammar.tokens[token].from_string;
        }
        if !external.is_empty() && valid.iter().any(|&id| self.closers[usize::from(id)]) {
            budget.alloc("lexgen", 1, size_of::<usize>())?;
            self.closing_donors[class].push(index);
        }
        Ok(())
    }

    fn separator_loan(
        &self,
        external: &[SymbolId],
        budget: &Budget,
    ) -> Result<Option<u16>, CompileError> {
        if self.separator_closes.is_empty() {
            return Ok(None);
        }
        budget.work(
            "lexgen",
            external
                .len()
                .saturating_mul(separator_lookup_work(&self.separator_closes)),
        )?;
        let mut loan = None;
        for id in external {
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

    pub(super) fn filter(
        &self,
        index: usize,
        external: &[u16],
        available: &mut Vec<u16>,
        cohort: Option<&Cohort>,
        budget: &Budget,
    ) -> Result<Option<&[bool]>, CompileError> {
        let class = self.classes[index];
        let Some(group) = self.donors.get(class) else {
            available.clear();
            return Ok(None);
        };
        if !self.keyword_peers.is_empty() {
            budget.work("lexgen", 1 + self.keyword_peers.len().ilog2() as usize)?;
        }
        let peers = self.keyword_peers.get(&index).map(Vec::as_slice);
        let mut admitted = Vec::new();
        for (&mask, bits) in group {
            budget.work("lexgen", 1 + external.len().saturating_mul(16))?;
            if mask == external
                || peers.is_none() && external.iter().all(|id| mask.binary_search(id).is_ok())
            {
                budget.alloc("lexgen", 1, size_of::<(bool, &[bool])>())?;
                admitted.push((class == 0 || mask == external, bits));
            }
        }
        let borrowed = self.borrow_closers(index, external, budget)?;
        let loan = self.separator_loan(external, budget)?;
        budget.work(
            "lexgen",
            available.len().saturating_mul(
                3 + admitted.len() + borrowed.len().checked_ilog2().unwrap_or(0) as usize,
            ),
        )?;
        available.retain(|&id| {
            let token = usize::from(id);
            admitted.iter().any(|(share_patterns, bits)| {
                (*share_patterns || self.literals[token]) && bits[token]
            }) || peers.is_some_and(|bits| bits[token])
                || borrowed.contains(&id)
                || loan == Some(id)
        });
        if peers.is_none() {
            self.select_word_literals(&self.sets[index].0, cohort, available, budget)?;
        }
        Ok(peers)
    }

    fn borrow_closers(
        &self,
        index: usize,
        external: &[u16],
        budget: &Budget,
    ) -> Result<BTreeSet<u16>, CompileError> {
        let mut borrowed = BTreeSet::new();
        let (valid, reserved, _) = &self.sets[index];
        budget.work("lexgen", valid.len())?;
        // Extras alone cannot locate an ordinary syntax context.
        if external.len() <= 1 || valid.iter().all(|id| self.extras[usize::from(*id)]) {
            return Ok(borrowed);
        }
        // Keep this receiver's scanner mask. A single donor must observe
        // the receiver's whole ordinary vocabulary as well as the closer.
        // A union of partial donors can erase a contextual boundary.
        for &donor in &self.closing_donors[self.classes[index]] {
            let (other, other_reserved, mask) = &self.sets[donor];
            budget.work("lexgen", 1 + reserved.len())?;
            if mask.len() >= external.len()
                || other.len() <= valid.len()
                || other_reserved != reserved
            {
                continue;
            }
            budget.work(
                "lexgen",
                mask.len().saturating_mul(16) + valid.len().saturating_mul(16),
            )?;
            if mask.iter().all(|id| external.binary_search(id).is_ok())
                && valid.iter().all(|id| other.binary_search(id).is_ok())
            {
                self.collect_closers(other, &mut borrowed, budget)?;
            }
        }
        Ok(borrowed)
    }

    fn collect_closers(
        &self,
        tokens: &[u16],
        borrowed: &mut BTreeSet<u16>,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let search = 1 + borrowed
            .len()
            .saturating_add(tokens.len())
            .checked_ilog2()
            .unwrap_or(0) as usize;
        budget.work("lexgen", tokens.len().saturating_mul(search))?;
        for &id in tokens {
            if self.closers[usize::from(id)] && !borrowed.contains(&id) {
                budget.alloc("lexgen", 1, 64)?;
                borrowed.insert(id);
            }
        }
        Ok(())
    }

    /// A cohort without a word reading can observe a standalone literal
    /// from the fallback vocabulary. Keep any longer spelling already owned
    /// by that cohort. In the historical JS oracle, `"s" async` observes
    /// `as` but `(n) async` observes `async` at the same byte boundary.
    /// An existing donor may lend an isolated word literal as a prefix only
    /// when its internal cohort also observes it. This keeps `"s" letx`
    /// whole while `(n) letx` retains its prefix in nested caller contexts.
    fn select_word_literals(
        &self,
        valid: &[u16],
        cohort: Option<&Cohort>,
        available: &mut Vec<u16>,
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let (Some(cohort), Some(word)) = (cohort, self.word) else {
            return Ok(());
        };
        if valid.binary_search(&word).is_ok() || cohort.observes(word) {
            return Ok(());
        }
        let mut added = false;
        for literal in &self.word_literals {
            budget.work("lexgen", 1 + available.len() + literal.extensions.len())?;
            if let Some(position) = available.iter().position(|&id| id == literal.token) {
                if literal.extensions.is_empty()
                    && !cohort.observes(literal.token)
                    && !cohort.observes_internal(literal.token)
                    && valid.binary_search(&literal.token).is_err()
                {
                    budget.work("lexgen", available.len() - position)?;
                    available.remove(position);
                }
                continue;
            }
            if literal
                .extensions
                .iter()
                .any(|&token| cohort.observes(token))
            {
                continue;
            }
            budget.alloc("lexgen", 1, size_of::<u16>())?;
            available.push(literal.token);
            added = true;
        }
        if added {
            super::canonicalize(available, budget)?;
        }
        Ok(())
    }
}

/// A completed LR handle cannot consume another token. For that row alone,
/// EOF compatibility depends on empty accepts and separator interference, not
/// ordinary contextual tokens that cannot start on padding. Shift-capable rows
/// sharing its lexical mode retain the stricter complete-vocabulary proof.
pub(super) type BoundaryKey = (Vec<u16>, bool, bool);

/// An EOF donor cannot rely on an external absent from the receiver: that
/// scanner token may consume the very padding hiding this failure.
pub(super) fn collect_accepting_donors<'a>(
    modes: &[crate::lexer::Mode],
    boundary_keys: &'a [BoundaryKey],
    sets: &'a [TokenSet],
    budget: &Budget,
) -> Result<BTreeMap<&'a BoundaryKey, Vec<&'a [u16]>>, CompileError> {
    let mut accepting = BTreeMap::<_, Vec<&[u16]>>::new();
    budget.alloc(
        "lexgen",
        sets.len(),
        size_of::<(&BoundaryKey, Vec<&[u16]>)>() + 128,
    )?;
    for ((mode, key), (_, _, externals)) in modes.iter().zip(boundary_keys).zip(sets) {
        budget.work(
            "lexgen",
            (1 + key.0.len()) * (1 + sets.len().checked_ilog2().unwrap_or(0) as usize),
        )?;
        if mode.eof == crate::lexer::Eof::End {
            budget.alloc("lexgen", 1, size_of::<&[u16]>() * 4)?;
            accepting.entry(key).or_default().push(externals);
        }
    }
    Ok(accepting)
}

pub(super) fn borrow_eof_from_donors(
    modes: &mut [crate::lexer::Mode],
    boundary_keys: &[BoundaryKey],
    sets: &[TokenSet],
    accepting: &BTreeMap<&BoundaryKey, Vec<&[u16]>>,
    budget: &Budget,
) -> Result<(), CompileError> {
    for ((mode, key), (_, _, externals)) in modes.iter_mut().zip(boundary_keys).zip(sets) {
        budget.work(
            "lexgen",
            (1 + key.0.len()) * (1 + sets.len().checked_ilog2().unwrap_or(0) as usize),
        )?;
        if mode.eof != crate::lexer::Eof::Reject {
            continue;
        }
        let Some(donors) = accepting.get(key) else {
            continue;
        };
        for donor in donors {
            budget.work(
                "lexgen",
                1 + donor.len() * (1 + externals.len().checked_ilog2().unwrap_or(0) as usize),
            )?;
            if donor
                .iter()
                .all(|symbol| externals.binary_search(symbol).is_ok())
            {
                mode.eof = crate::lexer::Eof::End;
                break;
            }
        }
    }
    Ok(())
}

pub(super) fn completed_eof(
    automaton: &crate::lr::Automaton,
    (state_modes, modes, mode_specs): (
        &mut [u16],
        &mut Vec<crate::lexer::Mode>,
        &mut Vec<super::unified_dfa::ModeTokenSpec>,
    ),
    sets: &[TokenSet],
    (keys, accepting): (&[BoundaryKey], &BTreeMap<&BoundaryKey, Vec<&[u16]>>),
    facts: &TokenFacts,
    separator: u32,
    budget: &Budget,
) -> Result<(), CompileError> {
    use crate::lexer::DEAD;
    use crate::lr::LrAction;
    budget.alloc("lexgen", keys.len(), size_of::<Option<u16>>())?;
    let mut mapped = vec![None; keys.len()];
    for (state, mode_id) in automaton.states.iter().zip(state_modes) {
        let at = usize::from(*mode_id);
        if modes[at].eof != crate::lexer::Eof::Reject {
            continue;
        }
        let mut reduction = None;
        let mut complete = true;
        for (_, actions) in &state.actions {
            budget.work("lexgen", actions.len() + 1)?;
            for &action in actions {
                match action {
                    LrAction::Shift { extra: true, .. } => (),
                    LrAction::Reduce { production }
                        if reduction.get_or_insert(production) == &production => {}
                    _ => {
                        complete = false;
                        break;
                    }
                }
            }
            if !complete {
                break;
            }
        }
        if !complete || reduction.is_none() {
            continue;
        }
        if let Some(id) = mapped[at] {
            *mode_id = id;
            continue;
        }
        let (boundary, word, spaced) = &keys[at];
        budget.alloc("lexgen", boundary.len(), size_of::<u16>())?;
        let mut key = Vec::new();
        for &token in boundary {
            let i = usize::from(token);
            let start = facts.starts[i];
            budget.work("lexgen", facts.dfa.width + 1)?;
            if facts.word == Some(i)
                || start != DEAD
                    && (facts.dfa.accepts[start as usize].is_some()
                        || separator != DEAD
                            && facts.dfa.rows[start as usize]
                                .iter()
                                .zip(&facts.dfa.rows[separator as usize])
                                .any(|(&a, &b)| a != DEAD && b != DEAD))
            {
                key.push(token);
            }
        }
        let mut id = *mode_id;
        if key.len() != boundary.len()
            && let Some(donors) = accepting.get(&(key, *word, *spaced))
        {
            for donor in donors {
                budget.work("lexgen", 1 + donor.len().saturating_mul(16))?;
                if donor
                    .iter()
                    .all(|sym| sets[at].2.binary_search(sym).is_ok())
                {
                    id = u16::try_from(modes.len())
                        .map_err(|_| super::error("too many EOF lexer modes"))?;
                    budget.alloc("lexgen", 1, size_of::<crate::lexer::Mode>())?;
                    modes.push(crate::lexer::Mode {
                        eof: crate::lexer::Eof::End,
                        ..modes[at]
                    });
                    mode_specs.push(mode_specs[at].clone());
                    break;
                }
            }
        }
        mapped[at] = Some(id);
        *mode_id = id;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/lexer/paired_closers.rs"]
mod paired_closer_tests;
