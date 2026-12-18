//! Table action lookup shared by the driver, reuse proofs and recovery.

use super::input::{Input, permit};
use super::provenance::ObservedToken;
use crate::control::{Control, Phase};
use crate::fasthash::{FastMap, FastSet};
use crate::language::{ChildInfo, END, Language, SymbolId, SymbolRole};
use crate::lexer::Token;
use crate::states::PublicState;
use crate::table::{Action, StateId};
use std::collections::hash_map::Entry;

/// A compiled deferred marker is the only lawful multi-action resolution.
pub(in crate::parse) fn action(language: &Language, state: StateId, symbol: SymbolId) -> Option<Action> {
    match language.table.actions(state, symbol) {
        [action] => Some(*action),
        actions => actions
            .iter()
            .copied()
            .find(|a| matches!(a, Action::Deferred { .. })),
    }
}

/// Finish a handle whose public row reduces on a rejected observation.
/// A surplus closer may finish transparent units and repetitions. Other tokens
/// may finish a matched group or its transparent projections in their own row.
pub(super) fn observed_boundary_reduction(
    language: &Language,
    input: &Input<'_, '_, '_>,
    (state, public): (StateId, PublicState),
    (lexed_in, observed): (StateId, ObservedToken),
    pos: u32,
    prefix: impl Iterator<Item = Option<SymbolId>>,
) -> Option<Action> {
    let token = observed.token;
    if token.start == token.end {
        return None;
    }
    let reduces = |row| language.public_states.transition(row, token.symbol) == PublicState::ERROR;
    let direct = reduces(public);
    let continues = state != lexed_in && reduces(observed.origin);
    if !(direct || continues)
        || language.scanner.has_layout() && input.shifted_line_break(pos, token.start)
    {
        return None;
    }
    let control = input.control();
    if !super::facts::grouping_closer(language, token.symbol) {
        return direct
            .then_some(())
            .and_then(|()| completed_group_reduction(language, state, pos, control, prefix));
    }
    let (reduction, repeat) = if direct {
        (
            only_reduction(language, state, pos, control, Phase::Recognize, |a, b| {
                a == b
            })?,
            None,
        )
    } else {
        let action = action(language, state, END)?;
        let Action::Reduce {
            production,
            child_count,
        } = action
        else {
            return None;
        };
        let rule = language.productions.get(production as usize)?;
        if language.grammar_is_visible(rule.lhs) {
            return None;
        }
        let repeat = match child_count {
            1 if rule.plain_step(0) => None,
            2 if language
                .symbol(rule.lhs)
                .is_some_and(|symbol| symbol.role == SymbolRole::Auxiliary)
                && rule.children.iter().all(|child| {
                    child.field == 0 && child.alias.is_none_or(|alias| alias == rule.lhs)
                }) =>
            {
                Some(rule.lhs)
            }
            _ => return None,
        };
        (action, repeat)
    };
    let mut closed = 0;
    let mut members = if repeat.is_some() { 2 } else { 0 };
    for symbol in prefix {
        if !permit(control, Phase::Recognize, pos, 1) {
            return None;
        }
        let Some(symbol) = symbol else { continue };
        // Merged table actions can name an equivalent production whose RHS
        // differs. The live slots, including their order, prove this fold.
        if members > 0 {
            if repeat != Some(symbol) {
                return None;
            }
            members -= 1;
        }
        if symbol == token.symbol {
            closed += 1;
        } else if super::facts::paired_closer(language, symbol, pos, control)
            == Some(token.symbol)
        {
            if closed == 0 {
                return None;
            }
            closed -= 1;
        }
    }
    (members == 0).then_some(reduction)
}

fn completed_group_reduction(
    language: &Language,
    state: StateId,
    pos: u32,
    control: Option<&dyn Control>,
    prefix: impl Iterator<Item = Option<SymbolId>>,
) -> Option<Action> {
    let [
        candidate @ Action::Reduce {
            production,
            child_count,
        },
    ] = language.table.actions(state, END)
    else {
        return None;
    };
    let rule = language.productions.get(*production as usize)?;
    let transparent =
        *child_count == 1 && !language.grammar_is_visible(rule.lhs) && rule.plain_step(0);
    let grouped = match *rule.rhs {
        [open, .., close] => {
            super::facts::paired_closer(language, open, pos, control) == Some(close)
        }
        _ => false,
    };
    if rule.rhs.len() != usize::from(*child_count)
        || !(transparent || grouped)
        || language
            .table
            .goto(language.table.start, rule.lhs)
            .is_some_and(|target| {
                language
                    .table
                    .actions(target, END)
                    .contains(&Action::Accept)
            })
    {
        return None;
    }
    let mut rhs = rule.rhs.iter().rev();
    for symbol in prefix {
        permit(control, Phase::Recognize, pos, 1).then_some(())?;
        let Some(symbol) = symbol else { continue };
        if rhs.next().copied() != Some(symbol) {
            return None;
        }
        if rhs.len() == 0 {
            return Some(*candidate);
        }
    }
    None
}

/// The node a reduction builds: its symbol and per-child alias/field. Error
/// recovery reads only this, never which production id the table names: the
/// LR table may merge reductions that build the same node, and that merge
/// must not change any recovered tree (zig `missing_paren.zig`). What a
/// reduction pops is read off the stack (`popped`), not from the production.
pub(in crate::parse) fn node(language: &Language, action: Action) -> Option<(SymbolId, &[ChildInfo])> {
    let Action::Reduce { production, .. } = action else {
        return None;
    };
    let production = language.productions.get(production as usize)?;
    Some((production.lhs, &production.children[..]))
}

pub(in crate::parse) fn same_node(language: &Language, a: Action, b: Action) -> bool {
    a == b || node(language, a).is_some_and(|n| node(language, b) == Some(n))
}

pub(in crate::parse) struct ReductionFollow<'a> {
    language: &'a Language,
    state: StateId,
    action: Action,
    lhs: SymbolId,
    look: Token,
    pub(in crate::parse) count: u16,
}

impl<'a> ReductionFollow<'a> {
    /// A reduction of two or more children on a lookahead with bytes.
    pub(in crate::parse) fn of(
        language: &'a Language,
        state: StateId,
        action: Action,
        look: Token,
    ) -> Option<Self> {
        let Action::Reduce {
            child_count: count @ 2..,
            ..
        } = action
        else {
            return None;
        };
        if look.start >= look.end {
            return None;
        }
        let (lhs, _) = node(language, action)?;
        Some(Self {
            language,
            state,
            action,
            lhs,
            look,
            count,
        })
    }

    /// Such a reduction that is the only action for its lookahead.
    pub(in crate::parse) fn direct(
        language: &'a Language,
        state: StateId,
        action: Action,
        look: Token,
    ) -> Option<Self> {
        Self::of(language, state, action, look).filter(Self::is_direct)
    }

    fn is_direct(&self) -> bool {
        self.language.table.actions(self.state, self.look.symbol) == [self.action]
    }

    #[inline]
    pub(in crate::parse) fn rejecting_target(&self, below: StateId) -> Option<StateId> {
        let table = &self.language.table;
        table
            .goto(below, self.lhs)
            .filter(|&target| table.actions(target, self.look.symbol).is_empty())
    }

    #[inline]
    pub(in crate::parse) fn loses_nested_receiver(
        &self,
        input: &Input<'_, '_, '_>,
        below: StateId,
        children: impl Iterator<Item = (StateId, SymbolId)>,
        phase: Phase,
    ) -> bool {
        // Most receivers accept the lookahead, so the cell check of `direct`
        // waits until this one does not. The recognizer starts from `of`.
        self.rejecting_target(below)
            .is_some_and(|target| self.loses_rejecting_receiver(input, target, children, phase))
    }

    #[inline(never)]
    fn loses_rejecting_receiver(
        &self,
        input: &Input<'_, '_, '_>,
        target: StateId,
        children: impl Iterator<Item = (StateId, SymbolId)>,
        phase: Phase,
    ) -> bool {
        let table = &self.language.table;
        if !self.is_direct()
            || input
                .keyword_as_word(self.state, target, self.look, None)
                .is_some()
        {
            return false;
        }
        let mut children = children.peekable();
        let Some(&(inner, _)) = children.peek() else {
            return false;
        };
        if !matches!(
            table.actions(inner, self.look.symbol),
            [Action::Shift { extra: false, .. }]
        ) || table.goto(inner, self.lhs).is_none()
        {
            return false;
        }
        let allowed = || permit(input.control(), phase, self.look.start, 1);
        let mut nested = inner;
        for (_, symbol) in children {
            if !allowed() {
                return false;
            }
            nested = match table.actions(nested, symbol) {
                [
                    Action::Shift {
                        state,
                        extra: false,
                    },
                ] => *state,
                [] => match table.goto(nested, symbol) {
                    Some(next) => next,
                    None => return false,
                },
                _ => return false,
            };
        }
        table.actions(nested, self.look.symbol).is_empty()
            && table.action_cells(nested).take_while(|_| allowed()).any(|(_, cell)| {
                matches!(cell, [other] if same_node(self.language, *other, self.action))
            })
    }
}

/// A choice of transparent projections cannot commit a wider handle on a
/// borrowed lookahead when its real outer receiver rejects that same token.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse) fn caller_unit_continues(
    language: &Language,
    input: &Input<'_, '_, '_>,
    from: StateId,
    below: (StateId, PublicState),
    first: Action,
    subject: Token,
    token: Token,
    outer: impl Iterator<Item = (StateId, PublicState)>,
    phase: Phase,
) -> bool {
    if !walks_callers(language, from, below.0, first, subject, token) {
        return unit_continues(
            language,
            input,
            from,
            below.0,
            first,
            subject,
            token,
            input.control(),
            phase,
        );
    }
    walk_callers(language, input, from, below, first, token, outer, phase, |allowed| {
        units_beside_shift(language, from, allowed)
            .and_then(|units| competing_unit(language, &units, below.0, first, allowed))
    })
}

/// The transparent units each state offers beside a plain shift, scanned once
/// per state during one recognition.
#[derive(Default)]
pub(in crate::parse) struct UnitRows(FastMap<StateId, Box<[Action]>>);

impl UnitRows {
    /// `caller_unit_continues` for the recognizer. Only a competing unit lets
    /// the walk stop the projection, so the walk runs only when there is one.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(in crate::parse) fn caller_unit_continues(
        &mut self,
        language: &Language,
        input: &Input<'_, '_, '_>,
        from: StateId,
        below: (StateId, PublicState),
        first: Action,
        subject: Token,
        token: Token,
        outer: impl Iterator<Item = (StateId, PublicState)>,
    ) -> bool {
        let phase = Phase::Recognize;
        if !projects_hidden_unit(language, first, subject, token) {
            return unit_continues(
                language,
                input,
                from,
                below.0,
                first,
                subject,
                token,
                input.control(),
                phase,
            );
        }
        // `unit_continues` keeps every hidden projection, so only a walk over
        // a competing unit can refuse one.
        if let Some(units) = self.0.get(&from) {
            let allowed = || input.charge(phase, token.start, 1);
            match competing_unit(language, units, below.0, first, allowed) {
                Some(true) => {}
                other => return other.is_some(),
            }
        }
        !receives_unit(language, from, below.0, first, subject, token)
            || self.walk_competing(language, input, from, below, first, token, outer)
    }

    /// The rest of `caller_unit_continues` once `from` may offer a competing unit.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn walk_competing(
        &mut self,
        language: &Language,
        input: &Input<'_, '_, '_>,
        from: StateId,
        below: (StateId, PublicState),
        first: Action,
        token: Token,
        outer: impl Iterator<Item = (StateId, PublicState)>,
    ) -> bool {
        let phase = Phase::Recognize;
        if let Entry::Vacant(slot) = self.0.entry(from) {
            let allowed = || input.charge(phase, token.start, 1);
            let Some(units) = units_beside_shift(language, from, allowed) else {
                return false;
            };
            let units = slot.insert(units);
            match competing_unit(language, units, below.0, first, allowed) {
                Some(true) => {}
                other => return other.is_some(),
            }
        }
        walk_callers(language, input, from, below, first, token, outer, phase, |_| {
            Some(true)
        })
    }
}

/// Whether `caller_unit_continues` follows the real callers of this unit
/// rather than settling it with `unit_continues`.
fn walks_callers(
    language: &Language,
    from: StateId,
    below: StateId,
    first: Action,
    subject: Token,
    token: Token,
) -> bool {
    projects_hidden_unit(language, first, subject, token)
        && receives_unit(language, from, below, first, subject, token)
}

/// A transparent unit over a hidden nonterminal on a terminal with bytes.
fn projects_hidden_unit(language: &Language, first: Action, subject: Token, token: Token) -> bool {
    token.start < token.end
        && subject.start < subject.end
        && language
            .symbol(subject.symbol)
            .is_some_and(|s| !s.visible && s.role == SymbolRole::NonTerminal)
        && language
            .symbol(token.symbol)
            .is_some_and(|s| s.role == SymbolRole::Terminal)
        && transparent_unit(language, first)
}

/// `first` is the only action of `from` and `below` reaches `from` on the subject.
fn receives_unit(
    language: &Language,
    from: StateId,
    below: StateId,
    first: Action,
    subject: Token,
    token: Token,
) -> bool {
    let table = &language.table;
    table.actions(from, token.symbol) == [first] && table.goto(below, subject.symbol) == Some(from)
}

/// Follow the reductions of `token` from `from` over the real callers.
/// `competing` says whether `from` offers a plain shift and another
/// transparent unit that `below` can also receive, or `None` when refused.
#[allow(clippy::too_many_arguments)]
fn walk_callers(
    language: &Language,
    input: &Input<'_, '_, '_>,
    from: StateId,
    below: (StateId, PublicState),
    first: Action,
    token: Token,
    mut outer: impl Iterator<Item = (StateId, PublicState)>,
    phase: Phase,
    competing: impl Fn(&dyn Fn() -> bool) -> Option<bool>,
) -> bool {
    let table = &language.table;
    let allowed = || input.charge(phase, token.start, 1);
    let mut caller = below;
    let mut crossed = false;
    let mut returning = false;
    let mut cell = table.actions(from, token.symbol);
    for _ in 0..table.state_count() {
        if !allowed() {
            return false;
        }
        let [next @ Action::Reduce { child_count, .. }] = cell else {
            return !returning || !matches!(cell, [Action::Shift { extra: false, .. }]);
        };
        let Some((lhs, _)) = node(language, *next) else {
            return true;
        };
        match *child_count {
            1 if returning || transparent_unit(language, *next) => {}
            2.. => {
                // The top is virtual. The other children consume real callers.
                let Some(base) = outer.nth(usize::from(*child_count) - 2) else {
                    return true;
                };
                caller = base;
                crossed = true;
            }
            _ => return true,
        }
        let Some(target) = table.goto(caller.0, lhs) else {
            return true;
        };
        cell = table.actions(target, token.symbol);
        if !cell.is_empty() || returning || !crossed {
            continue;
        }
        let public = language.public_states.transition(caller.1, lhs);
        if matches!(public, PublicState::INVALID | PublicState::ERROR)
            || language.public_states.transition(public, token.symbol) != PublicState::INVALID
        {
            return true;
        }
        // Only this branch can reject the projection, so the row scan waits
        // until the walk reaches it instead of running before every unit.
        match competing(&allowed) {
            None => return false,
            Some(false) => return true,
            Some(true) => {}
        }
        if input.fallback_word(target, token).symbol != token.symbol {
            return true;
        }
        // Only a direct shift of the held token after the shorter return is
        // evidence against the projection. Neither walk mutates the stack.
        let Some(exit) = projection_exit(language, from, first, target, caller.0, allowed) else {
            return true;
        };
        cell = table.actions(exit, token.symbol);
        returning = true;
    }
    true
}

/// The transparent units in the row of `from` when it also offers a plain
/// shift, else none. `None` when the scan is refused.
fn units_beside_shift(
    language: &Language,
    from: StateId,
    allowed: impl Fn() -> bool,
) -> Option<Box<[Action]>> {
    let mut shifts = false;
    let mut units = Vec::new();
    let mut seen = FastSet::default();
    for (_, cell) in language.table.action_cells(from) {
        allowed().then_some(())?;
        match cell {
            [Action::Shift { extra: false, .. }] => shifts = true,
            [unit @ Action::Reduce { production, .. }]
                if transparent_unit(language, *unit) && seen.insert(*production) =>
            {
                units.push(*unit);
            }
            _ => {}
        }
    }
    if !shifts {
        units.clear();
    }
    Some(units.into_boxed_slice())
}

/// Whether one of `units` builds another node than `first` that the caller
/// `below` can also receive.
fn competing_unit(
    language: &Language,
    units: &[Action],
    below: StateId,
    first: Action,
    allowed: impl Fn() -> bool,
) -> Option<bool> {
    for &unit in units {
        allowed().then_some(())?;
        if !same_node(language, unit, first)
            && node(language, unit).is_some_and(|(lhs, _)| language.table.goto(below, lhs).is_some())
        {
            return Some(true);
        }
    }
    Some(false)
}

fn projection_exit(
    language: &Language,
    from: StateId,
    first: Action,
    receiver: StateId,
    caller: StateId,
    allowed: impl Fn() -> bool,
) -> Option<StateId> {
    let table = &language.table;
    // The same key must require a public unit at the receiver but shift
    // directly from its caller. A receiver with a direct closer keeps it.
    let mut exit = None;
    for (key, cell) in table.action_cells(receiver) {
        allowed().then_some(())?;
        let [unit @ Action::Reduce { child_count: 1, .. }] = cell else {
            continue;
        };
        let [
            Action::Shift {
                state,
                extra: false,
            },
        ] = table.actions(caller, key)
        else {
            continue;
        };
        let (owner, _) = node(language, *unit)?;
        if !language.is_visible(owner)
            || table.actions(from, key) != [first]
            || !table.goto(caller, owner).is_some_and(|wrapped| {
                matches!(
                    table.actions(wrapped, key),
                    [Action::Shift { extra: false, .. }
                        | Action::Reduce {
                            child_count: 1..,
                            ..
                        }]
                )
            })
        {
            continue;
        }
        if exit.is_some_and(|previous| previous != *state) {
            return None;
        }
        exit = Some(*state);
    }
    exit
}

/// A hidden ordinary leaf has no public unit owner merely because a merged
/// row names a reduction. Existing public roots and contextual fragments do.
/// Unit steps keep the same caller. Larger/empty handles and declared decisions
/// retain their own authority; EOF keeps its separate completion laws.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse) fn unit_continues(
    language: &Language,
    input: &Input<'_, '_, '_>,
    from: StateId,
    below: StateId,
    initial: Action,
    subject: Token,
    token: Token,
    control: Option<&dyn Control>,
    phase: Phase,
) -> bool {
    let Action::Reduce {
        production,
        child_count: 1,
    } = initial
    else {
        return true;
    };
    if token.symbol == END || language.is_visible(subject.symbol) {
        return true;
    }
    let Some(first) = language.productions.get(production as usize) else {
        return false;
    };
    if !language.is_visible(first.lhs)
        || !input.ordinary_token(subject.symbol, subject.start, subject.end)
    {
        return true;
    }
    // A selected declared shift owns its observed leaf. Its public unit is
    // not a completion borrowed from an unrelated merged-row continuation.
    let table = &language.table;
    let shift = table.actions(below, subject.symbol);
    for action in shift {
        if let Action::Deferred { decision } = *action {
            let Some(plan) =
                super::deferred::plan(&language.deferred.plans, decision, control, token.start)
            else {
                return false;
            };
            if plan.actions.iter().any(|action| {
                permit(control, phase, token.start, 1)
                    && matches!(*action, Action::Shift { state, extra: false } if state == from)
            }) {
                return true;
            }
        }
    }
    // With a fixed caller and token, repeating a state repeats the same unit
    // path. This grammar-sized bound cannot truncate a finite unit chain.
    let mut row = from;
    let mut unit = first;
    let mut child = subject.symbol;
    let mut exact = true;
    for _ in 0..table.state_count() {
        if !permit(control, phase, token.start, 1) {
            return false;
        }
        let Some(target) = table.goto(below, unit.lhs) else {
            return false;
        };
        exact = exact
            && unit.rhs.as_ref() == [child]
            && unit.children.as_ref() == [ChildInfo::default()];
        match action(language, target, token.symbol) {
            Some(Action::Reduce {
                production,
                child_count: 1,
            }) => {
                let Some(parent) = language.productions.get(production as usize) else {
                    return false;
                };
                child = unit.lhs;
                unit = parent;
                row = target;
            }
            Some(_) => return true,
            None => {
                // A forced public parent owns the leaf before the rejection.
                // A lone public unit or a mixed row cannot prove that boundary.
                let forced = |state| {
                    only_reduction(language, state, token.start, control, phase, |a, b| a == b)
                        .is_some()
                };
                if exact
                    && unit.lhs != first.lhs
                    && language.is_visible(unit.lhs)
                    && token.start < token.end
                    && shift
                        == [Action::Shift {
                            state: from,
                            extra: false,
                        }]
                    && table.actions(from, token.symbol) == [initial]
                    && table.actions(target, token.symbol).is_empty()
                    && forced(row)
                    && forced(from)
                {
                    return true;
                }
                if language.lexer.word.is_none_or(|word| word == token.symbol) {
                    return false;
                }
                let bytes = (token.end.saturating_sub(token.start) as usize)
                    .saturating_mul(2)
                    .saturating_add(1);
                return permit(control, phase, token.start, bytes)
                    && input.keyword_as_word(from, target, token, None).is_some();
            }
        }
    }
    false
}

/// A failed lookahead does not erase an ordinary unit whose actual prefix
/// already completes a larger grammar handle. Complete only the unit, not
/// that enclosing handle: recovery still owns the failed token and boundary.
/// The prefix is the real stack, top first, including its bottom state.
#[allow(clippy::too_many_arguments)]
pub(in crate::parse) fn owned_error_unit(
    language: &Language,
    input: &Input<'_, '_, '_>,
    state: StateId,
    subject: Token,
    look: Token,
    mut prefix: impl Iterator<Item = (StateId, SymbolId)> + Clone,
    control: Option<&dyn Control>,
    phase: Phase,
) -> Option<Action> {
    if look.symbol == crate::language::END
        || language.is_visible(subject.symbol)
        || !input.ordinary_token(subject.symbol, subject.start, subject.end)
    {
        return None;
    }
    let unit = only_reduction(language, state, look.start, control, phase, |a, b| a == b)?;
    let Action::Reduce { child_count: 1, .. } = unit else {
        return None;
    };
    let (lhs, children) = node(language, unit)?;
    if !language.is_visible(lhs)
        && !children
            .first()
            .and_then(|c| c.alias)
            .is_some_and(|alias| language.is_visible(alias))
    {
        return None;
    }
    let (top, symbol) = prefix.next()?;
    if top != state || symbol != subject.symbol {
        return None;
    }
    let mut head = prefix.next()?;
    let (base, opener) = prefix.clone().next()?;
    if Some(subject.symbol) == language.lexer.word
        && look.symbol == subject.symbol
        && subject.end <= look.start
        && look.start < look.end
        && matches!(language.table.actions(base, look.symbol),
            [Action::Shift { state: outer, extra: false }] if *outer != state)
        && let Some(close) = super::facts::paired_closer(language, opener, look.end, control)
        && replaceable_word_field(
            language,
            (state, unit),
            head,
            base,
            (look, close),
            control,
            phase,
        )
        && input.separator_span(subject.end, look.start)
        && let Some((caller, _)) = prefix.clone().nth(1)
        && closes_word_field(
            language,
            input,
            (base, caller),
            opener,
            close,
            look.end,
            phase,
        )
    {
        return None;
    }
    // Transparent units on the consumed prefix may share its shift conflict.
    // Follow only a unique such edge. The public forest never changes, and
    // the grammar-sized bound cannot truncate an acyclic unit chain.
    for _ in 0..language.table.state_count() {
        if !permit(control, phase, look.start, 1) {
            return None;
        }
        let caller = std::iter::once(head).chain(prefix.clone());
        if projected_completed_unit_owner(language, lhs, look.symbol, caller, look.start, control, phase)? {
            return Some(unit);
        }
        head = next_hidden_unit(
            language,
            head,
            base,
            subject.symbol,
            look.start,
            control,
            phase,
        )?;
    }
    None
}

fn next_hidden_unit(
    language: &Language,
    head: (StateId, SymbolId),
    base: StateId,
    symbol: SymbolId,
    at: u32,
    control: Option<&dyn Control>,
    phase: Phase,
) -> Option<(StateId, SymbolId)> {
    let mut next = None;
    for action in language.table.actions(head.0, symbol) {
        let alternatives = match *action {
            Action::Deferred { decision } => {
                &super::deferred::plan(&language.deferred.plans, decision, control, at)?.actions[..]
            }
            _ => std::slice::from_ref(action),
        };
        for &action in alternatives {
            if !permit(control, phase, at, 1) {
                return None;
            }
            let Action::Reduce {
                production,
                child_count: 1,
            } = action
            else {
                continue;
            };
            let p = language.productions.get(production as usize)?;
            // Merged rows can name a same-node production with another
            // RHS. The real row and caller goto authorize this unit.
            if language.grammar_is_visible(p.lhs) || !p.plain_step(0) {
                continue;
            }
            let Some(target) = language.table.goto(base, p.lhs) else {
                continue;
            };
            let candidate = (target, p.lhs);
            if next.is_some_and(|previous| previous != candidate) {
                return None;
            }
            next = Some(candidate);
        }
    }
    next.filter(|&next| next != head)
}

fn closes_word_field(
    language: &Language,
    input: &Input<'_, '_, '_>,
    (base, caller): (StateId, StateId),
    opener: SymbolId,
    close: SymbolId,
    end: u32,
    phase: Phase,
) -> bool {
    let [
        Action::Shift {
            state,
            extra: false,
        },
    ] = language.table.actions(base, close)
    else {
        return false;
    };
    let literal = |pos| input.internal_error_literal(input.recovery_start(pos));
    let Some(next) = literal(end) else {
        return false;
    };
    if next.token.symbol != close || !input.separator_span(end, next.token.start) {
        return false;
    }
    let Some(follow) = literal(next.token.end) else {
        return false;
    };
    let table = &language.table;
    let key = follow.token.symbol;
    let [
        Action::Reduce {
            production,
            child_count: 2,
        },
    ] = table.actions(*state, key)
    else {
        return false;
    };
    let pair = &language.productions[*production as usize];
    if pair.rhs.as_ref() != [opener, close] {
        return false;
    }
    let mut lhs = pair.lhs;
    for _ in 0..table.state_count() {
        if !permit(input.control(), phase, follow.token.start, 1) {
            return false;
        }
        let Some(row) = table.goto(caller, lhs) else {
            return false;
        };
        match table.actions(row, key) {
            [
                Action::Reduce {
                    production,
                    child_count: 1,
                },
            ] => {
                lhs = language.productions[*production as usize].lhs;
            }
            [
                Action::Shift { extra: false, .. }
                | Action::Reduce {
                    child_count: 2.., ..
                },
            ] => {
                return true;
            }
            _ => return false,
        }
    }
    false
}

fn replaceable_word_field(
    language: &Language,
    (state, unit): (StateId, Action),
    (caller, prefix): (StateId, SymbolId),
    base: StateId,
    (look, close): (Token, SymbolId),
    control: Option<&dyn Control>,
    phase: Phase,
) -> bool {
    let table = &language.table;
    let Action::Reduce { production, .. } = unit else {
        return false;
    };
    let leaf = &language.productions[production as usize];
    if leaf.dynamic_precedence != 0
        || leaf.rhs.as_ref() != [look.symbol]
        || leaf.children.as_ref() != [ChildInfo::default()]
        || !language.is_visible(leaf.lhs)
        || !language
            .symbol(prefix)
            .is_some_and(|s| !s.visible && s.role == SymbolRole::NonTerminal)
        || table.goto(base, prefix) != Some(caller)
        || table.actions(caller, look.symbol)
            != [Action::Shift {
                state,
                extra: false,
            }]
        || table.actions(state, look.symbol) != [unit]
        || table.actions(state, close) != [unit]
    {
        return false;
    }
    let Some(target) = table.goto(caller, leaf.lhs) else {
        return false;
    };
    if !table.actions(target, look.symbol).is_empty() {
        return false;
    }
    let Some(
        fold @ Action::Reduce {
            production,
            child_count: 2,
        },
    ) = only_reduction(language, target, look.start, control, phase, |a, b| a == b)
    else {
        return false;
    };
    let pair = &language.productions[production as usize];
    pair.dynamic_precedence == 0
        && language.is_visible(pair.lhs)
        && pair.rhs.as_ref() == [prefix, leaf.lhs]
        && pair.plain_step(0)
        && pair
            .children
            .get(1)
            .is_some_and(|c| c.alias.is_none() && c.field != 0)
        && table.actions(target, close) == [fold]
        && table
            .goto(base, pair.lhs)
            .is_some_and(|after| !table.actions(after, close).is_empty())
}

#[allow(clippy::needless_pass_by_value)]
fn projected_completed_unit_owner(
    language: &Language,
    lhs: SymbolId,
    look: SymbolId,
    prefix: impl Iterator<Item = (StateId, SymbolId)> + Clone,
    pos: u32,
    control: Option<&dyn Control>,
    phase: Phase,
) -> Option<bool> {
    let below = prefix.clone().next()?.0;
    let mut current = lhs;
    for _ in 0..language.table.state_count() {
        if !permit(control, phase, pos, 1) {
            return None;
        }
        let projected_minimum = (current != lhs).then_some(2);
        if completed_unit_owner(
            language,
            current,
            prefix.clone(),
            projected_minimum,
            pos,
            control,
            phase,
        )? {
            return Some(true);
        }
        let Some(target) = language.table.goto(below, current) else {
            return Some(false);
        };
        let Some(Action::Reduce {
            production,
            child_count: 1,
        }) = only_reduction(language, target, pos, control, phase, |a, b| a == b)
            .or_else(|| action(language, target, look))
        else {
            return Some(false);
        };
        let unit = language.productions.get(production as usize)?;
        let step = unit.children.first()?;
        if unit.lhs == current
            || unit.lhs == lhs
            || language.grammar_is_visible(unit.lhs)
            || step.field != 0
            || step.alias.is_some_and(|alias| alias != current)
        {
            return Some(false);
        }
        current = unit.lhs;
    }
    Some(false)
}

#[allow(clippy::needless_pass_by_value)]
pub(super) fn completed_unit_owner(
    language: &Language,
    lhs: SymbolId,
    prefix: impl Iterator<Item = (StateId, SymbolId)> + Clone,
    projected_minimum: Option<u16>,
    pos: u32,
    control: Option<&dyn Control>,
    phase: Phase,
) -> Option<bool> {
    let below = prefix.clone().next()?.0;
    let Some(target) = language.table.goto(below, lhs) else {
        return Some(false);
    };
    for (_, actions) in language.table.action_cells(target) {
        for action in actions {
            if !permit(control, phase, pos, 1) {
                return None;
            }
            let Action::Reduce {
                production,
                child_count,
            } = *action
            else {
                continue;
            };
            let owner = language.productions.get(production as usize)?;
            if child_count < projected_minimum.unwrap_or(2)
                || projected_minimum.is_some() && !language.grammar_is_visible(owner.lhs)
                || owner.rhs.len() != usize::from(child_count)
                || owner.rhs.last() != Some(&lhs)
            {
                continue;
            }
            let mut caller = prefix.clone();
            let mut exact = true;
            for &expected in owner.rhs[..owner.rhs.len() - 1].iter().rev() {
                if !permit(control, phase, pos, 1) {
                    return None;
                }
                exact &= caller.next().is_some_and(|(_, symbol)| symbol == expected);
            }
            if exact
                && permit(control, phase, pos, 1)
                && caller
                    .next()
                    .is_some_and(|(base, _)| language.table.goto(base, owner.lhs).is_some())
            {
                return Some(true);
            }
        }
    }
    Some(false)
}

/// An inserted unit can complete an observed caller or extend its repetition
/// through unconditional hidden reductions.
#[allow(clippy::needless_pass_by_value)]
pub(in crate::parse) fn projected_eof_unit_owner(
    language: &Language,
    mut lhs: SymbolId,
    prefix: impl Iterator<Item = (StateId, SymbolId)> + Clone,
    unary_prefix: bool,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<bool> {
    let (below, previous) = prefix.clone().next()?;
    let original = lhs;
    for _ in 0..language.table.state_count() {
        let Some(target) = language.table.goto(below, lhs) else {
            return Some(false);
        };
        let reduction = only_reduction(language, target, pos, control, Phase::Recover, |a, b| {
            a == b
        });
        let Some(Action::Reduce {
            production,
            child_count: 1,
        }) = reduction
        else {
            // Independent observed children can establish a visible owner
            // even when the prefix itself needed a non-unary reduction.
            let completed = completed_unit_owner(
                language,
                lhs,
                prefix.clone(),
                (lhs != original).then_some(if unary_prefix { 2 } else { 3 }),
                pos,
                control,
                Phase::Recover,
            )?;
            if completed || lhs == original {
                return Some(completed);
            }
            let Some(Action::Reduce {
                production,
                child_count: 2,
            }) = reduction
            else {
                return Some(false);
            };
            let join = language.productions.get(production as usize)?;
            return Some(
                previous == lhs
                    && join.lhs == lhs
                    && join.rhs.as_ref() == [lhs, lhs]
                    && join.plain_step(0)
                    && join.plain_step(1)
                    && prefix
                        .clone()
                        .nth(1)
                        .is_some_and(|(base, _)| language.table.goto(base, lhs).is_some()),
            );
        };
        let unit = language.productions.get(production as usize)?;
        let step = unit.children.first()?;
        if unit.lhs == lhs
            || unit.lhs == original
            || language.grammar_is_visible(unit.lhs)
            || step.field != 0
            || step.alias.is_some_and(|alias| alias != lhs)
        {
            return Some(false);
        }
        // The table may use a representative production for identical actions.
        // Its live row and the caller's goto prove the edge for this symbol.
        lhs = unit.lhs;
    }
    Some(false)
}

/// A non-root state with no consuming alternative can complete independently
/// of lookahead. Recovery may compare output shapes; recognition requires the
/// exact action, including its production and arity.
pub(in crate::parse) fn only_reduction(
    language: &Language,
    state: StateId,
    pos: u32,
    control: Option<&dyn Control>,
    phase: Phase,
    equivalent: impl Fn(Action, Action) -> bool,
) -> Option<Action> {
    let mut found = None;
    for (_, actions) in language.table.action_cells(state) {
        for &action in actions {
            if !permit(control, phase, pos, 1) {
                return None;
            }
            match action {
                Action::Shift { extra: true, .. } => {}
                Action::Reduce { .. } => {
                    let lhs = node(language, action)?.0;
                    if language
                        .table
                        .goto(language.table.start, lhs)
                        .is_some_and(|target| {
                            language
                                .table
                                .actions(target, crate::language::END)
                                .contains(&Action::Accept)
                        })
                    {
                        return None;
                    }
                    if found.is_some_and(|prior| !equivalent(prior, action)) {
                        return None;
                    }
                    found = Some(action);
                }
                _ => return None,
            }
        }
    }
    found
}

/// Stateful scanners must see their current valid set before it changes.
pub(in crate::parse) fn eager_reduction(
    language: &Language,
    state: StateId,
    pos: u32,
    control: Option<&dyn Control>,
    phase: Phase,
) -> Option<Action> {
    if !scanner_free(language, state, pos, control, phase) {
        return None;
    }
    let action = language.table.eager_candidate(state, None)?;
    let (lhs, _) = node(language, action)?;
    // A reduction whose lhs immediately accepts from the start state owns
    // the whole document; eager completion must not steal it.
    if language
        .table
        .goto(language.table.start, lhs)
        .is_some_and(|target| {
            language
                .table
                .actions(target, crate::language::END)
                .contains(&Action::Accept)
        })
    {
        return None;
    }
    matches!(action, Action::Reduce { child_count, .. } if child_count > 0).then_some(action)
}

pub(super) fn scanner_free(
    language: &Language,
    state: StateId,
    pos: u32,
    control: Option<&dyn Control>,
    phase: Phase,
) -> bool {
    if language.scanner.unconditional() {
        return false;
    }
    let Some((_, mode)) = language.table.modes(state) else {
        return false;
    };
    language
        .table
        .valid_externals(mode)
        .is_none_or(|valid| permit(control, phase, pos, valid.len()) && !valid.iter().any(|v| *v))
}

/// A shifted hidden word can already name a finished value at EOF even
/// though its caller still needs punctuation. Prove the exact unary path
/// to that receiver without inventing a lookahead token.
pub(super) fn word_before_required_literal(
    language: &Language,
    caller: StateId,
    mut state: StateId,
    mut symbol: SymbolId,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Vec<Action>> {
    let mut units = Vec::new();
    for _ in 0..super::facts::STEPS {
        let mut reduction = None;
        let mut receiver = None;
        let mut literal_only = true;
        for (key, actions) in language.table.action_cells(state) {
            permit(control, Phase::Recover, pos, 1).then_some(())?;
            for &action in actions {
                permit(control, Phase::Recover, pos, 1).then_some(())?;
                match action {
                    Action::Shift {
                        state: next,
                        extra: false,
                    } => {
                        literal_only &= !language.is_named(key)
                            && language.lexer.string_token(key)
                            && receiver.is_none_or(|prior| prior == next);
                        receiver = Some(next);
                    }
                    Action::Shift { extra: true, .. } => {}
                    Action::Reduce { child_count: 1, .. } if key != crate::language::END => {
                        if reduction.is_some_and(|prior| prior != action) {
                            return None;
                        }
                        reduction = Some(action);
                    }
                    _ => return None,
                }
            }
        }
        if !literal_only {
            return None;
        }
        let Some(action @ Action::Reduce { production, .. }) = reduction else {
            return (!units.is_empty() && receiver.is_some()).then_some(units);
        };
        if !permit(control, Phase::Recover, pos, units.len()) || units.contains(&action) {
            return None;
        }
        let rule = language.productions.get(production as usize)?;
        if rule.rhs.as_ref() != [symbol]
            || !rule.plain_step(0)
            || !language.grammar_is_visible(rule.lhs)
            || !language.is_named(rule.lhs)
        {
            return None;
        }
        state = language.table.goto(caller, rule.lhs)?;
        symbol = rule.lhs;
        units.push(action);
    }
    None
}

/// A hidden unit may still create a public node by aliasing its child.
pub(in crate::parse) fn hidden_unit_projection(language: &Language, action: Action) -> bool {
    node(language, action).is_some_and(|(lhs, children)| {
        !language.is_visible(lhs)
            && children.len() == 1
            && children[0]
                .alias
                .is_some_and(|alias| language.is_visible(alias))
    })
}

/// A hidden alias can label an already visible leaf without changing the
/// size or field ownership of its forest.
pub(super) fn aliases_visible_leaf(language: &Language, action: Action, symbol: SymbolId) -> bool {
    let Action::Reduce {
        production,
        child_count: 1,
    } = action
    else {
        return false;
    };
    let rule = &language.productions[production as usize];
    hidden_unit_projection(language, action)
        && rule.dynamic_precedence == 0
        && rule.children[0].field == 0
        && rule.rhs.as_ref() == [symbol]
        && language.is_visible(symbol)
        && rule.children[0].alias != Some(symbol)
}

/// A transparent unit after a shifted terminal can keep the operand's leaf.
/// After a reduced left operand, the same unit could form unproved adjacency.
pub(super) fn eof_unit_has_leaf(
    language: &Language,
    action: Action,
    symbol: SymbolId,
    previous: Option<SymbolId>,
) -> bool {
    hidden_unit_projection(language, action)
        || language.is_visible(symbol)
            && previous
                .and_then(|symbol| language.symbol(symbol))
                .is_some_and(|info| info.role == SymbolRole::Terminal)
            && transparent_unit(language, action)
}

/// A hidden unary reduction leaves its child's public shape and role in place.
pub(super) fn transparent_unit(language: &Language, action: Action) -> bool {
    node(language, action).is_some_and(|(lhs, children)| {
        !language.is_visible(lhs)
            && matches!(children, [child] if child.field == 0 && child.alias.is_none())
    })
}

/// Pick the one ordinary operand projection among unary reductions of the
/// same observed leaf. The following reduction walk must complete its handle.
pub(super) fn eof_operand_projection(
    language: &Language,
    reductions: &[Action],
    caller: StateId,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Action> {
    if reductions.len() < 2 || !permit(control, Phase::Recover, pos, reductions.len()) {
        return None;
    }
    let mut projected = None;
    for &action in reductions {
        let Action::Reduce {
            production,
            child_count: 1,
        } = action
        else {
            return None;
        };
        let rule = language.productions.get(production as usize)?;
        if transparent_unit(language, action) && language.table.goto(caller, rule.lhs).is_some() {
            if projected.is_some() {
                return None;
            }
            projected = Some(action);
        }
    }
    projected
}

/// Hidden repeat/content fragments must reduce on EOF so a public alias can
/// apply before a missing closer is inserted. Publicly projecting units and
/// visible unique reductions stay in recovery until their owner is established.
pub(in crate::parse) fn hidden_end_reduction(
    language: &Language,
    state: StateId,
    pos: u32,
    control: Option<&dyn Control>,
) -> Option<Action> {
    let visit = || permit(control, Phase::Recover, pos, 1);
    let mut found = None;
    let mut cells = language.table.action_cells(state);
    loop {
        visit().then_some(())?;
        let Some((_, actions)) = cells.next() else {
            return found;
        };
        for &action in actions {
            visit().then_some(())?;
            match action {
                Action::Shift { extra: false, .. } | Action::Deferred { .. } => return None,
                Action::Reduce { .. } => {
                    let (lhs, children) = node(language, action)?;
                    if language.is_visible(lhs) || hidden_unit_projection(language, action) {
                        return None;
                    }
                    if let Some(previous) = found
                        && previous != action
                    {
                        let (prior_lhs, prior_children) = node(language, previous)?;
                        if prior_lhs != lhs || prior_children.len() != children.len() {
                            return None;
                        }
                        for (prior, child) in prior_children.iter().zip(children) {
                            if !visit() || prior != child {
                                return None;
                            }
                        }
                    }
                    found = Some(action);
                }
                Action::Shift { extra: true, .. } | Action::Accept => {}
            }
        }
    }
}
