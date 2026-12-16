//! Chunked bump storage for `Copy` slices that one owner hands out until its
//! next exclusive reset, whatever lifetime the stored values borrow.
use std::mem::MaybeUninit;

/// A `Copy` type over one lifetime. The arena keeps `Of<'static>` slots and
/// returns `Of<'t>` slices: lifetimes never change a type's layout.
pub(crate) trait Family {
    type Of<'t>: Copy;
}

type Slot<F> = MaybeUninit<<F as Family>::Of<'static>>;

/// Bytes in the first chunk; each later chunk doubles the previous one.
const FIRST_CHUNK_BYTES: usize = 1024;

/// Storage retained between executions. Chunks never hold a value of the
/// slot type: each stays at length zero and is written only through its
/// spare capacity, so dropping or moving a chunk never touches its contents,
/// and `Of<'t>: Copy` means no stored value needs a destructor. The automatic
/// `Send` and `Sync` follow `Of<'static>`; slots are only read through slices
/// that borrow the arena exclusively. The current chunk is the largest;
/// `full` holds the smaller ones it replaced.
pub(crate) struct Arena<F: Family> {
    chunk: Vec<Slot<F>>,
    full: Vec<Vec<Slot<F>>>,
}

impl<F: Family> Default for Arena<F> {
    fn default() -> Self {
        Self {
            chunk: Vec::new(),
            full: Vec::new(),
        }
    }
}

impl<F: Family> std::fmt::Debug for Arena<F> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let capacity: usize = self.full.iter().map(Vec::capacity).sum();
        formatter
            .debug_struct("Arena")
            .field("chunks", &(self.full.len() + 1))
            .field("capacity", &(capacity + self.chunk.capacity()))
            .finish()
    }
}

impl<F: Family> Arena<F> {
    /// Ends every earlier slice (this takes `&mut self`) and starts bump
    /// allocation for the returned borrow. Keeps only the largest chunk.
    pub(crate) fn reset(&mut self) -> Bump<'_, F> {
        self.full.clear();
        Bump {
            chunk: &mut self.chunk,
            full: &mut self.full,
            used: 0,
        }
    }
}

/// Exclusive allocation handle: every slice it returns lives for `'a`.
pub(crate) struct Bump<'a, F: Family> {
    chunk: &'a mut Vec<Slot<F>>,
    full: &'a mut Vec<Vec<Slot<F>>>,
    used: usize,
}

impl<'a, F: Family> Bump<'a, F> {
    /// Copies `values` into fresh slots. A miscounting iterator is cut at its
    /// reported length or yields a shorter slice.
    pub(crate) fn alloc<'t: 'a>(
        &mut self,
        values: impl ExactSizeIterator<Item = F::Of<'t>>,
    ) -> &'a [F::Of<'t>] {
        let len = values.len();
        if len == 0 {
            return &[];
        }
        if self.chunk.capacity() - self.used < len {
            let grown = match self.chunk.capacity() {
                0 => (FIRST_CHUNK_BYTES / size_of::<Slot<F>>().max(1)).max(1),
                capacity => capacity.saturating_mul(2),
            };
            if self.chunk.capacity() > 0 {
                self.full.reserve(1);
            }
            let full = std::mem::replace(self.chunk, Vec::with_capacity(grown.max(len)));
            if full.capacity() > 0 {
                self.full.push(full);
            }
            self.used = 0;
        }
        let start = self
            .chunk
            .as_mut_ptr()
            .wrapping_add(self.used)
            .cast::<F::Of<'t>>();
        self.used += len;
        let mut written = 0;
        for value in values.take(len) {
            // SAFETY: slot `start + written` lies inside this chunk's buffer:
            // the branch above left `old used + len <= capacity`, so the sum
            // never overflows, and `written < len`. It is aligned for
            // `F::Of<'t>`: the buffer was allocated for `Of<'static>`, the same
            // type up to lifetimes and so the same layout (a zero-sized slot
            // needs only the aligned non-null pointer `as_mut_ptr` returns).
            // No reference covers it: earlier slices end at or before `start`,
            // later ones begin at or after the new `used`, and `as_mut_ptr`
            // never creates a reference to the buffer.
            #[allow(unsafe_code)]
            unsafe {
                start.wrapping_add(written).write(value);
            }
            written += 1;
        }
        // SAFETY: the `written` slots from `start` hold `F::Of<'t>` values
        // written above, inside one allocation, and stay unwritten and
        // allocated for `'a`. `used` only grows until `Arena::reset`, and
        // only `reset` or dropping the arena frees a buffer; both need the
        // arena's exclusive borrow, so `'a` has ended. Retiring a chunk moves
        // its `Vec` header into `full`, never its buffer, and `full` reserves
        // room first so a failing push cannot drop a live chunk. If `values`
        // panics midway, `used` already lies past its partial slots and no
        // slice ever covers them. `'t: 'a` keeps every borrow inside the
        // values alive.
        #[allow(unsafe_code)]
        unsafe {
            std::slice::from_raw_parts(start, written)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Arena, Family};

    struct Pairs;

    impl Family for Pairs {
        type Of<'t> = (&'t u64, u32);
    }

    struct Miscounted<I>(I, usize);

    impl<I: Iterator> Iterator for Miscounted<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            self.0.next()
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            (self.1, Some(self.1))
        }
    }

    impl<I: Iterator> ExactSizeIterator for Miscounted<I> {}

    fn pairs(values: &[u64]) -> impl ExactSizeIterator<Item = (&u64, u32)> {
        values.iter().zip(0..u32::MAX)
    }

    #[test]
    fn slices_survive_growth_and_reset_reuses_the_largest_chunk() {
        let values: Vec<u64> = (0..200).map(|value| value * 3).collect();
        let mut arena = Arena::<Pairs>::default();
        let mut chunks = Vec::new();
        for _ in 0..3 {
            let mut bump = arena.reset();
            let slices: Vec<&[(&u64, u32)]> =
                (0..60).map(|n| bump.alloc(pairs(&values[..n]))).collect();
            for (n, slice) in slices.iter().enumerate() {
                assert_eq!(slice.len(), n);
                for (index, (value, position)) in slice.iter().enumerate() {
                    assert_eq!(**value, values[index]);
                    assert_eq!(Ok(*position), u32::try_from(index));
                }
            }
            chunks.push(arena.full.len() + 1);
        }
        assert!(chunks[0] > 1);
        assert_eq!(chunks[2], 1);
    }

    #[test]
    fn miscounted_iterators_never_overrun_their_reservation() {
        let values: Vec<u64> = (0..300).collect();
        let mut arena = Arena::<Pairs>::default();
        let mut bump = arena.reset();
        let short = bump.alloc(Miscounted(pairs(&values[..3]), 5));
        let long = bump.alloc(Miscounted(pairs(&values), 4));
        let big = bump.alloc(pairs(&values));
        assert_eq!(short.len(), 3);
        assert_eq!(long.len(), 4);
        assert_eq!(big.len(), 300);
        assert_eq!(*short[2].0, 2);
        assert_eq!(*long[3].0, 3);
        assert_eq!(*big[299].0, 299);
    }

    struct Wide;

    impl Family for Wide {
        type Of<'t> = (u128, &'t u64);
    }

    fn wide(values: &[u64]) -> impl ExactSizeIterator<Item = (u128, &u64)> {
        values.iter().map(|value| (u128::from(*value) << 64, value))
    }

    #[test]
    fn fresh_and_reused_arenas_drop_cleanly_after_their_values() {
        let mut reused = Arena::<Wide>::default();
        for round in 0..4 {
            let values: Vec<u64> = (0..90).map(|value| value + round).collect();
            let mut fresh = Arena::<Wide>::default();
            let mut once = fresh.reset();
            let mut again = reused.reset();
            let slices: Vec<_> = (1..40)
                .map(|n| {
                    (
                        once.alloc(wide(&values[..n])),
                        again.alloc(wide(&values[n..])),
                    )
                })
                .collect();
            for (n, (head, tail)) in (1..).zip(&slices) {
                assert!(head.as_ptr().is_aligned() && tail.as_ptr().is_aligned());
                assert_eq!(head.len() + tail.len(), values.len());
                assert_eq!(
                    head[n - 1],
                    (u128::from(values[n - 1]) << 64, &values[n - 1])
                );
                assert_eq!(*tail[0].1, values[n]);
            }
            drop(slices);
            drop(fresh);
        }
        assert!(reused.full.is_empty());
        drop(reused);
    }

    struct Bursting<I>(I, usize);

    impl<I: ExactSizeIterator> Iterator for Bursting<I> {
        type Item = I::Item;
        fn next(&mut self) -> Option<I::Item> {
            assert!(self.0.len() > self.1, "iterator burst");
            self.0.next()
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            self.0.size_hint()
        }
    }

    impl<I: ExactSizeIterator> ExactSizeIterator for Bursting<I> {}

    #[test]
    fn a_panicking_iterator_leaves_earlier_and_later_slices_intact() {
        let values: Vec<u64> = (0..400).collect();
        let mut arena = Arena::<Pairs>::default();
        let mut bump = arena.reset();
        let first = bump.alloc(pairs(&values[..10]));
        for (len, left) in [(8, 5), (300, 100)] {
            let burst = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                bump.alloc(Bursting(pairs(&values[..len]), left)).len()
            }));
            assert!(burst.is_err());
        }
        let after = bump.alloc(pairs(&values[20..30]));
        assert_eq!(first.iter().map(|pair| *pair.0).sum::<u64>(), 45);
        assert_eq!(after.iter().map(|pair| *pair.0).sum::<u64>(), 245);
        assert_eq!(after[9].1, 9);
        drop(arena);
    }

    struct Markers;

    impl Family for Markers {
        type Of<'t> = std::marker::PhantomData<&'t u64>;
    }

    #[test]
    fn zero_sized_values_never_grow_a_chunk() {
        let mut arena = Arena::<Markers>::default();
        for _ in 0..2 {
            let mut bump = arena.reset();
            let slices: Vec<_> = (0..20)
                .map(|n| bump.alloc(std::iter::repeat_n(std::marker::PhantomData, n * 90)))
                .collect();
            let lengths: Vec<usize> = slices.iter().map(|slice| slice.len()).collect();
            assert_eq!(lengths, (0..20).map(|n| n * 90).collect::<Vec<_>>());
        }
        assert!(arena.full.is_empty());
    }
}
