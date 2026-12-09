//! Public stack state follows committed grammar transitions. A terminal's node
//! also records the state that obtained its lookahead before any reductions.
use super::{Entry, builder::Builder};
use crate::{
    language::{ERROR, Language, SymbolId},
    lexer::Token,
    states::PublicState,
    table::{Action, StateId},
};

#[derive(Default)]
pub(super) struct PendingLookahead {
    /// Physical token and the execution state that supplied its lexer mode.
    pub(super) token: Option<(Token, StateId)>,
    /// Public origin survives eager reductions, which may precede physical lexing.
    pub(super) origin: Option<PublicState>,
}

#[derive(Clone, Copy)]
pub(super) struct ObservedToken {
    pub(super) token: Token,
    pub(super) origin: PublicState,
}

#[derive(Clone, Copy)]
pub(super) struct Reduction {
    pub(super) action: Action,
    pub(super) contested: bool,
    pub(super) provisional: bool,
    pub(super) completion: PublicState,
}

impl Reduction {
    pub(super) const fn new(action: Action, contested: bool) -> Self {
        Self {
            action,
            contested,
            provisional: false,
            completion: PublicState::INVALID,
        }
    }

    pub(super) const fn potential(action: Action) -> Self {
        Self {
            provisional: true,
            ..Self::new(action, true)
        }
    }

    pub(super) const fn observed(action: Action, completion: PublicState) -> Self {
        Self {
            action,
            contested: false,
            provisional: false,
            completion,
        }
    }
}

impl From<Action> for Reduction {
    fn from(action: Action) -> Self {
        Self::new(action, false)
    }
}

pub(super) fn current(stack: &[Entry]) -> PublicState {
    stack
        .last()
        .map_or(PublicState::INVALID, |entry| entry.public_state)
}
pub(super) fn record(
    language: &Language,
    builder: &mut Builder,
    stack: &[Entry],
    node: u32,
    symbol: SymbolId,
) -> PublicState {
    if language.public_states.is_empty() {
        return PublicState::INVALID;
    }
    let before = current(stack);
    let after = language.public_states.transition(before, symbol);
    if builder.node(node).public_states != crate::states::NodeStates::INVALID {
        builder.public_states(node, before, after);
    }
    after
}

pub(super) fn shift(
    language: &Language,
    builder: &mut Builder,
    node: u32,
    lookahead: ObservedToken,
    caller: PublicState,
) -> PublicState {
    let states = &language.public_states;
    if states.is_empty() {
        return PublicState::INVALID;
    }
    let symbol = lookahead.token.symbol;
    let committed = states.transition(caller, symbol);
    let observed = if lookahead.origin == caller && committed != PublicState::INVALID {
        committed
    } else {
        PublicState(states.next_state(lookahead.origin.id(), symbol))
    };
    builder.public_states(node, lookahead.origin, observed);
    committed
}

pub(super) fn discard(
    language: &Language,
    builder: &mut Builder,
    node: u32,
    symbol: SymbolId,
    origin: PublicState,
) {
    if symbol != ERROR && !language.public_states.is_empty() {
        let exit = PublicState(language.public_states.next_state(origin.id(), symbol));
        builder.public_states(node, origin, exit);
    }
}
