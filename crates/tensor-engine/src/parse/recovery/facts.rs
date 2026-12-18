//! Recovery-specific index, repair bounds, and frontier helpers.

pub(super) use crate::parse::facts::*;

use crate::control::{Refusal, Work};
use crate::derived::Derived;
use crate::language::{END, Language, ProductionInfo, SymbolId, SymbolRole};
use crate::parse::actions::same_node;
use crate::table::{Action, StateId};

use std::sync::OnceLock;

/// Fixed charge for entering an error island or inserting a missing terminal.
pub(super) const RECOVERY_COST: u32 = 500;
/// Maximum potential-reduction pasts held by an `ErrorMode` frontier (O(1) arena IDs).
pub(super) const MAX_PASTS: usize = 16;
/// Maximum ancestor non-extra stack depth inspected by `ReturnToCaller`.
pub(super) const SUMMARY_DEPTH: usize = 16;
/// Highest version-table index a lookahead-free potential-reduction expansion may reach
/// (`MAX_VERSIONS + OVERFLOW = 6 + 4 = 10`, matching `recover_search::VERSION_INDEX_CAP`).
pub(super) const VERSION_INDEX_CAP: usize =
    crate::parse::deferred::version_law::MAX_VERSIONS + 4;
/// Progress-weighted dominance threshold (`18 * TREE = 1800`, measured on Discovery `ocaml_interface`).
pub(super) const MAX_COST_DIFFERENCE: u32 = 18 * TREE;
/// Maximum owner stacks admitted into one multi-owner rejected session.
pub(super) const MAX_OWNERS: usize = 16;
/// Per-machine cache capacity for deferred action resolutions.
pub(super) const DEFERRED_CACHE_CAP: usize = 1024;
/// Bounded step limit for trial return/EOF probes.
pub(super) const TRIAL_STEP_CAP: usize = 128;
/// Maximum reduction/extra micro-steps per frontier in one lockstep round (`recover_versions::ADVANCE`).
pub(super) const MAX_STEP_LOOP: usize = 1024;
/// Maximum search depth for abort-time recovery reductions and prefix normalization.
pub(super) const MAX_ABORT_DEPTH: usize = 32;

const LITERAL: u8 = 1;
const CLOSER: u8 = 2;
const QUOTE: u8 = 4;
const SEPARATOR: u8 = 8;
const TERMINATOR: u8 = 16;
const VISIBLE: u8 = 32;
const ALIASED: u8 = 64;
const EXTERNAL: u8 = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SlotRole {
    flags: u8,
    public: SymbolId,
    closer: Option<SymbolId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RowSummary {
    pub(super) has_shift: bool,
    pub(super) has_extra: bool,
    pub(super) single_reduction: Option<Action>,
}

impl RowSummary {
    pub(super) fn can_shift(self) -> bool {
        self.has_shift || self.has_extra
    }
}

#[derive(Debug)]
pub(super) struct EndState {
    pub(super) state: StateId,
    single_lhs: Option<SymbolId>,
}

impl EndState {
    pub(super) fn reduces_to(
        &self,
        language: &Language,
        reduction: Action,
        work: Work<'_>,
        position: usize,
    ) -> Result<bool, Refusal> {
        work.require(position, 1)?;
        let Action::Reduce {
            production,
            child_count,
        } = reduction
        else {
            return Ok(false);
        };
        if let Some(lhs) = self.single_lhs
            && language.productions[production as usize].lhs != lhs
        {
            work.require(position, 1)?;
            return Ok(false);
        }
        let cell = language.table.actions(self.state, END);
        work.require(position, cell.len())?;
        Ok(cell.iter().any(|&action| {
            (child_count != 1 || matches!(action, Action::Reduce { child_count: 1, .. }))
                && same_node(language, action, reduction)
        }))
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Row {
    reductions: Box<[Action]>,
    missing: Box<[SymbolId]>,
    summary: RowSummary,
    end_only: bool,
    hidden_unit: Option<Action>,
}

#[derive(Debug, PartialEq, Eq)]
struct BitSet {
    words: Box<[u64]>,
}

impl BitSet {
    fn with_bits(bits: usize) -> Self {
        Self {
            words: vec![0; bits.div_ceil(64)].into_boxed_slice(),
        }
    }

    fn insert(&mut self, symbol: SymbolId) {
        let idx = usize::from(symbol);
        if let Some(word) = self.words.get_mut(idx >> 6) {
            *word |= 1_u64 << (idx & 63);
        }
    }

    fn contains(&self, symbol: SymbolId) -> bool {
        let idx = usize::from(symbol);
        self.words
            .get(idx >> 6)
            .is_some_and(|&word| (word >> (idx & 63)) & 1 != 0)
    }
}

/// The reference error row's extra action for a token: a terminal extra
/// shifts in place and a nonterminal extra's first token enters its frame,
/// whatever ordinary action the stacked state has for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorExtra {
    Token,
    Entry(StateId),
}

#[derive(Debug)]
pub(crate) struct RecoveryIndex {
    rows: Box<[OnceLock<Row>]>,
    error_extras: Derived<Box<[OnceLock<Option<ErrorExtra>>]>>,
    slots: Box<[SlotRole]>,
    word_can_end: OnceLock<bool>,
    by_lhs: Derived<Box<[Box<[u32]>]>>,
    end_states: Derived<Box<[EndState]>>,
    lhs_can_end: OnceLock<BitSet>,
    origin_links: OnceLock<Box<[StateId]>>,
}

impl PartialEq for RecoveryIndex {
    fn eq(&self, other: &Self) -> bool {
        self.slots == other.slots && self.rows.len() == other.rows.len()
    }
}

impl Eq for RecoveryIndex {}

impl RecoveryIndex {
    pub(crate) fn derive(
        language: &Language,
        work: Work<'_>,
        position: usize,
    ) -> Result<Self, Refusal> {
        work.require_checkpoint(position)?;
        let count = language.table.state_count();
        work.require(position, count.div_ceil(64))?;
        let slots = Self::derive_slots(language, work, position)?;
        let mut rows = Vec::with_capacity(count);
        rows.resize_with(count, OnceLock::new);
        work.require_checkpoint(position)?;
        Ok(Self {
            rows: rows.into_boxed_slice(),
            error_extras: Derived::default(),
            slots,
            word_can_end: OnceLock::new(),
            by_lhs: Derived::default(),
            end_states: Derived::default(),
            lhs_can_end: OnceLock::new(),
            origin_links: OnceLock::new(),
        })
    }

    pub(crate) fn peer_rows(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        position: usize,
    ) -> Result<impl Iterator<Item = StateId> + '_, Refusal> {
        work.require(position, 1)?;
        let links = if let Some(links) = self.origin_links.get() {
            links
        } else {
            let states = &language.public_states;
            work.require(position, states.len().div_ceil(64))?;
            let mut first = vec![None; states.len()];
            let mut links = Vec::with_capacity(states.origins.len());
            for (i, origin) in work.rows(&states.origins, position).enumerate() {
                let Ok(id) = StateId::try_from(i) else { break };
                links.push(id);
                if let Some(group) = first.get_mut(usize::from(origin.id())) {
                    links.swap(i, *group.get_or_insert(i));
                }
            }
            work.require_checkpoint(position)?;
            self.origin_links.get_or_init(|| links.into_boxed_slice())
        };
        let next = move |&id: &StateId| links.get(id as usize).copied();
        Ok(std::iter::successors(next(&state), next).take_while(move |&id| id != state))
    }

    pub(crate) fn productions_of<'a>(
        &'a self,
        language: &'a Language,
        lhs: SymbolId,
        work: Work<'_>,
        pos: u32,
    ) -> Result<impl Iterator<Item = &'a ProductionInfo> + use<'a>, Refusal> {
        let by_lhs = self.by_lhs.get_or_try_init(|| {
            work.require(pos as usize, language.symbols.len().div_ceil(64))?;
            let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); language.symbols.len()];
            for (idx, prod) in language.productions.iter().enumerate() {
                work.require(pos as usize, 1)?;
                if let Some(bucket) = buckets.get_mut(usize::from(prod.lhs))
                    && let Ok(id) = u32::try_from(idx)
                {
                    bucket.push(id);
                }
            }
            let groups = buckets.into_iter().map(Vec::into_boxed_slice).collect();
            work.require_checkpoint(pos as usize)?;
            Ok::<_, Refusal>(groups)
        })?;
        let ids = by_lhs
            .get(usize::from(lhs))
            .map_or(&[][..], |ids| &ids[..]);
        // Even a warm bucket can be scanned to exhaustion by an EOF predicate.
        work.require(pos as usize, ids.len())?;
        Ok(ids.iter()
            .filter_map(|&id| language.productions.get(id as usize)))
    }

    /// The reference error row's extra action for `symbol`, derived per
    /// symbol on first use. LR lowering gives every state without an ordinary
    /// action on an extra's token that extra's action (`lr::conflicts`
    /// `add_terminal_extras`, `add_nonterminal_extras`), so the first state
    /// with an extra action names it and the first empty cell proves none.
    pub(crate) fn error_extra(
        &self,
        language: &Language,
        symbol: SymbolId,
        work: Work<'_>,
        pos: u32,
    ) -> Result<Option<ErrorExtra>, Refusal> {
        let slots = self.error_extras.get_or_try_init(|| {
            work.require(pos as usize, language.symbols.len().div_ceil(64))?;
            let mut slots = Vec::with_capacity(language.symbols.len());
            slots.resize_with(language.symbols.len(), OnceLock::new);
            Ok::<_, Refusal>(slots.into_boxed_slice())
        })?;
        let Some(slot) = slots.get(usize::from(symbol)) else {
            return Ok(None);
        };
        if let Some(&extra) = slot.get() {
            return Ok(extra);
        }
        let table = &language.table;
        let mut extra = None;
        for state_idx in 0..table.state_count() {
            let Ok(state) = StateId::try_from(state_idx) else {
                break;
            };
            let actions = table.actions(state, symbol);
            work.require(pos as usize, actions.len() + 1)?;
            match actions {
                [] => break,
                [
                    Action::Shift {
                        extra: true,
                        state: target,
                    },
                ] => {
                    extra = Some(if *target == state {
                        ErrorExtra::Token
                    } else {
                        ErrorExtra::Entry(*target)
                    });
                    break;
                }
                _ => {}
            }
        }
        work.require_checkpoint(pos as usize)?;
        Ok(*slot.get_or_init(|| extra))
    }

    pub(super) fn end_states(
        &self,
        language: &Language,
        work: Work<'_>,
        pos: u32,
    ) -> Result<&[EndState], Refusal> {
        self.end_states
            .get_or_try_init(|| {
                let table = &language.table;
                let mut out = Vec::new();
                for state_idx in 0..table.state_count() {
                    work.require(pos as usize, 1)?;
                    let Ok(state) = StateId::try_from(state_idx) else {
                        break;
                    };
                    let single_lhs = match table.actions(state, END) {
                        [] => continue,
                        [Action::Reduce { production, .. }] => language
                            .productions
                            .get(*production as usize)
                            .map(|r| r.lhs),
                        _ => None,
                    };
                    out.push(EndState { state, single_lhs });
                }
                work.require_checkpoint(pos as usize)?;
                Ok(out.into_boxed_slice())
            })
            .map(Box::as_ref)
    }

    pub(crate) fn lhs_can_end(
        &self,
        language: &Language,
        lhs: SymbolId,
        work: Work<'_>,
        position: usize,
    ) -> Result<bool, Refusal> {
        if let Some(bits) = self.lhs_can_end.get() {
            return Ok(bits.contains(lhs));
        }
        let table = &language.table;
        work.require(position, 1)?;
        if table
            .goto(table.start, lhs)
            .is_some_and(|target| Self::state_reaches_end(language, target))
        {
            return Ok(true);
        }
        let mut bits = BitSet::with_bits(language.symbol_count());
        for state_idx in 0..table.state_count() {
            let Ok(state) = StateId::try_from(state_idx) else {
                break;
            };
            work.require(position, 1)?;
            for (symbol, target) in table.goto_cells(state) {
                if !bits.contains(symbol) && Self::state_reaches_end(language, target) {
                    bits.insert(symbol);
                }
            }
        }
        let bits = self.lhs_can_end.get_or_init(|| bits);
        Ok(bits.contains(lhs))
    }

    fn row(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        position: usize,
    ) -> Result<Option<&Row>, Refusal> {
        let Some(cell) = self.rows.get(state as usize) else {
            return Ok(None);
        };
        if let Some(row) = cell.get() {
            return Ok(Some(row));
        }
        let built = self.build_row(language, state, work, position)?;
        Ok(Some(cell.get_or_init(|| built)))
    }

    fn build_row(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        position: usize,
    ) -> Result<Row, Refusal> {
        work.require(position, 1)?;
        let mut reductions = Vec::new();
        let mut missing = Vec::new();
        let mut summary = RowSummary::default();
        let mut pure = true;
        let mut end_only = true;
        let mut hidden_unit_ok = true;
        let mut hidden_unit_found: Option<Action> = None;
        for (symbol, actions) in language.table.action_cells(state) {
            work.require(position, actions.len() + 1)?;
            let mut has_missing_shift = false;
            for &action in actions {
                match action {
                    Action::Shift {
                        extra: true,
                        state: target,
                    } => summary.has_extra |= target != state,
                    Action::Reduce {
                        child_count: 1.., ..
                    } => summary.single_reduction = Some(action),
                    _ => pure = false,
                }
                end_only &= if symbol == END {
                    matches!(actions, [Action::Reduce { .. }])
                } else {
                    matches!(action, Action::Shift { extra: true, state: target } if target == state)
                };
                track_hidden_unit(
                    language,
                    action,
                    &mut hidden_unit_ok,
                    &mut hidden_unit_found,
                );
                if let Action::Deferred { decision } = action {
                    Self::record_deferred_row_actions(
                        language,
                        state,
                        symbol,
                        decision,
                        work,
                        position,
                        &mut reductions,
                        &mut summary.has_shift,
                        &mut has_missing_shift,
                    )?;
                    continue;
                }
                record_row_action(
                    language,
                    state,
                    symbol,
                    action,
                    &mut reductions,
                    &mut summary.has_shift,
                    &mut has_missing_shift,
                );
            }
            if has_missing_shift {
                missing.push(symbol);
            }
        }
        if !pure || reductions.len() != 1 {
            summary.single_reduction = None;
        }
        work.require(position, sort_cost(missing.len()))?;
        missing.sort_unstable();
        missing.dedup();
        let hidden_unit =
            self.resolve_hidden_unit(language, hidden_unit_ok, hidden_unit_found);
        work.require_checkpoint(position)?;
        Ok(Row {
            reductions: reductions.into_boxed_slice(),
            missing: missing.into_boxed_slice(),
            summary,
            end_only,
            hidden_unit,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn record_deferred_row_actions(
        language: &Language,
        state: StateId,
        symbol: SymbolId,
        decision: u32,
        work: Work<'_>,
        position: usize,
        reductions: &mut Vec<Action>,
        has_shift: &mut bool,
        has_missing_shift: &mut bool,
    ) -> Result<(), Refusal> {
        let Some(actions) = deferred_plan_actions(language, decision, position, work)? else {
            return Ok(());
        };
        for &alt in actions {
            record_row_action(
                language,
                state,
                symbol,
                alt,
                reductions,
                has_shift,
                has_missing_shift,
            );
        }
        Ok(())
    }

    fn resolve_hidden_unit(
        &self,
        language: &Language,
        hidden_unit_ok: bool,
        hidden_unit_found: Option<Action>,
    ) -> Option<Action> {
        if !hidden_unit_ok {
            return None;
        }
        hidden_unit_found.filter(|&a| {
            let Action::Reduce { production, .. } = a else {
                return false;
            };
            let Some(info) = language.productions.get(production as usize) else {
                return false;
            };
            let lhs = info.lhs;
            !language.grammar_is_visible(lhs)
                && language.symbol(lhs).is_some_and(|s| !s.supertype)
                && info.plain_step(0)
                && !self.is_aliased_step(lhs)
        })
    }

    fn derive_slots(
        language: &Language,
        work: Work<'_>,
        position: usize,
    ) -> Result<Box<[SlotRole]>, Refusal> {
        let count = language.symbol_count();
        let mut roles = init_slot_roles(language, work, position)?;
        let unit_terminals = collect_unit_terminals(language, &roles, work, position)?;
        let opener_flag =
            collect_opener_flags(count, language.recovery_facts(), |s| roles[s].public);
        let units =
            scan_production_slot_flags(language, &mut roles, &unit_terminals, work, position)?;
        let grouping = compute_grouping_flags(count, &opener_flag, &units);
        let by_public = collect_by_public(count, |s| roles[s].public);
        let is_lit: Vec<bool> = roles.iter().map(|r| r.flags & LITERAL != 0).collect();

        // Pass 1: Direct terminal delimiter pairs (`recover_shape.rs:466-518`).
        claim_direct_delimiter_pairs(
            language,
            &grouping,
            &units,
            &by_public,
            &is_lit,
            |s| language.is_named(s),
            || work.require(position, 1),
            |s, last| {
                if let Some(slot) = roles.get_mut(usize::from(s))
                    && slot.closer.is_none()
                {
                    slot.closer = Some(last);
                }
            },
        )?;

        // Pass 2: Single-byte punctuation brackets wrapped in 1-child nonterminals on BOTH sides
        // (e.g. `object_start -> "{"` / `object_end -> "}"`), requiring unique-closer agreement.
        let punct = collect_punct_terminals(language, work, position)?;
        let wrapped_closer = collect_wrapped_closers(
            language,
            &punct,
            &unit_terminals,
            &roles,
            work,
            position,
        )?;
        apply_wrapped_closers(wrapped_closer, &mut roles, work, position)?;
        mark_closer_flags(&mut roles, work, position)?;
        Ok(roles.into_boxed_slice())
    }

    pub(crate) fn missing_candidates(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        position: usize,
    ) -> Result<&[SymbolId], Refusal> {
        Ok(self
            .row(language, state, work, position)?
            .map_or(&[], |row| &row.missing))
    }

    pub(crate) fn potential_reductions(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        rejected: Option<crate::lexer::Token>,
    ) -> Result<&[Action], Refusal> {
        let pos = rejected.map_or(0, |token| token.start as usize);
        Ok(self
            .row(language, state, work, pos)?
            .filter(|row| !row.end_only || rejected.is_none_or(|token| token.start == token.end))
            .map_or(&[], |row| &row.reductions))
    }

    pub(crate) fn hidden_unit_action(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        position: usize,
    ) -> Result<Option<Action>, Refusal> {
        Ok(self
            .row(language, state, work, position)?
            .and_then(|row| row.hidden_unit))
    }

    pub(crate) fn is_closer_quote_or_terminator(&self, symbol: SymbolId) -> bool {
        self.slots
            .get(usize::from(symbol))
            .is_some_and(|role| role.flags & (CLOSER | QUOTE | TERMINATOR) != 0)
    }

    pub(crate) fn is_closer_symbol(&self, symbol: SymbolId) -> bool {
        self.slots
            .get(usize::from(symbol))
            .is_some_and(|role| role.flags & CLOSER != 0)
    }

    pub(crate) fn is_quote_terminal(&self, symbol: SymbolId) -> bool {
        self.slots
            .get(usize::from(symbol))
            .is_some_and(|role| role.flags & QUOTE != 0)
    }

    pub(crate) fn is_paired_opener(&self, symbol: SymbolId) -> bool {
        self.slots
            .get(usize::from(symbol))
            .is_some_and(|role| role.closer.is_some())
    }

    pub(crate) fn paired_closer(&self, symbol: SymbolId) -> Option<SymbolId> {
        self.slots
            .get(usize::from(symbol))
            .and_then(|role| role.closer)
    }

    pub(crate) fn state_reaches_end(language: &Language, state: StateId) -> bool {
        !language.table.actions(state, END).is_empty()
    }

    pub(super) fn summary(
        &self,
        language: &Language,
        state: StateId,
        work: Work<'_>,
        position: usize,
    ) -> Result<RowSummary, Refusal> {
        Ok(self
            .row(language, state, work, position)?
            .map_or_else(RowSummary::default, |row| row.summary))
    }

    fn is_aliased_step(&self, symbol: SymbolId) -> bool {
        self.slots
            .get(usize::from(symbol))
            .is_some_and(|role| role.flags & ALIASED != 0)
    }

    pub(crate) fn word_can_end(
        &self,
        language: &Language,
        work: Work<'_>,
        position: usize,
    ) -> Result<bool, Refusal> {
        if let Some(&cached) = self.word_can_end.get() {
            return Ok(cached);
        }
        let Some(word) = language.lexer.word else {
            return Ok(*self.word_can_end.get_or_init(|| false));
        };
        let count = language.table.state_count();
        let mut found = false;
        for state in (0..count).zip(0..=StateId::MAX).map(|(_, s)| s) {
            work.require(position, 1)?;
            if language.table.actions(state, word).iter().any(|a| {
                matches!(a, Action::Shift { state: target, extra: false }
                    if !language.table.actions(*target, END).is_empty())
            }) {
                found = true;
                break;
            }
        }
        Ok(*self.word_can_end.get_or_init(|| found))
    }
}

fn sort_cost(length: usize) -> usize {
    length.saturating_mul(length.checked_ilog2().map_or(0, |n| n as usize + 1))
}

fn track_hidden_unit(
    language: &Language,
    action: Action,
    hidden_unit_ok: &mut bool,
    hidden_unit_found: &mut Option<Action>,
) {
    if !*hidden_unit_ok {
        return;
    }
    match action {
        Action::Shift { extra: true, .. } => {}
        Action::Reduce { child_count: 1, .. }
            if hidden_unit_found.is_none_or(|prev| same_node(language, prev, action)) =>
        {
            *hidden_unit_found = Some(action);
        }
        _ => *hidden_unit_ok = false,
    }
}

fn record_row_action(
    language: &Language,
    state: StateId,
    symbol: SymbolId,
    action: Action,
    reductions: &mut Vec<Action>,
    has_shift: &mut bool,
    has_missing_shift: &mut bool,
) {
    match action {
        Action::Reduce { .. } => push_unique_reduction(language, reductions, action),
        Action::Shift {
            state: target,
            extra: false,
        } if symbol != END => {
            *has_shift = true;
            if target != state {
                *has_missing_shift = true;
            }
        }
        _ => {}
    }
}

fn init_slot_roles(
    language: &Language,
    work: Work<'_>,
    position: usize,
) -> Result<Vec<SlotRole>, Refusal> {
    let mut roles = Vec::with_capacity(language.symbol_count());
    for (symbol, info) in (0..=SymbolId::MAX).zip(&language.symbols) {
        work.require(position, 1)?;
        let public = language.public_symbol(symbol);
        let flags = (u8::from(info.visible) * VISIBLE)
            | (u8::from(info.role == SymbolRole::External) * EXTERNAL);
        roles.push(SlotRole {
            flags,
            public,
            closer: None,
        });
    }
    let lexer = &language.lexer;
    for state in 0..lexer.state_count() {
        work.require(position, 1)?;
        if let Some(accept) = u32::try_from(state)
            .ok()
            .and_then(|state| lexer.accept(state))
            && accept.from_string
        {
            roles[usize::from(accept.symbol)].flags |= LITERAL;
        }
    }
    let facts = language.recovery_facts();
    for (sym, role) in roles.iter_mut().enumerate() {
        let sym_id = SymbolId::try_from(sym).unwrap_or(SymbolId::MAX);
        if facts.is_quote(sym_id) {
            role.flags |= QUOTE;
        }
    }
    Ok(roles)
}

fn collect_unit_terminals(
    language: &Language,
    roles: &[SlotRole],
    work: Work<'_>,
    position: usize,
) -> Result<Vec<Vec<SymbolId>>, Refusal> {
    // Collect single-symbol literal/external nonterminal wrappers (e.g., `block_start -> "{"`,
    // `block_end -> "}"`) indexed by LHS for O(1) lookup.
    let mut unit_terminals: Vec<Vec<SymbolId>> = vec![Vec::new(); language.symbol_count()];
    for rule in &language.productions {
        work.require(position, 1)?;
        if let [only] = *rule.rhs
            && roles[usize::from(only)].flags & (LITERAL | EXTERNAL) != 0
            && language.symbol(rule.lhs).is_some_and(|info| {
                matches!(info.role, SymbolRole::NonTerminal | SymbolRole::Auxiliary)
            })
        {
            let list = &mut unit_terminals[usize::from(rule.lhs)];
            if !list.contains(&only) {
                list.push(only);
            }
        }
    }
    Ok(unit_terminals)
}

type UnitEdges = Vec<Vec<(SymbolId, Option<SymbolId>)>>;

fn scan_production_slot_flags(
    language: &Language,
    roles: &mut [SlotRole],
    unit_terminals: &[Vec<SymbolId>],
    work: Work<'_>,
    position: usize,
) -> Result<UnitEdges, Refusal> {
    let mut units: Vec<Vec<(SymbolId, Option<SymbolId>)>> = vec![Vec::new(); roles.len()];
    for rule in &language.productions {
        work.require(position, 1)?;
        if rule.rhs.len() == 1 {
            units[usize::from(rule.lhs)].push((
                rule.rhs[0],
                rule.children.first().and_then(|c| c.alias),
            ));
        }
        for (index, (&symbol, child)) in rule.rhs.iter().zip(rule.children.iter()).enumerate() {
            work.require(position, 1)?;
            let slot = &mut roles[usize::from(symbol)];
            if child.alias.is_some() {
                slot.flags |= ALIASED;
            }
            if index > 0 && slot.flags & (LITERAL | EXTERNAL) != 0 {
                slot.flags |= if index + 1 == rule.rhs.len() {
                    TERMINATOR
                } else {
                    SEPARATOR
                };
            } else if index > 0 && index + 1 == rule.rhs.len() {
                for &term in &unit_terminals[usize::from(symbol)] {
                    roles[usize::from(term)].flags |= TERMINATOR;
                }
            }
        }
    }
    Ok(units)
}

fn collect_punct_terminals(
    language: &Language,
    work: Work<'_>,
    position: usize,
) -> Result<BitSet, Refusal> {
    let lexer = &language.lexer;
    let mut punct = BitSet::with_bits(language.symbol_count());
    let Some(mode) = lexer.modes.get(usize::from(lexer.error_mode)) else {
        return Ok(punct);
    };
    for byte in 1..=127u8 {
        if byte.is_ascii_alphanumeric() || byte.is_ascii_whitespace() || byte == b'_' {
            continue;
        }
        work.require(position, 1)?;
        let class = usize::from(lexer.byte_classes[usize::from(byte)]);
        for start in [mode.start, mode.after_separator] {
            if start == crate::lexer::DEAD {
                continue;
            }
            let (next, skipped) = lexer.transition(start, class);
            if !skipped
                && next != crate::lexer::DEAD
                && let Some(accept) = lexer.accept(next)
                && accept.from_string
                && is_terminal(language, accept.symbol)
                && !language.is_named(accept.symbol)
            {
                punct.insert(accept.symbol);
            }
        }
    }
    Ok(punct)
}

fn collect_wrapped_closers(
    language: &Language,
    punct: &BitSet,
    unit_terminals: &[Vec<SymbolId>],
    roles: &[SlotRole],
    work: Work<'_>,
    position: usize,
) -> Result<Vec<Option<SymbolId>>, Refusal> {
    let facts = language.recovery_facts();
    let unwrap_unit = |sym: SymbolId| -> Option<SymbolId> {
        match unit_terminals.get(usize::from(sym))?.as_slice() {
            &[only] => Some(only),
            _ => None,
        }
    };
    let mut wrapped_closer: Vec<Option<SymbolId>> = vec![None; roles.len()];
    for rule in &language.productions {
        work.require(position, 1)?;
        if rule.rhs.len() < 3 {
            continue;
        }
        let open_raw = rule.rhs[0];
        let Some(&close_raw) = rule.rhs.last() else {
            continue;
        };
        if is_terminal(language, open_raw) || is_terminal(language, close_raw) {
            continue;
        }
        let (Some(open), Some(close)) = (unwrap_unit(open_raw), unwrap_unit(close_raw)) else {
            continue;
        };
        if !punct.contains(open)
            || !punct.contains(close)
            || roles[usize::from(open)].flags & QUOTE != 0
            || roles[usize::from(open)].public == roles[usize::from(close)].public
            || language.is_named(open)
            || language.is_named(close)
            || facts
                .inferred_closer(open)
                .is_some_and(|c| language.public_symbol(c) != roles[usize::from(close)].public)
        {
            continue;
        }
        for (o, c) in [(open_raw, close_raw), (open, close)] {
            let slot = &mut wrapped_closer[usize::from(o)];
            *slot = Some(match *slot {
                None => c,
                Some(prev) if prev == c => c,
                Some(_) => SymbolId::MAX,
            });
        }
    }
    Ok(wrapped_closer)
}

fn apply_wrapped_closers(
    wrapped_closer: Vec<Option<SymbolId>>,
    roles: &mut [SlotRole],
    work: Work<'_>,
    position: usize,
) -> Result<(), Refusal> {
    for (o, mate) in wrapped_closer.into_iter().enumerate() {
        work.require(position, 1)?;
        if let Some(close) = mate
            && close != SymbolId::MAX
            && roles[o].closer.is_none()
        {
            roles[o].closer = Some(close);
            let pub_o = roles[o].public;
            if let Some(slot) = roles.get_mut(usize::from(pub_o))
                && slot.closer.is_none()
            {
                slot.closer = Some(close);
            }
        }
    }
    Ok(())
}

fn mark_closer_flags(
    roles: &mut [SlotRole],
    work: Work<'_>,
    position: usize,
) -> Result<(), Refusal> {
    let valid_closers: Vec<SymbolId> = roles.iter().filter_map(|r| r.closer).collect();
    for close in valid_closers {
        work.require(position, 1)?;
        roles[usize::from(close)].flags |= CLOSER;
        let pub_close = roles[usize::from(close)].public;
        roles[usize::from(pub_close)].flags |= CLOSER;
    }
    Ok(())
}

/// True when two or more owner stacks shifted the exact same non-extra, error-free suffix
/// from different caller states (`recover_versions_owner::shared_shift_suffix`).
pub(super) fn shared_shift_suffix_states(
    language: &Language,
    states: &[(Vec<State>, i64)],
    charge: &mut impl FnMut(usize) -> bool,
) -> bool {
    let mut paths: Vec<_> = states
        .iter()
        .map(|(path, _)| path.iter().rev().copied().peekable())
        .collect();
    shared_shift_suffix(
        &mut paths,
        0,
        |state, symbol| !language.table.actions(state, symbol).is_empty(),
        charge,
    )
}

/// Resolve a `Deferred` plan's actions while charging recovery work and checkpointing on miss.
pub(super) fn deferred_plan_actions<'a>(
    language: &'a Language,
    decision: u32,
    position: usize,
    work: Work<'_>,
) -> Result<Option<&'a [Action]>, Refusal> {
    let pos_u32 = u32::try_from(position).unwrap_or(u32::MAX);
    let Some(plan) =
        crate::parse::deferred::plan(&language.deferred.plans, decision, work.control(), pos_u32)
    else {
        work.require_checkpoint(position)?;
        return Ok(None);
    };
    work.require(position, plan.actions.len())?;
    Ok(Some(&plan.actions))
}

/// True when a hidden non-layout or zero-width layout separator fence sits outside ERROR.
pub(super) fn is_separator_fence(
    language: &Language,
    symbol: SymbolId,
    start: u32,
    end: u32,
    roots: u32,
    is_separator: impl FnOnce(u32, u32) -> bool,
) -> bool {
    roots == 0
        && !language.is_visible(symbol)
        && if start == end {
            language.scanner.is_layout(symbol) && !language.scanner.layout_frame_boundary(symbol)
        } else {
            !language.scanner.is_layout(symbol) && end > start && is_separator(start, end)
        }
}

// ============================================================================
// Shared repair cost algebra
//
// `cost/{ascii_10,ascii_11,utf8_10,utf8_11,newline}` pins the difference between
// one discarded visible tree and one insertion: `extent_bytes` + 30*LF <= 10
// favours deletion, including the tie. Larger forests, the precise line
// multiplier and multi-repair interactions remain an inferred model.
// ============================================================================

/// One `MISSING` leaf, on top of its recovery charge.
pub(in crate::parse::recovery) const MISSING: u32 = 110;
/// One discarded public tree.
pub(in crate::parse::recovery) const TREE: u32 = 100;
/// One discarded line (also moonbit `half_assignment`: 3 lines in the 802
/// version of the reference log).
pub(in crate::parse::recovery) const LINE: u32 = 30;

/// Price a byte-and-LF extent under the caller's recovery permission.
pub(in crate::parse::recovery) fn span_price(
    source: &[u8],
    from: u32,
    to: u32,
    at: u32,
    work: Work<'_>,
) -> Option<u32> {
    let extent = to.checked_sub(from)?;
    Some(extent.saturating_add(LINE.saturating_mul(count_lines(source, from, to, at, work)?)))
}

/// Check permission before reading each chunk. A denied scan returns no count.
pub(in crate::parse::recovery) fn count_lines(
    source: &[u8],
    from: u32,
    to: u32,
    at: u32,
    work: Work<'_>,
) -> Option<u32> {
    match source.get(from as usize..to as usize) {
        None => Some(0),
        Some(bytes) if work.free() => Some(count_lf(bytes)),
        Some(bytes) => bytes.chunks(256).try_fold(0, |count, chunk| {
            work.ticks(at as usize, chunk.len())?;
            Some(count + count_lf(chunk))
        }),
    }
}

/// Count LF eight bytes per step: after XOR with a word of LFs, a byte
/// is zero exactly when `!((x & 0x7f) + 0x7f | x) & 0x80` sets its high bit.
fn count_lf(bytes: &[u8]) -> u32 {
    const LOW: u64 = 0x7f7f_7f7f_7f7f_7f7f;
    let (chunks, remainder) = bytes.as_chunks::<8>();
    let mut count = 0usize;
    for &word in chunks {
        let x = u64::from_ne_bytes(word) ^ 0x0a0a_0a0a_0a0a_0a0a;
        count += (!(((x & LOW) + LOW) | x | LOW)).count_ones() as usize;
    }
    count += remainder
        .iter()
        .map(|&byte| usize::from(byte == b'\n'))
        .sum::<usize>();
    u32::try_from(count).unwrap_or(u32::MAX)
}
