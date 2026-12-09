//! Compiler-only immutable stack prefixes. Cloning and popping retain a prefix;
//! pushing allocates one entry. Equality and ordering are by values, exactly as
//! for a Vec in bottom-to-top order, never by allocation identity. Callers charge
//! construction and the rare prefix rebuilds before invoking them.

use crate::compile::{CompileError, control::Budget};
use std::cmp::Ordering;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub(super) struct Sequence<T> {
    head: Option<Rc<Entry<T>>>,
}

#[derive(Debug)]
pub(super) struct Entry<T> {
    prefix: Sequence<T>,
    value: T,
    len: usize,
}

impl<T> Default for Sequence<T> {
    fn default() -> Self {
        Self { head: None }
    }
}

impl<T> Sequence<T> {
    pub(super) fn len(&self) -> usize {
        self.head.as_ref().map_or(0, |entry| entry.len)
    }

    pub(super) fn last(&self) -> Option<&T> {
        self.head.as_ref().map(|head| &head.value)
    }

    pub(super) fn get(&self, index: usize) -> Option<&T> {
        if index >= self.len() {
            return None;
        }
        let mut prefix = self;
        while prefix.len() > index + 1 {
            prefix = &prefix.head.as_ref()?.prefix;
        }
        prefix.last()
    }

    pub(super) fn rev_values(&self) -> impl Iterator<Item = &T> {
        std::iter::successors(self.head.as_deref(), |entry| entry.prefix.head.as_deref())
            .map(|entry| &entry.value)
    }
}

impl<T: PartialEq> Sequence<T> {
    // A bottom-first indexed walk is quadratic for linked prefixes. Align their
    // lengths, then remember the oldest difference in one top-first traversal.
    // Pointer identity skips only an actually shared immutable prefix.
    pub(super) fn common_prefix(
        &self,
        other: &Self,
        budget: &Budget,
    ) -> Result<usize, CompileError> {
        let (mut a, mut b) = (self, other);
        while a.len() > b.len()
            && let Some(node) = &a.head
        {
            budget.work("resolve", 1)?;
            a = &node.prefix;
        }
        while b.len() > a.len()
            && let Some(node) = &b.head
        {
            budget.work("resolve", 1)?;
            b = &node.prefix;
        }
        let mut common = a.len();
        while let (Some(ah), Some(bh)) = (&a.head, &b.head) {
            budget.work("resolve", 1)?;
            if Rc::ptr_eq(ah, bh) {
                break;
            }
            if ah.value != bh.value {
                common = a.len() - 1;
            }
            a = &ah.prefix;
            b = &bh.prefix;
        }
        Ok(common)
    }
}

impl<T: Clone> Sequence<T> {
    pub(super) fn push(&mut self, value: T) {
        let len = self.len() + 1;
        let prefix = self.clone();
        self.head = Some(Rc::new(Entry { prefix, value, len }));
    }

    pub(super) fn pop(&mut self) {
        if let Some(head) = self.head.as_ref() {
            *self = head.prefix.clone();
        }
    }

    // Unlike a top push, prepending changes every prefix link. Rebuild only at
    // caller-domain factoring, where the caller charges every retained entry.
    pub(super) fn prepend(&mut self, value: T) {
        let mut values: Vec<_> = self.rev_values().cloned().collect();
        let mut rebuilt = Self::default();
        rebuilt.push(value);
        while let Some(value) = values.pop() {
            rebuilt.push(value);
        }
        *self = rebuilt;
    }

    pub(super) fn remove_prefix(&mut self, count: usize) {
        let keep = self.len() - count;
        let mut values: Vec<_> = self.rev_values().take(keep).cloned().collect();
        let mut rebuilt = Self::default();
        while let Some(value) = values.pop() {
            rebuilt.push(value);
        }
        *self = rebuilt;
    }
}

impl<T: Ord> Ord for Sequence<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        // Align the common-length prefixes, then retain the oldest differing
        // value. The result is Vec's lexicographic order without allocation or
        // recursion. A shared immutable prefix is an exact equality shortcut.
        let (mut a, mut b) = (self, other);
        while a.len() > b.len()
            && let Some(node) = &a.head
        {
            a = &node.prefix;
        }
        while b.len() > a.len()
            && let Some(node) = &b.head
        {
            b = &node.prefix;
        }
        let mut order = Ordering::Equal;
        while let (Some(ah), Some(bh)) = (&a.head, &b.head) {
            if Rc::ptr_eq(ah, bh) {
                break;
            }
            let difference = ah.value.cmp(&bh.value);
            if !difference.is_eq() {
                order = difference;
            }
            a = &ah.prefix;
            b = &bh.prefix;
        }
        order.then_with(|| self.len().cmp(&other.len()))
    }
}

impl<T: Ord> PartialOrd for Sequence<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<T: Ord> PartialEq for Sequence<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.cmp(other).is_eq()
    }
}

impl<T: Ord> Eq for Sequence<T> {}

impl<T> Drop for Sequence<T> {
    fn drop(&mut self) {
        // Caller histories are not a Rust call-stack budget. Release unshared
        // chains iteratively, stopping where another snapshot owns the prefix.
        let mut head = self.head.take();
        while let Some(entry) = head {
            let Ok(mut entry) = Rc::try_unwrap(entry) else {
                break;
            };
            head = entry.prefix.head.take();
        }
    }
}
