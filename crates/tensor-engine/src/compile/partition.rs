//! Stable equivalence classes shared by LR and assembled-table minimization.
use std::cmp::Reverse;
use std::collections::HashMap;
use std::hash::Hash;

pub(crate) fn row_priority(
    error: usize,
    start: usize,
    width: impl Fn(usize) -> usize,
) -> impl Fn(usize) -> (u8, Reverse<usize>) {
    move |id| {
        if id == error {
            (0, Reverse(0))
        } else if id == start {
            (1, Reverse(0))
        } else {
            (2, Reverse(width(id)))
        }
    }
}

pub(crate) fn number<K: Hash + Eq>(keys: Vec<K>, class: &mut [u32]) -> usize {
    let mut ids = HashMap::with_capacity(keys.len());
    for (id, key) in keys.into_iter().enumerate() {
        let next = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        class[id] = *ids.entry(key).or_insert(next);
    }
    ids.len()
}

pub(crate) struct Groups<K> {
    ids: HashMap<K, usize>,
    members: Vec<Vec<u32>>,
}

impl<K: Hash + Eq> Groups<K> {
    pub(crate) fn new() -> Self {
        Self {
            ids: HashMap::new(),
            members: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, key: K, member: u32) {
        let next = self.members.len();
        let group = *self.ids.entry(key).or_insert(next);
        if group == next {
            self.members.push(Vec::new());
        }
        self.members[group].push(member);
    }

    pub(crate) fn into_members(self) -> Vec<Vec<u32>> {
        self.members
    }
}
