use super::super::dag::merge::verify_full_stack_compatible;
use super::super::facts::{MAX_STEP_LOOP, VERSION_INDEX_CAP};
use super::super::machine::{Head, HeadPhase, Machine, ObsOrigin, Operator, RecoveryOutcome, Step};
use super::context::{RoundState, SessionEnv};
use crate::control::{Refusal, Work};
use crate::parse::deferred::{plan, version_law::MAX_VERSIONS};
use crate::table::Action;
use std::collections::VecDeque;

pub(super) fn ordered_fork(
    machine: &Machine<'_>,
    decision: u32,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Action, Action)>, Refusal> {
    let split = plan(
        &machine.language().deferred.plans,
        decision,
        work.control(),
        pos,
    );
    work.require_checkpoint(pos as usize)?;
    let Some(split) = split else { return Ok(None) };
    let Some(start) = &split.recognizer else {
        return Ok(None);
    };
    let [primary, parked @ Action::Reduce { .. }] = split.actions.as_slice() else {
        return Ok(None);
    };
    match (primary, start.ranks.as_slice()) {
        (Action::Shift { extra: false, .. }, [None, Some((1, 0))])
        | (Action::Reduce { .. }, [Some((0, 0)), Some((1, 0))]) => Ok(Some((*primary, *parked))),
        _ => Ok(None),
    }
}

struct Catchup {
    queued: VecDeque<Head>,
    occupied: usize,
    steps_left: usize,
    first_fork: Option<Head>,
}

enum Stop {
    Error(Head),
    Blocked,
    Unknown,
}

impl Catchup {
    fn park(&mut self, machine: &Machine<'_>, next: Head, work: Work<'_>) -> Result<bool, Refusal> {
        let top = machine.arena.stack(next.stack).value;
        for peer in &self.queued {
            let other = machine.arena.stack(peer.stack).value;
            if peer.cursor != next.cursor || other.state != top.state {
                continue;
            }
            return Ok(other.public == top.public
                && peer.look == next.look
                && verify_full_stack_compatible(
                    machine,
                    peer.stack,
                    next.stack,
                    None,
                    next.cursor.pos,
                    work,
                )?);
        }
        self.queued.push_back(next);
        self.occupied += 1;
        Ok(true)
    }

    fn fork(
        &mut self,
        machine: &mut Machine<'_>,
        head: Head,
        decision: u32,
        work: Work<'_>,
    ) -> Result<Option<Action>, Refusal> {
        let Some((primary, parked)) = ordered_fork(machine, decision, head.cursor.pos, work)?
        else {
            return Ok(None);
        };
        self.first_fork.get_or_insert(head);
        if self.occupied <= VERSION_INDEX_CAP {
            let Some(next) = machine.apply_potential_reduce(head, parked)? else {
                return Ok(None);
            };
            if !self.park(machine, next, work)? {
                return Ok(None);
            }
        }
        if self.occupied > VERSION_INDEX_CAP && matches!(primary, Action::Reduce { .. }) {
            return Ok(None);
        }
        Ok(Some(primary))
    }

    fn trace(
        &mut self,
        env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
        mut head: Head,
        last: u32,
    ) -> Result<Stop, Refusal> {
        while self.steps_left > 0 {
            self.steps_left -= 1;
            let pos = head.cursor.pos;
            env.work.require(pos as usize, self.queued.len() + 1)?;
            if pos >= last {
                return Ok(Stop::Unknown);
            }
            if head.look.is_none() {
                let RecoveryOutcome::Continue(seen) =
                    env.machine.apply(env.input, head, Operator::Observe)?
                else {
                    return Ok(Stop::Unknown);
                };
                head = seen;
            }
            let Some(look) = head.look else {
                return Ok(Stop::Unknown);
            };
            if look.at_end()
                || look.after.snapshot != head.cursor.snapshot
                || look.after.pos <= pos
                || !matches!(
                    look.provenance,
                    ObsOrigin::StateLexer(_) | ObsOrigin::ErrorLexer
                )
            {
                return Ok(Stop::Unknown);
            }
            if head.phase == HeadPhase::PausedAtError {
                return Ok(Stop::Error(head));
            }
            let top = env.machine.arena.stack(head.stack).value;
            let raw = env
                .input
                .action_for(top.state, top.public, look.token, Some(look.after));
            env.work.require_checkpoint(pos as usize)?;
            let action = match raw {
                Some(Action::Deferred { decision }) => {
                    let Some(primary) = self.fork(env.machine, head, decision, env.work)? else {
                        return Ok(Stop::Unknown);
                    };
                    primary
                }
                Some(a @ Action::Reduce { child_count: 1, .. })
                    if env.machine.resolved_action(env.input, head)? != Some(a) =>
                {
                    return Ok(Stop::Unknown);
                }
                Some(a) => a,
                None => {
                    if env.machine.resolved_action(env.input, head)?.is_some()
                        || !matches!(
                            env.machine
                                .apply(env.input, head, Operator::ReclassifyWord)?,
                            RecoveryOutcome::Inadmissible
                        )
                    {
                        return Ok(Stop::Unknown);
                    }
                    return Ok(Stop::Error(head));
                }
            };
            head = match action {
                Action::Shift { state, extra } if !extra || state == top.state => {
                    let RecoveryOutcome::Continue(next) =
                        env.machine.apply_known_shift(head, state, extra)?
                    else {
                        return Ok(Stop::Unknown);
                    };
                    next
                }
                Action::Reduce {
                    child_count: 1.., ..
                } => {
                    let Some(next) = env.machine.apply_potential_reduce(head, action)? else {
                        return Ok(Stop::Unknown);
                    };
                    if self.occupied > VERSION_INDEX_CAP {
                        self.occupied -= 1;
                        return Ok(Stop::Blocked);
                    }
                    next
                }
                _ => return Ok(Stop::Unknown),
            };
        }
        Ok(Stop::Unknown)
    }
}

pub(super) fn crowded_returns(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &RoundState,
    index: usize,
    last: u32,
) -> Result<Option<[Head; 2]>, Refusal> {
    let (before, pending) = state.live.split_at(index);
    let [kept, returned] = pending else {
        return Ok(None);
    };
    if env.config.separate_owners
        || state.finished.is_some()
        || last != env.input.end_byte()
        || kept.head.cursor.pos >= returned.head.cursor.pos
        || returned.head.cursor.pos >= last
        || kept.cost != returned.cost
        || kept.owner != returned.owner
        || kept.head.dynamic != returned.head.dynamic
        || pending.iter().any(|f| {
            f.head.phase != HeadPhase::Normal
                || f.head.in_extra()
                || f.alt.is_some()
                || f.origin.is_some()
                || !f.head.journal.is_some_and(|id| {
                    matches!(env.machine.arena.journal(id).step, Step::Return { .. })
                })
        })
    {
        return Ok(None);
    }
    let mut occupied = pending.len();
    let mut at_end = false;
    let mut cheaper = false;
    for peer in before {
        match peer.head.phase {
            HeadPhase::Halted => continue,
            HeadPhase::PausedAtError if !peer.head.in_extra() && peer.alt.is_none() => {
                occupied += 1;
                at_end |= peer.head.cursor.pos == last;
                cheaper |= peer.head.cursor == kept.head.cursor && peer.cost < kept.cost;
            }
            _ => return Ok(None),
        }
    }
    if !at_end || !cheaper || occupied != MAX_VERSIONS {
        return Ok(None);
    }
    let mut trial = Catchup {
        queued: VecDeque::new(),
        occupied,
        steps_left: MAX_STEP_LOOP,
        first_fork: None,
    };
    let Stop::Error(a) = trial.trace(env, kept.head, last)? else {
        return Ok(None);
    };
    let Some(left) = trial.first_fork.take() else {
        return Ok(None);
    };
    let Stop::Error(b) = trial.trace(env, returned.head, last)? else {
        return Ok(None);
    };
    let Some(right) = trial.first_fork.take() else {
        return Ok(None);
    };
    if left.look != right.look
        || a.cursor != b.cursor
        || a.look != b.look
        || env.machine.shared_return(right, left, env.work)?.is_none()
    {
        return Ok(None);
    }
    let mut blocked = false;
    while let Some(head) = trial.queued.pop_front() {
        match trial.trace(env, head, last)? {
            Stop::Blocked => blocked = true,
            Stop::Error(_) => {}
            Stop::Unknown => return Ok(None),
        }
    }
    Ok(blocked.then_some([a, b]))
}
