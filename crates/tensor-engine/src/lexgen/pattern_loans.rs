use super::{facts::TokenFacts, Follow, SeparatorCloseContext, TokenSet};
use crate::compile::{control::Budget, CompileError};
use crate::grammar::PreparedGrammar;
use crate::lexer::DEAD;
use std::collections::HashSet;

pub(super) struct PatternLoans {
    shadows: Vec<Vec<u16>>,
    choices: Vec<Option<PatternChoice>>,
}

enum PatternChoice {
    Borrow(u16),
    Joined {
        prior: Option<u16>,
        pattern: u16,
        companion: Option<u16>,
    },
    Prefer(u16),
    Word(u16, Vec<u16>),
}

#[derive(PartialEq, Eq)]
pub(super) enum PatternEffect {
    Unchanged,
    Widened,
    Literal,
    Recheck,
}

impl PatternLoans {
    pub(super) fn build(
        ctx: SeparatorCloseContext<'_>,
        facts: &TokenFacts,
        (sets, modes): (&[TokenSet], &[u16]),
        follow: &Follow,
        (recovery, word_conflicts): (&[u16], &[bool]),
        separator_start: u32,
        budget: &Budget,
    ) -> Result<Self, CompileError> {
        if !ctx.automaton.lexical_rivals_bounded {
            return Ok(Self {
                shadows: Vec::new(),
                choices: Vec::new(),
            });
        }
        let shadows = error_shadows(ctx, facts, follow, recovery, separator_start, budget)?;
        budget.alloc(
            "lexgen",
            sets.len(),
            size_of::<Option<PatternChoice>>() + size_of::<&TokenSet>(),
        )?;
        let mut choices = Vec::with_capacity(sets.len());
        let mut offers = Vec::with_capacity(sets.len());
        for (set, &observes) in sets.iter().zip(&follow.observing) {
            budget.work("lexgen", 1 + set.0.len())?;
            if observes && set.0.iter().any(|&id| !shadows[usize::from(id)].is_empty()) {
                offers.push(set);
            }
        }
        let donors = PatternDonors {
            automaton: ctx.automaton,
            modes,
            sets,
            observing: &follow.observing,
            word_conflicts,
            grammar: ctx.grammar,
            facts,
            offers: &offers,
            extras: &follow.extras,
            recovery,
            rivals: &ctx.automaton.lexical_reuse_rivals,
            shadows: &shadows,
        };
        let word_offers = donors.word_offers(budget)?;
        for (index, receiver) in sets.iter().enumerate() {
            let mut choice = donors.closest(receiver, budget)?.map(PatternChoice::Borrow);
            if choice.is_none() && !word_offers.is_empty() {
                let mode = u16::try_from(index).map_err(|_| super::error("mode exceeds u16"))?;
                choice =
                    donors.foreign_word(receiver, mode, &word_offers, &follow.shifted, budget)?;
            }
            choices.push(choice);
        }
        donors.resolve_subsets(&mut choices, budget)?;
        donors.split_loans(&mut choices, budget)?;
        Ok(Self { shadows, choices })
    }

    pub(super) fn apply(
        &self,
        index: usize,
        recognized: &mut Vec<u16>,
        budget: &Budget,
    ) -> Result<PatternEffect, CompileError> {
        let Some(Some(choice)) = self.choices.get(index) else {
            return Ok(PatternEffect::Unchanged);
        };
        let mut joined = false;
        let token = match choice {
            PatternChoice::Joined {
                prior,
                pattern,
                companion,
            } => {
                for other in [*prior, *companion].into_iter().flatten() {
                    joined |= self.select(other, recognized, budget)?;
                }
                *pattern
            }
            PatternChoice::Borrow(token) => *token,
            PatternChoice::Word(token, literals) => {
                if !literals.is_empty() {
                    budget.alloc("lexgen", literals.len(), size_of::<u16>())?;
                    recognized.extend_from_slice(literals);
                    super::canonicalize(recognized, budget)?;
                }
                *token
            }
            PatternChoice::Prefer(token) => {
                budget.work(
                    "lexgen",
                    1 + recognized.len().checked_ilog2().unwrap_or(0) as usize,
                )?;
                if recognized.binary_search(token).is_err() {
                    return Ok(PatternEffect::Unchanged);
                }
                *token
            }
        };
        let changed = self.select(token, recognized, budget)? || joined;
        Ok(match choice {
            PatternChoice::Word(_, literals) if literals.is_empty() => PatternEffect::Recheck,
            PatternChoice::Word(..) => PatternEffect::Literal,
            _ if changed => PatternEffect::Widened,
            _ => PatternEffect::Unchanged,
        })
    }

    fn select(
        &self,
        token: u16,
        recognized: &mut Vec<u16>,
        budget: &Budget,
    ) -> Result<bool, CompileError> {
        let before = recognized.len();
        let shadows = &self.shadows[usize::from(token)];
        budget.work(
            "lexgen",
            recognized
                .len()
                .saturating_mul(3 + shadows.len().checked_ilog2().unwrap_or(0) as usize),
        )?;
        recognized.retain(|id| shadows.binary_search(id).is_err());
        let mut changed = before != recognized.len();
        if let Err(index) = recognized.binary_search(&token) {
            budget.alloc("lexgen", 1, size_of::<u16>())?;
            recognized.insert(index, token);
            changed = true;
        }
        Ok(changed)
    }
}

fn caller_index(
    automaton: &crate::lr::Automaton,
    modes: &[u16],
    size: usize,
    budget: &Budget,
) -> Result<Vec<Vec<usize>>, CompileError> {
    budget.alloc("lexgen", size, size_of::<Vec<usize>>())?;
    budget.alloc("lexgen", modes.len(), size_of::<usize>())?;
    budget.work("lexgen", size + modes.len())?;
    let mut owners = vec![Vec::new(); size];
    for (index, &mode) in modes
        .iter()
        .enumerate()
        .take(automaton.decision_base as usize)
    {
        owners[usize::from(mode)].push(index);
    }
    Ok(owners)
}

type SplitOffer = (u16, Option<u16>);
type PartnerKey<'a> = (Vec<u16>, &'a [u16], &'a [u16]);

struct SplitPartners<'a> {
    pattern: u16,
    compound: u16,
    exact: HashSet<PartnerKey<'a>>,
    shifted: Vec<usize>,
}

#[derive(Default)]
struct SplitIndex {
    groups: Option<Vec<usize>>,
    owners: Option<Vec<Vec<usize>>>,
}

struct PatternDonors<'a> {
    automaton: &'a crate::lr::Automaton,
    modes: &'a [u16],
    sets: &'a [TokenSet],
    observing: &'a [bool],
    word_conflicts: &'a [bool],
    grammar: &'a PreparedGrammar,
    facts: &'a TokenFacts,
    offers: &'a [&'a TokenSet],
    extras: &'a [usize],
    recovery: &'a [u16],
    rivals: &'a [Vec<usize>],
    shadows: &'a [Vec<u16>],
}

impl<'a> PatternDonors<'a> {
    fn split_spelling(&self, budget: &Budget) -> Result<Vec<(u16, u16)>, CompileError> {
        use crate::grammar::{Rule, SymKind};
        let mut pairs = Vec::new();
        for (i, shadows) in self.shadows.iter().enumerate() {
            budget.work("lexgen", 1 + shadows.len())?;
            if shadows.is_empty()
                || !shadows
                    .iter()
                    .all(|&s| self.grammar.tokens[usize::from(s)].from_string)
            {
                continue;
            }
            let p = u16::try_from(i).map_err(|_| super::error("token exceeds u16"))?;
            budget.work("lexgen", 1 + self.recovery.len())?;
            if self.recovery.contains(&p) {
                continue;
            }
            for &j in &self.rivals[i] {
                budget.work("lexgen", 1)?;
                let other = &self.grammar.tokens[j];
                let Rule::String(text) = &other.rule else {
                    continue;
                };
                let c = u16::try_from(j).map_err(|_| super::error("token exceeds u16"))?;
                budget.work(
                    "lexgen",
                    self.recovery.len()
                        + self.extras.len()
                        + self.grammar.externals.len()
                        + shadows.len().saturating_mul(1 + text.len()),
                )?;
                if !other.from_string
                    || other.immediate
                    || self.facts.keywords[j]
                    || other.precedence != self.grammar.tokens[i].precedence
                    || shadows.binary_search(&c).is_ok()
                    || !self.recovery.contains(&c)
                    || self.extras.contains(&j)
                    || self.grammar.externals.iter().any(|e| {
                        e.internal
                            .is_some_and(|s| s.kind == SymKind::Terminal && s.index == c)
                    })
                    || !shadows.iter().any(|&s| {
                        super::receiver::residual(text, &self.grammar.tokens[usize::from(s)].rule)
                            .is_some()
                    })
                {
                    continue;
                }
                budget.alloc("lexgen", 1, size_of::<(u16, u16)>())?;
                pairs.push((p, c));
            }
        }
        Ok(pairs)
    }

    fn groups(
        &self,
        eligible: Option<&[bool]>,
        budget: &Budget,
    ) -> Result<Vec<usize>, CompileError> {
        super::donors::pattern_groups(
            self.automaton,
            eligible.map(|allowed| (self.modes, allowed)),
            self.sets,
            self.observing,
            self.facts,
            self.word_conflicts,
            budget,
        )
    }

    fn split_partners(
        &self,
        pattern: u16,
        compound: u16,
        budget: &Budget,
    ) -> Result<SplitPartners<'a>, CompileError> {
        let shadows = &self.shadows[usize::from(pattern)];
        let mut partners = HashSet::new();
        let mut partner_work = 0_usize;
        let mut shifted = Vec::new();
        for (index, (valid, reserved, mask)) in self.sets.iter().enumerate() {
            budget.work(
                "lexgen",
                1 + (valid.len() + reserved.len() + mask.len()).saturating_mul(6 + shadows.len()),
            )?;
            if !self.observing[index]
                || valid.binary_search(&pattern).is_err()
                || valid.iter().chain(reserved).any(|id| shadows.contains(id))
            {
                continue;
            }
            if valid.contains(&compound) {
                budget.alloc("lexgen", 2, size_of::<PartnerKey<'_>>())?;
                budget.alloc("lexgen", valid.len(), size_of::<u16>())?;
                let key = valid
                    .iter()
                    .copied()
                    .filter(|&t| t != compound)
                    .collect::<Vec<_>>();
                if partners.len() == partners.capacity() {
                    budget.work("lexgen", partner_work)?;
                }
                partner_work = partner_work.saturating_add(key.len() + reserved.len() + mask.len());
                partners.insert((key, reserved.as_slice(), mask.as_slice()));
            } else if reserved.is_empty()
                && self
                    .facts
                    .word
                    .is_some_and(|word| !valid.iter().any(|&t| usize::from(t) == word))
                && valid.iter().any(|&t| self.facts.keywords[usize::from(t)])
                && !super::receiver::literal_keywords(valid, self.facts.word, self.word_conflicts)
            {
                budget.alloc("lexgen", 1, size_of::<usize>())?;
                shifted.push(index);
            }
        }
        Ok(SplitPartners {
            pattern,
            compound,
            exact: partners,
            shifted,
        })
    }

    fn split_loans(
        &self,
        choices: &mut [Option<PatternChoice>],
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let sets = self.sets;
        if self.automaton.lexical_blockers.is_empty() || self.offers.is_empty() {
            return Ok(());
        }
        let pairs = self.split_spelling(budget)?;
        if pairs.is_empty() {
            return Ok(());
        }
        let mut cache = SplitIndex::default();
        budget.alloc(
            "lexgen",
            sets.len(),
            size_of::<Option<SplitOffer>>() + size_of::<bool>(),
        )?;
        budget.work("lexgen", sets.len().saturating_mul(3))?;
        let mut offers = vec![None; sets.len()];
        let mut ambiguous = vec![false; sets.len()];
        for (pattern, compound) in pairs {
            let partners = self.split_partners(pattern, compound, budget)?;
            if partners.exact.is_empty() {
                continue;
            }
            let shadows = &self.shadows[usize::from(pattern)];
            for (index, (valid, reserved, mask)) in sets.iter().enumerate() {
                budget.work(
                    "lexgen",
                    1 + (valid.len() + reserved.len() + mask.len())
                        .saturating_mul(7 + shadows.len() + self.extras.len()),
                )?;
                let prior = match choices[index] {
                    None => None,
                    Some(PatternChoice::Borrow(id)) => Some(id),
                    _ => continue,
                };
                if !self.observing[index]
                    || ambiguous[index]
                    || reserved.contains(&pattern)
                    || valid
                        .iter()
                        .chain(reserved)
                        .any(|s| *s == compound || shadows.contains(s))
                {
                    continue;
                }
                let Some(proposal) =
                    self.split_proposal(index, prior, &partners, &mut cache, budget)?
                else {
                    continue;
                };
                ambiguous[index] = offers[index]
                    .replace(proposal)
                    .is_some_and(|prior| prior != proposal);
            }
        }
        for (index, offer) in offers.into_iter().enumerate() {
            if let Some((pattern, companion)) = offer
                && !ambiguous[index]
            {
                let prior = match choices[index] {
                    Some(PatternChoice::Borrow(id)) => Some(id),
                    _ => None,
                };
                choices[index] = Some(PatternChoice::Joined {
                    prior,
                    pattern,
                    companion,
                });
            }
        }
        Ok(())
    }

    fn split_proposal(
        &self,
        index: usize,
        prior: Option<u16>,
        partners: &SplitPartners<'_>,
        cache: &mut SplitIndex,
        budget: &Budget,
    ) -> Result<Option<SplitOffer>, CompileError> {
        let (pattern, compound) = (partners.pattern, partners.compound);
        let (valid, reserved, mask) = &self.sets[index];
        let native = valid.contains(&pattern);
        let mut allow_shift = !reserved.is_empty();
        for &id in valid.iter().chain(reserved).chain(prior.as_ref()) {
            if id == pattern {
                continue;
            }
            let i = usize::from(id);
            let rivals = &self.rivals[i];
            budget.work("lexgen", 1 + 2 * rivals.len())?;
            if rivals.contains(&usize::from(compound)) {
                return Ok(None);
            }
            if !native && rivals.contains(&usize::from(pattern)) {
                allow_shift = false;
                if self.facts.dfa.intersects(
                    self.facts.starts[i],
                    self.facts.starts[usize::from(pattern)],
                )? {
                    return Ok(None);
                }
            }
        }
        if native {
            budget.alloc("lexgen", valid.len(), size_of::<u16>())?;
            let key = (valid.clone(), reserved.as_slice(), mask.as_slice());
            return Ok(partners
                .exact
                .contains(&key)
                .then_some((pattern, Some(compound))));
        }
        let Some(word) = self.facts.word else {
            return Ok(None);
        };
        if !valid.iter().any(|&t| usize::from(t) == word) {
            return Ok(None);
        }
        let group = match &mut cache.groups {
            Some(group) => group,
            None => cache.groups.insert(self.groups(None, budget)?),
        };
        let shadows = &self.shadows[usize::from(pattern)];
        let owner = group[index];
        let (offered, held, ext) = &self.sets[owner];
        budget.work(
            "lexgen",
            1 + (valid.len() + offered.len() + held.len() + mask.len()).saturating_mul(
                5 + shadows.len() + offered.len().checked_ilog2().unwrap_or(0) as usize,
            ),
        )?;
        if offered.contains(&pattern)
            && ext == mask
            && reserved == held
            && !offered.iter().any(|s| shadows.contains(s))
            && valid.iter().all(|t| offered.binary_search(t).is_ok())
        {
            return Ok(Some((
                pattern,
                offered.contains(&compound).then_some(compound),
            )));
        }
        if !allow_shift || partners.shifted.is_empty() {
            return Ok(None);
        }
        let callers = match &mut cache.owners {
            Some(items) => items,
            None => cache.owners.insert(caller_index(
                self.automaton,
                self.modes,
                self.sets.len(),
                budget,
            )?),
        };
        let shared = self.shared_destination(index, &callers[index], &partners.shifted, budget)?;
        Ok(shared.then_some((pattern, None)))
    }

    fn shared_destination(
        &self,
        index: usize,
        states: &[usize],
        shifted: &[usize],
        budget: &Budget,
    ) -> Result<bool, CompileError> {
        let (valid, reserved, mask) = &self.sets[index];
        budget.alloc("lexgen", valid.len(), size_of::<u16>())?;
        budget.work("lexgen", valid.len().saturating_mul(1 + self.extras.len()))?;
        let syntax: Vec<_> = valid
            .iter()
            .copied()
            .filter(|&t| {
                let i = usize::from(t);
                !self.extras.contains(&i)
                    && !self.facts.keywords[i]
                    && !self.grammar.tokens[i].from_string
            })
            .collect();
        if syntax.len() < 2 {
            return Ok(false);
        }
        for &source in shifted {
            let (offered, _, ext) = &self.sets[source];
            budget.work(
                "lexgen",
                1 + mask.len() + offered.len().saturating_mul(1 + reserved.len()),
            )?;
            if ext != mask
                || offered
                    .iter()
                    .any(|t| self.facts.keywords[usize::from(*t)] && !reserved.contains(t))
            {
                continue;
            }
            for &state in states {
                let actions = &self.automaton.states[state].actions;
                let mut found = 0;
                for (symbol, cell) in actions {
                    budget.work("lexgen", 2 + cell.len() + syntax.len().ilog2() as usize)?;
                    if symbol.kind == crate::grammar::SymKind::Terminal
                        && syntax.binary_search(&symbol.index).is_ok()
                        && cell.iter().any(|a| {
                            matches!(
                                *a,
                                crate::lr::LrAction::Shift { state: to, extra: false }
                                    if usize::from(self.modes[to as usize]) == source
                            )
                        })
                    {
                        found += 1;
                    }
                }
                if found == syntax.len() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn subset_sources(&self, budget: &Budget) -> Result<Vec<(usize, u16, u16)>, CompileError> {
        let mut sources = Vec::new();
        for (index, (valid, _, _)) in self.sets.iter().enumerate() {
            budget.work(
                "lexgen",
                1 + valid.len().saturating_mul(1 + self.extras.len()),
            )?;
            if !self.observing[index] {
                continue;
            }
            let mut syntax = valid
                .iter()
                .copied()
                .filter(|&id| !self.extras.contains(&usize::from(id)));
            let (Some(narrow), None) = (syntax.next(), syntax.next()) else {
                continue;
            };
            let i = usize::from(narrow);
            let &[wide] = self.shadows[i].as_slice() else {
                continue;
            };
            let j = usize::from(wide);
            let (prefix, full) = (self.facts.starts[i], self.facts.starts[j]);
            if self.facts.word != Some(j)
                && !self.grammar.tokens[j].from_string
                && self.facts.dfa.subset_of(prefix, full)?
                && !self.facts.dfa.subset_of(full, prefix)?
            {
                budget.alloc("lexgen", 1, size_of::<(usize, u16, u16)>())?;
                sources.push((index, narrow, wide));
            }
        }
        Ok(sources)
    }

    fn resolve_subsets(
        &self,
        choices: &mut [Option<PatternChoice>],
        budget: &Budget,
    ) -> Result<(), CompileError> {
        let sets = self.sets;
        let Some(word) = self.facts.word else {
            return Ok(());
        };
        let Some(blockers) = self.automaton.lexical_blockers.get(word) else {
            return Ok(());
        };
        if self.offers.is_empty() {
            return Ok(());
        }
        let sources = self.subset_sources(budget)?;
        if sources.is_empty() {
            return Ok(());
        }
        budget.alloc(
            "lexgen",
            self.grammar.tokens.len() + sets.len(),
            size_of::<bool>(),
        )?;
        let mut rival = vec![false; self.grammar.tokens.len()];
        for &id in &self.rivals[word] {
            budget.work("lexgen", 1 + self.extras.len())?;
            let spec = &self.grammar.tokens[id];
            let start = self.facts.starts[id];
            rival[id] = blockers
                .get(id / 64)
                .is_some_and(|bits| bits & (1 << (id % 64)) != 0)
                && !self.facts.keywords[id]
                && spec.visibility.visible()
                && !spec.immediate
                && start != DEAD
                && self.facts.dfa.accepts[start as usize].is_none()
                && !self.extras.contains(&id);
        }
        budget.work("lexgen", self.grammar.externals.len() + rival.len())?;
        for ext in &self.grammar.externals {
            if let Some(sym) = ext.internal
                && sym.kind == crate::grammar::SymKind::Terminal
            {
                rival[usize::from(sym.index)] = false;
            }
        }
        let mut eligible = Vec::with_capacity(sets.len());
        for ((valid, _, _), &observes) in sets.iter().zip(self.observing) {
            budget.work("lexgen", 1 + 3 * valid.len())?;
            eligible.push(
                observes
                    && valid.iter().any(|&id| rival[usize::from(id)])
                    && valid.iter().any(|&id| self.facts.keywords[usize::from(id)])
                    && !super::receiver::literal_keywords(valid, Some(word), self.word_conflicts),
            );
        }
        if !eligible.contains(&true) {
            return Ok(());
        }
        let groups = self.groups(Some(&eligible), budget)?;
        budget.alloc("lexgen", sets.len(), size_of::<bool>())?;
        let mut ambiguous = vec![false; sets.len()];
        budget.work("lexgen", sets.len())?;
        for (source, narrow, wide) in sources {
            let owner = groups[source];
            let Some((valid, reserved, _)) = sets.get(owner) else {
                continue;
            };
            budget.work("lexgen", 1 + 2 * (valid.len() + reserved.len()))?;
            if ambiguous[owner]
                || [wide, narrow]
                    .iter()
                    .any(|t| valid.contains(t) || reserved.contains(t))
            {
                continue;
            }
            match choices[owner] {
                None => choices[owner] = Some(PatternChoice::Prefer(narrow)),
                Some(PatternChoice::Prefer(other)) if other != narrow => {
                    choices[owner] = None;
                    ambiguous[owner] = true;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn word_offers(&self, budget: &Budget) -> Result<Vec<(u16, &'a TokenSet)>, CompileError> {
        let Some(word) = self.facts.word else {
            return Ok(Vec::new());
        };
        let word_id = u16::try_from(word).map_err(|_| super::error("token exceeds u16"))?;
        budget.alloc("lexgen", self.shadows.len(), size_of::<bool>())?;
        let mut eligible = vec![false; self.shadows.len()];
        for (i, shadowed) in self.shadows.iter().enumerate() {
            budget.work("lexgen", 1)?;
            if shadowed.as_slice() != [word_id] {
                continue;
            }
            let id = u16::try_from(i).map_err(|_| super::error("token exceeds u16"))?;
            budget.work(
                "lexgen",
                1 + self.recovery.len().checked_ilog2().unwrap_or(0) as usize,
            )?;
            let (candidate, native) = (self.facts.starts[i], self.facts.starts[word]);
            eligible[i] = self.recovery.binary_search(&id).is_err()
                && !self.facts.dfa.subset_of(candidate, native)?
                && !self.facts.dfa.subset_of(native, candidate)?;
        }
        let mut offers = Vec::new();
        for &set in self.offers {
            budget.work("lexgen", 1 + set.0.len())?;
            if set.0.binary_search(&word_id).is_ok() {
                continue;
            }
            for &token in &set.0 {
                if eligible[usize::from(token)] {
                    budget.alloc("lexgen", 1, size_of::<(u16, &TokenSet)>())?;
                    offers.push((token, set));
                }
            }
        }
        Ok(offers)
    }

    fn foreign_word(
        &self,
        receiver: &TokenSet,
        mode: u16,
        offers: &[(u16, &TokenSet)],
        shifted: &HashSet<(u16, u16)>,
        budget: &Budget,
    ) -> Result<Option<PatternChoice>, CompileError> {
        let (valid, reserved, externals) = receiver;
        budget.work(
            "lexgen",
            (valid.len() + reserved.len()).saturating_mul(1 + self.extras.len()),
        )?;
        if valid.iter().chain(reserved).any(|&id| {
            let i = usize::from(id);
            self.facts.word == Some(i) || self.facts.keywords[i]
        }) {
            return Ok(None);
        }
        let mut local_patterns = false;
        let mut local_literal = false;
        for &id in valid {
            let i = usize::from(id);
            if !self.extras.contains(&i) {
                local_literal |= self.grammar.tokens[i].from_string;
                local_patterns |= !self.grammar.tokens[i].from_string;
            }
        }
        let mut choice = None;
        let mut literals = Vec::new();
        for &(token, set) in offers {
            let (offered, held, mask) = set;
            budget.work("lexgen", 1 + externals.len() + reserved.len())?;
            if mask != externals || held != reserved {
                continue;
            }
            budget.work(
                "lexgen",
                valid
                    .len()
                    .saturating_mul(1 + offered.len().ilog2() as usize),
            )?;
            let shared = local_patterns && valid.iter().all(|t| offered.binary_search(t).is_ok());
            let successor = local_literal && !local_patterns && shifted.contains(&(token, mode));
            if (shared || successor)
                && self.can_lend(token, offered, receiver, None, true, budget)?
            {
                if choice.is_some_and(|prior| prior != token) {
                    return Ok(None);
                }
                choice = Some(token);
                if shared {
                    budget.work("lexgen", offered.len())?;
                    for &id in offered {
                        let j = usize::from(id);
                        if self.facts.keywords[j] && self.grammar.tokens[j].from_string {
                            budget.alloc("lexgen", 1, size_of::<u16>())?;
                            budget.work("lexgen", literals.len())?;
                            if !literals.contains(&id) {
                                literals.push(id);
                            }
                        }
                    }
                }
            }
        }
        Ok(choice.map(|token| PatternChoice::Word(token, literals)))
    }

    fn closest(&self, receiver: &TokenSet, budget: &Budget) -> Result<Option<u16>, CompileError> {
        let (valid, reserved, externals) = receiver;
        let searches = 2 + self.recovery.len().checked_ilog2().unwrap_or(0) as usize;
        budget.work(
            "lexgen",
            valid.len().saturating_mul(searches + self.extras.len()),
        )?;
        let contextual = valid.iter().any(|&id| {
            !self.extras.contains(&usize::from(id))
                && (self.recovery.binary_search(&id).is_err()
                    || !self.shadows[usize::from(id)].is_empty())
        });
        if !contextual {
            budget.work("lexgen", valid.len() + self.extras.len())?;
            if !self.facts.word.is_some_and(|word| {
                valid.iter().any(|&id| usize::from(id) == word) && !self.extras.contains(&word)
            }) {
                return Ok(None);
            }
        }
        budget.work("lexgen", valid.len() + reserved.len())?;
        let implicit_word = self.facts.word.filter(|_| {
            reserved
                .iter()
                .chain(valid)
                .any(|&id| self.facts.keywords[usize::from(id)])
        });
        let mut best_width = usize::MAX;
        let mut choice = None;
        for (offered, held, mask) in self.offers {
            budget.work("lexgen", 1 + externals.len() + reserved.len())?;
            if offered.len() <= valid.len()
                || offered.len() > best_width
                || mask != externals
                || held != reserved
            {
                continue;
            }
            let log = offered.len().ilog2() as usize + 1;
            budget.work("lexgen", (valid.len() + offered.len()).saturating_mul(log))?;
            if !valid.iter().all(|t| offered.binary_search(t).is_ok()) {
                continue;
            }
            for &token in offered {
                if !self.can_lend(token, offered, receiver, implicit_word, contextual, budget)? {
                    continue;
                }
                if offered.len() < best_width {
                    best_width = offered.len();
                    choice = Some(token);
                } else if choice != Some(token) {
                    choice = None;
                }
            }
        }
        Ok(choice)
    }

    fn can_lend(
        &self,
        token: u16,
        offered: &[u16],
        (valid, reserved, _): &TokenSet,
        implicit_word: Option<usize>,
        contextual: bool,
        budget: &Budget,
    ) -> Result<bool, CompileError> {
        let j = usize::from(token);
        let shadows = &self.shadows[j];
        let log = offered.len().ilog2() as usize + 2;
        let reserved_log = reserved.len().checked_ilog2().unwrap_or(0) as usize + 2;
        budget.work(
            "lexgen",
            (1 + shadows.len()).saturating_mul(log + reserved_log + 1),
        )?;
        if shadows.is_empty()
            || valid.binary_search(&token).is_ok()
            || reserved.binary_search(&token).is_ok()
            || shadows.iter().any(|t| {
                offered.binary_search(t).is_ok()
                    || reserved.binary_search(t).is_ok()
                    || !contextual && !self.grammar.tokens[usize::from(*t)].from_string
            })
        {
            return Ok(false);
        }
        for local in valid
            .iter()
            .chain(reserved)
            .map(|&id| usize::from(id))
            .chain(implicit_word)
        {
            budget.work(
                "lexgen",
                1 + self.rivals[local].len().checked_ilog2().unwrap_or(0) as usize,
            )?;
            let start = self.facts.starts[local];
            if start == DEAD
                || self.facts.dfa.accepts[start as usize].is_some()
                || self.rivals[local].binary_search(&j).is_ok()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn error_shadows(
    ctx: SeparatorCloseContext<'_>,
    facts: &TokenFacts,
    follow: &Follow,
    recovery: &[u16],
    separator_start: u32,
    budget: &Budget,
) -> Result<Vec<Vec<u16>>, CompileError> {
    let grammar = ctx.grammar;
    let rivals = &ctx.automaton.lexical_reuse_rivals;
    let count = grammar.tokens.len();
    budget.alloc("lexgen", count, size_of::<Vec<u16>>())?;
    let mut shadows = vec![Vec::new(); count];
    let separators = if separator_start == DEAD {
        [0; 4]
    } else {
        budget.work("lexgen", 256)?;
        facts.dfa.first_bytes(separator_start)
    };
    for (i, token) in grammar.tokens.iter().enumerate() {
        budget.work("lexgen", 1)?;
        let start = facts.starts[i];
        if token.from_string
            || token.immediate
            || facts.keywords[i]
            || Some(i) == facts.word
            || start == DEAD
            || facts.dfa.accepts[start as usize].is_some()
        {
            continue;
        }
        budget.work(
            "lexgen",
            256 + follow.extras.len() + grammar.externals.len(),
        )?;
        if follow.extras.contains(&i)
            || grammar.externals.iter().any(|ext| {
                ext.internal.is_some_and(|sym| {
                    sym.kind == crate::grammar::SymKind::Terminal && usize::from(sym.index) == i
                })
            })
            || facts
                .dfa
                .first_bytes(start)
                .into_iter()
                .zip(separators)
                .any(|(a, b)| a & b != 0)
        {
            continue;
        }
        for &j in &rivals[i] {
            budget.work(
                "lexgen",
                2 + recovery.len().checked_ilog2().unwrap_or(0) as usize,
            )?;
            let other = &grammar.tokens[j];
            let id = u16::try_from(j).map_err(|_| super::error("token exceeds u16"))?;
            if other.precedence == token.precedence
                && !other.immediate
                && (other.from_string || j < i)
                && !facts.keywords[j]
                && recovery.binary_search(&id).is_ok()
                && facts.dfa.intersects(start, facts.starts[j])?
            {
                budget.alloc("lexgen", 1, size_of::<u16>())?;
                shadows[i].push(id);
            }
        }
    }
    Ok(shadows)
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used, clippy::assert_is_empty, clippy::panic)]
mod tests {
    use crate::compile::{
        compile_grammar_json, compile_grammar_json_with_limits, CompileErrorKind, CompileLimits,
    };
    use crate::control::{Invocation, RefusalKind};
    use crate::language::Language;
    use crate::lexer::{
        next_token, next_token_unified_direct, next_token_unified_recovery_detailed,
        next_token_with_control,
    };
    use crate::table::Action;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const GRAMMAR: &str = r#"{
        "name":"g",
        "extras":[{"type":"PATTERN","value":"[ ]+"}],
        "rules":{
            "root_rule":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"p_a"},{"type":"STRING","value":"!"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"p_b"},{"type":"CHOICE","members":[
                    {"type":"SYMBOL","name":"n"},{"type":"SYMBOL","name":"m"}]}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"p_c"},{"type":"SYMBOL","name":"m"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"p_d"},{"type":"STRING","value":"?"},
                    {"type":"STRING","value":">"}]}
            ]},
            "n":{"type":"PATTERN","value":"[!%]+"},
            "m":{"type":"PATTERN","value":"[?>]+"}
        }
    }"#;

    #[test]
    fn receiver_keeps_the_donor_pattern_over_a_global_literal() {
        assert_receiver(GRAMMAR, "!", false);
        let excluded = GRAMMAR.replace(
            r#"{"type":"STRING","value":"p_a"},{"type":"STRING","value":"!"}"#,
            r#"{"type":"STRING","value":"p_a"},{"type":"STRING","value":"!"},{"type":"STRING","value":"!"}"#,
        );
        assert_receiver(&excluded, "!", false);
    }

    #[test]
    fn receiver_keeps_the_donor_pattern_over_an_earlier_global_pattern() {
        let rival = GRAMMAR
            .replace(
                r#"{"type":"STRING","value":"!"}"#,
                r#"{"type":"SYMBOL","name":"o"}"#,
            )
            .replace(
                r#""n":{"type":"PATTERN""#,
                r#""o":{"type":"PATTERN","value":"!+"},"n":{"type":"PATTERN""#,
            );
        assert_receiver(&rival, "o", true);
    }

    #[test]
    fn a_native_word_anchors_a_pattern_loan_over_a_foreign_literal() {
        const WORD_GRAMMAR: &str = r#"{
            "name":"g",
            "word":"m",
            "extras":[{"type":"PATTERN","value":"[ ]+"}],
            "rules":{
                "s":{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[{"type":"STRING","value":"Q_a"},{"type":"STRING","value":"!"}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"Q_b"},{"type":"CHOICE","members":[
                        {"type":"SYMBOL","name":"n"},{"type":"SYMBOL","name":"m"}]}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"Q_c"},{"type":"SYMBOL","name":"m"}]}
                ]},
                "n":{"type":"PATTERN","value":"[!%]+"},
                "m":{"type":"PATTERN","value":"[a-z]+"}
            }
        }"#;
        let no_word = WORD_GRAMMAR.replace(r#""word":"m","#, "");
        for (grammar, anchors) in [(WORD_GRAMMAR, true), (no_word.as_str(), false)] {
            let compiled = compile_grammar_json(grammar, None).expect("compile fixture");
            let loaded = Language::from_bytes(&compiled.to_bytes()).expect("reload fixture");
            for lang in [&compiled, &loaded] {
                let mode_after = |prefix: &str| {
                    let sym = lang.id_for_kind(prefix, false).expect("prefix");
                    let [Action::Shift { state, .. }] = lang.table.actions(lang.table.start, sym)
                    else {
                        panic!("expected shift for {prefix}");
                    };
                    lang.table.modes(*state).expect("mode").0
                };
                let pattern = lang.id_for_kind("n", true).expect("pattern");
                let word = lang.id_for_kind("m", true).expect("word");
                let literal = lang.id_for_kind("!", false).expect("literal");
                let mode = mode_after("Q_c");
                let direct = next_token(&lang.lexer, mode, b" !", 0);
                assert_eq!(
                    direct.is_some_and(|t| (t.symbol, t.start, t.end) == (pattern, 1, 2)),
                    anchors
                );
                assert_eq!(
                    next_token_unified_direct(&lang.lexer, mode, b" !", 0, None, None)
                        .map(|(token, _)| token),
                    direct,
                );
                assert_eq!(
                    next_token(&lang.lexer, mode, b"abc", 0).map(|t| t.symbol),
                    Some(word),
                );
                assert_eq!(
                    next_token(&lang.lexer, mode_after("Q_a"), b"!", 0).map(|t| t.symbol),
                    Some(literal),
                );
                let fuel = Invocation::new(0);
                assert!(
                    next_token_with_control(&lang.lexer, mode, b" !", 0, Some(&fuel)).is_none()
                );
                assert_eq!(
                    fuel.failure().expect("fuel refusal").kind,
                    RefusalKind::Fuel
                );
            }
        }

        let mut limits = CompileLimits::default();
        limits.max_stage_work[5] = 0;
        let Err(error) = compile_grammar_json_with_limits(WORD_GRAMMAR, None, limits) else {
            panic!("expected compiler refusal");
        };
        assert_eq!(
            (error.stage, error.kind),
            ("lexgen", CompileErrorKind::Resource)
        );
    }

    #[test]
    fn a_foreign_word_uses_a_witnessed_pattern_mode() -> TestResult {
        const INPUT: &str = r#"{
            "name":"g","word":"w",
            "extras":[{"type":"PATTERN","value":" +"}],
            "rules":{
                "s":{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"CHOICE","members":[
                        {"type":"SEQ","members":[{"type":"SYMBOL","name":"p"},{"type":"STRING","value":":"}]},
                        {"type":"SYMBOL","name":"u"}]}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"?"},{"type":"SYMBOL","name":"u"}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"SYMBOL","name":"w"},
                        {"type":"STRING","value":"-"}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"~"},{"type":"STRING","value":"%"}]}
                ]},
                "w":{"type":"PATTERN","value":"[a-z]+[0-9]*"},
                "u":{"type":"PATTERN","value":"[A-Z]+"},
                "p":{"type":"PATTERN","value":"[a-z][a-z-]*"}
            }
        }"#;
        let built = compile_grammar_json(INPUT, None)?;
        let loaded = Language::from_bytes(&built.to_bytes())?;
        for lang in [&built, &loaded] {
            let word = lang.id_for_kind("w", true).ok_or("word")?;
            let pattern = lang.id_for_kind("p", true).ok_or("pattern")?;
            let shift = |state, sym| {
                let [Action::Shift { state, .. }] = lang.table.actions(state, sym) else {
                    return None;
                };
                Some(*state)
            };
            let after = |prefix| shift(lang.table.start, lang.id_for_kind(prefix, false)?);
            let successor = after("!")
                .and_then(|state| shift(state, pattern))
                .ok_or("successor")?;
            let superset = after("?").ok_or("subset receiver")?;
            let native = after("@").ok_or("native receiver")?;
            let unrelated = after("~").ok_or("unrelated receiver")?;
            assert!(lang.table.actions(successor, pattern).is_empty());
            assert!(lang.table.actions(superset, pattern).is_empty());
            assert_eq!(
                next_token(&lang.lexer, lang.lexer.error_mode, b" q", 0).map(|token| token.symbol),
                Some(word),
            );
            for (state, expected) in [
                (successor, pattern),
                (superset, pattern),
                (native, word),
                (unrelated, word),
            ] {
                let (mode, _) = lang.table.modes(state).ok_or("mode")?;
                let token = next_token(&lang.lexer, mode, b" q", 0).ok_or("word observation")?;
                assert_eq!((token.symbol, token.start, token.end), (expected, 1, 2));
                assert_eq!(
                    next_token_unified_direct(&lang.lexer, mode, b" q", 0, None, None)
                        .map(|(token, _)| token),
                    Some(token),
                );
                let fuel = Invocation::new(0);
                assert!(
                    next_token_with_control(&lang.lexer, mode, b" q", 0, Some(&fuel)).is_none()
                );
                assert_eq!(
                    fuel.failure().ok_or("fuel refusal")?.kind,
                    RefusalKind::Fuel
                );
            }
        }
        let mut limits = CompileLimits::default();
        limits.max_stage_work[5] = 0;
        let refusal = compile_grammar_json_with_limits(INPUT, None, limits)
            .err()
            .ok_or("compile refusal")?;
        assert_eq!(
            (refusal.stage, refusal.kind),
            ("lexgen", CompileErrorKind::Resource)
        );
        Ok(())
    }

    fn assert_receiver(grammar: &str, rival: &str, named: bool) {
        let compiled = compile_grammar_json(grammar, None).expect("compile fixture");
        let loaded = Language::from_bytes(&compiled.to_bytes()).expect("reload fixture");
        for lang in [&compiled, &loaded] {
            let nt = lang.id_for_kind("n", true).expect("pattern");
            let mt = lang.id_for_kind("m", true).expect("shared pattern");
            let lt = lang.id_for_kind(rival, named).expect("global rival");
            let after = |prefix| {
                let id = lang.id_for_kind(prefix, false).expect("prefix");
                let [Action::Shift {
                    state,
                    extra: false,
                }] = lang.table.actions(lang.table.start, id)
                else {
                    panic!("expected shift for {prefix}");
                };
                *state
            };
            let constrained = after("p_c");
            let (mode, _) = lang.table.modes(constrained).expect("receiver mode");
            assert!(lang.table.actions(constrained, nt).is_empty());
            for (input, expected) in [(b" !".as_slice(), nt), (b" ?".as_slice(), mt)] {
                let direct = next_token(&lang.lexer, mode, input, 0).expect("direct token");
                assert_eq!((direct.symbol, direct.start, direct.end), (expected, 1, 2));
                assert_eq!(
                    next_token_unified_direct(&lang.lexer, mode, input, 0, None, None)
                        .map(|(token, _)| token),
                    Some(direct),
                );
            }
            let (own, _) = lang.table.modes(after("p_a")).expect("literal mode");
            assert_eq!(
                next_token(&lang.lexer, own, b"!", 0).map(|t| t.symbol),
                Some(lt)
            );
            let (fallback, _) = next_token_unified_recovery_detailed(
                &lang.lexer,
                mode,
                b" !",
                0,
                |sym| !lang.table.actions(constrained, sym).is_empty(),
                false,
                None,
                &mut crate::lexer::ReachMemo::default(),
            )
            .expect("global recovery token");
            assert_eq!(fallback.token.symbol, lt);
            assert!(!fallback.from_direct);

            let fuel = Invocation::new(0);
            assert!(next_token_with_control(&lang.lexer, mode, b" !", 0, Some(&fuel)).is_none());
            assert_eq!(
                fuel.failure().expect("fuel refusal").kind,
                RefusalKind::Fuel
            );
        }
    }
}
