use super::super::facts::SUMMARY_DEPTH;
use super::{Head, Machine, ObsOrigin, Observation, Step};
use crate::control::{Refusal, Work};
use crate::tree::FLAG_EXTRA;

enum CallerChange {
    Retained,
    ReplayedActivation,
    Popped { kept_new_error: bool },
}

pub(in crate::parse::recovery) struct SharedReturn {
    caller: CallerChange,
    pub(in crate::parse::recovery) coalesced: bool,
    pub(in crate::parse::recovery) kept_reduced: bool,
    pub(in crate::parse::recovery) preserves_enclosure: bool,
}

impl SharedReturn {
    pub(in crate::parse::recovery) fn popped_caller(&self) -> bool {
        matches!(self.caller, CallerChange::Popped { .. })
    }

    pub(in crate::parse::recovery) fn popped_without_new_error(&self) -> bool {
        matches!(
            self.caller,
            CallerChange::Popped {
                kept_new_error: false
            }
        )
    }

    pub(in crate::parse::recovery) fn replayed_activation(&self) -> bool {
        matches!(self.caller, CallerChange::ReplayedActivation)
    }
}

fn external_row(look: Observation) -> Option<(u32, u16)> {
    match look.provenance {
        ObsOrigin::ExternalScanner {
            row,
            mask_id,
            eof_substituted: false,
            ..
        } => row.zip(mask_id),
        _ => None,
    }
}

impl Machine<'_> {
    pub(in crate::parse::recovery) fn completed_return_progress(
        &self,
        resumed: Head,
        direct: Head,
        confirmation: u16,
        work: Work<'_>,
    ) -> Result<Option<u32>, Refusal> {
        let pos = resumed.cursor.pos as usize;
        let (Some(first), Some(second)) = (resumed.journal, direct.journal) else {
            return Ok(None);
        };
        work.require(pos, 2)?;
        let a = self.arena.journal(first);
        let b = self.arena.journal(second);
        let (Step::Shift { look, .. }, Step::Shift { look: other, .. }) = (a.step, b.step) else {
            return Ok(None);
        };
        if look.after != other.after || look.token != other.token {
            return Ok(None);
        }
        let Some(reduction) = a.parent else {
            return Ok(None);
        };
        let reduced = self.arena.journal(reduction);
        let Step::Reduce {
            action:
                action @ crate::table::Action::Reduce {
                    child_count: count @ 2.., ..
                },
            at,
            before,
            provisional: false,
            ..
        } = reduced.step
        else {
            return Ok(None);
        };
        let Some(id) = reduced.parent else {
            return Ok(None);
        };
        let returned = self.arena.journal(id);
        let Step::Return {
            keep,
            span,
            popped: 0,
            ..
        } = returned.step
        else {
            return Ok(None);
        };
        let slot = self.arena.stack(before);
        if slot.height <= keep
            || !slot.value.is_error_node
            || slot.value.span != span
            || at != span.1
        {
            return Ok(None);
        }
        let mut skipped = returned.parent;
        let mut peer = b.parent;
        let mut matched = 0;
        for _ in 0..SUMMARY_DEPTH {
            let (Some(skip_id), Some(peer_id)) = (skipped, peer) else {
                break;
            };
            work.require(pos, 2)?;
            let discard = self.arena.journal(skip_id);
            let Step::Skip {
                look: lost,
                extra: false,
                ..
            } = discard.step
            else {
                break;
            };
            if lost.token.start >= lost.token.end {
                break;
            }
            let event = self.arena.journal(peer_id);
            peer = event.parent;
            match event.step {
                Step::Reduce {
                    action: crate::table::Action::Reduce { child_count: 1, .. },
                    at: end,
                    provisional: false,
                    ..
                } if end == lost.token.end => continue,
                Step::Shift {
                    look: shifted,
                    extra: false,
                    ..
                } => {
                    if lost.token != shifted.token || lost.after != shifted.after {
                        break;
                    }
                    if matched == confirmation {
                        work.require(pos, usize::from(count))?;
                        let visible = self.arena.stack(resumed.stack).value.visible_weight;
                        return Ok(Some(visible.saturating_add(self.visible_nodes_for(action))));
                    }
                    matched += 1;
                    skipped = discard.parent;
                }
                _ => break,
            }
        }
        Ok(None)
    }

    pub(in crate::parse::recovery) fn shared_return(
        &self,
        mut returned: Head,
        mut kept: Head,
        work: Work<'_>,
    ) -> Result<Option<SharedReturn>, Refusal> {
        if returned.cursor != kept.cursor || returned.frame != kept.frame {
            return Ok(None);
        }
        let mut next = None;
        let mut activation = None;
        let mut aligned = true;
        let mut kept_reduced = false;
        let pos = returned.cursor.pos as usize;
        for _ in 0..SUMMARY_DEPTH {
            let (Some(left), Some(right)) = (returned.journal, kept.journal) else {
                break;
            };
            work.require(pos, 1)?;
            let a = self.arena.journal(left);
            let b = self.arena.journal(right);
            match (a.step, b.step) {
                (
                    Step::Shift {
                        look,
                        target,
                        extra: false,
                    },
                    Step::Shift {
                        look: other,
                        target: peer,
                        extra: false,
                    },
                ) if look.token == other.token && look.after == other.after => {
                    let Some(parent) = self.arena.stack(returned.stack).parent else {
                        break;
                    };
                    let Some(other_parent) = self.arena.stack(kept.stack).parent else {
                        break;
                    };
                    returned.stack = parent;
                    kept.stack = other_parent;
                    aligned &= target == peer && external_row(look) == external_row(other);
                    activation = next
                        .filter(|body: &Observation| {
                            aligned
                                && look.token.start == look.token.end
                                && look.after.pos == body.token.start
                                && body.token.start < body.token.end
                                && look.after.snapshot == body.after.snapshot
                                && external_row(look).zip(external_row(*body)).is_some_and(
                                    |((begin, _), (content, _))| {
                                        self.language()
                                            .scanner
                                            .begins_heredoc_content(begin, content)
                                    },
                                )
                                && !self.accepts_return_look(look.receiver, *body)
                        })
                        .map(|_| look);
                    next = Some(look);
                }
                (
                    Step::Reduce {
                        action,
                        at,
                        before,
                        provisional: false,
                        ..
                    },
                    Step::Reduce {
                        action: other,
                        at: here,
                        before: other_before,
                        provisional: false,
                        ..
                    },
                ) if action == other && at == here => {
                    returned.stack = before;
                    kept.stack = other_before;
                }
                (
                    Step::Return { .. },
                    Step::Reduce {
                        at,
                        before,
                        provisional: false,
                        ..
                    },
                ) if next.is_some_and(|s| s.token.start >= at) => {
                    kept_reduced = true;
                    kept.stack = before;
                    kept.journal = b.parent;
                    continue;
                }
                (
                    Step::Return {
                        keep, span, popped, ..
                    },
                    Step::Shift {
                        look, extra: false, ..
                    },
                ) if next.is_some() => {
                    let Some(prior) = a.parent else { break };
                    work.require(pos, 1)?;
                    let Step::Skip {
                        look: skipped,
                        extra: false,
                        ..
                    } = self.arena.journal(prior).step
                    else {
                        break;
                    };
                    let boundary = self.arena.stack(returned.stack);
                    if look.token != skipped.token
                        || look.after != skipped.after
                        || look.token.start >= look.token.end
                        || !boundary.value.is_error_node
                        || boundary.value.flags & FLAG_EXTRA == 0
                        || boundary.value.span != span
                    {
                        break;
                    }
                    let mut preserves_enclosure = false;
                    let kept_new_error = if let (Some(previous), Some(caller)) =
                        (b.parent, self.arena.stack(kept.stack).parent)
                    {
                        work.require(pos, 1)?;
                        let node = self.arena.stack(caller);
                        if node.value.is_error_node && let Some(parent) = boundary.parent {
                            let opener = self.arena.stack(parent).value;
                            preserves_enclosure = opener.flags == 0
                                && opener.span.0 < opener.span.1
                                && node.value.span.0 <= opener.span.0
                                && opener.span.1 <= node.value.span.1
                                && self.is_paired_opener(opener.symbol);
                        }
                        matches!(
                            self.arena.journal(previous).step,
                            Step::Return { keep, span, .. } if node.height > keep
                                && node.value.is_error_node
                                && node.value.flags & FLAG_EXTRA != 0
                                && node.value.span == span
                        )
                    } else {
                        false
                    };
                    let caller = if popped != 0 {
                        CallerChange::Popped { kept_new_error }
                    } else if activation.is_some_and(|start| {
                        skipped.after.pos == start.token.start
                            && skipped.after.snapshot != start.after.snapshot
                    }) {
                        CallerChange::ReplayedActivation
                    } else {
                        CallerChange::Retained
                    };
                    return Ok(Some(SharedReturn {
                        caller,
                        preserves_enclosure: preserves_enclosure && kept_new_error,
                        coalesced: boundary.height <= keep,
                        kept_reduced,
                    }));
                }
                _ => break,
            }
            returned.journal = a.parent;
            kept.journal = b.parent;
        }
        Ok(None)
    }
}
