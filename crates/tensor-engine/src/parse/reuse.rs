//! Bounded recognition reuse after real source edits.
//!
//! [`parse_with_old_tree`](super::parse_with_old_tree) reuses proven-unchanged
//! subtrees instead of recognizing them again. Language-wide gates are only
//! what a tree cannot witness: exact language file identity, default parser
//! entry and windows, no recovery anywhere in the old tree, eligible
//! scanner source dependencies, and no extra-entry frames. Everything else is a per-unit fact: edit marks,
//! public-view reproducibility (supertype ancestry, inherited fields, search
//! fences, lookup fields), deterministic interior actions, first/last token
//! and continuation re-lex. Anything unproven falls back to genuine
//! recognition, so the result always equals a fresh parse.
//!
//! The mechanism is intentionally narrow: an old subtree is copied verbatim
//! into the new builder when the driver reaches its start with the recorded
//! entry state, then parsing continues genuinely. No GLR, no backtracking, no
//! per-language code, no frozen recognizer.
//!
//! Safety invariant. The driver is a deterministic function of (stack, token
//! stream) except at deferred cells, whose outcome also reads the caller
//! stack and later tokens. A unit therefore reproduces iff (1) its bytes are
//! unmarked, (2) the live driver shows its recorded entry state and would
//! lex exactly its first token, (3) every action it took was keyed by a
//! non-deferred cell, (4) the lookahead that completed it is the same live
//! token from both the fresh and the forged state and lies outside every
//! edit, and (5) the public copy re-derives every side table, including the
//! per-node edit facts. Those facts read raw child order, so the copy must
//! place the same visible children at the same offsets with the same previous
//! raw sibling end. A hidden leaf would break both, and it cannot be inside a
//! unit: `reproducible_nodes` fences the nearest public parent of every hidden
//! leaf, and `kept` propagates that verdict upward. A hidden nonterminal is
//! harmless: either its subtree ends in a hidden leaf (fenced) or its end is
//! its last visible descendant's end, which the copy also shows. Zero-width
//! leaves are excluded by `det`.

use super::actions;
use super::builder::{Builder, Edge};
use super::deferred::ProbeCursor;
use super::input::{Input, permit};
use super::provenance::PendingLookahead;
use crate::control::{Control, Phase, checkpoint, sort_charged};
use crate::language::{ChildInfo, END, Language, SymbolId};
use crate::lexer::Token;
use crate::table::{Action, StateId};
use crate::tree::{NodeRef, Range, Tree};

use std::collections::HashMap;

/// Bounded proof of skipped recognition work for one incremental parse.
///
/// `reused` holds the new-source spans whose interior recognition was
/// genuinely skipped, in driver order. The counters report the work the
/// driver actually performed; a full reparse performs strictly more of both
/// on any input where reuse triggers.
#[derive(Clone, Debug, Default)]
pub struct ReuseTrace {
    /// New-source spans whose interior recognition was skipped, in order.
    pub reused: Vec<(u32, u32)>,
    /// Driver iterations performed (shift/reduce/accept steps).
    pub recognized_steps: u64,
    /// Lexer probes issued from the driver loop.
    pub lex_probes: u64,
}

/// One old subtree eligible for verbatim reuse.
pub(super) struct Unit<'t, 'l> {
    /// The old subtree; spans are already in new-source coordinates.
    pub(super) node: NodeRef<'t, 'l>,
    first: NodeRef<'t, 'l>,
    last: NodeRef<'t, 'l>,
    pub(super) start: u32,
    pub(super) end: u32,
    /// Recorded stack top the driver must show at `start`.
    pub(super) entry: StateId,
    /// Recorded stack top the driver holds after the forge.
    pub(super) exit: StateId,
    pub(super) extra: bool,
}

impl Unit<'_, '_> {
    pub(super) fn completion(&self) -> Option<crate::states::PublicState> {
        let origin = self.node.public_node_states().completion;
        (origin != crate::states::PublicState::INVALID).then_some(origin)
    }
}

/// Candidates, sorted by start, in driver order. Boundary lex happens at
/// take time on the driver's input so unused units never spend caller fuel.
pub(super) struct ReusePlan<'t, 'l> {
    pub(super) units: Vec<Unit<'t, 'l>>,
    cursor: usize,
    seam: Vec<(u32, u32)>,
    source_len: u32,
    language: &'t Language,
    /// Terminals that key a deferred cell in some state.
    deferred: &'t [bool],
    scanner: Option<(&'t crate::scan::reuse::Checkpoints, u32)>,
}

impl ReusePlan<'_, '_> {
    /// Index of the largest unit starting at `pos` whose recorded entry
    /// matches the genuine driver state, if any. Positions only advance, so
    /// units before `pos` are never revisited. A miss at `pos` leaves those
    /// units eligible: reduce keeps the byte and only then shows the recorded
    /// entry state.
    fn take_at(
        &mut self,
        pos: u32,
        state: StateId,
        control: Option<&dyn Control>,
    ) -> Option<usize> {
        while self.cursor < self.units.len() && self.units[self.cursor].start < pos {
            if !permit(control, Phase::Reconcile, pos, 1) {
                return None;
            }
            self.cursor += 1;
        }
        let mut best: Option<usize> = None;
        let mut index = self.cursor;
        while index < self.units.len() && self.units[index].start == pos {
            if !permit(control, Phase::Reconcile, pos, 1) {
                return None;
            }
            if self.units[index].entry == state
                && best.is_none_or(|kept| self.units[index].end > self.units[kept].end)
            {
                best = Some(index);
            }
            index += 1;
        }
        if let Some(taken) = best {
            self.cursor = taken + 1;
            Some(taken)
        } else {
            None
        }
    }

    /// Next unit at `pos` whose entry matches and whose boundary tokens still
    /// hold on the live input. Scanner proofs use detached observations.
    /// A branch records its reducing caller, while a leaf records the
    /// acquisition of its lookahead before any reductions at that byte.
    pub(super) fn take_verified(
        &mut self,
        pos: u32,
        state: StateId,
        public_state: crate::states::PublicState,
        observed: &PendingLookahead,
        input: &mut Input<'_, '_, '_>,
    ) -> Option<(usize, Option<ProbeCursor>)> {
        let lookahead_origin = observed.origin.unwrap_or(public_state);
        loop {
            let index = self.take_at(pos, state, input.control())?;
            let unit = &self.units[index];
            if self.language.public_states.is_empty()
                || (unit.first.public_node_states().entry == lookahead_origin
                    && (unit.node.child_count() == 0
                        || (unit.completion().is_some()
                            && unit.node.public_node_states().entry == public_state)))
            {
                if let Some((history, floor)) = self.scanner {
                    if let Some(exit) = self.proves_scanner(unit, state, input, history, floor) {
                        return Some((index, Some(exit)));
                    }
                } else if self.proves(
                    unit,
                    pos,
                    state,
                    observed.token.map(|(token, _)| token),
                    input,
                ) {
                    return Some((index, None));
                }
            }
            if input.refused() {
                return None;
            }
            if self.scanner.is_none() {
                input.reset();
            }
        }
    }

    pub(super) fn commit_scanner(
        &self,
        unit: &Unit<'_, '_>,
        exit: Option<ProbeCursor>,
        input: &mut Input<'_, '_, '_>,
    ) -> Option<()> {
        if let Some(exit) = exit {
            let (history, _) = self.scanner?;
            input.commit_reuse(history, unit.start, exit)?;
        }
        Some(())
    }

    fn proves_scanner(
        &self,
        unit: &Unit<'_, '_>,
        state: StateId,
        input: &mut Input<'_, '_, '_>,
        history: &crate::scan::reuse::Checkpoints,
        floor: u32,
    ) -> Option<ProbeCursor> {
        if unit.start < floor || !input.reuse_ready() {
            return None;
        }
        let first = unit.first;
        let last = unit.last;
        let live = input.recovery_start(unit.start);
        if !input.scanner_matches(live, history.before(unit.start)?) {
            return None;
        }
        let (start, token, after) = if let Some(pending) = input.reuse_pending() {
            pending
        } else {
            let (token, after) = input.observe_at(state, live, Phase::Reconcile)?;
            (live, token, after)
        };
        // A held observation may have started in the separator on the
        // previous line. It was acquired on the actual source and must have
        // the very same scanner effect as the first retained token.
        if start.snapshot != live.snapshot
            || !spells(token, first)
            || !input.scanner_matches(after, history.after(first.end_byte())?)
        {
            return None;
        }
        let (last_token, exit) = if first.index() == last.index() {
            (token, after)
        } else {
            let cursor =
                input.reuse_snapshot(last.start_byte(), history.before(last.start_byte())?)?;
            input.observe_at(last.execution_parse_state(), cursor, Phase::Reconcile)?
        };
        if !spells(last_token, last)
            || exit.pos != unit.end
            || !input.scanner_matches(exit, history.after(unit.end)?)
        {
            return None;
        }
        let fresh = last.execution_next_parse_state();
        let a = input.observe_at(fresh, exit, Phase::Reconcile);
        let b = if unit.exit == fresh {
            a
        } else {
            input.observe_at(unit.exit, exit, Phase::Reconcile)
        };
        if input.refused() || a != b {
            return None;
        }
        if a.is_none() && unit.end < self.source_len {
            return None;
        }
        let next = a.map_or(END, |(token, _)| token.symbol);
        if self_extra(self.language, fresh, next) || self_extra(self.language, unit.exit, next) {
            return None;
        }
        (unit.node.child_count() == 0 || !self.deferred(next)).then_some(exit)
    }

    pub(super) fn advance_public(
        &self,
        unit: &Unit<'_, '_>,
        caller: crate::states::PublicState,
    ) -> crate::states::PublicState {
        self.language
            .public_states
            .transition(caller, unit.node.grammar_id())
    }

    fn deferred(&self, symbol: SymbolId) -> bool {
        self.deferred
            .get(usize::from(symbol))
            .copied()
            .unwrap_or(true)
    }

    /// Re-lex the unit's boundary tokens on the live input.
    ///
    /// First token: the fresh parse acts on the token it lexed before any
    /// reduction at this byte (the pending lookahead), or lexes now in the
    /// shown state; it must spell the unit's first leaf. Last token: it must
    /// re-lex identically, so its lexer never read edited bytes. Continuation:
    /// a fresh parse lexes the token after the unit in the state after the
    /// last leaf, a forged parse in the unit's exit state; both must yield
    /// the same token outside every edit. Self-target extras between are
    /// followed to the real lookahead. A branch unit's closing reductions ran
    /// in states the public tree does not record, so that lookahead must key
    /// no deferred cell anywhere (END at end of input).
    fn proves(
        &self,
        unit: &Unit<'_, '_>,
        pos: u32,
        state: StateId,
        held: Option<Token>,
        input: &mut Input<'_, '_, '_>,
    ) -> bool {
        let (first, last) = (unit.first, unit.last);
        let lookahead = held.or_else(|| input.current(state, pos));
        if !lookahead.is_some_and(|token| spells(token, first)) {
            return false;
        }
        // A single deterministic shift is the whole proof for a leaf. Its
        // successor still reads the actual continuation, even across an edit.
        if unit.node.child_count() == 0 {
            return matches!(
                actions::action(self.language, state, first.grammar_id()),
                Some(Action::Shift { state: target, extra }) if target == unit.exit && extra == unit.extra
            );
        }
        if first.index() != last.index()
            && !input.peek().is_some_and(|token| spells(token, last))
            && !input
                .current(last.execution_parse_state(), last.start_byte())
                .is_some_and(|token| spells(token, last))
        {
            return false;
        }
        let end = unit.end;
        if end >= self.source_len {
            return !self.deferred(END);
        }
        let (fresh, forged) = (last.execution_next_parse_state(), unit.exit);
        let mut at = end;
        // Bounded: each extra consumes bytes; a long run of extras is simply
        // left to genuine recognition.
        for _ in 0..64 {
            let a = input.current(fresh, at);
            let b = if forged == fresh {
                a
            } else {
                input.current(forged, at)
            };
            let token = match (a, b) {
                (None, None) => return !self.deferred(END),
                (Some(a), Some(b))
                    if a.symbol == b.symbol && a.start == b.start && a.end == b.end =>
                {
                    a
                }
                _ => return false,
            };
            for &(start, seam_end) in &self.seam {
                if !input.charge(Phase::Reconcile, token.start, 1)
                    || token.start < seam_end && token.end > start
                {
                    return false;
                }
            }
            let extra = self_extra(self.language, fresh, token.symbol);
            if extra != self_extra(self.language, forged, token.symbol) {
                return false;
            }
            if !extra {
                return !self.deferred(token.symbol);
            }
            if token.end <= token.start {
                return false;
            }
            at = token.end;
        }
        false
    }
}

/// The default full-source window a fresh parse carries.
const FULL: Range = Range {
    start_byte: 0,
    end_byte: u32::MAX,
    start_point: (0, 0),
    end_point: (u32::MAX, u32::MAX),
};

/// Prove a bounded reuse plan, or return `None` for a full reparse.
///
/// The caller contract is the same as the classic incremental one: the old
/// tree was produced from related source and `edit` was applied for the new
/// source, so spans without change marks still describe identical bytes.
/// Every other property is verified here, never trusted.
pub(super) fn build_plan<'t, 'l>(
    language: &'t Language,
    source: &[u8],
    old: &'t Tree<'l>,
    control: Option<&dyn Control>,
) -> Option<ReusePlan<'t, 'l>> {
    // A controlled call must not hide an unmetered whole-grammar hash to
    // accept an old tree held by a different language owner.
    if !std::ptr::eq(old.language(), language)
        && (control.is_some() || old.language().prepared_identity() != language.prepared_identity())
    {
        return None;
    }
    // Every unit is a span of canonical UTF-8 bytes, compared against the live
    // lexer. A tree published from a non-UTF-8 encoding or a malformed unit
    // stores original-encoding coordinates instead, so its spans describe a
    // different space and cannot certify a region of this source.
    if !old.coordinates_are_canonical() {
        return None;
    }
    let included = old.included_ranges();
    if included.len() != 1 || included[0] != FULL {
        return None;
    }
    if old.root().has_error() {
        return None;
    }
    let scanner = if language.scanner.is_empty() {
        None
    } else {
        let history = old.scanner_checkpoints()?;
        Some((history, history.unchanged_lines(source, control)?))
    };
    let at = old.root().start_byte();
    if !checkpoint(control, Phase::Reconcile, at) {
        return None;
    }
    let cache = &language.derived.1;
    let (frames, deferred) = if let Some(facts) = cache.get() {
        facts
    } else {
        // Only complete facts are cached. Do the interruptible walk outside
        // OnceLock so another invocation never waits for the table sweep.
        let facts = table_facts(language, control, at)?;
        cache.get_or_init(|| facts)
    };
    if *frames {
        return None;
    }
    let mut flagged = Vec::new();
    let units = certify_units(old, language, deferred, &mut flagged, control)?;
    if flagged.is_empty() || units.is_empty() {
        // No applied edit is proven: an identical-input reparse must not
        // claim reuse, and an unedited old tree cannot delimit a seam.
        return None;
    }
    // After sorting by decreasing start, a distinct earlier span is
    // contained iff its end (or the minimum earlier end) is <= this end.
    if !sort_charged(
        &mut flagged,
        |&(start, end)| (std::cmp::Reverse(start), end),
        control,
        Phase::Reconcile,
        at,
    ) {
        return None;
    }
    let mut seam = Vec::new();
    let mut prior = None;
    let mut earliest_end = None;
    let mut keep = false;
    for (start, end) in flagged {
        if !permit(control, Phase::Reconcile, start, 1) {
            return None;
        }
        if prior != Some((start, end)) {
            keep = earliest_end.is_none_or(|earliest| end < earliest);
            if keep {
                earliest_end = Some(end);
            }
            prior = Some((start, end));
        }
        if keep {
            seam.push((start, end));
        }
    }
    if !permit(control, Phase::Reconcile, at, seam.len()) {
        return None;
    }
    seam.reverse();
    let source_len = u32::try_from(source.len()).unwrap_or(u32::MAX);
    Some(ReusePlan {
        units,
        cursor: 0,
        seam,
        source_len,
        language,
        deferred,
        scanner,
    })
}

/// One table sweep: whether any action opens an extra-entry frame, and which
/// terminals key a deferred cell in some state.
///
/// A self-target extra shift is a consuming lexical extra: interior copies
/// are drained by their own completion, so they need no gate. A non-self
/// target opens an entry frame whose stack segment a verbatim copy cannot
/// reproduce. Hidden symbols shifted as extras are likewise unprovable from
/// the public tree.
fn table_facts(
    language: &Language,
    control: Option<&dyn Control>,
    at: u32,
) -> Option<(bool, Vec<bool>)> {
    if !permit(control, Phase::Reconcile, at, language.symbols.len()) {
        return None;
    }
    let mut deferred = vec![false; language.symbols.len()];
    // Accessor, not `states[..].actions`: loaded tables keep rows packed.
    for index in 0..language.table.state_count() {
        if !permit(control, Phase::Reconcile, at, 1) {
            return None;
        }
        let here = u32::try_from(index).unwrap_or(u32::MAX);
        for (symbol, actions) in language.table.action_cells(here) {
            if !permit(control, Phase::Reconcile, at, 1) {
                return None;
            }
            for action in actions {
                if !permit(control, Phase::Reconcile, at, 1) {
                    return None;
                }
                match *action {
                    Action::Shift { state, extra: true }
                        if state != here || !language.is_visible(symbol) =>
                    {
                        return Some((true, deferred));
                    }
                    Action::Deferred { .. } => {
                        if let Some(slot) = deferred.get_mut(usize::from(symbol)) {
                            *slot = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    Some((false, deferred))
}

/// Whether `symbol` is consumed in `state` as a self-target lexical extra.
fn self_extra(language: &Language, state: StateId, symbol: SymbolId) -> bool {
    matches!(
        actions::action(language, state, symbol),
        Some(Action::Shift { state: target, extra: true }) if target == state
    )
}

fn deferred_cell(language: &Language, state: StateId, symbol: SymbolId) -> bool {
    matches!(
        actions::action(language, state, symbol),
        Some(Action::Deferred { .. })
    )
}

struct UnitProof<'t, 'l> {
    node: NodeRef<'t, 'l>,
    first: NodeRef<'t, 'l>,
    last: Option<NodeRef<'t, 'l>>,
    next_child: u32,
    units_before: usize,
    clean: bool,
    kept: bool,
    deterministic: bool,
}

/// Certify maximal units in source order, one visit per public node. A proved
/// parent replaces its already-certified descendants.
fn certify_units<'t, 'l>(
    old: &'t Tree<'l>,
    language: &Language,
    deferred: &[bool],
    flagged: &mut Vec<(u32, u32)>,
    control: Option<&dyn Control>,
) -> Option<Vec<Unit<'t, 'l>>> {
    let reproducible = if old.has_reuse_side_tables() {
        Some(old.reproducible_nodes(control)?)
    } else {
        None
    };
    let mut enter = |node: NodeRef<'t, 'l>, units_before| {
        if !permit(control, Phase::Reconcile, node.start_byte(), 1) {
            return None;
        }
        let clean = !node.has_changes();
        if !clean {
            flagged.push((node.start_byte(), node.end_byte()));
        }
        let kept = reproducible
            .as_ref()
            .is_none_or(|facts| facts[node.index() as usize])
            && (node.grammar_id() != node.symbol() || language.is_visible(node.symbol()));
        Some(UnitProof {
            node,
            first: node,
            last: None,
            next_child: 0,
            units_before,
            clean,
            kept,
            deterministic: true,
        })
    };
    let mut units = Vec::new();
    let mut stack = vec![enter(old.root(), 0)?];
    while let Some(active) = stack.last_mut() {
        if active.next_child < active.node.child_count() {
            let child = active.node.child(active.next_child)?;
            active.next_child += 1;
            stack.push(enter(child, units.len())?);
            continue;
        }
        let mut proof = stack.pop()?;
        let node = proof.node;
        if proof.last.is_none() {
            // A zero-width leaf stands for a reduction with unrecorded lookahead.
            proof.deterministic = node.start_byte() < node.end_byte()
                && !deferred_cell(language, node.execution_parse_state(), node.grammar_id());
        }
        let last = proof.last.unwrap_or(node);
        if proof.clean
            && proof.kept
            && proof.deterministic
            && node.start_byte() < node.end_byte()
            && !proof.first.is_extra()
        {
            units.truncate(proof.units_before);
            units.push(Unit {
                node,
                first: proof.first,
                last,
                start: node.start_byte(),
                end: node.end_byte(),
                entry: node.execution_parse_state(),
                exit: node.execution_next_parse_state(),
                extra: node.is_extra(),
            });
        }
        if let Some(parent) = stack.last_mut() {
            parent.clean &= proof.clean;
            // Without side tables, any direct child field would add a lookup entry.
            parent.kept &=
                proof.kept && (reproducible.is_some() || node.field_id() == 0 || node.is_extra());
            parent.deterministic &= proof.deterministic;
            if let Some(before) = parent.last {
                // Different states between adjacent leaves imply unrecorded
                // reductions. Their lookahead must key no deferred cell.
                let first = proof.first;
                parent.deterministic &= first.execution_parse_state()
                    == before.execution_next_parse_state()
                    || !deferred
                        .get(usize::from(first.grammar_id()))
                        .copied()
                        .unwrap_or(true);
            } else {
                parent.first = proof.first;
            }
            parent.last = Some(last);
        }
    }
    Some(units)
}

fn spells(token: Token, leaf: NodeRef<'_, '_>) -> bool {
    token.symbol == leaf.grammar_id()
        && token.start == leaf.start_byte()
        && token.end == leaf.end_byte()
}

/// Copy one verified unit verbatim into the new builder, bottom-up over an
/// explicit preorder list so arbitrarily deep subtrees never recurse.
///
/// Fuel is one unit per copied edge: every non-root node is exactly one
/// edge of its parent, and pushing the unit root is the driver step that
/// took it, as pushing a shifted leaf is. Copying never re-charges the
/// recognition (lex, shift and reduce steps) it replaces; a unit is cheaper
/// than recognizing it again exactly when it holds interior structure.
pub(super) fn forge_into(
    builder: &mut Builder,
    unit: &Unit<'_, '_>,
    control: Option<&dyn Control>,
) -> Option<u32> {
    let mut order = Vec::new();
    let mut stack = vec![unit.node];
    while let Some(node) = stack.pop() {
        order.push(node);
        for child in node.children() {
            if !permit(control, Phase::Recognize, child.start_byte(), 1) {
                return None;
            }
            stack.push(child);
        }
    }
    let root = unit.node.index();
    let mut ids: HashMap<u32, u32> = HashMap::with_capacity(order.len());
    for node in order.iter().rev() {
        // Gated inputs carry no error, missing or change marks; the only
        // public flag a verbatim copy can carry is the extra bit.
        let extra = node.is_extra();
        let id = if node.child_count() == 0 {
            builder.leaf(node.grammar_id(), node.start_byte(), node.end_byte(), extra)
        } else {
            let mut edges = Vec::with_capacity(node.child_count() as usize);
            for index in 0..node.child_count() {
                let child = node.child(index)?;
                let &child_id = ids.get(&child.index())?;
                let alias = (child.grammar_id() != child.symbol()).then(|| child.symbol());
                edges.push(Edge {
                    node: child_id,
                    info: ChildInfo {
                        alias,
                        field: child.field_id(),
                    },
                });
            }
            // Each child edge was charged when its node was copied above.
            let id = builder.branch_with_control(
                node.grammar_id(),
                node.start_byte(),
                node.end_byte(),
                edges.into_iter(),
                None,
            )?;
            if extra {
                builder.mark_extra(id);
            }
            id
        };
        builder.states(
            id,
            node.execution_parse_state(),
            node.execution_next_parse_state(),
        );
        builder.copy_public_states(id, node.public_node_states());
        builder.retain_identity(id, *node, node.index() != root);
        ids.insert(node.index(), id);
    }
    ids.get(&root).copied()
}
