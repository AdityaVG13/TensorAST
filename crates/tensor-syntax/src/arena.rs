//! Chunked bump storage for `Copy` slices that one owner hands out until its
//! next exclusive reset, whatever lifetime the stored values borrow.
use std::mem::MaybeUninit;

/// A `Copy` type over one lifetime. The arena keeps `Of<'static>` slots and
/// returns `Of<'t>` slices: lifetimes never change a type's layout.
pub(crate) trait Family {
    type Of<'t>: Copy;
}

type Slot<F> = MaybeUninit<<F as Family>::Of<'static>>;

/// Target size in bytes for the first chunk, rounded down to whole slots.
/// Later chunks double in slots. Any chunk grows to fit a larger request.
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
        if size_of::<Slot<F>>() != 0 {
            self.used += len;
        }
        let mut written = 0;
        for value in values.take(len) {
            // SAFETY: slot `start + written` lies inside this chunk's buffer:
            // the branch above left `old used + len <= capacity`, so the sum
            // never overflows, and `written < len`. It is aligned for
            // `F::Of<'t>`: the buffer was allocated for `Of<'static>`, the same
            // type up to lifetimes and so the same layout (a zero-sized slot
            // needs only the aligned non-null pointer `as_mut_ptr` returns).
            // No reference covers it: zero-sized slots cover no bytes (and
            // leave `used` alone); otherwise earlier slices end at or before
            // `start`, later ones begin at or after the new `used`, and
            // `as_mut_ptr` never creates a reference to the buffer.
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
        // panics midway, `used` already lies past any partial bytes and no
        // slice ever covers them. `'t: 'a` keeps every borrow inside the
        // values alive.
        #[allow(unsafe_code)]
        unsafe {
            std::slice::from_raw_parts(start, written)
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/arena.rs"]
mod tests;
