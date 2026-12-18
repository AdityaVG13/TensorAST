use super::super::facts::SUMMARY_DEPTH;
use super::super::frontier::{Frontier, NomineePlacement, push_nominee};
use super::super::machine::{Head, HeadPhase, Machine, Observation, ReturnTarget, Step};
use crate::control::{Refusal, Work};
use crate::language::ERROR;
use crate::table::Action;
use std::borrow::Cow;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::parse::recovery) enum ReturnProgress {
    #[default]
    None,
    Resumed,
    OwnsLine,
}

#[derive(Default)]
pub(in crate::parse::recovery) struct ReturnAdmission {
    first_new: usize,
    separate_owners: bool,
    owners: u16,
    progress: ReturnProgress,
}

impl ReturnAdmission {
    pub(in crate::parse::recovery) fn new(first_new: usize, separate_owners: bool) -> Self {
        Self {
            first_new,
            separate_owners,
            ..Self::default()
        }
    }

    pub(in crate::parse::recovery) fn progress(&self) -> ReturnProgress {
        self.progress
    }

    pub(in crate::parse::recovery) fn represents(&self, owner: usize) -> bool {
        self.separate_owners && owner < u16::BITS as usize && self.owners & (1u16 << owner) != 0
    }

    pub(in crate::parse::recovery) fn offer_return(
        &mut self,
        machine: &Machine<'_>,
        live: &mut Vec<Frontier>,
        nominee: Frontier,
        observed_line: bool,
        work: Work<'_>,
    ) -> Result<NomineePlacement, Refusal> {
        let owner = nominee.owner;
        let placement = push_nominee(
            machine,
            live,
            self.first_new,
            nominee,
            self.separate_owners,
            work,
        )?;
        #[cfg(all(test, feature = "compiler"))]
        super::super::experiment::record_admission(owner, placement);
        if placement != NomineePlacement::AtCapacity {
            if owner < u16::BITS as usize {
                self.owners |= 1u16 << owner;
            }
            if observed_line {
                self.progress = ReturnProgress::OwnsLine;
            } else if self.progress == ReturnProgress::None {
                self.progress = ReturnProgress::Resumed;
            }
        }
        Ok(placement)
    }
}

pub(in crate::parse::recovery) fn return_offers<'a>(
    machine: &Machine<'_>,
    frontier: &Frontier,
    look: Observation,
    targets: &'a [ReturnTarget],
    separate_owners: bool,
    work: Work<'_>,
) -> Result<Cow<'a, [ReturnTarget]>, Refusal> {
    let mut order = Cow::Borrowed(targets);
    if separate_owners
        || look.at_end()
        || frontier.head.in_extra()
        || frontier.pasts.len() < 2
        || frontier.island_skips == 0
        || targets.len() < 2
    {
        return Ok(order);
    }
    let mut base = 0;
    for group in targets.chunk_by(|a, b| a.depth == b.depth) {
        if group[0].depth > 1 {
            break;
        }
        work.require(frontier.head.cursor.pos as usize, group.len())?;
        if group.len() > 1
            && let Some(index) = completed_sibling(machine, frontier, look, group, work)?
        {
            if matches!(order, Cow::Borrowed(_)) {
                work.require(frontier.head.cursor.pos as usize, targets.len())?;
            }
            order.to_mut()[base..=base + index].rotate_right(1);
        }
        base += group.len();
    }
    Ok(order)
}

fn completed_sibling(
    machine: &Machine<'_>,
    frontier: &Frontier,
    look: Observation,
    group: &[ReturnTarget],
    work: Work<'_>,
) -> Result<Option<usize>, Refusal> {
    let first = group[0];
    let Some(&raw) = frontier.pasts.get(first.past_idx) else {
        return Ok(None);
    };
    let top = machine.arena.stack(raw.stack).value;
    let caller = machine.arena.stack(first.caller).value;
    let table = &machine.language().table;
    let [action] = table.actions(first.state, look.token.symbol) else {
        return Ok(None);
    };
    match (first.depth, action) {
        (
            0,
            Action::Reduce {
                child_count: 2.., ..
            },
        ) if first.caller == raw.stack => {}
        (1, Action::Shift { extra: false, .. })
            if caller.symbol == ERROR && table.goto(first.state, top.symbol) == Some(top.state) => {
        }
        _ => return Ok(None),
    }
    for (index, next) in group.iter().enumerate().skip(1) {
        let Some(&past) = frontier.pasts.get(next.past_idx) else {
            continue;
        };
        let [shift @ Action::Shift { extra: false, .. }] =
            table.actions(next.state, look.token.symbol)
        else {
            continue;
        };
        let folded = machine.arena.stack(past.stack).value;
        if past.frame != raw.frame
            || past.phase != raw.phase
            || past.cursor != raw.cursor
            || folded.span.1 != top.span.1
        {
            continue;
        }
        let completes = match action {
            Action::Reduce { .. } => {
                !folded.contained_err && next.caller == past.stack
                    && machine.arena.stack(past.stack).parent.is_some_and(|id| {
                        let below = machine.arena.stack(id).value.state;
                        table.actions(below, look.token.symbol) == [*shift]
                    })
            }
            Action::Shift { .. } => {
                shift == action
                    && folded.contained_err
                    && folded.symbol == top.symbol
                    && folded.span.0 <= caller.span.0
                    && folded.span.0 < top.span.0
                    && table.goto(next.state, folded.symbol) == Some(folded.state)
            }
            _ => false,
        };
        if completes && closed_before_damage(machine, raw, past, *action, work)? {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

fn closed_before_damage(
    machine: &Machine<'_>,
    raw: Head,
    folded: Head,
    action: Action,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let HeadPhase::ErrorMode(active) = raw.phase else {
        return Ok(false);
    };
    let top = machine.arena.stack(raw.stack).value;
    let mut cursor = folded.journal;
    let mut crossed = false;
    for _ in 0..SUMMARY_DEPTH {
        let Some(id) = cursor else { break };
        work.require(raw.cursor.pos as usize, 1)?;
        let entry = machine.arena.journal(id);
        match entry.step {
            Step::Skip {
                look,
                island,
                extra: false,
            } if island == active => {
                let t = look.token;
                crossed |= match action {
                    Action::Reduce { .. } => {
                        t.symbol == top.symbol && t.start == top.span.1 && t.end > t.start
                    }
                    _ if machine.is_closer_symbol(t.symbol) => true,
                    _ => {
                        let scanner = &machine.language().scanner;
                        work.require(raw.cursor.pos as usize, scanner.entry_count())?;
                        scanner.layout_frame_boundary(t.symbol)
                    }
                };
            }
            Step::Reduce {
                before,
                action: reduction,
                ..
            } if crossed => {
                if before == raw.stack {
                    return Ok(matches!(action, Action::Shift { .. }) || reduction == action);
                }
            }
            _ => break,
        }
        cursor = entry.parent;
    }
    Ok(false)
}
