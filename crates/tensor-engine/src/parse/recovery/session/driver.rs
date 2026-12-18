//! Lockstep frontier round scheduler (`run` and `run_seeds`).
//!
//! Layer 5 inside `session/` (depends on `context`, `advance`, `error_step`, `observation`, `paused`).
//! Drives the round-by-round cohort capture, lockstep normal/error frontier advancement,
//! transitive frontier condensation, paused-at-error expansion, and termination/winner checks.

use super::super::dag;
use super::super::dag::budget::overflow_room;
use super::super::facts::MAX_STEP_LOOP;
use super::super::facts::TREE;
use super::super::frontier::{
    Frontier, FrontierSeed, IslandCrossings, Policy, SessionConfig, SessionResult, SessionStats,
};
use super::super::machine::{
    Head, HeadPhase, Machine, Operator, RecoveryOutcome, ReturnTarget, StackId,
};
use super::super::nominate::capture_cohort;
use super::super::trace::{self, RecoveryEvent};
use super::advance::advance_normal;
use super::context::{
    is_inactive_phase, is_settled_phase, ErrorEntryConfig, RoundState, SessionEnv,
    ROUND_BASE_BUDGET,
};
use super::error_step::step_error;
use super::observation::recovery_quote;
use super::paused::expand_first_paused;
use crate::control::{Phase, Refusal, Work};
use crate::lexer::Token;
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;

pub(in crate::parse::recovery) fn run(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    seed: Head,
    policy: Policy,
) -> Result<Option<SessionResult>, Refusal> {
    run_seeds(
        machine,
        input,
        source,
        vec![FrontierSeed {
            head: seed,
            owner: 0,
            origin: None,
        }],
        SessionConfig {
            policy,
            complete: false,
            separate_owners: false,
            linked_return: false,
        },
    )
}

pub(in crate::parse::recovery) fn run_seeds(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    mut seeds: Vec<FrontierSeed>,
    config: SessionConfig,
) -> Result<Option<SessionResult>, Refusal> {
    if seeds.is_empty() {
        return Ok(None);
    }
    let Policy::TransitiveProgress = config.policy;
    let work = Work::new(input.control(), Phase::Recover);
    let mut env = SessionEnv {
        machine,
        input,
        source,
        work,
        config,
        stats: SessionStats::default(),
        next_birth: 0,
    };

    let primary = seeds.remove(0);
    let Some(first_frontier) = build_initial_frontier(&mut env, primary, seeds)? else {
        return Ok(None);
    };
    let first_cursor = first_frontier.head.cursor;
    let mut state = RoundState {
        live: vec![first_frontier],
        finished: None,
        session_closed: None,
        eof_reach: None,
        cohort: Vec::new(),
        eof_display: Vec::new(),
    };
    let mut settled_owner: Option<usize> = None;
    let mut open_quote: Option<(StackId, Token)> = None;
    let mut last = first_cursor.pos;
    let mut target_cache: Vec<(super::super::machine::IslandId, Vec<ReturnTarget>)> = Vec::new();

    let rounds = (env.input.end_byte().saturating_sub(first_cursor.pos) as usize)
        .saturating_mul(2)
        .saturating_add(ROUND_BASE_BUDGET);
    for _round in 0..rounds {
        env.work.require(last as usize, state.live.len().max(1))?;
        env.stats.rounds += 1;
        capture_cohort(
            env.machine,
            env.input,
            env.source,
            &state.live,
            &state.finished,
            env.config.separate_owners,
            &mut state.cohort,
            &mut target_cache,
            env.work,
        )?;

        if !advance_round_frontiers(&mut env, &mut state, &mut last)? {
            env.input.invalidate_cohort();
            return Ok(None);
        }

        super::observation::retire_replayed_activation(env.machine, &mut state.live, env.work)?;
        let _ = dag::condense(
            env.machine,
            env.input,
            Some(env.source),
            env.work,
            &mut state.live,
            env.config.separate_owners,
            &mut settled_owner,
            &mut env.stats,
        )?;

        #[cfg(all(test, feature = "compiler"))]
        super::super::experiment::record_round(state.live.len());
        if expand_first_paused(&mut env, &mut state)? {
            env.input.invalidate_cohort();
            return Ok(None);
        }
        if let Some(reach) = state.eof_reach.take() {
            last = last.max(reach);
        }

        if should_stop_session(&state.live, &state.finished) {
            break;
        }
        if let Some(result) =
            try_sole_normal_winner(&env, &state, settled_owner, first_cursor, &mut open_quote)?
        {
            env.input.invalidate_cohort();
            return Ok(Some(result));
        }
    }

    env.input.invalidate_cohort();
    if let Some((ref fin, true)) = state.finished {
        env.work.require(fin.head.cursor.pos as usize, state.eof_display.len())?;
    }
    if let Some((ref fin, eof_halt)) = state.finished {
        trace::emit(|| RecoveryEvent::SessionWinner {
            pos: fin.head.cursor.pos,
            cost: fin.cost,
            eof_halt: Some(eof_halt),
            rounds: u32::try_from(env.stats.rounds).unwrap_or(u32::MAX),
            pops_emitted: env.stats.pops_emitted,
        });
    }
    let eof_display = state.eof_display;
    Ok(state.finished.map(|(fin, eof_halt)| SessionResult {
        winner: if eof_halt {
            eof_display
                .iter()
                .find(|&&(key, _)| key == (fin.head.stack, fin.head.journal))
                .map_or(fin.head, |&(_, shown)| shown)
        } else {
            fin.head
        },
        owner: fin.owner,
        cost: fin.cost,
        eof_halt: Some(eof_halt),
        closed: state.session_closed,
        selected: fin.origin.and_then(|o| o.closed),
        normal_path: fin.normal_path,
        stats: env.stats,
    }))
}

fn build_initial_frontier(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    primary: FrontierSeed,
    joined_seeds: Vec<FrontierSeed>,
) -> Result<Option<Frontier>, Refusal> {
    let first_head = if primary.head.look.is_none() {
        match env
            .machine
            .apply(env.input, primary.head, Operator::Observe)?
        {
            RecoveryOutcome::Continue(h) => h,
            _ => return Ok(None),
        }
    } else {
        primary.head
    };
    let birth = env.alloc_birth();
    Ok(Some(Frontier {
        head: first_head,
        owner: primary.owner,
        origin: primary.origin,
        cost: 0,
        nodes: 0,
        pops: 0,
        error_start: u32::MAX,
        stalls: 0,
        island_span: None,
        island_cost: 0,
        island_trees: 0,
        island_skips: 0,
        island_origin: primary.head.cursor,
        island_crossings: IslandCrossings::default(),
        alt: None,
        birth,
        pasts: Vec::new(),
        past_tags: Vec::new(),
        joined_seeds,
        normal_path: crate::parse::deferred::normal::Path::default(),
        halted_raw: None,
        public_leaf: None,
        contextual_end: (!env.config.complete)
            .then(|| env.input.contextual_end.take())
            .flatten(),
        swapped_at_merge: false,
        eof_substituted_skip: false,
        saved_errors: Vec::new(),
    }))
}

fn step_round_frontier(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    i: usize,
    last: &mut u32,
) -> Result<Option<bool>, Refusal> {
    match state.live[i].head.phase {
        HeadPhase::PausedAtError | HeadPhase::Halted | HeadPhase::Finished { .. } => {
            Ok(Some(false))
        }
        HeadPhase::ErrorMode(_) => {
            step_error(
                env,
                state,
                i,
                ErrorEntryConfig {
                    permits_pop: true,
                    eof_owners: None,
                    inserted_peer: None,
                    admission: (0, 0),
                    outside_forked: false,
                },
            )?;
            if let Some(reach) = state.eof_reach.take() {
                *last = (*last).max(reach);
            }
            if !env.input.repair_certain() {
                return Ok(None);
            }
            Ok(Some(!should_break_round_step(
                state.live[i].head.phase,
                state.live[i].head.cursor.pos,
                i,
                false,
                last,
            )))
        }
        HeadPhase::Normal | HeadPhase::InExtraFrame { .. } => {
            let prev_cursor = state.live[i].head.cursor;
            let (stopped, splits) = advance_normal(env, state, i, last)?;
            if !env.input.repair_certain() {
                return Ok(None);
            }
            for mut split in splits {
                if state.live.len() < overflow_room() {
                    split.birth = env.alloc_birth();
                    state.live.push(split);
                }
            }
            let pos = state.live[i].head.cursor.pos;
            let normal_done = stopped || pos >= *last || prev_cursor.pos == pos;
            Ok(Some(!should_break_round_step(
                state.live[i].head.phase,
                pos,
                i,
                normal_done,
                last,
            )))
        }
    }
}

/// Reference lockstep catch-up (`recover_versions.rs:846-882`): `live[0]` advances past
/// `last`, trailing frontiers (both Normal and `ErrorMode`) catch up to `last`, and
/// frontiers spawned within the round also run before `condense`.
fn advance_round_frontiers(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    last: &mut u32,
) -> Result<bool, Refusal> {
    let caught_up_to_last = env.config.separate_owners
        && state.live.len() >= 2
        && matches!(state.live[0].head.phase, HeadPhase::Normal)
        && state.live[0].head.cursor.pos < *last
        && state.live.iter().any(|f| f.owner != state.live[0].owner);
    let mut hold_at_last = false;
    let mut i = 0;
    while i < state.live.len() {
        if i > 0
            && hold_at_last
            && matches!(state.live[i].head.phase, HeadPhase::Normal)
            && state.live[i].head.cursor.pos >= *last
        {
            i += 1;
            continue;
        }
        for _ in 0..MAX_STEP_LOOP {
            env.work.require(*last as usize, 1)?;
            let Some(keep_stepping) = step_round_frontier(env, state, i, last)? else {
                return Ok(false);
            };
            if !keep_stepping {
                break;
            }
        }
        if i == 0 {
            hold_at_last = caught_up_to_last
                && matches!(state.live[0].head.phase, HeadPhase::Normal)
                && state.live[0].head.cursor.pos == *last;
        }
        i += 1;
    }
    Ok(true)
}

fn should_break_round_step(
    phase: HeadPhase,
    pos: u32,
    index: usize,
    normal_done: bool,
    last: &mut u32,
) -> bool {
    if is_inactive_phase(phase) {
        return true;
    }
    if matches!(phase, HeadPhase::ErrorMode(_)) {
        if pos > *last || (index > 0 && pos == *last) {
            *last = (*last).max(pos);
            return true;
        }
        return false;
    }
    normal_done
}

fn should_stop_session(live: &[Frontier], finished: &Option<(Frontier, bool)>) -> bool {
    if live.iter().all(|f| is_settled_phase(f.head.phase)) {
        return true;
    }
    let min_live_cost = live
        .iter()
        .filter(|f| !is_settled_phase(f.head.phase))
        .map(Frontier::effective_cost)
        .min()
        .unwrap_or(u32::MAX);
    finished.as_ref().is_some_and(|(fin, fin_halt)| {
        fin.cost < min_live_cost && !(*fin_halt && fin.cost.saturating_add(TREE) >= min_live_cost)
    })
}

fn try_sole_normal_winner(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &RoundState,
    settled_owner: Option<usize>,
    first_cursor: ProbeCursor,
    open_quote: &mut Option<(StackId, Token)>,
) -> Result<Option<SessionResult>, Refusal> {
    let [only] = state.live.as_slice() else {
        return Ok(None);
    };
    if (env.config.complete && settled_owner != Some(only.owner))
        || state.finished.is_some()
        || !matches!(only.head.phase, HeadPhase::Normal)
        || only.head.in_extra()
        || only.head.look.is_some()
        || only.alt.is_some()
        || only.head.journal.is_none()
        || only.head.cursor == first_cursor
    {
        return Ok(None);
    }
    *open_quote = recovery_quote(env.machine, only.head, *open_quote, env.work)?;
    if open_quote.is_some() {
        return Ok(None);
    }
    trace::emit(|| RecoveryEvent::SessionWinner {
        pos: only.head.cursor.pos,
        cost: only.cost,
        eof_halt: None,
        rounds: u32::try_from(env.stats.rounds).unwrap_or(u32::MAX),
        pops_emitted: env.stats.pops_emitted,
    });
    Ok(Some(SessionResult {
        winner: only.head,
        owner: only.owner,
        cost: only.cost,
        eof_halt: None,
        closed: state.session_closed,
        selected: only.origin.and_then(|o| o.closed),
        normal_path: only.normal_path.clone(),
        stats: env.stats,
    }))
}
