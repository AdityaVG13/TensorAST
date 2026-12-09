//! Borrowed input views. Progress pins do not change the decoded alphabet.
use super::{Included, Input};
use crate::control::{Control, Invocation, Phase, Refusal, RefusalKind};

impl Input<'_, '_, '_> {
    /// Advance one UTF-8 scalar, jumping over excluded source gaps.
    #[allow(clippy::cast_possible_truncation)]
    fn advance_byte(&self, pos: u32) -> u32 {
        if !self.charge(Phase::Recover, pos, 1) {
            return pos;
        }
        let local = self.local(pos) as usize;
        let bytes = self.bytes();
        if local >= bytes.len() {
            return self.end_byte();
        }
        let mut next = local + 1;
        while next < bytes.len() && crate::is_utf8_continuation(bytes[next]) {
            if !self.charge(Phase::Recover, self.original(next as u32, false), 1) {
                return pos;
            }
            next += 1;
        }
        self.original(next as u32, false)
    }

    /// Next retry point inside an unknown run: past every byte the failing
    /// error-mode DFA consumed, and at least one scalar.
    pub(super) fn advance_unknown(&self, pos: u32) -> u32 {
        let step = self.advance_byte(pos);
        let projected = self.projected_control();
        let dead = crate::lexer::error_dead_end_with_control(
            &self.language.lexer,
            self.bytes(),
            self.local(pos),
            projected.as_ref().map(ProjectedControl::view),
        );
        if self.refused() || dead <= self.local(pos) {
            return step;
        }
        step.max(self.original(dead, false))
    }
}

pub(super) struct ProjectedControl<'a> {
    pub(super) control: &'a dyn Control,
    pub(super) included: Option<&'a Included>,
    pub(super) pinned: Option<u32>,
}
impl crate::control::sealed::Sealed for ProjectedControl<'_> {
    fn decoded_atoms(&self) -> bool {
        self.control.decoded_atoms()
    }
}
impl Control for ProjectedControl<'_> {
    fn charge(&self, phase: Phase, byte: u32, work: usize) -> bool {
        self.control.charge(phase, self.original(byte), work)
    }
    fn checkpoint(&self, phase: Phase, byte: u32) -> bool {
        self.control.checkpoint(phase, self.original(byte))
    }
    fn failure(&self) -> Option<Refusal> {
        self.control.failure()
    }
    fn refuse(&self, kind: RefusalKind, phase: Phase, byte: u32) -> bool {
        self.control.refuse(kind, phase, self.original(byte))
    }
}
impl ProjectedControl<'_> {
    pub(super) fn view(&self) -> &dyn Control {
        if self.included.is_none() && self.pinned.is_none() {
            self.control
        } else {
            self
        }
    }

    fn original(&self, byte: u32) -> u32 {
        self.pinned.unwrap_or_else(|| {
            self.included
                .map_or(byte, |included| included.original(byte, false))
        })
    }
}

/// Constructed only while the validated source owner's lexical bytes are lent
/// to the driver. It grants no extra work and cannot survive that borrow.
pub(in crate::parse) struct DecodedControl<'a, 'callback>(
    pub(in crate::parse) &'a Invocation<'callback>,
);
impl crate::control::sealed::Sealed for DecodedControl<'_, '_> {
    fn decoded_atoms(&self) -> bool {
        true
    }
    fn observes_parse(&self) -> bool {
        crate::control::sealed::Sealed::observes_parse(self.0)
    }

    fn mark_parse_eof(&self, error: bool) {
        crate::control::sealed::Sealed::mark_parse_eof(self.0, error);
    }

    fn advance_parse_in(&self, phase: Phase, byte: u32, decisions: usize) -> bool {
        crate::control::sealed::Sealed::advance_parse_in(self.0, phase, byte, decisions)
    }
}
impl Control for DecodedControl<'_, '_> {
    fn charge(&self, phase: Phase, byte: u32, work: usize) -> bool {
        self.0.charge(phase, byte, work)
    }
    fn checkpoint(&self, phase: Phase, byte: u32) -> bool {
        self.0.checkpoint(phase, byte)
    }
    fn failure(&self) -> Option<Refusal> {
        self.0.failure()
    }
    fn refuse(&self, kind: RefusalKind, phase: Phase, byte: u32) -> bool {
        self.0.refuse(kind, phase, byte)
    }
}
