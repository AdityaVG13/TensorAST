//! Append-only symbolic stack, journal, and error-island arena for `Machine`.
//! Leaf module in `machine/`: imports only `crate::...` with zero sibling deps.

use crate::control::{Refusal, Work};
use crate::language::{END, SymbolId};
use crate::states::PublicState;
use crate::table::StateId;
use crate::tree::FLAG_EXTRA;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct StackId(usize);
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
    pub(crate) value: StackValue,
    pub(crate) depth_non_extra: usize,
    pub(crate) height: usize,
    pub(crate) prefix_err_cost: u32,
}

pub(crate) struct JournalNode<S> {
    pub(crate) parent: Option<JournalId>,
    pub(crate) step: S,
}

pub(crate) struct IslandNode {
    pub(crate) parent: Option<IslandId>,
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
        let depth_non_extra = parent.map_or(0, |id| self.stack(id).depth_non_extra)
            + usize::from(value.flags & FLAG_EXTRA == 0);
        let height = parent.map_or(0, |id| self.stack(id).height) + 1;
        let prefix_err_cost = parent
            .map_or(0, |id| self.stack(id).prefix_err_cost)
            .saturating_add(value.err_cost);
        let id = StackId(self.stacks.len());
        self.stacks.push(StackNode {
            parent,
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
    ) -> Result<JournalId, Refusal> {
        self.work.require(position as usize, 1)?;
        let id = JournalId(self.journal.len());
        self.journal.push(JournalNode { parent, step });
        Ok(id)
    }

    pub(crate) fn push_island(
        &mut self,
        parent: Option<IslandId>,
        position: u32,
    ) -> Result<IslandId, Refusal> {
        self.work.require(position as usize, 1)?;
        let id = IslandId(self.islands.len());
        self.islands.push(IslandNode { parent });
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
        &self.stacks[id.0]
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
