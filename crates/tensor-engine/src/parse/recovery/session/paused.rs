//! Paused-at-error frontier expansion, missing-token nomination, and prepared-plan shortcut.
//!
//! Layer 4 inside `session/` (depends on `context`, `error_step`, `plans`).
//! Retires trailing paused peers, checks for a matching finished `PreparedPlan`,
//! forks dissolved outside copies for `InExtraFrame` pauses, expands potential-reduction
//! pasts, nominates at most one `InsertMissing` peer, transitions to `ErrorMode`, and
//! runs the immediate initial `step_error`.

use super::super::dag::budget::pasts_cap;
use super::super::eof::{
    bind_completed_pasts, complete_word_before_eof_literal, count_eof_missing_copies,
    insertion_versions, journal_reduce_actions,
};
use super::super::facts::{RECOVERY_COST, STEPS, VERSION_INDEX_CAP};
use super::super::frontier::{
    Frontier, FrontierSeed, InsertedPeer, IslandCrossings, PastTag, SessionConfig,
    prefer_unfinished_eof_twin, prefers_twin_over_primary,
};
use super::super::machine::{
    EofOwners, Extra, Head, HeadPhase, Machine, Observation, Operator, RecoveryOutcome, StackId,
    Step, complete_before_list_separator,
};
use super::super::nominate::{
    MissingCandidate, emit_missing_frontier, expand_potential_pasts, nominate_missing,
    prepare_boundary, retain_completed_group_return, retry_missing_after_empty_answer,
    try_twin_missing,
};
use super::context::{
    ErrorEntryConfig, MAX_CONSECUTIVE_MISSING, MAX_UNIT_CHAIN, RoundState, SessionEnv,
    default_past_tag, is_inactive_phase, top_non_extra_id,
};
use super::error_step::step_error;
use super::plans::PreparedPlan;
use crate::control::{Refusal, Work};
use crate::language::{Language, SymbolId, SymbolRole};
use crate::parse::deferred::version_law::MAX_VERSIONS;
use crate::parse::input::Input;
use crate::table::{Action, StateId};

#[derive(Clone, Copy, Default)]
struct RetiredPauses {
    count: usize,
    layout_prefix: Option<StackId>,
}

struct CollectedPausedPasts {
    pasts: Vec<Head>,
    past_tags: Vec<PastTag>,
    eof_roots: Vec<(Head, usize)>,
    primary_pasts_len: usize,
    twin_pasts_start: Option<usize>,
}

struct MidstreamPrep {
    ins_heads: Option<Vec<Head>>,
    prefixes: Vec<Vec<Action>>,
}

/// Snapshot of the paused frontier being expanded into `ErrorMode` and optional `MISSING` peer.
struct PausedEntry {
    index: usize,
    retired_paused: RetiredPauses,
    paused: Frontier,
    primary_root: Head,
    saved_twin: Option<Box<Frontier>>,
    at_end: bool,
    stored_now: usize,
}

struct ProjectedLeafSpec<'a> {
    action: Action,
    wrappers: &'a [Action],
    required: usize,
    caller: StateId,
    leaf_depth: usize,
    leaf_parent: Option<StackId>,
    subject_span: (u32, u32),
}

/// Expand the earliest `PausedAtError` frontier in `state.live` after retiring trailing peers.
/// Returns `Ok(true)` if missing-token nomination aborted the session.
pub(super) fn expand_first_paused(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
) -> Result<bool, Refusal> {
    let end_byte = env.input.end_byte();
    let has_eof_sub = state.live.iter().any(|f| f.eof_substituted_skip);
    let mut seen_unpaused_pre_eof = false;
    let mut seen_unpaused_at_eof = false;
    let mut i = 0;
    while i < state.live.len() {
        env.work.require(state.live[i].head.cursor.pos as usize, 1)?;
        if !matches!(state.live[i].head.phase, HeadPhase::PausedAtError) {
            if !has_eof_sub || state.live[i].head.cursor.pos < end_byte {
                seen_unpaused_pre_eof = true;
            } else {
                seen_unpaused_at_eof = true;
            }
            i += 1;
            continue;
        }
        if seen_unpaused_pre_eof
            || (seen_unpaused_at_eof && state.live[i].head.cursor.pos >= end_byte)
        {
            state.live.remove(i);
            env.stats.paused_retired += 1;
            continue;
        }
        env.input.invalidate_cohort();
        let retired_paused = retire_trailing_paused(env, &mut state.live, i, has_eof_sub)?;
        if try_finish_prepared(env, state, i)? {
            return Ok(false);
        }
        // Repair may resume either inside a nonterminal extra frame or in its caller
        // (`recover_versions_entry.rs:235-245`): fork a dissolved outside copy and expand it first.
        let mut outside_forked = false;
        if state.live[i].head.in_extra()
            && let RecoveryOutcome::Continue(mut dissolved) =
                env.machine
                    .apply(env.input, state.live[i].head, Operator::Extra(Extra::Dissolve))?
        {
            dissolved.phase = HeadPhase::PausedAtError;
            dissolved.look = state.live[i].head.look;
            let mut outside = state.live[i].clone();
            outside.head = dissolved;
            outside.alt = None;
            outside.saved_errors.clear();
            outside.birth = env.alloc_birth();
            let out_idx = state.live.len();
            state.live.push(outside);
            if expand_single_paused(env, state, out_idx, retired_paused, false)? {
                return Ok(true);
            }
            outside_forked = true;
        }
        return expand_single_paused(env, state, i, retired_paused, outside_forked);
    }
    Ok(false)
}

fn expand_single_paused(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    i: usize,
    retired_paused: RetiredPauses,
    outside_forked: bool,
) -> Result<bool, Refusal> {
    let mut paused = state.live[i].clone();
    let mut joined_seeds = std::mem::take(&mut state.live[i].joined_seeds);
    let saved_twin = state.live[i].alt.take();
    let at_end = paused.head.look.is_some_and(|l| l.at_end());
    let twin_seed_index = admit_twin_seed(
        env.machine,
        &paused,
        saved_twin.as_deref(),
        env.config,
        &mut joined_seeds,
    );
    prepare_boundary(env.machine, env.input, &mut paused.head, env.work)?;
    state.live[i].head = paused.head;

    // 1. Expand bounded potential-reduction pasts once on error entry. Mid-stream
    //    `insertion_versions` runs first so a `shiftless_fork` shares its exact prefix
    //    chains with both `nominate_missing` and `expand_potential_pasts`
    //    (`recover_versions_entry.rs:647-656`).
    let mut primary_root = paused.head;
    if at_end {
        let _ =
            complete_word_before_eof_literal(env.machine, env.input, env.work, &mut primary_root)?;
    } else {
        complete_before_list_separator(env.machine, env.input, &mut primary_root, env.work)?;
    }
    let stored_now = state.live.len();
    let mut midstream = if !at_end {
        prepare_midstream_insertions(env.machine, primary_root, stored_now, env.work)?
    } else {
        MidstreamPrep {
            ins_heads: None,
            prefixes: Vec::new(),
        }
    };
    let mut entry = PausedEntry {
        index: i,
        retired_paused,
        paused,
        primary_root,
        saved_twin,
        at_end,
        stored_now,
    };
    let collected = collect_paused_pasts(
        env,
        &entry,
        joined_seeds,
        twin_seed_index,
        &mut midstream,
        state.live.len(),
    )?;

    // 2. Nominate at most ONE viable InsertMissing across pasts in table SymbolId order.
    let (missing_choice, aborted) = select_missing_candidate(
        env,
        &entry,
        midstream.ins_heads.as_deref(),
        &collected,
        state.live.len(),
    )?;
    if aborted {
        return Ok(true);
    }

    let (permits_pop, missing_eof_owners, inserted_peer, inserted_count) =
        transition_paused_to_error_mode(env, state, &mut entry, collected, missing_choice)?;

    // 4. Immediately run the initial error step on the failed lookahead WITHOUT
    //    bumping round_pos so MISSING and Return frontiers step in lockstep next round.
    step_error(
        env,
        state,
        i,
        ErrorEntryConfig {
            permits_pop,
            eof_owners: missing_eof_owners.as_ref(),
            inserted_peer,
            admission: (entry.retired_paused.count, inserted_count),
            outside_forked,
        },
    )?;
    Ok(false)
}

/// Admit a different-owner merged twin only when `linked_return` or a reduced return
/// links the two owners (`recover_versions_entry.rs:387-414`).
fn admit_twin_seed(
    machine: &Machine<'_>,
    paused: &Frontier,
    saved_twin: Option<&Frontier>,
    config: SessionConfig,
    joined_seeds: &mut Vec<FrontierSeed>,
) -> Option<usize> {
    let twin = saved_twin?;
    let paused_state = paused.state(machine);
    let at_end = paused.head.look.is_some_and(|lk| lk.at_end());
    let returned_head = config.separate_owners
        && paused
            .head
            .look
            .is_some_and(|lk| lk.token.end > lk.token.start && paused_state != lk.receiver)
        && paused
            .head
            .journal
            .is_some_and(|jid| matches!(machine.arena.journal(jid).step, Step::Reduce { .. }));
    let allowed = !config.separate_owners
        || twin.owner == paused.owner
        || ((config.linked_return || returned_head || at_end)
            && twin.cost == paused.cost
            && twin.head.cursor == paused.head.cursor
            && twin.state(machine) == paused_state
            && !matches!(twin.head.phase, HeadPhase::ErrorMode(_))
            && twin.head.frame == paused.head.frame);
    if !allowed || joined_seeds.iter().any(|s| s.owner == twin.owner) {
        return None;
    }
    let idx = joined_seeds.len();
    joined_seeds.push(FrontierSeed {
        head: twin.head,
        owner: twin.owner,
        origin: twin.origin,
    });
    Some(idx)
}

fn prepare_midstream_insertions(
    machine: &mut Machine<'_>,
    primary_root: Head,
    stored_now: usize,
    work: Work<'_>,
) -> Result<MidstreamPrep, Refusal> {
    let mut ins_versions = insertion_versions(machine, primary_root, stored_now, false, work)?;
    let root_st = machine.arena.stack(primary_root.stack).value.state;
    let shiftless_fork =
        !machine.summary(root_st)?.can_shift() && machine.potential_reductions(root_st)?.len() > 1;
    let prefixes = if shiftless_fork {
        ins_versions.iter().map(|(_, chain)| chain.clone()).collect()
    } else {
        Vec::new()
    };
    let mut distinct_heads: Vec<StateId> = Vec::new();
    for &(h, _) in &ins_versions {
        let st = machine.arena.stack(h.stack).value.state;
        if !distinct_heads.contains(&st) {
            distinct_heads.push(st);
        }
    }
    let mut slots = stored_now.saturating_add(distinct_heads.len());
    if slots > VERSION_INDEX_CAP && distinct_heads.len() == ins_versions.len() && !shiftless_fork {
        let language = machine.language();
        let mut folded = 0;
        let mut repeat = None;
        let mut projected = 0;
        for ((head, prefix), (_, next)) in ins_versions.iter().zip(ins_versions.iter().skip(1)) {
            work.require(
                primary_root.cursor.pos as usize,
                prefix.len().saturating_add(1),
            )?;
            let state = machine.arena.stack(head.stack).value.state;
            let reductions = machine.potential_reductions(state)?;
            if reductions.len() != 1 || next.strip_prefix(prefix.as_slice()) != Some(reductions) {
                folded = 0;
                break;
            }
            let summary = machine.summary(state)?;
            let only_extra = summary.has_extra && summary.single_reduction == Some(reductions[0]);
            if only_extra && (projected != 0 || prefix.len() == folded)
                && crate::parse::actions::transparent_unit(language, reductions[0])
            {
                folded += 1;
            }
            if prefix.len() == projected
                && let Action::Reduce {
                    production,
                    child_count,
                } = reductions[0]
            {
                let rule = &language.productions[production as usize];
                let forms_item = prefix.is_empty()
                    && summary.has_shift
                    && child_count == 1
                    && language
                        .symbol(rule.lhs)
                        .is_some_and(|s| s.role == SymbolRole::Auxiliary);
                let joins_items = only_extra
                    && repeat == Some(rule.lhs)
                    && child_count == 2
                    && rule.rhs.as_ref() == [rule.lhs, rule.lhs];
                if rule.dynamic_precedence == 0 && (forms_item || joins_items) {
                    repeat = Some(rule.lhs);
                    projected += 1;
                }
            }
        }
        slots -= folded;
        let room = VERSION_INDEX_CAP.saturating_sub(stored_now) + projected;
        ins_versions.truncate(room);
        if ins_versions.len() == room
            && let Some((last, _)) = ins_versions.last()
            && !machine.state_reaches_end(machine.arena.stack(last.stack).value.state)
        {
            ins_versions.pop();
        }
    }
    let ins_heads = if slots <= VERSION_INDEX_CAP {
        ins_versions.into_iter().map(|(h, _)| h).collect()
    } else {
        Vec::new()
    };
    Ok(MidstreamPrep {
        ins_heads: Some(ins_heads),
        prefixes,
    })
}

fn collect_paused_pasts(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    entry: &PausedEntry,
    joined_seeds: Vec<FrontierSeed>,
    twin_seed_index: Option<usize>,
    midstream: &mut MidstreamPrep,
    live_len: usize,
) -> Result<CollectedPausedPasts, Refusal> {
    let mut eof_roots = vec![(entry.primary_root, 0usize)];
    let past_limit = pasts_cap();
    let primary_pasts_raw = expand_potential_pasts(
        env.machine,
        env.input,
        env.work,
        entry.primary_root,
        past_limit,
        entry.at_end,
        entry.stored_now,
        &midstream.prefixes,
        entry.paused.origin,
        entry.paused.cost,
    )?;
    let mut pasts: Vec<Head> = primary_pasts_raw.iter().map(|&(h, _, _, _)| h).collect();
    let primary_tag = default_past_tag(&entry.paused);
    let mut past_tags: Vec<PastTag> = primary_pasts_raw
        .iter()
        .map(|&(_, unowned_alias, floor_depth, origin)| PastTag {
            origin,
            unowned_alias,
            floor_depth,
            ..primary_tag
        })
        .collect();
    let primary_pasts_len = pasts.len();
    if let Some(twin) = entry.saved_twin.as_deref() {
        bind_completed_pasts(env.machine, &entry.paused, twin, &mut pasts, env.work)?;
        if let Some(ins_heads) = midstream.ins_heads.as_mut() {
            bind_completed_pasts(env.machine, &entry.paused, twin, ins_heads, env.work)?;
        }
    }
    let per_peer = if joined_seeds.is_empty() {
        0
    } else {
        (past_limit / (joined_seeds.len() + 1)).max(4)
    };
    let mut twin_pasts_start: Option<usize> = None;
    for (seed_idx, peer) in joined_seeds.into_iter().enumerate() {
        env.work.require(entry.paused.head.cursor.pos as usize, 1)?;
        let mut peer_head = peer.head;
        peer_head.look = entry.paused.head.look;
        if entry.at_end {
            let _ = complete_word_before_eof_literal(
                env.machine,
                env.input,
                env.work,
                &mut peer_head,
            )?;
        }
        let start_idx = pasts.len();
        if twin_seed_index == Some(seed_idx) {
            twin_pasts_start = Some(start_idx);
        }
        eof_roots.push((peer_head, start_idx));
        let peer_pasts = expand_potential_pasts(
            env.machine,
            env.input,
            env.work,
            peer_head,
            per_peer,
            entry.at_end,
            entry.stored_now,
            &[],
            peer.origin,
            entry.paused.cost,
        )?;
        let tag = PastTag {
            owner: peer.owner,
            origin: peer.origin,
            is_twin: !env.config.separate_owners || peer.owner == entry.paused.owner,
            unowned_alias: false,
            floor_depth: 0,
        };
        for (ph, unowned_alias, floor_depth, origin) in peer_pasts {
            pasts.push(ph);
            past_tags.push(PastTag {
                origin,
                unowned_alias,
                floor_depth,
                ..tag
            });
        }
    }
    if !env.config.separate_owners {
        let room = (MAX_VERSIONS + 2)
            .saturating_sub(live_len.saturating_sub(1))
            .max(1);
        if pasts.len() > room {
            if let Some(lk) = entry.paused.head.look {
                retain_completed_group_return(
                    env.machine,
                    env.input,
                    entry.primary_root.journal,
                    &mut pasts,
                    &mut past_tags,
                    lk,
                    room,
                    env.work,
                )?;
            }
            pasts.truncate(room);
            past_tags.truncate(room);
        }
    }
    Ok(CollectedPausedPasts {
        pasts,
        past_tags,
        eof_roots,
        primary_pasts_len,
        twin_pasts_start,
    })
}

/// Guard against runaway multi-missing cascades at the same EOF cursor
/// (`recover_versions_entry.rs:597-623`: allow multi-closer nesting such as
/// `}, ;, }, }` while potential copies still fit within `MAX_VERSIONS`).
fn select_missing_candidate(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    entry: &PausedEntry,
    midstream_ins_heads: Option<&[Head]>,
    collected: &CollectedPausedPasts,
    live_len: usize,
) -> Result<(Option<(MissingCandidate, bool)>, bool), Refusal> {
    let (recent_missing_count, recent_missing_sym) = if entry.at_end {
        env.machine
            .consecutive_missing_at(entry.paused.head, env.work)?
    } else {
        (0, None)
    };
    let allow_missing = if recent_missing_count >= MAX_CONSECUTIVE_MISSING {
        false
    } else if recent_missing_count >= 1 {
        let copies = insertion_versions(
            env.machine,
            entry.primary_root,
            entry.stored_now,
            false,
            env.work,
        )?
        .len();
        live_len.saturating_sub(1).saturating_add(copies) < MAX_VERSIONS
    } else {
        true
    };
    if !allow_missing {
        return Ok((None, false));
    }
    let mut aborted = false;
    let pasts = &collected.pasts;
    let first = if let Some(ins_heads) = midstream_ins_heads {
        let primary = if ins_heads.is_empty() {
            None
        } else {
            nominate_missing(
                env.machine,
                env.input,
                env.work,
                entry.primary_root,
                ins_heads,
                &collected.eof_roots,
                None,
                entry.stored_now,
                &mut aborted,
            )?
        };
        if primary.is_none() && !aborted && collected.primary_pasts_len < pasts.len() {
            nominate_missing(
                env.machine,
                env.input,
                env.work,
                entry.primary_root,
                &pasts[collected.primary_pasts_len..],
                &collected.eof_roots,
                None,
                entry.stored_now,
                &mut aborted,
            )?
            .map(|mut c| {
                c.past_idx += collected.primary_pasts_len;
                c
            })
        } else {
            primary
        }
    } else {
        nominate_missing(
            env.machine,
            env.input,
            env.work,
            entry.primary_root,
            pasts,
            &collected.eof_roots,
            recent_missing_sym,
            entry.stored_now,
            &mut aborted,
        )?
    };
    let selected = if first.is_none() && !entry.at_end && !aborted {
        retry_missing_after_empty_answer(
            env.machine,
            env.input,
            env.work,
            entry.primary_root,
            entry.stored_now,
        )?
    } else {
        first
    };
    if aborted {
        return Ok((None, true));
    }
    let Some(selected) = selected else {
        return Ok((None, false));
    };
    if !entry.at_end
        && selected.past_idx < collected.primary_pasts_len
        && let Some(twin) = entry.saved_twin.as_deref()
        && let Some(peer_cand) = try_twin_missing(
            env.machine,
            env.input,
            env.work,
            &entry.paused,
            twin,
            &selected,
            env.config.separate_owners,
            entry.stored_now,
        )?
    {
        return Ok((Some((peer_cand, true)), false));
    }
    Ok((Some((selected, false)), false))
}

fn emit_missing_peer_for_paused(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    entry: &PausedEntry,
    missing: MissingCandidate,
    from_predecessor: bool,
    primary_pasts_len: usize,
) -> Result<(bool, Option<EofOwners>, Option<InsertedPeer>), Refusal> {
    let i = entry.index;
    let primary_tag = default_past_tag(&entry.paused);
    if let Some(cp) = missing.completed_past {
        let cp_state = env.machine.arena.stack(cp.stack).value.state;
        if !state.live[i]
            .pasts
            .iter()
            .any(|p| env.machine.arena.stack(p.stack).value.state == cp_state)
        {
            state.live[i].pasts.insert(0, cp);
            state.live[i].past_tags.insert(0, primary_tag);
            if state.live[i].pasts.len() > pasts_cap() {
                let cap = pasts_cap();
                state.live[i].pasts.truncate(cap);
                state.live[i].past_tags.truncate(cap);
            }
        }
    }
    let missing_eof_owners = missing.eof_owners;
    env.stats.missing_emitted += 1;
    let mut permits_pop = true;
    if entry.at_end {
        let version_room = MAX_VERSIONS + 2;
        let held = entry
            .paused
            .head
            .look
            .filter(|l| missing.raw_inserted.cursor == entry.paused.head.cursor && l.at_end());
        let additional = count_eof_missing_copies(
            env.machine,
            env.input,
            env.work,
            missing.raw_inserted,
            held,
            version_room,
        )?;
        if state.live[i].pasts.len() == 1
            && state
                .live
                .len()
                .saturating_add(1)
                .saturating_add(additional)
                >= version_room
        {
            permits_pop = false;
        }
    }
    let m_tag = state.live[i]
        .past_tags
        .get(missing.past_idx)
        .copied()
        .unwrap_or(primary_tag);
    let host_idx = state.live.len();
    let inserted_peer = Some(InsertedPeer {
        host_idx,
        pre_stack: missing.pre_stack,
        root_progress: (!env.config.separate_owners)
            .then_some(missing.root_progress)
            .flatten(),
    });
    let joined_pasts: Vec<(Head, PastTag)> =
        if env.config.separate_owners && !entry.at_end && missing.past_idx < primary_pasts_len {
            state.live[i].pasts[primary_pasts_len..]
                .iter()
                .copied()
                .zip(state.live[i].past_tags[primary_pasts_len..].iter().copied())
                .collect()
        } else {
            Vec::new()
        };
    let mut next_birth = env.next_birth;
    let mut alloc_birth = || {
        let id = next_birth;
        next_birth = next_birth.saturating_add(1);
        id
    };
    let emit_res = emit_missing_frontier(
        env.machine,
        env.input,
        env.work,
        &mut state.live,
        &entry.paused,
        if from_predecessor {
            None
        } else {
            entry.saved_twin.as_deref()
        },
        missing.head,
        missing.raw_inserted,
        missing.symbol,
        missing.past_idx,
        missing.cost_delta,
        missing.nodes,
        m_tag,
        primary_pasts_len,
        entry.at_end,
        env.config.separate_owners,
        entry.stored_now,
        &joined_pasts,
        &mut alloc_birth,
    );
    env.next_birth = next_birth;
    emit_res?;
    Ok((permits_pop, missing_eof_owners, inserted_peer))
}

fn transition_paused_to_error_mode(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    entry: &mut PausedEntry,
    collected: CollectedPausedPasts,
    missing_choice: Option<(MissingCandidate, bool)>,
) -> Result<(bool, Option<EofOwners>, Option<InsertedPeer>, usize), Refusal> {
    let i = entry.index;
    let mut pasts = collected.pasts;
    let prefix = if missing_choice.is_none()
        && let [past] = pasts.as_mut_slice()
    {
        restore_layout_prefix(env.machine, past, entry.retired_paused.layout_prefix)
    } else {
        None
    };
    let island =
        env.machine
            .arena
            .push_island_with_prefix(None, entry.paused.head.cursor.pos, prefix)?;
    let mut past_tags = collected.past_tags;
    if entry.at_end && missing_choice.is_none() {
        prefer_unfinished_eof_twin(
            &entry.paused,
            entry.saved_twin.as_deref(),
            collected.twin_pasts_start,
            &mut state.live[i],
            &mut pasts,
            &mut past_tags,
        );
    }
    state.live[i].head.phase = HeadPhase::ErrorMode(island);
    if missing_choice.is_none()
        && let Some(lk) = state.live[i].head.look
        && !lk.at_end()
    {
        let adj = env.machine.scanner_open_for_rejected_terminal(
            env.input,
            state.live[i].head,
            lk,
        )?;
        if adj.token != lk.token || adj.after != lk.after {
            state.live[i].head.look = Some(adj);
            entry.paused.head.look = Some(adj);
            for p in &mut pasts {
                p.look = Some(adj);
            }
        }
    }
    state.live[i].cost = state.live[i].cost.saturating_add(RECOVERY_COST);
    state.live[i].nodes = 0;
    state.live[i].island_cost = 0;
    state.live[i].island_trees = 0;
    state.live[i].island_skips = 0;
    state.live[i].island_origin = entry.paused.head.cursor;
    state.live[i].island_crossings = IslandCrossings::default();
    state.live[i].alt = None;
    state.live[i].pasts = pasts;
    state.live[i].past_tags = past_tags;
    state.live[i].public_leaf = if let Some(lk) = entry.paused.head.look {
        captured_error_leaf(
            env.machine,
            env.input,
            &state.live[i].pasts,
            &state.live[i].past_tags,
            lk,
            env.work,
        )?
    } else {
        None
    };

    let pre_insert_live = state.live.len();
    // Count how many version-table slots the MISSING frontier and its potential
    // reductions occupy at EOF (matching `recover_versions_cohort::after_missing`:
    // `crowded: pasts == 1 && stored + additional_heads >= VERSION_ROOM`).
    let (permits_pop, missing_eof_owners, inserted_peer) =
        if let Some((missing, from_predecessor)) = missing_choice {
            emit_missing_peer_for_paused(
                env,
                state,
                entry,
                missing,
                from_predecessor,
                collected.primary_pasts_len,
            )?
        } else {
            (true, None, None)
        };

    let inserted_count = state.live.len().saturating_sub(pre_insert_live);
    Ok((
        permits_pop,
        missing_eof_owners,
        inserted_peer,
        inserted_count,
    ))
}

fn split_layout_prefix(machine: &Machine<'_>, primary: Head, peer: Head) -> Option<StackId> {
    let look = primary.look?;
    if look.token.start != look.token.end || !machine.is_layout_boundary(look.token.symbol) {
        return None;
    }
    let top = machine.arena.stack(primary.stack);
    let other = machine.arena.stack(peer.stack);
    if top.value.state != other.value.state
        || top.value.symbol != other.value.symbol
        || top.value.span != other.value.span
        || top.value.span.0 != top.value.span.1
    {
        return None;
    }
    let unit = machine.arena.stack(top.parent?);
    let wide = machine.arena.stack(other.parent?);
    let id = unit.parent?;
    let prefix = machine.arena.stack(id);
    (prefix.parent == wide.parent
        && prefix.value.err_cost > 0
        && prefix.value.err_cost == wide.value.err_cost
        && unit.value.err_cost == 0
        && unit.value.symbol == wide.value.symbol
        && prefix.value.span.0 == wide.value.span.0
        && prefix.value.span.1 <= unit.value.span.0
        && unit.value.span.0 < unit.value.span.1
        && unit.value.span.1 == wide.value.span.1)
        .then_some(id)
}

fn restore_layout_prefix(
    machine: &Machine<'_>,
    past: &mut Head,
    prefix: Option<StackId>,
) -> Option<StackId> {
    let caller = prefix?;
    let fold = machine.arena.journal(past.journal?);
    let Step::Reduce {
        before,
        provisional: true,
        action: Action::Reduce { child_count: 2, .. },
        ..
    } = fold.step
    else {
        return None;
    };
    let unit = machine.arena.stack(before);
    let prior = machine.arena.stack(caller);
    let combined = machine.arena.stack(past.stack);
    if unit.parent != Some(caller)
        || unit.value.err_cost != 0
        || unit.value.symbol != prior.value.symbol
        || combined.value.symbol != prior.value.symbol
        || combined.parent != prior.parent
        || combined.value.state != prior.value.state
        || !machine
            .language()
            .symbol(prior.value.symbol)
            .is_some_and(|s| s.role == SymbolRole::Auxiliary)
    {
        return None;
    }
    past.stack = before;
    past.journal = fold.parent;
    Some(caller)
}

fn retire_trailing_paused(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &mut Vec<Frontier>,
    after_idx: usize,
    has_eof_sub: bool,
) -> Result<RetiredPauses, Refusal> {
    let mut retired_paused = RetiredPauses::default();
    let mut k = after_idx + 1;
    while k < live.len() {
        if matches!(live[k].head.phase, HeadPhase::PausedAtError)
            && (!has_eof_sub || live[k].head.cursor.pos <= live[after_idx].head.cursor.pos)
        {
            if live[k].state(env.machine) == live[after_idx].state(env.machine)
                && prefers_twin_over_primary(env.machine, &live[after_idx], &live[k], env.work)?
            {
                live.swap(after_idx, k);
                retired_paused.layout_prefix = None;
            }
            let peer = live.remove(k);
            let primary = &mut live[after_idx];
            let primary_state = env.machine.arena.stack(primary.head.stack).value.state;
            let has_same_owner_twin = |f: &Frontier| {
                f.alt.as_deref().is_some_and(|a| {
                    !matches!(a.head.phase, HeadPhase::ErrorMode(_))
                        && a.owner == f.owner
                        && a.head.cursor == primary.head.cursor
                        && env.machine.arena.stack(a.head.stack).value.state == primary_state
                        && a.cost == primary.cost
                        && a.head.dynamic == primary.head.dynamic
                })
            };
            let paired = env.config.separate_owners
                && (has_same_owner_twin(primary) || has_same_owner_twin(&peer));
            let returned = env.config.separate_owners
                && primary.head.look.is_some_and(|lk| {
                    lk.token.end > lk.token.start && primary_state != lk.receiver
                })
                && primary.head.journal.is_some_and(|jid| {
                    matches!(env.machine.arena.journal(jid).step, Step::Reduce { .. })
                });
            let joined_pause = env.config.linked_return || paired || returned;
            let same_look = peer
                .head
                .look
                .zip(primary.head.look)
                .is_some_and(|(a, b)| a.token == b.token && a.after == b.after);
            if !env.config.separate_owners
                && same_look
                && !primary.head.in_extra()
                && primary.owner == peer.owner
                && primary.cost == peer.cost
                && primary.head.dynamic == peer.head.dynamic
                && primary.head.frame == peer.head.frame
                && primary.head.cursor == peer.head.cursor
                && let Some(prefix) = split_layout_prefix(env.machine, primary.head, peer.head)
            {
                retired_paused.layout_prefix = Some(prefix);
            }
            if env.config.separate_owners
                && joined_pause
                && same_look
                && !peer.head.in_extra()
                && !primary.head.in_extra()
                && !matches!(primary.head.phase, HeadPhase::ErrorMode(_))
                && peer.head.cursor == primary.head.cursor
                && peer.cost == primary.cost
                && peer.head.frame == primary.head.frame
            {
                let mut push_seed = |head: Head, owner: usize, origin| {
                    if owner != primary.owner
                        && !head.in_extra()
                        && env.machine.arena.stack(head.stack).value.state == primary_state
                        && head.cursor == primary.head.cursor
                        && head.frame == primary.head.frame
                        && !primary.joined_seeds.iter().any(|s| s.owner == owner)
                    {
                        primary.joined_seeds.push(FrontierSeed {
                            head,
                            owner,
                            origin,
                        });
                    }
                };
                push_seed(peer.head, peer.owner, peer.origin);
                if let Some(alt) = peer.alt
                    && !matches!(alt.head.phase, HeadPhase::ErrorMode(_))
                    && alt.cost == primary.cost
                {
                    push_seed(alt.head, alt.owner, alt.origin);
                }
                for seed in peer.joined_seeds {
                    push_seed(seed.head, seed.owner, seed.origin);
                }
            } else if primary.alt.is_none()
                && !env.input.has_finished_at(primary.head.cursor)
                && primary.saved_errors.is_empty()
                && peer.saved_errors.is_empty()
                && peer.owner == primary.owner
                && !peer.head.in_extra()
                && !primary.head.in_extra()
                && !matches!(primary.head.phase, HeadPhase::ErrorMode(_))
                && env.machine.arena.stack(peer.head.stack).value.state == primary_state
                && env.machine.arena.stack(peer.head.stack).depth_non_extra
                    == env.machine.arena.stack(primary.head.stack).depth_non_extra
                && super::super::dag::merge::head_enclosure_public(
                    env.machine,
                    peer.head.stack,
                    None,
                ) == super::super::dag::merge::head_enclosure_public(
                    env.machine,
                    primary.head.stack,
                    None,
                )
                && peer.head.cursor == primary.head.cursor
                && peer.cost == primary.cost
                && peer.head.dynamic == primary.head.dynamic
                && peer.head.frame == primary.head.frame
                && {
                    let (_, pm, _) = super::super::dag::merge::journal_repair_metrics(
                        env.machine,
                        peer.head,
                        env.work,
                    )?;
                    let (_, am, _) = super::super::dag::merge::journal_repair_metrics(
                        env.machine,
                        primary.head,
                        env.work,
                    )?;
                    pm == am
                }
                && !super::super::dag::merge::verify_stack_suffix_compatible(
                    env.machine,
                    primary.head.stack,
                    peer.head.stack,
                    None,
                    primary.head.cursor.pos,
                    env.work,
                )?
            {
                primary.alt = Some(Box::new(peer));
            }
            retired_paused.count = retired_paused.count.saturating_add(1);
            env.stats.paused_retired += 1;
        } else {
            k += 1;
        }
    }
    Ok(retired_paused)
}

/// Consume a finished multi-owner `PreparedPlan` from `input.prepared` when a paused frontier
/// is the sole remaining frontier and already holds an in-session journal prefix
/// (`recover_versions_replay::finish_prepared`).
fn try_finish_prepared(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
) -> Result<bool, Refusal> {
    let prior = &state.live[index];
    if !env.input.has_finished_at(prior.head.cursor)
        || prior.head.journal.is_none()
        || prior.head.in_extra()
        || prior.alt.is_some()
        || !prior.joined_seeds.is_empty()
        || prior
            .origin
            .is_some_and(|origin| origin.live && origin.closed.is_none())
        || state.finished.is_some()
        || state
            .live
            .iter()
            .enumerate()
            .any(|(k, f)| k != index && !is_inactive_phase(f.head.phase))
    {
        return Ok(false);
    }
    let Some(look) = prior.head.look else {
        return Ok(false);
    };
    let states = env.machine.stack_to_states(prior.head)?;
    let Some(plan) = env.input.take_prepared_if(
        &states,
        prior.head.cursor,
        look.token,
        look.after,
        PreparedPlan::finished,
    ) else {
        return Ok(false);
    };
    let Some(eof_halt) = plan.eof_halt else {
        return Ok(false);
    };
    let plan_score = plan.plan_score();
    let plan_cost = plan.plan_cost();
    let mut done = state.live[index].clone();
    let mut journal = done.head.journal;
    for step in plan.steps {
        env.work.require(done.head.cursor.pos as usize, 1)?;
        journal = Some(
            env.machine
                .arena
                .push_journal(journal, done.head.cursor.pos, step)?,
        );
    }
    done.head.journal = journal;
    done.head.cursor = plan.final_cursor;
    done.head.look = None;
    done.head.phase = HeadPhase::Finished { eof_halt };
    done.head.dynamic = i32::try_from(i64::from(done.head.dynamic).saturating_add(plan_score))
        .unwrap_or(if plan_score < 0 { i32::MIN } else { i32::MAX });
    done.cost = done.cost.saturating_add(plan_cost);
    done.normal_path = plan.normal_path;
    state.finished = Some((done, eof_halt));
    state.live.clear();
    Ok(true)
}

fn collect_captured_wrappers(
    language: &Language,
    caller: StateId,
    mut state: StateId,
    look_sym: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Vec<Action>, usize)>, Refusal> {
    let table = &language.table;
    let mut wrappers = Vec::new();
    let mut required = 0usize;
    for _ in 0..STEPS {
        match table.actions(state, look_sym) {
            [] => break,
            [
                reduction @ Action::Reduce {
                    production,
                    child_count: 1,
                },
            ] => {
                work.require(pos as usize, 1)?;
                let Some(wrapper) = language.productions.get(*production as usize) else {
                    return Ok(None);
                };
                let [child] = wrapper.children.as_ref() else {
                    return Ok(None);
                };
                if wrapper.dynamic_precedence != 0
                    || language.is_visible(wrapper.lhs)
                    || child.field != 0
                    || child.alias.is_some()
                {
                    return Ok(None);
                }
                let Some(next) = table.goto(caller, wrapper.lhs) else {
                    return Ok(None);
                };
                if next == state {
                    return Ok(None);
                }
                wrappers.push(*reduction);
                if language.is_supertype(wrapper.lhs) {
                    required = wrappers.len();
                }
                state = next;
            }
            _ => return Ok(None),
        }
    }
    if !table.actions(state, look_sym).is_empty() {
        return Ok(None);
    }
    Ok(Some((wrappers, required)))
}

fn matches_projected_leaf(
    machine: &Machine<'_>,
    raw: Head,
    past: Head,
    spec: &ProjectedLeafSpec<'_>,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let pos = raw.cursor.pos;
    let (reached, chain) =
        journal_reduce_actions(machine, past.journal, raw.journal, MAX_UNIT_CHAIN, false, pos, work)?;
    if !reached || chain.is_empty() {
        return Ok(false);
    }
    let Some(suffix) = chain.strip_prefix(&[spec.action]) else {
        return Ok(false);
    };
    if suffix.len() < spec.required || !spec.wrappers.starts_with(suffix) {
        return Ok(false);
    }
    let Some(&last_act) = chain.last() else {
        return Ok(false);
    };
    let Some((kind, _)) = crate::parse::actions::node(language, last_act) else {
        return Ok(false);
    };
    let Some(target) = language.table.goto(spec.caller, kind) else {
        return Ok(false);
    };
    let Some(past_leaf) = top_non_extra_id(machine, past.stack, pos, work)? else {
        return Ok(false);
    };
    let pl = machine.arena.stack(past_leaf);
    Ok(pl.depth_non_extra == spec.leaf_depth
        && pl.value.state == target
        && pl.value.symbol == kind
        && pl.value.span == spec.subject_span
        && pl.parent == spec.leaf_parent)
}

/// Detect a hidden terminal leaf that reduces via a deterministic unit rule to a visible
/// public symbol on the rejected lookahead (`recover_versions_finish_cost::captured_error_leaf`).
/// Returns `(leaf_depth_non_extra, past_idx)` so `collect_return_targets` prefers the projected
/// public-leaf past for every return strictly below the leaf.
fn captured_error_leaf(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    pasts: &[Head],
    past_tags: &[PastTag],
    look: Observation,
    work: Work<'_>,
) -> Result<Option<(usize, usize)>, Refusal> {
    let Some((&raw, projected)) = pasts.split_first() else {
        return Ok(None);
    };
    let pos = raw.cursor.pos;
    if projected.is_empty()
        || look.token.start < pos
        || look.token.start == look.token.end
        || look.after.snapshot != raw.cursor.snapshot
    {
        return Ok(None);
    }
    let head = machine.arena.stack(raw.stack).value.state;
    let language = machine.language();
    let table = &language.table;
    let direct = table.actions(head, look.token.symbol);
    let cell = if direct.is_empty() {
        table.actions(head, crate::language::END)
    } else {
        direct
    };
    let &[
        action @ Action::Reduce {
            production,
            child_count: 1,
        },
    ] = cell
    else {
        return Ok(None);
    };
    let Some(rule) = language.productions.get(production as usize) else {
        return Ok(None);
    };
    if rule.dynamic_precedence != 0 || !language.grammar_is_visible(rule.lhs) {
        return Ok(None);
    }
    let Some(leaf_id) = top_non_extra_id(machine, raw.stack, pos, work)? else {
        return Ok(None);
    };
    let leaf_node = machine.arena.stack(leaf_id);
    let subject = leaf_node.value;
    if subject.contained_err
        || subject.err_cost != 0
        || language.is_visible(subject.symbol)
        || rule.rhs.as_ref() != [subject.symbol]
        || !rule.plain_step(0)
        || !input.ordinary_token(subject.symbol, subject.span.0, subject.span.1)
    {
        return Ok(None);
    }
    let Some(parent_id) = leaf_node.parent else {
        return Ok(None);
    };
    let Some(caller_id) = top_non_extra_id(machine, parent_id, pos, work)? else {
        return Ok(None);
    };
    let caller = machine.arena.stack(caller_id).value.state;
    if direct.is_empty() {
        let previous = machine.arena.stack(parent_id).value;
        if leaf_id != raw.stack
            || head != look.receiver
            || !machine.is_word_symbol(subject.symbol)
            || previous.symbol != crate::language::ERROR
            || previous.state != caller
            || language
                .public_states
                .transition(look.origin, look.token.symbol)
                != crate::states::PublicState::INVALID
            || table.actions(caller, subject.symbol)
                != [Action::Shift {
                    state: head,
                    extra: false,
                }]
        {
            return Ok(None);
        }
        let mut extension = None;
        for (symbol, actions) in table.action_cells(head) {
            work.require(pos as usize, actions.len() + 1)?;
            match *actions {
                [Action::Shift { extra: true, .. }] => {}
                [step] if step == action => {}
                [
                    Action::Shift {
                        state,
                        extra: false,
                    },
                ] if extension.is_none() => {
                    extension = Some((symbol, state));
                }
                _ => return Ok(None),
            }
        }
        let Some((suffix, target)) = extension else {
            return Ok(None);
        };
        let &[
            long @ Action::Reduce {
                production,
                child_count: 2,
            },
        ] = table.actions(target, look.token.symbol)
        else {
            return Ok(None);
        };
        let extended = &language.productions[production as usize];
        if extended.lhs != rule.lhs
            || extended.rhs.as_ref() != [subject.symbol, suffix]
            || extended.dynamic_precedence != 0
            || !extended.plain_step(0)
            || !extended.plain_step(1)
            || table.modes(head).map(|m| m.1) != table.modes(target).map(|m| m.1)
            || table.actions(target, crate::language::END) != [long]
            || machine.summary(target)?.single_reduction != Some(long)
        {
            return Ok(None);
        }
    }
    if subject.symbol == look.token.symbol
        && matches!(
            table.actions(caller, subject.symbol),
            [Action::Shift { state, extra: false }] if *state == head
        )
    {
        return Ok(None);
    }
    let Some(initial_state) = table.goto(caller, rule.lhs) else {
        return Ok(None);
    };
    let Some((wrappers, required)) =
        collect_captured_wrappers(language, caller, initial_state, look.token.symbol, pos, work)?
    else {
        return Ok(None);
    };
    let raw_owner = past_tags.first().map_or(0, |t| t.owner);
    let leaf_depth = leaf_node.depth_non_extra;
    let spec = ProjectedLeafSpec {
        action,
        wrappers: &wrappers,
        required,
        caller,
        leaf_depth,
        leaf_parent: leaf_node.parent,
        subject_span: subject.span,
    };
    for (offset, &past) in projected.iter().enumerate() {
        let idx = offset + 1;
        work.require(pos as usize, 1)?;
        if past.cursor != raw.cursor
            || past.dynamic != raw.dynamic
            || past_tags.get(idx).map_or(raw_owner, |t| t.owner) != raw_owner
        {
            continue;
        }
        if matches_projected_leaf(machine, raw, past, &spec, work)? {
            return Ok(Some((leaf_depth, idx)));
        }
    }
    Ok(None)
}
