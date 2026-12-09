//! Committed scanner transitions retained for incremental recognition.

use std::sync::Arc;

use crate::control::{Control, Phase};

/// Byte-range edit summary used to relocate scanner checkpoints without pulling
/// higher-layer `tree` types into `scan`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ByteEdit {
    pub(crate) start_byte: u32,
    pub(crate) old_end_byte: u32,
    pub(crate) new_end_byte: u32,
    pub(crate) starts_line_boundary: bool,
}

use super::{
    Indent, LayoutAction, Position, Primitive, QuoteFrame, ScanState, ScannerConfig, StackOp,
    borrow::Answered, stack::Stack,
};

impl ScannerConfig {
    /// These rows read ahead or back to the current physical line boundary.
    /// Position-dependent commits and source-backed stack frames need a
    /// different source dependency proof.
    pub(crate) fn supports_checkpoint_reuse(&self, control: Option<&dyn Control>) -> bool {
        !self.is_empty()
            && self.delimiters.is_empty()
            && self.entries.iter().all(|entry| {
                if control.is_some_and(|control| !control.charge(Phase::Scan, 0, 1)) {
                    return false;
                }
                match entry.primitive {
                    Primitive::Never => true,
                    Primitive::Quoted { .. } => entry.context.position == Position::Unchecked,
                    // These layout rows only produce zero-width matches, so
                    // `Any` does not record a physical context position.
                    Primitive::Layout {
                        action:
                            LayoutAction::Indent
                            | LayoutAction::Dedent
                            | LayoutAction::DedentEof
                            | LayoutAction::Newline,
                        ..
                    } => {
                        entry.context.stack == StackOp::None
                            && matches!(entry.context.position, Position::Unchecked | Position::Any)
                    }
                    _ => false,
                }
            })
    }
}

#[derive(Clone, Debug)]
struct Transition {
    start: u32,
    end: u32,
    after: Option<Checkpoint>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Checkpoints {
    transitions: Arc<Vec<Transition>>,
    edited_through: Option<(u32, bool)>,
    initial: Checkpoint,
}

impl Checkpoints {
    pub(crate) fn record(&mut self, start: u32, end: u32, after: &ScanState) {
        let previous = self
            .transitions
            .last()
            .and_then(|step| step.after.as_ref())
            .unwrap_or(&self.initial);
        let after = Checkpoint::capture(after, previous);
        Arc::make_mut(&mut self.transitions).push(Transition { start, end, after });
    }

    /// Layout reads backwards to the last LF. Leave the edited line and its
    /// separator under ordinary recognition, even if its node marks agree.
    pub(crate) fn unchanged_lines(
        &self,
        source: &[u8],
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        let (end, starts_line) = self.edited_through?;
        if starts_line {
            return Some(end);
        }
        for (offset, &byte) in source.get(end as usize..)?.iter().enumerate() {
            let at = end.checked_add(u32::try_from(offset).ok()?)?;
            if control.is_some_and(|control| !control.charge(Phase::Reconcile, at, 1)) {
                return None;
            }
            if byte == b'\n' {
                return at.checked_add(1);
            }
        }
        None
    }

    /// Look up the state before a nonempty token. A zero-width transition at
    /// its start belongs to the earlier grammar step.
    pub(crate) fn before(&self, start: u32) -> Option<&Checkpoint> {
        self.state(self.transitions.partition_point(|step| step.end <= start))
    }

    /// Look up the state at the end of a nonempty token, ahead of any
    /// zero-width transitions at the same position.
    pub(crate) fn after(&self, end: u32) -> Option<&Checkpoint> {
        self.state(self.through(end))
    }

    fn through(&self, end: u32) -> usize {
        self.transitions
            .partition_point(|step| step.end < end || (step.end == end && step.start < end))
    }

    fn state(&self, count: usize) -> Option<&Checkpoint> {
        match count.checked_sub(1) {
            None => Some(&self.initial),
            Some(index) => self.transitions[index].after.as_ref(),
        }
    }

    pub(crate) fn retain(
        &mut self,
        old: &Self,
        start: u32,
        end: u32,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        let from = old.transitions.partition_point(|step| step.end <= start);
        let to = old.through(end);
        let steps = old.transitions.get(from..to)?;
        if control.is_some_and(|control| !control.charge(Phase::Reconcile, start, steps.len())) {
            return None;
        }
        Arc::make_mut(&mut self.transitions).extend_from_slice(steps);
        Some(())
    }

    pub(crate) fn edit(&mut self, edit: ByteEdit) {
        let move_byte = |byte: u32| {
            if byte >= edit.old_end_byte {
                edit.new_end_byte.checked_add(byte - edit.old_end_byte)
            } else if byte < edit.start_byte {
                Some(byte)
            } else {
                None
            }
        };
        let boundary = edit.starts_line_boundary;
        self.edited_through = Some(match self.edited_through {
            Some((prior, starts_line)) if prior > edit.old_end_byte => {
                (move_byte(prior).unwrap_or(u32::MAX), starts_line)
            }
            _ => (edit.new_end_byte, boundary),
        });
        for step in Arc::make_mut(&mut self.transitions) {
            let (start, end) = (move_byte(step.start), move_byte(step.end));
            step.after = match (start, end, step.after.take()) {
                (Some(_), Some(_), Some(mut state)) => state.relocate(move_byte).then_some(state),
                _ => None,
            };
            step.start = start.unwrap_or(edit.new_end_byte);
            step.end = end.unwrap_or(edit.new_end_byte);
        }
    }
}

#[derive(Clone, Debug)]
struct StackState {
    strings: Stack<QuoteFrame, 8>,
    indents: Stack<Indent, 16>,
}

/// The fields an eligible scanner can change. Unchanged stacks share their
/// allocation across line transitions and across edited tree clones.
#[derive(Clone, Debug)]
#[allow(clippy::struct_field_names)]
pub(crate) struct Checkpoint {
    stacks: Arc<StackState>,
    started: bool,
    checkpoint: bool,
    inside_interpolated_quote: bool,
    newline_at: Option<u32>,
    break_at: Option<u32>,
    hold: Option<u32>,
    answered: Option<Arc<Answered>>,
}

impl Default for Checkpoint {
    fn default() -> Self {
        Self {
            stacks: Arc::new(StackState {
                strings: Stack::default(),
                indents: Stack::of(Indent::default()),
            }),
            started: false,
            checkpoint: false,
            inside_interpolated_quote: false,
            newline_at: None,
            break_at: None,
            hold: None,
            answered: None,
        }
    }
}

impl Checkpoint {
    fn capture(state: &ScanState, previous: &Self) -> Option<Self> {
        let ScanState {
            frames,
            strings,
            tags,
            indents,
            punctuation,
            started,
            checkpoint,
            newline_at,
            break_at,
            regions,
            pending,
            context_row,
            context_pos,
            context_column,
            token_start_column,
            lead_open,
            block_column,
            block_indent,
            block_open,
            hold,
            inside_interpolated_quote,
            borrowed,
        } = state;
        if frames.len() != 0
            || tags.len() != 0
            || punctuation.len() != 0
            || regions.len() != 0
            || pending.len() != 0
            || context_row.is_some()
            || *context_pos != 0
            || *context_column != 0
            || *token_start_column != 0
            || *lead_open
            || *block_column != 0
            || *block_indent != 0
            || *block_open
        {
            return None;
        }
        let stacks = if previous.stacks.strings == *strings && previous.stacks.indents == *indents {
            Arc::clone(&previous.stacks)
        } else {
            Arc::new(StackState {
                strings: strings.clone(),
                indents: indents.clone(),
            })
        };
        let answered = (*borrowed != Answered::default()).then(|| {
            previous
                .answered
                .as_ref()
                .filter(|answer| answer.as_ref() == borrowed)
                .map_or_else(|| Arc::new(*borrowed), Arc::clone)
        });
        Some(Self {
            stacks,
            started: *started,
            checkpoint: *checkpoint,
            inside_interpolated_quote: *inside_interpolated_quote,
            newline_at: *newline_at,
            break_at: *break_at,
            hold: *hold,
            answered,
        })
    }

    pub(crate) fn restore(&self) -> ScanState {
        ScanState {
            strings: self.stacks.strings.clone(),
            indents: self.stacks.indents.clone(),
            started: self.started,
            checkpoint: self.checkpoint,
            inside_interpolated_quote: self.inside_interpolated_quote,
            newline_at: self.newline_at,
            break_at: self.break_at,
            hold: self.hold,
            borrowed: self.answered.as_deref().copied().unwrap_or_default(),
            ..ScanState::default()
        }
    }

    fn relocate(&mut self, relocate: impl Fn(u32) -> Option<u32> + Copy) -> bool {
        for byte in [&mut self.newline_at, &mut self.break_at, &mut self.hold]
            .into_iter()
            .flatten()
        {
            let Some(mapped) = relocate(*byte) else {
                return false;
            };
            *byte = mapped;
        }
        self.answered
            .as_mut()
            .is_none_or(|answered| Arc::make_mut(answered).relocate(relocate))
    }
}
