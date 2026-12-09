//! The extra-frame machine. A nonterminal extra runs in its own frame on top of
//! the caller's stack: `Shift { extra: true }` to another state enters it, and
//! `Accept` leaves it, turning its entries into extras of the caller. The driver
//! steps a tree-building stack through `step`; lookahead probes (`Input::extra`)
//! step a state-only stack through the same function.

use crate::table::{Action, StateId};

/// What one step did, for the caller's lookahead bookkeeping.
pub(super) enum Stepped<R> {
    /// Entered a nonterminal extra frame without consuming the lookahead.
    Entered,
    /// Shifted the lookahead.
    Shifted,
    Reduced,
    /// Left an extra frame; the lookahead must be lexed again.
    Left,
    /// Accepted the outermost frame.
    Finished(R),
    /// No legal step from here.
    Stuck,
    /// The control denied the work (the refusal is recorded).
    Refused,
}

/// One parser stack with extra frames (`frames` holds each frame's base).
pub(super) trait StackOps {
    type Token: Copy;
    type Root;
    fn frames(&mut self) -> &mut Vec<usize>;
    fn depth(&self) -> usize;
    /// Push a frame's entry state.
    fn enter(&mut self, target: StateId);
    fn shift(&mut self, state: StateId, target: StateId, extra: bool, token: Self::Token);
    fn reduce(&mut self, action: Action) -> Stepped<Self::Root>;
    /// The frame's single result above `base`, checked before it is left.
    fn root(&mut self, base: usize) -> Result<Self::Root, Stepped<Self::Root>>;
    /// Close the popped frame whose base is `base`.
    fn leave(&mut self, base: usize) -> Stepped<Self::Root>;
}

/// Apply one table action in `state` (the top of `stack`).
pub(super) fn step<S: StackOps>(
    stack: &mut S,
    state: StateId,
    action: Action,
    token: S::Token,
) -> Stepped<S::Root> {
    match action {
        Action::Shift {
            state: target,
            extra: true,
        } if target != state => {
            let depth = stack.depth();
            stack.frames().push(depth);
            stack.enter(target);
            Stepped::Entered
        }
        Action::Shift {
            state: target,
            extra,
        } => {
            stack.shift(state, target, extra, token);
            Stepped::Shifted
        }
        Action::Reduce { .. } => stack.reduce(action),
        Action::Accept => {
            let base = stack.frames().last().copied().unwrap_or(0);
            let root = match stack.root(base) {
                Ok(root) => root,
                Err(stepped) => return stepped,
            };
            match stack.frames().pop() {
                Some(base) => stack.leave(base),
                None => Stepped::Finished(root),
            }
        }
        Action::Deferred { .. } => Stepped::Stuck,
    }
}
