//! Twin splitting/emission on missing insertions, scanner/group return retention,
//! mid-stream insertion competitor pricing, and nomination shape helpers.
//! Imports only `super::{missing, potential}` (zero dependency on `cohort`).

use super::missing::{
    FinishMissingSpec, MissingCandidate, finish_missing_head, nominate_missing,
    nominate_missing_for_symbol,
};
use super::potential::expand_potential_pasts;
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, SymbolId, SymbolRole};
use crate::lexer::Token;
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::parse::recovery::dag::budget::{active_beam_cap, pasts_cap};
use crate::parse::recovery::eof::{
    EofReduceMode, clean_shifted_opener, extract_journal_steps, extract_stack_values,
    extract_states, insertion_versions, observes_held, same_stack_slot, stack_contains,
    top_non_extra,
};
use crate::parse::recovery::facts::{
    MISSING, RECOVERY_COST, STEPS, SUMMARY_DEPTH, State, TREE, potential, reduce, span_price,
};
use crate::parse::recovery::frontier::{
    Frontier, InsertedPeer, IslandCrossings, MissingForkTarget, PastTag, fork_missing_returns,
    push_nominee, returned_frontier,
};
use crate::parse::recovery::machine::{
    Head, HeadPhase, JournalId, Machine, ObsOrigin, Observation, Operator, RecoveryOutcome,
    StackId, StackValue, Step, try_insert_with_pre_shift,
};
use crate::states::PublicState;
use crate::table::Action;
use crate::tree::FLAG_EXTRA;

/// A peer that actually shifted the caller's closer has left this scope; dropping that delimiter
/// to reenter the same caller is a new repair, not an extension of the old region
/// (`recover_versions_cohort::passed_caller_closer`).
pub(in crate::parse::recovery) fn passed_caller_closer(
    machine: &Machine<'_>,
    live: &[Frontier],
    index: usize,
    caller: StackId,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let f = &live[index];
    let Some(last_skip) = last_island_skip(machine, f.head, work)? else {
        return Ok(false);
    };
    let caller_sym = machine.arena.stack(caller).value.symbol;
    if machine.paired_closer(caller_sym) != Some(last_skip.symbol) {
        return Ok(false);
    }
    let at = last_skip.start;
    for peer in live {
        if peer.in_error()
            || matches!(peer.head.phase, HeadPhase::Halted | HeadPhase::Finished { .. })
            || peer.head.cursor.pos <= last_skip.end
        {
            continue;
        }
        let mut jcur = peer.head.journal;
        while let Some(jid) = jcur {
            work.require(at as usize, 1)?;
            let node = machine.arena.journal(jid);
            if let Step::Shift { look, extra, .. } = node.step {
                if look.token == last_skip && !extra {
                    return Ok(true);
                }
                if look.token.end <= at {
                    break;
                }
            }
            jcur = node.parent;
        }
    }
    Ok(false)
}

fn last_island_skip(
    machine: &Machine<'_>,
    head: Head,
    work: Work<'_>,
) -> Result<Option<Token>, Refusal> {
    let mut jcur = head.journal;
    while let Some(jid) = jcur {
        work.require(head.cursor.pos as usize, 1)?;
        let node = machine.arena.journal(jid);
        match node.step {
            Step::Skip { look, .. } => return Ok(Some(look.token)),
            Step::LeaveExtra => {
                let mut depth = 1usize;
                jcur = node.parent;
                while let Some(eid) = jcur {
                    work.require(head.cursor.pos as usize, 1)?;
                    let en = machine.arena.journal(eid);
                    jcur = en.parent;
                    if matches!(en.step, Step::LeaveExtra) {
                        depth += 1;
                    } else if matches!(en.step, Step::EnterExtra(_)) {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                continue;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn extract_missing_steps(
    machine: &Machine<'_>,
    paused_journal: Option<JournalId>,
    repaired_journal: Option<JournalId>,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(Vec<Step>, usize)>, Refusal> {
    let Some(new_steps) =
        extract_journal_steps(machine, repaired_journal, paused_journal, 64, pos, work)?
    else {
        return Ok(None);
    };
    let Some(ins_idx) = new_steps
        .iter()
        .position(|s| matches!(s, Step::Missing { .. }))
    else {
        return Ok(None);
    };
    Ok(Some((new_steps, ins_idx)))
}

fn collect_twin_missing_paths(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    paused: &Frontier,
    twin: &Frontier,
    start_steps: &[Step],
    main_path: Frontier,
) -> Result<Vec<Frontier>, Refusal> {
    let paused_state = paused.state(machine);
    let main_state = main_path.state(machine);
    let mut paths = vec![main_path];
    let mut cur_peer = Some(twin);
    while let Some(peer) = cur_peer {
        cur_peer = peer.alt.as_deref();
        if peer.state(machine) == paused_state
            && peer.head.cursor == paused.head.cursor
            && !peer.in_error()
            && !matches!(
                peer.head.phase,
                HeadPhase::Halted | HeadPhase::Finished { .. }
            )
            && peer.head.in_extra() == paused.head.in_extra()
            && peer.cost == paused.cost
            && peer.head.dynamic == paused.head.dynamic
            && let Some(cand) = replay_missing_prefix(machine, input, peer, start_steps, work)?
            && cand.state(machine) == main_state
        {
            paths.push(cand);
        }
    }
    Ok(paths)
}

fn step_missing_paths(
    machine: &mut Machine<'_>,
    paths: &[Frontier],
    action: Action,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<Vec<Frontier>>, Refusal> {
    let mut next = Vec::with_capacity(paths.len());
    for path in paths {
        work.require(pos as usize, 1)?;
        let mut cand = path.clone();
        let Some(reduced) = machine.apply_potential_reduce(cand.head, action)? else {
            return Ok(None);
        };
        cand.head = reduced;
        cand.nodes = path.nodes.saturating_add(1);
        next.push(cand);
    }
    Ok(Some(next))
}

fn attach_alt_peers(
    base: &mut Frontier,
    peers: impl IntoIterator<Item = Frontier>,
    alloc_birth: &mut impl FnMut() -> u32,
) {
    for mut peer in peers {
        peer.birth = alloc_birth();
        let prev_alt = base.alt.take();
        peer.alt = prev_alt;
        base.alt = Some(Box::new(peer));
    }
}

struct CarryPredecessorsCtx<'a> {
    paused: &'a Frontier,
    twin: &'a Frontier,
    look: Observation,
    separate_owners: bool,
    live_len: usize,
}

/// Replay an `InsertMissing` repair over equal-cost merged predecessor twins (`alt` chain),
/// splitting them into separate frontiers at the first post-missing reduction whose goto state
/// diverges and keeping the absorbed twin as the eager continuation
/// (`recover_versions_cohort::carry_missing_predecessors`).
fn carry_missing_predecessors(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    ctx: &CarryPredecessorsCtx<'_>,
    repaired: &mut Frontier,
    copies: &mut Vec<Frontier>,
    alloc_birth: &mut impl FnMut() -> u32,
) -> Result<bool, Refusal> {
    if ctx.separate_owners
        || !copies.is_empty()
        || ctx.look.token.end == ctx.look.token.start
        || ctx.paused.in_error()
        || ctx.paused.head.in_extra()
        || repaired.head.cursor != ctx.paused.head.cursor
        || repaired.owner != ctx.paused.owner
        || ctx.live_len.saturating_add(1) >= active_beam_cap()
    {
        return Ok(false);
    }
    let pos = ctx.paused.head.cursor.pos;
    // Extract the steps appended by `nominate_missing` (`paused.head.journal .. repaired.head.journal`).
    let Some((new_steps, ins_idx)) =
        extract_missing_steps(machine, ctx.paused.head.journal, repaired.head.journal, pos, work)?
    else {
        return Ok(false);
    };
    let (start_steps, post_steps) = new_steps.split_at(ins_idx + 1);
    let Some(main_path) = replay_missing_prefix(machine, input, ctx.paused, start_steps, work)?
    else {
        return Ok(false);
    };
    let mut paths = collect_twin_missing_paths(
        machine,
        input,
        work,
        ctx.paused,
        ctx.twin,
        start_steps,
        main_path,
    )?;
    if paths.len() < 2 {
        return Ok(false);
    }
    for step in post_steps {
        let Step::Reduce { action, .. } = *step else {
            return Ok(false);
        };
        let Some(mut next) = step_missing_paths(machine, &paths, action, pos, work)? else {
            return Ok(false);
        };
        let first_st = next[0].state(machine);
        if next.iter().all(|p| p.state(machine) == first_st) {
            paths = next;
            continue;
        }
        // Goto states diverged: keep the absorbed twin as the eager continuation and expose the
        // older caller(s) on the common pre-split head (or normalized unit).
        let Some(mut continuation) = next.pop() else {
            return Ok(false);
        };
        if !complete_missing_return(machine, input, &mut continuation, repaired, ctx.look, work)? {
            return Ok(false);
        }
        paths.pop();
        let normalized = if let [past] = paths.as_slice()
            && matches!(action, Action::Reduce { child_count: 1, .. })
            && !reduce_has_visible(machine, action)
            && machine.arena.stack(past.head.stack).value.err_cost
                > RECOVERY_COST.saturating_add(MISSING)
        {
            next
        } else {
            paths
        };
        let mut iter = normalized.into_iter();
        let Some(mut exposed) = iter.next() else {
            return Ok(false);
        };
        exposed.birth = alloc_birth();
        attach_alt_peers(&mut exposed, iter, alloc_birth);
        continuation.birth = repaired.birth;
        continuation.alt = None;
        *repaired = continuation;
        copies.push(exposed);
        return Ok(true);
    }
    // All post-missing reductions stayed in the same LR state: attach twins in `alt`.
    repaired.alt = None;
    attach_alt_peers(repaired, paths.into_iter().skip(1), alloc_birth);
    Ok(true)
}

fn reduce_has_visible(machine: &Machine<'_>, action: Action) -> bool {
    let Action::Reduce { production, .. } = action else {
        return false;
    };
    let language = machine.language();
    language.productions.get(production as usize).is_some_and(|r| {
        language.is_visible(r.lhs)
            || r.children
                .iter()
                .any(|c| c.alias.is_some_and(|a| language.is_visible(a)))
    })
}

fn replay_missing_prefix(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    past: &Frontier,
    steps: &[Step],
    work: Work<'_>,
) -> Result<Option<Frontier>, Refusal> {
    let pos = past.head.cursor.pos;
    let mut head = past.head;
    head.phase = HeadPhase::Normal;
    head.look = None;
    let mut cost = past.cost;
    let mut nodes = past.nodes;
    for step in steps {
        work.require(pos as usize, 1)?;
        match *step {
            Step::Missing {
                symbol,
                source,
                after,
                ..
            } if after == past.head.cursor
                && machine.arena.stack(head.stack).value.state == source =>
            {
                let RecoveryOutcome::Continue(inserted) =
                    machine.apply(input, head, Operator::InsertMissing(symbol))?
                else {
                    return Ok(None);
                };
                head = inserted;
                cost = cost.saturating_add(RECOVERY_COST.saturating_add(MISSING));
                nodes = 1;
            }
            Step::Reduce { action, .. } => {
                let Some(reduced) = machine.apply_potential_reduce(head, action)? else {
                    return Ok(None);
                };
                head = reduced;
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(Frontier {
        head,
        cost,
        nodes,
        alt: None,
        pasts: Vec::new(),
        past_tags: Vec::new(),
        joined_seeds: Vec::new(),
        swapped_at_merge: false,
        eof_substituted_skip: false,
        island_crossings: IslandCrossings {
            layout: past.island_crossings.layout,
            recovery_run: false,
        },
        saved_errors: Vec::new(),
        ..past.clone()
    }))
}

fn complete_missing_return(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    path: &mut Frontier,
    proof: &Frontier,
    look: Observation,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = path.head.cursor.pos;
    for _ in 0..STEPS {
        work.require(pos as usize, 1)?;
        let mut probe = path.head;
        probe.look = Some(look);
        let action = machine.resolved_action(input, probe)?;
        match action {
            Some(Action::Shift { extra: false, .. }) => {
                return Ok(path.state(machine) == proof.state(machine)
                    && path.head.cursor == proof.head.cursor
                    && path.effective_cost() == proof.effective_cost()
                    && path.head.dynamic == proof.head.dynamic);
            }
            Some(act @ Action::Reduce { .. }) => {
                let Some(reduced) = machine.apply_potential_reduce(path.head, act)? else {
                    return Ok(false);
                };
                path.head = reduced;
                path.nodes = path.nodes.saturating_add(1);
            }
            _ => return Ok(false),
        }
    }
    Ok(false)
}

struct MissingTwinSpec<'a> {
    paused_head: Head,
    twin: &'a Frontier,
    missing_head: Head,
    symbol: SymbolId,
    cost_delta: u32,
    nodes: u32,
    at_end: bool,
    stored_now: usize,
}

/// Build the parallel `InsertMissing` frontier for an equal-cost merged twin sharing the same
/// LR state as the winning past so subsequent reductions still arbitrate diverged handles.
fn build_missing_twin(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    spec: &MissingTwinSpec<'_>,
) -> Result<Option<Box<Frontier>>, Refusal> {
    let target_state = machine.arena.stack(spec.missing_head.stack).value.state;
    let mut twin_head = spec.twin.head;
    twin_head.look = spec.paused_head.look;
    let twin_pasts = expand_potential_pasts(
        machine,
        input,
        work,
        twin_head,
        pasts_cap(),
        spec.at_end,
        spec.stored_now,
        &[],
        spec.twin.origin,
        spec.twin.cost,
    )?;
    for (tp, _, _, _) in twin_pasts {
        if let Some(psi) =
            try_insert_with_pre_shift(machine, input, work, tp, spec.symbol, spec.at_end)?
        {
            let sc = psi.inserted.cursor != psi.pre_shift.cursor;
            let (mut fin_head, _, _, _, _) = finish_missing_head(
                machine,
                input,
                work,
                psi.inserted,
                FinishMissingSpec {
                    symbol: spec.symbol,
                    scanner_changed: sc,
                    at_end: spec.at_end,
                    first_eof_reduce: None,
                    reduce_mode: EofReduceMode::None,
                    eof_owner_origin: None,
                },
            )?;
            if machine.arena.stack(fin_head.stack).value.state == target_state
                && fin_head.cursor == spec.missing_head.cursor
            {
                fin_head.look = None;
                return Ok(Some(Box::new(Frontier {
                    island_origin: spec.paused_head.cursor,
                    ..returned_frontier(
                        fin_head,
                        PastTag {
                            owner: spec.twin.owner,
                            origin: spec.twin.origin,
                            is_twin: false,
                            unowned_alias: false,
                            floor_depth: 0,
                        },
                        spec.twin.cost.saturating_add(spec.cost_delta),
                        spec.nodes,
                        spec.twin.pops,
                        spec.twin.error_start.min(spec.paused_head.cursor.pos),
                        None,
                        spec.twin.birth,
                    )
                })));
            }
        }
    }
    Ok(None)
}

/// Emit the nominated `InsertMissing` frontier along with any deferred fork copies or
/// split/attached predecessor twins (`recover_versions_entry::expand` + `missing_returns`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn emit_missing_frontier(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    live: &mut Vec<Frontier>,
    paused: &Frontier,
    saved_twin: Option<&Frontier>,
    missing_head: Head,
    raw_inserted: Head,
    symbol: SymbolId,
    past_idx: usize,
    cost_delta: u32,
    nodes: u32,
    m_tag: PastTag,
    primary_pasts_len: usize,
    at_end: bool,
    separate_owners: bool,
    stored_now: usize,
    joined_pasts: &[(Head, PastTag)],
    alloc_birth: &mut impl FnMut() -> u32,
) -> Result<(), Refusal> {
    let mut missing_head = missing_head;
    crate::parse::recovery::eof::retain_physical_end(machine, input, paused, live, &mut missing_head)?;
    let mut missing_frontier = returned_frontier(
        missing_head,
        m_tag,
        paused.cost.saturating_add(cost_delta),
        nodes,
        paused.pops,
        paused.error_start.min(paused.head.cursor.pos),
        None,
        alloc_birth(),
    );
    let mut copies: Vec<Frontier> = Vec::new();
    let attach_twin = if !at_end && let Some(lk) = paused.head.look {
        let primary_clone = missing_frontier.clone();
        fork_missing_returns(
            machine,
            &mut copies,
            &primary_clone,
            MissingForkTarget {
                raw_inserted,
                failed_cursor: paused.head.cursor,
                look: lk,
            },
            work,
            alloc_birth,
        )?;
        if let Some(twin) = saved_twin
            && past_idx < primary_pasts_len
        {
            let ctx = CarryPredecessorsCtx {
                paused,
                twin,
                look: lk,
                separate_owners,
                live_len: live.len(),
            };
            let carried = carry_missing_predecessors(
                machine,
                input,
                work,
                &ctx,
                &mut missing_frontier,
                &mut copies,
                alloc_birth,
            )?;
            (!carried).then_some(false)
        } else {
            None
        }
    } else if saved_twin.is_some() && past_idx < primary_pasts_len {
        Some(true)
    } else {
        None
    };
    if let Some(twin_at_end) = attach_twin
        && let Some(twin) = saved_twin
    {
        missing_frontier.alt = build_missing_twin(
            machine,
            input,
            work,
            &MissingTwinSpec {
                paused_head: paused.head,
                twin,
                missing_head,
                symbol,
                cost_delta,
                nodes,
                at_end: twin_at_end,
                stored_now,
            },
        )?;
    }
    let first_new = live.len();
    let mut seen_owners = vec![m_tag.owner];
    if let Some(alt) = missing_frontier.alt.as_deref() {
        seen_owners.push(alt.owner);
    }
    live.push(missing_frontier);
    live.extend(copies);
    if separate_owners && !at_end && past_idx < primary_pasts_len && !joined_pasts.is_empty() {
        let target_state = machine.arena.stack(missing_head.stack).value.state;
        for &(jp, jtag) in joined_pasts {
            if seen_owners.contains(&jtag.owner) {
                continue;
            }
            if let Some(psi) =
                try_insert_with_pre_shift(machine, input, work, jp, symbol, false)?
            {
                let sc = psi.inserted.cursor != psi.pre_shift.cursor;
                let (mut fin_head, _, _, _, _) = finish_missing_head(
                    machine,
                    input,
                    work,
                    psi.inserted,
                    FinishMissingSpec {
                        symbol,
                        scanner_changed: sc,
                        at_end: false,
                        first_eof_reduce: None,
                        reduce_mode: EofReduceMode::None,
                        eof_owner_origin: None,
                    },
                )?;
                let same_target = machine.arena.stack(fin_head.stack).value.state == target_state
                    && fin_head.dynamic == missing_head.dynamic;
                let closed_observed = machine.arena.stack(fin_head.stack).depth_non_extra
                    <= machine.arena.stack(jp.stack).depth_non_extra;
                if fin_head.cursor == missing_head.cursor
                    && (same_target
                        || (closed_observed
                            && (sc
                                || matches!(
                                    machine.resolved_action(input, fin_head)?,
                                    Some(Action::Shift { extra: false, .. })
                                ))))
                {
                    fin_head.look = None;
                    let peer_frontier = Frontier {
                        island_origin: paused.head.cursor,
                        ..returned_frontier(
                            fin_head,
                            jtag,
                            paused.cost.saturating_add(cost_delta),
                            nodes,
                            paused.pops,
                            paused.error_start.min(paused.head.cursor.pos),
                            None,
                            alloc_birth(),
                        )
                    };
                    let placement =
                        push_nominee(machine, live, first_new, peer_frontier, separate_owners, work)?;
                    #[cfg(all(test, feature = "compiler"))]
                    super::super::experiment::record_admission(jtag.owner, placement);
                    if placement != super::super::frontier::NomineePlacement::AtCapacity {
                        seen_owners.push(jtag.owner);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Prefer an equal-cost merged predecessor twin for a mid-stream `InsertMissing` nomination when
/// the twin preserved the earlier string terminal (`[original, ERROR(replacement), operand, ..]`)
/// while the primary popped it (`[ERROR(original), replacement, operand, ..]`)
/// (`recover_versions_nomination::nominate_missing` + `keeps_earlier_terminal`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn try_twin_missing(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    paused: &Frontier,
    twin: &Frontier,
    selected: &MissingCandidate,
    separate_owners: bool,
    stored_now: usize,
) -> Result<Option<MissingCandidate>, Refusal> {
    let Some(look) = paused.head.look else {
        return Ok(None);
    };
    if separate_owners || look.token.start == look.token.end || twin.alt.is_some() {
        return Ok(None);
    }
    if !keeps_earlier_terminal(machine, paused, twin, work)? {
        return Ok(None);
    }
    let mut peer_head = twin.head;
    peer_head.look = paused.head.look;
    let ins_versions = insertion_versions(machine, peer_head, stored_now, false, work)?;
    let heads: Vec<Head> = ins_versions.into_iter().map(|(h, _)| h).collect();
    if heads.is_empty() {
        return Ok(None);
    }
    let Some(cand) = nominate_missing_for_symbol(machine, input, work, &heads, selected.symbol)?
    else {
        return Ok(None);
    };
    if cand.head.cursor != selected.head.cursor
        || machine.arena.stack(cand.head.stack).value.state
            != machine.arena.stack(selected.head.stack).value.state
        || cand.cost_delta != selected.cost_delta
        || cand.head.dynamic != selected.head.dynamic
        || cand.root_progress != selected.root_progress
    {
        return Ok(None);
    }
    // Verify both missing insertions share the same `(symbol, target, after)` result
    // (`MissingEffect::same_result`).
    let find_missing = |h: Head| {
        let mut cur = h.journal;
        while let Some(jid) = cur {
            let n = machine.arena.journal(jid);
            if let Step::Missing {
                symbol,
                target,
                after,
                ..
            } = n.step
            {
                return Some((symbol, target, after));
            }
            cur = n.parent;
        }
        None
    };
    let (fm_c, fm_s) = (find_missing(cand.head), find_missing(selected.head));
    if fm_c == fm_s && fm_c.is_some() {
        return Ok(Some(cand));
    }
    Ok(None)
}

#[derive(Clone, Copy)]
struct KeptStackSpan {
    original_span: (u32, u32),
    replacement_sym: SymbolId,
    replacement_span: (u32, u32),
}

fn matches_kept_terminal_stack_shape(
    language: &crate::language::Language,
    left: &[StackValue],
    right: &[StackValue],
) -> Option<KeptStackSpan> {
    if left.len() != right.len() {
        return None;
    }
    let prefix = left
        .iter()
        .zip(right)
        .take_while(|&(a, b)| same_stack_slot(*a, *b))
        .count();
    let (
        [discarded, replacement, operand, suffix @ ..],
        [original, skipped, peer_operand, peer_suffix @ ..],
    ) = (&left[prefix..], &right[prefix..])
    else {
        return None;
    };
    let mut same_operand = *peer_operand;
    same_operand.state = operand.state;
    if prefix <= 1
        || original.flags & FLAG_EXTRA != 0
        || replacement.flags & FLAG_EXTRA != 0
        || original.symbol == replacement.symbol
        || original.span.0 >= original.span.1
        || original.span.1 > replacement.span.0
        || !language.lexer.string_token(original.symbol)
        || !language.lexer.string_token(replacement.symbol)
        || discarded.flags & FLAG_EXTRA == 0
        || skipped.flags & FLAG_EXTRA == 0
        || discarded.symbol != ERROR
        || skipped.symbol != ERROR
        || discarded.span != original.span
        || skipped.span != replacement.span
        || !same_stack_slot(*operand, same_operand)
        || suffix.is_empty()
        || !suffix.iter().zip(peer_suffix).all(|(a, b)| same_stack_slot(*a, *b))
    {
        return None;
    }
    Some(KeptStackSpan {
        original_span: original.span,
        replacement_sym: replacement.symbol,
        replacement_span: replacement.span,
    })
}

fn journal_confirms_kept_terminal(
    machine: &Machine<'_>,
    failed_journal: Option<JournalId>,
    peer_journal: Option<JournalId>,
    kept: KeptStackSpan,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    // Verify `failed` popped `original` and immediately shifted `replacement`, while `peer`
    // skipped `replacement` inside its return/skip island.
    let Some(failed_steps) =
        extract_journal_steps(machine, failed_journal, None, usize::MAX, pos, work)?
    else {
        return Ok(false);
    };
    let Some(ret_idx) = failed_steps
        .iter()
        .rposition(|s| matches!(s, Step::Return { .. }))
    else {
        return Ok(false);
    };
    let Some(
        [
            Step::Return {
                span: pop_span, ..
            },
            Step::Shift {
                look: shift_look,
                extra: false,
                ..
            },
            ..,
        ],
    ) = failed_steps.get(ret_idx..)
    else {
        return Ok(false);
    };
    if *pop_span != kept.original_span
        || (
            shift_look.token.symbol,
            shift_look.token.start,
            shift_look.token.end,
        ) != (
            kept.replacement_sym,
            kept.replacement_span.0,
            kept.replacement_span.1,
        )
    {
        return Ok(false);
    }
    let mut pcur = peer_journal;
    while let Some(jid) = pcur {
        work.require(pos as usize, 1)?;
        let n = machine.arena.journal(jid);
        match n.step {
            Step::Return {
                span: skip_span, ..
            } if skip_span == kept.replacement_span => return Ok(true),
            Step::Skip { look: sk, .. } if sk.token == shift_look.token => return Ok(true),
            _ => {}
        }
        pcur = n.parent;
    }
    Ok(false)
}

fn keeps_earlier_terminal(
    machine: &Machine<'_>,
    failed: &Frontier,
    peer: &Frontier,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if failed.owner != peer.owner
        || failed.state(machine) != peer.state(machine)
        || failed.head.cursor != peer.head.cursor
        || failed.head.in_extra()
        || peer.head.in_extra()
        || matches!(failed.head.phase, HeadPhase::ErrorMode(_))
        || matches!(peer.head.phase, HeadPhase::ErrorMode(_))
        || failed.cost != peer.cost
        || failed.head.dynamic != peer.head.dynamic
    {
        return Ok(false);
    }
    let pos = failed.head.cursor.pos;
    let left = extract_stack_values(machine, failed.head.stack, pos, work)?;
    let right = extract_stack_values(machine, peer.head.stack, pos, work)?;
    let Some(kept) = matches_kept_terminal_stack_shape(machine.language(), &left, &right) else {
        return Ok(false);
    };
    journal_confirms_kept_terminal(
        machine,
        failed.head.journal,
        peer.head.journal,
        kept,
        pos,
        work,
    )
}

/// True when `look` is a checkpoint-changing tag name immediately after its skipped delimiter
/// (`recover_versions_error.rs:497-500`), so returning an older stack would transplant the opener's
/// scanner push.
pub(in crate::parse::recovery) fn skipped_name_opener(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    head: Head,
    look: Observation,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if look.after.snapshot == head.cursor.snapshot {
        return Ok(false);
    }
    let Some(prev) = last_island_skip(machine, head, work)? else {
        return Ok(false);
    };
    Ok(prev.end == head.cursor.pos && input.skipped_tag_opener(look.token.symbol, prev))
}

/// When an error frontier returns on a hidden scanner-substituted EOF tail whose preceding
/// island skip was a visible non-named marker, split the adjacent error word into the island
/// and retain the remaining scanner tail on the resumed caller
/// (`recover_versions_nomination::retain_word_before_scanner_end`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn retain_word_before_scanner_end(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    failed: &Frontier,
    look: Observation,
    separate_owners: bool,
    has_alt: bool,
    returned: &mut Head,
    candidate_cost: &mut u32,
    return_nodes: &mut u32,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let from = failed.head.cursor;
    let end = look.token.end;
    let language = machine.language();
    if separate_owners
        || look.at_end()
        || look.token.start != from.pos
        || end != input.end_byte()
        || end <= from.pos
        || look.after.snapshot != from.snapshot
        || language.is_visible(look.token.symbol)
        || returned.cursor != from
        || has_alt
        || returned.in_extra()
        || matches!(returned.phase, HeadPhase::ErrorMode(_))
    {
        return Ok(());
    }
    let (top_val, top_parent) = {
        let top_node = machine.arena.stack(returned.stack);
        (top_node.value, top_node.parent)
    };
    let state = top_val.state;
    if !top_val.is_error_node
        || top_val.flags & FLAG_EXTRA == 0
        || top_val.symbol != ERROR
        || top_val.span.1 != from.pos
        || !matches!(
            language.table.actions(state, look.token.symbol),
            [Action::Reduce { .. }]
        )
    {
        return Ok(());
    }
    let Some(ret_jid) = returned.journal else {
        return Ok(());
    };
    let ret_node = machine.arena.journal(ret_jid);
    let Step::Return {
        popped,
        span: ret_span,
        weight,
        keep,
        caller_state,
    } = ret_node.step
    else {
        return Ok(());
    };
    let Some(marker_jid) = ret_node.parent else {
        return Ok(());
    };
    let Step::Skip {
        look: marker_look,
        island,
        extra: false,
    } = machine.arena.journal(marker_jid).step
    else {
        return Ok(());
    };
    let marker = marker_look.token;
    if marker_look.after != from
        || marker.end != from.pos
        || !language.is_visible(marker.symbol)
        || language.is_named(marker.symbol)
    {
        return Ok(());
    }
    let Some((word, remaining)) =
        input.word_at_recovery_stop(state, from, marker, (look.token, look.after))
    else {
        work.require_checkpoint(from.pos as usize)?;
        return Ok(());
    };
    work.require_checkpoint(from.pos as usize)?;
    let Some(word_span_cost) = span_price(source, from.pos, word.token.end, from.pos, work) else {
        work.require_checkpoint(from.pos as usize)?;
        return Ok(());
    };
    let Some(end_span_cost) = span_price(source, from.pos, end, from.pos, work) else {
        work.require_checkpoint(from.pos as usize)?;
        return Ok(());
    };
    let added = TREE.saturating_add(word_span_cost);
    let new_cost = candidate_cost.saturating_add(added);
    if new_cost > failed.effective_cost().saturating_add(end_span_cost) {
        return Ok(());
    }
    // Append the adjacent skipped word into the same island immediately before `Step::Return`.
    let mut updated = *returned;
    updated.journal = Some(marker_jid);
    let word_obs = Observation {
        token: word.token,
        after: word.after,
        receiver: state,
        origin: PublicState::INVALID,
        provenance: ObsOrigin::ErrorLexer,
        keyword_fallback: None,
    };
    machine.record_step(
        &mut updated,
        Step::Skip {
            look: word_obs,
            island,
            extra: false,
        },
    )?;
    machine.record_step(
        &mut updated,
        Step::Return {
            popped,
            span: (ret_span.0, word.token.end),
            weight,
            keep,
            caller_state,
        },
    )?;
    let updated_stack = machine.arena.push_stack(
        top_parent,
        StackValue {
            span: (top_val.span.0, word.token.end),
            err_cost: top_val.err_cost.saturating_add(added),
            ..top_val
        },
    )?;
    updated.stack = updated_stack;
    updated.cursor = word.after;
    updated.look = Some(Observation {
        token: remaining.token,
        after: remaining.after,
        receiver: state,
        origin: top_val.public,
        provenance: ObsOrigin::StateLexer(0),
        keyword_fallback: None,
    });
    *returned = updated;
    *candidate_cost = new_cost;
    *return_nodes = return_nodes.saturating_add(1);
    Ok(())
}

fn find_group_opener(
    machine: &Machine<'_>,
    below_body: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(StackId, StackId)>, Refusal> {
    let (mut scan, mut prev_extra) = (Some(below_body), below_body);
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.parent.is_none() {
            break;
        }
        if n.value.flags & FLAG_EXTRA == 0 {
            if machine.is_paired_opener(n.value.symbol)
                || machine.is_closer_symbol(n.value.symbol)
            {
                return Ok(Some((id, prev_extra)));
            }
            prev_extra = n.parent.unwrap_or(id);
        }
        scan = n.parent;
    }
    Ok(None)
}

struct GroupReturnCtx<'a, 'm, 's, 'i, 'c> {
    machine: &'a Machine<'m>,
    input: &'a mut Input<'s, 'i, 'c>,
    raw: Head,
    raw_tag: PastTag,
    primary_journal: Option<JournalId>,
    token: Token,
    look_after: ProbeCursor,
    work: Work<'a>,
}

impl GroupReturnCtx<'_, '_, '_, '_, '_> {
    fn matches_group(&mut self, past: Head, tag: PastTag) -> Result<bool, Refusal> {
        let pos = self.raw.cursor.pos;
        if tag.owner != self.raw_tag.owner
            || past.cursor != self.raw.cursor
            || past.dynamic != self.raw.dynamic
            || tag.is_twin
            || tag.unowned_alias
        {
            return Ok(false);
        }
        let Some(jid) = past.journal.filter(|&j| Some(j) != self.primary_journal) else {
            return Ok(false);
        };
        let Step::Reduce {
            action: Action::Reduce {
                production,
                child_count: 2..,
            },
            ..
        } = self.machine.arena.journal(jid).step
        else {
            return Ok(false);
        };
        let Some((_, Some(below_body), body)) =
            top_non_extra(self.machine, past.stack, pos, self.work)?
        else {
            return Ok(false);
        };
        let language = self.machine.language();
        if body.symbol != language.productions[production as usize].lhs
            || !language.grammar_is_visible(body.symbol)
            || body.contained_err
            || body.span.0 >= body.span.1
            || body.span.1 > self.token.start
        {
            return Ok(false);
        }
        let Some((open_id, keep_id)) = find_group_opener(self.machine, below_body, pos, self.work)?
        else {
            return Ok(false);
        };
        let open_node = self.machine.arena.stack(open_id);
        let Some(open_parent) = open_node.parent else {
            return Ok(false);
        };
        let (opener, keep_node) = (open_node.value, self.machine.arena.stack(keep_id));
        let depth = self
            .machine
            .arena
            .stack(past.stack)
            .depth_non_extra
            .saturating_sub(keep_node.depth_non_extra);
        let goal = keep_node.value.state;
        if keep_node.depth_non_extra < tag.floor_depth
            || depth >= SUMMARY_DEPTH
            || opener.span.1 > body.span.0
            || !matches!(
                language.table.actions(goal, self.token.symbol),
                [Action::Shift { extra: false, .. }]
            )
            || clean_shifted_opener(
                self.machine,
                self.machine.arena.stack(open_parent).value.state,
                opener,
                true,
                true,
            ) != Some(self.token.symbol)
            || !discarded_matches_body(
                self.machine,
                self.raw.stack,
                below_body,
                body.span,
                pos,
                self.work,
            )?
        {
            return Ok(false);
        }
        observes_held(
            self.input,
            goal,
            self.raw.cursor,
            (self.token, self.look_after),
            self.work,
        )
    }
}

/// Before truncating `pasts` to the version-table room (`recover_versions_finish_cost::retain_completed_group_return`),
/// rotate into `..room` a completed multi-child visible handle whose enclosing paired group is closed
/// by `look` (or a completed multi-child EOF handle at observed end).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn retain_completed_group_return(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    primary_journal: Option<JournalId>,
    pasts: &mut [Head],
    past_tags: &mut [PastTag],
    look: Observation,
    room: usize,
    work: Work<'_>,
) -> Result<(), Refusal> {
    if room < 2 || pasts.len() <= room {
        return Ok(());
    }
    let (raw, raw_tag) = (pasts[0], past_tags[0]);
    let pos = raw.cursor.pos;
    if raw.journal != primary_journal
        || raw_tag.is_twin
        || look.token.start < pos
        || look.after.snapshot != raw.cursor.snapshot
    {
        return Ok(());
    }
    let end = input.end_byte();
    let end_after_sep = look.token.symbol == END
        && (look.token.start, look.token.end, look.after.pos) == (end, end, end)
        && raw.cursor.pos <= end
        && (raw.cursor.pos == end || input.separator_span(raw.cursor.pos, end));
    work.require_checkpoint(pos as usize)?;
    if end_after_sep {
        return retain_completed_eof_handle(machine, primary_journal, pasts, past_tags, room, work);
    }
    let token = look.token;
    if token.start >= token.end
        || !machine.is_closer_symbol(token.symbol)
        || machine.arena.stack(raw.stack).value.state != look.receiver
    {
        return Ok(());
    }
    let mut ctx = GroupReturnCtx {
        machine,
        input,
        raw,
        raw_tag,
        primary_journal,
        token,
        look_after: look.after,
        work,
    };
    for index in 1..pasts.len() {
        ctx.work.require(pos as usize, 1)?;
        if ctx.matches_group(pasts[index], past_tags[index])? {
            if index >= room {
                pasts[room - 1..=index].rotate_right(1);
                past_tags[room - 1..=index].rotate_right(1);
            }
            return Ok(());
        }
    }
    Ok(())
}

fn retain_completed_eof_handle(
    machine: &Machine<'_>,
    primary_journal: Option<JournalId>,
    pasts: &mut [Head],
    past_tags: &mut [PastTag],
    room: usize,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let (language, raw, raw_tag) = (machine.language(), pasts[0], past_tags[0]);
    let pos = raw.cursor.pos;
    let Some((_, _, raw_top)) = top_non_extra(machine, raw.stack, pos, work)? else {
        return Ok(());
    };
    let completes_visible = |past: Head| -> bool {
        let mut cur = past.journal;
        while let Some(jid) = cur {
            if cur == primary_journal {
                break;
            }
            let node = machine.arena.journal(jid);
            if matches!(
                node.step,
                Step::Reduce {
                    action: Action::Reduce {
                        production,
                        child_count: 2..
                    },
                    ..
                } if language.grammar_is_visible(language.productions[production as usize].lhs)
            ) {
                return true;
            }
            cur = node.parent;
        }
        false
    };
    let (mut earliest, mut slot) = (usize::MAX, None);
    for (i, &past) in pasts.iter().enumerate().take(room).skip(1) {
        if completes_visible(past) {
            if let Some((_, Some(below), _)) = top_non_extra(machine, past.stack, pos, work)? {
                earliest = earliest.min(machine.arena.stack(below).depth_non_extra);
            }
        } else {
            slot = Some(i);
        }
    }
    let Some(slot) = slot else { return Ok(()) };
    for index in room..pasts.len() {
        work.require(pos as usize, 1)?;
        let (past, tag) = (pasts[index], past_tags[index]);
        if tag.owner != raw_tag.owner
            || past.cursor != raw.cursor
            || past.dynamic != raw.dynamic
            || tag.is_twin
            || tag.unowned_alias
            || !completes_visible(past)
        {
            continue;
        }
        let Some((_, Some(below_body), body)) = top_non_extra(machine, past.stack, pos, work)?
        else {
            continue;
        };
        if machine.arena.stack(below_body).depth_non_extra >= earliest
            || body.contained_err
            || body.span.0 >= raw_top.span.0
            || body.span.1 != pos
            || machine.arena.stack(below_body).parent.is_none()
        {
            continue;
        }
        if discarded_matches_body(machine, raw.stack, below_body, body.span, pos, work)? {
            pasts[slot..=index].rotate_right(1);
            past_tags[slot..=index].rotate_right(1);
            return Ok(());
        }
    }
    Ok(())
}

fn discarded_matches_body(
    machine: &Machine<'_>,
    raw_stack: StackId,
    below_body: StackId,
    body_span: (u32, u32),
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let (mut cur, mut first_span, mut last_span, mut count) =
        (Some(raw_stack), None, None, 0usize);
    while let Some(id) = cur {
        if id == below_body {
            return Ok(count >= 2
                && first_span
                    .zip(last_span)
                    .is_some_and(|(f, l): ((u32, u32), (u32, u32))| (f.0, l.1) == body_span));
        }
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.value.flags & FLAG_EXTRA == 0 {
            if last_span.is_none() {
                last_span = Some(n.value.span);
            }
            first_span = Some(n.value.span);
            count += 1;
        }
        cur = n.parent;
    }
    Ok(false)
}

/// Mid-stream insertion competitor (`recover_versions_cohort.rs:1371-1406`): compares a
/// prospective `ReturnToCaller` against this round's newly inserted `MISSING` frontier
/// using its `root_progress` visible-node count (plus `+ TREE` discarded marker at empty root).
/// Returns the `StackId` of the sealed enclosure's paired opener when the inserted closer
/// completed an enclosure directly before non-quote ASCII punctuation shifted by the receiver.
pub(in crate::parse::recovery) fn seals_group_before_punctuation(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    inserted: Head,
    pre_stack: StackId,
    look: Observation,
    work: Work<'_>,
) -> Result<Option<StackId>, Refusal> {
    let cursor = inserted.cursor;
    let pos = cursor.pos as usize;
    let language = machine.language();
    if inserted.in_extra()
        || !matches!(inserted.phase, HeadPhase::Normal)
        || look.token.start != cursor.pos
        || look.token.end <= cursor.pos
        || look.after.snapshot != cursor.snapshot
        || !language
            .symbol(look.token.symbol)
            .is_some_and(|info| info.role == SymbolRole::Terminal && info.visible && !info.named)
    {
        return Ok(None);
    }
    let Some(bytes) = input
        .raw_source()
        .and_then(|source| source.get(pos..look.token.end as usize))
    else {
        return Ok(None);
    };
    work.require(pos, bytes.len())?;
    if !bytes
        .iter()
        .all(|byte| byte.is_ascii_punctuation() && !language.scanner.quote_bytes().contains(byte))
    {
        return Ok(None);
    }
    let mut journal = inserted.journal;
    for _ in 0..STEPS {
        let Some(id) = journal else { break };
        work.require(pos, 1)?;
        let record = machine.arena.journal(id);
        let Step::Reduce {
            action:
                Action::Reduce {
                    production,
                    child_count,
                },
            at,
            before,
            ..
        } = record.step
        else {
            break;
        };
        if at != cursor.pos {
            break;
        }
        journal = record.parent;
        let Some(parent) = journal else { break };
        work.require(pos, 1)?;
        let Step::Missing {
            symbol,
            from,
            after,
            ..
        } = machine.arena.journal(parent).step
        else {
            continue;
        };
        let top = machine.arena.stack(before);
        let rule = &language.productions[production as usize];
        if from != cursor
            || after != cursor
            || child_count < 3
            || symbol == look.token.symbol
            || top.parent != Some(pre_stack)
            || !language.grammar_is_visible(rule.lhs)
            || !machine.is_closer_symbol(symbol)
        {
            return Ok(None);
        }
        let Some((_, _, children)) = machine.reduce_handle_summary(
            Head {
                stack: before,
                ..inserted
            },
            child_count,
        )?
        else {
            return Ok(None);
        };
        if !children.first().is_some_and(|opener| {
            opener.span.0 < opener.span.1
                && !opener.contained_err
                && opener.symbol != symbol
                && machine.paired_closer(opener.symbol) == Some(symbol)
        }) {
            return Ok(None);
        }
        let receiver = machine.arena.stack(inserted.stack).value.state;
        if !matches!(
            language.table.actions(receiver, look.token.symbol),
            [Action::Shift { extra: false, .. }]
        ) {
            return Ok(None);
        }
        let observed = input.observe_at(receiver, cursor, Phase::Recover);
        work.require_checkpoint(pos)?;
        if observed != Some((look.token, look.after)) {
            return Ok(None);
        }
        let mut opener_stack = None;
        let mut seen = 0u16;
        let mut cur = Some(before);
        while let Some(id) = cur {
            work.require(pos, 1)?;
            let node = machine.arena.stack(id);
            if node.value.flags & FLAG_EXTRA == 0 {
                seen = seen.saturating_add(1);
                if seen == child_count {
                    opener_stack = (node.value == children[0]).then_some(id);
                    break;
                }
            }
            cur = node.parent;
        }
        return Ok(opener_stack);
    }
    Ok(None)
}

pub(in crate::parse::recovery) fn insertion_competitor(
    machine: &Machine<'_>,
    peer: InsertedPeer,
    live: &[Frontier],
    target: crate::parse::recovery::machine::ReturnTarget,
    symbol: SymbolId,
    work: Work<'_>,
    pos: u32,
) -> Result<Option<(usize, u32, u32)>, Refusal> {
    let Some(nodes) = peer.root_progress else {
        return Ok(None);
    };
    if target.is_empty_root {
        return Ok(Some((peer.host_idx, nodes, TREE)));
    }
    if !matches!(
        crate::parse::actions::action(machine.language(), target.state, symbol),
        Some(Action::Shift { extra: false, .. })
    ) {
        return Ok(None);
    }
    let Some(ins) = live.get(peer.host_idx) else {
        return Ok(None);
    };
    if stack_contains(machine, ins.head.stack, target.caller, pos, work)? {
        return Ok(Some((peer.host_idx, nodes, 0)));
    }
    Ok(None)
}

fn reduce_completed_literal_steps(
    language: &crate::language::Language,
    states: &mut Vec<State>,
    marker: usize,
    pos: u32,
    input: &Input<'_, '_, '_>,
    work: Work<'_>,
) -> Result<Option<Vec<Action>>, Refusal> {
    let mut steps = Vec::new();
    for _ in 0..STEPS {
        work.require(pos as usize, states.len())?;
        let Some(top) = states.iter().rposition(|s| !s.extra) else {
            break;
        };
        if states[marker + 1..].iter().filter(|s| !s.extra).count() == 1
            && language.grammar_is_visible(states[top].symbol)
            && crate::parse::actions::completed_unit_owner(
                language,
                states[top].symbol,
                states[..top]
                    .iter()
                    .rev()
                    .filter(|s| !s.extra)
                    .map(|s| (s.state, s.symbol)),
                None,
                pos,
                input.control(),
                Phase::Recover,
            ) == Some(true)
        {
            return Ok(Some(steps));
        }
        let Some(facts) = potential(language, states[top].state, input.control(), pos) else {
            break;
        };
        let mut viable = facts.reductions.iter().copied().filter(|act| {
            let Action::Reduce {
                production,
                child_count,
            } = *act
            else {
                return false;
            };
            let rule = &language.productions[production as usize];
            let suffix = states[marker + 1..].iter().rev().filter(|s| !s.extra);
            child_count > 0
                && suffix.clone().count() >= usize::from(child_count)
                && suffix.zip(rule.rhs.iter().rev()).all(|(s, &sym)| s.symbol == sym)
        });
        let (Some(act), None) = (viable.next(), viable.next()) else {
            break;
        };
        if reduce(language, states, 0, pos, act, input.control()).is_none() {
            break;
        }
        steps.push(act);
    }
    Ok(None)
}

/// Complete a suffix ending on a repeated literal when the error scanner observes an empty
/// opener at the same frontier (`recover_versions_look::keep_completed_literal`).
pub(super) fn keep_completed_literal(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    head: &mut Head,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let Some(mut look) = head.look else { return Ok(()) };
    let cursor = head.cursor;
    if head.in_extra()
        || look.token.start != look.token.end
        || !input.opens_heredoc(cursor, look.after)
    {
        return Ok(());
    }
    let Some(raw) = input.internal_error_literal(cursor) else {
        return Ok(());
    };
    let symbol = raw.token.symbol;
    let pos = cursor.pos;
    let mut states = extract_states(machine, head.stack, false, pos, work)?;
    let Some(marker) = states.iter().rposition(|s| !s.extra && s.symbol == symbol) else {
        return Ok(());
    };
    let language = machine.language();
    if marker == 0 || language.table.actions(states[marker - 1].state, symbol).is_empty() {
        return Ok(());
    }
    let Some(steps) =
        reduce_completed_literal_steps(language, &mut states, marker, pos, input, work)?
    else {
        return Ok(());
    };
    for act in steps {
        let Some(next) = machine.apply_potential_reduce(*head, act)? else {
            return Ok(());
        };
        *head = next;
    }
    look.token = raw.token;
    look.after = raw.after;
    head.look = Some(look);
    Ok(())
}

/// If a return can consume an empty-answer external token and discard a real suffix,
/// let an insertion also try the next literal at the original cursor
/// (`recover_versions_nomination::separator_after_empty_answer`, e.g. Bash `x=$((i ; 2))`).
fn separator_after_empty_answer(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    primary_root: Head,
    work: Work<'_>,
) -> Result<Option<Observation>, Refusal> {
    let Some(look) = primary_root.look else {
        return Ok(None);
    };
    let cursor = primary_root.cursor;
    if look.token.start != cursor.pos
        || look.token.end != cursor.pos
        || !input.remembers_empty_answer(cursor, look.after)
    {
        return Ok(None);
    }
    if input.recovery_token(look.receiver, cursor).is_some() {
        work.require_checkpoint(cursor.pos as usize)?;
        return Ok(None);
    }
    work.require_checkpoint(cursor.pos as usize)?;
    let floor = machine.floor_of(primary_root);
    let mut cur = machine.arena.stack(primary_root.stack).parent;
    while let Some(id) = cur {
        work.require(cursor.pos as usize, 1)?;
        let node = machine.arena.stack(id);
        let v = node.value;
        if v.flags & FLAG_EXTRA == 0
            && v.span.1 < cursor.pos
            && matches!(
                machine.language().table.actions(v.state, look.token.symbol),
                [Action::Shift { extra: false, .. }]
            )
        {
            let probe = input.recovery_token(v.state, cursor);
            work.require_checkpoint(cursor.pos as usize)?;
            if probe.is_some_and(|p| (p.token, p.after) == (look.token, look.after)) {
                let err_probe = input.recovery_error(cursor, true, None);
                work.require_checkpoint(cursor.pos as usize)?;
                if let Some(ep) = err_probe
                    && ep.token.start < ep.token.end
                    && ep.after.snapshot == cursor.snapshot
                    && machine.language().lexer.string_token_at(
                        ep.token.symbol,
                        cursor.pos as usize,
                        work,
                    )
                {
                    work.require_checkpoint(cursor.pos as usize)?;
                    return Ok(Some(Observation {
                        token: ep.token,
                        after: ep.after,
                        ..look
                    }));
                }
                work.require_checkpoint(cursor.pos as usize)?;
                return Ok(None);
            }
        }
        if Some(id) == floor {
            break;
        }
        cur = node.parent;
    }
    Ok(None)
}

/// Retry mid-stream missing nomination with the next literal after a zero-width empty answer.
pub(in crate::parse::recovery) fn retry_missing_after_empty_answer(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    work: Work<'_>,
    primary_root: Head,
    stored_now: usize,
) -> Result<Option<MissingCandidate>, Refusal> {
    let Some(sep) = separator_after_empty_answer(machine, input, primary_root, work)? else {
        return Ok(None);
    };
    let mut alt_root = primary_root;
    alt_root.look = Some(sep);
    let alt_heads: Vec<Head> = insertion_versions(machine, alt_root, stored_now, false, work)?
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    if alt_heads.is_empty() {
        return Ok(None);
    }
    let mut sep_aborted = false;
    nominate_missing(
        machine,
        input,
        work,
        alt_root,
        &alt_heads,
        &[],
        None,
        stored_now,
        &mut sep_aborted,
    )
}

/// Complete a rejected repeated operator prefix on `head` before nomination
/// (`recover_versions_entry.rs:258-273`).
pub(super) fn complete_rejected_repetition_head(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    head: &mut Head,
    work: Work<'_>,
) -> Result<(), Refusal> {
    if let Some(mut lk) = head.look
        && !lk.at_end()
    {
        let top_val = machine.arena.stack(head.stack).value;
        if top_val.flags & FLAG_EXTRA == 0
            && top_val.state == lk.receiver
            && !top_val.contained_err
            && top_val.span.0 < top_val.span.1
            && top_val.span.1 == head.cursor.pos
            && let Some(repeated) = input.complete_rejected_repetition(
                lk.receiver,
                head.cursor,
                top_val.symbol,
                lk.token,
                lk.after,
            )
        {
            lk.token = repeated.token;
            lk.after = repeated.after;
            head.look = Some(lk);
        }
        work.require_checkpoint(head.cursor.pos as usize)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "compiler"))]
mod paired_insertion_tests {
    use super::{expand_potential_pasts, nominate_missing, seals_group_before_punctuation, stack_contains};
    use crate::Language;
    use crate::control::{Invocation, Phase, Refusal, RefusalKind, Work};
    use crate::dump::dump2;
    use crate::parse::deferred::ProbeCursor;
    use crate::parse::input::Input;
    use crate::parse::{parse, parse_with_control};
    use crate::parse::recovery::facts::RECOVERY_COST;
    use crate::parse::recovery::machine::{Machine, Operator, RecoveryOutcome};

    const GRAMMAR: &str = r#"{
        "name":"completed_pair_probe",
        "rules":{
            "p0":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"SYMBOL","name":"p1"},
                    {"type":"CHOICE","members":[{"type":"STRING","value":":"},{"type":"STRING","value":"q"}]},
                    {"type":"STRING","value":"!"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"$"},
                    {"type":"SYMBOL","name":"p4"}
                ]}
            ]},
            "p1":{"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"SYMBOL","name":"p2"},{"type":"STRING","value":"]"}]},
            "p4":{"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"SYMBOL","name":"p3"},{"type":"STRING","value":"]"}]},
            "p3":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"p2"}},
            "p2":{"type":"PATTERN","value":"[0-9]"}
        }
    }"#;

    const SIBLING_GRAMMAR: &str = r#"{
        "name":"sealed_sibling_enclosure_probe",
        "rules":{
            "p0":{"type":"SEQ","members":[
                {"type":"CHOICE","members":[
                    {"type":"SYMBOL","name":"g"},
                    {"type":"SYMBOL","name":"alt"}
                ]},
                {"type":"CHOICE","members":[{"type":"STRING","value":":"},{"type":"STRING","value":"q"}]},
                {"type":"STRING","value":"!"}
            ]},
            "g":{"type":"SEQ","members":[
                {"type":"STRING","value":"{"},
                {"type":"SYMBOL","name":"kv"},
                {"type":"STRING","value":"}"}
            ]},
            "kv":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"SYMBOL","name":"w"},
                    {"type":"STRING","value":":"},
                    {"type":"SYMBOL","name":"w"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"SYMBOL","name":"w"},
                    {"type":"STRING","value":":"},
                    {"type":"SYMBOL","name":"w"},
                    {"type":"STRING","value":"+"},
                    {"type":"SYMBOL","name":"w"}
                ]}
            ]},
            "alt":{"type":"SEQ","members":[
                {"type":"STRING","value":"$"},
                {"type":"SYMBOL","name":"w"}
            ]},
            "w":{"type":"PATTERN","value":"[0-9]"}
        }
    }"#;

    #[test]
    fn a_completed_pair_only_protects_the_held_punctuation()
    -> Result<(), Box<dyn std::error::Error>> {
        let compiled = crate::compile_grammar_json(GRAMMAR, None)?;
        let loaded = Language::from_bytes(&compiled.to_bytes())?;
        for source in [b"[1:!", b"[1q!"] {
            let punctuation = source[2] == b':';
            assert_eq!(
                dump2(&parse(&compiled, source)),
                dump2(&parse(&loaded, source))
            );
            for language in [&compiled, &loaded] {
                let mut input = Input::with_ranges_and_control(language, source, &[], None)
                    .ok_or("input init failed")?;
                let (mut machine, mut failed) = Machine::start(
                    language,
                    None,
                    ProbeCursor {
                        pos: 0,
                        snapshot: 0,
                    },
                )?;
                for op in [
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                ] {
                    let RecoveryOutcome::Continue(next) = machine.apply(&mut input, failed, op)?
                    else {
                        return Err("fixture action rejected".into());
                    };
                    failed = next;
                }
                let look = failed.look.ok_or("failed lookahead missing")?;
                let work = Work::new(None, Phase::Recover);
                let missing = nominate_missing(
                    &mut machine,
                    &mut input,
                    work,
                    failed,
                    &[failed],
                    &[],
                    None,
                    1,
                    &mut false,
                )?
                .ok_or("paired insertion missing")?;
                assert_eq!(
                    seals_group_before_punctuation(
                        &machine,
                        &mut input,
                        missing.head,
                        missing.pre_stack,
                        look,
                        work,
                    )?
                    .is_some(),
                    punctuation
                );
                if punctuation {
                    let fuel = Invocation::new(0);
                    assert!(matches!(
                        seals_group_before_punctuation(
                            &machine,
                            &mut input,
                            missing.head,
                            missing.pre_stack,
                            look,
                            Work::new(Some(&fuel), Phase::Recover),
                        ),
                        Err(Refusal {
                            kind: RefusalKind::Fuel,
                            ..
                        })
                    ));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn sealed_pair_exposes_opener_to_block_unreduced_sibling_callers()
    -> Result<(), Box<dyn std::error::Error>> {
        let compiled = crate::compile_grammar_json(SIBLING_GRAMMAR, None)?;
        let loaded = Language::from_bytes(&compiled.to_bytes())?;
        for source in [&b"{1:2:!"[..], &b"{1:2q!"[..], &b"$1:!"[..]] {
            assert_eq!(
                dump2(&parse(&compiled, source)),
                dump2(&parse(&loaded, source))
            );
        }
        for language in [&compiled, &loaded] {
            for (source, expect_sealed) in [
                (&b"{1:2:!"[..], true),
                (&b"{1:2q!"[..], false),
            ] {
                let mut input = Input::with_ranges_and_control(language, source, &[], None)
                    .ok_or("input init failed")?;
                let (mut machine, mut failed) = Machine::start(
                    language,
                    None,
                    ProbeCursor {
                        pos: 0,
                        snapshot: 0,
                    },
                )?;
                for op in [
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                ] {
                    let RecoveryOutcome::Continue(next) = machine.apply(&mut input, failed, op)?
                    else {
                        return Err("fixture action rejected".into());
                    };
                    failed = next;
                }
                let look = failed.look.ok_or("failed lookahead missing")?;
                let work = Work::new(None, Phase::Recover);
                let pasts: Vec<_> = expand_potential_pasts(
                    &mut machine,
                    &input,
                    work,
                    failed,
                    16,
                    false,
                    1,
                    &[],
                    None,
                    RECOVERY_COST,
                )?
                .into_iter()
                .map(|(h, ..)| h)
                .collect();
                assert!(pasts.len() >= 2, "expected unreduced + reduced pasts");
                let sibling_colon = machine
                    .arena
                    .stack(pasts[0].stack)
                    .parent
                    .ok_or("missing colon frame")?;
                let sibling_at_a = machine
                    .arena
                    .stack(sibling_colon)
                    .parent
                    .ok_or("missing first operand frame")?;
                let missing = nominate_missing(
                    &mut machine,
                    &mut input,
                    work,
                    failed,
                    &pasts,
                    &[],
                    None,
                    1,
                    &mut false,
                )?
                .ok_or("paired insertion missing")?;
                let sealed = seals_group_before_punctuation(
                    &machine,
                    &mut input,
                    missing.head,
                    missing.pre_stack,
                    look,
                    work,
                )?;
                assert_eq!(sealed.is_some(), expect_sealed);
                if let Some(opener) = sealed {
                    assert!(!stack_contains(&machine, missing.pre_stack, sibling_at_a, 4, work)?);
                    assert!(stack_contains(&machine, sibling_at_a, opener, 4, work)?);
                }
            }
        }
        assert!(matches!(
            parse_with_control(&loaded, b"{1:2:!", &[], None, &Invocation::new(1)),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        Ok(())
    }
}
