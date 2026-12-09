//! Self-contained replayable USRM plan data structure (`PreparedPlan`).
//!
//! Layer 0 inside `session/` (zero dependencies on sibling `session/*` submodules).
//! Carries only flat `Copy` steps and scalar metadata (zero `Builder`, zero `Rc`, zero
//! arena lifetime) so `input_decisions`, `publish`, and `paused` can inspect and replay
//! proved multi-owner recovery plans without coupling to session scheduling.

use super::super::facts::State;
use super::super::machine::Step;
use crate::control::{Control, Phase};
use crate::lexer::Token;
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::permit;

/// Self-contained replayable USRM plan proved by `session::rejected_joined`.
/// Carries only flat `Copy` steps and scalar metadata (zero `Builder`, zero `Rc`, zero arena lifetime).
pub(in crate::parse) struct PreparedPlan {
    pub(super) states: Vec<State>,
    pub(super) owner: usize,
    pub(super) score: i64,
    pub(super) cursor: ProbeCursor,
    pub(super) token: Token,
    pub(super) after: ProbeCursor,
    pub(in crate::parse::recovery) steps: Vec<Step>,
    pub(in crate::parse::recovery) final_cursor: ProbeCursor,
    pub(in crate::parse::recovery) final_end: u32,
    pub(in crate::parse::recovery) eof_halt: Option<bool>,
    pub(in crate::parse::recovery) normal_path: crate::parse::deferred::normal::Path,
    pub(super) cost: u32,
    pub(super) skips_only_failed_token: bool,
    pub(super) final_states: Vec<State>,
}

impl PreparedPlan {
    pub(in crate::parse) fn finished(&self) -> bool {
        self.eof_halt.is_some()
    }

    pub(in crate::parse) fn retains_failed_head(&self) -> bool {
        self.skips_only_failed_token
    }

    pub(in crate::parse) fn same_boundary(
        &self,
        other: &Self,
        control: Option<&dyn Control>,
    ) -> bool {
        self.matches(
            &other.states,
            other.cursor,
            other.token,
            other.after,
            control,
        )
    }

    pub(in crate::parse) fn dominates(&self, enclosing: &Self) -> bool {
        self.eof_halt == Some(false)
            && enclosing.eof_halt == Some(false)
            && self.final_cursor == enclosing.final_cursor
            && self.cost < enclosing.cost
            && self.score > enclosing.score
    }

    pub(in crate::parse) fn same_exit(&self, other: &Self, control: Option<&dyn Control>) -> bool {
        self.cost == other.cost
            && self.eof_halt == other.eof_halt
            && self.final_cursor == other.final_cursor
            && (self.eof_halt.is_some()
                || !self.normal_path.pending() && !other.normal_path.pending())
            && self.final_states.len() == other.final_states.len()
            && permit(
                control,
                Phase::Recover,
                self.final_cursor.pos,
                self.final_states.len(),
            )
            && self.final_states == other.final_states
    }

    pub(in crate::parse) fn position(&self) -> u32 {
        self.cursor.pos
    }

    pub(in crate::parse) fn matches(
        &self,
        states: &[State],
        cursor: ProbeCursor,
        token: Token,
        after: ProbeCursor,
        control: Option<&dyn Control>,
    ) -> bool {
        self.cursor == cursor
            && self.token == token
            && self.after == after
            && self.states.len() == states.len()
            && permit(control, Phase::Recover, cursor.pos, states.len())
            && self.states == states
    }

    pub(in crate::parse) fn owner(&self) -> usize {
        self.owner
    }

    pub(super) fn plan_cost(&self) -> u32 {
        self.cost
    }

    pub(super) fn plan_score(&self) -> i64 {
        self.score
    }
}
