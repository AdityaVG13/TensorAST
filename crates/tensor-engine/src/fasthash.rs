//! A small multiply-rotate hasher for runtime memo tables keyed by integers
//! (stack-node ids, parse states, byte positions, snapshot ids). The default
//! `SipHash` spent most of a deferred decision's time hashing these keys.
//! Not collision-resistant: keys are engine-derived integers, and a
//! colliding input costs only probe time, never a different result.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Clone, Copy, Default)]
pub(crate) struct Fast(u64);

/// Multiplicative mixing constant (`FxHash`).
pub(crate) const K: u64 = 0x517c_c1b7_2722_0a95;

/// 64-bit golden-ratio Fibonacci hashing multiplier.
pub(crate) const GOLDEN: u64 = 0x9e37_79b9_7f4a_7c15;

/// Mix two 64-bit words with [`GOLDEN`] and [`K`].
#[inline]
pub(crate) fn mix64(a: u64, b: u64) -> u64 {
    (a.wrapping_mul(GOLDEN) ^ b).wrapping_mul(K)
}

impl Fast {
    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(K);
    }
}

impl Hasher for Fast {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0_u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.add(u64::from_le_bytes(word));
        }
    }
    #[inline]
    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }
    #[inline]
    fn write_u16(&mut self, n: u16) {
        self.add(u64::from(n));
    }
    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }
    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

/// A `HashMap` with the fast integer hasher.
pub(crate) type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<Fast>>;

/// A `HashSet` with the fast integer hasher.
pub(crate) type FastSet<K> = HashSet<K, BuildHasherDefault<Fast>>;
