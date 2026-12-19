//! Recovery supplies concrete caller summaries to the shared decision cache.
use super::{
    Action, Buffered, ERROR, Input, Phase, ProbeCursor, ProbeToken, StateId, SymbolId, Token,
    deferred,
};
use crate::fasthash::FastMap;
use crate::parse::facts::State;

pub(super) struct DecisionLook {
    pub(super) token: Token,
    pub(super) after_insertion: bool,
}

impl Input<'_, '_, '_> {
    pub(super) fn decide_context(
        &mut self,
        decision: u32,
        start: ProbeCursor,
        caller: &[StateId],
        context: Option<&[State]>,
        look: Option<DecisionLook>,
        mut path: Option<&mut deferred::normal::Path>,
    ) -> Option<Action> {
        let initial = look.as_ref().map(|entry| entry.token);
        if let Some(action) = path
            .as_deref_mut()
            .and_then(|p| p.take(decision, start, initial, context, self.control))
        {
            return Some(action);
        }
        self.start_caching()?;
        let language = self.language;
        let control = self.control;
        if !self.charge(
            Phase::Recognize,
            start.pos,
            context.map_or(0, |s| s.len().saturating_mul(2)),
        ) {
            return None;
        }
        let repaired = context.is_some_and(|s| s.iter().any(|s| s.has_error));
        let live = !self.in_repair_proof();
        let resumed = !live
            && repaired
            && context.is_some_and(|states| {
                let [.., error, shifted] = states else {
                    return false;
                };
                error.extra
                    && error.symbol == ERROR
                    && error.has_error
                    && error.cost > 0
                    && error.start < error.end
                    && error.end <= shifted.start
                    && !shifted.extra
                    && !shifted.has_error
                    && shifted.start < shifted.end
                    && matches!(language.table.actions(error.state, shifted.symbol),
                    [Action::Shift { state: next, extra: false }] if *next == shifted.state)
            });
        let mut deferred = false;
        let geometry = context.filter(|states| {
            let mut prefix = true;
            states.iter().all(|state| {
                if !state.extra {
                    prefix &= state.symbol == crate::language::END;
                    return true;
                }
                if state.symbol == ERROR { return true; }
                if state.has_error || state.cost != 0 { return false; }
                if !language.is_visible(state.symbol) { return true; }
                if state.start >= state.end { return false; }
                if prefix { return true; }
                match language.symbol(state.symbol).map(|s| s.role) {
                    Some(crate::language::SymbolRole::External) => repaired,
                    Some(crate::language::SymbolRole::Terminal) if live || resumed => {
                        deferred |= !repaired;
                        (live && repaired) || matches!(language.table.actions(state.state, state.symbol),
                            [Action::Shift { state: target, extra: true }] if *target == state.state)
                    }
                    _ => false,
                }
            })
        });
        let mut cache = self.buffers.decisions.take().unwrap_or_default();
        let result = deferred::choose_with_probe(
            language,
            decision,
            &mut cache,
            RepairProbe {
                input: self,
                returns: context,
                context: if deferred { None } else { geometry },
                failed_context: if deferred { geometry } else { None },
                initial,
                after_insertion: look.is_some_and(|entry| entry.after_insertion),
                path,
            },
            start,
            caller,
            control,
        );
        if !self.repair_certain() {
            cache.clear();
        }
        self.buffers.decisions = Some(cache);
        result
    }

    pub(in crate::parse) fn raw_atom(&self, byte: u32) -> bool {
        let at = self.local(byte) as usize;
        let bytes = self.bytes();
        let Some(&first) = bytes.get(at) else {
            return false;
        };
        (first.is_ascii_control() && !first.is_ascii_whitespace())
            || !first.is_ascii()
                && std::str::from_utf8(&bytes[at..(at + 4).min(bytes.len())])
                    .is_err_and(|e| e.valid_up_to() == 0)
    }

    pub(in crate::parse) fn in_repair_proof(&self) -> bool {
        self.repairing.is_some()
    }

    fn decision_boundary(
        &mut self,
        state: StateId,
        from: ProbeCursor,
    ) -> Option<deferred::DecisionBoundary> {
        let at = self.separator_end(from.pos);
        if at >= self.end_byte() {
            return None;
        }
        let next = ProbeCursor { pos: at, ..from };
        let error = self.error_observation(next, true, None, Phase::Recover);
        if self.recovery_word(next).is_some() || self.refused() {
            return None;
        }
        let Some(error) = error else {
            return Some(deferred::DecisionBoundary::Unrecognized);
        };
        if error.acquisition != super::receiver::Acquisition::ErrorLexer
            || error.token.start != at
            || error.token.start >= error.token.end
            || error.after.snapshot != from.snapshot
        {
            return None;
        }
        let literal = self.internal_error_literal(next)?;
        (literal.token == error.token && self.probe_from(state, from)? == literal)
            .then_some(deferred::DecisionBoundary::Literal(literal))
    }

    fn joined_checkpoint(&self, from: ProbeCursor, look: ProbeToken) -> bool {
        self.repairing.is_none()
            && look.after.snapshot != from.snapshot
            && self
                .language
                .symbol(look.token.symbol)
                .is_some_and(|s| s.role == crate::language::SymbolRole::External)
    }

    /// Every retained caller agrees that the gap before the rejected token is padding.
    pub(in crate::parse) fn common_padding(
        &mut self,
        from: ProbeCursor,
        token_start: u32,
        states: impl Iterator<Item = StateId>,
    ) -> Option<bool> {
        if token_start <= from.pos {
            return Some(token_start == from.pos);
        }
        let mut checked = Vec::new();
        for state in states {
            if !self.charge(Phase::Recover, from.pos, checked.len() + 1) {
                return None;
            }
            if checked.contains(&state) {
                continue;
            }
            checked.push(state);
            let token = self.recovery_token(state, from);
            if self.refused() {
                return None;
            }
            if token.is_some_and(|p| {
                p.token.start < token_start
                    && p.token.symbol != ERROR
                    && !self
                        .language
                        .table
                        .actions(state, p.token.symbol)
                        .is_empty()
            }) {
                return Some(false);
            }
        }
        Some(true)
    }

    fn prepare_joined(
        &mut self,
        states: Vec<(Vec<State>, i64)>,
        from: ProbeCursor,
        look: Option<ProbeToken>,
        displaced_owner: bool,
        usage: deferred::ProofUse,
    ) -> Option<usize> {
        // A peer's resume can own this new external checkpoint. Other failed
        // observations keep their existing independent complete-cost proofs.
        if !look.is_some_and(|look| self.joined_checkpoint(from, look)) && !displaced_owner {
            return None;
        }
        // Only this decision’s caller owns its replay entries. Nested repairs
        // can finish a private witness but cannot lend its log to a sibling.
        // Advance the checkpoint and spend the same depth allowance as a private witness.
        let outer = self.repairing;
        let replay = usage == deferred::ProofUse::Replay;
        let full = self.prepared.len() >= super::super::deferred::version_law::MAX_VERSIONS;
        if outer.is_none() && replay && full {
            return None;
        }
        let context = self.repair_context(from)?;
        let key = JoinedKey {
            states,
            context,
            look,
            displaced_owner,
        };
        let slots = key.states.iter().fold(1_usize, |total, (states, _)| {
            total.saturating_add(states.len()).saturating_add(1)
        });
        let memoize = (outer.is_some() || !replay)
            && slots <= ProofMemo::<JoinedKey, RepairOutcome<usize>>::SLOTS;
        if memoize {
            if !self.charge(Phase::Recover, from.pos, slots) {
                return None;
            }
            if let Some(&answer) = self.repair_memo.joined.get(&key)
                && (!replay || matches!(answer, RepairOutcome::Failed(_)))
            {
                return answer.resolve(self);
            }
        }
        let result = self.prove_repair(context, |input| {
            super::super::recovery::rejected_joined(
                input.language,
                input.source,
                &key.states,
                from,
                look,
                input,
                displaced_owner,
            )
        })?;
        let prepared = match result {
            RepairOutcome::Proved(p) if outer.is_none() || p.retains_failed_head() => Ok(p),
            RepairOutcome::Proved(_) => Err(RepairFailure::Rejected),
            RepairOutcome::Failed(failure) => Err(failure),
        };
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(failure) => {
                if memoize {
                    self.repair_memo
                        .joined
                        .remember(key, RepairOutcome::Failed(failure), slots);
                }
                failure.propagate(self);
                return None;
            }
        };
        let owner = prepared.owner();
        if memoize && !replay {
            self.repair_memo
                .joined
                .remember(key, RepairOutcome::Proved(owner), slots);
        }
        if replay && !full {
            let control = self.control;
            if let Some(prior) = self
                .prepared
                .iter_mut()
                .find(|p| p.same_boundary(&prepared, control))
            {
                if prepared.dominates(prior) || prior.same_exit(&prepared, control) {
                    *prior = prepared;
                }
            } else {
                self.prepared.push(prepared);
            }
        }
        Some(owner)
    }

    pub(in crate::parse) fn has_finished_at(&self, cursor: ProbeCursor) -> bool {
        self.prepared
            .iter()
            .any(|proof| proof.position() == cursor.pos && proof.finished())
    }

    pub(in crate::parse) fn take_prepared_if(
        &mut self,
        states: &[State],
        cursor: ProbeCursor,
        token: Token,
        after: ProbeCursor,
        eligible: impl Fn(&super::super::recovery::PreparedPlan) -> bool,
    ) -> Option<super::super::recovery::PreparedPlan> {
        let index = self
            .prepared
            .iter()
            .rposition(|p| eligible(p) && p.matches(states, cursor, token, after, self.control))?;
        Some(self.prepared.swap_remove(index))
    }

    pub(in crate::parse) fn invalidate_cohort(&mut self) {
        if let Some(cache) = &mut self.buffers.decisions {
            cache.invalidate_cohort();
        }
    }

    pub(in crate::parse) fn has_cohort_cache(&self) -> bool {
        self.buffers
            .decisions
            .as_ref()
            .is_some_and(deferred::DecisionCache::has_cohort)
    }

    pub(in crate::parse) fn cached_cohort(
        &mut self,
        decision: u32,
        cursor: ProbeCursor,
        states: &[State],
        debt: u32,
        dynamic: i64,
    ) -> Option<Action> {
        self.buffers.decisions.as_mut()?.cohort_action(
            decision,
            cursor,
            states,
            debt,
            dynamic,
            self.control,
        )
    }

    pub fn decide_from_states(
        &mut self,
        decision: u32,
        look: ProbeToken,
        states: &[State],
    ) -> Option<Action> {
        self.decide_owner(decision, look, states, None, false)
    }

    pub(in crate::parse) fn decide_owner(
        &mut self,
        decision: u32,
        look: ProbeToken,
        states: &[State],
        path: Option<&mut deferred::normal::Path>,
        after_insertion: bool,
    ) -> Option<Action> {
        if !self.charge(Phase::Recognize, look.after.pos, states.len()) {
            return None;
        }
        let mut inline = [0 as StateId; 64];
        let mut inline_len = 0usize;
        let mut overflow = Vec::new();
        for s in states.iter().filter(|s| !s.extra) {
            if overflow.is_empty() && inline_len < inline.len() {
                inline[inline_len] = s.state;
                inline_len += 1;
            } else {
                if overflow.is_empty() {
                    overflow.reserve(states.len());
                    overflow.extend_from_slice(&inline[..inline_len]);
                }
                overflow.push(s.state);
            }
        }
        let caller: &[StateId] = if overflow.is_empty() {
            &inline[..inline_len]
        } else {
            &overflow
        };
        self.decide_context(
            decision,
            look.after,
            caller,
            Some(states),
            Some(DecisionLook {
                token: look.token,
                after_insertion,
            }),
            path,
        )
    }

    pub(in crate::parse) fn decide_cohort(
        &mut self,
        look: ProbeToken,
        seeds: &[super::deferred::CohortSeed<'_>],
    ) -> Option<super::deferred::CohortDecision> {
        self.start_caching()?;
        let language = self.language;
        let control = self.control;
        let mut cache = self.buffers.decisions.take().unwrap_or_default();
        let result = cache.choose_cohort(
            language,
            &mut RepairProbe {
                input: self,
                context: None,
                failed_context: None,
                returns: None,
                initial: Some(look.token),
                after_insertion: false,
                path: None,
            },
            look,
            seeds,
            control,
        );
        if !self.repair_certain() {
            cache.clear();
        }
        self.buffers.decisions = Some(cache);
        result
    }

    fn repair_context(&mut self, from: ProbeCursor) -> Option<RepairContext> {
        let parent = self.repairing;
        if parent.is_some_and(|(at, depth)| {
            from.pos <= at.pos || depth >= super::super::deferred::version_law::MAX_VERSIONS
        }) {
            self.repair_uncertain = true;
            return None;
        }
        Some(RepairContext::capture(
            self,
            from,
            parent.map_or(1, |(_, depth)| depth + 1),
        ))
    }

    /// A repair proof owns its replay records and decision cache. Its answer
    /// may depend on the input observations but cannot inherit a caller's
    /// pending decisions. A cut invalidates every enclosing repair proof.
    fn prove_repair<T>(
        &mut self,
        context: RepairContext,
        prove: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<RepairOutcome<T>> {
        let parent = self.repairing.replace((context.from, context.depth));
        let parent_uncertain = std::mem::replace(&mut self.repair_uncertain, false);
        let parent_proofs = std::mem::take(&mut self.prepared);
        let nested_decisions = self.buffers.decision_pool.pop();
        let parent_decisions = std::mem::replace(&mut self.buffers.decisions, nested_decisions);
        let result = prove(self);
        context.restore(self);
        self.prepared = parent_proofs;
        if let Some(mut used) = std::mem::replace(&mut self.buffers.decisions, parent_decisions) {
            used.clear();
            if self.buffers.decision_pool.len() < 8 {
                self.buffers.decision_pool.push(used);
            }
        }
        self.repairing = parent;
        let uncertain = std::mem::replace(&mut self.repair_uncertain, parent_uncertain);
        (!self.refused()).then_some(match (uncertain, result) {
            (true, _) => RepairOutcome::Failed(RepairFailure::Cut),
            (false, None) => RepairOutcome::Failed(RepairFailure::Rejected),
            (false, Some(result)) => RepairOutcome::Proved(result),
        })
    }
}

/// Probe callbacks a compiled decision uses to observe input and to ask recovery
/// for nested repair witnesses.
pub(super) struct RepairProbe<'a, 's, 'l, 'c> {
    pub(super) input: &'a mut Input<'s, 'l, 'c>,
    pub(super) context: Option<&'a [State]>,
    pub(super) failed_context: Option<&'a [State]>,
    pub(super) returns: Option<&'a [State]>,
    pub(super) initial: Option<Token>,
    after_insertion: bool,
    pub(super) path: Option<&'a mut deferred::normal::Path>,
}

/// Input observations and retained stack for a private repair witness.
#[derive(PartialEq, Eq, Hash)]
struct RepairKey {
    states: Vec<State>,
    prefix: usize,
    context: RepairContext,
    look: Option<ProbeToken>,
}

#[derive(PartialEq, Eq, Hash)]
struct JoinedKey {
    states: Vec<(Vec<State>, i64)>,
    context: RepairContext,
    look: Option<ProbeToken>,
    displaced_owner: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RepairContext {
    from: ProbeCursor,
    depth: usize,
    width: Option<(ProbeCursor, Token, ProbeCursor, usize)>,
    pending: Option<Buffered>,
    pending_literal_prefix: Option<(crate::states::PublicState, SymbolId)>,
    pending_receiver: Option<StateId>,
    committed: usize,
}

impl RepairContext {
    fn capture(input: &Input<'_, '_, '_>, from: ProbeCursor, depth: usize) -> Self {
        Self {
            from,
            depth,
            width: input.repair_width,
            pending: input.pending,
            pending_literal_prefix: input.pending_literal_prefix,
            pending_receiver: input.pending_receiver,
            committed: input.committed,
        }
    }

    fn restore(self, input: &mut Input<'_, '_, '_>) {
        input.committed = self.committed;
        input.pending = self.pending;
        input.pending_literal_prefix = self.pending_literal_prefix;
        input.pending_receiver = self.pending_receiver;
        input.repair_width = self.width;
    }
}

#[derive(Clone, Copy)]
enum RepairOutcome<T> {
    Proved(T),
    Failed(RepairFailure),
}

#[derive(Clone, Copy)]
enum RepairFailure {
    Rejected,
    Cut,
}

impl RepairFailure {
    fn propagate(self, input: &mut Input<'_, '_, '_>) {
        if matches!(self, Self::Cut) && input.repairing.is_some() {
            input.repair_uncertain = true;
        }
    }
}

impl<T> RepairOutcome<T> {
    fn resolve(self, input: &mut Input<'_, '_, '_>) -> Option<T> {
        match self {
            Self::Proved(result) => Some(result),
            Self::Failed(failure) => {
                failure.propagate(input);
                None
            }
        }
    }
}

/// Isolated proof outcomes. A cut can bypass repeated work and still marks
/// the parent as incomplete. The slot budget includes retained stack storage.
/// The caller clears these answers before recycling scanner snapshot indices.
#[derive(Default)]
pub(super) struct RepairMemo {
    private: ProofMemo<RepairKey, RepairOutcome<deferred::RepairWitness>>,
    joined: ProofMemo<JoinedKey, RepairOutcome<usize>>,
}

impl RepairMemo {
    pub(super) fn clear(&mut self) {
        self.private.clear();
        self.joined.clear();
    }
}

struct ProofMemo<K, V> {
    current: FastMap<K, V>,
    previous: FastMap<K, V>,
    slots: usize,
}

impl<K, V> Default for ProofMemo<K, V> {
    fn default() -> Self {
        Self {
            current: FastMap::default(),
            previous: FastMap::default(),
            slots: 0,
        }
    }
}

impl<K: Eq + std::hash::Hash, V> ProofMemo<K, V> {
    const SLOTS: usize = 16_384;

    fn get(&self, key: &K) -> Option<&V> {
        self.current.get(key).or_else(|| self.previous.get(key))
    }

    fn remember(&mut self, key: K, answer: V, slots: usize) {
        if slots > Self::SLOTS {
            return;
        }
        if self.slots + slots > Self::SLOTS {
            std::mem::swap(&mut self.previous, &mut self.current);
            self.current.clear();
            self.slots = 0;
        }
        if self.current.insert(key, answer).is_none() {
            self.slots += slots;
        }
    }

    fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
        self.slots = 0;
    }
}

impl deferred::Probe for RepairProbe<'_, '_, '_, '_> {
    fn normal_path(&mut self) -> Option<&mut deferred::normal::Path> {
        self.path.as_deref_mut()
    }
    fn admits_resume(&self, state: StateId, symbol: SymbolId) -> bool {
        !self.input.language.table.actions(state, symbol).is_empty()
    }
    fn repair_joined_available(&self, from: ProbeCursor, look: ProbeToken) -> bool {
        self.input.joined_checkpoint(from, look)
    }
    fn repair_joined(
        &mut self,
        states: Vec<(Vec<State>, i64)>,
        from: ProbeCursor,
        look: Option<ProbeToken>,
        displaced_owner: bool,
        usage: deferred::ProofUse,
    ) -> Option<usize> {
        self.input
            .prepare_joined(states, from, look, displaced_owner, usage)
    }
    fn unrecognized_after(&mut self, from: ProbeCursor, plan: &deferred::DecisionPlan) -> bool {
        if self
            .input
            .pending
            .is_none_or(|p| p.after != from || Some(p.token) != self.initial)
        {
            return false;
        }
        plan.rejects_prefix(from, self.input.control, |state, cursor| {
            self.input.decision_boundary(state, cursor)
        }) && !self.input.refused()
    }
    fn repair_available(&self) -> bool {
        self.input.repairing.is_none()
    }
    fn certain(&self) -> bool {
        self.input.repair_certain()
    }
    fn token(&mut self, state: StateId, from: ProbeCursor) -> Option<ProbeToken> {
        self.input.probe_from(state, from)
    }
    fn at_input_end(&self, at: ProbeCursor) -> bool {
        at.pos == self.input.end_byte() && !self.input.refused()
    }
    fn keyword_as_word(&self, lexed_in: StateId, state: StateId, token: Token) -> Option<Token> {
        self.input.keyword_as_word(lexed_in, state, token, None)
    }
    fn extras(
        &mut self,
        state: StateId,
        mut from: ProbeCursor,
        look: ProbeToken,
    ) -> Option<Vec<State>> {
        let language = self.input.language;
        let mut extras = Vec::new();
        for _ in 0..look.extras {
            let entry = self.input.observation(state, from, Phase::Recognize)?;
            let [
                Action::Shift {
                    state: target,
                    extra: true,
                },
            ] = language.table.actions(state, entry.token.symbol)
            else {
                return None;
            };
            let (token, after) = if *target == state {
                (entry.token, entry.after)
            } else {
                let mut summary = None;
                let after = self.input.extra(*target, from, Some(&mut summary))?;
                (summary?, after)
            };
            extras.push(State {
                state,
                symbol: token.symbol,
                extra: true,
                start: token.start,
                end: token.end,
                cost: u32::from(language.grammar_is_visible(token.symbol)),
                has_error: false,
                empty_end: None,
            });
            from = after;
        }
        // Also detects a saturated extra counter or a changed observation.
        let next = self.input.observation(state, from, Phase::Recognize)?;
        (next.token == look.token && next.after == look.after).then_some(extras)
    }
    fn returns_context(&self) -> Option<&[State]> {
        self.returns
    }
    fn context(&self) -> Option<&[State]> {
        self.context
    }
    fn failed_context(&self) -> Option<&[State]> {
        self.failed_context
    }
    fn after_insertion(&self) -> bool {
        self.after_insertion
    }
    fn initial(&self) -> Option<Token> {
        self.initial
    }
    fn repair(
        &mut self,
        states: Option<Vec<State>>,
        prefix: usize,
        from: ProbeCursor,
        look: Option<ProbeToken>,
    ) -> Option<deferred::RepairWitness> {
        let Some(states) = states else {
            self.input.repair_uncertain |= self.input.repairing.is_some();
            return None;
        };
        let context = self.input.repair_context(from)?;
        let key = RepairKey {
            states,
            prefix,
            context,
            look,
        };
        if !self
            .input
            .charge(Phase::Recover, from.pos, key.states.len() + 1)
        {
            return None;
        }
        if let Some(&answer) = self.input.repair_memo.private.get(&key) {
            return answer.resolve(self.input);
        }
        let result = self.input.prove_repair(context, |input| {
            super::super::recovery::rejected(
                input.language,
                input.source,
                key.states.clone(),
                prefix,
                from,
                look,
                input,
            )
        })?;
        let slots = key.states.len().saturating_add(1);
        self.input.repair_memo.private.remember(key, result, slots);
        result.resolve(self.input)
    }
}
