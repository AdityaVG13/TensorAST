//! Ordered nested decisions proved together by one resumed ordinary prefix.
use super::{Action, DecisionCache, Probe, ProbeCursor, ProbeToken, Token, permit};
use crate::control::{Control, Phase};
use crate::language::Language;
use crate::parse::facts::State;
use std::sync::Arc;

impl DecisionCache {
    // A trailing ERROR can change the ordinary meeting order. The shared
    // cohort keeps nested choices beside their enclosing peers; without an
    // actual partial normal meeting it supplies no replacement decision.
    pub(super) fn normal_action(
        &mut self,
        language: &Language,
        decision: u32,
        probe: &mut impl Probe,
        start: ProbeCursor,
        control: Option<&dyn Control>,
    ) -> Option<Action> {
        let states = probe.returns_context().or_else(|| probe.context())?;
        if let Some(action) = self.cohort_action(decision, start, states, 0, 0, control) {
            return Some(action);
        }
        let states = probe.context()?;
        if states
            .iter()
            .any(|s| s.extra && s.symbol != crate::language::ERROR)
        {
            return None;
        }
        if !probe.repair_available()
            || !states
                .last()
                .is_some_and(|s| s.extra && s.symbol == crate::language::ERROR)
            || !permit(control, Phase::Recognize, start.pos, states.len())
        {
            return None;
        }
        let states = states.to_vec();
        let look = ProbeToken {
            token: probe.initial()?,
            after: start,
            extras: 0,
        };
        let (actions, _) = self.choose_cohort(
            language,
            probe,
            look,
            &[(&states, start, 0, 0, false, None)],
            control,
        )?;
        actions?.first().copied().flatten()
    }
}

struct Choice {
    decision: u32,
    after: ProbeCursor,
    token: Token,
    states: Vec<State>,
    action: Action,
}

#[derive(Clone, Default)]
pub(in crate::parse) struct Path {
    pub(super) repeat: Option<(u32, crate::language::SymbolId)>,
    choices: Option<Arc<[Choice]>>,
    next: usize,
}

impl Path {
    pub(super) fn capture(
        steps: impl ExactSizeIterator<Item = (u32, ProbeCursor, Option<Token>, Action, Option<u32>)>,
        mut snapshot: impl FnMut(Option<u32>) -> Option<Vec<State>>,
        control: Option<&dyn Control>,
        byte: u32,
    ) -> Option<Self> {
        if !permit(control, Phase::Recognize, byte, steps.len()) {
            return None;
        }
        let mut choices = Vec::with_capacity(steps.len());
        for (decision, after, token, action, shape) in steps {
            choices.push(Choice {
                decision,
                after,
                token: token?,
                states: snapshot(shape)?,
                action,
            });
        }
        Some(Self {
            repeat: None,
            choices: (!choices.is_empty()).then(|| choices.into()),
            next: 0,
        })
    }
    pub(in crate::parse) fn pending(&self) -> bool {
        self.choices.is_some() || self.repeat.is_some()
    }
    pub(in crate::parse) fn expire(&mut self, byte: u32) {
        if self.repeat.is_some_and(|(until, _)| until <= byte) {
            self.repeat = None;
        }
        if self
            .choices
            .as_ref()
            .and_then(|c| c.get(self.next))
            .is_some_and(|s| s.after.pos < byte)
        {
            *self = Self::default();
        }
    }
    pub(in crate::parse) fn take(
        &mut self,
        decision: u32,
        cursor: ProbeCursor,
        token: Option<Token>,
        states: Option<&[State]>,
        control: Option<&dyn Control>,
    ) -> Option<Action> {
        let choices = self.choices.as_ref()?;
        let step = choices.get(self.next)?;
        let action = (step.decision == decision
            && step.after == cursor
            && Some(step.token) == token
            && states.is_some_and(|s| {
                s.len() == step.states.len()
                    && permit(control, Phase::Recognize, cursor.pos, s.len())
                    && s == step.states
            }))
        .then_some(step.action);
        self.next += 1;
        if action.is_none() || self.next == choices.len() {
            *self = Self::default();
        }
        action
    }
}
