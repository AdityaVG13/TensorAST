//! Return-to-caller machinery, stack projection, leading-fence stripping, and
//! repair-site predicates on `Machine`. Imports only `arena`, `super::Observation`, and `core`.

use super::Observation;
use super::arena::{JournalId, StackId, StackValue};
use super::core::{Head, HeadPhase, Machine, Step};
use crate::control::{Phase, Refusal, Work};
use crate::language::{ERROR, Language, SymbolId, SymbolRole};
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::parse::recovery::facts::{
    LINE, RECOVERY_COST, State, TREE, count_lines, is_separator_fence,
};
use crate::table::{Action, StateId};
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR};

struct PoppedRegion {
    discarded: Vec<StackValue>,
    popped: usize,
    inner_err: u32,
    start: u32,
    end: u32,
    weight: u32,
}

struct CoalescedError {
    start: u32,
    end: u32,
    err_cost: u32,
    state: StateId,
}

struct IslandSkips {
    all: Vec<StackValue>,
    tail: Vec<StackValue>,
    has_any: bool,
    last_is_extra: bool,
}

impl<'a> Machine<'a> {
    /// Scanner-enabled terminal head exposing an empty heredoc opener after a rejected
    /// repetition (`==`) or named terminal (`data.`) with no immediate caller return
    /// (matching `recover_versions_look::scanner_open_for_rejected_terminal`).
    pub(in crate::parse::recovery) fn scanner_open_for_rejected_terminal(
        &self,
        input: &mut Input<'_, '_, '_>,
        head: Head,
        look: Observation,
    ) -> Result<Observation, Refusal> {
        let language = self.language();
        let from = head.cursor;
        let token = look.token;
        if !language.scanner.has_empty_heredoc()
            || token.start == token.end
            || look.after.snapshot != from.snapshot
            || !language.symbol(token.symbol).is_some_and(|info| {
                matches!(info.role, SymbolRole::Terminal | SymbolRole::External)
            })
            || !language
                .table
                .actions(look.receiver, token.symbol)
                .is_empty()
        {
            return Ok(look);
        }
        let mut cursor = Some(head.stack);
        let mut prior = None;
        let mut caller = None;
        while let Some(id) = cursor {
            self.work().require(from.pos as usize, 1)?;
            let node = self.arena.stack(id);
            if node.parent.is_none() {
                if prior.is_some() {
                    caller = Some(node.value);
                }
                break;
            }
            if node.value.flags & FLAG_EXTRA == 0 {
                if prior.is_none() {
                    prior = Some(node.value);
                } else {
                    caller = Some(node.value);
                    break;
                }
            }
            cursor = node.parent;
        }
        let Some(prior) = prior else {
            return Ok(look);
        };
        if prior.span.0 >= prior.span.1
            || prior.span.1 > token.start
            || prior.state != look.receiver
            || prior.contained_err
        {
            return Ok(look);
        }
        let repeated = prior.symbol == token.symbol;
        let named_terminal = language
            .symbol(prior.symbol)
            .is_some_and(|info| info.role == SymbolRole::Terminal && info.named);
        let no_return =
            caller.is_some_and(|c| language.table.actions(c.state, token.symbol).is_empty());
        if (repeated || (named_terminal && no_return))
            && input.scanner_requested(look.receiver, from.pos) == Some(true)
            && let Some(open) = input.recovery_error(from, true, Some(look.receiver))
            && (open.token.start, open.token.end) == (token.start, token.start)
            && input.opens_heredoc(from, open.after)
        {
            self.work().require_checkpoint(from.pos as usize)?;
            return Ok(Observation {
                token: open.token,
                after: open.after,
                ..look
            });
        }
        self.work().require_checkpoint(from.pos as usize)?;
        Ok(look)
    }

    pub(in crate::parse::recovery) fn accepts_return_look(
        &self,
        state: StateId,
        look: Observation,
    ) -> bool {
        !self
            .language()
            .table
            .actions(state, look.token.symbol)
            .is_empty()
    }

    /// True when, at the original failure byte with `depth == 1`, a word supplied by error
    /// lexing fills the slot of one discarded clean operand because re-lexing at `target_state`
    /// produces a same-span token that `target_state` shifts (`bash:384` `((total += i 2))`).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::parse::recovery) fn accepts_relexed_word_return(
        &self,
        input: &mut Input<'_, '_, '_>,
        base_past: Head,
        caller: StackId,
        target_state: StateId,
        depth: usize,
        island_skips: u32,
        look: Observation,
    ) -> Result<bool, Refusal> {
        if depth != 1 || island_skips != 0 || look.at_end() {
            return Ok(false);
        }
        let cursor = base_past.cursor;
        let held = look.token;
        let empty_answer = held.start == cursor.pos
            && held.end == cursor.pos
            && input.remembers_empty_answer(cursor, look.after);
        if !empty_answer
            && (Some(held.symbol) != self.language().lexer.word
                || held.start >= held.end
                || look.after.snapshot != cursor.snapshot)
        {
            return Ok(false);
        }
        // Verify exactly one clean non-empty non-extra operand is discarded above `caller`.
        let mut cur = base_past.stack;
        let mut syntax_count = 0usize;
        while cur != caller {
            self.work().require(cursor.pos as usize, 1)?;
            let node = self.arena.stack(cur);
            let Some(parent) = node.parent else {
                return Ok(false);
            };
            let v = node.value;
            if v.contained_err {
                return Ok(false);
            }
            if v.flags & FLAG_EXTRA == 0 {
                if v.span.1 <= v.span.0 {
                    return Ok(false);
                }
                syntax_count += 1;
                if syntax_count > 1 {
                    return Ok(false);
                }
            }
            cur = parent;
        }
        if syntax_count != 1 {
            return Ok(false);
        }
        let failed = self.arena.stack(base_past.stack).value.state;
        if input.recovery_token(failed, cursor).is_some() {
            self.work().require_checkpoint(cursor.pos as usize)?;
            return Ok(false);
        }
        self.work().require_checkpoint(cursor.pos as usize)?;
        let (target_tok, target_after) = if empty_answer {
            let word = input.recovery_error(cursor, true, None).filter(|probe| {
                Some(probe.token.symbol) == self.language().lexer.word
                    && probe.token.start < probe.token.end
                    && probe.after.snapshot == cursor.snapshot
            });
            self.work().require_checkpoint(cursor.pos as usize)?;
            let Some(probe) = word else {
                return Ok(false);
            };
            (probe.token, probe.after)
        } else {
            (held, look.after)
        };
        let observed = input.recovery_token(target_state, cursor);
        self.work().require_checkpoint(cursor.pos as usize)?;
        Ok(observed.is_some_and(|probe| {
            probe.after == target_after
                && (probe.token.start, probe.token.end) == (target_tok.start, target_tok.end)
                && matches!(
                    self.language()
                        .table
                        .actions(target_state, probe.token.symbol),
                    [Action::Shift { extra: false, .. }]
                )
        }))
    }

    fn completed_repeat_item(
        &self,
        stack: StackId,
        repaired: StackId,
        pos: u32,
    ) -> Result<bool, Refusal> {
        let top = self.arena.stack(stack);
        let item = top.value;
        if top.parent != Some(repaired)
            || item.flags != 0
            || item.contained_err
            || item.err_cost != 0
            || item.visible_weight == 0
            || item.span.0 >= pos
            || item.span.1 != pos
        {
            return Ok(false);
        }
        let prior = self.arena.stack(repaired).value;
        let language = self.language();
        if prior.span.1 != item.span.0
            || !language
                .symbol(prior.symbol)
                .is_some_and(|s| s.role == SymbolRole::Auxiliary)
            || !matches!(language.table.actions(prior.state, item.symbol),
                [Action::Shift { state, extra: false }] if *state == item.state)
        {
            return Ok(false);
        }
        self.work().require(pos as usize, 1)?;
        let Some(Action::Reduce { production, .. }) = self.hidden_unit_at(item.state, pos)? else {
            return Ok(false);
        };
        let unit = &language.productions[production as usize];
        if unit.lhs != prior.symbol || unit.dynamic_precedence != 0 {
            return Ok(false);
        }
        let Some(pair) = language.table.goto(prior.state, prior.symbol) else {
            return Ok(false);
        };
        let Some(Action::Reduce {
            production,
            child_count: 2,
        }) = self.summary_at(pair, pos)?.single_reduction
        else {
            return Ok(false);
        };
        let fold = &language.productions[production as usize];
        Ok(fold.lhs == prior.symbol
            && fold.dynamic_precedence == 0
            && fold.plain_step(0)
            && fold.plain_step(1))
    }

    /// True when the stack's latest `ERROR`-containing non-extra subtree has not yet been
    /// followed by an independent completed nonterminal sibling (`recover_versions_error::contained_repair`).
    pub(in crate::parse::recovery) fn has_unresumed_contained_repair(
        &self,
        stack: StackId,
        pos: u32,
    ) -> Result<bool, Refusal> {
        let mut latest_extra_err = None;
        let mut resumed = false;
        let mut cursor = Some(stack);
        while let Some(id) = cursor {
            let node = self.arena.stack(id);
            if node.prefix_err_cost == 0 {
                return Ok(false);
            }
            self.work().require(pos as usize, 1)?;
            let v = node.value;
            let extra = v.flags & FLAG_EXTRA != 0;
            if extra && v.err_cost > 0 && v.is_error_node {
                latest_extra_err.get_or_insert(v.span.0);
            }
            if !extra
                && v.err_cost > 0
                && v.is_error_node
                && latest_extra_err.is_none_or(|start| v.span.1 > start)
            {
                return Ok(!resumed && !self.completed_repeat_item(stack, id, pos)?);
            }
            if !extra
                && !v.contained_err
                && v.visible_weight > 0
                && v.span.1 > v.span.0
                && self.is_nonterminal_or_aux(v.symbol)
            {
                resumed = true;
            }
            cursor = node.recovery_parent;
        }
        Ok(false)
    }

    /// Total `err_cost` and bottom caller of the handle that `action` would pop from `stack`.
    pub(in crate::parse::recovery) fn reduce_handle_summary(
        &self,
        head: Head,
        child_count: u16,
    ) -> Result<Option<(u32, StackId, Vec<StackValue>)>, Refusal> {
        let at = head.cursor.pos;
        let floor = self.floor_of(head);
        let Some(next) = self.skip_trailing_extras(head.stack, floor, at, |_| {})? else {
            return Ok(None);
        };
        let mut err_cost = 0u32;
        let mut slice = Vec::new();
        let Some(caller) = self.walk_handle_children(next, floor, child_count, at, |v, _| {
            err_cost = err_cost.saturating_add(v.err_cost);
            slice.push(v);
        })?
        else {
            return Ok(None);
        };
        slice.reverse();
        Ok(Some((err_cost, caller, slice)))
    }

    fn discarded_field_operand(
        &mut self,
        mut head: Head,
        caller: StackId,
        look: Observation,
    ) -> Result<Option<Head>, Refusal> {
        let outer = self.arena.stack(head.stack);
        let pos = outer.value.span.1;
        if outer.parent != Some(caller)
            || outer.value.flags != 0
            || outer.value.span.0 >= pos
            || !self.is_visible_symbol(outer.value.symbol)
            || !matches!(
                self.language()
                    .table
                    .actions(self.arena.stack(caller).value.state, look.token.symbol),
                [Action::Shift { extra: false, .. }]
            )
        {
            return Ok(None);
        }
        let mut rejected = look;
        let mut skipped = None;
        if pos != head.cursor.pos {
            let Some(id) = head.journal else {
                return Ok(None);
            };
            self.work().require(pos as usize, 1)?;
            let last = self.arena.journal(id);
            let Step::Skip {
                look,
                island,
                extra: false,
            } = last.step
            else {
                return Ok(None);
            };
            if head.phase != HeadPhase::ErrorMode(island)
                || look.after != head.cursor
                || look.token.start < pos
                || look.token.start >= look.token.end
            {
                return Ok(None);
            }
            rejected = look;
            skipped = Some(last.step);
            head.journal = last.parent;
        }
        if self.accepts_return_look(outer.value.state, rejected) {
            return Ok(None);
        }
        let mut field = false;
        for index in 0..super::super::facts::TRIAL_STEP_CAP {
            let Some(id) = head.journal else { break };
            self.work().require(pos as usize, 1)?;
            let entry = self.arena.journal(id);
            let Step::Reduce {
                action:
                    Action::Reduce {
                        production,
                        child_count: 1,
                    },
                at,
                before,
                provisional: true,
                ..
            } = entry.step
            else {
                break;
            };
            let rule = &self.language().productions[production as usize];
            let child = &rule.children[0];
            let operand = self.arena.stack(before);
            if at != pos
                || rule.lhs != self.arena.stack(head.stack).value.symbol
                || child.alias.is_some()
                || operand.parent != Some(caller)
                || operand.value.flags != 0
                || operand.value.span != outer.value.span
                || self.accepts_return_look(operand.value.state, rejected)
            {
                break;
            }
            if child.field != 0 {
                if field {
                    break;
                }
                field = true;
            } else if !field
                && (index != 0
                    || rule.dynamic_precedence != 0
                    || !self.is_visible_symbol(operand.value.symbol))
            {
                break;
            }
            if rule.dynamic_precedence != 0 {
                if matches!(head.dynamic, i32::MIN | i32::MAX) {
                    break;
                }
                let Some(previous) = head.dynamic.checked_sub(rule.dynamic_precedence) else {
                    break;
                };
                head.dynamic = previous;
            }
            head.stack = before;
            head.journal = entry.parent;
            if field && self.is_visible_symbol(operand.value.symbol) {
                if !self.is_nonterminal_or_aux(operand.value.symbol) {
                    break;
                }
                if let Some(step) = skipped {
                    head.journal = Some(self.arena.push_journal(head.journal, pos, step)?);
                }
                return Ok(Some(head));
            }
        }
        Ok(None)
    }

    fn raw_discard_head(&mut self, mut head: Head, caller: StackId) -> Result<Head, Refusal> {
        let original = head;
        let Some(look) = head.look else {
            return Ok(original);
        };
        let pos = head.cursor.pos;
        if !matches!(head.phase, HeadPhase::ErrorMode(_))
            || head.in_extra()
            || look.at_end()
            || look.token.start < pos
            || look.token.end <= look.token.start
            || self.is_closer_symbol(look.token.symbol)
        {
            return Ok(original);
        }
        if let Some(operand) = self.discarded_field_operand(head, caller, look)? {
            return Ok(operand);
        }
        if look.token.start != pos {
            return Ok(original);
        }
        let caller_height = self.arena.stack(caller).height;
        let mut combined = false;
        for _ in 0..super::super::facts::TRIAL_STEP_CAP {
            let Some(journal) = head.journal else { break };
            let entry = self.arena.journal(journal);
            let Step::Reduce {
                action:
                    Action::Reduce {
                        production,
                        child_count,
                    },
                at,
                before,
                provisional: true,
                ..
            } = entry.step
            else {
                break;
            };
            self.work().require(pos as usize, 1)?;
            let rule = &self.language().productions[production as usize];
            let top = self.arena.stack(head.stack);
            if at != pos
                || top.height <= caller_height
                || top.value.flags != 0
                || top.value.symbol != rule.lhs
                || top.value.span.0 >= top.value.span.1
            {
                break;
            }
            if self.seals_discarded_operand(rule) {
                if combined {
                    return Ok(head);
                }
                break;
            }
            if child_count > 1
                && self.is_visible_symbol(rule.lhs)
                && top.depth_non_extra > self.arena.stack(caller).depth_non_extra.saturating_add(1)
                && matches!(
                    self.language()
                        .table
                        .actions(self.arena.stack(caller).value.state, look.token.symbol),
                    [Action::Shift { extra: false, .. }]
                )
            {
                break;
            }
            let before_state = self.arena.stack(before).value.state;
            if child_count == 0
                || rule.dynamic_precedence != 0
                || self.accepts_return_look(before_state, look)
            {
                break;
            }
            combined |= child_count > 1;
            head.stack = before;
            head.journal = entry.parent;
        }
        Ok(original)
    }

    fn seals_discarded_operand(&self, rule: &crate::language::ProductionInfo) -> bool {
        let [open, .., close] = *rule.rhs else {
            return false;
        };
        self.language().is_visible(rule.lhs)
            && (self.paired_closer(open) == Some(close)
                || (open == close && self.is_quote_terminal(open)))
    }

    fn pop_discarded_region(
        &self,
        head: Head,
        caller: StackId,
        floor: Option<StackId>,
    ) -> Result<Option<PoppedRegion>, Refusal> {
        let mut next = head.stack;
        let mut start = u32::MAX;
        let mut end = 0u32;
        let mut weight = 0u32;
        let mut inner_err = 0u32;
        let mut discarded: Vec<StackValue> = Vec::new();
        let mut popped = 0usize;
        if next != caller {
            loop {
                self.work().require(head.cursor.pos as usize, 1)?;
                if Some(next) == floor {
                    return Ok(None);
                }
                let node = self.arena.stack(next);
                let Some(parent) = node.parent else {
                    return Ok(None);
                };
                popped += 1;
                discarded.push(node.value);
                inner_err = inner_err.saturating_add(node.value.err_cost);
                let is_ordinary_extra =
                    node.value.flags & FLAG_EXTRA != 0 && node.value.symbol != ERROR;
                if !is_ordinary_extra {
                    start = start.min(node.value.span.0);
                    end = end.max(node.value.span.1);
                    if node.value.flags & FLAG_EXTRA == 0 {
                        weight = weight.saturating_add(node.value.visible_weight);
                    }
                }
                if parent == caller {
                    break;
                }
                next = parent;
            }
            discarded.reverse();
        }
        Ok(Some(PoppedRegion {
            discarded,
            popped,
            inner_err,
            start,
            end,
            weight,
        }))
    }

    fn recursive_siblings(&self, state: StateId, left: StackValue, right: StackValue) -> bool {
        let table = &self.language().table;
        left.state == state
            && table.goto(state, left.symbol) == Some(state)
            && table.goto(state, right.symbol) == Some(right.state)
    }

    pub(in crate::parse::recovery) fn crosses_recursive_error(
        &self,
        caller: StackId,
        handle: &[StackValue],
    ) -> bool {
        let [left, error, right] = handle else {
            return false;
        };
        error.symbol == ERROR
            && error.flags & FLAG_EXTRA != 0
            && self.arena.stack(caller).value.state == error.state
            && self.recursive_siblings(error.state, *left, *right)
    }

    pub(in crate::parse::recovery) fn folds_same_caller_suffix(
        &self,
        primary: Head,
        caller: StackId,
        alternative: Head,
        previous: StackId,
    ) -> bool {
        let prefix = self.arena.stack(caller);
        let folded = self.arena.stack(alternative.stack);
        let state = self.arena.stack(previous).value.state;
        prefix.parent == Some(previous)
            && folded.parent == Some(previous)
            && self.recursive_siblings(state, prefix.value, folded.value)
            && folded.value.span
                == (
                    prefix.value.span.0,
                    self.arena.stack(primary.stack).value.span.1,
                )
    }

    fn coalesce_caller_errors(
        &self,
        caller: StackId,
        floor: Option<StackId>,
        pos: u32,
    ) -> Result<(StackId, Option<CoalescedError>), Refusal> {
        let mut base = caller;
        let mut coalesced: Option<CoalescedError> = None;
        while Some(base) != floor {
            self.work().require(pos as usize, 1)?;
            let node = self.arena.stack(base);
            let Some(parent) = node.parent else {
                break;
            };
            let v = node.value;
            if v.flags & FLAG_EXTRA == 0 || v.symbol != ERROR {
                break;
            }
            coalesced = Some(match coalesced {
                None => CoalescedError {
                    start: v.span.0,
                    end: v.span.1,
                    err_cost: v.err_cost,
                    state: v.state,
                },
                Some(prev) => CoalescedError {
                    start: prev.start.min(v.span.0),
                    end: prev.end.max(v.span.1),
                    err_cost: prev.err_cost.saturating_add(v.err_cost),
                    state: v.state,
                },
            });
            base = parent;
        }
        Ok((base, coalesced))
    }

    fn skip_past_extra_frame(
        &self,
        mut jcur: Option<JournalId>,
        pos: u32,
    ) -> Result<Option<JournalId>, Refusal> {
        let mut depth = 1usize;
        while let Some(eid) = jcur {
            self.work().require(pos as usize, 1)?;
            let en = self.arena.journal(eid);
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
        Ok(jcur)
    }

    fn collect_island_skips(
        &self,
        head: Head,
        caller_val: StackValue,
    ) -> Result<IslandSkips, Refusal> {
        let mut all: Vec<StackValue> = Vec::new();
        let mut tail: Vec<StackValue> = Vec::new();
        let mut has_any = false;
        let mut last_is_extra = false;
        let HeadPhase::ErrorMode(active_island) = head.phase else {
            return Ok(IslandSkips {
                all,
                tail,
                has_any,
                last_is_extra,
            });
        };
        let mut jcur = head.journal;
        let mut seen_ordinary_skip = false;
        for _ in 0..crate::parse::recovery::facts::TRIAL_STEP_CAP {
            let Some(jid) = jcur else { break };
            self.work().require(head.cursor.pos as usize, 1)?;
            let node = self.arena.journal(jid);
            match node.step {
                Step::Skip {
                    look: sk,
                    island,
                    extra,
                } if island == active_island => {
                    let is_ordinary_extra = extra && sk.token.symbol != ERROR;
                    if !has_any {
                        has_any = true;
                        last_is_extra = is_ordinary_extra;
                    }
                    let sv = StackValue {
                        state: caller_val.state,
                        public: caller_val.public,
                        symbol: sk.token.symbol,
                        span: (sk.token.start, sk.token.end),
                        flags: if extra { FLAG_EXTRA } else { 0 },
                        visible_weight: 0,
                        contained_err: false,
                        err_cost: 0,
                        is_error_node: false,
                        empty_end: (sk.token.start == sk.token.end).then_some(sk.token.end),
                    };
                    all.push(sv);
                    if !seen_ordinary_skip && is_ordinary_extra {
                        tail.push(sv);
                    } else {
                        seen_ordinary_skip = true;
                    }
                    jcur = node.parent;
                }
                Step::LeaveExtra => {
                    if !has_any {
                        has_any = true;
                        last_is_extra = true;
                    }
                    jcur = self.skip_past_extra_frame(node.parent, head.cursor.pos)?;
                }
                _ => break,
            }
        }
        all.reverse();
        tail.reverse();
        Ok(IslandSkips {
            all,
            tail,
            has_any,
            last_is_extra,
        })
    }

    fn push_caller_extras(
        &mut self,
        mut stack: StackId,
        caller_val: StackValue,
        extras: &[StackValue],
    ) -> Result<StackId, Refusal> {
        for &ex in extras {
            stack = self.arena.push_stack(
                Some(stack),
                StackValue {
                    state: caller_val.state,
                    public: caller_val.public,
                    flags: ex.flags | FLAG_EXTRA,
                    err_cost: if ex.symbol == ERROR { ex.err_cost } else { 0 },
                    ..ex
                },
            )?;
        }
        Ok(stack)
    }

    /// Pop `head` back to `caller` (or `popped == 0` when `caller == head.stack`), coalesce
    /// any consecutive `ERROR` extra immediately below `caller`, push the unified `ERROR`
    /// extra slot onto `head.stack`, and return `(returned_head, new_frontier_cost, popped_count, err_start)`.
    /// Computes exact total cost from retained stack `err_cost` + new coalesced region cost
    /// (matching `recover_versions_error::build_return`) so multi-error stacks never drift or double-charge.
    pub(in crate::parse::recovery) fn return_with_island_unchecked(
        &mut self,
        source: &[u8],
        mut head: Head,
        caller: StackId,
        current_cost: u32,
        island_span: Option<(u32, u32)>,
        island_trees: u32,
    ) -> Result<Option<(Head, u32, u32, u32)>, Refusal> {
        let Some(look) = head.look else {
            return Ok(None);
        };
        head = self.raw_discard_head(head, caller)?;
        let floor = self.floor_of(head);
        let Some(mut region) = self.pop_discarded_region(head, caller, floor)? else {
            return Ok(None);
        };
        let caller_val = self.arena.stack(caller).value;
        // Coalesce consecutive ERROR extras immediately below `caller` (1-to-1 with `attach`).
        let (base_after_coalesce, coalesced) =
            self.coalesce_caller_errors(caller, floor, head.cursor.pos)?;
        let skips = self.collect_island_skips(head, caller_val)?;
        let mut merged_lo = island_span.map_or(u32::MAX, |(lo, _)| lo).min(region.start);
        let leading_extras: Vec<StackValue> = if coalesced.is_none() {
            let (leading, next_lo) = strip_leading_extras_and_fences(
                self.language(),
                source,
                self.work(),
                &region.discarded,
                &skips.all,
                merged_lo,
            )?;
            merged_lo = next_lo;
            leading
        } else {
            Vec::new()
        };
        let trailing_extras = if skips.has_any {
            skips.tail.as_slice()
        } else {
            let clean_pop = !head.in_extra()
                && coalesced.is_none()
                && !caller_val.contained_err
                && island_span.is_none()
                && island_trees == 0;
            let first = trailing_extra_start(&mut region, clean_pop, head.cursor.pos, self.work())?;
            &region.discarded[first..]
        };
        let has_trailing_extra = skips.last_is_extra || !trailing_extras.is_empty();
        let mut merged_hi = island_span.map_or(0, |(_, hi)| hi).max(region.end);
        let has_region = merged_lo != u32::MAX && merged_hi >= merged_lo;
        let region_err_cost = if has_region {
            // Boundary extras stay outside the ERROR at replay; they cannot inflate its span.
            let reach = if has_trailing_extra {
                merged_hi
            } else {
                merged_hi.max(head.cursor.pos)
            };
            let total_trees = island_trees.saturating_add(region.weight);
            let (entry_charge, charged_from) = if let Some(prev) = coalesced {
                let charge = if self.rewinds_committed_syntax(
                    prev.err_cost,
                    prev.state,
                    &region.discarded,
                    look,
                )? {
                    (RECOVERY_COST, prev.start.min(merged_lo))
                } else {
                    (prev.err_cost, prev.end.min(merged_lo))
                };
                merged_lo = merged_lo.min(prev.start);
                merged_hi = merged_hi.max(prev.end);
                charge
            } else {
                (RECOVERY_COST, merged_lo)
            };
            let span_cost = span_price_local(source, charged_from, reach, self.work())?;
            entry_charge
                .saturating_add(TREE.saturating_mul(total_trees))
                .saturating_add(span_cost)
                .saturating_add(region.inner_err)
        } else {
            0
        };
        let err_start = if has_region {
            merged_lo
        } else {
            head.cursor.pos
        };
        head.stack = if has_region {
            let mut st =
                self.push_caller_extras(base_after_coalesce, caller_val, &leading_extras)?;
            st = self.arena.push_stack(
                Some(st),
                StackValue {
                    state: caller_val.state,
                    public: caller_val.public,
                    symbol: ERROR,
                    span: (merged_lo, merged_hi),
                    flags: FLAG_EXTRA | FLAG_HAS_ERROR,
                    visible_weight: 1,
                    contained_err: true,
                    err_cost: region_err_cost,
                    is_error_node: true,
                    empty_end: None,
                },
            )?;
            self.push_caller_extras(st, caller_val, trailing_extras)?
        } else {
            base_after_coalesce
        };
        let new_frontier_cost = if has_region {
            self.arena.stack(head.stack).prefix_err_cost
        } else {
            current_cost
        };
        head.phase = self.frame_phase_of(head);
        // A pop changes lexical context (`recover_versions_error::build_return`): always clear
        // the cached lookahead so the resumed caller reacquires its observation in its own mode
        // (or retains verified physical EOF via `retain_physical_end`).
        head.look = None;
        let cursor_pos = head.cursor.pos;
        let span = if has_region {
            (merged_lo, merged_hi)
        } else {
            (cursor_pos, cursor_pos)
        };
        let keep = self.arena.stack(caller).height;
        self.record_step(
            &mut head,
            Step::Return {
                popped: region.popped,
                span,
                weight: region.weight,
                keep,
                caller_state: caller_val.state,
            },
        )?;
        Ok(Some((
            head,
            new_frontier_cost,
            region.popped as u32,
            err_start,
        )))
    }

    /// A published ERROR carries no charge into a new session. Undoing the caller's closer or a
    /// clean operand's shifted continuation reopens that region, even when replay coalesces the
    /// two ERROR nodes (`recover_versions_cohort::rewinds_committed_syntax`).
    fn rewinds_committed_syntax(
        &self,
        old_err: u32,
        old_state: StateId,
        suffix: &[StackValue],
        look: Observation,
    ) -> Result<bool, Refusal> {
        if old_err != 0 {
            return Ok(false);
        }
        let language = self.language();
        let shifted_from = |from: StateId, slot: &StackValue| {
            slot.flags & FLAG_EXTRA == 0
                && slot.span.0 < slot.span.1
                && matches!(
                    crate::parse::actions::action(language, from, slot.symbol),
                    Some(Action::Shift { state, extra: false }) if state == slot.state
                )
        };
        for slot in suffix {
            self.work().require(look.token.start as usize, 1)?;
            if slot.flags & FLAG_EXTRA == 0 {
                if self.is_closer_symbol(slot.symbol) && shifted_from(old_state, slot) {
                    return Ok(true);
                }
                break;
            }
        }
        let [operand, continuation] = suffix else {
            return Ok(false);
        };
        let sym = continuation.symbol;
        let rewinds = operand.flags & FLAG_EXTRA == 0
            && !operand.contained_err
            && !continuation.contained_err
            && operand.span.0 < operand.span.1
            && operand.span.1 <= continuation.span.0
            && self.is_nonterminal_or_aux(operand.symbol)
            && !self.is_nonterminal_or_aux(sym)
            && !self.is_paired_opener(sym)
            && !self.is_closer_symbol(sym)
            && !self.is_quote_terminal(sym)
            && shifted_from(operand.state, continuation);
        if rewinds
            && look.token.start < look.token.end
            && !self.is_closer_symbol(look.token.symbol)
            && language.table.goto(old_state, operand.symbol) == Some(operand.state)
            && let [
                Action::Shift {
                    state,
                    extra: false,
                },
            ] = language.table.actions(old_state, look.token.symbol)
            && let [
                step @ Action::Reduce {
                    production,
                    child_count: 1,
                },
            ] = language.table.actions(*state, sym)
            && language.productions[*production as usize].lhs == operand.symbol
            && self.hidden_unit_at(*state, look.token.start)? == Some(*step)
        {
            return Ok(false);
        }
        Ok(rewinds)
    }

    /// Materialize the non-frame stack prefix of `head` as tree-free `State` summaries.
    pub(in crate::parse::recovery) fn stack_to_states(
        &self,
        head: Head,
    ) -> Result<Vec<State>, Refusal> {
        self.stack_to_states_core(head)
    }

    /// Top non-extra retained node end position on `caller`, used to update `OriginSpan::live`
    /// after `ReturnToCaller`.
    pub(in crate::parse::recovery) fn top_non_extra_end(
        &self,
        caller: StackId,
        pos: u32,
    ) -> Result<Option<u32>, Refusal> {
        Ok(self
            .next_non_extra(Some(caller), None, pos)?
            .filter(|&(id, _)| self.arena.stack(id).parent.is_some())
            .map(|(_, v)| v.span.1))
    }

    /// Count consecutive `Step::Missing` insertions at `head.cursor.pos` (ignoring intervening
    /// `Step::Reduce` steps) to prevent unbounded EOF missing cascades.
    pub(in crate::parse::recovery) fn consecutive_missing_at(
        &self,
        head: Head,
        work: Work<'_>,
    ) -> Result<(usize, Option<SymbolId>), Refusal> {
        let target_pos = head.cursor.pos;
        let mut count = 0usize;
        let mut last_sym = None;
        let mut next = head.journal;
        while let Some(id) = next {
            work.require(target_pos as usize, 1)?;
            let node = self.arena.journal(id);
            match node.step {
                Step::Reduce { .. } => next = node.parent,
                Step::Missing {
                    symbol, at, after, ..
                } if at == target_pos => {
                    if last_sym.is_none() && after == head.cursor {
                        last_sym = Some(symbol);
                    }
                    count += 1;
                    if count >= 8 {
                        return Ok((count, last_sym));
                    }
                    next = node.parent;
                }
                _ => break,
            }
        }
        Ok((count, last_sym))
    }

    pub(in crate::parse::recovery) fn mark_leaf_body_closer(
        &mut self,
        head: &mut Head,
    ) -> Result<(), Refusal> {
        let Some(jid) = head.journal else {
            return Ok(());
        };
        let (parent, step) = {
            let node = self.arena.journal(jid);
            (node.parent, node.step)
        };
        if let Step::Missing {
            symbol,
            at,
            source,
            target,
            from,
            after,
            ..
        } = step
        {
            head.journal = Some(self.arena.push_journal(
                parent,
                at,
                Step::Missing {
                    symbol,
                    at,
                    source,
                    target,
                    from,
                    after,
                    leaf_body: true,
                },
            )?);
        }
        Ok(())
    }

    pub(in crate::parse::recovery) fn keep_discarded_prefix(
        &mut self,
        base_past: Head,
        returned: &mut Head,
        look: Observation,
    ) -> Result<(), Refusal> {
        let pos = returned.cursor.pos;
        if look.at_end()
            || look.token.start >= look.token.end
            || !self.is_closer_symbol(look.token.symbol)
        {
            return Ok(());
        }
        let Some(ret_jid) = returned.journal else {
            return Ok(());
        };
        let ret_node = self.arena.journal(ret_jid);
        let Step::Return { popped, .. } = ret_node.step else {
            return Ok(());
        };
        if popped == 0 {
            return Ok(());
        }
        let Some(alias_jid) = ret_node.parent else {
            return Ok(());
        };
        let alias_node = self.arena.journal(alias_jid);
        let Step::Reduce {
            action: alias_action,
            provisional: true,
            ..
        } = alias_node.step
        else {
            return Ok(());
        };
        let Some(comp_jid) = alias_node.parent else {
            return Ok(());
        };
        let comp_node = self.arena.journal(comp_jid);
        let Step::Reduce {
            action:
                Action::Reduce {
                    production,
                    child_count: 2..,
                },
            provisional: true,
            ..
        } = comp_node.step
        else {
            return Ok(());
        };
        let top_node = self.arena.stack(base_past.stack);
        let Some(below_id) = top_node.parent else {
            return Ok(());
        };
        let (top, below) = (top_node.value, self.arena.stack(below_id).value);
        let language = self.language();
        let rule = &language.productions[production as usize];
        let closer = look.token.symbol;
        if below.flags & FLAG_EXTRA == 0
            && top.flags & FLAG_EXTRA == 0
            && below.span.1 == top.span.0
            && rule.rhs.first() == Some(&below.symbol)
            && crate::parse::actions::action(language, below.state, below.symbol)
                == Some(Action::Shift {
                    state: below.state,
                    extra: false,
                })
            && crate::parse::actions::aliases_visible_leaf(language, alias_action, rule.lhs)
            && crate::parse::actions::node(language, alias_action)
                .is_some_and(|(lhs, _)| lhs == top.symbol)
            && language.table.actions(top.state, closer).is_empty()
            && language
                .table
                .goto(below.state, rule.lhs)
                .is_some_and(|st| language.table.actions(st, closer).is_empty())
        {
            let ret_step = ret_node.step;
            returned.journal = Some(self.arena.push_journal(Some(comp_jid), pos, ret_step)?);
        }
        Ok(())
    }
}

fn trailing_extra_start(
    region: &mut PoppedRegion,
    mut clean_pop: bool,
    mut right: u32,
    work: Work<'_>,
) -> Result<usize, Refusal> {
    let clean = |slot: &StackValue, end: u32| {
        !slot.contained_err
            && !slot.is_error_node
            && slot.err_cost == 0
            && slot.span.0 < slot.span.1
            && slot.span.1 <= end
    };
    let mut rest = region.discarded.as_slice();
    while let [prefix @ .., extra] = rest
        && extra.flags & FLAG_EXTRA != 0
        && extra.symbol != ERROR
    {
        work.require(extra.span.0 as usize, 1)?;
        clean_pop &= extra.flags == FLAG_EXTRA && clean(extra, right);
        right = extra.span.0;
        rest = prefix;
    }
    if clean_pop
        && let [body @ .., error] = rest
        && let Some(owner) = body.last()
        && error.symbol == ERROR
        && error.flags == (FLAG_EXTRA | FLAG_HAS_ERROR)
        && error.is_error_node
        && error.contained_err
        && error.err_cost != 0
        && error.span.0 < error.span.1
        && error.span.1 <= right
        && owner.span.1 == error.span.0
        && error.state == owner.state
        && error.public == owner.public
    {
        right = error.span.0;
        for slot in body.iter().rev() {
            work.require(slot.span.0 as usize, 1)?;
            if slot.flags != 0 || slot.visible_weight == 0 || !clean(slot, right) {
                return Ok(rest.len());
            }
            right = slot.span.0;
        }
        region.end = owner.span.1;
        region.inner_err = 0;
        return Ok(body.len());
    }
    Ok(rest.len())
}

pub(in crate::parse::recovery) fn extend_span(
    source: &[u8],
    existing: Option<(u32, u32)>,
    start: u32,
    end: u32,
    work: Work<'_>,
) -> Result<((u32, u32), u32), Refusal> {
    let (new_span, charge_lo, charge_hi) = match existing {
        None => ((start, end), start, end),
        Some((lo, hi)) => ((lo.min(start), hi.max(end)), hi, end),
    };
    let delta = span_price_local(source, charge_lo, charge_hi, work)?;
    Ok((new_span, delta))
}

fn span_price_local(source: &[u8], lo: u32, hi: u32, work: Work<'_>) -> Result<u32, Refusal> {
    if hi <= lo {
        return Ok(0);
    }
    let lines = match count_lines(source, lo, hi, lo, work) {
        Some(lines) => lines,
        None => {
            work.require_checkpoint(lo as usize)?;
            0
        }
    };
    Ok((hi - lo).saturating_add(LINE.saturating_mul(lines)))
}

/// True when `caller` names one shifted visible terminal (keyword, operator, or word token),
/// matching `recover_versions_owner::kept_bare_terminal`.
pub(in crate::parse::recovery) fn kept_bare_terminal(
    machine: &Machine<'_>,
    caller: StackId,
) -> bool {
    let v = machine.arena.stack(caller).value;
    let language = machine.language();
    v.flags & FLAG_EXTRA == 0
        && v.span.1 > v.span.0
        && language.is_visible(v.symbol)
        && language
            .symbol(v.symbol)
            .is_some_and(|info| info.role == SymbolRole::Terminal)
}

/// Reject returning at a layout/EOF boundary to a caller on the same source line as the
/// discarded syntax (`recover_versions_owner::same_line_pop`).
pub(in crate::parse::recovery) fn same_line_pop(
    machine: &Machine<'_>,
    source: &[u8],
    top: StackId,
    caller: StackId,
    island_span: Option<(u32, u32)>,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let language = machine.language();
    if !language.scanner.has_layout() {
        return Ok(false);
    }
    let caller_node = machine.arena.stack(caller);
    if caller_node.parent.is_none() || caller_node.depth_non_extra <= 1 {
        return Ok(false);
    }
    if usize::try_from(pos).is_ok_and(|p| p == source.len()) && kept_bare_terminal(machine, caller)
    {
        return Ok(false);
    }
    let mut earliest: Option<u32> = None;
    let mut cur = top;
    while cur != caller {
        work.require(pos as usize, 1)?;
        let node = machine.arena.stack(cur);
        let v = node.value;
        if v.span.1 > v.span.0 && !language.scanner.is_layout(v.symbol) {
            earliest = Some(earliest.map_or(v.span.0, |p| p.min(v.span.0)));
        }
        let Some(parent) = node.parent else {
            break;
        };
        cur = parent;
    }
    if let Some((lo, hi)) = island_span
        && hi > lo
    {
        earliest = Some(earliest.map_or(lo, |p| p.min(lo)));
    }
    let Some(discarded_at) = earliest else {
        return Ok(false);
    };
    let kept = caller_node.value;
    let valid = |at: u32| {
        if usize::try_from(at).is_ok_and(|p| p <= source.len()) {
            at
        } else {
            0
        }
    };
    let a = valid(kept.span.1.saturating_sub(1).max(kept.span.0));
    let b = valid(discarded_at);
    let lines = match count_lines(source, a.min(b), a.max(b), pos, work) {
        Some(lines) => lines,
        None => {
            work.require_checkpoint(pos as usize)?;
            return Ok(false);
        }
    };
    Ok(lines == 0)
}

fn find_fence_terminator(
    machine: &Machine<'_>,
    fence_symbol: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<Option<SymbolId>, Refusal> {
    let language = machine.language();
    for rule in machine.productions_of(fence_symbol, pos)? {
        work.require(pos as usize, 1)?;
        if let &[sym] = rule.rhs.as_ref()
            && language.scanner.is_terminator(sym)
        {
            return Ok(Some(sym));
        }
    }
    Ok(None)
}

fn top_non_extra_symbol(machine: &Machine<'_>, stack: StackId) -> Option<SymbolId> {
    let mut cur = Some(stack);
    while let Some(id) = cur {
        let n = machine.arena.stack(id);
        if n.value.flags & FLAG_EXTRA == 0 {
            return Some(n.value.symbol);
        }
        cur = n.parent;
    }
    None
}

/// A rejected list separator leaves a pending item after an established line boundary.
/// Complete its unary reductions if the same line terminator would fold it into the same
/// caller as the previous item (`recover_versions_nomination::complete_before_list_separator`).
pub(in crate::parse::recovery) fn complete_before_list_separator(
    machine: &mut Machine<'_>,
    input: &Input<'_, '_, '_>,
    head: &mut Head,
    work: Work<'_>,
) -> Result<(), Refusal> {
    let Some(look) = head.look else {
        return Ok(());
    };
    let language = machine.language();
    let pos = head.cursor.pos;
    if look.at_end()
        || look.token.start >= look.token.end
        || machine.is_closer_symbol(look.token.symbol)
        || !is_list_separator(language, look.token.symbol, pos, work)?
    {
        return Ok(());
    }
    let leaf_node = machine.arena.stack(head.stack);
    let Some(fence_id) = leaf_node.parent else {
        return Ok(());
    };
    let fence_node = machine.arena.stack(fence_id);
    let Some(prev_id) = fence_node.parent else {
        return Ok(());
    };
    let prev_node = machine.arena.stack(prev_id);
    if prev_node.parent.is_none() {
        return Ok(());
    }
    let (leaf, fence, previous) = (leaf_node.value, fence_node.value, prev_node.value);
    if leaf.span.0 >= leaf.span.1
        || leaf.flags & FLAG_EXTRA != 0
        || fence.flags & FLAG_EXTRA != 0
        || previous.flags & FLAG_EXTRA != 0
        || fence.span.0 != fence.span.1
        || !input.shifted_line_break(previous.span.1, fence.span.0)
    {
        work.require_checkpoint(pos as usize)?;
        return Ok(());
    }
    work.require_checkpoint(pos as usize)?;
    let Some(term) = find_fence_terminator(machine, fence.symbol, pos, work)? else {
        return Ok(());
    };
    let mut trial = *head;
    let mut steps = 0usize;
    for _ in 0..64 {
        work.require(pos as usize, 1)?;
        let st = machine.arena.stack(trial.stack).value.state;
        let Some(action) = crate::parse::actions::action(language, st, term) else {
            break;
        };
        match action {
            Action::Reduce { child_count: 1, .. } => {
                let Some(next) = machine.apply_potential_reduce(trial, action)? else {
                    break;
                };
                trial = next;
                steps += 1;
            }
            Action::Reduce {
                production,
                child_count: 2,
            } if steps > 0 => {
                let item_sym = top_non_extra_symbol(machine, trial.stack);
                if let (Some(rule), Some(item_sym)) =
                    (language.productions.get(production as usize), item_sym)
                    && rule.rhs.as_ref() == [fence.symbol, item_sym]
                    && (item_sym == previous.symbol || rule.lhs == previous.symbol)
                {
                    *head = trial;
                }
                break;
            }
            _ => break,
        }
    }
    Ok(())
}

/// True when `symbol` is a literal list separator in a left-recursive or binary-repeat
/// production (`recover_shape.rs:532-546`).
fn is_list_separator(
    language: &Language,
    symbol: SymbolId,
    pos: u32,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    if !language.lexer.string_token_at(symbol, pos as usize, work) {
        work.require_checkpoint(pos as usize)?;
        return Ok(false);
    }
    work.require_checkpoint(pos as usize)?;
    for rule in &language.productions {
        work.require(pos as usize, 1)?;
        let item = match *rule.rhs {
            [left, sep, item] if left == rule.lhs && sep == symbol => Some(item),
            [sep, item] if sep == symbol => {
                let binary_repeat = language
                    .productions
                    .iter()
                    .any(|p| p.lhs == rule.lhs && p.rhs.as_ref() == [rule.lhs, rule.lhs]);
                binary_repeat.then_some(item)
            }
            _ => None,
        };
        if let Some(item) = item
            && language
                .symbol(item)
                .is_some_and(|info| info.role != SymbolRole::Terminal)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reject a `depth == 0` return after a skip when a unary reduction at `target_state`
/// leaves a grouping opener rejected, letting the next caller compete (`recover_versions_error.rs:787-816`).
pub(in crate::parse::recovery) fn shallow_skip_rejects_opener(
    machine: &mut Machine<'_>,
    input: &mut Input<'_, '_, '_>,
    returned: Head,
    target_state: StateId,
    cursor: ProbeCursor,
    look: Observation,
    work: Work<'_>,
) -> Result<bool, Refusal> {
    let symbol = look.token.symbol;
    if look.token.start >= look.token.end
        || !machine.is_paired_opener(symbol)
        || machine.arena.stack(returned.stack).value.state != target_state
        || !matches!(
            machine.language().table.actions(target_state, symbol),
            [Action::Reduce { child_count: 1, .. }]
        )
    {
        return Ok(false);
    }
    let obs = input.observe_at(target_state, cursor, Phase::Recover);
    work.require_checkpoint(cursor.pos as usize)?;
    if obs != Some((look.token, look.after)) {
        return Ok(false);
    }
    let top_pub = machine.arena.stack(returned.stack).value.public;
    let probe = Head {
        look: Some(Observation {
            receiver: target_state,
            origin: top_pub,
            ..look
        }),
        ..returned
    };
    Ok(machine.resolved_action(input, probe)?.is_none())
}

/// Separate leading extras and hidden separator fences from the ERROR payload
/// (`recover_versions_error.rs:1259-1286` + `recover_attach::separator_fence`), returning
/// `(leading_outside, advanced_lo)`.
fn strip_leading_extras_and_fences(
    language: &Language,
    source: &[u8],
    work: Work<'_>,
    discarded: &[StackValue],
    island_skips: &[StackValue],
    merged_lo: u32,
) -> Result<(Vec<StackValue>, u32), Refusal> {
    let control = work.control();
    let is_fence = |slot: &StackValue| {
        is_separator_fence(
            language,
            slot.symbol,
            slot.span.0,
            slot.span.1,
            slot.visible_weight,
            |start, end| {
                source.get(..end as usize).is_some_and(|prefix| {
                    crate::lexer::separator_end_with_control(
                        &language.lexer,
                        prefix,
                        start,
                        control,
                    ) == end
                })
            },
        )
    };
    let mut leading = Vec::new();
    let mut had_fence = false;
    let mut body_start = None;
    for slot in discarded.iter().chain(island_skips.iter()) {
        work.require(slot.span.0 as usize, 1)?;
        let ordinary = slot.flags & FLAG_EXTRA == 0 || slot.symbol == ERROR;
        let fence = is_fence(slot);
        if ordinary && !fence {
            body_start = Some(slot.span.0);
            break;
        }
        had_fence |= fence;
        leading.push(*slot);
    }
    let next_lo = match (had_fence, body_start) {
        (true, Some(start)) => merged_lo.max(start),
        _ => merged_lo,
    };
    Ok((leading, next_lo))
}

#[cfg(all(test, feature = "compiler"))]
mod raw_discard_tests {
    use super::*;
    use crate::control::{Invocation, RefusalKind};
    use crate::parse::recovery::machine::{Operator, RecoveryOutcome};

    const GRAMMAR: &str = r#"{
        "name":"discard_fixture",
        "rules":{
            "root":{"type":"SEQ","members":[{"type":"STRING","value":"p"},
                {"type":"CHOICE","members":[{"type":"STRING","value":";"},
                    {"type":"SEQ","members":[{"type":"SYMBOL","name":"compound"},
                        {"type":"STRING","value":"!"}]}]}]},
            "compound":{"type":"SEQ","members":[{"type":"STRING","value":"a"},
                {"type":"SYMBOL","name":"argument"}]},
            "argument":{"type":"SYMBOL","name":"operand"},
            "operand":{"type":"SEQ","members":[{"type":"STRING","value":"("},
                {"type":"SYMBOL","name":"body"},{"type":"STRING","value":")"}]},
            "body":{"type":"SEQ","members":[{"type":"STRING","value":"x"},
                {"type":"STRING","value":"y"}]}
        }
    }"#;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn advance(
        machine: &mut Machine<'_>,
        input: &mut Input<'_, '_, '_>,
        head: Head,
        operation: Operator,
    ) -> TestResult<Head> {
        match machine.apply(input, head, operation)? {
            RecoveryOutcome::Continue(next) => Ok(next),
            _ => Err("fixture transition rejected".into()),
        }
    }

    fn folded_fixture<'a>(
        language: &'a Language,
        source: &[u8],
        invocation: &'a Invocation<'_>,
        provisional: bool,
    ) -> TestResult<(Machine<'a>, Head, StackId)> {
        let control = Some(invocation as &dyn crate::control::Control);
        let mut input = Input::with_ranges_and_control(language, source, &[], control)
            .ok_or("input init failed")?;
        let (mut machine, mut head) = Machine::start(
            language,
            control,
            ProbeCursor {
                pos: 0,
                snapshot: 0,
            },
        )?;
        let mut caller = None;
        for _ in 0..8 {
            if head.cursor.pos == 6 {
                break;
            }
            if head.look.is_none() {
                head = advance(&mut machine, &mut input, head, Operator::Observe)?;
            }
            let operation = match machine.resolved_action(&mut input, head)? {
                Some(Action::Shift { .. }) => Operator::Shift,
                Some(action @ Action::Reduce { .. }) => Operator::Reduce(action),
                _ => return Err("fixture prefix has no action".into()),
            };
            head = advance(&mut machine, &mut input, head, operation)?;
            if head.cursor.pos == 1 {
                caller = Some(head.stack);
            }
        }
        assert_eq!(head.cursor.pos, 6);
        let caller = caller.ok_or("fixture caller missing")?;
        let caller_value = machine.arena.stack(caller).value;
        if provisional {
            let (token, after) = input
                .observe_at(caller_value.state, head.cursor, Phase::Recover)
                .ok_or("fixture separator missing")?;
            head.look = Some(input.build_observation(
                caller_value.state,
                head.cursor,
                token,
                after,
                super::super::ObsOrigin::ErrorLexer,
                caller_value.public,
            ));
        } else {
            head = advance(&mut machine, &mut input, head, Operator::Observe)?;
        }
        for _ in 0..3 {
            let state = machine.arena.stack(head.stack).value.state;
            if provisional {
                let [action] = machine.potential_reductions(state)? else {
                    return Err("fixture needs one potential reduction".into());
                };
                head = machine
                    .apply_potential_reduce(head, *action)?
                    .ok_or("fixture potential reduction rejected")?;
            } else {
                let action = machine
                    .resolved_action(&mut input, head)?
                    .ok_or("fixture completion missing")?;
                head = advance(&mut machine, &mut input, head, Operator::Reduce(action))?;
            }
        }
        head.phase = HeadPhase::ErrorMode(machine.arena.push_island(None, head.cursor.pos)?);
        Ok((machine, head, caller))
    }

    fn assert_return_shape(
        language: &Language,
        source: &[u8],
        provisional: bool,
        expected: (usize, u32, &str),
    ) -> TestResult {
        let invocation = Invocation::unlimited();
        let (mut machine, head, caller) =
            folded_fixture(language, source, &invocation, provisional)?;
        let (returned, _, _, _) = machine
            .return_with_island_unchecked(source, head, caller, RECOVERY_COST, None, 0)?
            .ok_or("fixture return rejected")?;
        let ret = machine
            .arena
            .journal(returned.journal.ok_or("return not recorded")?);
        let Step::Return {
            popped,
            weight,
            span,
            ..
        } = ret.step
        else {
            return Err("expected return step".into());
        };
        let Step::Reduce {
            action: Action::Reduce { production, .. },
            ..
        } = machine
            .arena
            .journal(ret.parent.ok_or("operand reduction missing")?)
            .step
        else {
            return Err("expected surviving reduction".into());
        };
        let name = language.productions[production as usize].lhs;
        assert_eq!((popped, weight, language.symbol_name(name)), expected);
        assert_eq!(span, (1, 6));
        Ok(())
    }

    fn assert_raw_discard_refuses_without_return(language: &Language) -> TestResult {
        let source = b"pa(xy);";
        let fuel = 100_000;
        let invocation = Invocation::new(fuel);
        let (mut machine, head, caller) = folded_fixture(language, source, &invocation, true)?;
        machine
            .work()
            .require(6, usize::try_from(fuel - invocation.work() - 1)?)?;
        let journal = head.journal.ok_or("fold not recorded")?;
        assert!(matches!(
            machine.return_with_island_unchecked(source, head, caller, RECOVERY_COST, None, 0),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        assert!(matches!(
            machine.arena.journal(journal).step,
            Step::Reduce { .. }
        ));
        Ok(())
    }

    #[test]
    fn discards_speculative_wrappers_but_keeps_completed_operands() -> TestResult {
        let compiled = crate::compile_grammar_json(GRAMMAR, None)?;
        let loaded = Language::from_bytes(&compiled.to_bytes())?;
        for language in [&compiled, &loaded] {
            assert_return_shape(language, b"pa(xy);", true, (2, 2, "operand"))?;
            assert_return_shape(language, b"pa(xy)!", false, (1, 1, "compound"))?;
            assert_raw_discard_refuses_without_return(language)?;
        }
        Ok(())
    }
}
