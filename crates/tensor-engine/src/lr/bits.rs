//! Shared terminal lookaheads with a nonzero-word-group index. The index is
//! exact for up to 64 words; larger universes use conservative multiword groups.
//!
//! Lookahead sets live only inside LR construction: every one is dropped
//! before the `lr` stage returns its automaton (states hold actions, not
//! sets). Their storage is therefore charged as work and allocation, never as
//! retained table cells; the retained items and actions that carry them are
//! charged as cells where they are built.

use crate::compile::{CompileError, control::Budget};
use std::rc::Rc;

/// The words of one set and their occupancy mask. The mask is a function of
/// the words (kept exact by every update), so it is shared with them: a `Bits` is one
/// pointer, which keeps the millions of closure items small.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Words {
    mask: u64,
    words: Vec<u64>,
}

impl std::ops::Deref for Words {
    type Target = Vec<u64>;

    fn deref(&self) -> &Vec<u64> {
        &self.words
    }
}

#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct Bits(pub(super) Rc<Words>);

impl Bits {
    pub(super) fn new(count: usize, budget: &Budget) -> Result<Self, CompileError> {
        Self::storage(count.div_ceil(64), budget)?;
        Ok(Self(Rc::new(Words {
            mask: 0,
            words: vec![0; count.div_ceil(64)],
        })))
    }

    pub(super) fn singleton(count: usize, bit: usize, budget: &Budget) -> Result<Self, CompileError> {
        let mut result = Self::new(count, budget)?;
        result.insert(bit, budget)?;
        Ok(result)
    }

    pub(super) fn all(count: usize, budget: &Budget) -> Result<Self, CompileError> {
        Self::storage(count.div_ceil(64), budget)?;
        let mut words = vec![u64::MAX; count.div_ceil(64)];
        if !count.is_multiple_of(64)
            && let Some(last) = words.last_mut() {
                *last = (1u64 << (count % 64)) - 1;
            }
        let groups = words.len().div_ceil(words.len().div_ceil(64).max(1));
        let mask = if groups == 0 {
            0
        } else {
            u64::MAX >> (64 - groups)
        };
        Ok(Self(Rc::new(Words { mask, words })))
    }

    pub(super) fn copy(&self, budget: &Budget) -> Result<Self, CompileError> {
        budget.work("lr", 1)?;
        Ok(Self(Rc::clone(&self.0)))
    }

    /// O(1) alias of the immutable words for a loop that already charged this
    /// element's visit in its batched charge (same cost `copy` charges).
    pub(super) fn share(&self) -> Self {
        Self(Rc::clone(&self.0))
    }

    pub(super) fn word_mask(&self) -> u64 {
        self.0.mask
    }

    /// Replace a same-universe scratch value without allocating a new buffer.
    /// Retained state/index aliases still detach through the usual accounting.
    pub(super) fn overwrite(&mut self, other: &Self, budget: &Budget) -> Result<(), CompileError> {
        budget.work("lr", 1 + self.0.len())?;
        let words = self.writable(budget)?;
        words.words.copy_from_slice(&other.0.words);
        words.mask = other.0.mask;
        Ok(())
    }

    pub(super) fn word_count(&self, mask: u64) -> usize {
        let stride = self.0.len().div_ceil(64).max(1);
        let end = self.0.len().div_ceil(stride);
        let padding = if end != 0 && mask & (1u64 << (end - 1)) != 0 {
            end * stride - self.0.len()
        } else {
            0
        };
        mask.count_ones() as usize * stride - padding
    }

    pub(super) fn word_indices(&self, mask: u64) -> impl Iterator<Item = usize> {
        let stride = self.0.len().div_ceil(64).max(1);
        let len = self.0.len();
        let mut rest = mask;
        std::iter::from_fn(move || {
            if rest == 0 {
                return None;
            }
            let group = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            Some(group * stride..((group + 1) * stride).min(len))
        })
        .flatten()
    }

    /// Scratch set storage (see the module note): work and allocation only.
    fn storage(words: usize, budget: &Budget) -> Result<(), CompileError> {
        super::storage::<(usize, usize, Words)>(budget, 1)?;
        super::storage::<u64>(budget, words)
    }

    fn writable(&mut self, budget: &Budget) -> Result<&mut Words, CompileError> {
        if Rc::strong_count(&self.0) > 1 {
            Self::storage(self.0.len(), budget)?;
        }
        Ok(Rc::make_mut(&mut self.0))
    }

    pub(super) fn insert(&mut self, bit: usize, budget: &Budget) -> Result<(), CompileError> {
        budget.work("lr", 1)?;
        let mask = 1u64 << (bit % 64);
        if self.0[bit / 64] & mask == 0 {
            let group = (bit / 64) / self.0.len().div_ceil(64).max(1);
            let words = self.writable(budget)?;
            words.words[bit / 64] |= mask;
            words.mask |= 1u64 << group;
        }
        Ok(())
    }

    /// Remove one bit, keeping the occupancy mask an exact function of the words.
    pub(super) fn remove(&mut self, bit: usize, budget: &Budget) -> Result<(), CompileError> {
        budget.work("lr", 1)?;
        if !self.contains(bit) {
            return Ok(());
        }
        let stride = self.0.len().div_ceil(64).max(1);
        let group = (bit / 64) / stride;
        let words = self.writable(budget)?;
        words.words[bit / 64] &= !(1u64 << (bit % 64));
        let span = group * stride..((group + 1) * stride).min(words.words.len());
        budget.work("lr", span.len())?;
        if words.words[span].iter().all(|&word| word == 0) {
            words.mask &= !(1u64 << group);
        }
        Ok(())
    }

    /// Set equality. Occupancy masks are exact (`remove` clears a group's bit
    /// once its words are empty), so differing
    /// masks or shared words decide in one step; otherwise one step per
    /// occupied word.
    pub(super) fn same(&self, other: &Self, budget: &Budget) -> Result<bool, CompileError> {
        let mask = self.word_mask();
        if mask != other.word_mask() || Rc::ptr_eq(&self.0, &other.0) {
            budget.work("lr", 1)?;
            return Ok(mask == other.word_mask());
        }
        budget.work("lr", 1 + self.word_count(mask))?;
        Ok(self
            .word_indices(mask)
            .all(|word| self.0[word] == other.0[word]))
    }

    pub(super) fn contains(&self, bit: usize) -> bool {
        self.0[bit / 64] & (1u64 << (bit % 64)) != 0
    }

    pub(super) fn union(&mut self, other: &Self, budget: &Budget) -> Result<bool, CompileError> {
        budget.work("lr", 1)?;
        if Rc::ptr_eq(&self.0, &other.0) {
            return Ok(false);
        }
        if self.word_mask() == 0 {
            *self = other.copy(budget)?;
            return Ok(other.word_mask() != 0);
        }
        // One charge covers both disjoint scans: the search stops at `first`
        // and the OR pass below starts there, so together they visit each
        // occupied word of `other` once.
        let other_mask = other.word_mask();
        budget.work("lr", other.word_count(other_mask))?;
        let Some(first) = other
            .word_indices(other_mask)
            .find(|&word| other.0[word] & !self.0[word] != 0)
        else {
            return Ok(false);
        };
        // A strict superset already has the complete union. Reuse its immutable
        // words instead of detaching an aliased left side and materializing the
        // same set again. The grouped mask only rejects impossible containment;
        // every occupied left-side word is still checked before sharing.
        let mask = self.word_mask();
        if Rc::strong_count(&self.0) > 1 && mask & !other_mask == 0 {
            budget.work("lr", self.word_count(mask))?;
            if self
                .word_indices(mask)
                .all(|word| self.0[word] & !other.0[word] == 0)
            {
                *self = other.copy(budget)?;
                return Ok(true);
            }
        }

        let words = self.writable(budget)?;
        for word in other.word_indices(other_mask).filter(|&word| word >= first) {
            words.words[word] |= other.0[word];
        }
        words.mask |= other_mask;
        Ok(true)
    }

    pub(super) fn intersects(&self, other: &Self, budget: &Budget) -> Result<bool, CompileError> {
        let mask = self.word_mask() & other.word_mask();
        budget.work("lr", 1 + self.word_count(mask))?;
        Ok(self
            .word_indices(mask)
            .any(|word| self.0[word] & other.0[word] != 0))
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.word_indices(self.word_mask()).flat_map(move |word| {
            let mut rest = self.0[word];
            std::iter::from_fn(move || {
                if rest == 0 {
                    return None;
                }
                let bit = rest.trailing_zeros() as usize;
                rest &= rest - 1;
                Some(word * 64 + bit)
            })
        })
    }
}
