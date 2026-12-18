//! Shared session state, round invariants, and leaf helpers for `parse::recovery::session`.
//!
//! Layer 0 inside `session/` (zero dependencies on sibling `session/*` submodules).
//! Separates immutable/reentrant execution resources (`SessionEnv`) from mutable round
//! frontier state (`RoundState`) so borrows across `live`, `finished`, `cohort`, and
//! `machine`/`input` stay disjoint without cloning.

use super::super::facts::span_price;
use super::super::frontier::{Frontier, PastTag, SessionConfig, SessionStats};
use super::super::machine::{
    EofOwners, Head, HeadPhase, IslandId, JournalId, Machine, StackId, Step,
};
use crate::control::{Refusal, Work};
use crate::lexer::Token;
use crate::parse::deferred::{ClosedPrefix, ProbeCursor};
use crate::parse::input::Input;
use crate::table::StateId;
use crate::tree::FLAG_EXTRA;

pub(super) const ROUND_BASE_BUDGET: usize = 64;
pub(super) const MAX_NORMAL_STALLS: u8 = 4;
pub(super) const MAX_SKIP_STALLS: u8 = 2;
pub(super) const MAX_UNIT_CHAIN: usize = 32;
pub(super) const MAX_JOURNAL_WALK: usize = 64;
pub(super) const MAX_CONSECUTIVE_MISSING: usize = 8;

/// Execution resources and configuration shared across a recovery session.
/// Kept separate from [`RoundState`] so callers can pass `&mut env` while reading
/// slices or entries from `state.live` / `state.cohort`.
pub(super) struct SessionEnv<'r, 'm, 's, 'l, 'c, 'src> {
    pub(super) machine: &'r mut Machine<'m>,
    pub(super) input: &'r mut Input<'s, 'l, 'c>,
    pub(super) source: &'src [u8],
    pub(super) work: Work<'c>,
    pub(super) config: SessionConfig,
    pub(super) stats: SessionStats,
    pub(super) next_birth: u32,
}

impl SessionEnv<'_, '_, '_, '_, '_, '_> {
    pub(super) fn alloc_birth(&mut self) -> u32 {
        let id = self.next_birth;
        self.next_birth = self.next_birth.saturating_add(1);
        id
    }
}

/// Mutable frontier populations and cross-round completion state owned by one session.
pub(super) struct RoundState {
    pub(super) live: Vec<Frontier>,
    pub(super) finished: Option<(Frontier, bool)>,
    pub(super) session_closed: Option<ClosedPrefix>,
    pub(super) eof_reach: Option<u32>,
    pub(super) cohort: Vec<super::super::nominate::CohortPast>,
    /// Halted EOF forests (keyed by stack and journal) published through an equal-cost unit reduction.
    pub(super) eof_display: Vec<((StackId, Option<JournalId>), Head)>,
}

/// Entry parameters for stepping an `ErrorMode` frontier (either directly from the round
/// loop or immediately after expanding a `PausedAtError` frontier).
#[derive(Clone, Copy)]
pub(super) struct ErrorEntryConfig<'a> {
    pub(super) permits_pop: bool,
    pub(super) eof_owners: Option<&'a EofOwners>,
    pub(super) inserted_peer: Option<super::super::frontier::InsertedPeer>,
    pub(super) admission: (usize, usize),
    pub(super) outside_forked: bool,
}

pub(super) fn is_settled_phase(phase: HeadPhase) -> bool {
    matches!(phase, HeadPhase::Halted | HeadPhase::Finished { .. })
}

pub(super) fn is_inactive_phase(phase: HeadPhase) -> bool {
    matches!(
        phase,
        HeadPhase::PausedAtError | HeadPhase::Halted | HeadPhase::Finished { .. }
    )
}

pub(super) fn default_past_tag(frontier: &Frontier) -> PastTag {
    PastTag {
        owner: frontier.owner,
        origin: frontier.origin,
        is_twin: false,
        unowned_alias: false,
        floor_depth: 0,
    }
}

pub(super) fn build_pasts_slice(frontier: &Frontier, current_head: Head) -> Vec<Head> {
    if frontier.pasts.is_empty() {
        return vec![current_head];
    }
    frontier
        .pasts
        .iter()
        .map(|p| Head {
            cursor: current_head.cursor,
            look: current_head.look,
            phase: current_head.phase,
            ..*p
        })
        .collect()
}

pub(super) fn span_price_or_zero(
    source: &[u8],
    start: u32,
    end: u32,
    pos: u32,
    work: Work<'_>,
) -> Result<u32, Refusal> {
    match span_price(source, start, end, pos, work) {
        Some(price) => Ok(price),
        None => {
            work.require_checkpoint(pos as usize)?;
            Ok(0)
        }
    }
}

pub(super) fn is_crossed_layout(
    machine: &Machine<'_>,
    cursor: ProbeCursor,
    look: super::super::machine::Observation,
) -> bool {
    let scanner = &machine.language().scanner;
    look.token.start == look.token.end
        && look.after.snapshot != cursor.snapshot
        && scanner.layout_frame_boundary(look.token.symbol)
        && scanner.is_layout_continuation(look.token.symbol)
}

pub(super) fn top_non_extra_id(
    machine: &Machine<'_>,
    mut id: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<StackId>, Refusal> {
    while machine.arena.stack(id).value.flags & FLAG_EXTRA != 0 {
        work.require(pos as usize, 1)?;
        let Some(parent) = machine.arena.stack(id).parent else {
            return Ok(None);
        };
        id = parent;
    }
    Ok(Some(id))
}

pub(super) fn first_two_non_extra_states(
    machine: &Machine<'_>,
    start: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(StateId, StateId)>, Refusal> {
    let mut first = None;
    let mut scan = Some(start);
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(id);
        if node.value.flags & FLAG_EXTRA == 0 {
            if let Some(first_state) = first {
                return Ok(Some((first_state, node.value.state)));
            }
            first = Some(node.value.state);
        }
        scan = node.parent;
    }
    Ok(None)
}

pub(super) fn collect_leading_skips(
    machine: &Machine<'_>,
    start: Option<JournalId>,
    island_filter: Option<IslandId>,
    pos: u32,
    work: Work<'_>,
) -> Result<Vec<(Token, ProbeCursor, bool)>, Refusal> {
    let mut skips = Vec::new();
    let mut cur = start;
    for _ in 0..MAX_JOURNAL_WALK {
        let Some(jid) = cur else { break };
        work.require(pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        match node.step {
            Step::Skip {
                look: sk,
                island,
                extra,
            } if island_filter.is_none_or(|wanted| island == wanted) => {
                skips.push((sk.token, sk.after, extra));
                cur = node.parent;
            }
            _ => break,
        }
    }
    skips.reverse();
    Ok(skips)
}
