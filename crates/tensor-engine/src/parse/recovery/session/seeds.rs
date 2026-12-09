//! Deferred-conflict entry points (`rejected` and `rejected_joined`) and arena seeding.
//!
//! Layer 6 inside `session/` (depends on `plans`, `driver`).
//! Seeds single-owner or multi-owner stacks into a shared `RecoveryArena`, resolves the
//! failed observation, invokes `driver::run_seeds`, and packages either a `RepairWitness`
//! or a self-contained `PreparedPlan`.

use super::super::facts::{
    MAX_OWNERS, MISSING, MissingEffect, RECOVERY_COST, State, shared_shift_suffix_states,
};
use super::super::frontier::{FrontierSeed, OriginSpan, Policy, SessionConfig};
use super::super::machine::{
    Head, HeadPhase, JournalId, Machine, Observation, StackId, StackValue, Step, extract_steps,
};
use super::driver::run_seeds;
use super::plans::PreparedPlan;
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, Language};
use crate::parse::deferred::{ProbeCursor, ProbeToken, RepairWitness};
use crate::parse::input::Input;
use crate::states::PublicState;
use crate::table::StateId;
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR};

fn resolve_seed_observation(
    input: &mut Input<'_, '_, '_>,
    top_value: StackValue,
    start: ProbeCursor,
    look_token: Option<ProbeToken>,
) -> Option<Option<Observation>> {
    if let Some(probe) = look_token {
        let obs = input
            .seed_probe_observation(top_value.state, start, probe, top_value.public)
            .ok()??;
        return Some(Some(obs));
    }
    if let Some(obs) = input
        .symbolic_observation(
            top_value.state,
            start,
            Some(top_value.symbol),
            top_value.public,
            true,
        )
        .ok()?
    {
        return Some(Some(obs));
    }
    let skipped = input.separator_end(start.pos);
    if skipped >= input.end_byte() || input.scanner_owns_recovery() {
        let at = if skipped >= input.end_byte() {
            input.end_byte()
        } else {
            start.pos
        };
        let obs = input
            .seed_probe_observation(
                top_value.state,
                start,
                ProbeToken {
                    token: crate::lexer::Token {
                        symbol: END,
                        start: at,
                        end: at,
                    },
                    after: ProbeCursor { pos: at, ..start },
                    extras: 0,
                },
                top_value.public,
            )
            .ok()??;
        return Some(Some(obs));
    }
    Some(None)
}

fn extract_leaf_body_closer(
    machine: &Machine<'_>,
    journal: Option<JournalId>,
    start: ProbeCursor,
    work: Work<'_>,
) -> Option<MissingEffect> {
    let mut found: Option<MissingEffect> = None;
    let mut count = 0usize;
    let mut cur = journal;
    while let Some(jid) = cur {
        work.tick(start.pos as usize)?;
        let node = machine.arena.journal(jid);
        if let Step::Missing {
            symbol,
            source,
            target,
            from,
            after,
            leaf_body,
            ..
        } = node.step
        {
            count += 1;
            if leaf_body {
                found = Some(MissingEffect {
                    leaf_body_closer: true,
                    symbol,
                    target,
                    after,
                    source,
                    from,
                });
            }
        }
        cur = node.parent;
    }
    (count == 1).then_some(found).flatten()
}

/// Private complete-cost witness for a single rejected deferred reading (`complete = true`).
/// Never touches `Builder`; returns `None` on refusal or inadmissible seed.
pub(in crate::parse) fn rejected(
    language: &Language,
    source: &[u8],
    states: Vec<State>,
    prefix: usize,
    start: ProbeCursor,
    look_token: Option<ProbeToken>,
    input: &mut Input<'_, '_, '_>,
) -> Option<RepairWitness> {
    if states.first()?.state != language.table.start {
        return None;
    }
    let work = Work::new(input.control(), Phase::Recover);
    let origin = OriginSpan::from_prefix(&states, prefix);
    let (mut machine, mut head) = seed_machine_from_states(language, work, &states, start, 0).ok()?;
    let top_value = machine.arena.stack(head.stack).value;
    head.look = resolve_seed_observation(input, top_value, start, look_token)?;
    head.phase = HeadPhase::PausedAtError;
    let seed = FrontierSeed {
        head,
        owner: 0,
        origin,
    };
    let result = run_seeds(
        &mut machine,
        input,
        source,
        vec![seed],
        SessionConfig {
            policy: Policy::TransitiveProgress,
            complete: true,
            separate_owners: false,
            linked_return: false,
        },
    )
    .ok()??;
    let eof = result.eof_halt?;
    let leaf_body_closer = if !eof
        && head.look.is_some_and(|l| l.at_end())
        && result.cost == RECOVERY_COST.saturating_add(MISSING)
    {
        extract_leaf_body_closer(&machine, result.winner.journal, start, work)
    } else {
        None
    };
    Some(RepairWitness {
        eof,
        cost: result.cost,
        leaf_body_closer,
        dynamic: result.winner.dynamic,
        closed: result.closed,
        selected: result.selected,
    })
}

/// Multi-owner rejected-frontier session (`Session::from_deferred`): seeds all competing
/// deferred readings into ONE persistent `RecoveryArena` sharing common stack prefixes,
/// selects the winning owner, and returns a self-contained `PreparedPlan` for replay.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse) fn rejected_joined(
    language: &Language,
    source: &[u8],
    states: &[(Vec<State>, i64)],
    start: ProbeCursor,
    look: Option<ProbeToken>,
    input: &mut Input<'_, '_, '_>,
    displaced_owner: bool,
) -> Option<PreparedPlan> {
    if states.len() < 2
        || states.len() > MAX_OWNERS
        || states
            .iter()
            .any(|(s, _)| s.first().is_none_or(|slot| slot.state != language.table.start))
    {
        return None;
    }
    let work = Work::new(input.control(), Phase::Recover);
    let (first_states, first_score) = states.first()?;
    let first_dyn = i32::try_from(*first_score).ok()?;
    let (mut machine, mut first_head) =
        seed_machine_from_states(language, work, first_states, start, first_dyn).ok()?;

    let first_top = machine.arena.stack(first_head.stack).value;
    let initial_obs = resolve_seed_observation(input, first_top, start, look)??;
    first_head.look = Some(initial_obs);
    first_head.phase = HeadPhase::PausedAtError;
    if let Some((at, tok, after, width)) = input.repair_width
        && (at, tok, after) == (start, initial_obs.token, initial_obs.after)
    {
        machine.record_cohort_width(at, tok, after, width);
    }

    let origin = displaced_owner
        .then(|| OriginSpan::disputed(states))
        .flatten();
    let mut seeds = Vec::with_capacity(states.len());
    seeds.push(FrontierSeed {
        head: first_head,
        owner: 0,
        origin,
    });

    for (owner, (owner_states, score)) in states.iter().enumerate().skip(1) {
        let dyn_score = i32::try_from(*score).ok()?;
        let mut head =
            push_owner_stack(&mut machine, language, owner_states, start, dyn_score).ok()?;
        head.look = Some(initial_obs);
        head.phase = HeadPhase::PausedAtError;
        seeds.push(FrontierSeed {
            head,
            owner,
            origin,
        });
    }

    let mut linked_return = displaced_owner
        && shared_shift_suffix_states(language, states, &mut |n| {
            input.charge(Phase::Recover, start.pos, n)
        });
    if linked_return && initial_obs.token.start > start.pos {
        linked_return = input.common_padding(
            start,
            initial_obs.token.start,
            states
                .iter()
                .flat_map(|(path, _)| path.iter().rev().take(6).map(|s| s.state)),
        )?;
    }
    let result = run_seeds(
        &mut machine,
        input,
        source,
        seeds,
        SessionConfig {
            policy: Policy::TransitiveProgress,
            complete: true,
            separate_owners: displaced_owner,
            linked_return,
        },
    )
    .ok()??;

    let (root_states, initial_score) = states.get(result.owner)?;
    let score = i64::from(result.winner.dynamic) - *initial_score;
    let steps = extract_steps(&machine, result.winner, work).ok()?;
    let final_states = machine.stack_to_states(result.winner).ok()?;
    let skips_only_failed_token = initial_obs.token.end > initial_obs.token.start
        && matches!(
            steps.as_slice(),
            [Step::Skip { look: skipped, .. }, Step::Return { popped: 0, .. }, ..]
                if skipped.token == initial_obs.token
        );
    let final_end = if result.eof_halt == Some(true) {
        input.end_byte()
    } else {
        result
            .winner
            .look
            .map_or(result.winner.cursor.pos, |l| l.token.end)
            .max(result.winner.cursor.pos)
    };

    Some(PreparedPlan {
        states: root_states.clone(),
        owner: result.owner,
        score,
        cursor: start,
        token: initial_obs.token,
        after: initial_obs.after,
        steps,
        final_cursor: result.winner.cursor,
        final_end,
        eof_halt: result.eof_halt,
        normal_path: result.normal_path,
        cost: result.cost,
        skips_only_failed_token,
        final_states,
    })
}

fn state_to_value(s: State, public: PublicState) -> StackValue {
    let mut flags = 0u8;
    if s.extra {
        flags |= FLAG_EXTRA;
    }
    if s.has_error {
        flags |= FLAG_HAS_ERROR;
    }
    StackValue {
        state: s.state,
        public,
        symbol: s.symbol,
        span: (s.start, s.end),
        flags,
        visible_weight: s.cost,
        contained_err: s.has_error,
        err_cost: 0,
        is_error_node: false,
        empty_end: s.empty_end,
    }
}

fn base_stack_value(base_state: StateId, public: PublicState) -> StackValue {
    StackValue::base(base_state, public, 0)
}

fn push_state_slots(
    machine: &mut Machine<'_>,
    language: &Language,
    mut stack: StackId,
    mut public: PublicState,
    states: &[State],
    cursor_pos: Option<u32>,
    work: Option<Work<'_>>,
) -> Result<StackId, Refusal> {
    for &slot in states {
        if let (Some(w), Some(pos)) = (work, cursor_pos) {
            w.require(pos as usize, 1)?;
        }
        if !slot.extra {
            public = language.public_states.transition(public, slot.symbol);
        }
        stack = machine
            .arena
            .push_stack(Some(stack), state_to_value(slot, public))?;
    }
    Ok(stack)
}

fn seed_machine_from_states<'a>(
    language: &'a Language,
    work: Work<'a>,
    states: &[State],
    cursor: ProbeCursor,
    dynamic: i32,
) -> Result<(Machine<'a>, Head), Refusal> {
    let base_state = states[0].state;
    let public = language.public_states.origin(base_state);
    let base = base_stack_value(base_state, public);
    let (mut machine, mut head) = Machine::seed(language, work, cursor, base)?;
    head.stack = push_state_slots(
        &mut machine,
        language,
        head.stack,
        public,
        &states[1..],
        Some(cursor.pos),
        Some(work),
    )?;
    head.dynamic = dynamic;
    Ok((machine, head))
}

fn push_owner_stack(
    machine: &mut Machine<'_>,
    language: &Language,
    states: &[State],
    cursor: ProbeCursor,
    dynamic: i32,
) -> Result<Head, Refusal> {
    let base_state = states[0].state;
    let public = language.public_states.origin(base_state);
    let base = base_stack_value(base_state, public);
    let root = machine.arena.push_stack(None, base)?;
    let stack = push_state_slots(
        machine,
        language,
        root,
        public,
        &states[1..],
        None,
        None,
    )?;
    Ok(Head {
        cursor,
        journal: None,
        stack,
        phase: HeadPhase::PausedAtError,
        look: None,
        dynamic,
        frame: None,
    })
}
