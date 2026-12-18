//! Rule-order ties at end of input after a repair: a direct row reduction
//! against unit wrappers of the row's last value.

use super::{Action, Control, DecisionPlan, Phase, StateId, permit};
use crate::language::{END, Language, SymbolId};
use crate::parse::facts::State;

/// What a wrapper must reach from `caller`: the row rule `parent` with the
/// direct reduction's `width` children.
struct ReturnProof<'a> {
    language: &'a Language,
    control: Option<&'a dyn Control>,
    pos: u32,
    caller: StateId,
    parent: SymbolId,
    width: u16,
}

impl ReturnProof<'_> {
    /// Follow unit reductions at end of input from `start` until one reduces
    /// `parent` with `width` children. Returns that state and whether any unit
    /// step was needed first. `None` when the chain leaves unit reductions,
    /// carries dynamic precedence or repeats a symbol.
    fn trace(&self, start: SymbolId) -> Option<(StateId, bool)> {
        let mut symbol = start;
        for depth in 0..self.language.table.state_count() {
            if !permit(self.control, Phase::Recognize, self.pos, 1) {
                return None;
            }
            let state = self.language.table.goto(self.caller, symbol)?;
            let [
                Action::Reduce {
                    production,
                    child_count,
                },
            ] = self.language.table.actions(state, END)
            else {
                return None;
            };
            let rule = self.language.productions.get(*production as usize)?;
            if rule.dynamic_precedence != 0 {
                return None;
            }
            if *child_count == self.width && rule.lhs == self.parent {
                return Some((state, depth != 0));
            }
            if *child_count != 1 || rule.lhs == symbol {
                return None;
            }
            symbol = rule.lhs;
        }
        None
    }

    /// Whether `state` accepts anything besides end of input and extras, so the
    /// row could still grow.
    fn can_continue(&self, state: StateId) -> Option<bool> {
        for (symbol, actions) in self.language.table.action_cells(state) {
            if !permit(self.control, Phase::Recognize, self.pos, 1) {
                return None;
            }
            if symbol != END && !matches!(actions, [Action::Shift { extra: true, .. }]) {
                return Some(true);
            }
        }
        Some(false)
    }

    /// The rule symbol when `action` wraps exactly `value` without dynamic
    /// precedence.
    fn wrapper(&self, action: Action, value: SymbolId) -> Option<SymbolId> {
        let Action::Reduce {
            production,
            child_count: 1,
        } = action
        else {
            return None;
        };
        let rule = self.language.productions.get(production as usize)?;
        (rule.rhs.as_ref() == [value] && rule.dynamic_precedence == 0).then_some(rule.lhs)
    }

    /// Pick among wrappers of `value`, starting from the last alternative. If a
    /// wrapper cannot be followed back, or returns to a different state, keep
    /// that last alternative.
    fn choose(
        &self,
        alternatives: &[Action],
        value: SymbolId,
        repaired: bool,
        after_insertion: bool,
    ) -> Option<Action> {
        let (&compiled, others) = alternatives.split_last()?;
        let symbol = self.wrapper(compiled, value)?;
        let (common, independent) = self.trace(symbol)?;
        let mut best = Return {
            symbol,
            independent,
            action: compiled,
        };
        let mut joined = true;
        let earlier = !repaired || (after_insertion && self.can_continue(common)?);
        for &action in others.iter().rev() {
            let symbol = self.wrapper(action, value)?;
            if joined {
                let Some((state, independent)) = self.trace(symbol) else {
                    joined = false;
                    continue;
                };
                joined = state == common;
                let candidate = Return {
                    symbol,
                    independent,
                    action,
                };
                if candidate.preferred_to(&best, repaired, earlier) {
                    best = candidate;
                }
            }
        }
        Some(if joined { best.action } else { compiled })
    }
}

struct Return {
    symbol: SymbolId,
    independent: bool,
    action: Action,
}

impl Return {
    /// A wrapper that needs unit steps of its own wins over one that does not.
    /// Between two such wrappers of a clean value, the current one stays.
    /// Otherwise `earlier` prefers the lower symbol id, else the higher one.
    fn preferred_to(&self, current: &Self, repaired: bool, earlier: bool) -> bool {
        if self.independent != current.independent {
            return self.independent;
        }
        if self.independent && !repaired {
            return false;
        }
        if earlier {
            self.symbol < current.symbol
        } else {
            self.symbol > current.symbol
        }
    }
}

impl DecisionPlan {
    /// Choose between this plan's direct row reduction and unit wrappers of the
    /// row's last value when a repaired stack meets end of input. `None` when
    /// the case does not apply, so the ordinary rule-order winner stands.
    pub(super) fn repaired_end(
        &self,
        language: &Language,
        states: &[State],
        after_insertion: bool,
        control: Option<&dyn Control>,
        pos: u32,
    ) -> Option<Action> {
        if self.summary.dynamic_ties || !permit(control, Phase::Recognize, pos, states.len()) {
            return None;
        }
        let mut kept = states.iter().rev().filter(|s| !s.extra || s.has_error);
        let (Some(value), Some(caller)) = (kept.next(), kept.next()) else {
            return None;
        };
        // A skipped region before the value keeps the caller's state and
        // damages this handle. A trailing ERROR belongs outside the handle.
        if value.extra
            || (caller.extra && caller.symbol != crate::language::ERROR)
            || !states.iter().any(|state| state.has_error)
        {
            return None;
        }
        let (first, alternatives) = self.actions.split_first()?;
        let Action::Reduce {
            production,
            child_count: width,
        } = *first
        else {
            return None;
        };
        let direct = language.productions.get(production as usize)?;
        if width < 2
            || direct.dynamic_precedence != 0
            || direct.rhs.last() != Some(&value.symbol)
            || !permit(control, Phase::Recognize, pos, alternatives.len())
        {
            return None;
        }
        let proof = ReturnProof {
            language,
            control,
            pos,
            caller: caller.state,
            parent: direct.lhs,
            width,
        };
        proof.choose(
            alternatives,
            value.symbol,
            value.has_error || caller.extra,
            after_insertion,
        )
    }
}
