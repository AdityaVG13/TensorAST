//! Journal step extraction, EOF return/owner primitives, and the unified
//! 64-step pre-shift reduction & `InsertMissing` loop on `Machine`.
//! Imports only `arena`, `obs`, and `core` (zero dependency on `return_ops`).

use super::arena::{StackId, StackValue};
use super::core::{Head, Machine, Operator, RecoveryOutcome, Step};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, Language, SymbolId, SymbolRole};
use crate::parse::input::Input;
use crate::parse::recovery::facts::{deferred_plan_actions, state_has_any_extra};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

pub(in crate::parse::recovery) fn extract_steps(
    machine: &Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<Vec<Step>, Refusal> {
    let mut steps = Vec::new();
    let mut next = head.journal;
    let at = head.cursor.pos as usize;
    while let Some(id) = next {
        work.require(at, 1)?;
        let node = machine.arena.journal(id);
        steps.push(node.step);
        next = node.parent;
    }
    steps.reverse();
    Ok(steps)
}

#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct ReturnTarget {
    pub depth: usize,
    pub past_idx: usize,
    pub caller: StackId,
    pub state: StateId,
    pub end_pos: u32,
    pub is_empty_root: bool,
}

pub(in crate::parse::recovery) struct EofOwners {
    pub accepts: StateId,
    pub heads: Vec<(usize, StackValue)>,
}

/// Filter to stack-applicable reductions at EOF, preserving the ordered default unless a
/// transparent unit strictly wins by dynamic precedence over the same caller and RHS
/// (matching `recover_versions_boundary::preferred_eof_unit`).
pub(in crate::parse::recovery) fn preferred_eof_unit(
    machine: &Machine<'_>,
    stack: StackId,
    reductions: &[Action],
    work: Work<'_>,
    pos: u32,
) -> Result<Option<Action>, Refusal> {
    Ok(preferred_eof_unit_info(machine, stack, reductions, work, pos)?.map(|(a, _)| a))
}

pub(in crate::parse::recovery) fn preferred_eof_unit_info(
    machine: &Machine<'_>,
    stack: StackId,
    reductions: &[Action],
    work: Work<'_>,
    pos: u32,
) -> Result<Option<(Action, bool)>, Refusal> {
    if reductions.is_empty() {
        return Ok(None);
    }
    let language = machine.language();
    let mut applicable = Vec::new();
    for &action in reductions {
        work.require(pos as usize, 1)?;
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            continue;
        };
        if child_count == 0 {
            continue;
        }
        let Some(rule) = language.productions.get(production as usize) else {
            continue;
        };
        if rule.children.len() != usize::from(child_count) {
            continue;
        }
        if let Some(caller_state) = reduction_caller_state(machine, stack, child_count, pos)?
            && language.table.goto(caller_state, rule.lhs).is_some()
        {
            applicable.push((action, caller_state, rule));
        }
    }
    let Some(&(first_action, caller, first_rule)) = applicable.first() else {
        return Ok(None);
    };
    let unique = applicable.len() == 1;
    if unique || !crate::parse::actions::transparent_unit(language, first_action) {
        return Ok(Some((first_action, unique)));
    }
    let mut best = (first_action, first_rule.dynamic_precedence);
    for &(action, peer_caller, peer) in &applicable[1..] {
        work.require(pos as usize, 1)?;
        if peer_caller == caller
            && crate::parse::actions::transparent_unit(language, action)
            && peer.rhs == first_rule.rhs
            && peer.dynamic_precedence > best.1
        {
            best = (action, peer.dynamic_precedence);
        }
    }
    Ok(Some((best.0, false)))
}

fn reduction_caller_state(
    machine: &Machine<'_>,
    stack: StackId,
    child_count: u16,
    pos: u32,
) -> Result<Option<StateId>, Refusal> {
    let Some(cur) = machine.skip_trailing_extras(stack, None, pos, |_| {})? else {
        return Ok(None);
    };
    let Some(caller) = machine.walk_handle_children(cur, None, child_count, pos, |_, _| {})?
    else {
        return Ok(None);
    };
    Ok(Some(machine.arena.stack(caller).value.state))
}

fn reduce_lr_states(language: &Language, stack: &mut Vec<(StateId, bool)>, action: Action) -> bool {
    let Action::Reduce {
        production,
        child_count,
    } = action
    else {
        return false;
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return false;
    };
    if rule.children.len() != usize::from(child_count) {
        return false;
    }
    let mut extras = 0usize;
    while stack.len() > 1 && stack.last().is_some_and(|&(_, ex)| ex) {
        stack.pop();
        extras += 1;
    }
    let mut left = usize::from(child_count);
    while left > 0 && stack.len() > 1 {
        if let Some((_, ex)) = stack.pop()
            && !ex
        {
            left -= 1;
        }
    }
    if left != 0 {
        return false;
    }
    let Some(&(caller, _)) = stack.last() else {
        return false;
    };
    let Some(target) = language.table.goto(caller, rule.lhs) else {
        return false;
    };
    stack.push((target, false));
    for _ in 0..extras {
        stack.push((target, true));
    }
    true
}

fn deferred_has_non_self_shift(
    language: &Language,
    decision: u32,
    st: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let Some(actions) = deferred_plan_actions(language, decision, pos as usize, work)? else {
        return Ok(false);
    };
    Ok(actions
        .iter()
        .any(|&a| matches!(a, Action::Shift { state: t, extra: false } if t != st)))
}

fn table_viable_after_shift(
    language: &Language,
    stack: &mut Vec<(StateId, bool)>,
    target: StateId,
    actual: SymbolId,
    is_word: bool,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    stack.push((target, false));
    if is_word && language.table.actions(target, actual).is_empty() {
        return Ok(false);
    }
    let mut reduced = false;
    for _ in 0..24 {
        work.require(pos as usize, 1)?;
        let Some(&(top_st, _)) = stack.last() else {
            return Ok(false);
        };
        match crate::parse::actions::action(language, top_st, actual) {
            Some(Action::Deferred { .. }) => return Ok(true),
            Some(Action::Shift { extra: false, .. } | Action::Accept) => return Ok(reduced),
            Some(act @ Action::Reduce { .. }) => {
                if !reduce_lr_states(language, stack, act) {
                    return Ok(false);
                }
                reduced = true;
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

impl<'a> Machine<'a> {
    fn collect_lr_state_stack(
        &self,
        head_stack: StackId,
        pos: u32,
        work: Work<'_>,
    ) -> Result<Vec<(StateId, bool)>, Refusal> {
        let mut stack: Vec<(StateId, bool)> = Vec::new();
        let mut cur = Some(head_stack);
        while let Some(id) = cur {
            work.require(pos as usize, 1)?;
            let n = self.arena.stack(id);
            stack.push((n.value.state, n.value.flags & FLAG_EXTRA != 0));
            cur = n.parent;
        }
        stack.reverse();
        Ok(stack)
    }

    /// Pure LR-table pre-filter (`recover_insertion::table_viable`) so we never run expensive
    /// `decide_from_states` probes on dead-end symbols during insertion.
    fn table_viable_for_insert(
        &self,
        past: Head,
        symbol: SymbolId,
        at_end: bool,
        work: Work<'_>,
    ) -> Result<bool, Refusal> {
        let language = self.language();
        let Some(look) = past.look else {
            return Ok(false);
        };
        let actual = look.token.symbol;
        let pos = past.cursor.pos;
        let is_word = self.is_word_symbol(symbol);
        let is_ext = language
            .symbol(symbol)
            .is_some_and(|s| s.role == SymbolRole::External);
        let top_st = self.arena.stack(past.stack).value.state;
        // O(1) fast-path before walking `past.stack` (rejects ~98% of mid-stream symbols without allocation).
        match crate::parse::actions::action(language, top_st, symbol) {
            Some(Action::Shift {
                state: target,
                extra: false,
            }) if target != top_st => {
                if at_end || is_ext {
                    return Ok(true);
                }
                match crate::parse::actions::action(language, target, actual) {
                    Some(Action::Deferred { .. }) => return Ok(true),
                    Some(Action::Reduce { .. }) => {}
                    _ => return Ok(false),
                }
            }
            Some(Action::Deferred { .. } | Action::Reduce { .. }) => {}
            None | Some(Action::Shift { .. } | Action::Accept) => return Ok(false),
        }
        let mut stack = self.collect_lr_state_stack(past.stack, pos, work)?;
        for _ in 0..64 {
            work.require(pos as usize, 1)?;
            let Some(&(st, _)) = stack.last() else {
                return Ok(false);
            };
            match crate::parse::actions::action(language, st, symbol) {
                Some(Action::Deferred { decision }) => {
                    if at_end {
                        return Ok(true);
                    }
                    return deferred_has_non_self_shift(language, decision, st, pos, work);
                }
                Some(act @ Action::Reduce { .. }) => {
                    if !at_end || !reduce_lr_states(language, &mut stack, act) {
                        return Ok(false);
                    }
                }
                Some(Action::Shift {
                    state: target,
                    extra: false,
                }) if target != st => {
                    if at_end || is_ext {
                        return Ok(true);
                    }
                    return table_viable_after_shift(
                        language,
                        &mut stack,
                        target,
                        actual,
                        is_word,
                        pos,
                        work,
                    );
                }
                _ => return Ok(false),
            }
        }
        Ok(false)
    }

    /// Shared bounded 64-step pre-shift reduction and `Operator::InsertMissing(symbol)` loop.
    /// When `at_end` is true, `on_reduce` validates and advances each `Action::Reduce`;
    /// otherwise any non-shift action aborts and returns `Ok(None)`.
    fn try_insert_missing_with<F>(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        work: Work<'_>,
        past: Head,
        symbol: SymbolId,
        at_end: bool,
        mut on_reduce: F,
    ) -> Result<Option<(Head, Head)>, Refusal>
    where
        F: FnMut(&mut Self, Head, StateId, Action, SymbolId) -> Result<Option<Head>, Refusal>,
    {
        if !self.table_viable_for_insert(past, symbol, at_end, work)? {
            return Ok(None);
        }
        let mut cur = past;
        for _ in 0..64 {
            let pos = cur.cursor.pos;
            work.require(pos as usize, 1)?;
            let st = self.arena.stack(cur.stack).value.state;
            match self.resolve_insertion_action(input, cur, symbol)? {
                Some(Action::Shift {
                    state: target,
                    extra: false,
                }) if target != st => {
                    if let RecoveryOutcome::Continue(inserted) =
                        self.apply(input, cur, Operator::InsertMissing(symbol))?
                    {
                        return Ok(Some((cur, inserted)));
                    }
                    return Ok(None);
                }
                Some(action @ Action::Reduce { production, .. }) if at_end => {
                    let language = self.language();
                    let Some(info) = language.productions.get(production as usize) else {
                        return Ok(None);
                    };
                    work.require(pos as usize, info.children.len())?;
                    if language.is_named(symbol)
                        && info.children.iter().any(|child| child.alias.is_some())
                        && !has_only_reduction(language, st, pos, work)?
                    {
                        return Ok(None);
                    }
                    let info_lhs = info.lhs;
                    let Some(next) = on_reduce(self, cur, st, action, info_lhs)? else {
                        return Ok(None);
                    };
                    cur = next;
                }
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Bounded EOF `InsertMissing` probe over potential reductions (used by `frontier::enclosure`).
    pub(in crate::parse::recovery) fn try_insert_head_at_end(
        &mut self,
        input: &mut Input<'_, '_, '_>,
        work: Work<'_>,
        past: Head,
        symbol: SymbolId,
    ) -> Result<Option<Head>, Refusal> {
        Ok(self
            .try_insert_missing_with(input, work, past, symbol, true, |m, cur, _, action, _| {
                m.apply_potential_reduce(cur, action)
            })?
            .map(|(_, inserted)| inserted))
    }
}

/// Prefix classifications accumulated across deterministic pre-shift reductions before
/// inserting a `MISSING` token.
#[derive(Clone, Copy)]
pub(in crate::parse::recovery) struct PreShiftPrefix {
    pub eager: bool,
    pub word: bool,
    pub operand: bool,
}

/// Execute any deterministic pre-shift `Action::Reduce` chain on `symbol` before inserting
/// `Operator::InsertMissing(symbol)` (matching `recover_insertion::missing_site` lines 893-956).
pub(in crate::parse::recovery) struct PreShiftInsert {
    pub pre_shift: Head,
    pub inserted: Head,
    pub pre_reduces: Vec<Action>,
    pub pre_reduce_states: Vec<(StateId, PublicState)>,
    pub observed_reductions: usize,
    pub prefix: PreShiftPrefix,
    pub hidden_boundary: Option<Head>,
}

fn has_only_reduction(
    language: &Language,
    state: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let found = crate::parse::actions::only_reduction(
        language,
        state,
        pos,
        work.control(),
        Phase::Recover,
        |a, b| crate::parse::actions::same_node(language, a, b),
    )
    .is_some();
    work.require_checkpoint(pos as usize)?;
    Ok(found)
}

struct PreShiftState {
    symbol: SymbolId,
    actual_sym: SymbolId,
    hidden_term: bool,
    pre_reduces: Vec<Action>,
    pre_reduce_states: Vec<(StateId, PublicState)>,
    observed_reductions: usize,
    prefix: PreShiftPrefix,
    hidden_boundary: Option<Head>,
}

impl PreShiftState {
    fn step_reduce(
        &mut self,
        machine: &mut Machine<'_>,
        cur: Head,
        st: StateId,
        action: Action,
        info_lhs: SymbolId,
        work: Work<'_>,
    ) -> Result<Option<Head>, Refusal> {
        let Action::Reduce { child_count, .. } = action else {
            return Ok(None);
        };
        let pos = cur.cursor.pos;
        let language = machine.language();
        if self.prefix.eager {
            self.prefix.eager = crate::parse::actions::eager_reduction(
                language,
                st,
                pos,
                work.control(),
                Phase::Recover,
            )
            .is_some();
            work.require_checkpoint(pos as usize)?;
        }
        if language.lexer.word == Some(self.symbol) && self.prefix.word {
            self.prefix.word = has_only_reduction(language, st, pos, work)?;
        }
        if self.prefix.operand && child_count == 1 {
            let reds = machine.potential_reductions(st)?;
            work.require(pos as usize, reds.len())?;
            self.prefix.operand = !reds.iter().any(|&other| {
                matches!(other, Action::Reduce { child_count: 1, .. })
                    && !crate::parse::actions::same_node(language, action, other)
            });
        }
        let visible_multi = self.hidden_term && child_count > 1 && language.is_visible(info_lhs);
        if self.observed_reductions == self.pre_reduces.len()
            && is_observed_lookahead_reduction(machine, st, self.actual_sym, action, pos)?
        {
            self.observed_reductions += 1;
        }
        let pre_public = machine.arena.stack(cur.stack).value.public;
        let Some(next) = machine.apply_potential_reduce(cur, action)? else {
            return Ok(None);
        };
        if visible_multi {
            self.hidden_boundary = Some(next);
        }
        self.pre_reduces.push(action);
        self.pre_reduce_states.push((st, pre_public));
        Ok(Some(next))
    }
}

#[derive(Clone, Copy)]
struct KeptHead {
    state: StateId,
    height: usize,
    symbol: SymbolId,
    parent: Option<(StateId, SymbolId)>,
}

impl KeptHead {
    fn from_stack(machine: &Machine<'_>, stack: StackId) -> Self {
        let node = machine.arena.stack(stack);
        let parent = node.parent.map(|p| {
            let v = machine.arena.stack(p).value;
            (v.state, v.symbol)
        });
        Self {
            state: node.value.state,
            height: node.height,
            symbol: node.value.symbol,
            parent,
        }
    }

    fn merges_with(self, next: Self) -> bool {
        if next.state != self.state {
            return false;
        }
        let contracted_return = next.height >= 2
            && next.height < self.height
            && next.symbol == self.symbol
            && self.parent.is_some_and(|p| next.parent == Some(p));
        !contracted_return
    }
}

pub(in crate::parse::recovery) fn try_insert_with_pre_shift(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    past: Head,
    symbol: SymbolId,
    at_end: bool,
) -> Result<Option<PreShiftInsert>, Refusal> {
    let actual_sym = past.look.map_or(END, |l| l.token.symbol);
    let hidden_term = at_end
        && !machine.language().is_visible(symbol)
        && !machine.language().grammar_is_visible(symbol);
    let mut state = PreShiftState {
        symbol,
        actual_sym,
        hidden_term,
        pre_reduces: Vec::new(),
        pre_reduce_states: Vec::new(),
        observed_reductions: 0,
        prefix: PreShiftPrefix {
            eager: true,
            word: true,
            operand: at_end
                && machine.language().is_visible(symbol)
                && !machine.language().is_named(symbol),
        },
        hidden_boundary: None,
    };
    let mut kept_heads: Vec<KeptHead> = Vec::new();
    if at_end {
        kept_heads.push(KeptHead::from_stack(machine, past.stack));
    }
    let Some((pre_shift, inserted)) =
        machine.try_insert_missing_with(input, work, past, symbol, at_end, |m, cur, st, action, info_lhs| {
            let cur_meta = KeptHead::from_stack(m, cur.stack);
            if (m.state_has_shift(st)? || state_has_any_extra(m.language(), st))
                && !kept_heads
                    .iter()
                    .any(|k| k.state == st && k.height == cur_meta.height)
            {
                kept_heads.push(cur_meta);
            }
            let Some(next) = state.step_reduce(m, cur, st, action, info_lhs, work)? else {
                return Ok(None);
            };
            let next_meta = KeptHead::from_stack(m, next.stack);
            if kept_heads.iter().any(|k| k.merges_with(next_meta)) {
                return Ok(None);
            }
            Ok(Some(next))
        })?
    else {
        return Ok(None);
    };
    Ok(Some(PreShiftInsert {
        pre_shift,
        inserted,
        pre_reduces: state.pre_reduces,
        pre_reduce_states: state.pre_reduce_states,
        observed_reductions: state.observed_reductions,
        prefix: state.prefix,
        hidden_boundary: state.hidden_boundary,
    }))
}

/// True when `action` belongs to the observed lookahead's reduction run (`recover_search::observed_lookahead_reduction`).
fn is_observed_lookahead_reduction(
    machine: &mut Machine<'_>,
    state: StateId,
    actual: SymbolId,
    action: Action,
    pos: u32,
) -> Result<bool, Refusal> {
    let language = machine.language();
    if actual != END {
        return Ok(crate::parse::actions::action(language, state, actual) == Some(action));
    }
    let Action::Reduce { production, .. } = action else {
        return Ok(false);
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return Ok(false);
    };
    let lhs = rule.lhs;
    machine.lhs_can_end(lhs, pos)
}
