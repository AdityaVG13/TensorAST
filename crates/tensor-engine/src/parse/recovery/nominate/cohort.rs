//! Deferred cohort capture, anticipated error-return witnesses, joint cohort
//! conflict resolution, return ordering, and completed-repair return selection.
//! Imports only `super::{missing, potential}` (zero dep on `repair`).

use super::missing::collect_return_targets;
use super::potential::has_repaired_unit_above;
use crate::control::{Refusal, Work};
use crate::language::ERROR;
use crate::lexer::Token;
use crate::parse::deferred::{ProbeCursor, ProbeToken, plan as deferred_plan};
use crate::parse::input::Input;
use crate::parse::recovery::dag;
use crate::parse::recovery::eof::{
    TrialEnd, extract_stack_entries, journal_reduce_actions, reduce_sim_states, trial_return_end,
};
use crate::parse::recovery::facts::{State, reduce};
use crate::parse::recovery::frontier::{Frontier, PastTag};
use crate::parse::recovery::machine::{
    Head, HeadPhase, IslandId, Machine, ObsOrigin, Observation, Operator, RecoveryOutcome,
    ReturnTarget, StackId,
};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;
use std::ops::Range;

/// Round-start snapshot of an active normal frontier (or an anticipated error-return
/// witness with `born: true`) used by `parked_return`, `parked_shift_after_units`,
/// and lazy `resolve_cohort_action` (`recover_versions_cohort::Past`).
#[derive(Clone)]
pub(in crate::parse::recovery) struct CohortPast {
    pub owner: usize,
    pub head: Head,
    pub cursor: ProbeCursor,
    pub look: Option<Observation>,
    pub cost: u32,
    pub dynamic: i32,
    pub nodes: u32,
    pub born: bool,
    pub nominees: Range<usize>,
}

struct CohortWitnessCtx<'a, 'm, 's, 'i, 'c> {
    machine: &'a mut Machine<'m>,
    input: &'a mut Input<'s, 'i, 'c>,
    source: &'a [u8],
    live: &'a [Frontier],
    finished: &'a Option<(Frontier, bool)>,
    separate_owners: bool,
    work: Work<'a>,
}

impl CohortWitnessCtx<'_, '_, '_, '_, '_> {
    fn find_coalescing_alt_return(
        &mut self,
        f: &Frontier,
        pasts_slice: &[Head],
        target: ReturnTarget,
        initial: (Head, u32, u32, u32),
    ) -> Result<(Head, u32, u32, u32, bool), Refusal> {
        let pos = f.head.cursor.pos;
        let (mut best_head, mut best_cost, mut best_pop, mut best_start) = initial;
        let mut has_alt = false;
        for (alt_idx, &alt_past) in pasts_slice.iter().enumerate() {
            if alt_idx == target.past_idx {
                continue;
            }
            let alt_top = self.machine.arena.stack(alt_past.stack);
            if alt_top.depth_non_extra < target.depth {
                continue;
            }
            let want_depth = alt_top.depth_non_extra - target.depth;
            let Some(alt_caller) = find_alt_caller_at_depth(
                self.machine,
                alt_past.stack,
                want_depth,
                target.state,
                pos,
                self.work,
            )?
            else {
                continue;
            };
            let alt_caller_val = self.machine.arena.stack(alt_caller).value;
            if alt_caller_val.flags & FLAG_EXTRA == 0 || alt_caller_val.symbol != ERROR {
                continue;
            }
            if !has_repaired_unit_above(self.machine, alt_past.stack, alt_caller, pos, self.work, None)?
            {
                continue;
            }
            if let Some((alt_ret, alt_cost, alt_pop, alt_start)) = self
                .machine
                .return_with_island_unchecked(
                    self.source,
                    alt_past,
                    alt_caller,
                    f.cost,
                    f.island_span,
                    f.island_trees,
                )?
                && (alt_cost < best_cost
                    || (alt_cost == best_cost && alt_ret.dynamic > best_head.dynamic))
            {
                best_head = alt_ret;
                best_cost = alt_cost;
                best_pop = alt_pop;
                best_start = alt_start;
                has_alt = true;
            }
        }
        Ok((best_head, best_cost, best_pop, best_start, has_alt))
    }

    /// Tree-free capacity witness for the repair head an `ErrorMode` frontier will introduce on
    /// this same token round (`recover_versions_error::anticipated_head`).
    fn anticipated_head(
        &mut self,
        index: usize,
        cohort: &[CohortPast],
        target_cache: &mut Vec<(IslandId, Vec<ReturnTarget>)>,
    ) -> Result<Option<CohortPast>, Refusal> {
        let f = &self.live[index];
        let Some((island_id, look)) = observe_error_frontier_look(self.machine, self.input, f)?
        else {
            return Ok(None);
        };
        let cursor = f.head.cursor;
        let pos = cursor.pos;
        let symbol = look.token.symbol;
        let cache_pos = cached_return_targets(
            self.machine,
            f,
            island_id,
            self.separate_owners,
            target_cache,
            self.work,
            pos,
        )?;
        let allow_depth_zero = f.island_skips > 0;
        let targets = dag::return_offers(
            self.machine, f, look, &target_cache[cache_pos].1, self.separate_owners, self.work,
        )?;
        let Some(target) = targets.iter()
            .copied()
            .find(|t| {
                (allow_depth_zero || t.depth > 0)
                    && t.end_pos != pos
                    && !self.machine.language().table.actions(t.state, symbol).is_empty()
            })
        else {
            return Ok(None);
        };
        if self
            .live
            .iter()
            .any(|v| !v.in_error() && v.state(self.machine) == target.state && v.head.cursor == cursor)
        {
            return Ok(None);
        }
        let pasts_slice: Vec<Head> = f
            .pasts
            .iter()
            .map(|p| Head {
                cursor,
                look: Some(look),
                phase: f.head.phase,
                ..*p
            })
            .collect();
        let targets = targets.as_ref();
        self.work.require(pos as usize, 1)?;
        let Some(&base_past) = pasts_slice.get(target.past_idx) else {
            return Ok(None);
        };
        let Some(initial) = self.machine.return_with_island_unchecked(
            self.source,
            base_past,
            target.caller,
            f.cost,
            f.island_span,
            f.island_trees,
        )?
        else {
            return Ok(None);
        };
        let tag = f
            .past_tags
            .get(target.past_idx)
            .copied()
            .unwrap_or(PastTag {
                owner: f.owner,
                origin: f.origin,
                is_twin: false,
                unowned_alias: false,
                floor_depth: 0,
            });
        // Check coalescing sibling pasts (`recovered_head` with `coalesce = true`).
        let (best_head, best_cost, best_pop, best_start, has_alt) =
            self.find_coalescing_alt_return(f, &pasts_slice, target, initial)?;
        if has_alt {
            return Ok(None);
        }
        let (final_head, final_cost, _, _, _) = completed_repair_return(
            self.machine,
            self.input,
            self.source,
            self.work,
            self.live,
            index,
            self.finished,
            cohort,
            &pasts_slice,
            targets,
            target,
            look,
            (best_head, best_cost, best_pop, best_start, tag),
        )?;
        let priced_out = dag::better_exists(
            self.machine,
            self.input,
            self.live,
            self.finished,
            index,
            final_cost,
            pos,
            None,
            None,
            self.work,
        )?;
        if priced_out {
            return Ok(None);
        }
        let nodes = anticipated_witness_nodes(f, target, tag, self.separate_owners);
        Ok(Some(CohortPast {
            owner: usize::MAX - index,
            head: final_head,
            cursor: final_head.cursor,
            look: None,
            cost: final_cost,
            dynamic: final_head.dynamic,
            nodes,
            born: true,
            nominees: 0..0,
        }))
    }
}

/// Capture all active normal frontiers for this round's deferred cohort, plus any
/// anticipated error-return witnesses when at least two normal peers are already present
/// (`recover_versions_cohort::capture_cohort` + `recover_versions_error::anticipated_head`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn capture_cohort(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    live: &[Frontier],
    finished: &Option<(Frontier, bool)>,
    separate_owners: bool,
    cohort: &mut Vec<CohortPast>,
    target_cache: &mut Vec<(IslandId, Vec<ReturnTarget>)>,
    work: Work<'_>,
) -> Result<(), Refusal> {
    cohort.clear();
    if live.len() < 2 {
        return Ok(());
    }
    for (owner, f) in live.iter().enumerate() {
        if !matches!(f.head.phase, HeadPhase::Normal) || f.head.in_extra() {
            continue;
        }
        work.require(f.head.cursor.pos as usize, 1)?;
        cohort.push(CohortPast {
            owner,
            head: f.head,
            cursor: f.head.cursor,
            look: f.head.look,
            cost: f.effective_cost(),
            dynamic: f.head.dynamic,
            nodes: f.nodes,
            born: false,
            nominees: 0..0,
        });
    }
    if cohort.len() < 2 {
        return Ok(());
    }
    let mut ctx = CohortWitnessCtx {
        machine,
        input,
        source,
        live,
        finished,
        separate_owners,
        work,
    };
    for index in 0..live.len() {
        if let Some(witness) = ctx.anticipated_head(index, cohort, target_cache)? {
            cohort.push(witness);
        }
    }
    Ok(())
}

/// Record the range of live indices nominated by error frontier `source_idx` during this round
/// (`recover_versions_cohort::record_nominees`).
pub(in crate::parse::recovery) fn record_nominees(
    cohort: &mut [CohortPast],
    source_idx: usize,
    nominees: Range<usize>,
) {
    if let Some(past) = cohort
        .iter_mut()
        .find(|p| p.born && p.owner == usize::MAX - source_idx)
    {
        past.nominees = nominees;
    }
}

fn observe_error_frontier_look(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    f: &Frontier,
) -> Result<Option<(IslandId, Observation)>, Refusal> {
    let HeadPhase::ErrorMode(island_id) = f.head.phase else {
        return Ok(None);
    };
    if f.head.in_extra() || f.pasts.is_empty() {
        return Ok(None);
    }
    let base0 = f.pasts[0];
    let probe_head = Head {
        stack: base0.stack,
        cursor: f.head.cursor,
        look: None,
        phase: f.head.phase,
        ..f.head
    };
    let look = match machine.apply(input, probe_head, Operator::Observe)? {
        RecoveryOutcome::Continue(obs_head) => match obs_head.look {
            Some(l) => l,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    let symbol = look.token.symbol;
    let base0_state = machine.arena.stack(base0.stack).value.state;
    let is_extra = matches!(
        crate::parse::actions::action(machine.language(), base0_state, symbol),
        Some(Action::Shift { state: target, extra: true }) if target == base0_state
    );
    if is_extra || symbol == crate::language::END || symbol == ERROR {
        return Ok(None);
    }
    Ok(Some((island_id, look)))
}

fn cached_return_targets(
    machine: &Machine<'_>,
    f: &Frontier,
    island_id: IslandId,
    separate_owners: bool,
    target_cache: &mut Vec<(IslandId, Vec<ReturnTarget>)>,
    work: Work<'_>,
    pos: u32,
) -> Result<usize, Refusal> {
    if let Some(p) = target_cache.iter().position(|(id, _)| *id == island_id) {
        return Ok(p);
    }
    let computed = collect_return_targets(
        machine,
        &f.pasts,
        None,
        &f.past_tags,
        f.owner,
        separate_owners,
        true,
        false,
        f.public_leaf,
        work,
        pos,
    )?;
    if target_cache.len() >= 16 {
        target_cache.clear();
    }
    target_cache.push((island_id, computed));
    Ok(target_cache.len() - 1)
}

fn find_alt_caller_at_depth(
    machine: &Machine<'_>,
    start: StackId,
    want_depth: usize,
    target_state: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<StackId>, Refusal> {
    let mut cur = start;
    while let Some(p) = machine.arena.stack(cur).parent {
        work.require(pos as usize, 1)?;
        let pn = machine.arena.stack(p);
        if pn.depth_non_extra == want_depth && pn.value.flags & FLAG_EXTRA == 0 {
            return Ok((pn.value.state == target_state && pn.value.span.1 != pos).then_some(p));
        }
        if pn.depth_non_extra < want_depth {
            break;
        }
        cur = p;
    }
    Ok(None)
}

fn anticipated_witness_nodes(
    f: &Frontier,
    target: ReturnTarget,
    tag: PastTag,
    separate_owners: bool,
) -> u32 {
    if !separate_owners {
        f.island_skips.saturating_add(1)
    } else if target.depth == 0
        && tag.owner == f.owner
        && f.island_skips > 0
        && f.past_tags.iter().all(|pt| pt.owner == tag.owner)
    {
        f.nodes
    } else {
        1
    }
}

/// Align a round-start cohort snapshot forward to `to` via unambiguous shifts and reductions
/// (`recover_versions_cohort::Past::aligned`). Preserves `cur.look` across reductions so
/// reduction chains never re-lex or loop.
struct MaterializedPast {
    owner: usize,
    states: Vec<State>,
    cursor: ProbeCursor,
    look: Option<Observation>,
    cost: u32,
    dynamic: i32,
    nodes: u32,
    born: bool,
    nominees: Range<usize>,
}

type CohortSeed<'a> = (
    &'a [State],
    ProbeCursor,
    u32,
    i32,
    bool,
    Option<u32>,
);

enum AlignStep {
    Reached,
    Continue,
    Abort,
}

fn cohort_past_observation(
    input: &mut Input<'_, '_, '_>,
    state: StateId,
    look: Option<Observation>,
    cursor: ProbeCursor,
    checkpoint_pos: u32,
    work: Work<'_>,
) -> Result<Option<(Token, ProbeCursor)>, Refusal> {
    if let Some(h) = look {
        return Ok(Some((h.token, h.after)));
    }
    let res = input.recovery_token(state, cursor);
    work.require_checkpoint(checkpoint_pos as usize)?;
    Ok(res.map(|p| (p.token, p.after)))
}

fn step_align_cohort_past(
    language: &crate::language::Language,
    cur: &mut MaterializedPast,
    state: StateId,
    look: Observation,
    to: ProbeCursor,
    work: Work<'_>,
) -> Result<AlignStep, Refusal> {
    match crate::parse::actions::action(language, state, look.token.symbol) {
        Some(Action::Shift {
            state: target,
            extra,
        }) if (!extra || target == state)
            && look.after.pos > cur.cursor.pos
            && look.after.pos <= to.pos =>
        {
            let visible = u32::from(language.is_visible(look.token.symbol));
            cur.states.push(State {
                state: target,
                symbol: look.token.symbol,
                extra,
                start: look.token.start,
                end: look.token.end,
                cost: if extra { 0 } else { visible },
                has_error: false,
                empty_end: (look.token.end == look.token.start).then_some(look.token.end),
            });
            cur.nodes = cur.nodes.saturating_add(visible);
            cur.cursor = look.after;
            cur.look = None;
            Ok(if cur.cursor == to {
                AlignStep::Reached
            } else {
                AlignStep::Continue
            })
        }
        Some(
            act @ Action::Reduce {
                production,
                child_count: _,
            },
        ) => {
            if !reduce_sim_states(language, &mut cur.states, 0, cur.cursor.pos, act, true, work)? {
                return Ok(AlignStep::Abort);
            }
            if let Some(rule) = language.productions.get(production as usize) {
                cur.dynamic = cur.dynamic.saturating_add(rule.dynamic_precedence);
                let mut vis = u32::from(language.is_visible(rule.lhs));
                for c in &rule.children {
                    if let Some(alias) = c.alias
                        && language.is_visible(alias)
                    {
                        vis = vis.saturating_add(1);
                    }
                }
                cur.nodes = cur.nodes.saturating_add(vis);
            }
            cur.look = Some(look);
            Ok(AlignStep::Continue)
        }
        _ => Ok(AlignStep::Abort),
    }
}

fn align_cohort_past(
    machine: &Machine<'_>,
    past: &CohortPast,
    input: &mut Input<'_, '_, '_>,
    language: &crate::language::Language,
    to: ProbeCursor,
    work: Work<'_>,
) -> Result<Option<MaterializedPast>, Refusal> {
    if past.cursor.pos > to.pos || to.pos.saturating_sub(past.cursor.pos) > 512 {
        return Ok(None);
    }
    let mut cur = MaterializedPast {
        owner: past.owner,
        states: machine.stack_to_states(past.head)?,
        cursor: past.cursor,
        look: past.look,
        cost: past.cost,
        dynamic: past.dynamic,
        nodes: past.nodes,
        born: past.born,
        nominees: past.nominees.clone(),
    };
    if cur.cursor == to {
        return Ok(Some(cur));
    }
    for _ in 0..64 {
        work.require(cur.cursor.pos as usize, 1)?;
        let Some(state) = cur.states.iter().rev().find(|s| !s.extra).map(|s| s.state) else {
            return Ok(None);
        };
        let look = if let Some(held) = cur.look {
            held
        } else {
            let Some((token, after)) =
                cohort_past_observation(input, state, None, cur.cursor, cur.cursor.pos, work)?
            else {
                return Ok(None);
            };
            Observation {
                token,
                after,
                receiver: state,
                origin: PublicState::INVALID,
                provenance: ObsOrigin::StateLexer(0),
                keyword_fallback: None,
            }
        };
        match step_align_cohort_past(language, &mut cur, state, look, to, work)? {
            AlignStep::Reached => return Ok(Some(cur)),
            AlignStep::Continue => {}
            AlignStep::Abort => return Ok(None),
        }
    }
    Ok(None)
}

struct CohortAlignCtx<'a, 'b, 'm, 's, 'i, 'c> {
    machine: &'b Machine<'m>,
    input: &'a mut Input<'s, 'i, 'c>,
    current: &'b Frontier,
    index: usize,
    states: &'b [State],
    look: Observation,
    separate_owners: bool,
    work: Work<'b>,
}

impl<'b> CohortAlignCtx<'_, 'b, '_, '_, '_, '_> {
    /// True when a newly nominated frontier `current` at `index` matches an anticipated
    /// `born: true` witness in the round's cohort (`recover_versions_cohort::anticipated_matches`).
    fn anticipated_matches(&self, past: &MaterializedPast) -> Result<bool, Refusal> {
        if !past.born
            || past.cursor != self.current.head.cursor
            || past.cost != self.current.effective_cost()
        {
            return Ok(false);
        }
        let pos = self.current.head.cursor.pos;
        let language = self.machine.language();
        self.work.require(pos as usize, past.states.len().max(1))?;
        let mut expected = past.states.clone();
        let mut dynamic = past.dynamic;
        let limit = language.table.state_count().min(256);
        for _ in 0..limit {
            self.work
                .require(pos as usize, expected.len().saturating_add(1))?;
            let sibling = self.separate_owners
                && past.nominees.contains(&self.index)
                && expected
                    .iter()
                    .rev()
                    .take_while(|s| s.extra)
                    .eq(self.states.iter().rev().take_while(|s| s.extra))
                && expected.iter().rev().find(|s| !s.extra)
                    == self.states.iter().rev().find(|s| !s.extra);
            if (expected == self.states || sibling) && dynamic == self.current.head.dynamic {
                return Ok(true);
            }
            let Some(top) = expected.last() else {
                return Ok(false);
            };
            let Some(action @ Action::Reduce { production, .. }) =
                crate::parse::actions::action(language, top.state, self.look.token.symbol)
            else {
                return Ok(false);
            };
            let Some(rule) = language.productions.get(production as usize) else {
                return Ok(false);
            };
            dynamic = dynamic.saturating_add(rule.dynamic_precedence);
            if reduce(language, &mut expected, 0, pos, action, self.work.control()).is_none() {
                self.work.require_checkpoint(pos as usize)?;
                return Ok(false);
            }
        }
        Ok(false)
    }

    fn build_seeds(
        &mut self,
        aligned: &'b [MaterializedPast],
    ) -> Result<Option<(Vec<CohortSeed<'b>>, usize)>, Refusal> {
        let mut seeds = Vec::with_capacity(aligned.len());
        let mut target = None;
        for past in aligned {
            let observed = if let Some(held) = past.look {
                (held.token, held.after)
            } else {
                let Some(st) = past.states.iter().rev().find(|s| !s.extra).map(|s| s.state)
                else {
                    return Ok(None);
                };
                let Some(obs) = cohort_past_observation(
                    self.input,
                    st,
                    None,
                    past.cursor,
                    self.current.head.cursor.pos,
                    self.work,
                )?
                else {
                    return Ok(None);
                };
                obs
            };
            if observed != (self.look.token, self.look.after) {
                return Ok(None);
            }
            let is_target = past.owner == self.index || self.anticipated_matches(past)?;
            let (seed_states, cost, dynamic, nodes) = if is_target {
                if target.replace(seeds.len()).is_some() {
                    return Ok(None);
                }
                (
                    self.states,
                    self.current.effective_cost(),
                    self.current.head.dynamic,
                    self.current.nodes,
                )
            } else {
                (past.states.as_slice(), past.cost, past.dynamic, past.nodes)
            };
            seeds.push((
                seed_states,
                past.cursor,
                cost,
                dynamic,
                past.born,
                self.separate_owners.then_some(nodes),
            ));
        }
        if seeds.len() < 2 {
            return Ok(None);
        }
        Ok(target.map(|t| (seeds, t)))
    }
}

/// Resolve a `Deferred` conflict jointly across all active frontiers in the current cohort
/// (`recover_versions_cohort::cohort_action`). Returns:
/// - `Ok(Some(Some(action)))` when the cohort chose `action`,
/// - `Ok(Some(None))` when the cohort explicitly rejected this frontier,
/// - `Ok(None)` when no cohort decision applies (caller falls back to `decide_owner`).
#[allow(clippy::too_many_arguments, clippy::option_option)]
pub(in crate::parse::recovery) fn resolve_cohort_action(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    live: &[Frontier],
    cohort: &[CohortPast],
    index: usize,
    look: Observation,
    decision: u32,
    separate_owners: bool,
    work: Work<'_>,
) -> Result<Option<Option<Action>>, Refusal> {
    let current = &live[index];
    if current.head.in_extra()
        || machine.floor_of(current.head).is_some()
        || (cohort.len() < 2 && !input.has_cohort_cache())
    {
        return Ok(None);
    }
    let states = machine.stack_to_states(current.head)?;
    if let Some(cached) = input.cached_cohort(
        decision,
        look.after,
        &states,
        current.effective_cost(),
        i64::from(current.head.dynamic),
    ) {
        work.require_checkpoint(current.head.cursor.pos as usize)?;
        return Ok(Some(Some(cached)));
    }
    work.require_checkpoint(current.head.cursor.pos as usize)?;
    if cohort.len() < 2 {
        return Ok(None);
    }
    let language = machine.language();
    let mut aligned = Vec::new();
    for past in cohort {
        if past.cursor.pos <= current.head.cursor.pos {
            let Some(al) =
                align_cohort_past(machine, past, input, language, current.head.cursor, work)?
            else {
                return Ok(None);
            };
            aligned.push(al);
        }
    }
    if aligned.len() < 2 {
        return Ok(None);
    }
    let Some((seeds, target)) = CohortAlignCtx {
        machine,
        input,
        current,
        index,
        states: &states,
        look,
        separate_owners,
        work,
    }
    .build_seeds(&aligned)?
    else {
        return Ok(None);
    };
    let res = input.decide_cohort(
        ProbeToken {
            token: look.token,
            after: look.after,
            extras: 0,
        },
        &seeds,
    );
    work.require_checkpoint(current.head.cursor.pos as usize)?;
    let Some((actions, width)) = res else {
        return Ok(None);
    };
    if let Some((from, token, after, width)) = width {
        machine.record_cohort_width(from, token, after, width);
    }
    if let Some(actions) = actions {
        return Ok(actions.get(target).copied());
    }
    let cached = input.cached_cohort(
        decision,
        look.after,
        &states,
        current.effective_cost(),
        i64::from(current.head.dynamic),
    );
    work.require_checkpoint(current.head.cursor.pos as usize)?;
    Ok(cached.map(Some))
}

/// Keep the captured caller order when two provisional completions of one visible symbol
/// disagree on which observed prefix belongs to that symbol (`recover_versions_finish_cost::order_captured_returns`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn order_captured_returns(
    machine: &Machine<'_>,
    raw_stack: StackId,
    origin_pos: u32,
    pasts: &[Head],
    past_tags: &[PastTag],
    targets: &mut [ReturnTarget],
    work: Work<'_>,
    pos: u32,
) -> Result<(), Refusal> {
    let Some((raw, projected)) = pasts.split_first() else {
        return Ok(());
    };
    if raw.stack != raw_stack || projected.len() < 2 {
        return Ok(());
    }
    let language = machine.language();
    let raw_owner = past_tags.first().map_or(0, |t| t.owner);
    let raw_cursor = raw.cursor;
    let completion = |idx: usize, past: &Head| {
        let top = machine.arena.stack(past.stack).value;
        (past.stack != raw_stack
            && past_tags.get(idx + 1).is_some_and(|t| t.owner == raw_owner)
            && past.cursor == raw_cursor
            && top.flags & FLAG_EXTRA == 0
            && top.span.1 == origin_pos
            && language.grammar_is_visible(top.symbol))
        .then_some(top)
    };
    let mut disagree = false;
    for (i, past) in projected.iter().enumerate() {
        work.require(pos as usize, 1)?;
        if let Some(top) = completion(i, past)
            && projected[i + 1..].iter().enumerate().any(|(j, peer)| {
                completion(i + 1 + j, peer)
                    .is_some_and(|p| p.symbol == top.symbol && p.span.0 != top.span.0)
            })
        {
            disagree = true;
            break;
        }
    }
    if !disagree {
        return Ok(());
    }
    let raw_top_depth = machine.arena.stack(raw.stack).depth_non_extra;
    let raw_entries = extract_stack_entries(machine, raw.stack, false, pos, work)?;
    work.require(pos as usize, targets.len())?;
    targets.sort_by_cached_key(|entry| {
        let depth = entry.depth;
        let rank = if entry.past_idx > 0
            && let Some(past) = pasts.get(entry.past_idx)
            && past.stack != raw_stack
            && past_tags.get(entry.past_idx).is_some_and(|t| t.owner == raw_owner)
            && past.cursor == raw_cursor
            && raw_entries.iter().any(|&(id, _)| id == entry.caller)
        {
            depth.max(raw_top_depth.saturating_sub(machine.arena.stack(entry.caller).depth_non_extra))
        } else {
            depth
        };
        (rank, rank != depth)
    });
    Ok(())
}

fn deferred_plan_hits_target(
    machine: &Machine<'_>,
    stack: StackId,
    decision: u32,
    target: StateId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<bool>, Refusal> {
    let language = machine.language();
    let Some(plan) = deferred_plan(&language.deferred.plans, decision, work.control(), pos) else {
        work.require_checkpoint(pos as usize)?;
        return Ok(None);
    };
    for &action in plan.actions.iter().skip(1) {
        work.require(pos as usize, 1)?;
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            continue;
        };
        let Some(rule) = language.productions.get(production as usize) else {
            continue;
        };
        let mut remaining = child_count;
        let mut scan = Some(stack);
        while let Some(id) = scan {
            work.require(pos as usize, 1)?;
            let node = machine.arena.stack(id);
            if node.value.flags & FLAG_EXTRA == 0 {
                if remaining == 0 {
                    if language.table.goto(node.value.state, rule.lhs) == Some(target) {
                        return Ok(Some(true));
                    }
                    break;
                }
                remaining -= 1;
            }
            scan = node.parent;
        }
    }
    Ok(Some(false))
}

/// True when an earlier cohort frontier is parked on a `Deferred` cell whose non-first
/// reduction arm already occupies `target` (`recover_versions_finish_cost::parked_return`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn parked_return(
    machine: &Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    cohort: &[CohortPast],
    index: usize,
    cursor: ProbeCursor,
    look: Observation,
    target: StateId,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    if !matches!(
        crate::parse::actions::action(language, target, look.token.symbol),
        Some(Action::Shift { extra: false, .. })
    ) {
        return Ok(false);
    }
    for past in cohort {
        work.require(cursor.pos as usize, 1)?;
        if past.cursor != cursor || past.owner >= index {
            continue;
        }
        let state = machine.arena.stack(past.head.stack).value.state;
        let Some(Action::Deferred { decision }) =
            crate::parse::actions::action(language, state, look.token.symbol)
        else {
            continue;
        };
        let Some(observed) =
            cohort_past_observation(input, state, past.look, cursor, cursor.pos, work)?
        else {
            continue;
        };
        if observed != (look.token, look.after) {
            continue;
        }
        match deferred_plan_hits_target(machine, past.head.stack, decision, target, cursor.pos, work)?
        {
            None => return Ok(false),
            Some(true) => return Ok(true),
            Some(false) => {}
        }
    }
    Ok(false)
}

type CompletedRepairAlt = (Head, u32, u32, u32, PastTag);

struct CompletedRepairCtx<'a, 'm, 's, 'i, 'c> {
    machine: &'a mut Machine<'m>,
    input: &'a mut Input<'s, 'i, 'c>,
    source: &'a [u8],
    work: Work<'a>,
    live: &'a [Frontier],
    index: usize,
    finished: &'a Option<(Frontier, bool)>,
    cohort: &'a [CohortPast],
    pasts: &'a [Head],
    entry: ReturnTarget,
    look: Observation,
    base_owner: usize,
    base_chain: &'a [Action],
}

impl CompletedRepairCtx<'_, '_, '_, '_, '_> {
    fn eval_candidate(
        &mut self,
        other: ReturnTarget,
        best: &CompletedRepairAlt,
    ) -> Result<Option<CompletedRepairAlt>, Refusal> {
        let cursor = self.live[self.index].head.cursor;
        if other.depth < self.entry.depth
            || other.state == self.entry.state
            || other.end_pos >= self.entry.end_pos
        {
            return Ok(None);
        }
        let Some(&from) = self.pasts.get(other.past_idx) else {
            return Ok(None);
        };
        let from_tag = self.live[self.index]
            .past_tags
            .get(other.past_idx)
            .copied()
            .unwrap_or(PastTag {
                owner: self.live[self.index].owner,
                origin: self.live[self.index].origin,
                is_twin: false,
                unowned_alias: false,
                floor_depth: 0,
            });
        if from_tag.owner != self.base_owner {
            return Ok(None);
        }
        let from_chain =
            journal_reduce_actions(self.machine, from.journal, None, 32, true, cursor.pos, self.work)?.1;
        if from_chain.len() <= self.base_chain.len() || !from_chain.starts_with(self.base_chain) {
            return Ok(None);
        }
        if !matches!(
            crate::parse::actions::action(self.machine.language(), other.state, self.look.token.symbol),
            Some(Action::Shift { extra: false, .. })
        ) {
            return Ok(None);
        }
        // Check that the discarded suffix above `other.caller` contains a completed repaired
        // visible unit spanning across `entry.end_pos` up to `cursor.pos`.
        if !has_repaired_unit_above(
            self.machine,
            from.stack,
            other.caller,
            cursor.pos,
            self.work,
            Some(self.entry.end_pos),
        )? || self.live.iter().any(|f| {
            !f.in_error()
                && !matches!(f.head.phase, HeadPhase::Halted | HeadPhase::Finished { .. })
                && f.head.cursor == cursor
                && f.state(self.machine) == other.state
        }) || parked_return(
            self.machine,
            self.input,
            self.cohort,
            self.index,
            cursor,
            self.look,
            other.state,
            self.work,
        )? {
            return Ok(None);
        }
        let Some((next_head, next_cost, next_pop, next_start)) =
            self.machine.return_with_island_unchecked(
                self.source,
                from,
                other.caller,
                self.live[self.index].cost,
                self.live[self.index].island_span,
                self.live[self.index].island_trees,
            )?
        else {
            return Ok(None);
        };
        let top_caller = self.machine.arena.stack(other.caller).value;
        let coalesces = top_caller.flags & FLAG_EXTRA != 0 && top_caller.symbol == ERROR;
        let preferred = if coalesces {
            next_cost < best.1
        } else {
            trial_return_end(self.machine, self.input, next_head, self.work)? == TrialEnd::Accepted
                && trial_return_end(self.machine, self.input, best.0, self.work)?
                    == TrialEnd::Rejected
        };
        let not_priced_out = !dag::better_exists(
            self.machine,
            self.input,
            self.live,
            self.finished,
            self.index,
            next_cost,
            cursor.pos,
            None,
            None,
            self.work,
        )?;
        if preferred && not_priced_out {
            return Ok(Some((next_head, next_cost, next_pop, next_start, from_tag)));
        }
        Ok(None)
    }
}

/// A pop into an unreduced handle can cut across a completed repair at the same summary depth.
/// A return keeping the repaired unit whole can save another ERROR or prove that the remaining
/// input needs no further repair (`recover_versions_owner::completed_repair_return`).
#[allow(clippy::too_many_arguments)]
pub(in crate::parse::recovery) fn completed_repair_return(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    source: &[u8],
    work: Work<'_>,
    live: &[Frontier],
    index: usize,
    finished: &Option<(Frontier, bool)>,
    cohort: &[CohortPast],
    pasts: &[Head],
    targets: &[ReturnTarget],
    entry: ReturnTarget,
    look: Observation,
    mut best: (Head, u32, u32, u32, PastTag),
) -> Result<(Head, u32, u32, u32, PastTag), Refusal> {
    let cursor = live[index].head.cursor;
    if best.0.in_extra()
        || look.token.start == look.token.end
        || look.after.snapshot != cursor.snapshot
        || !matches!(
            crate::parse::actions::action(machine.language(), entry.state, look.token.symbol),
            Some(Action::Shift { extra: false, .. })
        )
    {
        return Ok(best);
    }
    let Some(&base) = pasts.get(entry.past_idx) else {
        return Ok(best);
    };
    let base_owner = live[index]
        .past_tags
        .get(entry.past_idx)
        .map_or(live[index].owner, |t| t.owner);
    let base_chain =
        journal_reduce_actions(machine, base.journal, None, 32, true, cursor.pos, work)?.1;
    let mut ctx = CompletedRepairCtx {
        machine,
        input,
        source,
        work,
        live,
        index,
        finished,
        cohort,
        pasts,
        entry,
        look,
        base_owner,
        base_chain: &base_chain,
    };
    for &other in targets {
        if other.depth > entry.depth {
            break;
        }
        ctx.work.require(cursor.pos as usize, 1)?;
        if let Some(cand) = ctx.eval_candidate(other, &best)? {
            best = cand;
        }
    }
    Ok(best)
}
