//! Append-only symbolic stack, journal, and error-island arena for `Machine`.
//! Leaf module in `machine/`: imports only `crate::...` with zero sibling deps.

use crate::control::{Refusal, Work};
use crate::language::{END, SymbolId};
use crate::states::PublicState;
use crate::table::StateId;
use crate::tree::FLAG_EXTRA;
use std::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StackId(NonZeroUsize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JournalId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IslandId(usize);
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MergeId(usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StackValue {
    pub(crate) state: StateId,
    pub(crate) public: PublicState,
    pub(crate) symbol: SymbolId,
    pub(crate) span: (u32, u32),
    pub(crate) flags: u8,
    pub(crate) visible_weight: u32,
    pub(crate) contained_err: bool,
    pub(crate) err_cost: u32,
    pub(crate) is_error_node: bool,
    pub(crate) empty_end: Option<u32>,
}

impl StackValue {
    pub(in crate::parse::recovery) fn base(
        state: StateId,
        public: PublicState,
        at: u32,
    ) -> Self {
        Self {
            state,
            public,
            symbol: END,
            span: (at, at),
            flags: 0,
            visible_weight: 0,
            contained_err: false,
            err_cost: 0,
            is_error_node: false,
            empty_end: None,
        }
    }
}

pub(crate) struct StackNode {
    pub(crate) parent: Option<StackId>,
    pub(crate) recovery_parent: Option<StackId>,
    pub(crate) value: StackValue,
    pub(crate) depth_non_extra: usize,
    pub(crate) height: usize,
    pub(crate) prefix_err_cost: u32,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RepairWindow {
    damage: u64,
    shifts_or_skips: u64,
}

impl RepairWindow {
    fn append(self, event: JournalEvent) -> Self {
        let damage = matches!(event, JournalEvent::Missing | JournalEvent::Skip);
        let counted = matches!(event, JournalEvent::Shift | JournalEvent::Skip);
        Self {
            damage: (self.damage << 1) | u64::from(damage),
            shifts_or_skips: (self.shifts_or_skips << 1) | u64::from(counted),
        }
    }

    pub(crate) fn counts(self) -> (u16, u16, u16) {
        let clean_tail = self.damage.wrapping_sub(1) & !self.damage;
        let shifts = self.shifts_or_skips & clean_tail;
        let missing = self.damage & !self.shifts_or_skips;
        let skipped = self.damage & self.shifts_or_skips;
        (
            shifts.count_ones() as u16,
            missing.count_ones() as u16,
            skipped.count_ones() as u16,
        )
    }
}

pub(crate) enum JournalEvent {
    Shift,
    Missing,
    Skip,
    Other,
}

#[cfg(test)]
impl From<&u8> for JournalEvent {
    fn from(_: &u8) -> Self {
        Self::Other
    }
}

pub(crate) struct JournalNode<S> {
    pub(crate) window: RepairWindow,
    pub(crate) parent: Option<JournalId>,
    pub(crate) step: S,
}

pub(crate) struct IslandNode {
    pub(crate) parent: Option<IslandId>,
    pub(crate) layout_prefix: Option<StackId>,
}

#[cfg(test)]
pub(crate) struct MergeEdge {
    pub(crate) left: JournalId,
    pub(crate) right: JournalId,
}

pub(crate) struct Arena<'a, S> {
    work: Work<'a>,
    stacks: Vec<StackNode>,
    journal: Vec<JournalNode<S>>,
    islands: Vec<IslandNode>,
    #[cfg(test)]
    merges: Vec<MergeEdge>,
}

impl<'a, S> Arena<'a, S> {
    pub(crate) fn new(work: Work<'a>) -> Self {
        Self {
            work,
            stacks: Vec::new(),
            journal: Vec::new(),
            islands: Vec::new(),
            #[cfg(test)]
            merges: Vec::new(),
        }
    }

    pub(crate) fn push_stack(
        &mut self,
        parent: Option<StackId>,
        value: StackValue,
    ) -> Result<StackId, Refusal> {
        self.work.require(value.span.0 as usize, 1)?;
        let previous = parent.map(|id| self.stack(id));
        let depth_non_extra = previous.map_or(0, |node| node.depth_non_extra)
            + usize::from(value.flags & FLAG_EXTRA == 0);
        let height = previous.map_or(0, |node| node.height) + 1;
        let prefix_err_cost = previous
            .map_or(0, |node| node.prefix_err_cost)
            .saturating_add(value.err_cost);
        let recovery_parent = match previous {
            Some(node) if node.value.flags & FLAG_EXTRA != 0 && node.value.err_cost == 0 => {
                node.recovery_parent
            }
            _ => parent,
        };
        let id = StackId(NonZeroUsize::MIN.saturating_add(self.stacks.len()));
        self.stacks.push(StackNode {
            parent,
            recovery_parent,
            value,
            depth_non_extra,
            height,
            prefix_err_cost,
        });
        Ok(id)
    }

    pub(crate) fn push_journal(
        &mut self,
        parent: Option<JournalId>,
        position: u32,
        step: S,
    ) -> Result<JournalId, Refusal>
    where
        for<'s> JournalEvent: From<&'s S>,
    {
        self.work.require(position as usize, 1)?;
        let id = JournalId(self.journal.len());
        let history = parent.map(|p| self.journal(p).window).unwrap_or_default();
        let window = history.append(JournalEvent::from(&step));
        self.journal.push(JournalNode {
            window,
            parent,
            step,
        });
        Ok(id)
    }

    pub(crate) fn push_island(
        &mut self,
        parent: Option<IslandId>,
        position: u32,
    ) -> Result<IslandId, Refusal> {
        self.push_island_with_prefix(parent, position, None)
    }

    pub(crate) fn push_island_with_prefix(
        &mut self,
        parent: Option<IslandId>,
        position: u32,
        layout_prefix: Option<StackId>,
    ) -> Result<IslandId, Refusal> {
        self.work.require(position as usize, 1)?;
        let id = IslandId(self.islands.len());
        self.islands.push(IslandNode {
            parent,
            layout_prefix,
        });
        Ok(id)
    }

    #[cfg(test)]
    pub(crate) fn push_merge(
        &mut self,
        edge: MergeEdge,
        position: u32,
    ) -> Result<MergeId, Refusal> {
        self.work.require(position as usize, 1)?;
        let id = MergeId(self.merges.len());
        self.merges.push(edge);
        Ok(id)
    }

    pub(crate) fn stack(&self, id: StackId) -> &StackNode {
        &self.stacks[id.0.get() - 1]
    }

    pub(crate) fn journal(&self, id: JournalId) -> &JournalNode<S> {
        &self.journal[id.0]
    }

    pub(crate) fn island(&self, id: IslandId) -> &IslandNode {
        &self.islands[id.0]
    }

    #[cfg(test)]
    pub(crate) fn merge(&self, id: MergeId) -> &MergeEdge {
        &self.merges[id.0]
    }
}
