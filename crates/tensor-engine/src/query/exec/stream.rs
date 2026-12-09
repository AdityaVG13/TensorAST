//! Provisional alternation-arm entry capture streaming.
//!
//! A capture attached to a multi-arm `[...]` group is an arm-entry capture:
//! when one arm completes, entries of sibling arms that matched their first
//! step but could not complete stream as provisional captures beside the
//! completed match. They never join matches, completions, or later tails.
//! Single-arm groups, direct sequences, node arms, limited execution, and
//! arms with repetition, anchors, or nested alternation keep the established
//! behavior. Incomplete-only input stays silent through the run-level
//! completion gate: a pattern whose every finding is provisional is dropped.
use super::super::types::{CaptureQuantifier, Expr, Step, charge};
use super::model::{Found, Matcher, OneStepFn};
use crate::control::Control;

type ArmDeathFn<'a> = &'a dyn Fn(&[Step], usize, &Found, &[usize], usize) -> Option<usize>;

impl Matcher<'_, '_, '_> {
    /// Match a multi-arm alternation, publishing unfinished arm entries.
    pub(super) fn alternation(
        &self,
        alternatives: &[Step],
        siblings: &[usize],
        position: usize,
        one: OneStepFn<'_>,
        arm_death: ArmDeathFn<'_>,
    ) -> Vec<Found> {
        let entry = siblings[position];
        let mut out = Vec::new();
        let probe = self.capture_mode && alternatives.len() > 1 && self.budget.is_none();
        for (arm, alternative) in alternatives.iter().enumerate() {
            if !self.charge(entry, 1) {
                return Vec::new();
            }
            let start = out.len();
            for mut found in one(alternative, siblings, position) {
                if !self.charge(entry, 1) {
                    return Vec::new();
                }
                if alternatives.len() > 1
                    && let Some(death) = arm_death(alternatives, arm, &found, siblings, position)
                {
                    found.finish = death;
                }
                out.push(found);
            }
            if probe && out.len() == start {
                out.extend(self.arm_entry_partial(alternative, siblings, position, entry, one));
            }
        }
        out
    }

    /// Bare entry heads of one unfinished arm: its first step matched here
    /// but the arm as a whole did not. The alternation's own captures attach
    /// later in `atom`; branch captures already ride along. Heads that stay
    /// empty stream nothing and vanish with the completion gate.
    fn arm_entry_partial(
        &self,
        arm: &Step,
        siblings: &[usize],
        position: usize,
        entry: usize,
        one: OneStepFn<'_>,
    ) -> Vec<Found> {
        let mut out = Vec::new();
        let steps = match &arm.expr {
            Expr::Group(sequence) => &sequence.steps,
            _ => return out,
        };
        if !matches!(arm.quant, CaptureQuantifier::One)
            || arm.anchor
            || arm.field.is_some()
            || steps.is_empty()
            || !steps.iter().all(|step| self.arm_step_is_plain(step, entry))
        {
            return out;
        }
        for mut head in one(&steps[0], siblings, position) {
            if !self.charge(entry, 1) {
                return Vec::new();
            }
            head.provisional = true;
            out.push(head);
        }
        out
    }

    /// Plain arm subtree: no repetition, anchors, trailing anchors, or
    /// nested alternation, so the first-step probe cannot diverge from the
    /// full-arm match. Fields and selectors stay: `one` checks them uniformly.
    fn arm_step_is_plain(&self, step: &Step, index: usize) -> bool {
        if !self.charge(index, 1) {
            return false;
        }
        if !matches!(step.quant, CaptureQuantifier::One) || step.anchor {
            return false;
        }
        match &step.expr {
            Expr::Node(_, sequence, _) | Expr::Group(sequence) => {
                if sequence.trailing_anchor {
                    return false;
                }
                sequence
                    .steps
                    .iter()
                    .all(|step| self.arm_step_is_plain(step, index))
            }
            Expr::Alternation(_) => false,
        }
    }
}

/// Whether any step repeats: under a repetition-free pattern every
/// provisional finding is an arm entry, never a repeat prefix.
pub(super) fn has_repetition(step: &Step, control: Option<&dyn Control>, byte: u32) -> bool {
    if !charge(control, byte, 1) {
        return true;
    }
    if !matches!(
        step.quant,
        CaptureQuantifier::One | CaptureQuantifier::ZeroOrOne
    ) {
        return true;
    }
    match &step.expr {
        Expr::Node(_, sequence, _) | Expr::Group(sequence) => sequence
            .steps
            .iter()
            .any(|step| has_repetition(step, control, byte)),
        Expr::Alternation(alternatives) => alternatives
            .iter()
            .any(|step| has_repetition(step, control, byte)),
    }
}
