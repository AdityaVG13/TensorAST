//! Error-mode return-target collection, acceptance, pricing, arbitration, and guards.
//!
//! Layer 2 inside `session/` (depends on `context`, `observation`, `padding`).
//! Executes the shallow-first `ReturnToCaller` pass across potential-reduction pasts:
//! filters targets, checks direct/padding/EOF-closer acceptance, reconciles existing
//! normal peers, pre-prices candidates, arbitrates sibling pasts into bounded `alt` twins,
//! enforces post-return invariants, and nominates surviving returned frontiers.

use super::super::dag::{self, ReturnAdmission, ReturnProgress};
use super::super::eof::{
    eof_insertion_competitor, eof_return_from_optional_group, eof_return_with_closer,
    extra_end_prices_out, filter_eof_owners_targets, is_empty_end_return, journal_reduce_actions,
    layout_return_price, prefer_unprojected_eof_past, receives_layout_boundary,
    retain_physical_end, return_to_sibling_caller, rotate_crossed_layout_root, stack_accepts_end,
    stack_contains,
};
use super::super::facts::{MISSING, RECOVERY_COST, TREE};
use super::super::frontier::{
    Frontier, NomineePlacement, PastTag, SessionConfig, progress_dominates, returned_frontier,
};
use super::super::machine::{
    EofOwners, Head, HeadPhase, Machine, Observation, ReturnTarget, StackId, Step, same_line_pop,
    shallow_skip_rejects_opener,
};
use super::super::nominate::{
    CohortPast, collect_return_targets, completed_repair_return, insertion_competitor,
    order_captured_returns, parked_return, passed_caller_closer, record_nominees,
    retain_word_before_scanner_end, seals_group_before_punctuation, single_document_body,
};
use super::super::trace::{self, LawId, RecoveryEvent};
use super::context::{
    ErrorEntryConfig, RoundState, SessionEnv, build_pasts_slice, default_past_tag,
    span_price_or_zero,
};
use super::observation::observed_return_states;
use super::padding::{PaddingReturnCheck, cheaper_word_return, return_through_padding};
use crate::control::{Phase, Refusal, Work};
use crate::language::{END, ERROR, SymbolRole};
use crate::parse::actions::same_node;
use crate::parse::deferred::ProbeCursor;
use crate::table::{Action, StateId};
use crate::tree::FLAG_EXTRA;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepBoundary {
    Midstream,
    PhysicalEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LayoutEndKind {
    None,
    Plain,
    LineBreak,
    Boundary { closing: bool },
}

/// Snapshot of the active error frontier's position, boundary classification, and entry mode
/// shared across the return pass and EOF/skip decision in `error_step`.
#[derive(Clone, Copy)]
pub(super) struct ErrorStepContext {
    pub(super) current_head: Head,
    pub(super) current_state: StateId,
    pub(super) current_cursor: ProbeCursor,
    pub(super) look: Observation,
    step_boundary: StepBoundary,
    layout_end: LayoutEndKind,
    crossed_layout: bool,
    pub(super) permits_pop: bool,
    pub(super) pre_return_live: usize,
    pub(super) config: SessionConfig,
    pub(super) inserted_peer: Option<super::super::frontier::InsertedPeer>,
    pub(super) admission: (usize, usize),
}

impl ErrorStepContext {
    pub(super) fn at_end(&self) -> bool {
        self.step_boundary == StepBoundary::PhysicalEnd
    }

    fn is_layout_end(&self) -> bool {
        self.layout_end != LayoutEndKind::None
    }

    pub(super) fn boundary(&self) -> bool {
        matches!(self.layout_end, LayoutEndKind::Boundary { .. })
    }

    pub(super) fn closing(&self) -> bool {
        matches!(self.layout_end, LayoutEndKind::Boundary { closing: true })
    }

    pub(super) fn line_break(&self) -> bool {
        self.layout_end == LayoutEndKind::LineBreak
    }

    pub(super) fn competes_with_insertion(&self) -> bool {
        self.at_end() && self.inserted_peer.is_some()
    }
}

#[derive(Clone, Copy)]
struct ReturnPassFlags {
    layout_only_tail: bool,
    fresh_error: bool,
    shifted_peer: bool,
    first_new: usize,
}

struct ReturnLoopState {
    admission: ReturnAdmission,
    priced_out: bool,
    first_goal: Option<(StateId, usize)>,
}

impl ReturnLoopState {
    fn offer_return(
        &mut self,
        env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
        state: &mut RoundState,
        pass: &ReturnPassCtx<'_>,
        item: &TargetItem,
        nominee: Frontier,
    ) -> Result<TargetStepAction, Refusal> {
        let cost = nominee.cost;
        let placement = self.admission.offer_return(
            env.machine,
            &mut state.live,
            nominee,
            item.acceptance.observed_line(),
            env.work,
        )?;
        if placement == NomineePlacement::AtCapacity {
            return Ok(TargetStepAction::Continue);
        }
        env.stats.pops_emitted += 1;
        trace::emit(|| RecoveryEvent::ReturnDecision {
            pos: pass.ctx.current_cursor.pos,
            target_state: item.target.state,
            depth: item.target.depth,
            is_empty_root: item.target.is_empty_root,
            cost,
            admitted: true,
            law: LawId::ReturnAdmitted,
        });
        if !pass.ctx.config.separate_owners {
            return Ok(TargetStepAction::Break);
        }
        self.first_goal = Some((item.target.state, item.target.depth));
        Ok(TargetStepAction::Continue)
    }
}

#[derive(Clone, Copy)]
enum ReturnDirectness {
    Indirect,
    Direct {
        observed_line: bool,
        verified_layout_end: bool,
    },
}

#[derive(Clone, Copy)]
struct ReturnAcceptance {
    directness: ReturnDirectness,
    empty_end: bool,
}

impl ReturnAcceptance {
    fn accepts_direct(self) -> bool {
        matches!(self.directness, ReturnDirectness::Direct { .. })
    }

    fn observed_line(self) -> bool {
        matches!(
            self.directness,
            ReturnDirectness::Direct {
                observed_line: true,
                ..
            }
        )
    }

    fn verified_layout_end(self) -> bool {
        matches!(
            self.directness,
            ReturnDirectness::Direct {
                verified_layout_end: true,
                ..
            }
        )
    }
}

struct ReturnCandidate {
    returned: Head,
    cost: u32,
    popped_count: u32,
    ret_start: u32,
    tag: PastTag,
    alt: Option<Box<Frontier>>,
}

enum TargetStepAction {
    Continue,
    Break,
}

enum PriceOutcome {
    Proceed {
        pricing_cost: u32,
        has_live_popped_err: bool,
        insertion: Option<(usize, u32, u32)>,
    },
    Continue,
    Break,
}

/// Immutable per-pass slices and flags shared across every `ReturnTarget` iteration.
struct ReturnPassCtx<'a> {
    index: usize,
    ctx: &'a ErrorStepContext,
    flags: ReturnPassFlags,
    pasts_slice: &'a [Head],
    targets: &'a [ReturnTarget],
    observed_covered: &'a [StateId],
    sealed_pair: Option<(StackId, StackId)>,
}

/// Resolved target-specific descriptor passed across peer, pricing, build, and guard steps.
struct TargetItem {
    base_past: Head,
    target: ReturnTarget,
    tag: PastTag,
    acceptance: ReturnAcceptance,
}

pub(super) fn build_error_step_context(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    pre_return_live: usize,
    obs: (Head, StateId, Observation),
    entry: ErrorEntryConfig<'_>,
) -> ErrorStepContext {
    let (current_head, current_state, look) = obs;
    let current_cursor = current_head.cursor;
    let at_end = look.at_end();
    let is_layout_end = !at_end
        && look.token.start == look.token.end
        && env.machine.is_layout_boundary(look.token.symbol);
    let boundary = is_layout_end && look.after.snapshot != current_cursor.snapshot;
    let scanner = &env.machine.language().scanner;
    let closing = boundary && scanner.is_layout_continuation(look.token.symbol);
    let line_break = is_layout_end
        && !boundary
        && look.after.pos > current_cursor.pos
        && scanner.is_layout_separator(look.token.symbol)
        && env
            .input
            .shifted_line_break(current_cursor.pos, look.after.pos);
    let step_boundary = if at_end {
        StepBoundary::PhysicalEnd
    } else {
        StepBoundary::Midstream
    };
    let layout_end = if !is_layout_end {
        LayoutEndKind::None
    } else if boundary {
        LayoutEndKind::Boundary { closing }
    } else if line_break {
        LayoutEndKind::LineBreak
    } else {
        LayoutEndKind::Plain
    };
    ErrorStepContext {
        current_head,
        current_state,
        current_cursor,
        look,
        step_boundary,
        layout_end,
        crossed_layout: frontier.island_crossings.layout,
        permits_pop: entry.permits_pop,
        pre_return_live,
        config: env.config,
        inserted_peer: entry.inserted_peer,
        admission: entry.admission,
    }
}

fn has_clean_fresh_error_stack(
    machine: &Machine<'_>,
    competes_with_insertion: bool,
    frontier_cost: u32,
    stack: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if !competes_with_insertion || frontier_cost != RECOVERY_COST {
        return Ok(false);
    }
    let mut scan = Some(stack);
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.value.contained_err {
            return Ok(false);
        }
        scan = n.parent;
    }
    Ok(true)
}

fn physical_separator_reopen_caller(
    machine: &Machine<'_>,
    input: &mut crate::parse::input::Input<'_, '_, '_>,
    head: Head,
    origin: ProbeCursor,
    work: Work<'_>,
) -> Result<Option<StackId>, Refusal> {
    let (HeadPhase::ErrorMode(island), Some(look), Some(journal)) =
        (head.phase, head.look, head.journal)
    else {
        return Ok(None);
    };
    let pos = head.cursor.pos;
    let language = machine.language();
    if head.in_extra()
        || look.at_end()
        || pos <= origin.pos
        || look.token.start < pos
        || look.token.end <= look.token.start
        || head.cursor.snapshot != origin.snapshot
        || look.after.snapshot != origin.snapshot
        || input.quote_in_progress(origin)
        || !language
            .symbol(look.token.symbol)
            .is_some_and(|info| info.role == SymbolRole::Terminal && info.visible && !info.named)
    {
        return Ok(None);
    }
    work.require(pos as usize, 1)?;
    let Step::Skip {
        look: skipped,
        island: skipped_in,
        extra: false,
    } = machine.arena.journal(journal).step
    else {
        return Ok(None);
    };
    if skipped_in != island
        || skipped.after != head.cursor
        || skipped.token.start < origin.pos
        || skipped.token.end <= skipped.token.start
        || !machine.is_closer_symbol(skipped.token.symbol)
    {
        return Ok(None);
    }
    let Some(caller) =
        provisional_separator_receiver(machine, head.stack, origin.pos, look.token.symbol, work)?
    else {
        return Ok(None);
    };
    let state = machine.arena.stack(caller).value.state;
    work.require(pos as usize, 1)?;
    let observed = input.observe_at(state, head.cursor, Phase::Recover);
    work.require_checkpoint(pos as usize)?;
    Ok((observed == Some((look.token, look.after))).then_some(caller))
}

fn provisional_separator_receiver(
    machine: &Machine<'_>,
    top: StackId,
    origin_pos: u32,
    physical: crate::language::SymbolId,
    work: Work<'_>,
) -> Result<Option<StackId>, Refusal> {
    let auto_node = machine.arena.stack(top);
    let Some(caller) = auto_node.parent else {
        return Ok(None);
    };
    let auto_val = auto_node.value;
    let caller_val = machine.arena.stack(caller).value;
    let language = machine.language();
    if auto_val.flags != 0
        || auto_val.contained_err
        || auto_val.span != (origin_pos, origin_pos)
        || auto_val.symbol == physical
        || !language
            .symbol(auto_val.symbol)
            .is_some_and(|info| info.role == SymbolRole::External && !info.visible)
        || language.scanner.is_layout(auto_val.symbol)
        || language.scanner.closes_scanner_frame(auto_val.symbol)
        || caller_val.flags & FLAG_EXTRA != 0
        || caller_val.span.1 > origin_pos
        || machine.state_has_shift(auto_val.state)?
    {
        return Ok(None);
    }
    let auto_shift = Action::Shift {
        state: auto_val.state,
        extra: false,
    };
    if !language
        .table
        .actions(caller_val.state, auto_val.symbol)
        .contains(&auto_shift)
    {
        return Ok(None);
    }
    let &[
        Action::Shift {
            state: phys_state,
            extra: false,
        },
    ] = language.table.actions(caller_val.state, physical)
    else {
        return Ok(None);
    };
    let &[
        auto_act @ Action::Reduce {
            production: auto_prod,
            child_count,
        },
    ] = machine.potential_reductions(auto_val.state)?
    else {
        return Ok(None);
    };
    if child_count == 0 {
        return Ok(None);
    }
    let Some(auto_rule) = language.productions.get(auto_prod as usize) else {
        return Ok(None);
    };
    let phys_reds = machine.potential_reductions(phys_state)?;
    work.require(origin_pos as usize, phys_reds.len().saturating_add(1))?;
    let matches_sibling = phys_reds.iter().any(|&phys_act| {
        matches!(
            phys_act,
            Action::Reduce {
                production: phys_prod,
                child_count: phys_cc,
            } if phys_cc == child_count
                && same_node(language, auto_act, phys_act)
                && language
                    .productions
                    .get(phys_prod as usize)
                    .is_some_and(|phys_rule| {
                        phys_rule.dynamic_precedence == auto_rule.dynamic_precedence
                    })
        )
    });
    Ok(matches_sibling.then_some(caller))
}

fn admit_physical_separator_reopen(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    ctx: &ErrorStepContext,
    targets: &mut Vec<ReturnTarget>,
    pasts_len: usize,
) -> Result<(), Refusal> {
    if frontier.island_skips != 1 {
        return Ok(());
    }
    let Some(caller) = physical_separator_reopen_caller(
        env.machine,
        env.input,
        ctx.current_head,
        frontier.island_origin,
        env.work,
    )?
    else {
        return Ok(());
    };
    env.work.require(
        ctx.current_cursor.pos as usize,
        targets.len().saturating_mul(2).saturating_add(1),
    )?;
    let first_depth_zero = targets.iter().position(|target| {
        let owner = frontier
            .past_tags
            .get(target.past_idx)
            .map_or(frontier.owner, |tag| tag.owner);
        owner == frontier.owner && target.depth == 0
    });
    if let Some(existing) = targets.iter().position(|target| target.caller == caller) {
        if let Some(insert_at) = first_depth_zero
            && existing > insert_at
        {
            let target = targets.remove(existing);
            targets.insert(insert_at, target);
        }
        return Ok(());
    }
    let slot = env.machine.arena.stack(caller).value;
    targets.insert(
        first_depth_zero.unwrap_or(targets.len()),
        ReturnTarget {
            depth: 1,
            past_idx: pasts_len,
            caller,
            state: slot.state,
            end_pos: slot.span.1,
            is_empty_root: false,
        },
    );
    Ok(())
}

fn literal_reopen_caller(
    machine: &Machine<'_>,
    input: &mut crate::parse::input::Input<'_, '_, '_>,
    head: Head,
    origin: ProbeCursor,
    work: Work<'_>,
) -> Result<Option<StackId>, Refusal> {
    let (HeadPhase::ErrorMode(island), Some(look), Some(journal)) =
        (head.phase, head.look, head.journal)
    else {
        return Ok(None);
    };
    let pos = head.cursor.pos;
    let delimiter = look.token.symbol;
    if head.in_extra()
        || look.at_end()
        || pos <= origin.pos
        || look.token.start != pos
        || look.token.end <= pos
        || look.after.snapshot != origin.snapshot
        || !machine.is_quote_terminal(delimiter)
    {
        return Ok(None);
    }
    work.require(pos as usize, 1)?;
    let Step::Skip {
        look: word,
        island: skipped_in,
        extra: false,
    } = machine.arena.journal(journal).step
    else {
        return Ok(None);
    };
    if skipped_in != island
        || word.after != head.cursor
        || word.token.start != origin.pos
        || word.token.end != pos
        || head.cursor.snapshot != origin.snapshot
        || !machine.is_word_symbol(word.token.symbol)
    {
        return Ok(None);
    }
    let Some(caller) = empty_literal_receiver(machine, head.stack, delimiter, word)? else {
        return Ok(None);
    };
    let state = machine.arena.stack(caller).value.state;
    work.require(pos as usize, 1)?;
    let observed = input.observe_at(state, head.cursor, Phase::Recover);
    work.require_checkpoint(pos as usize)?;
    Ok((observed == Some((look.token, look.after))).then_some(caller))
}

fn empty_literal_receiver(
    machine: &Machine<'_>,
    closed: StackId,
    delimiter: crate::language::SymbolId,
    word: Observation,
) -> Result<Option<StackId>, Refusal> {
    let close = machine.arena.stack(closed);
    let Some(caller) = close.parent else {
        return Ok(None);
    };
    let open = machine.arena.stack(caller).value;
    if open.symbol != delimiter
        || close.value.symbol != delimiter
        || open.flags != 0
        || close.value.flags != 0
        || open.span.0 >= open.span.1
        || open.span.1 != close.value.span.0
        || close.value.span.0 >= word.token.start
        || close.value.span.1 != word.token.start
        || machine.accepts_return_look(close.value.state, word)
    {
        return Ok(None);
    }
    let language = machine.language();
    let [
        Action::Reduce {
            production,
            child_count: 2,
        },
    ] = machine.potential_reductions(close.value.state)?
    else {
        return Ok(None);
    };
    let rule = &language.productions[*production as usize];
    let shift = Action::Shift {
        state: close.value.state,
        extra: false,
    };
    Ok((language.table.actions(open.state, delimiter) == [shift]
        && *rule.rhs == [delimiter; 2]
        && rule.plain_step(0)
        && rule.plain_step(1)
        && language.is_visible(rule.lhs))
    .then_some(caller))
}

fn admit_literal_reopen(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    ctx: &ErrorStepContext,
    targets: &mut Vec<ReturnTarget>,
    pasts_len: usize,
) -> Result<(), Refusal> {
    if frontier.island_skips != 1 {
        return Ok(());
    }
    let Some(caller) = literal_reopen_caller(
        env.machine,
        env.input,
        ctx.current_head,
        frontier.island_origin,
        env.work,
    )?
    else {
        return Ok(());
    };
    env.work.require(
        ctx.current_cursor.pos as usize,
        targets.len().saturating_mul(2).saturating_add(1),
    )?;
    if targets.iter().any(|target| target.caller == caller) {
        return Ok(());
    }
    let slot = env.machine.arena.stack(caller).value;
    let opening_shift = Action::Shift {
        state: slot.state,
        extra: false,
    };
    let first_opener = targets.iter().position(|target| {
        let owner = frontier
            .past_tags
            .get(target.past_idx)
            .map_or(frontier.owner, |tag| tag.owner);
        target.depth >= 1
            && owner == frontier.owner
            && env
                .machine
                .language()
                .table
                .actions(target.state, ctx.look.token.symbol)
                == [opening_shift]
    });
    targets.insert(
        first_opener.unwrap_or(targets.len()),
        ReturnTarget {
            depth: 1,
            past_idx: pasts_len,
            caller,
            state: slot.state,
            end_pos: slot.span.1,
            is_empty_root: false,
        },
    );
    Ok(())
}

fn layout_only_tail(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    ctx: &ErrorStepContext,
) -> Result<bool, Refusal> {
    if !ctx.at_end()
        || !ctx.crossed_layout
        || ctx.look.token.end != env.input.end_byte()
        || ctx.config.separate_owners
        || frontier.island_span.is_none_or(|(start, end)| start >= end)
    {
        return Ok(false);
    }
    let HeadPhase::ErrorMode(active) = ctx.current_head.phase else {
        return Ok(false);
    };
    let mut journal = ctx.current_head.journal;
    let mut consumed_extra = false;
    for _ in 0..frontier.island_skips {
        let Some(id) = journal else { return Ok(false) };
        env.work.require(ctx.current_cursor.pos as usize, 1)?;
        let node = env.machine.arena.journal(id);
        let Step::Skip {
            look,
            island,
            extra,
        } = node.step
        else {
            return Ok(false);
        };
        let token = look.token;
        if island != active || token.symbol == ERROR {
            return Ok(false);
        }
        if extra {
            consumed_extra |= token.start < token.end;
        } else {
            if token.start != token.end {
                return Ok(false);
            }
            env.work.require(
                ctx.current_cursor.pos as usize,
                env.machine.language().scanner.entry_count(),
            )?;
            if !env.machine.is_layout_boundary(token.symbol) {
                return Ok(false);
            }
        }
        journal = node.parent;
    }
    Ok(consumed_extra)
}

fn prepare_return_targets(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &[Frontier],
    index: usize,
    eof_owners: Option<&EofOwners>,
    ctx: &ErrorStepContext,
    pasts_slice: &[Head],
    layout_only_tail: bool,
) -> Result<Vec<ReturnTarget>, Refusal> {
    let allow_depth_zero = live[index].island_skips > 0;
    let current_top_state = env.machine.arena.stack(ctx.current_head.stack).value.state;
    let observed_head = (allow_depth_zero
        && !ctx.at_end()
        && !live[index].pasts.is_empty()
        && !pasts_slice
            .iter()
            .any(|p| env.machine.arena.stack(p.stack).value.state == current_top_state))
        .then_some(ctx.current_head);
    let mut targets = collect_return_targets(
        env.machine,
        pasts_slice,
        observed_head,
        &live[index].past_tags,
        live[index].owner,
        ctx.config.separate_owners,
        allow_depth_zero,
        ctx.competes_with_insertion(),
        live[index].public_leaf,
        env.work,
        ctx.current_cursor.pos,
    )?;
    let first_pop = if layout_only_tail {
        let count = targets.partition_point(|target| target.depth == 0);
        env.work.require(ctx.current_cursor.pos as usize, count)?;
        count
    } else {
        0
    };
    rotate_crossed_layout_root(
        env.machine,
        &live[index],
        &mut targets[first_pop..],
        env.work,
    )?;
    if !ctx.at_end() && live[index].island_skips > 0 {
        order_captured_returns(
            env.machine,
            ctx.current_head.stack,
            live[index].island_origin.pos,
            pasts_slice,
            &live[index].past_tags,
            &mut targets,
            env.work,
            ctx.current_cursor.pos,
        )?;
        admit_physical_separator_reopen(env, &live[index], ctx, &mut targets, pasts_slice.len())?;
        admit_literal_reopen(env, &live[index], ctx, &mut targets, pasts_slice.len())?;
    }
    if ctx.at_end()
        && !ctx.config.separate_owners
        && let Some(owners) = eof_owners
    {
        targets = filter_eof_owners_targets(
            env.machine,
            env.input,
            owners,
            pasts_slice,
            ctx.current_head.journal,
            ctx.current_cursor,
            ctx.look,
            targets,
            env.work,
        )?;
    }
    Ok(targets)
}

pub(super) fn run_error_return_phase(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    index: usize,
    eof_owners: Option<&EofOwners>,
    ctx: &ErrorStepContext,
) -> Result<ReturnProgress, Refusal> {
    let mut loop_state = ReturnLoopState {
        admission: ReturnAdmission::new(state.live.len(), ctx.config.separate_owners),
        priced_out: false,
        first_goal: None,
    };
    let pasts_slice = build_pasts_slice(&state.live[index], ctx.current_head);
    let layout_only_tail = layout_only_tail(env, &state.live[index], ctx)?;
    let targets = prepare_return_targets(
        env,
        &state.live,
        index,
        eof_owners,
        ctx,
        &pasts_slice,
        layout_only_tail,
    )?;
    let targets = dag::return_offers(
        env.machine,
        &state.live[index],
        ctx.look,
        &targets,
        ctx.config.separate_owners,
        env.work,
    )?;
    let fresh_error = has_clean_fresh_error_stack(
        env.machine,
        ctx.competes_with_insertion(),
        state.live[index].cost,
        ctx.current_head.stack,
        ctx.current_cursor.pos,
        env.work,
    )?;
    let shifted_peer = !ctx.at_end()
        && !ctx.config.separate_owners
        && ctx.inserted_peer.is_none()
        && state.live.iter().enumerate().any(|(k, f)| {
            k != index && !f.in_error() && f.head.cursor.pos > ctx.current_cursor.pos
        });
    let flags = ReturnPassFlags {
        layout_only_tail,
        fresh_error,
        shifted_peer,
        first_new: state.live.len(),
    };
    let observed_covered = observed_return_states(
        env.machine,
        &state.live,
        &state.cohort,
        index,
        ctx.look,
        env.work,
    )?;
    let sealed_pair = if !ctx.at_end()
        && !ctx.config.separate_owners
        && state.live[index].cost > RECOVERY_COST
        && let Some(insertion) = ctx.inserted_peer
        && let Some(peer) = state.live.get(insertion.host_idx)
        && peer.owner == state.live[index].owner
        && peer.head.cursor == ctx.current_cursor
        && let Some(opener) = seals_group_before_punctuation(
            env.machine,
            env.input,
            peer.head,
            insertion.pre_stack,
            ctx.look,
            env.work,
        )?
    {
        Some((insertion.pre_stack, opener))
    } else {
        None
    };
    let pass = ReturnPassCtx {
        index,
        ctx,
        flags,
        pasts_slice: &pasts_slice,
        targets: &targets,
        observed_covered: &observed_covered,
        sealed_pair,
    };

    for &target in targets.iter() {
        env.work.require(ctx.current_cursor.pos as usize, 1)?;
        match process_return_target(env, state, &pass, target, &mut loop_state)? {
            TargetStepAction::Continue => continue,
            TargetStepAction::Break => break,
        }
    }
    if !ctx.at_end() && state.live.len() > flags.first_new {
        record_nominees(&mut state.cohort, index, flags.first_new..state.live.len());
    }
    Ok(loop_state.admission.progress())
}

fn should_skip_return_target(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    cohort: &[CohortPast],
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    loop_state: &ReturnLoopState,
) -> Result<bool, Refusal> {
    let ctx = pass.ctx;
    if pass.observed_covered.contains(&item.target.state)
        || parked_return(
            env.machine,
            env.input,
            cohort,
            pass.index,
            ctx.current_cursor,
            ctx.look,
            item.target.state,
            env.work,
        )?
    {
        return Ok(true);
    }
    if loop_state.admission.represents(item.tag.owner) {
        return Ok(true);
    }
    if ctx.config.linked_return
        && let Some((goal_st, goal_depth)) = loop_state.first_goal
        && (goal_st, goal_depth) != (item.target.state, item.target.depth)
    {
        if item.target.depth > goal_depth
            && env
                .machine
                .language()
                .table
                .actions(item.target.state, ctx.look.token.symbol)
                .is_empty()
        {
            env.work.require_checkpoint(ctx.current_cursor.pos as usize)?;
            return Ok(true);
        }
        let padding = env.input.common_padding(
            ctx.current_cursor,
            ctx.look.token.start,
            [goal_st, item.target.state].into_iter(),
        );
        env.work.require_checkpoint(ctx.current_cursor.pos as usize)?;
        if padding == Some(true) {
            return Ok(true);
        }
    }
    if item.target.end_pos == ctx.current_cursor.pos && !item.target.is_empty_root {
        return Ok(true);
    }
    if let Some((closed, opener)) = pass.sealed_pair
        && item.target.depth > 0
        && item.target.caller != closed
        && (stack_contains(
            env.machine,
            closed,
            item.target.caller,
            ctx.current_cursor.pos,
            env.work,
        )? || stack_contains(
            env.machine,
            item.target.caller,
            opener,
            ctx.current_cursor.pos,
            env.work,
        )?)
    {
        return Ok(true);
    }
    if ctx.at_end()
        && let Some(ctx_end) = frontier.contextual_end
        && keeps_eof_body(
            env.machine,
            frontier,
            item.base_past,
            item.target.caller,
            ctx_end,
            env.work,
        )?
    {
        return Ok(true);
    }
    Ok(false)
}

fn build_return_candidate(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    pre_proved_eof: Option<(Head, u32, u32, u32)>,
    priced_out: bool,
) -> Result<Option<ReturnCandidate>, Refusal> {
    let ctx = pass.ctx;
    let return_outcome = if item.acceptance.accepts_direct() {
        env.machine.return_with_island_unchecked(
            env.source,
            item.base_past,
            item.target.caller,
            frontier.cost,
            frontier.island_span,
            frontier.island_trees,
        )?
    } else {
        pre_proved_eof
    };
    let Some((mut returned, mut candidate_cost, mut popped_count, mut ret_start)) = return_outcome
    else {
        return Ok(None);
    };
    let mut tag = item.tag;
    if ctx.at_end() && item.acceptance.accepts_direct() {
        if let Some((h, c, p, s, t)) = prefer_unprojected_eof_past(
            env.machine,
            env.source,
            env.work,
            frontier,
            pass.pasts_slice,
            item.target,
            item.base_past,
            tag,
            candidate_cost,
        )? {
            returned = h;
            candidate_cost = c;
            popped_count = p;
            ret_start = s;
            tag = t;
        } else if priced_out {
            trace::emit(|| RecoveryEvent::ReturnDecision {
                pos: ctx.current_cursor.pos,
                target_state: item.target.state,
                depth: item.target.depth,
                is_empty_root: item.target.is_empty_root,
                cost: candidate_cost,
                admitted: false,
                law: LawId::PricedOut,
            });
            return Ok(None);
        }
    }
    if item.target.depth == 0
        && frontier.island_skips > 0
        && shallow_skip_rejects_opener(
            env.machine,
            env.input,
            returned,
            item.target.state,
            ctx.current_cursor,
            ctx.look,
            env.work,
        )?
    {
        return Ok(None);
    }
    Ok(Some(ReturnCandidate {
        returned,
        cost: candidate_cost,
        popped_count,
        ret_start,
        tag,
        alt: None,
    }))
}

fn absorbed_before_layout(
    machine: &Machine<'_>,
    prior: Head,
    twin: Head,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let last_unit = |head: Head| {
        let skipped = machine.arena.journal(head.journal?);
        let Step::Skip { look, .. } = skipped.step else {
            return None;
        };
        let Step::Reduce {
            action,
            at,
            before,
            provisional: true,
            ..
        } = machine.arena.journal(skipped.parent?).step
        else {
            return None;
        };
        (at == pos).then(|| (look, action, machine.arena.stack(before).value))
    };
    work.require(pos as usize, 4)?;
    let (Some((observed, fold, left)), Some((other, candidate, right))) =
        (last_unit(prior), last_unit(twin))
    else {
        return Ok(false);
    };
    Ok(observed.token == other.token
        && observed.after == other.after
        && fold == candidate
        && left.err_cost == 0
        && right.err_cost > 0
        && right.span.0 < left.span.0
        && right.span.1 == left.span.1)
}

fn preferred_layout_target(
    env: &SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    pass: &ReturnPassCtx<'_>,
    mut target: ReturnTarget,
) -> Result<ReturnTarget, Refusal> {
    let ctx = pass.ctx;
    if target.depth != 1
        || !ctx.at_end()
        || !ctx.crossed_layout
        || ctx.config.separate_owners
        || !is_empty_end_return(env.machine, target.state)
    {
        return Ok(target);
    }
    let Some((&tag, &head)) = frontier
        .past_tags
        .get(target.past_idx)
        .zip(pass.pasts_slice.get(target.past_idx))
    else {
        return Ok(target);
    };
    let stack = env.machine.arena.stack(head.stack);
    let value = stack.value;
    if stack.parent != Some(target.caller)
        || value.err_cost == 0
        || !env
            .machine
            .language()
            .symbol(value.symbol)
            .is_some_and(|s| s.role == crate::language::SymbolRole::Auxiliary)
    {
        return Ok(target);
    }
    let mut weight = value.visible_weight;
    for (index, (peer, other)) in pass.pasts_slice.iter().zip(&frontier.past_tags).enumerate() {
        env.work.require(ctx.current_cursor.pos as usize, 1)?;
        if other.is_twin == tag.is_twin
            || other.owner != tag.owner
            || peer.frame != head.frame
            || peer.dynamic != head.dynamic
        {
            continue;
        }
        let candidate = env.machine.arena.stack(peer.stack);
        let fold = candidate.value;
        if candidate.parent == stack.parent
            && fold.public == value.public
            && fold.state == value.state
            && fold.symbol == value.symbol
            && fold.span == value.span
            && fold.err_cost == value.err_cost
            && fold.visible_weight < weight
            && absorbed_before_layout(env.machine, head, *peer, ctx.current_cursor.pos, env.work)?
        {
            target.past_idx = index;
            weight = fold.visible_weight;
        }
    }
    Ok(target)
}

fn process_return_target(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &ReturnPassCtx<'_>,
    target: ReturnTarget,
    loop_state: &mut ReturnLoopState,
) -> Result<TargetStepAction, Refusal> {
    let ctx = pass.ctx;
    let index = pass.index;
    let target = preferred_layout_target(env, &state.live[index], pass, target)?;
    let tag = state.live[index]
        .past_tags
        .get(target.past_idx)
        .copied()
        .unwrap_or_else(|| default_past_tag(&state.live[index]));
    let base_past = pass
        .pasts_slice
        .get(target.past_idx)
        .copied()
        .unwrap_or(ctx.current_head);
    let mut item = TargetItem {
        base_past,
        target,
        tag,
        acceptance: ReturnAcceptance {
            directness: ReturnDirectness::Indirect,
            empty_end: false,
        },
    };
    if should_skip_return_target(
        env,
        &state.live[index],
        &state.cohort,
        pass,
        &item,
        loop_state,
    )? {
        return Ok(TargetStepAction::Continue);
    }
    let Some(acceptance) =
        assess_return_acceptance(env, &state.live, pass, base_past, target)?
    else {
        return Ok(TargetStepAction::Continue);
    };
    item.acceptance = acceptance;
    if let Some(step) = handle_existing_return_peer(env, state, pass, &item, loop_state)? {
        return Ok(step);
    }
    if (!acceptance.accepts_direct() && (!ctx.at_end() || target.depth == 0))
        || (loop_state.priced_out && !acceptance.empty_end)
    {
        return Ok(TargetStepAction::Continue);
    }
    // Prove EOF closer-assisted returns BEFORE pricing (`recover_versions_error.rs:606-631`)
    // so unproved non-accepting ancestors never poison `priced_out` for deeper callers.
    let pre_proved_eof = if !acceptance.accepts_direct() {
        let is_raw_past = target.depth == 1
            && state.live[index].island_skips == 0
            && base_past.journal == ctx.current_head.journal;
        let outcome = eof_return_with_closer(
            env.machine,
            env.input,
            env.source,
            env.work,
            base_past,
            target.caller,
            state.live[index].cost,
            state.live[index].island_span,
            state.live[index].island_trees,
            ctx.competes_with_insertion(),
            is_raw_past,
        )?;
        if outcome.is_none() {
            return Ok(TargetStepAction::Continue);
        }
        outcome
    } else {
        None
    };

    let (mut pricing_cost, has_live_popped_err, insertion) =
        match price_return_candidate(env, state, pass, &item, loop_state)? {
            PriceOutcome::Proceed {
                pricing_cost,
                has_live_popped_err,
                insertion,
            } => (pricing_cost, has_live_popped_err, insertion),
            PriceOutcome::Continue => return Ok(TargetStepAction::Continue),
            PriceOutcome::Break => return Ok(TargetStepAction::Break),
        };

    let Some(mut candidate) = build_return_candidate(
        env,
        &state.live[index],
        pass,
        &item,
        pre_proved_eof,
        loop_state.priced_out,
    )?
    else {
        return Ok(TargetStepAction::Continue);
    };
    if acceptance.accepts_direct()
        && !ctx.at_end()
        && !ctx.is_layout_end()
        && pass.pasts_slice.len() > 1
    {
        arbitrate_sibling_past_return(
            env,
            &state.live[index],
            pass,
            &item,
            &mut candidate,
        )?;
    }
    if has_live_popped_err {
        pricing_cost = if acceptance.accepts_direct() {
            candidate.cost
        } else {
            candidate
                .cost
                .saturating_sub(RECOVERY_COST.saturating_add(MISSING))
        };
        let priced_out = dag::better_exists(
            env.machine,
            env.input,
            &state.live,
            &state.finished,
            index,
            pricing_cost,
            ctx.current_cursor.pos,
            insertion,
            None,
            env.work,
        )?;
        if priced_out {
            return Ok(TargetStepAction::Continue);
        }
    }
    if !passes_post_return_guards(
        env,
        state,
        pass,
        &item,
        (pricing_cost, loop_state.priced_out),
        &mut candidate,
    )? {
        return Ok(TargetStepAction::Continue);
    }

    finalize_and_push_nominee(env, state, pass, &item, candidate, loop_state)
}

fn assess_return_acceptance(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &[Frontier],
    pass: &ReturnPassCtx<'_>,
    base_past: Head,
    target: ReturnTarget,
) -> Result<Option<ReturnAcceptance>, Refusal> {
    let ctx = pass.ctx;
    let index = pass.index;
    let observed_line = ctx.line_break()
        && receives_layout_boundary(
            env.machine,
            env.input,
            target.state,
            ctx.current_cursor,
            ctx.look,
        )?;
    let quote_layout_resume = ctx.at_end()
        && !env.machine.accepts_return_look(target.state, ctx.look)
        && env.input.quote_in_progress(ctx.current_cursor)
        && {
            let probe = env.input.recovery_token(target.state, ctx.current_cursor);
            env.work.require_checkpoint(ctx.current_cursor.pos as usize)?;
            probe.is_some_and(|p| {
                let language = env.machine.language();
                p.token.start == p.token.end
                    && p.after.snapshot != ctx.current_cursor.snapshot
                    && language
                        .symbol(p.token.symbol)
                        .is_some_and(|s| s.role == crate::language::SymbolRole::External)
                    && language.scanner.is_layout_continuation(p.token.symbol)
                    && !language
                        .table
                        .actions(target.state, p.token.symbol)
                        .is_empty()
            })
        };
    let is_observed = target.depth == 0 && target.past_idx >= live[index].pasts.len();
    let padding = !ctx.boundary()
        && !ctx.at_end()
        && return_through_padding(
            env,
            live,
            index,
            PaddingReturnCheck {
                depth: target.depth,
                is_observed,
                caller: target.caller,
                target_state: target.state,
                cursor: ctx.current_cursor,
                look: ctx.look,
            },
        )?;
    if is_observed && !padding {
        return Ok(None);
    }
    let accepts_direct = observed_line
        || quote_layout_resume
        || padding
        || env.machine.accepts_return_look(target.state, ctx.look)
        || (!(ctx.at_end() || ctx.is_layout_end())
            && (env.input.accepts_scanned_alias(
                target.state,
                ctx.current_cursor,
                ctx.look.token,
                ctx.look.after,
            )? || env.machine.accepts_relexed_word_return(
                env.input,
                base_past,
                target.caller,
                target.state,
                target.depth,
                live[index].island_skips,
                ctx.look,
            )?));
    let empty_end = ctx.at_end()
        && target.is_empty_root
        && !ctx.current_head.in_extra()
        && is_empty_end_return(env.machine, target.state);
    let mut verified_layout_end = false;
    if ctx.crossed_layout && !padding && accepts_direct {
        let resumed = env
            .input
            .observe_at(target.state, ctx.current_cursor, Phase::Recover);
        env.work.require_checkpoint(ctx.current_cursor.pos as usize)?;
        if resumed != Some((ctx.look.token, ctx.look.after))
            && !(ctx.at_end() && target.is_empty_root)
        {
            return Ok(None);
        }
        verified_layout_end = (ctx.at_end() || ctx.is_layout_end())
            && resumed == Some((ctx.look.token, ctx.look.after));
        if pass.flags.layout_only_tail
            && target.depth == 0
            && !stack_accepts_end(env.machine, base_past, env.work)?
        {
            return Ok(None);
        }
    }
    let directness = if accepts_direct {
        ReturnDirectness::Direct {
            observed_line,
            verified_layout_end,
        }
    } else {
        ReturnDirectness::Indirect
    };
    Ok(Some(ReturnAcceptance {
        directness,
        empty_end,
    }))
}

fn apply_sibling_caller_return(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &ReturnPassCtx<'_>,
    peer_idx: usize,
    item: &TargetItem,
    emit_trace: bool,
) -> Result<bool, Refusal> {
    let ctx = pass.ctx;
    let source_idx = pass.index;
    let Some((ret, cost, pop, rstart)) = return_to_sibling_caller(
        env.machine,
        env.input,
        env.source,
        env.work,
        &state.live[source_idx],
        &state.live[peer_idx],
        item.base_past,
        item.target,
        item.tag.unowned_alias,
        ctx.current_cursor,
        ctx.look,
    )?
    else {
        return Ok(false);
    };
    let birth = env.alloc_birth();
    state.live[peer_idx] = returned_frontier(
        ret,
        item.tag,
        cost,
        1,
        state.live[source_idx].pops.saturating_add(pop),
        state.live[source_idx].error_start.min(rstart),
        None,
        birth,
    );
    if emit_trace {
        trace::emit(|| RecoveryEvent::ReturnDecision {
            pos: ctx.current_cursor.pos,
            target_state: item.target.state,
            depth: item.target.depth,
            is_empty_root: item.target.is_empty_root,
            cost,
            admitted: true,
            law: LawId::SiblingEofCaller,
        });
    }
    env.stats.pops_emitted += 1;
    Ok(true)
}

fn handle_existing_return_peer(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    loop_state: &mut ReturnLoopState,
) -> Result<Option<TargetStepAction>, Refusal> {
    if !item.acceptance.accepts_direct() {
        return Ok(None);
    }
    let ctx = pass.ctx;
    let index = pass.index;
    let target = item.target;
    let tag = item.tag;
    let Some((peer_idx, peer_cost, peer_extra, peer_has_alt)) =
        state.live.iter().enumerate().find_map(|(k, f)| {
            (k != index
                && !f.in_error()
                && (!ctx.config.separate_owners || f.owner == tag.owner)
                && f.state(env.machine) == target.state
                && f.head.cursor == ctx.current_cursor)
                .then_some((k, f.effective_cost(), f.head.in_extra(), f.alt.is_some()))
        })
    else {
        if ctx.at_end()
            && !ctx.config.separate_owners
            && ctx.permits_pop
            && target.is_empty_root
            && let Some(ip) = ctx.inserted_peer
            && ip.host_idx != index
            && !state.live[ip.host_idx].in_error()
            && state.live[ip.host_idx].head.cursor == ctx.current_cursor
            && apply_sibling_caller_return(env, state, pass, ip.host_idx, item, true)?
        {
            return Ok(Some(TargetStepAction::Break));
        }
        return Ok(None);
    };

    let is_inserted = ctx.inserted_peer.is_some_and(|ip| ip.host_idx == peer_idx);
    if is_inserted && ctx.at_end() && !ctx.config.separate_owners && ctx.permits_pop {
        if apply_sibling_caller_return(env, state, pass, peer_idx, item, false)? {
            return Ok(Some(TargetStepAction::Break));
        }
        return Ok(Some(TargetStepAction::Continue));
    }
    if is_inserted {
        if ctx.at_end()
            || !cheaper_word_return(
                env,
                &state.live[index],
                &state.live[peer_idx],
                item.base_past,
                target,
                (ctx.current_cursor, ctx.look),
            )?
        {
            return Ok(Some(TargetStepAction::Continue));
        }
        return Ok(None);
    }
    if ctx.at_end() {
        return Ok(None);
    }
    if peer_extra || peer_has_alt || ctx.current_head.in_extra() {
        return Ok(Some(TargetStepAction::Continue));
    }
    if let Some((ret, cand_cost, pop_cnt, rstart)) = env.machine.return_with_island_unchecked(
        env.source,
        item.base_past,
        target.caller,
        state.live[index].cost,
        state.live[index].island_span,
        state.live[index].island_trees,
    )? && peer_cost < cand_cost
    {
        let ret_nodes = if ctx.config.separate_owners {
            1
        } else {
            state.live[index].island_skips.saturating_add(1)
        };
        let birth = env.alloc_birth();
        let nominee = returned_frontier(
            ret,
            tag,
            cand_cost,
            ret_nodes,
            state.live[index].pops.saturating_add(pop_cnt),
            state.live[index].error_start.min(rstart),
            None,
            birth,
        );
        return loop_state
            .offer_return(env, state, pass, item, nominee)
            .map(Some);
    }
    Ok(Some(TargetStepAction::Continue))
}

fn has_live_popped_error(
    machine: &Machine<'_>,
    live: &[Frontier],
    index: usize,
    base_past: Head,
    caller: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let mut has_err = false;
    let mut walk = base_past.stack;
    while walk != caller {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(walk);
        if node.value.is_error_node && node.value.err_cost > 0 {
            has_err = true;
            break;
        }
        let Some(parent) = node.parent else { break };
        walk = parent;
    }
    if has_err && passed_caller_closer(machine, live, index, caller, work)? {
        return Ok(false);
    }
    Ok(has_err)
}

fn compute_insertion_competitor(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    live: &[Frontier],
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
) -> Result<Option<(usize, u32, u32)>, Refusal> {
    let ctx = pass.ctx;
    let Some(peer) = ctx.inserted_peer else {
        return Ok(None);
    };
    if ctx.at_end() {
        eof_insertion_competitor(
            env.machine,
            env.input,
            peer,
            live,
            pass.index,
            item.base_past,
            item.target,
            item.acceptance.empty_end,
            ctx.look,
            env.work,
        )
    } else if !ctx.is_layout_end() && item.acceptance.accepts_direct() {
        insertion_competitor(
            env.machine,
            peer,
            live,
            item.target,
            ctx.look.token.symbol,
            env.work,
            ctx.current_cursor.pos,
        )
    } else {
        Ok(None)
    }
}

fn quote_body_reduces_on(
    machine: &Machine<'_>,
    mut body: Head,
    raw: Head,
    close: crate::language::SymbolId,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = raw.cursor.pos;
    for _ in 0..super::context::MAX_JOURNAL_WALK {
        if body.journal == raw.journal {
            return Ok(body.stack == raw.stack);
        }
        let Some(id) = body.journal else { break };
        work.require(pos as usize, 1)?;
        let entry = machine.arena.journal(id);
        let Step::Reduce {
            action,
            at,
            before,
            provisional: true,
            ..
        } = entry.step
        else {
            break;
        };
        let state = machine.arena.stack(before).value.state;
        if at != pos || machine.language().table.actions(state, close) != [action] {
            break;
        }
        body.stack = before;
        body.journal = entry.parent;
    }
    Ok(false)
}

fn quote_tail_rejoins_as_empty_pair(
    language: &crate::language::Language,
    input: &mut crate::parse::input::Input<'_, '_, '_>,
    look: Observation,
    caller: StateId,
    opened: StateId,
    close: crate::language::SymbolId,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let from = look.after;
    let end = input.end_byte();
    let mut shift = |state, cursor: ProbeCursor| -> Result<_, Refusal> {
        let observed = input.observe_at(state, cursor, Phase::Recover);
        work.require_checkpoint(cursor.pos as usize)?;
        Ok(observed.filter(|(token, after)| {
            token.start == cursor.pos
                && token.end > token.start
                && token.end == after.pos
                && matches!(
                    language.table.actions(state, token.symbol),
                    [Action::Shift { extra: false, .. }]
                )
        }))
    };
    let Some((content, consumed)) = shift(opened, from)? else {
        return Ok(false);
    };
    if consumed.pos - from.pos >= look.token.end - look.token.start
        || consumed.snapshot != from.snapshot
        || content.symbol == look.token.symbol
        || content.symbol == close
        || !language
            .symbol(content.symbol)
            .is_some_and(|s| s.role == SymbolRole::External)
    {
        return Ok(false);
    }
    let Some((open, inside)) = shift(caller, from)? else {
        return Ok(false);
    };
    if open.symbol != look.token.symbol || inside.pos >= consumed.pos {
        return Ok(false);
    }
    let Some((closer, after)) = shift(opened, inside)? else {
        return Ok(false);
    };
    if closer.symbol != close || after != consumed || !input.closes_scanner_scope(inside, after) {
        return Ok(false);
    }
    if consumed.pos == end {
        return Ok(true);
    }
    let padding = input.observe_at(caller, consumed, Phase::Recover);
    work.require_checkpoint(consumed.pos as usize)?;
    Ok(padding.is_some_and(|(token, tail)| {
        token.start > consumed.pos
            && token.end == end
            && tail.pos == end
            && tail.snapshot == consumed.snapshot
            && ((token.start == end && token.symbol == END)
                || (token.start < end
                    && language.table.actions(caller, token.symbol)
                        == [Action::Shift {
                            state: caller,
                            extra: true,
                        }]))
    }))
}

fn pending_quote_prices_out(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    span: u32,
) -> Result<bool, Refusal> {
    let ctx = pass.ctx;
    let cursor = ctx.current_cursor;
    let held = ctx.look.token;
    let at = cursor.pos as usize;
    let machine = &*env.machine;
    let language = machine.language();
    let table = &language.table;
    if ctx.at_end()
        || ctx.current_head.in_extra()
        || ctx.config.separate_owners
        || ctx.inserted_peer.is_some()
        || pass.flags.shifted_peer
        || held.start != cursor.pos
        || held.end <= held.start
        || !language
            .symbol(held.symbol)
            .is_some_and(|s| s.role == SymbolRole::External && s.visible)
        || !env.input.quote_in_progress(cursor)
        || !env.input.closes_scanner_scope(ctx.look.after, cursor)
    {
        return Ok(false);
    }
    let Some(source) = env.input.raw_source() else {
        return Ok(false);
    };
    let Some(tail) = source.get(held.end as usize..) else {
        return Ok(false);
    };
    env.work.require(at, 1)?;
    if !source.get(at).is_some_and(|&b| language.is_quote_byte(b)) {
        return Ok(false);
    }
    let exhausted = env.work.rows(tail, at).all(u8::is_ascii_whitespace);
    env.work.require_checkpoint(at)?;
    if !exhausted {
        if ctx.look.after.pos != held.end {
            return Ok(false);
        }
        if let Some(prefix) = tail.get(..(held.end - held.start) as usize) {
            env.work.require(held.end as usize, prefix.len())?;
            if !prefix.iter().any(u8::is_ascii_whitespace) {
                return Ok(false);
            }
        }
        env.work.require(at, 1)?;
        let caller = machine.arena.stack(item.target.caller);
        if caller.parent.is_none()
            || machine.floor_of(item.base_past) == Some(item.target.caller)
            || caller.value.symbol != ERROR
            || caller.value.flags & FLAG_EXTRA == 0
        {
            return Ok(false);
        }
    }
    for &past in pass.pasts_slice {
        env.work.require(at, 1)?;
        let node = machine.arena.stack(past.stack);
        let Some(parent) = node.parent else { continue };
        let opener = machine.arena.stack(parent);
        let (open, body) = (opener.value, node.value);
        let shift = Action::Shift {
            state: open.state,
            extra: false,
        };
        if opener.parent != Some(item.target.caller)
            || open.symbol != held.symbol
            || open.flags != 0
            || open.contained_err
            || open.span.0 >= open.span.1
            || body.flags != 0
            || body.contained_err
            || body.span.0 >= body.span.1
            || body.span != (open.span.1, cursor.pos)
            || table.actions(item.target.state, held.symbol) != [shift]
            || table.goto(open.state, body.symbol) != Some(body.state)
        {
            continue;
        }
        for (close, actions) in table.action_cells(body.state) {
            env.work.require(at, 1)?;
            let &[
                Action::Shift {
                    state,
                    extra: false,
                },
            ] = actions
            else {
                continue;
            };
            let &[
                reduce @ Action::Reduce {
                    production,
                    child_count,
                },
            ] = table.actions(state, held.symbol)
            else {
                continue;
            };
            let rule = &language.productions[production as usize];
            let Some(receiver) = table.goto(item.target.state, rule.lhs) else {
                continue;
            };
            if close == held.symbol
                || !language
                    .symbol(close)
                    .is_some_and(|s| s.role == SymbolRole::External && s.visible)
                || !language.is_visible(rule.lhs)
                || rule.dynamic_precedence != 0
                || rule.rhs.as_ref() != [open.symbol, body.symbol, close]
                || rule.rhs.len() != usize::from(child_count)
                || table.actions(receiver, held.symbol) != [shift]
                || !quote_body_reduces_on(machine, past, ctx.current_head, close, env.work)?
            {
                continue;
            }
            env.work.require(at, rule.children.len())?;
            let progress = machine
                .visible_nodes_for(reduce)
                .saturating_add(u32::from(language.is_visible(close)))
                .saturating_add(u32::from(language.is_visible(held.symbol)));
            let discarded = TREE
                .saturating_mul(u32::from(child_count))
                .saturating_add(span);
            if !progress_dominates(MISSING, progress, discarded) {
                continue;
            }
            let closed = env.input.recovery_missing(cursor, close);
            env.work.require_checkpoint(at)?;
            let Some(closed) = closed.filter(|&c| !env.input.quote_in_progress(c)) else {
                continue;
            };
            let reopened = env.input.observe_at(receiver, closed, Phase::Recover);
            env.work.require_checkpoint(at)?;
            if !reopened
                .is_some_and(|(token, after)| token == held && env.input.quote_in_progress(after))
            {
                continue;
            }
            if exhausted
                || quote_tail_rejoins_as_empty_pair(
                    language,
                    env.input,
                    ctx.look,
                    item.target.state,
                    open.state,
                    close,
                    env.work,
                )?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn price_return_candidate(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &RoundState,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    loop_state: &mut ReturnLoopState,
) -> Result<PriceOutcome, Refusal> {
    // Fast O(1) pre-pricing before `return_with_island_unchecked` & sibling-past loop
    // (`recover_versions_error.rs:702-759`): priced-out targets break without allocating.
    let ctx = pass.ctx;
    let index = pass.index;
    let span_est = span_price_or_zero(
        env.source,
        item.target.end_pos,
        ctx.current_cursor.pos.max(item.target.end_pos),
        ctx.current_cursor.pos,
        env.work,
    )?;
    if state.live[index].island_skips == 0 && pending_quote_prices_out(env, pass, item, span_est)? {
        return Ok(PriceOutcome::Break);
    }
    let mut pricing_cost = state.live[index]
        .effective_cost()
        .saturating_add(TREE.saturating_mul(item.target.depth as u32))
        .saturating_add(span_est);
    let pending_boundary = ctx.at_end()
        && item.target.depth == 0
        && state.live[index].island_skips > 0
        && state
            .finished
            .as_ref()
            .is_some_and(|(peer, halted)| !halted && peer.owner == item.tag.owner)
        && (single_document_body(env.machine, item.target.caller) || {
            let caller = env.machine.arena.stack(item.target.caller).value;
            caller.flags == FLAG_EXTRA && env.machine.state_reaches_end(caller.state)
        });
    if pass.flags.fresh_error || pending_boundary {
        pricing_cost = pricing_cost.saturating_add(TREE);
    }
    let has_live_popped_err = if pass.flags.shifted_peer {
        let popped_err = has_live_popped_error(
            env.machine,
            &state.live,
            index,
            item.base_past,
            item.target.caller,
            ctx.current_cursor.pos,
            env.work,
        )?;
        if !popped_err {
            pricing_cost = pricing_cost.saturating_add(TREE);
        }
        popped_err
    } else {
        false
    };
    let insertion = compute_insertion_competitor(env, &state.live, pass, item)?;
    // The reference error summary counts the error marker as one more tree above the target.
    let finished_prices_out = state.finished.as_ref().is_some_and(|(fin, _)| {
        fin.cost
            <= state.live[index]
                .effective_cost()
                .saturating_add(TREE.saturating_mul((item.target.depth as u32).saturating_add(1)))
                .saturating_add(span_est)
    });
    let priced_out_return = if has_live_popped_err {
        false
    } else if loop_state.priced_out || finished_prices_out {
        true
    } else {
        dag::better_exists(
            env.machine,
            env.input,
            &state.live,
            &state.finished,
            index,
            pricing_cost,
            ctx.current_cursor.pos,
            insertion,
            None,
            env.work,
        )?
    };
    if priced_out_return {
        if ctx.at_end() {
            loop_state.priced_out = true;
            if !item.acceptance.empty_end {
                return Ok(PriceOutcome::Continue);
            }
        } else if pass.flags.shifted_peer {
            return Ok(PriceOutcome::Continue);
        } else {
            return Ok(PriceOutcome::Break);
        }
    }
    Ok(PriceOutcome::Proceed {
        pricing_cost,
        has_live_popped_err,
        insertion,
    })
}

fn find_alt_caller_at_depth(
    machine: &Machine<'_>,
    stack: StackId,
    alt_target_depth: usize,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<(StackId, bool)>, Refusal> {
    let mut scan = Some(stack);
    let mut has_repaired_unit = false;
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        let n = machine.arena.stack(id);
        if n.depth_non_extra == alt_target_depth {
            return Ok(Some((id, has_repaired_unit)));
        }
        let v = n.value;
        if v.flags & FLAG_EXTRA == 0
            && v.contained_err
            && v.span.1 > v.span.0
            && v.visible_weight == 1
        {
            has_repaired_unit = true;
        }
        scan = n.parent;
    }
    Ok(None)
}

fn build_alt_frontier(
    frontier: &Frontier,
    head: Head,
    tag: PastTag,
    cost: u32,
    pop_start: (u32, u32),
    birth: u32,
) -> Box<Frontier> {
    let (pop, start) = pop_start;
    Box::new(returned_frontier(
        head,
        tag,
        cost,
        1,
        frontier.pops.saturating_add(pop),
        frontier.error_start.min(start),
        None,
        birth,
    ))
}

fn try_arbitrate_alt_past(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    alt: (usize, Head),
    cand: &mut ReturnCandidate,
) -> Result<(), Refusal> {
    let (alt_idx, alt_past) = alt;
    let ctx = pass.ctx;
    let target = item.target;
    env.work.require(ctx.current_cursor.pos as usize, 1)?;
    let alt_top = env.machine.arena.stack(alt_past.stack);
    let alt_floor = frontier.past_tags.get(alt_idx).map_or(0, |t| t.floor_depth);
    let Some(alt_target_depth) = alt_top
        .depth_non_extra
        .checked_sub(target.depth)
        .filter(|&d| d >= alt_floor)
    else {
        return Ok(());
    };
    let Some((alt_caller, has_repaired_unit)) = find_alt_caller_at_depth(
        env.machine,
        alt_past.stack,
        alt_target_depth,
        ctx.current_cursor.pos,
        env.work,
    )?
    else {
        return Ok(());
    };
    let alt_caller_val = env.machine.arena.stack(alt_caller).value;
    if alt_caller_val.state != target.state
        || (alt_caller_val.span.1 == ctx.current_cursor.pos
            && env.machine.arena.stack(alt_caller).parent.is_some())
    {
        return Ok(());
    }
    let alt_tag = frontier.past_tags.get(alt_idx).copied();
    let alt_is_twin = alt_tag.is_some_and(|t| t.is_twin);
    if ctx.config.separate_owners && alt_tag.is_some_and(|t| t.owner != cand.tag.owner) {
        return Ok(());
    }
    let coalesces_error = alt_caller_val.flags & FLAG_EXTRA != 0 && alt_caller_val.symbol == ERROR;
    let coalesces_in_session = alt_caller_val.err_cost > 0;
    let extends_error = coalesces_error
        && !ctx.config.separate_owners
        && alt_caller != item.target.caller
        && alt_past.stack != item.base_past.stack
        && !alt_past.in_extra()
        && (coalesces_in_session
            || env.machine.folds_same_caller_suffix(
                item.base_past,
                item.target.caller,
                alt_past,
                alt_caller,
            ));
    let same_dyn_candidate =
        !ctx.config.separate_owners && alt_past.dynamic > cand.returned.dynamic;
    let equal_twin_candidate = (!ctx.config.separate_owners
        || (ctx.config.linked_return && frontier.island_skips > 0 && target.depth == 0))
        && cand.alt.is_none()
        && alt_is_twin != cand.tag.is_twin
        && alt_past.dynamic == cand.returned.dynamic
        && alt_past.stack != item.base_past.stack
        && !alt_past.in_extra();
    if (!has_repaired_unit || !coalesces_error)
        && !extends_error
        && !same_dyn_candidate
        && !equal_twin_candidate
    {
        return Ok(());
    }
    let Some((alt_ret, alt_cost, alt_pop, alt_start)) = env.machine.return_with_island_unchecked(
        env.source,
        alt_past,
        alt_caller,
        frontier.cost,
        frontier.island_span,
        frontier.island_trees,
    )?
    else {
        return Ok(());
    };
    if alt_cost < cand.cost || (alt_cost == cand.cost && alt_ret.dynamic > cand.returned.dynamic) {
        let displaced_head = std::mem::replace(&mut cand.returned, alt_ret);
        let displaced_cost = std::mem::replace(&mut cand.cost, alt_cost);
        let displaced_pop = std::mem::replace(&mut cand.popped_count, alt_pop);
        let displaced_start = std::mem::replace(&mut cand.ret_start, alt_start);
        if cand.alt.is_none() && !displaced_head.in_extra() {
            cand.alt = Some(build_alt_frontier(
                frontier,
                displaced_head,
                cand.tag,
                displaced_cost,
                (displaced_pop, displaced_start),
                env.alloc_birth(),
            ));
        }
    } else if equal_twin_candidate
        && alt_cost == cand.cost
        && alt_ret.dynamic == cand.returned.dynamic
        && alt_ret.stack != cand.returned.stack
        && cand.alt.is_none()
    {
        cand.alt = Some(build_alt_frontier(
            frontier,
            alt_ret,
            cand.tag,
            alt_cost,
            (alt_pop, alt_start),
            env.alloc_birth(),
        ));
    }
    Ok(())
}

/// Sibling-past return arbitration (`recover_versions_error::recovered_head`):
/// when another past reaches the exact same `(depth, state)` with a strictly lower
/// realized cost OR equal cost with strictly higher dynamic precedence, prefer that
/// sibling past and keep the displaced primary as a bounded twin (`alt`).
fn arbitrate_sibling_past_return(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    frontier: &Frontier,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    cand: &mut ReturnCandidate,
) -> Result<(), Refusal> {
    for (alt_idx, &alt_past) in pass.pasts_slice.iter().enumerate() {
        if alt_idx == item.target.past_idx {
            continue;
        }
        try_arbitrate_alt_past(env, frontier, pass, item, (alt_idx, alt_past), cand)?;
    }
    Ok(())
}

/// True when `look` is a non-closing frame-opening layout boundary (`Indent`) directly
/// shifted (`extra: false`) by `target_state` to begin an indented body on a new line.
fn opens_layout_frame_at_boundary(
    language: &crate::Language,
    target_state: StateId,
    cursor: ProbeCursor,
    look: Observation,
) -> bool {
    let symbol = look.token.symbol;
    !look.at_end()
        && look.token.start == look.token.end
        && look.after.snapshot != cursor.snapshot
        && language.scanner.is_layout(symbol)
        && language.scanner.layout_frame_boundary(symbol)
        && !language.scanner.is_layout_continuation(symbol)
        && language
            .table
            .actions(target_state, symbol)
            .iter()
            .any(|action| matches!(action, Action::Shift { extra: false, .. }))
}

fn passes_post_return_guards(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &RoundState,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    eval: (u32, bool),
    cand: &mut ReturnCandidate,
) -> Result<bool, Refusal> {
    let (pricing_cost, priced_out) = eval;
    let ctx = pass.ctx;
    let index = pass.index;
    let target = item.target;
    if let Some(origin) = cand.tag.origin.as_mut()
        && origin.live
    {
        let retained_end = env
            .machine
            .top_non_extra_end(target.caller, ctx.current_cursor.pos)?;
        origin.live = retained_end.is_some_and(|end| end >= origin.end);
    }
    // When the version table is already filled by a nominated MISSING frontier and its
    // reduction copies, only admit a proved closer return, an optional-group return, or an
    // empty-document return strictly cheaper than every insertion (`recover_versions_error.rs:632-647`).
    if !ctx.permits_pop && item.acceptance.accepts_direct() {
        let cheaper_than_missing = item.acceptance.empty_end
            && state
                .live
                .iter()
                .enumerate()
                .filter(|&(k, f)| k != index && !f.in_error())
                .all(|(_, f)| cand.cost < f.effective_cost());
        let optional_group = ctx.at_end()
            && target.past_idx == 0
            && !ctx.current_head.in_extra()
            && state.live[index].island_skips == 0
            && eof_return_from_optional_group(
                env.machine,
                env.input,
                item.base_past,
                target.caller,
                ctx.current_cursor,
                ctx.look,
                env.work,
            )?;
        if !cheaper_than_missing && !optional_group {
            trace::emit(|| RecoveryEvent::ReturnDecision {
                pos: ctx.current_cursor.pos,
                target_state: target.state,
                depth: target.depth,
                is_empty_root: target.is_empty_root,
                cost: cand.cost,
                admitted: false,
                law: LawId::CheaperThanMissing,
            });
            return Ok(false);
        }
    }
    let blocked_same_line = (ctx.at_end() || ctx.is_layout_end())
        && !ctx.closing()
        && !item.acceptance.observed_line()
        && !(ctx.at_end()
            && ctx.crossed_layout
            && item.acceptance.verified_layout_end()
            && target.depth == 1
            && matches!(ctx.current_head.phase, HeadPhase::ErrorMode(id)
                if env.machine.arena.island(id).layout_prefix == Some(target.caller)))
        && !(pass.flags.layout_only_tail
            && target.depth == 0
            && item.acceptance.verified_layout_end())
        && same_line_pop(
            env.machine,
            env.source,
            item.base_past.stack,
            target.caller,
            state.live[index].island_span,
            ctx.current_cursor.pos,
            env.work,
        )?
        && !(ctx.boundary()
            && target.depth == 0
            && receives_layout_boundary(
                env.machine,
                env.input,
                target.state,
                ctx.current_cursor,
                ctx.look,
            )?)
        && !(ctx.boundary()
            && !ctx.closing()
            && opens_layout_frame_at_boundary(
                env.machine.language(),
                target.state,
                ctx.current_cursor,
                ctx.look,
            ));
    let extra_estimate = if ctx.at_end()
        && ctx.look.token.end == env.input.end_byte()
        && state.live[index].cost == RECOVERY_COST
        && state.live[index].island_skips == 0
        && ctx.inserted_peer.is_none()
        && target.depth > 0
    {
        let mut popped_weight = 0u32;
        let mut cur = Some(item.base_past.stack);
        while let Some(id) = cur {
            if id == target.caller {
                break;
            }
            env.work.require(ctx.current_cursor.pos as usize, 1)?;
            let node = env.machine.arena.stack(id);
            if node.value.flags & FLAG_EXTRA == 0 {
                let w = if stack_contains(
                    env.machine,
                    state.live[index].head.stack,
                    id,
                    ctx.current_cursor.pos,
                    env.work,
                )? {
                    1
                } else {
                    node.value.visible_weight.max(1)
                };
                popped_weight = popped_weight.saturating_add(w);
            }
            cur = node.parent;
        }
        pricing_cost.saturating_add(TREE.saturating_mul(
            popped_weight.saturating_sub(target.depth as u32),
        ))
    } else {
        pricing_cost
    };
    let blocked_extra_end = ctx.at_end()
        && ctx.look.token.end == env.input.end_byte()
        && state.live[index].cost == RECOVERY_COST
        && state.live[index].island_skips == 0
        && ctx.inserted_peer.is_none()
        && extra_end_prices_out(
            env.machine,
            state.live[index].head,
            target.caller,
            extra_estimate,
            ctx.current_cursor.pos,
            env.work,
        )?;
    if blocked_same_line || blocked_extra_end {
        trace::emit(|| RecoveryEvent::ReturnDecision {
            pos: ctx.current_cursor.pos,
            target_state: target.state,
            depth: target.depth,
            is_empty_root: target.is_empty_root,
            cost: cand.cost,
            admitted: false,
            law: if blocked_same_line {
                LawId::BlockedSameLine
            } else {
                LawId::BlockedExtraEnd
            },
        });
        return Ok(false);
    }
    if priced_out
        && state
            .finished
            .as_ref()
            .is_some_and(|(fin, _)| cand.cost > fin.cost)
    {
        trace::emit(|| RecoveryEvent::ReturnDecision {
            pos: ctx.current_cursor.pos,
            target_state: target.state,
            depth: target.depth,
            is_empty_root: target.is_empty_root,
            cost: cand.cost,
            admitted: false,
            law: LawId::PricedOut,
        });
        return Ok(false);
    }
    Ok(true)
}

fn finalize_and_push_nominee(
    env: &mut SessionEnv<'_, '_, '_, '_, '_, '_>,
    state: &mut RoundState,
    pass: &ReturnPassCtx<'_>,
    item: &TargetItem,
    mut cand: ReturnCandidate,
    loop_state: &mut ReturnLoopState,
) -> Result<TargetStepAction, Refusal> {
    let ctx = pass.ctx;
    let index = pass.index;
    let target = item.target;
    if ctx.at_end() {
        retain_physical_end(
            env.machine,
            env.input,
            &state.live[index],
            &state.live,
            &mut cand.returned,
        )?;
    } else {
        env.machine
            .keep_discarded_prefix(item.base_past, &mut cand.returned, ctx.look)?;
    }
    let has_parent_island = matches!(
        state.live[index].head.phase,
        HeadPhase::ErrorMode(id) if env.machine.arena.island(id).parent.is_some()
    );
    if !ctx.at_end()
        && !ctx.config.linked_return
        && !has_parent_island
        && !pass.flags.shifted_peer
        && ctx.inserted_peer.is_none()
    {
        let (h, c, p, s, t) = completed_repair_return(
            env.machine,
            env.input,
            env.source,
            env.work,
            &state.live,
            index,
            &state.finished,
            &state.cohort,
            pass.pasts_slice,
            pass.targets,
            target,
            ctx.look,
            (
                cand.returned,
                cand.cost,
                cand.popped_count,
                cand.ret_start,
                cand.tag,
            ),
        )?;
        cand.returned = h;
        cand.cost = c;
        cand.popped_count = p;
        cand.ret_start = s;
        cand.tag = t;
    }
    if item.acceptance.verified_layout_end()
        && target.is_empty_root
        && !ctx.current_head.in_extra()
        && is_empty_end_return(env.machine, target.state)
    {
        cand.cost = layout_return_price(
            env.machine,
            env.source,
            &state.live[index],
            target.past_idx,
            cand.cost,
            ctx.current_cursor.pos,
            env.work,
        )?;
    }
    let mut return_nodes = if !ctx.config.separate_owners {
        state.live[index].island_skips.saturating_add(1)
    } else if target.depth == 0
        && cand.tag.owner == state.live[index].owner
        && state.live[index].island_skips > 0
        && state.live[index]
            .past_tags
            .iter()
            .all(|pt| pt.owner == cand.tag.owner)
    {
        state.live[index].nodes
    } else {
        1
    };
    if !ctx.at_end() && !ctx.config.separate_owners {
        retain_word_before_scanner_end(
            env.machine,
            env.input,
            env.source,
            &state.live[index],
            ctx.look,
            ctx.config.separate_owners,
            cand.alt.is_some(),
            &mut cand.returned,
            &mut cand.cost,
            &mut return_nodes,
            env.work,
        )?;
    }
    let birth = env.alloc_birth();
    let mut nominee = returned_frontier(
        cand.returned,
        cand.tag,
        cand.cost,
        return_nodes,
        state.live[index].pops.saturating_add(cand.popped_count),
        state.live[index].error_start.min(cand.ret_start),
        cand.alt,
        birth,
    );
    if cand.returned.in_extra() {
        nominee.saved_errors = state.live[index].saved_errors.clone();
    }
    loop_state.offer_return(env, state, pass, item, nominee)
}

fn find_ancestor_repetition(
    machine: &Machine<'_>,
    start: StackId,
    open_id: StackId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<crate::language::SymbolId>, Refusal> {
    let language = machine.language();
    let mut scan = Some(start);
    let mut repeat_sym = None;
    while let Some(id) = scan {
        work.require(pos as usize, 1)?;
        if id == open_id {
            return Ok(repeat_sym);
        }
        let n = machine.arena.stack(id);
        if repeat_sym.is_none()
            && n.value.flags & FLAG_EXTRA == 0
            && super::super::facts::started_repetition(language, n.value.symbol, pos, None)
        {
            repeat_sym = Some(n.value.symbol);
        }
        scan = n.parent;
    }
    Ok(None)
}

/// Keep a completed EOF body inside its unclosed paired opener when recovery entered through
/// `contextual_end_unit` (`recover_versions_finish_cost::keeps_eof_body`).
fn keeps_eof_body(
    machine: &Machine<'_>,
    failed: &Frontier,
    past: Head,
    caller: StackId,
    contextual_end: (ProbeCursor, StateId, crate::language::SymbolId),
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let pos = failed.head.cursor.pos;
    if failed.island_skips > 0 || failed.head.cursor != past.cursor {
        return Ok(false);
    }
    let past_top = machine.arena.stack(past.stack);
    let Some(open_id) = past_top.parent else {
        return Ok(false);
    };
    let open_node = machine.arena.stack(open_id);
    if open_node.depth_non_extra <= 2
        || machine.arena.stack(caller).depth_non_extra > open_node.depth_non_extra
    {
        return Ok(false);
    }
    let open = open_node.value;
    let body = past_top.value;
    let leaf = machine.arena.stack(failed.head.stack).value;
    let language = machine.language();
    if open.flags & FLAG_EXTRA != 0
        || open.span.0 == open.span.1
        || !language.recovery_facts().is_opener(open.symbol)
        || body.flags & FLAG_EXTRA != 0
        || body.contained_err
        || body.span.1 != pos
        || !language.grammar_is_visible(body.symbol)
        || leaf.flags & FLAG_EXTRA != 0
        || leaf.contained_err
        || leaf.span.0 == leaf.span.1
        || leaf.span.1 != pos
        || contextual_end != (failed.head.cursor, leaf.state, leaf.symbol)
    {
        return Ok(false);
    }
    let Some(repeat_sym) =
        find_ancestor_repetition(machine, failed.head.stack, open_id, pos, work)?
    else {
        return Ok(false);
    };
    let Some(closer) = machine.paired_closer(open.symbol) else {
        return Ok(false);
    };
    if !matches!(
        crate::parse::actions::action(language, body.state, closer),
        Some(Action::Shift { extra: false, .. })
    ) {
        return Ok(false);
    }
    let (reached, chain) = journal_reduce_actions(
        machine,
        past.journal,
        failed.head.journal,
        super::context::MAX_JOURNAL_WALK,
        false,
        pos,
        work,
    )?;
    if !reached || chain.is_empty() {
        return Ok(false);
    }
    let first_ok = matches!(
        chain.first(),
        Some(Action::Reduce { production, child_count: 1 }) if {
            let unit = &language.productions[*production as usize];
            unit.plain_step(0) && language.grammar_is_visible(unit.lhs) && language.is_named(unit.lhs)
        }
    );
    Ok(first_ok
        && chain.iter().any(|a| {
            matches!(
                a,
                Action::Reduce { production, child_count: 2 }
                    if language.productions[*production as usize].lhs == repeat_sym
            )
        }))
}

#[cfg(all(test, feature = "compiler"))]
mod wave3_s3_tests {
    use super::super::super::machine::{Head, Machine, ObsOrigin, RecoveryOutcome, same_line_pop};
    use super::opens_layout_frame_at_boundary;
    use crate::Language;
    use crate::control::{Invocation, Phase, Refusal, RefusalKind, Work};
    use crate::parse::Parser;
    use crate::parse::deferred::ProbeCursor;
    use crate::parse::input::Input;
    use crate::table::Action;

    const GRAMMAR: &str = r#"{
        "name": "layout_frame_open_probe",
        "word": "ident",
        "extras": [{"type": "PATTERN", "value": "\\s"}],
        "externals": [
            {"type": "SYMBOL", "name": "_rise"},
            {"type": "SYMBOL", "name": "_fall"},
            {"type": "SYMBOL", "name": "_eol"}
        ],
        "rules": {
            "unit": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "clause"}},
            "clause": {
                "type": "SEQ",
                "members": [
                    {"type": "STRING", "value": "kw"},
                    {"type": "SYMBOL", "name": "ident"},
                    {"type": "STRING", "value": ":"},
                    {"type": "SYMBOL", "name": "block"}
                ]
            },
            "block": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "SYMBOL", "name": "_rise"},
                            {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "stmt"}},
                            {"type": "SYMBOL", "name": "_fall"}
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            {"type": "SYMBOL", "name": "stmt"},
                            {"type": "SYMBOL", "name": "_eol"}
                        ]
                    }
                ]
            },
            "stmt": {
                "type": "SEQ",
                "members": [
                    {"type": "SYMBOL", "name": "ident"},
                    {"type": "STRING", "value": "("},
                    {"type": "SYMBOL", "name": "ident"},
                    {"type": "STRING", "value": ")"}
                ]
            },
            "ident": {"type": "PATTERN", "value": "[a-z]+"}
        }
    }"#;

    const SCANNER: &str = r#"{
        "version": 1,
        "selection": "first",
        "tab": 8,
        "tokens": [
            {"external": "_rise", "primitive": "layout", "action": "indent", "recovery": true},
            {"external": "_fall", "primitive": "layout", "action": "dedent", "recovery": true},
            {"external": "_fall", "primitive": "layout", "action": "dedent", "context": {"unconditional": true}, "skip": "space", "peek": true, "guard": {"not_valid": ["_eol"]}},
            {"external": "_eol", "primitive": "layout", "action": "newline"}
        ]
    }"#;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn shift_tokens(
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
        count: usize,
    ) -> TestResult<Head> {
        for _ in 0..count {
            let caller = machine.arena.stack(head.stack).value;
            let (token, after) = input
                .observe_at(caller.state, head.cursor, Phase::Recover)
                .ok_or("token missing")?;
            let [
                Action::Shift {
                    state,
                    extra: false,
                },
            ] = machine.language().table.actions(caller.state, token.symbol)
            else {
                return Err("expected shift action".into());
            };
            let next_state = *state;
            head.look = Some(input.build_observation(
                caller.state,
                head.cursor,
                token,
                after,
                ObsOrigin::ErrorLexer,
                caller.public,
            ));
            let RecoveryOutcome::Continue(shifted) =
                machine.apply_known_shift(head, next_state, false)?
            else {
                return Err("shift rejected".into());
            };
            head = shifted;
        }
        Ok(head)
    }

    #[test]
    fn frame_opening_layout_boundary_allows_same_line_caller_shift() -> TestResult {
        let compiled = crate::compile_grammar_json(GRAMMAR, Some(SCANNER))?;
        let loaded = Language::from_bytes(&compiled.to_bytes())?;
        let src = b"kw aa: yy\n    bb(xx)\n";

        for language in [&compiled, &loaded] {
            let mut input = Input::with_ranges_and_control(language, src, &[], None)
                .ok_or("input init failed")?;
            let (mut machine, start) = Machine::start(
                language,
                None,
                ProbeCursor {
                    pos: 0,
                    snapshot: 0,
                },
            )?;
            let start_state = machine.arena.stack(start.stack).value.state;
            let colon = shift_tokens(&mut machine, &mut input, start, 3)?;
            let colon_state = machine.arena.stack(colon.stack).value.state;
            let damaged = shift_tokens(&mut machine, &mut input, colon, 1)?;
            let damaged_val = machine.arena.stack(damaged.stack).value;

            let work = Work::new(None, Phase::Recover);
            assert!(same_line_pop(
                &machine,
                src,
                damaged.stack,
                colon.stack,
                None,
                damaged.cursor.pos,
                work,
            )?);

            // Positive: frame-opening indent shifts at `colon_state` on the indented body line.
            let (rise_tok, rise_after) = input
                .observe_at(colon_state, damaged.cursor, Phase::Recover)
                .ok_or("rise boundary missing")?;
            let rise_look = input.build_observation(
                damaged_val.state,
                damaged.cursor,
                rise_tok,
                rise_after,
                ObsOrigin::ErrorLexer,
                damaged_val.public,
            );
            assert!(opens_layout_frame_at_boundary(
                language,
                colon_state,
                damaged.cursor,
                rise_look,
            ));
            // Negative: outer caller that does not shift `_rise` stays rejected.
            assert!(!opens_layout_frame_at_boundary(
                language,
                start_state,
                damaged.cursor,
                rise_look,
            ));

            // Negative: physical tokens on the same line (not layout boundaries) return false.
            let same_line_src = b"kw aa: yy bb";
            let mut same_line_input =
                Input::with_ranges_and_control(language, same_line_src, &[], None)
                    .ok_or("same-line input failed")?;
            let (mut sl_machine, sl_start) = Machine::start(
                language,
                None,
                ProbeCursor {
                    pos: 0,
                    snapshot: 0,
                },
            )?;
            let sl_damaged = shift_tokens(&mut sl_machine, &mut same_line_input, sl_start, 4)?;
            let sl_val = sl_machine.arena.stack(sl_damaged.stack).value;
            let (word_tok, word_after) = same_line_input
                .observe_at(colon_state, sl_damaged.cursor, Phase::Recover)
                .ok_or("same-line token missing")?;
            let word_look = same_line_input.build_observation(
                sl_val.state,
                sl_damaged.cursor,
                word_tok,
                word_after,
                ObsOrigin::ErrorLexer,
                sl_val.public,
            );
            assert!(!opens_layout_frame_at_boundary(
                language,
                colon_state,
                sl_damaged.cursor,
                word_look,
            ));

            // Negative: same-line EOF observation never triggers frame-opening exemption.
            let eof_src = b"kw aa: yy";
            let mut eof_input = Input::with_ranges_and_control(language, eof_src, &[], None)
                .ok_or("eof input failed")?;
            let (mut eof_machine, eof_start) = Machine::start(
                language,
                None,
                ProbeCursor {
                    pos: 0,
                    snapshot: 0,
                },
            )?;
            let eof_damaged = shift_tokens(&mut eof_machine, &mut eof_input, eof_start, 4)?;
            let eof_val = eof_machine.arena.stack(eof_damaged.stack).value;
            let (end_tok, end_after) = eof_input
                .observe_at(colon_state, eof_damaged.cursor, Phase::Recover)
                .ok_or("eof look missing")?;
            let end_look = eof_input.build_observation(
                eof_val.state,
                eof_damaged.cursor,
                end_tok,
                end_after,
                ObsOrigin::PhysicalEof,
                eof_val.public,
            );
            assert!(!opens_layout_frame_at_boundary(
                language,
                colon_state,
                eof_damaged.cursor,
                end_look,
            ));

            // End-to-end positive and negative parse controls on compiled + loaded Language.
            let clean = Parser::new(language).parse(b"kw aa:\n    bb(xx)\n", None)?;
            assert!(!clean.root().has_error());
            let broken_eof = Parser::new(language).parse(eof_src, None)?;
            assert!(broken_eof.root().has_error());
        }

        let fuel = Invocation::new(1);
        let refused = Parser::new(&loaded).parse_with_control(src, None, &fuel);
        assert!(matches!(
            refused,
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        Ok(())
    }
}

#[cfg(all(test, feature = "compiler"))]
mod wave3_s3_gemini_tests {
    use crate::Language;
    use crate::control::{Invocation, Refusal, RefusalKind};
    use crate::parse::{parse, parse_with_control};

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    const AUTO_SEP_GRAMMAR: &str = r#"{
        "name": "auto_sep_reopen_fixture",
        "externals": [{"type": "SYMBOL", "name": "_auto_sep"}],
        "inline": ["_sep"],
        "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
        "rules": {
            "root": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "_item"}},
            "_item": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "block"},
                {"type": "SYMBOL", "name": "stmt"}
            ]},
            "block": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "{"},
                {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "_item"}},
                {"type": "STRING", "value": "}"}
            ]},
            "stmt": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "ask"},
                {"type": "SYMBOL", "name": "word"},
                {"type": "SYMBOL", "name": "_sep"}
            ]},
            "_sep": {"type": "CHOICE", "members": [
                {"type": "STRING", "value": ";"},
                {"type": "SYMBOL", "name": "_auto_sep"}
            ]},
            "word": {"type": "PATTERN", "value": "[vw]+"}
        }
    }"#;

    const AUTO_SEP_SCANNER: &str = r#"{
        "version": 1,
        "tokens": [
            {"external": "_auto_sep", "primitive": "eof", "skip": "space"},
            {"external": "_auto_sep", "primitive": "boundary", "skip": "space", "following": "}", "unicode": false}
        ]
    }"#;

    #[test]
    fn physical_separator_reopens_zero_width_external_after_skipped_closer() -> TestResult {
        let compiled = crate::compile_grammar_json(AUTO_SEP_GRAMMAR, Some(AUTO_SEP_SCANNER))?;
        let bytes = compiled.to_bytes();
        let loaded = Language::from_bytes(&bytes)?;
        let damaged = b"ask v}; ask w;";
        let no_semi = b"ask v} ask w;";
        let valid_block = b"{ ask v }";
        let valid_semi = b"ask v; ask w;";

        for language in [&compiled, &loaded] {
            assert!(!parse(language, valid_block).root().has_error());
            assert!(!parse(language, valid_semi).root().has_error());

            let tree = parse(language, damaged);
            let first = tree.root().child(0).ok_or("first stmt missing")?;
            assert_eq!(first.kind(), "stmt");
            assert_eq!((first.start_byte(), first.end_byte()), (0, 7));
            assert_eq!(first.child_count(), 4);
            let err = first.child(2).ok_or("error missing")?;
            assert!(err.is_error());
            assert_eq!((err.start_byte(), err.end_byte()), (5, 6));
            let semi = first.child(3).ok_or("semicolon missing")?;
            assert_eq!(semi.kind(), ";");
            assert_eq!((semi.start_byte(), semi.end_byte()), (6, 7));
            let second = tree.root().child(1).ok_or("second stmt missing")?;
            assert_eq!(second.kind(), "stmt");
            assert!(!second.has_error());
            assert_eq!((second.start_byte(), second.end_byte()), (8, 14));

            let fallback = parse(language, no_semi);
            let fallback_first = fallback.root().child(0).ok_or("fallback err missing")?;
            assert!(fallback_first.is_error());
            assert_eq!((fallback_first.start_byte(), fallback_first.end_byte()), (0, 6));
            let fallback_second = fallback.root().child(1).ok_or("fallback stmt missing")?;
            assert_eq!(fallback_second.kind(), "stmt");
            assert!(!fallback_second.has_error());
            assert_eq!((fallback_second.start_byte(), fallback_second.end_byte()), (7, 13));
        }

        let fuel = Invocation::new(1);
        assert!(matches!(
            parse_with_control(&loaded, damaged, &[], None, &fuel),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        Ok(())
    }

    const COALESCE_GRAMMAR: &str = r#"{
        "name": "coalesce_sibling_fixture",
        "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
        "rules": {
            "root": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "item"}},
            "item": {"type": "PATTERN", "value": "[vw]+"}
        }
    }"#;

    fn probe_in_session_coalesce(
        language: &Language,
        prior_err_cost: u32,
        control: Option<&dyn crate::control::Control>,
    ) -> Result<(u32, u32, bool), Box<dyn std::error::Error>> {
        use super::super::super::facts::RECOVERY_COST;
        use super::super::super::frontier::{
            PastTag, Policy, SessionConfig, SessionStats, returned_frontier,
        };
        use super::super::super::machine::{
            Head, HeadPhase, Machine, ObsOrigin, ReturnTarget, StackValue,
        };
        use super::super::context::SessionEnv;
        use super::{
            ErrorStepContext, LayoutEndKind, ReturnAcceptance, ReturnCandidate, ReturnDirectness,
            ReturnPassCtx, ReturnPassFlags, StepBoundary, TargetItem, try_arbitrate_alt_past,
        };
        use crate::control::{Phase, Work};
        use crate::language::ERROR;
        use crate::parse::deferred::ProbeCursor;
        use crate::parse::input::Input;
        use crate::tree::FLAG_EXTRA;

        let source = b"v w v w v";
        let mut input =
            Input::with_ranges_and_control(language, source, &[], None).ok_or("input init failed")?;
        let (mut machine, start) = Machine::start(
            language,
            None,
            ProbeCursor {
                pos: 0,
                snapshot: 0,
            },
        )?;
        let item_idx = language
            .symbols
            .iter()
            .position(|sym| sym.name.as_ref() == "item")
            .ok_or("item symbol missing")?;
        let item_sym = u16::try_from(item_idx)?;
        let base_val = machine.arena.stack(start.stack).value;
        let err_stack = machine.arena.push_stack(
            Some(start.stack),
            StackValue {
                state: base_val.state,
                public: base_val.public,
                symbol: ERROR,
                span: (0, 1),
                flags: FLAG_EXTRA,
                visible_weight: 1,
                contained_err: true,
                err_cost: prior_err_cost,
                is_error_node: true,
                empty_end: None,
            },
        )?;
        let mid_stack = machine.arena.push_stack(
            Some(err_stack),
            StackValue {
                state: base_val.state,
                public: base_val.public,
                symbol: item_sym,
                span: (2, 3),
                flags: 0,
                visible_weight: 1,
                contained_err: false,
                err_cost: 0,
                is_error_node: false,
                empty_end: None,
            },
        )?;
        let leaf_stack = machine.arena.push_stack(
            Some(mid_stack),
            StackValue {
                state: base_val.state,
                public: base_val.public,
                symbol: item_sym,
                span: (4, 7),
                flags: 0,
                visible_weight: 1,
                contained_err: false,
                err_cost: 0,
                is_error_node: false,
                empty_end: None,
            },
        )?;
        let reduced_stack = machine.arena.push_stack(
            Some(err_stack),
            StackValue {
                state: base_val.state,
                public: base_val.public,
                symbol: item_sym,
                span: (2, 7),
                flags: 0,
                visible_weight: 1,
                contained_err: false,
                err_cost: 0,
                is_error_node: false,
                empty_end: None,
            },
        )?;
        let cursor = ProbeCursor {
            pos: 7,
            snapshot: 0,
        };
        let (token, after) = input
            .observe_at(base_val.state, cursor, Phase::Recover)
            .ok_or("lookahead missing")?;
        let look = input.build_observation(
            base_val.state,
            cursor,
            token,
            after,
            ObsOrigin::ErrorLexer,
            base_val.public,
        );
        let island = machine.arena.push_island(None, cursor.pos)?;
        let primary_past = Head {
            stack: leaf_stack,
            cursor,
            look: Some(look),
            phase: HeadPhase::ErrorMode(island),
            ..start
        };
        let sibling_past = Head {
            stack: reduced_stack,
            cursor,
            look: Some(look),
            phase: HeadPhase::ErrorMode(island),
            ..start
        };
        let tag = PastTag {
            owner: 0,
            origin: None,
            is_twin: false,
            unowned_alias: false,
            floor_depth: 0,
        };
        let frontier_cost = prior_err_cost.saturating_add(RECOVERY_COST);
        let mut frontier = returned_frontier(primary_past, tag, frontier_cost, 0, 0, 0, None, 0);
        frontier.pasts = vec![primary_past, sibling_past];
        frontier.past_tags = vec![tag, tag];
        let target = ReturnTarget {
            depth: 1,
            past_idx: 0,
            caller: mid_stack,
            state: base_val.state,
            end_pos: 3,
            is_empty_root: false,
        };
        let (init_ret, init_cost, init_pop, init_start) = machine
            .return_with_island_unchecked(source, primary_past, mid_stack, frontier_cost, None, 0)?
            .ok_or("primary return rejected")?;
        let mut cand = ReturnCandidate {
            returned: init_ret,
            cost: init_cost,
            popped_count: init_pop,
            ret_start: init_start,
            tag,
            alt: None,
        };
        let config = SessionConfig {
            policy: Policy::TransitiveProgress,
            complete: false,
            separate_owners: false,
            linked_return: false,
        };
        let ctx = ErrorStepContext {
            current_head: primary_past,
            current_state: base_val.state,
            current_cursor: cursor,
            look,
            step_boundary: StepBoundary::Midstream,
            layout_end: LayoutEndKind::None,
            crossed_layout: false,
            permits_pop: true,
            pre_return_live: 1,
            config,
            inserted_peer: None,
            admission: (1, 1),
        };
        let pasts_slice = [primary_past, sibling_past];
        let targets = [target];
        let pass = ReturnPassCtx {
            index: 0,
            ctx: &ctx,
            flags: ReturnPassFlags {
                layout_only_tail: false,
                fresh_error: false,
                shifted_peer: false,
                first_new: 1,
            },
            pasts_slice: &pasts_slice,
            targets: &targets,
            observed_covered: &[],
            sealed_pair: None,
        };
        let item = TargetItem {
            base_past: primary_past,
            target,
            tag,
            acceptance: ReturnAcceptance {
                directness: ReturnDirectness::Direct {
                    observed_line: false,
                    verified_layout_end: false,
                },
                empty_end: false,
            },
        };
        let mut env = SessionEnv {
            machine: &mut machine,
            input: &mut input,
            source,
            work: Work::new(control, Phase::Recover),
            config,
            stats: SessionStats::default(),
            next_birth: 1,
        };
        try_arbitrate_alt_past(&mut env, &frontier, &pass, &item, (1, sibling_past), &mut cand)?;
        Ok((init_cost, cand.cost, cand.alt.is_some()))
    }

    #[test]
    fn in_session_error_coalesces_across_reduced_sibling_past_only() -> TestResult {
        let compiled = crate::compile_grammar_json(COALESCE_GRAMMAR, None)?;
        let bytes = compiled.to_bytes();
        let loaded = Language::from_bytes(&bytes)?;

        for language in [&compiled, &loaded] {
            assert!(!parse(language, b"v w v w v").root().has_error());

            let (init_cost, final_cost, has_alt) = probe_in_session_coalesce(language, 601, None)?;
            assert_eq!(init_cost, 1204);
            assert_eq!(final_cost, 707);
            assert!(has_alt);

            let (prior_init, prior_final, prior_alt) =
                probe_in_session_coalesce(language, 0, None)?;
            assert_eq!(prior_init, 603);
            assert_eq!(prior_final, 603);
            assert!(!prior_alt);
        }

        let fuel = Invocation::new(1);
        let refused = probe_in_session_coalesce(&loaded, 601, Some(&fuel));
        let err = refused.err().ok_or("expected fuel refusal")?;
        let refusal = err
            .downcast_ref::<Refusal>()
            .ok_or("expected Refusal error")?;
        assert_eq!(refusal.kind, RefusalKind::Fuel);
        Ok(())
    }
}

#[cfg(all(test, feature = "compiler"))]
mod literal_reopen_tests {
    use super::super::super::frontier::{
        PastTag, Policy, SessionConfig, SessionStats, returned_frontier,
    };
    use super::super::super::machine::{
        Head, Machine, ObsOrigin, Operator, RecoveryOutcome, ReturnTarget, Step,
    };
    use super::super::context::SessionEnv;
    use super::{
        ErrorStepContext, LayoutEndKind, StepBoundary, admit_literal_reopen, literal_reopen_caller,
    };
    use crate::Language;
    use crate::control::{Invocation, Phase, Refusal, RefusalKind, Work};
    use crate::parse::deferred::ProbeCursor;
    use crate::parse::input::Input;
    use crate::parse::{parse, parse_with_control};
    use crate::table::Action;

    const GRAMMAR: &str = r#"{
        "name":"reopen_fixture", "word":"word",
        "rules":{
            "root":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"p"},
                    {"type":"SYMBOL","name":"unit"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"z"},
                    {"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]}]},
            "unit":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"'"},{"type":"STRING","value":"'"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"'"},
                    {"type":"SYMBOL","name":"word"},{"type":"STRING","value":"'"}]}]},
            "word":{"type":"PATTERN","value":"[vw]+"}
        }
    }"#;

    const CONCAT_GRAMMAR: &str = r#"{
        "name":"concat_fixture", "word":"word",
        "rules":{
            "root":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"p"},
                    {"type":"SYMBOL","name":"chain"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"z"},
                    {"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]}]},
            "chain":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"unit"}},
            "unit":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"'"},{"type":"STRING","value":"'"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"'"},
                    {"type":"SYMBOL","name":"body"},{"type":"STRING","value":"'"}]}]},
            "body":{"type":"PATTERN","value":"[x]+"},
            "word":{"type":"PATTERN","value":"[vw]+"}
        }
    }"#;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn shift_prefix(
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
    ) -> TestResult<Head> {
        for _ in 0..3 {
            let caller = machine.arena.stack(head.stack).value;
            let (token, after) = input
                .observe_at(caller.state, head.cursor, Phase::Recover)
                .ok_or("prefix token missing")?;
            let [
                Action::Shift {
                    state,
                    extra: false,
                },
            ] = machine.language().table.actions(caller.state, token.symbol)
            else {
                return Err("prefix shift missing".into());
            };
            head.look = Some(input.build_observation(
                caller.state,
                head.cursor,
                token,
                after,
                ObsOrigin::ErrorLexer,
                caller.public,
            ));
            let RecoveryOutcome::Continue(shifted) =
                machine.apply_known_shift(head, *state, false)?
            else {
                return Err("prefix shift rejected".into());
            };
            head = shifted;
        }
        Ok(head)
    }

    fn skipped_word(
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        mut head: Head,
    ) -> TestResult<Head> {
        let opener = machine
            .arena
            .stack(head.stack)
            .parent
            .ok_or("opener missing")?;
        let opener = machine.arena.stack(opener).value;
        let raw = machine.arena.stack(head.stack).value;
        let word = input
            .recovery_word(head.cursor)
            .ok_or("skipped word missing")?;
        head.look = Some(input.build_observation(
            raw.state,
            head.cursor,
            word.token,
            word.after,
            ObsOrigin::ErrorLexer,
            raw.public,
        ));
        let RecoveryOutcome::Continue(mut head) = machine.apply(input, head, Operator::SkipUnit)?
        else {
            return Err("fixture skip rejected".into());
        };
        let (token, after) = input
            .observe_at(opener.state, head.cursor, Phase::Recover)
            .ok_or("held literal missing")?;
        head.look = Some(input.build_observation(
            raw.state,
            head.cursor,
            token,
            after,
            ObsOrigin::ErrorLexer,
            raw.public,
        ));
        Ok(head)
    }

    #[test]
    fn adjacent_skipped_word_reopens_the_existing_literal_receiver() -> TestResult {
        let compiled = crate::compile_grammar_json(GRAMMAR, None)?;
        let bytes = compiled.to_bytes();
        let loaded = Language::from_bytes(&bytes)?;

        for language in [&compiled, &loaded] {
            let mut input = Input::with_ranges_and_control(language, b"p''w';", &[], None)
                .ok_or("input init failed")?;
            let (mut machine, start) = Machine::start(
                language,
                None,
                ProbeCursor {
                    pos: 0,
                    snapshot: 0,
                },
            )?;
            let empty = shift_prefix(&mut machine, &mut input, start)?;
            let skipped = skipped_word(&mut machine, &mut input, empty)?;
            let caller = machine
                .arena
                .stack(empty.stack)
                .parent
                .ok_or("opener missing")?;
            let work = Work::new(None, Phase::Recover);
            assert_eq!(
                literal_reopen_caller(&machine, &mut input, skipped, empty.cursor, work)?,
                Some(caller)
            );
            let (returned, _, popped, start_pos) = machine
                .return_with_island_unchecked(b"p''w';", skipped, caller, 0, Some((3, 4)), 1)?
                .ok_or("fixture return rejected")?;
            assert_eq!((popped, start_pos), (1, 2));
            let ret = machine
                .arena
                .journal(returned.journal.ok_or("return not recorded")?);
            assert!(matches!(ret.step, Step::Return { span: (2, 4), .. }));
            assert!(
                literal_reopen_caller(&machine, &mut input, empty, empty.cursor, work)?.is_none()
            );
            assert!(!parse(language, b"p'';").root().has_error());

            let fuel = Invocation::new(1);
            let journal = skipped.journal;
            assert!(matches!(
                literal_reopen_caller(
                    &machine,
                    &mut input,
                    skipped,
                    empty.cursor,
                    Work::new(Some(&fuel), Phase::Recover)
                ),
                Err(Refusal {
                    kind: RefusalKind::Fuel,
                    ..
                })
            ));
            assert_eq!(skipped.journal, journal);
        }
        Ok(())
    }

    #[test]
    fn literal_reopen_preserves_depth_zero_concatenation_target() -> TestResult {
        let compiled = crate::compile_grammar_json(CONCAT_GRAMMAR, None)?;
        let bytes = compiled.to_bytes();
        let loaded = Language::from_bytes(&bytes)?;
        let source = b"p''w'x';";

        for language in [&compiled, &loaded] {
            assert!(!parse(language, b"p'''x';").root().has_error());

            let mut input = Input::with_ranges_and_control(language, source, &[], None)
                .ok_or("input init failed")?;
            let (mut machine, start) = Machine::start(
                language,
                None,
                ProbeCursor {
                    pos: 0,
                    snapshot: 0,
                },
            )?;
            let empty = shift_prefix(&mut machine, &mut input, start)?;
            let skipped = skipped_word(&mut machine, &mut input, empty)?;
            let look = skipped.look.ok_or("reopen lookahead missing")?;
            let caller = machine
                .arena
                .stack(empty.stack)
                .parent
                .ok_or("opener missing")?;
            let opener_state = machine.arena.stack(caller).value.state;
            let opening_shift = Action::Shift {
                state: opener_state,
                extra: false,
            };

            let mut concat_past = empty;
            for _ in 0..4 {
                let st = machine.arena.stack(concat_past.stack).value.state;
                if language.table.actions(st, look.token.symbol) == [opening_shift] {
                    break;
                }
                let &[action] = machine.potential_reductions(st)? else {
                    return Err("expected unique reduction to concat receiver".into());
                };
                concat_past = machine
                    .apply_potential_reduce(concat_past, action)?
                    .ok_or("concat projection failed")?;
            }
            let concat_val = machine.arena.stack(concat_past.stack).value;
            assert_eq!(
                language.table.actions(concat_val.state, look.token.symbol),
                [opening_shift]
            );
            let prefix_caller = machine
                .arena
                .stack(concat_past.stack)
                .parent
                .ok_or("prefix caller missing")?;
            let prefix_val = machine.arena.stack(prefix_caller).value;
            assert_eq!(
                language.table.actions(prefix_val.state, look.token.symbol),
                [opening_shift]
            );

            let tag = PastTag {
                owner: 0,
                origin: None,
                is_twin: false,
                unowned_alias: false,
                floor_depth: 0,
            };
            let mut frontier = returned_frontier(skipped, tag, 601, 1, 0, 3, None, 0);
            frontier.island_skips = 1;
            frontier.island_origin = empty.cursor;
            frontier.past_tags = vec![tag];
            let config = SessionConfig {
                policy: Policy::TransitiveProgress,
                complete: false,
                separate_owners: false,
                linked_return: false,
            };
            let ctx = ErrorStepContext {
                current_head: skipped,
                current_state: machine.arena.stack(skipped.stack).value.state,
                current_cursor: skipped.cursor,
                look,
                step_boundary: StepBoundary::Midstream,
                layout_end: LayoutEndKind::None,
                crossed_layout: false,
                permits_pop: true,
                pre_return_live: 1,
                config,
                inserted_peer: None,
                admission: (0, 0),
            };
            let mut targets = vec![
                ReturnTarget {
                    depth: 0,
                    past_idx: 0,
                    caller: concat_past.stack,
                    state: concat_val.state,
                    end_pos: concat_val.span.1,
                    is_empty_root: false,
                },
                ReturnTarget {
                    depth: 1,
                    past_idx: 0,
                    caller: prefix_caller,
                    state: prefix_val.state,
                    end_pos: prefix_val.span.1,
                    is_empty_root: false,
                },
            ];
            let mut env = SessionEnv {
                machine: &mut machine,
                input: &mut input,
                source,
                work: Work::new(None, Phase::Recover),
                config,
                stats: SessionStats::default(),
                next_birth: 1,
            };
            admit_literal_reopen(&mut env, &frontier, &ctx, &mut targets, 1)?;
            assert_eq!(targets.len(), 3);
            assert_eq!((targets[0].depth, targets[0].caller), (0, concat_past.stack));
            assert_eq!((targets[1].depth, targets[1].caller), (1, caller));
            assert_eq!((targets[2].depth, targets[2].caller), (1, prefix_caller));

            let tree = parse(language, source);
            let root = tree.root();
            assert_eq!(root.named_child_count(), 1);
            let chain = root.named_child(0).ok_or("chain missing")?;
            assert_eq!((chain.kind(), chain.start_byte(), chain.end_byte()), ("chain", 1, 7));
            assert_eq!(chain.named_child_count(), 3);
            let first = chain.named_child(0).ok_or("first unit missing")?;
            let err = chain.named_child(1).ok_or("error node missing")?;
            let second = chain.named_child(2).ok_or("second unit missing")?;
            assert_eq!((first.kind(), first.start_byte(), first.end_byte()), ("unit", 1, 3));
            assert!(!first.has_error());
            assert!(err.is_error());
            assert_eq!((err.start_byte(), err.end_byte()), (3, 4));
            assert_eq!((second.kind(), second.start_byte(), second.end_byte()), ("unit", 4, 7));
            assert!(!second.has_error());
        }

        let fuel = Invocation::new(1);
        assert!(matches!(
            parse_with_control(&loaded, source, &[], None, &fuel),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        Ok(())
    }
}
