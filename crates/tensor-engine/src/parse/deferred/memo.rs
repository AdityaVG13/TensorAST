//! Allocation-light memo tables of the tree-free recognizer (`recognizer.rs`):
//! interned stack-node ids and per-(state, symbol) parse-table facts. Both are
//! exact caches (a lookup miss recomputes), so they never change a result.

use crate::language::{Language, SymbolId, SymbolRole};
use crate::table::Action;
use std::sync::atomic::{AtomicU8, Ordering};

use super::super::facts::State;

/// Persistent, tree-free recovery geometry. Unlike state-stack ids, these
/// entries are never interned by state alone: equal LR states can hold
/// different spans and public forests. Nested decisions share a head in O(1).
#[derive(Default)]
pub(super) struct Shapes(Vec<(Option<u32>, State)>);

impl Shapes {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
    pub(super) fn push(&mut self, parent: Option<u32>, state: State) -> Option<u32> {
        let id = u32::try_from(self.0.len()).ok()?;
        self.0.push((parent, state));
        Some(id)
    }
    pub(super) fn get(&self, head: Option<u32>) -> Option<(Option<u32>, State)> {
        self.0.get(head? as usize).copied()
    }
    pub(super) fn extend(
        &mut self,
        mut head: Option<u32>,
        entries: &[State],
        control: Option<&dyn crate::control::Control>,
        byte: u32,
    ) -> Option<(Option<u32>, u32)> {
        let mut cost = 0u32;
        for &entry in entries {
            if !super::permit(control, crate::control::Phase::Recognize, byte, 1) {
                return None;
            }
            cost = cost.checked_add(entry.cost)?;
            head = head.and_then(|parent| self.push(Some(parent), entry));
        }
        Some((head, cost))
    }
    /// One grammar entry and the extras above it. Extras below that entry
    /// stay outside the reduction, as in the real builder's boundary law.
    pub(super) fn pop(
        &self,
        head: &mut Option<u32>,
        control: Option<&dyn crate::control::Control>,
        byte: u32,
    ) -> Option<(State, u32, u32)> {
        let (mut extras, mut end) = (0u32, None);
        let mut has_error = false;
        loop {
            let (parent, mut state) = self.get(*head)?;
            if !super::permit(control, crate::control::Phase::Recognize, byte, 1) {
                return None;
            }
            *head = parent;
            has_error |= state.has_error;
            let end = *end.get_or_insert(state.end);
            if !state.extra {
                state.has_error = has_error;
                return Some((state, extras, end));
            }
            extras = extras.checked_add(state.cost)?;
        }
    }
    pub(super) fn snapshot(
        &self,
        mut head: Option<u32>,
        control: Option<&dyn crate::control::Control>,
        byte: u32,
    ) -> Option<Vec<State>> {
        let mut states = Vec::new();
        while let Some((parent, state)) = self.get(head) {
            if !super::permit(control, crate::control::Phase::Recognize, byte, 1) {
                return None;
            }
            states.push(state);
            head = parent;
        }
        states.reverse();
        (!states.is_empty()).then_some(states)
    }
}

// A caller's visible node or a lexical leaf has an exact public-root count.
// An older hidden nonterminal needs its concrete children, not a guessed arity.
pub(super) fn roots(language: &Language, symbol: SymbolId) -> Option<u32> {
    if language.grammar_is_visible(symbol) {
        Some(1)
    } else {
        let role = language.symbol(symbol)?.role;
        (!matches!(role, SymbolRole::NonTerminal | SymbolRole::Auxiliary)).then_some(0)
    }
}

// A hidden rule (not a supertype or repeat helper) may lose its node to the
// reference's unit-reduction elimination: `tc`'s `_expr: choice(id, call)`
// never logs `reduce sym:_expr`, while `source_repeat1` and supertypes do.
// Never for a forced (multi-action cell) reduction: its node survives and is
// compared (`Analysis::hidden`; Swift `a.b` logs `reduce sym:_expression`).
// The reference removes such a reduction only from a state whose every action
// is that one unit reduction (the recovery law `hidden_unit_state`): Swift
// `b.map` logs `reduce sym:_expression` and `_navigable_type_expression`,
// then `select_earlier` keeps the `simple_identifier` target, comparing the
// two hidden nodes, not their children.
pub(super) fn unit_state(language: &Language, state: u32, lhs: SymbolId) -> bool {
    language.table.action_cells(state).all(|(_, actions)| {
        actions.iter().all(|action| match *action {
            Action::Shift { extra: true, .. } => true,
            Action::Reduce {
                production,
                child_count: 1,
            } => language
                .productions
                .get(production as usize)
                .is_some_and(|p| p.lhs == lhs && p.plain_step(0)),
            _ => false,
        })
    })
}

// (parent, state) -> stack node id. Open addressing with generation stamps:
// `clear` is O(1) (a stale stamp reads as an empty slot), and a lookup is one
// multiply and a short probe (the hashed map was 5% of dart perf_10k).
#[derive(Default)]
pub(super) struct Ids {
    slots: Vec<IdSlot>,
    len: usize,
    stamp: u32,
}

#[derive(Clone, Copy)]
struct IdSlot {
    key: u64,
    id: u32,
    stamp: u32,
}

const STALE_ID: IdSlot = IdSlot {
    key: 0,
    id: 0,
    stamp: u32::MAX,
};

impl Ids {
    #[inline]
    fn start(key: u64, mask: usize) -> usize {
        (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as usize & mask
    }
    #[inline]
    pub(super) fn get(&self, key: u64) -> Option<u32> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = Self::start(key, mask);
        loop {
            let slot = self.slots[i];
            if slot.stamp != self.stamp {
                return None;
            }
            if slot.key == key {
                return Some(slot.id);
            }
            i = (i + 1) & mask;
        }
    }
    // `key` is absent (callers `get` first). Load stays at most one half.
    pub(super) fn insert(&mut self, key: u64, id: u32) {
        if (self.len + 1) * 2 > self.slots.len() {
            let cap = (self.slots.len() * 2).max(256);
            let old = std::mem::replace(&mut self.slots, vec![STALE_ID; cap]);
            self.len = 0;
            for slot in old {
                if slot.stamp == self.stamp {
                    self.place(slot.key, slot.id);
                }
            }
        }
        self.place(key, id);
    }
    fn place(&mut self, key: u64, id: u32) {
        let mask = self.slots.len() - 1;
        let mut i = Self::start(key, mask);
        while self.slots[i].stamp == self.stamp {
            i = (i + 1) & mask;
        }
        self.slots[i] = IdSlot {
            key,
            id,
            stamp: self.stamp,
        };
        self.len += 1;
    }
    pub(super) fn clear(&mut self) {
        self.len = 0;
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == u32::MAX {
            self.stamp = 0;
            self.slots.fill(STALE_ID);
        }
    }
}

// Per-(state, symbol) table facts the recognizer asks for on every step: the
// cell's action when it holds exactly one, and gotos. A pure function of the
// language's table, memoized direct-mapped (a collision only recomputes), so
// results are unchanged; the packed-table walk (`PackedTable::value`) was the
// largest self cost of dart perf_10k decisions. Cleared with the decision
// cache, so a thread's next parse (possibly another language) starts empty.
#[derive(Clone, Copy)]
struct Fact {
    state: u32,
    symbol: SymbolId,
    goto: bool,
    stamp: u32,
    value: Option<Action>,
}

const FACTS: usize = 4096;
const STALE_FACT: Fact = Fact {
    state: 0,
    symbol: 0,
    goto: false,
    stamp: u32::MAX,
    value: None,
};

#[derive(Default)]
pub(super) struct Facts {
    cells: Vec<Fact>,
    stamp: u32,
}

impl Facts {
    #[inline]
    pub(super) fn get(
        &mut self,
        state: u32,
        symbol: SymbolId,
        goto: bool,
        compute: impl FnOnce() -> Option<Action>,
    ) -> Option<Action> {
        if self.cells.is_empty() {
            self.cells = vec![STALE_FACT; FACTS];
        }
        let key = (u64::from(state) << 17) | (u64::from(symbol) << 1) | u64::from(goto);
        // FACTS = 2^12: the top twelve bits of the product.
        let index = (key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 52) as usize;
        let cell = &mut self.cells[index];
        if cell.stamp == self.stamp
            && cell.state == state
            && cell.symbol == symbol
            && cell.goto == goto
        {
            return cell.value;
        }
        let value = compute();
        *cell = Fact {
            state,
            symbol,
            goto,
            stamp: self.stamp,
            value,
        };
        value
    }
    pub(super) fn clear(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == u32::MAX {
            self.stamp = 0;
            self.cells.fill(STALE_FACT);
        }
    }
}

const ELIMINABLE: u8 = 1;
const AUXILIARY: u8 = 2;
const UNIT_NO: u8 = 1;
const UNIT_YES: u8 = 2;

// Per-language recognizer facts (`crate::derived::Derived`: shared by every
// parse of the language, exact): the symbol roles the reduction law reads on
// every reduce and each state's hidden-unit verdict, filled per state on first
// use (both were per-parse hash/row lookups inside dart perf_10k decisions).
// The verdict is keyed by state alone, as the per-parse map it replaces was:
// it is asked only for an uncontested reduction from the state's own cell, so
// a state whose actions are all unit reductions of one lhs is asked with it.
pub(crate) struct Static {
    symbols: Box<[u8]>,
    units: Box<[AtomicU8]>,
}

impl Static {
    pub(super) fn new(language: &Language) -> Self {
        let symbols = language
            .symbols
            .iter()
            .map(|s| {
                let eliminable = s.role == SymbolRole::NonTerminal && !s.visible && !s.supertype;
                (u8::from(eliminable) * ELIMINABLE)
                    | (u8::from(s.role == SymbolRole::Auxiliary) * AUXILIARY)
            })
            .collect();
        let units = (0..language.table.state_count())
            .map(|_| AtomicU8::new(0))
            .collect();
        Self { symbols, units }
    }
    #[inline]
    pub(super) fn eliminable(&self, symbol: SymbolId) -> bool {
        self.symbols
            .get(usize::from(symbol))
            .is_some_and(|b| b & ELIMINABLE != 0)
    }
    #[inline]
    pub(super) fn auxiliary(&self, symbol: SymbolId) -> bool {
        self.symbols
            .get(usize::from(symbol))
            .is_some_and(|b| b & AUXILIARY != 0)
    }
    #[inline]
    pub(super) fn unit(&self, state: u32, compute: impl FnOnce() -> bool) -> bool {
        let Some(cell) = self.units.get(state as usize) else {
            return compute();
        };
        match cell.load(Ordering::Relaxed) {
            UNIT_NO => false,
            UNIT_YES => true,
            _ => {
                let unit = compute();
                cell.store(if unit { UNIT_YES } else { UNIT_NO }, Ordering::Relaxed);
                unit
            }
        }
    }
}
