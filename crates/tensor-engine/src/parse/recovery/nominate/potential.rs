//! Bounded lookahead-free potential-reduction expansion from a paused/error seed.
//! Leaf module in `nominate/` (zero sibling deps).

use crate::control::{Refusal, Work};
use crate::language::{END, SymbolId, SymbolRole};
use crate::parse::actions::same_node;
use crate::parse::deferred::version_law::MAX_VERSIONS;
use crate::parse::input::Input;
use crate::parse::recovery::eof::{
    EofCompletion, complete_word_before_eof_literal, completes_accepting_document,
    completes_document_root, empty_suffix_completion, eof_alias_has_owner, eof_completion,
    filter_eof_potential_pasts, retain_eof_reachable, top_non_extra,
};
use crate::parse::recovery::facts::{SUMMARY_DEPTH, deferred_plan_actions, grouping_closer};
use crate::parse::recovery::frontier::OriginSpan;
use crate::parse::recovery::machine::{
    Head, Machine, Observation, StackId, StackValue, preferred_eof_unit_info,
};
use crate::states::PublicState;
use crate::table::{Action, StateId};
use crate::tree::{FLAG_EXTRA, FLAG_MISSING};

pub(super) fn has_repaired_unit_above(
    machine: &Machine<'_>,
    top: StackId,
    caller: StackId,
    pos: u32,
    work: Work<'_>,
    span_limit: Option<u32>,
) -> Result<bool, Refusal> {
    let mut cur = top;
    while cur != caller {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(cur);
        let v = node.value;
        let span_ok = match span_limit {
            Some(end_pos) => v.span.0 < end_pos && end_pos < v.span.1 && v.span.1 == pos,
            None => v.span.1 > v.span.0,
        };
        if v.flags & FLAG_EXTRA == 0 && v.contained_err && v.visible_weight == 1 && span_ok {
            return Ok(true);
        }
        let Some(p) = node.parent else { break };
        cur = p;
    }
    Ok(false)
}

#[derive(Clone)]
struct PotentialPast {
    head: Head,
    chain: Vec<Action>,
    unowned: bool,
    floor: usize,
    heads: Vec<StateId>,
    origin: Option<OriginSpan>,
}

struct PotentialExpandCfg<'a> {
    prefixes: &'a [Vec<Action>],
    at_end: bool,
    fresh_eof: bool,
    seed_missing: bool,
    base_cost: u32,
}

enum SeedInit {
    Immediate(Vec<(Head, bool, usize, Option<OriginSpan>)>),
    Expand {
        seed: Head,
        seed_floor: usize,
        top_state: StateId,
        fresh_eof: bool,
        seed_missing: bool,
        projected_operand: Option<Action>,
        is_projection: bool,
        observed_handle: Option<StackValue>,
    },
}

enum PotentialStepOutcome {
    Skip,
    CompleteRootOnly,
    Push {
        past: Box<PotentialPast>,
        completes_root: bool,
    },
}

#[derive(Clone, Copy)]
enum RowChoice {
    Unopposed,
    Wrapper(SymbolId),
    MultipleWrappers,
}

impl RowChoice {
    fn prefers_completed(self, direct: SymbolId) -> bool {
        match self {
            Self::Unopposed => false,
            Self::Wrapper(wrapper) => direct < wrapper,
            Self::MultipleWrappers => true,
        }
    }
}

#[derive(Clone, Copy)]
struct PotentialStepFlags {
    completing: bool,
    has_shift: bool,
    observed_closer: bool,
    row_choice: RowChoice,
}

enum Expansion {
    New,
    Contracted,
    Stop,
}

struct PotentialFrontier {
    pasts: Vec<PotentialPast>,
    cursor: usize,
    cap: usize,
}

#[derive(Clone, Copy)]
struct PotentialAdvanceFlags {
    complete_frame: bool,
    replace: bool,
    prefer_first: bool,
}

impl PotentialFrontier {
    fn revisit(
        &self,
        machine: &Machine<'_>,
        base: &PotentialPast,
        fresh_eof: bool,
        work: Work<'_>,
    ) -> Result<Expansion, Refusal> {
        let top = machine.arena.stack(base.head.stack);
        let mut repeated = false;
        for earlier in &self.pasts[..self.cursor] {
            let previous = machine.arena.stack(earlier.head.stack);
            if previous.value.state != top.value.state {
                continue;
            }
            if !fresh_eof || previous.depth_non_extra <= top.depth_non_extra {
                return Ok(Expansion::Stop);
            }
            repeated = true;
        }
        if !repeated {
            return Ok(Expansion::New);
        }
        let summary = machine.summary(top.value.state)?;
        if summary.can_shift() || summary.single_reduction.is_none() {
            return Ok(Expansion::Stop);
        }
        work.require(base.head.cursor.pos as usize, base.chain.len())?;
        let steps = base
            .chain
            .iter()
            .filter(|&&step| !crate::parse::actions::transparent_unit(machine.language(), step))
            .count();
        Ok(if steps < MAX_VERSIONS + 2 {
            Expansion::Contracted
        } else {
            Expansion::Stop
        })
    }

    fn advance(
        &mut self,
        machine: &Machine<'_>,
        base_stack: StackId,
        flags: PotentialAdvanceFlags,
        mut reduced: Vec<PotentialPast>,
    ) {
        let multi_non_extra = flags.complete_frame
            && machine.arena.stack(base_stack).depth_non_extra >= 3;
        if multi_non_extra
            && reduced.len() == 1
            && {
                let only_node = machine.arena.stack(reduced[0].head.stack);
                only_node.depth_non_extra == 2
                    && only_node.value.flags & FLAG_EXTRA == 0
                    && only_node.value.contained_err
                    && machine.is_visible_symbol(only_node.value.symbol)
            }
        {
            self.pasts[self.cursor] = reduced.swap_remove(0);
            self.cursor += 1;
        } else if flags.replace
            && let Some(next) = if flags.prefer_first {
                Some(reduced.remove(0))
            } else {
                reduced.pop()
            }
        {
            self.pasts[self.cursor] = next;
            self.pasts.extend(reduced);
            self.pasts.truncate(self.cap);
        } else {
            self.pasts.extend(reduced);
            self.pasts.truncate(self.cap);
            self.cursor += 1;
        }
    }
}

fn init_potential_pasts(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    work: Work<'_>,
    mut seed: Head,
    at_end: bool,
    seed_origin: Option<OriginSpan>,
) -> Result<SeedInit, Refusal> {
    let seed_floor = machine
        .arena
        .stack(seed.stack)
        .depth_non_extra
        .saturating_sub(SUMMARY_DEPTH);
    let top_seed = machine.arena.stack(seed.stack).value;
    let seed_top_non_extra =
        top_non_extra(machine, seed.stack, seed.cursor.pos, work)?.map_or(top_seed, |(_, _, v)| v);
    let fresh_eof = at_end
        && machine
            .language()
            .symbol(seed_top_non_extra.symbol)
            .is_some_and(|s| s.role == SymbolRole::Terminal);
    let seed_missing = seed_top_non_extra.flags & FLAG_MISSING != 0;
    if fresh_eof && complete_word_before_eof_literal(machine, input, work, &mut seed)? {
        let fl = machine
            .arena
            .stack(seed.stack)
            .depth_non_extra
            .saturating_sub(SUMMARY_DEPTH);
        return Ok(SeedInit::Immediate(vec![(seed, false, fl, seed_origin)]));
    }
    if at_end
        && let Some(look) = seed.look
        && look.token.symbol == END
        && look.token.start == seed.cursor.pos
        && look.token.end == seed.cursor.pos
        && look.after == seed.cursor
        && input.is_exhausted_layout_end(
            top_seed.state,
            top_seed.symbol,
            top_seed.flags & FLAG_EXTRA != 0,
            top_seed.contained_err,
            top_seed.span,
            seed.cursor,
        )
    {
        work.require_checkpoint(seed.cursor.pos as usize)?;
        return Ok(SeedInit::Immediate(vec![(
            seed,
            false,
            seed_floor,
            seed_origin,
        )]));
    }
    work.require_checkpoint(seed.cursor.pos as usize)?;
    let completion = if fresh_eof && !top_seed.contained_err {
        eof_completion(machine, input, seed, work)?
    } else {
        EofCompletion::Ordinary
    };
    let (projected_operand, is_projection, observed_handle) = match completion {
        EofCompletion::Raw => {
            return Ok(SeedInit::Immediate(vec![(
                seed,
                false,
                seed_floor,
                seed_origin,
            )]));
        }
        EofCompletion::Ordinary => (None, false, None),
        EofCompletion::ProjectOperand(act) => (act, true, None),
        EofCompletion::CompleteHandle(leaf) => (None, false, Some(leaf)),
    };
    Ok(SeedInit::Expand {
        seed,
        seed_floor,
        top_state: top_seed.state,
        fresh_eof,
        seed_missing,
        projected_operand,
        is_projection,
        observed_handle,
    })
}

fn retains_hidden_operand(
    machine: &Machine<'_>,
    base: &PotentialPast,
    top: StackValue,
) -> Result<bool, Refusal> {
    if !base.chain.is_empty()
        || top.flags != 0
        || machine.state_reaches_end(top.state)
        || base
            .head
            .look
            .is_none_or(|look| look.token.start >= look.token.end)
    {
        return Ok(false);
    }
    let summary = machine.summary(top.state)?;
    let Some(Action::Reduce {
        production,
        child_count: 3..,
    }) = summary.single_reduction
    else {
        return Ok(false);
    };
    let lang = machine.language();
    let rule = &lang.productions[production as usize];
    let [.., left, delimiter, right] = *rule.rhs else {
        return Ok(false);
    };
    let role = |symbol| lang.symbol(symbol).map(|s| s.role);
    Ok(summary.has_extra
        && rule.lhs != rule.rhs[0]
        && top.symbol == right
        && !lang.grammar_is_visible(rule.lhs)
        && !lang.grammar_is_visible(right)
        && lang.grammar_is_visible(delimiter)
        && role(rule.lhs) == Some(SymbolRole::NonTerminal)
        && role(right) == Some(SymbolRole::NonTerminal)
        && role(delimiter) == Some(SymbolRole::Terminal)
        && role(left) == Some(SymbolRole::NonTerminal))
}

fn should_preserve_raw_leaf(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    state: StateId,
    base: &PotentialPast,
    top_non_extra: Option<StackValue>,
    reds: &[Action],
    at_end: bool,
) -> Result<bool, Refusal> {
    if !base.chain.is_empty() {
        return Ok(false);
    }
    let summary = machine.summary(state)?;
    Ok(summary.has_extra
        && top_non_extra.is_some_and(|v| {
            if !at_end
                && v.state == state
                && v.flags == 0
                && !v.contained_err
                && !machine.is_visible_symbol(v.symbol)
                && !machine.state_reaches_end(state)
                && base.head.look.is_some_and(|look| {
                    let token = look.token;
                    token.start < token.end
                        && token.symbol != v.symbol
                        && input.observes_required_token(state, base.head.cursor, token)
                        && !machine.is_word_symbol(token.symbol)
                        && !machine.is_visible_symbol(token.symbol)
                        && machine
                            .language()
                            .symbol(token.symbol)
                            .is_some_and(|s| s.role == SymbolRole::Terminal)
                })
                && summary.single_reduction.is_some_and(|step| {
                    matches!(step, Action::Reduce { child_count: 1, .. })
                        && machine.visible_nodes_for(step) == 1
                })
            {
                return false;
            }
            (!at_end
                || !machine.is_visible_symbol(v.symbol)
                || (!reds.is_empty()
                    && reds
                        .iter()
                        .all(|a| matches!(a, Action::Reduce { child_count: 1, .. }))))
                && input.ordinary_token(v.symbol, v.span.0, v.span.1)
        }))
}

fn select_chosen_reductions(
    machine: &Machine<'_>,
    base: &PotentialPast,
    reds: Vec<Action>,
    fresh_eof: bool,
    top_contained_err: bool,
    first_projected: Option<Action>,
    work: Work<'_>,
) -> Result<(Vec<Action>, bool), Refusal> {
    let lang = machine.language();
    let projections = top_contained_err
        && reds.iter().all(|&a| {
            matches!(a, Action::Reduce { production, child_count: 1 }
                if lang.is_visible(lang.productions[production as usize].lhs))
        });
    if let Some(act) = first_projected {
        return Ok((vec![act], true));
    }
    if fresh_eof && !top_contained_err && base.chain.is_empty() && reds.len() > 1 {
        let top = machine.arena.stack(base.head.stack).value;
        work.require(base.head.cursor.pos as usize, reds.len())?;
        if machine.state_has_shift(top.state)?
            && reds
                .iter()
                .all(|&a| crate::parse::actions::transparent_unit(lang, a))
        {
            return Ok((reds, false));
        }
    }
    if fresh_eof && !projections {
        return Ok(
            match preferred_eof_unit_info(
                machine,
                base.head.stack,
                &reds,
                work,
                base.head.cursor.pos,
            )? {
                Some((act, unique)) => (vec![act], unique),
                None => (Vec::new(), false),
            },
        );
    }
    let n = reds.len();
    Ok((reds, n == 1))
}

fn is_observed_closer(machine: &Machine<'_>, look: Option<Observation>) -> bool {
    look.is_some_and(|l| {
        l.token.start < l.token.end
            && machine
                .language()
                .public_states
                .transition(l.origin, l.token.symbol)
                == PublicState::ERROR
            && grouping_closer(machine.language(), l.token.symbol)
    })
}

fn is_frame_close(machine: &Machine<'_>, head: Head, at_end: bool) -> bool {
    !at_end
        && head.look.is_some_and(|l| {
            l.token.start == l.token.end
                && l.after.snapshot != head.cursor.snapshot
                && machine.language().scanner.is_layout(l.token.symbol)
                && machine
                    .language()
                    .scanner
                    .is_layout_continuation(l.token.symbol)
        })
}

fn next_potential_unowned(
    machine: &Machine<'_>,
    input: &Input<'_, '_, '_>,
    base: &PotentialPast,
    action: Action,
    production: u32,
    multi_consumed: bool,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    let mut next_unowned = base.unowned;
    if crate::parse::actions::hidden_unit_projection(language, action) {
        if let Some(look) = base.head.look {
            next_unowned |= !eof_alias_has_owner(
                machine,
                input,
                base.head,
                &base.chain,
                look,
                work,
            )?;
        }
    } else if next_unowned
        && multi_consumed
        && language.productions.get(production as usize).is_some_and(|rule| {
            language.is_visible(rule.lhs)
                || rule
                    .children
                    .iter()
                    .any(|c| c.field != 0 || c.alias.is_some())
        })
    {
        next_unowned = false;
    }
    Ok(next_unowned)
}

fn advance_potential_heads(
    base_heads: &[StateId],
    next_state: StateId,
    owned_handle: bool,
    at_end: bool,
) -> Option<Vec<StateId>> {
    let mut next_heads = base_heads.to_vec();
    if !at_end {
        if owned_handle {
            next_heads.clear();
            next_heads.push(next_state);
        } else if !next_heads.contains(&next_state) {
            if next_heads.len() == MAX_VERSIONS + 2 {
                return None;
            }
            next_heads.push(next_state);
        }
    }
    Some(next_heads)
}

struct PotentialExpandCtx<'a, 'm, 's, 'i, 'c> {
    machine: &'a mut Machine<'m>,
    input: &'a Input<'s, 'i, 'c>,
    work: Work<'a>,
    cfg: PotentialExpandCfg<'a>,
    projected_operand: Option<Action>,
}

impl PotentialExpandCtx<'_, '_, '_, '_, '_> {
    fn step_reduction(
        &mut self,
        base: &PotentialPast,
        action: Action,
        flags: PotentialStepFlags,
    ) -> Result<PotentialStepOutcome, Refusal> {
        self.work.require(base.head.cursor.pos as usize, 1)?;
        if !self.cfg.prefixes.is_empty()
            && !self.cfg.prefixes.iter().any(|p| {
                p.strip_prefix(base.chain.as_slice())
                    .is_some_and(|rest| rest.first() == Some(&action))
            })
        {
            return Ok(PotentialStepOutcome::Skip);
        }
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            return Ok(PotentialStepOutcome::Skip);
        };
        if child_count == 0 {
            return Ok(PotentialStepOutcome::Skip);
        }
        let handle_summary = self.machine.reduce_handle_summary(base.head, child_count)?;
        if !self.cfg.at_end
            && self.cfg.prefixes.is_empty()
            && let Some((_, caller, handle)) = &handle_summary
            && self.machine.crosses_recursive_error(*caller, handle)
        {
            return Ok(PotentialStepOutcome::Skip);
        }
        let multi_consumed = handle_summary.as_ref().is_some_and(|(_, _, slice)| {
            slice
                .iter()
                .filter(|s| s.flags & FLAG_EXTRA == 0 && s.span.1 > s.span.0)
                .take(2)
                .count()
                == 2
        });
        let lhs = self.machine.language().productions[production as usize].lhs;
        let is_list = !self.machine.language().is_visible(lhs)
            && self.machine.language().productions[production as usize]
                .rhs
                .first()
                == Some(&lhs);
        let next_unowned = if self.cfg.at_end {
            next_potential_unowned(
                self.machine,
                self.input,
                base,
                action,
                production,
                multi_consumed,
                self.work,
            )?
        } else {
            base.unowned
        };
        let Some(mut next) = self.machine.apply_potential_reduce(base.head, action)? else {
            return Ok(PotentialStepOutcome::Skip);
        };
        if self.cfg.fresh_eof
            && !self.cfg.seed_missing
            && flags.has_shift
            && empty_suffix_completion(self.machine, None, action, base.head.cursor.pos, self.work)?
        {
            self.machine
                .mark_top_empty_end(&mut next, base.head.cursor.pos)?;
        }
        if completes_accepting_document(self.machine, next.stack)? {
            return Ok(PotentialStepOutcome::CompleteRootOnly);
        }
        let completes_root = !self.cfg.at_end
            && completes_document_root(
                self.machine,
                self.input,
                next.stack,
                flags.observed_closer,
                child_count > 1 && flags.row_choice.prefers_completed(lhs),
                self.work,
            )?;
        let next_node = self.machine.arena.stack(next.stack);
        let next_depth = next_node.depth_non_extra;
        let next_state = next_node.value.state;
        let next_val = next_node.value;
        let next_floor = if flags.completing {
            next_depth.saturating_sub(SUMMARY_DEPTH)
        } else if multi_consumed && !is_list {
            base.floor.min(next_depth.saturating_sub(SUMMARY_DEPTH))
        } else {
            base.floor
        };
        let Some(next_heads) =
            advance_potential_heads(&base.heads, next_state, multi_consumed, self.cfg.at_end)
        else {
            return Ok(PotentialStepOutcome::Skip);
        };
        let mut next_chain = base.chain.clone();
        next_chain.push(action);
        let mut next_origin = base.origin;
        if let Some(origin) = next_origin.as_mut() {
            origin.observe_reduce(
                self.machine.language(),
                next_val,
                action,
                self.cfg.base_cost,
                next.dynamic,
            );
        }
        Ok(PotentialStepOutcome::Push {
            past: Box::new(PotentialPast {
                head: next,
                chain: next_chain,
                unowned: next_unowned,
                floor: next_floor,
                heads: next_heads,
                origin: next_origin,
            }),
            completes_root,
        })
    }

    fn contracts_hidden_unit(
        &self,
        head: Head,
        top: StackValue,
        next: &PotentialPast,
    ) -> Result<bool, Refusal> {
        let &[
            unit @ Action::Reduce {
                production,
                child_count: 1,
            },
        ] = next.chain.as_slice()
        else {
            return Ok(false);
        };
        let Some(look) = head.look else {
            return Ok(false);
        };
        let lang = self.machine.language();
        let table = &lang.table;
        let hidden = |symbol| {
            lang.symbol(symbol)
                .is_some_and(|s| !s.visible && s.role == SymbolRole::NonTerminal)
        };
        let held = look.token.symbol;
        if top.flags != 0
            || top.contained_err
            || top.span.0 >= top.span.1
            || top.span.1 != head.cursor.pos
            || look.token.start >= look.token.end
            || !hidden(top.symbol)
            || lang.symbol(held).map(|s| s.role) != Some(SymbolRole::Terminal)
            || !table.actions(top.state, held).is_empty()
            || !crate::parse::actions::transparent_unit(lang, unit)
        {
            return Ok(false);
        }
        let rule = &lang.productions[production as usize];
        if rule.rhs.len() != 1 || rule.dynamic_precedence != 0 || rule.lhs == top.symbol {
            return Ok(false);
        }
        let pos = head.cursor.pos as usize;
        self.work.require(pos, 1)?;
        let Some(parent) = self.machine.arena.stack(head.stack).parent else {
            return Ok(false);
        };
        let caller = self.machine.arena.stack(parent).value.state;
        let Some(projected) = table.goto(caller, rule.lhs) else {
            return Ok(false);
        };
        if projected == top.state
            || table.goto(caller, top.symbol) != Some(top.state)
            || !table.actions(projected, held).is_empty()
            || self.machine.state_has_shift(projected)?
        {
            return Ok(false);
        }
        let mut shifts = false;
        for (_, cell) in table.action_cells(top.state) {
            self.work.require(pos, cell.len() + 1)?;
            match *cell {
                [Action::Shift { extra, .. }] => shifts |= !extra,
                [action] if action == unit => {}
                _ => return Ok(false),
            }
        }
        if !shifts {
            return Ok(false);
        }
        let mut sibling = false;
        for (symbol, state) in table.goto_cells(caller) {
            self.work.require(pos, 1)?;
            if symbol != top.symbol && hidden(symbol) && table.actions(state, held) == [unit] {
                sibling = true;
                break;
            }
        }
        if !sibling {
            return Ok(false);
        }
        for (_, cell) in table.action_cells(caller) {
            self.work.require(pos, cell.len() + 1)?;
            if let &[
                Action::Shift {
                    state,
                    extra: false,
                },
            ] = cell
                && let Some(before) = table.goto(state, top.symbol)
                && table.actions(before, held) == [unit]
                && let Some(after) = table.goto(state, rule.lhs)
                && matches!(
                    table.actions(after, held),
                    [Action::Shift { extra: false, .. }]
                )
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn retains_past(
        &self,
        base: &PotentialPast,
        top: StackValue,
        has_shift: bool,
        reduced: &[PotentialPast],
    ) -> Result<bool, Refusal> {
        if self.cfg.at_end || !self.cfg.prefixes.is_empty() || reduced.is_empty() {
            return Ok(has_shift);
        }
        if !has_shift {
            return retains_hidden_operand(self.machine, base, top);
        }
        let [next] = reduced else {
            return Ok(true);
        };
        Ok(!self.contracts_hidden_unit(base.head, top, next)?)
    }

    fn prefer_first_unit(&self, head: Head, reduced: &[PotentialPast]) -> Result<bool, Refusal> {
        let [first, last] = reduced else {
            return Ok(false);
        };
        let cursor = head.cursor.pos;
        let pos = cursor as usize;
        let state = self.machine.arena.stack(head.stack).value.state;
        let successor = self.machine.arena.stack(last.head.stack).value.state;
        let lang = self.machine.language();
        let unit = |past: &PotentialPast| match *past.chain.last()? {
            a @ Action::Reduce {
                production,
                child_count: 1,
            } => Some((a, &lang.productions[production as usize])),
            _ => None,
        };
        let [Some((first, broad)), Some((last, narrow))] = [first, last].map(unit) else {
            return Ok(false);
        };
        if !lang.is_visible(narrow.lhs)
            || !lang.is_named(narrow.lhs)
            || !narrow.plain_step(0)
            || narrow.dynamic_precedence != broad.dynamic_precedence
            || same_node(lang, first, last)
        {
            return Ok(false);
        }
        let matches_unit = |a, unit| {
            matches!(a, Action::Reduce { child_count: 1, .. }) && same_node(lang, a, unit)
        };
        let participates = |&a| matches_unit(a, first) || matches_unit(a, last);
        let anonymous = |symbol| {
            lang.symbol(symbol)
                .is_some_and(|s| s.role == SymbolRole::Terminal && !s.named)
        };
        let (mut broad_cells, mut singleton) = (0, None);
        for (symbol, cell) in lang.table.action_cells(state) {
            self.work.require(pos, cell.len() + 1)?;
            let &[action] = cell else {
                return Ok(false);
            };
            match action {
                a if matches_unit(a, last) => {
                    if singleton.is_some() || symbol == END || !anonymous(symbol) {
                        return Ok(false);
                    }
                    singleton = Some(symbol);
                }
                a if symbol != END && matches_unit(a, first) => broad_cells += 1,
                Action::Deferred { decision } => {
                    let Some(alts) = deferred_plan_actions(lang, decision, pos, self.work)? else {
                        return Ok(false);
                    };
                    if alts.iter().any(participates) {
                        return Ok(false);
                    }
                }
                _ => {}
            }
        }
        let Some(symbol) = singleton else {
            return Ok(false);
        };
        if broad_cells < 2 {
            return Ok(false);
        }
        if head
            .look
            .is_some_and(|look| self.input.can_replay_word_pattern(look.receiver, state))
            && let [step @ Action::Reduce { child_count: 1, .. }] =
                lang.table.actions(successor, symbol)
            && self.machine.summary_at(successor, cursor)?.single_reduction == Some(*step)
        {
            return Ok(false);
        }
        Ok(true)
    }

    fn expand_round(
        &mut self,
        frontier: &mut PotentialFrontier,
        round: usize,
        completing: &mut bool,
    ) -> Result<(), Refusal> {
        let base = frontier.pasts[frontier.cursor].clone();
        let mut retain_prefix = false;
        if !self.cfg.prefixes.is_empty() {
            self.work.require(
                base.head.cursor.pos as usize,
                self.cfg
                    .prefixes
                    .len()
                    .saturating_mul(base.chain.len().saturating_add(1)),
            )?;
            let mut can_extend = false;
            for prefix in self.cfg.prefixes {
                if let Some(rest) = prefix.strip_prefix(base.chain.as_slice()) {
                    retain_prefix |= rest.is_empty();
                    can_extend |= !rest.is_empty();
                }
            }
            if !can_extend {
                frontier.cursor += 1;
                return Ok(());
            }
        }
        let top_val = self.machine.arena.stack(base.head.stack).value;
        let state = top_val.state;
        let expansion = frontier.revisit(self.machine, &base, self.cfg.fresh_eof, self.work)?;
        if matches!(expansion, Expansion::Stop) {
            frontier.cursor += 1;
            return Ok(());
        }
        let reds = self.machine.reductions_before(base.head)?.to_vec();
        let top_non_extra = top_non_extra(
            self.machine,
            base.head.stack,
            base.head.cursor.pos,
            self.work,
        )?
        .map(|(_, _, v)| v);
        let preserve_raw_leaf = should_preserve_raw_leaf(
            self.machine,
            self.input,
            state,
            &base,
            top_non_extra,
            &reds,
            self.cfg.at_end,
        )?;
        let rejected_projection = !self.cfg.at_end
            && base.chain.is_empty()
            && self.cfg.prefixes.is_empty()
            && self.machine.rejected_projection(self.input, base.head)?;
        let has_shift =
            !rejected_projection && (self.machine.state_has_shift(state)? || preserve_raw_leaf);
        let first_projected = (round == 0 && frontier.cursor == 0)
            .then_some(self.projected_operand)
            .flatten();
        let (chosen, unique_applicable) = select_chosen_reductions(
            self.machine,
            &base,
            reds,
            self.cfg.fresh_eof,
            top_val.contained_err,
            first_projected,
            self.work,
        )?;
        *completing &= unique_applicable
            && (!has_shift || matches!(chosen.as_slice(), [Action::Reduce { child_count: 1, .. }]));
        let observed_closer = is_observed_closer(self.machine, base.head.look);
        let frame_close = is_frame_close(self.machine, base.head, self.cfg.at_end);
        let mut reduced = Vec::new();
        let mut completes_root = false;
        let row_choice = if unique_applicable {
            RowChoice::Unopposed
        } else {
            self.work.require(base.head.cursor.pos as usize, chosen.len())?;
            let mut wrappers = chosen.iter().filter_map(|step| match *step {
                Action::Reduce { production, child_count: 1 } => {
                    Some(self.machine.language().productions[production as usize].lhs)
                }
                _ => None,
            });
            match (wrappers.next(), wrappers.next()) {
                (Some(_), Some(_)) => RowChoice::MultipleWrappers,
                (Some(lhs), None) => RowChoice::Wrapper(lhs),
                _ => RowChoice::Unopposed,
            }
        };
        let flags = PotentialStepFlags {
            completing: *completing,
            has_shift,
            observed_closer,
            row_choice,
        };
        for action in chosen {
            match self.step_reduction(&base, action, flags)? {
                PotentialStepOutcome::Skip => {}
                PotentialStepOutcome::CompleteRootOnly => completes_root = true,
                PotentialStepOutcome::Push {
                    past,
                    completes_root: step_root,
                } => {
                    completes_root |= step_root;
                    reduced.push(*past);
                }
            }
        }
        let replace = !retain_prefix
            && !completes_root
            && (round < MAX_VERSIONS || matches!(expansion, Expansion::Contracted))
            && !self.retains_past(&base, top_val, has_shift, &reduced)?;
        let prefer_first = replace
            && !self.cfg.at_end
            && !frame_close
            && self.prefer_first_unit(base.head, &reduced)?;
        frontier.advance(
            self.machine,
            base.head.stack,
            PotentialAdvanceFlags {
                complete_frame: frame_close && !has_shift && completes_root,
                replace,
                prefer_first,
            },
            reduced,
        );
        Ok(())
    }
}

/// Expand bounded lookahead-free potential-reduction pasts from `seed` (O(1) stack IDs).
/// At EOF (`at_end`), follows `preferred_eof_unit` (first stack-applicable reduction, or a
/// strictly higher dynamic-precedence transparent unit on the same handle) so deep EOF
/// handles such as `fun_expression` are reached without blowing `MAX_PASTS` on dead-end
/// expression wrappers. Replaces a shiftless head (`!state_has_shift`) in-place unless the
/// initial seed is a visible terminal leaf at an `extra_entry` receiver with only unary
/// reductions (keeping the raw lexical leaf intact).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
pub(in crate::parse::recovery) fn expand_potential_pasts(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    work: Work<'_>,
    seed: Head,
    limit: usize,
    at_end: bool,
    stored: usize,
    prefixes: &[Vec<Action>],
    seed_origin: Option<OriginSpan>,
    base_cost: u32,
) -> Result<Vec<(Head, bool, usize, Option<OriginSpan>)>, Refusal> {
    let (
        seed,
        seed_floor,
        top_state,
        fresh_eof,
        seed_missing,
        projected_operand,
        is_projection,
        observed_handle,
    ) =
        match init_potential_pasts(machine, input, work, seed, at_end, seed_origin)? {
            SeedInit::Immediate(res) => return Ok(res),
            SeedInit::Expand {
                seed,
                seed_floor,
                top_state,
                fresh_eof,
                seed_missing,
                projected_operand,
                is_projection,
                observed_handle,
            } => (
                seed,
                seed_floor,
                top_state,
                fresh_eof,
                seed_missing,
                projected_operand,
                is_projection,
                observed_handle,
            ),
        };
    let cap = limit.max(1);
    let mut pasts = Vec::with_capacity(cap);
    pasts.push(PotentialPast {
        head: seed,
        chain: Vec::new(),
        unowned: false,
        floor: seed_floor,
        heads: vec![top_state],
        origin: seed_origin,
    });
    let mut frontier = PotentialFrontier {
        pasts,
        cursor: 0,
        cap,
    };
    let mut completing = fresh_eof && !is_projection;
    let mut ctx = PotentialExpandCtx {
        machine,
        input,
        work,
        cfg: PotentialExpandCfg {
            prefixes,
            at_end,
            fresh_eof,
            seed_missing,
            base_cost,
        },
        projected_operand,
    };
    for round in 0..cap.saturating_mul(4) {
        if frontier.cursor >= frontier.pasts.len() {
            break;
        }
        ctx.expand_round(&mut frontier, round, &mut completing)?;
    }
    let PotentialFrontier { mut pasts, .. } = frontier;
    if !prefixes.is_empty() {
        pasts.retain(|p| prefixes.contains(&p.chain));
        pasts.sort_by_key(|p| prefixes.iter().position(|pref| pref == &p.chain));
    }
    let meta: Vec<(StackId, bool, usize, Option<OriginSpan>)> = pasts
        .iter()
        .map(|p| (p.head.stack, p.unowned, p.floor, p.origin))
        .collect();
    let mut heads: Vec<Head> = pasts.into_iter().map(|p| p.head).collect();
    if is_projection || observed_handle.is_some() {
        filter_eof_potential_pasts(
            machine,
            seed,
            &mut heads,
            is_projection,
            observed_handle,
            work,
        )?;
    }
    if fresh_eof && !is_projection && prefixes.is_empty() && !completing && heads.len() > 1 {
        retain_eof_reachable(machine, seed, &mut heads, stored, work)?;
    }
    Ok(heads
        .into_iter()
        .map(|h| {
            let (u, f, o) = meta
                .iter()
                .find(|&&(s, _, _, _)| s == h.stack)
                .map_or((false, seed_floor, seed_origin), |&(_, u, f, o)| (u, f, o));
            (h, u, f, o)
        })
        .collect())
}
