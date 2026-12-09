//! END twins: same-core construction states that would merge but for the
//! recovery-END refusal (`construct::compatible` with `refuse_end`). Execution
//! keeps them apart because recovery reads END admission; the reference merges
//! them while building (END lexes only at end of input), so the public
//! partition (`minimize::public_partition`) imports END only within one
//! connected twin set.
//!
//! Construction offers its finished states in creation order (`Twins::record`);
//! each same-key pair is tested once against the final kernels. `roots` maps the
//! recorded pairs onto finished automaton states and closes them into
//! connected sets.

use super::bits::Bits;
use super::model::LookItem;
use crate::compile::CompileError;
use crate::compile::control::Budget;
use std::collections::HashMap;
use std::collections::hash_map::Entry;

/// Per LR(0) core, its states grouped by kernel lookaheads on danger alone
/// (END unforced): twins share that key. Plus the recorded construction pairs.
#[derive(Default)]
pub(super) struct Twins {
    groups: HashMap<usize, HashMap<Vec<u64>, Vec<usize>>>,
    pairs: Vec<(usize, usize)>,
}

impl Twins {
    /// Record state `id` of `core` (its kernel and per-item danger) and pair
    /// it with every earlier same-key state that `joinable` admits.
    pub(super) fn record(
        &mut self,
        core: usize,
        id: usize,
        kernel: &[LookItem],
        danger: &[Bits],
        budget: &Budget,
        mut joinable: impl FnMut(usize) -> Result<bool, CompileError>,
    ) -> Result<(), CompileError> {
        let words = danger.first().map_or(0, |mask| mask.0.len());
        let len = kernel.len().saturating_mul(words);
        budget.work("lr", len)?;
        super::storage::<u64>(budget, len)?;
        let mut key = Vec::with_capacity(len);
        for (item, mask) in kernel.iter().zip(danger) {
            for (word, &masked) in mask.0.iter().enumerate() {
                key.push(item.look.0[word] & masked);
            }
        }
        if !self.groups.contains_key(&core) && self.groups.len() == self.groups.capacity() {
            let capacity = self.groups.capacity().saturating_mul(2).max(4);
            super::storage::<(usize, HashMap<Vec<u64>, Vec<usize>>)>(budget, capacity)?;
            self.groups.reserve(capacity - self.groups.len());
        }
        budget.work("lr", 1)?;
        let members = match self.groups.entry(core).or_default().entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                super::storage::<u64>(budget, len)?;
                super::storage::<(Vec<u64>, Vec<usize>)>(budget, 1)?;
                entry.insert(Vec::new())
            }
        };
        for &other in members.iter() {
            budget.work("lr", 1)?;
            if joinable(other)? {
                super::grow(&mut self.pairs, budget)?;
                self.pairs.push((other, id));
            }
        }
        super::grow(members, budget)?;
        members.push(id);
        Ok(())
    }

    /// The recorded pairs renumbered by `remap` (construction id -> output
    /// id), dropping pairs with a discarded member (`u32::MAX`).
    pub(super) fn output(
        &self,
        remap: &[u32],
        budget: &Budget,
    ) -> Result<Vec<(u32, u32)>, CompileError> {
        super::storage::<(u32, u32)>(budget, self.pairs.len())?;
        Ok(self
            .pairs
            .iter()
            .map(|&(a, b)| (remap[a], remap[b]))
            .filter(|&(a, b)| a != u32::MAX && b != u32::MAX)
            .collect())
    }
}

/// Per finished state (`count` of them), the smallest state of its connected
/// twin set. `pairs` are output-state pairs; `finished` maps an output state
/// to its finished state.
pub(super) fn roots(
    pairs: &[(u32, u32)],
    count: usize,
    finished: impl Fn(u32) -> u32,
    budget: &Budget,
) -> Result<Vec<u32>, CompileError> {
    fn find(root: &mut [u32], mut x: u32) -> u32 {
        while root[x as usize] != x {
            root[x as usize] = root[root[x as usize] as usize];
            x = root[x as usize];
        }
        x
    }
    super::storage::<(u32, u32)>(budget, pairs.len())?;
    super::storage::<u32>(budget, count)?;
    let mut root: Vec<u32> = (0..count)
        .map(|i| u32::try_from(i).map_err(|_| CompileError::new("lr", "state id space exhausted")))
        .collect::<Result<_, _>>()?;
    budget.work("lr", pairs.len())?;
    for &(a, b) in pairs {
        let (a, b) = (find(&mut root, finished(a)), find(&mut root, finished(b)));
        root[a.max(b) as usize] = a.min(b);
    }
    for i in 0..count {
        let top = find(&mut root, u32::try_from(i).unwrap_or(u32::MAX));
        root[i] = top;
    }
    Ok(root)
}
