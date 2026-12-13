use super::{Action, Control, DecisionPlan, Phase, StateId, permit};
use crate::language::{END, Language, SymbolId};
use crate::parse::facts::State;

struct ReturnProof<'a> {
    language: &'a Language,
    control: Option<&'a dyn Control>,
    pos: u32,
    caller: StateId,
    parent: SymbolId,
    width: u16,
}

impl ReturnProof<'_> {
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

    fn choose(
        &self,
        alternatives: &[Action],
        value: &State,
        after_insertion: bool,
    ) -> Option<Action> {
        let (&compiled, others) = alternatives.split_last()?;
        let symbol = self.wrapper(compiled, value.symbol)?;
        let (common, independent) = self.trace(symbol)?;
        let mut best = Return {
            symbol,
            independent,
            action: compiled,
        };
        let mut joined = true;
        let earlier = !value.has_error || (after_insertion && self.can_continue(common)?);
        for &action in others.iter().rev() {
            let symbol = self.wrapper(action, value.symbol)?;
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
                if candidate.preferred_to(&best, value.has_error, earlier) {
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
    pub(super) fn repaired_end(
        &self,
        language: &Language,
        states: &[State],
        after_insertion: bool,
        control: Option<&dyn Control>,
        pos: u32,
    ) -> Option<Action> {
        let [.., caller, value] = states else {
            return None;
        };
        if value.extra
            || caller.extra
            || self.summary.dynamic_ties
            || !permit(control, Phase::Recognize, pos, states.len())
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
        proof.choose(alternatives, value, after_insertion)
    }
}
