//! Bounded snapshot stacks stored inline up to `N` and spilled past it.
//!
//! A scanner snapshot is copied for every external token that scans (the
//! successor is built privately, returned, then interned), so its size is a
//! per-token cost. Fixed `DEPTH`-sized arrays made every snapshot ~4 KiB, and
//! copying them was 10-15% of a parse wherever a scanner runs. Real nesting is
//! shallow, so each stack keeps its first `N` frames inline; deeper stacks hold
//! every frame in `heap` (an empty `Vec` clones without allocating). The
//! `DEPTH` bound is the callers' check, unchanged. Equality and hashing read
//! only the occupied frames, so representation never affects identity.
use std::hash::{Hash, Hasher};
use std::ops::{Index, IndexMut};

#[derive(Clone)]
pub(super) struct Stack<T: Copy + Default, const N: usize> {
    len: u16,
    inline: [T; N],
    /// Every frame when `len > N`; empty otherwise.
    heap: Vec<T>,
}

impl<T: Copy + Default, const N: usize> Default for Stack<T, N> {
    fn default() -> Self {
        Self {
            len: 0,
            inline: [T::default(); N],
            heap: Vec::new(),
        }
    }
}

impl<T: Copy + Default, const N: usize> Stack<T, N> {
    pub(super) fn of(first: T) -> Self {
        let mut stack = Self::default();
        stack.push(first);
        stack
    }
    pub(super) fn len(&self) -> usize {
        usize::from(self.len)
    }
    pub(super) fn as_slice(&self) -> &[T] {
        if self.heap.is_empty() {
            &self.inline[..usize::from(self.len)]
        } else {
            &self.heap
        }
    }
    fn as_mut_slice(&mut self) -> &mut [T] {
        if self.heap.is_empty() {
            &mut self.inline[..usize::from(self.len)]
        } else {
            &mut self.heap
        }
    }
    pub(super) fn last(&self) -> Option<&T> {
        self.as_slice().last()
    }
    pub(super) fn get(&self, index: usize) -> Option<&T> {
        self.as_slice().get(index)
    }
    /// Callers bound the depth (`DEPTH`) before pushing.
    pub(super) fn push(&mut self, value: T) {
        let len = usize::from(self.len);
        if len < N {
            self.inline[len] = value;
        } else {
            if self.heap.is_empty() {
                self.heap.extend_from_slice(&self.inline);
            }
            self.heap.push(value);
        }
        self.len += 1;
    }
    pub(super) fn pop(&mut self) -> Option<T> {
        let len = usize::from(self.len.checked_sub(1)?);
        self.len -= 1;
        if self.heap.is_empty() {
            return Some(std::mem::take(&mut self.inline[len]));
        }
        let value = self.heap.pop();
        if len <= N {
            self.inline[..len].copy_from_slice(&self.heap);
            self.heap = Vec::new();
        }
        value
    }
    /// Remove the first frame (FIFO queues).
    pub(super) fn remove_first(&mut self) {
        let len = usize::from(self.len);
        if len == 0 {
            return;
        }
        let slice = self.as_mut_slice();
        slice.copy_within(1.., 0);
        self.pop();
    }
}

impl<T: Copy + Default, const N: usize> Index<usize> for Stack<T, N> {
    type Output = T;
    fn index(&self, index: usize) -> &T {
        &self.as_slice()[index]
    }
}
impl<T: Copy + Default, const N: usize> IndexMut<usize> for Stack<T, N> {
    fn index_mut(&mut self, index: usize) -> &mut T {
        &mut self.as_mut_slice()[index]
    }
}
impl<T: Copy + Default + PartialEq, const N: usize> PartialEq for Stack<T, N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl<T: Copy + Default + Eq, const N: usize> Eq for Stack<T, N> {}
impl<T: Copy + Default + Hash, const N: usize> Hash for Stack<T, N> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_slice().hash(state);
    }
}
impl<T: Copy + Default + std::fmt::Debug, const N: usize> std::fmt::Debug for Stack<T, N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.as_slice()).finish()
    }
}
