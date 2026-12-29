//! Shared state, stack interner, and candidate/work-frame model for
//! tree-free deferred recognizers.

use super::super::memo::{Facts, Ids, Shapes};
use super::super::version_law::Slot;
use super::super::{ProbeCursor, ProbeToken, RepairWitness, permit};
use crate::control::{Control, Phase};
use crate::fasthash::FastMap as HashMap;
use crate::language::{END, Language, SymbolId};
use crate::lexer::Token;
use crate::parse::facts::State;
use crate::table::{Action, StateId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum HandlePrefix {
    Inline {
        len: u8,
        items: [Option<SymbolId>; 4],
    },
    Heap(Box<[Option<SymbolId>]>),
}

impl HandlePrefix {
    pub(super) fn empty() -> Self {
        Self::Inline {
            len: 0,
            items: [None; 4],
        }
    }

    pub(super) fn single(item: Option<SymbolId>) -> Self {
        Self::Inline {
            len: 1,
            items: [item, None, None, None],
        }
    }

    pub(super) fn from_exact_iter(iter: impl ExactSizeIterator<Item = Option<SymbolId>>) -> Self {
        let len = iter.len();
        if len <= 4 {
            let mut items = [None; 4];
            for (slot, item) in items.iter_mut().zip(iter) {
                *slot = item;
            }
            #[allow(clippy::cast_possible_truncation)]
            Self::Inline {
                len: len as u8,
                items,
            }
        } else {
            Self::Heap(iter.collect())
        }
    }

    #[inline]
    pub(super) fn as_slice(&self) -> &[Option<SymbolId>] {
        match self {
            Self::Inline { len, items } => &items[..usize::from(*len)],
            Self::Heap(boxed) => boxed,
        }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        self.as_slice().len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecHandle {
    pub(super) symbol: SymbolId,
    pub(super) children: u16,
    pub(super) prefix: HandlePrefix,
    #[allow(clippy::option_option)]
    pub(super) spine: Option<Option<SymbolId>>,
}

#[allow(clippy::many_single_char_names)]
pub(super) fn compare_rec_handles<'a>(
    a: impl Iterator<Item = &'a RecHandle>,
    b: impl Iterator<Item = &'a RecHandle>,
) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (mut a, mut b) = (a.peekable(), b.peekable());
    loop {
        let (x, y) = (a.next()?, b.next()?);
        if x.symbol != y.symbol {
            return Some(x.symbol.cmp(&y.symbol));
        }
        if x.children != y.children {
            return Some(x.children.cmp(&y.children));
        }
        let xs = a.peek().map(|h| Some(h.symbol)).or(x.spine);
        let ys = b.peek().map(|h| Some(h.symbol)).or(y.spine);
        let xp = x.prefix.as_slice();
        let yp = y.prefix.as_slice();
        let common = xp.len().min(yp.len());
        let (left, right) = match xp.len().cmp(&yp.len()) {
            Ordering::Less => (xs, yp.get(common).copied()),
            Ordering::Greater => (xp.get(common).copied(), ys),
            Ordering::Equal if a.peek().is_some() && b.peek().is_some() => continue,
            Ordering::Equal => (xs, ys),
        };
        return match (left.flatten(), right.flatten()) {
            (Some(l), Some(r)) if l != r => Some(l.cmp(&r)),
            _ => None,
        };
    }
}

pub(super) fn same_rec_meeting<'a>(
    a: impl Iterator<Item = &'a RecHandle>,
    b: impl Iterator<Item = &'a RecHandle>,
) -> bool {
    a.zip(b)
        .find(|(x, y)| x != y)
        .is_some_and(|(x, y)| x.symbol == y.symbol && x.children == y.children)
}

pub(super) const EMPTY: u32 = u32::MAX;
const SPARE_LIMIT: usize = 256;
const CHAINED: u8 = 8;
const SUFFIXES_PER_KEY: usize = 16;

pub(super) const PENDING: Outcome = Outcome {
    rejected: false,
    shared_fork: false,
    return_end: None,
    result: None,
    floor: 0,
};

// Buffers of a finished candidate kept for reuse across readings to avoid
// repeated heap churn per decision round.
#[derive(Default)]
pub(super) struct Spare {
    pub(super) choices: Vec<Choice>,
    pub(super) forks: Vec<Scope>,
    pub(super) slot: Vec<Slot>,
    pub(super) walk: Vec<u32>,
    pub(super) last: Vec<u32>,
    pub(super) made: Vec<Option<(SymbolId, u16)>>,
    pub(super) made_last: Vec<Option<(SymbolId, u16)>>,
    pub(super) order: Vec<RecHandle>,
    pub(super) marks: Vec<Mark>,
    pub(super) covers: Vec<((u32, ProbeCursor), Cover)>,
}

#[derive(Clone, Copy)]
pub(super) struct StackNode {
    pub(super) parent: u32,
    pub(super) state: u32,
    pub(super) depth: usize,
    // First `CHAINED` children as an intrusive sibling list (`EMPTY` terminated),
    // with overflow in `Cache::ids`.
    first: u32,
    next: u32,
    children: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) decision: u32,
    pub(super) cursor: ProbeCursor,
    pub(super) caller: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Held {
    pub(super) symbol: SymbolId,
    pub(super) lexed_in: StateId,
    pub(super) after: ProbeCursor,
    pub(super) before: Option<ProbeCursor>,
    // Extra tokens between `before` and the token (`Mark::extras`).
    pub(super) extras: u16,
    pub(super) token: Option<Token>,
}

#[derive(Clone, Copy)]
pub(super) struct Cover {
    pub(super) end: ProbeCursor,
    pub(super) symbol: SymbolId,
    pub(super) look: Option<Held>,
    pub(super) score: i64,
    pub(super) roots: Option<u32>,
    pub(super) shape: Option<State>,
    // Shallowest stack depth the covered walk (and its reading before it) read.
    pub(super) floor: usize,
    // Reference node the cover leaves on top (`Candidate::node`).
    pub(super) node: Option<(SymbolId, u16)>,
    // Extras before the covered node's first token (`Mark::extras`).
    pub(super) lead: u16,
}

// Decision outcome and the shallowest caller-stack depth its exploration read
// (reach law). Floor 0 means pending or that the whole stack mattered.
#[derive(Clone, Copy)]
pub(super) struct Outcome {
    pub(super) rejected: bool,
    pub(super) shared_fork: bool,
    pub(super) return_end: Option<u32>,
    pub(super) result: Option<(Action, bool)>,
    pub(super) floor: usize,
}

// Outcome valid for every caller stack whose top states are `states` (head first).
#[derive(Clone, Copy)]
pub(super) struct Suffix {
    pub(super) rejected: bool,
    pub(super) return_end: Option<u32>,
    pub(super) start: u32,
    pub(super) len: u32,
    pub(super) result: Option<(Action, bool)>,
    pub(super) next: u32,
}

#[derive(Default)]
pub(in crate::parse::deferred) struct Cache {
    pub(super) nodes: Vec<StackNode>,
    pub(super) ids: Ids,
    pub(super) outcomes: HashMap<(Key, bool), Outcome>,
    pub(super) cohort: HashMap<(Key, u32, i64, Vec<State>), Action>,
    // Reach-bounded outcomes by (decision, cursor, geometry): the reach law.
    // Stored as intrusive linked lists `(head, tail, count)` into `suffix_entries`
    // and flat `suffix_states` to avoid per-key Vec and per-suffix Box allocs.
    pub(super) suffix_heads: HashMap<(u32, ProbeCursor, bool), (u32, u32, u8)>,
    pub(super) suffix_entries: Vec<Suffix>,
    pub(super) suffix_states: Vec<u32>,
    pub(super) covers: HashMap<(u32, ProbeCursor), Cover>,
    // Last interned caller stack, bottom first, with each entry's node.
    pub(super) trail: Vec<(u32, u32)>,
    pub(super) facts: Facts,
    pub(super) shapes: Shapes,
    // Emptied buffers/lists retained across `clear`.
    pub(super) spares: Vec<Spare>,
    pub(super) lists: Vec<Vec<Candidate>>,
    pub(super) work_stack: Vec<Work>,
}

impl Cache {
    pub(in crate::parse::deferred) fn clear(&mut self) {
        self.nodes.clear();
        self.ids.clear();
        self.outcomes.clear();
        self.cohort.clear();
        self.suffix_heads.clear();
        self.suffix_entries.clear();
        self.suffix_states.clear();
        self.covers.clear();
        self.trail.clear();
        self.facts.clear();
        self.shapes.clear();
    }

    pub(super) fn single(
        &mut self,
        language: &Language,
        state: u32,
        symbol: SymbolId,
    ) -> Option<Action> {
        self.facts.get(state, symbol, false, || {
            match language.table.actions(state, symbol) {
                [action] => Some(*action),
                _ => None,
            }
        })
    }

    pub(super) fn goto(
        &mut self,
        language: &Language,
        state: u32,
        symbol: SymbolId,
    ) -> Option<StateId> {
        let target = self.facts.get(state, symbol, true, || {
            language
                .table
                .goto(state, symbol)
                .map(|state| Action::Shift {
                    state,
                    extra: false,
                })
        });
        match target {
            Some(Action::Shift { state, .. }) => Some(state),
            _ => None,
        }
    }

    pub(super) fn recycle(&mut self, candidate: Candidate) {
        if self.spares.len() < SPARE_LIMIT {
            self.spares.push(candidate.recycle());
        }
    }

    pub(super) fn recycle_list(&mut self, mut candidates: Vec<Candidate>) {
        for candidate in candidates.drain(..) {
            self.recycle(candidate);
        }
        if self.lists.len() < SPARE_LIMIT {
            self.lists.push(candidates);
        }
    }

    // Interns (parent, state): equal arguments yield one id until `clear`.
    pub(super) fn push(&mut self, parent: u32, state: u32) -> Option<u32> {
        let (chained, depth) = match self.nodes.get(parent as usize) {
            Some(node) => {
                let mut child = node.first;
                while let Some(c) = self.nodes.get(child as usize) {
                    if c.state == state {
                        return Some(child);
                    }
                    child = c.next;
                }
                (node.children < CHAINED, node.depth + 1)
            }
            None => (false, 1),
        };
        let key = (u64::from(parent) << 32) | u64::from(state);
        if !chained && let Some(id) = self.ids.get(key) {
            return Some(id);
        }
        let id = u32::try_from(self.nodes.len())
            .ok()
            .filter(|id| *id != EMPTY)?;
        let mut next = EMPTY;
        if let Some(node) = self.nodes.get_mut(parent as usize)
            && chained
        {
            next = node.first;
            node.first = id;
            node.children += 1;
        }
        self.nodes.push(StackNode {
            parent,
            state,
            depth,
            first: EMPTY,
            next,
            children: 0,
        });
        if !chained {
            self.ids.insert(key, id);
        }
        Some(id)
    }

    pub(super) fn pop(
        &self,
        mut head: u32,
        count: u16,
        control: Option<&dyn Control>,
        byte: u32,
    ) -> Option<u32> {
        for _ in 0..count {
            if !permit(control, Phase::Recognize, byte, 1) {
                return None;
            }
            head = self.nodes.get(head as usize)?.parent;
        }
        (head != EMPTY).then_some(head)
    }

    pub(super) fn top(&self, head: u32) -> Option<u32> {
        self.nodes.get(head as usize).map(|n| n.state)
    }

    // Exact key first, then a reach-bounded suffix. A suffix hit is re-keyed
    // exactly, with its floor at the same relative depth on this stack.
    pub(super) fn recall(
        &mut self,
        key: Key,
        geometry: bool,
        control: Option<&dyn Control>,
    ) -> Option<Outcome> {
        if let Some(outcome) = self.outcomes.get(&(key, geometry)) {
            return Some(*outcome);
        }
        let depth = self.nodes.get(key.caller as usize)?.depth;
        let &(mut idx, _, _) = self.suffix_heads.get(&(key.decision, key.cursor, geometry))?;
        let mut found = None;
        'entries: while idx != EMPTY {
            let entry = self.suffix_entries[idx as usize];
            idx = entry.next;
            let len = entry.len as usize;
            if len == 0 || len > depth {
                continue;
            }
            if !permit(control, Phase::Recognize, key.cursor.pos, len) {
                return None;
            }
            let start = entry.start as usize;
            let mut node = key.caller;
            for &state in &self.suffix_states[start..start + len] {
                let Some(n) = self.nodes.get(node as usize) else {
                    continue 'entries;
                };
                if n.state != state {
                    continue 'entries;
                }
                node = n.parent;
            }
            found = Some(Outcome {
                rejected: entry.rejected,
                shared_fork: false,
                return_end: entry.return_end,
                result: entry.result,
                floor: depth + 1 - len,
            });
            break;
        }
        let outcome = found?;
        self.outcomes.insert((key, geometry), outcome);
        Some(outcome)
    }

    // Record a completed outcome exactly and, when it read no stack entry
    // below `floor >= 1`, under the states from its head down to `floor`.
    pub(super) fn remember(
        &mut self,
        key: Key,
        geometry: bool,
        outcome: Outcome,
        control: Option<&dyn Control>,
    ) {
        if outcome.floor == 0 {
            self.outcomes.remove(&(key, geometry));
            return;
        }
        self.outcomes.insert((key, geometry), outcome);
        let Some(depth) = self.nodes.get(key.caller as usize).map(|n| n.depth) else {
            return;
        };
        let len = (depth + 1).saturating_sub(outcome.floor);
        if outcome.floor == 0 || len == 0 || !permit(control, Phase::Recognize, key.cursor.pos, len)
        {
            return;
        }
        let bucket_key = (key.decision, key.cursor, geometry);
        if self
            .suffix_heads
            .get(&bucket_key)
            .is_some_and(|&(_, _, count)| usize::from(count) >= SUFFIXES_PER_KEY)
        {
            return;
        }
        let Ok(entry_id) = u32::try_from(self.suffix_entries.len()) else {
            return;
        };
        if entry_id == EMPTY {
            return;
        }
        let Ok(start) = u32::try_from(self.suffix_states.len()) else {
            return;
        };
        let Ok(len_u32) = u32::try_from(len) else {
            return;
        };
        let saved_len = self.suffix_states.len();
        let mut node = key.caller;
        for _ in 0..len {
            let Some(n) = self.nodes.get(node as usize) else {
                self.suffix_states.truncate(saved_len);
                return;
            };
            self.suffix_states.push(n.state);
            node = n.parent;
        }
        self.suffix_entries.push(Suffix {
            rejected: outcome.rejected,
            return_end: outcome.return_end,
            start,
            len: len_u32,
            result: outcome.result,
            next: EMPTY,
        });
        match self.suffix_heads.get_mut(&bucket_key) {
            Some((_, tail, count)) => {
                self.suffix_entries[*tail as usize].next = entry_id;
                *tail = entry_id;
                *count += 1;
            }
            None => {
                self.suffix_heads.insert(bucket_key, (entry_id, entry_id, 1));
            }
        }
    }

    pub(super) fn commit(
        &mut self,
        covers: &mut Vec<((u32, ProbeCursor), Cover)>,
        control: Option<&dyn Control>,
    ) -> Option<()> {
        for (key, cover) in covers.drain(..) {
            if !permit(control, Phase::Recognize, cover.end.pos, 1) {
                return None;
            }
            if cover.floor == 0 {
                continue;
            }
            let replace = self
                .covers
                .get(&key)
                .is_none_or(|old| cover.end.pos >= old.end.pos);
            if replace {
                self.covers.insert(key, cover);
            }
        }
        Some(())
    }

    pub(super) fn intern_caller(
        &mut self,
        caller: &[StateId],
        pos: u32,
        control: Option<&dyn Control>,
    ) -> Option<u32> {
        let same = self
            .trail
            .iter()
            .zip(caller)
            .take_while(|(entry, state)| entry.0 == **state)
            .count();
        self.trail.truncate(same);
        let mut head = self.trail.last().map_or(EMPTY, |entry| entry.1);
        for &state in &caller[same..] {
            if !permit(control, Phase::Recognize, pos, 1) {
                return None;
            }
            head = self.push(head, state)?;
            self.trail.push((state, head));
        }
        Some(head)
    }

    /// Push a caller context already validated against `caller_len` onto `shapes`.
    pub(super) fn build_validated_shape(
        &mut self,
        context: &[State],
        pos: u32,
        control: Option<&dyn Control>,
    ) -> Result<Option<u32>, ()> {
        let mut shape = None;
        for state in context {
            if !permit(control, Phase::Recognize, pos, 1) {
                return Err(());
            }
            shape = self.shapes.push(shape, *state);
        }
        Ok(shape)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub(super) parent: Option<usize>,
    pub(super) start: Option<ProbeCursor>,
    pub(super) score: i64,
    pub(super) roots: Option<u32>,
    pub(super) extras: u16,
}

#[derive(Clone, Debug, Default)]
pub(super) enum ScopeOrder {
    #[default]
    Empty,
    One(RecHandle),
    Two([RecHandle; 2]),
    Many(Vec<RecHandle>),
}

impl ScopeOrder {
    #[inline]
    pub(super) fn push(&mut self, handle: RecHandle) {
        match std::mem::take(self) {
            Self::Empty => *self = Self::One(handle),
            Self::One(a) => *self = Self::Two([a, handle]),
            Self::Two([a, b]) => *self = Self::Many(vec![a, b, handle]),
            Self::Many(mut v) => {
                v.push(handle);
                *self = Self::Many(v);
            }
        }
    }

    #[inline]
    pub(super) fn as_slice(&self) -> &[RecHandle] {
        match self {
            Self::Empty => &[],
            Self::One(a) => std::slice::from_ref(a),
            Self::Two(pair) => pair.as_slice(),
            Self::Many(v) => v.as_slice(),
        }
    }
}

#[derive(Clone)]
pub(super) struct Scope {
    pub(super) key: Key,
    pub(super) low: usize,
    pub(super) top: Option<u16>,
    pub(super) order: ScopeOrder,
}

pub(super) type Configuration = (u32, ProbeCursor, Option<Held>, Option<Action>);
pub(super) type Choice = (Key, Action, Option<u32>, i64, Option<Token>);
pub(super) type Round<'a> = (&'a [u32], &'a [Option<(SymbolId, u16)>], Option<u32>);

#[derive(Clone, Copy)]
pub(super) struct CandidateInit {
    pub(super) initial: Action,
    pub(super) version: u16,
    pub(super) joined: usize,
    pub(super) head: u32,
    pub(super) entry: u32,
    pub(super) low: usize,
    pub(super) cursor: ProbeCursor,
    pub(super) look: Held,
}

#[derive(Clone)]
pub(super) struct Candidate {
    pub(super) origin: usize,
    pub(super) choices: Vec<Choice>,
    pub(super) forks: Vec<Scope>,
    pub(super) initial: Action,
    pub(super) slot: Vec<Slot>,
    pub(super) kept: bool,
    pub(super) joined: usize,
    pub(super) walk: Vec<u32>,
    pub(super) last: Vec<u32>,
    pub(super) made: Vec<Option<(SymbolId, u16)>>,
    pub(super) made_last: Vec<Option<(SymbolId, u16)>>,
    pub(super) entry: u32,
    pub(super) entry_last: Option<u32>,
    pub(super) node: Option<(SymbolId, u16)>,
    pub(super) order: Vec<RecHandle>,
    pub(super) low: usize,
    pub(super) top: Option<u16>,
    pub(super) head: u32,
    pub(super) cursor: ProbeCursor,
    pub(super) look: Option<Held>,
    pub(super) forced: Option<Action>,
    pub(super) score: i64,
    pub(super) split_at: Option<ProbeCursor>,
    pub(super) nested_shift: Option<(ProbeToken, StateId, Option<Slot>)>,
    pub(super) returned_spawns: usize,
    pub(super) progress: Option<u32>,
    pub(super) forest: Option<i64>,
    pub(super) shape: Option<u32>,
    pub(super) repair: Option<RepairWitness>,
    pub(super) accepted: bool,
    pub(super) empty_shift: bool,
    pub(super) marks: Vec<Mark>,
    pub(super) mark: Option<usize>,
    pub(super) covers: Vec<((u32, ProbeCursor), Cover)>,
    checkpoint: Configuration,
    distance: usize,
    power: usize,
    pub(super) floor: usize,
    pub(super) phase: Option<(u32, bool)>,
}

impl Candidate {
    pub(super) fn new(init: CandidateInit, spare: Spare) -> Self {
        let Spare {
            mut choices,
            mut forks,
            mut slot,
            mut walk,
            mut last,
            mut made,
            mut made_last,
            mut order,
            mut marks,
            mut covers,
        } = spare;
        choices.clear();
        forks.clear();
        slot.clear();
        slot.extend_from_slice(&[0, Slot::from(init.version)]);
        walk.clear();
        last.clear();
        made.clear();
        made_last.clear();
        order.clear();
        marks.clear();
        covers.clear();
        Self {
            origin: 0,
            choices,
            forks,
            initial: init.initial,
            slot,
            kept: init.version == 0,
            joined: init.joined,
            walk,
            last,
            made,
            made_last,
            entry: init.entry,
            entry_last: None,
            node: None,
            order,
            low: init.low,
            top: None,
            head: init.head,
            cursor: init.cursor,
            look: Some(init.look),
            forced: Some(init.initial),
            score: 0,
            split_at: None,
            nested_shift: None,
            returned_spawns: 0,
            progress: None,
            forest: Some(0),
            shape: None,
            repair: None,
            accepted: false,
            empty_shift: false,
            marks,
            mark: None,
            covers,
            checkpoint: (init.head, init.cursor, Some(init.look), Some(init.initial)),
            distance: 0,
            power: 1,
            floor: init.low.saturating_sub(1),
            phase: Some((init.cursor.pos, true)),
        }
    }

    pub(super) fn clone_with_spare(&self, spare: Spare, copy_slot: bool) -> Self {
        let Spare {
            mut choices,
            mut forks,
            mut slot,
            mut walk,
            mut last,
            mut made,
            mut made_last,
            mut order,
            mut marks,
            mut covers,
        } = spare;
        choices.clone_from(&self.choices);
        forks.clone_from(&self.forks);
        if copy_slot {
            slot.clone_from(&self.slot);
        } else {
            slot.clear();
        }
        walk.clone_from(&self.walk);
        last.clone_from(&self.last);
        made.clone_from(&self.made);
        made_last.clone_from(&self.made_last);
        order.clone_from(&self.order);
        marks.clone_from(&self.marks);
        covers.clone_from(&self.covers);
        Self {
            origin: self.origin,
            choices,
            forks,
            initial: self.initial,
            slot,
            kept: self.kept,
            joined: self.joined,
            walk,
            last,
            made,
            made_last,
            entry: self.entry,
            entry_last: self.entry_last,
            node: self.node,
            order,
            low: self.low,
            top: self.top,
            head: self.head,
            cursor: self.cursor,
            look: self.look,
            forced: self.forced,
            score: self.score,
            split_at: self.split_at,
            nested_shift: self.nested_shift,
            returned_spawns: self.returned_spawns,
            progress: self.progress,
            forest: self.forest,
            shape: self.shape,
            repair: self.repair,
            accepted: self.accepted,
            empty_shift: self.empty_shift,
            marks,
            mark: self.mark,
            covers,
            checkpoint: self.checkpoint,
            distance: self.distance,
            power: self.power,
            floor: self.floor,
            phase: self.phase,
        }
    }

    pub(super) fn recycle(self) -> Spare {
        let Self {
            mut choices,
            mut forks,
            mut slot,
            mut walk,
            mut last,
            mut made,
            mut made_last,
            mut order,
            mut marks,
            mut covers,
            ..
        } = self;
        choices.clear();
        forks.clear();
        slot.clear();
        walk.clear();
        last.clear();
        made.clear();
        made_last.clear();
        order.clear();
        marks.clear();
        covers.clear();
        Spare {
            choices,
            forks,
            slot,
            walk,
            last,
            made,
            made_last,
            order,
            marks,
            covers,
        }
    }

    pub(super) fn mark(
        &mut self,
        start: Option<ProbeCursor>,
        score: i64,
        extras: u16,
        roots: Option<u32>,
    ) {
        let id = self.marks.len();
        self.marks.push(Mark {
            parent: self.mark,
            start,
            score,
            roots,
            extras,
        });
        self.mark = Some(id);
    }

    pub(super) fn round(&self) -> Round<'_> {
        if self.walk.is_empty() {
            (&self.last, &self.made_last, self.entry_last)
        } else {
            (&self.walk, &self.made, Some(self.entry))
        }
    }

    pub(super) fn begin_round(&mut self) {
        self.phase = (!self.accepted).then_some((self.cursor.pos, self.look.is_some()));
    }

    pub(super) fn tick(&mut self) -> bool {
        let current = (self.head, self.cursor, self.look, self.forced);
        self.distance = self.distance.saturating_add(1);
        if current == self.checkpoint {
            return false;
        }
        if self.distance == self.power {
            self.checkpoint = current;
            self.power = self.power.saturating_mul(2);
            self.distance = 0;
        }
        true
    }
}

pub(super) enum Step {
    Advanced,
    SharedLiteral(Held),
    Dead,
    Blocked,
    Decision(u32, Held),
}

#[allow(clippy::struct_excessive_bools)]
pub(super) struct Work {
    pub(super) shared_fork: bool,
    pub(super) literal_frontier: Option<Held>,
    pub(super) finish_tie: bool,
    pub(super) key: Key,
    pub(super) seed_width: Option<usize>,
    pub(super) geometry: bool,
    pub(super) candidates: Vec<Candidate>,
    pub(super) failed: Option<Candidate>,
    pub(super) pasts: Vec<Candidate>,
    pub(super) pasts_refused: bool,
    pub(super) index: usize,
    pub(super) floor: usize,
}

pub(super) fn ends_after_separators(cursor: ProbeCursor, look: ProbeToken) -> bool {
    look.token.symbol == END
        && look.token.start == look.token.end
        && look.token.end == look.after.pos
        && look.after.pos > cursor.pos
        && look.after.snapshot == cursor.snapshot
        && look.extras == 0
}
