//! Checked wire primitives. Counts are bounded by the remaining actual bytes
//! before any allocation; malformed small language files cannot request huge vectors.
//! A shared [`Budget`] additionally caps the sum of every counted array and
//! expanded name across all sections of one load, so separately valid sections
//! still refuse in aggregate before any language is published.
use super::{LangFileError, Result};

/// Refusal reason of every [`Budget`] overrun, wherever the charge happens.
pub(super) const BUDGET_EXCEEDED: &str = "aggregate language file materialization budget exceeded";

#[inline]
fn le_bytes<const N: usize>(bytes: &[u8], offset: usize) -> [u8; N] {
    let mut buf = [0_u8; N];
    buf.copy_from_slice(&bytes[offset..offset + N]);
    buf
}

#[inline]
pub(super) fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(le_bytes(bytes, offset))
}

#[inline]
pub(super) fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(le_bytes(bytes, offset))
}

#[inline]
pub(super) fn i32_at(bytes: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(le_bytes(bytes, offset))
}

#[inline]
pub(crate) fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(le_bytes(bytes, offset))
}

pub(crate) struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Self { bytes: Vec::new() }
    }
    #[cfg(feature = "compiler")]
    pub(crate) fn with_capacity(n: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(n),
        }
    }
    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }
    pub(crate) fn u8(&mut self, n: u8) {
        self.bytes.push(n);
    }
    pub(crate) fn bool(&mut self, n: bool) {
        self.u8(u8::from(n));
    }
    pub(crate) fn u16(&mut self, n: u16) {
        self.raw(&n.to_le_bytes());
    }
    pub(crate) fn u32(&mut self, n: u32) {
        self.raw(&n.to_le_bytes());
    }
    pub(crate) fn i32(&mut self, n: i32) {
        self.raw(&n.to_le_bytes());
    }
    pub(crate) fn u64(&mut self, n: u64) {
        self.raw(&n.to_le_bytes());
    }
    pub(crate) fn align(&mut self) {
        while !self.bytes.len().is_multiple_of(8) {
            self.bytes.push(0);
        }
    }
    pub(crate) fn count(&mut self, n: usize) {
        self.align();
        self.u64(n as u64);
    }
    #[cfg(feature = "compiler")]
    pub(crate) fn bytes(&mut self, bytes: &[u8]) {
        self.count(bytes.len());
        self.raw(bytes);
        self.align();
    }
    pub(crate) fn list<T>(&mut self, values: &[T], mut write: impl FnMut(&mut Self, &T)) {
        self.count(values.len());
        for value in values {
            write(self, value);
        }
        self.align();
    }
    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.align();
        self.bytes
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    base: usize,
    budget: Option<&'a Budget>,
}

/// Shared whole-file materialization budget for one load. Every counted wire
/// array charges `count * width` bytes once, before allocation, and the
/// vocabulary decoder charges expanded (possibly overlapping) name bytes on
/// top. Readers derived from one load share a single budget through a shared
/// reference, so per-section validity cannot hide an aggregate blowup.
#[derive(Debug)]
pub(crate) struct Budget {
    remaining: std::cell::Cell<usize>,
}

impl Budget {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            remaining: std::cell::Cell::new(limit),
        }
    }

    /// Charge `amount` bytes. Returns false when the aggregate budget is
    /// exhausted; the caller converts that into a `LangFileError` so partial
    /// decoded values are dropped and no language is published.
    pub(crate) fn charge(&self, amount: usize) -> bool {
        match self.remaining.get().checked_sub(amount) {
            Some(next) => {
                self.remaining.set(next);
                true
            }
            None => false,
        }
    }
}

impl<'a> Reader<'a> {
    /// A section reader sharing the whole-file budget of its load.
    pub(crate) fn with_budget(bytes: &'a [u8], base: usize, budget: Option<&'a Budget>) -> Self {
        Self {
            bytes,
            pos: 0,
            base,
            budget,
        }
    }
    /// The same position without the load budget, for re-reading records
    /// whose counts were already charged once (validation passes).
    pub(super) fn unbudgeted(self) -> Self {
        Self {
            budget: None,
            ..self
        }
    }
    /// Preserve the load's permission when decoding a nested wire payload.
    pub(crate) fn nested(&self, bytes: &'a [u8], base: usize) -> Self {
        Self::with_budget(bytes, base, self.budget)
    }
    pub(crate) fn offset(&self) -> usize {
        self.base + self.pos
    }
    pub(crate) fn error(&self, reason: &'static str) -> LangFileError {
        LangFileError {
            offset: self.base.saturating_add(self.pos),
            reason,
        }
    }
    pub(crate) fn check(&self, condition: bool, reason: &'static str) -> Result<()> {
        if condition {
            Ok(())
        } else {
            Err(self.error(reason))
        }
    }
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| self.error("length overflow"))?;
        let result = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| self.error("truncated data"))?;
        self.pos = end;
        Ok(result)
    }
    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(self.error("invalid boolean")),
        }
    }
    #[inline]
    fn take_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(le_bytes(self.take(N)?, 0))
    }
    pub(crate) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take_array()?))
    }
    pub(crate) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take_array()?))
    }
    pub(crate) fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take_array()?))
    }
    pub(crate) fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take_array()?))
    }
    pub(crate) fn usize(&mut self) -> Result<usize> {
        usize::try_from(self.u64()?).map_err(|_| self.error("length exceeds address space"))
    }
    pub(crate) fn zero16(&mut self) -> Result<()> {
        let n = self.u16()?;
        self.check(n == 0, "nonzero reserved data")
    }
    pub(crate) fn zero32(&mut self) -> Result<()> {
        let n = self.u32()?;
        self.check(n == 0, "nonzero reserved data")
    }
    pub(crate) fn align(&mut self) -> Result<()> {
        let padding = (8 - self.pos % 8) % 8;
        let bytes = self.take(padding)?;
        self.check(bytes.iter().all(|&b| b == 0), "nonzero alignment padding")
    }
    pub(crate) fn count(&mut self, minimum_width: usize) -> Result<usize> {
        self.align()?;
        let n = self.usize()?;
        self.check(
            minimum_width > 0 && n <= (self.bytes.len() - self.pos) / minimum_width,
            "array count exceeds remaining data",
        )?;
        // Charge before any allocation the caller makes from this count,
        // including manual `Vec::with_capacity` reservations that reuse it.
        if let Some(budget) = self.budget {
            let charge = n
                .checked_mul(minimum_width)
                .ok_or_else(|| self.error("array count exceeds remaining data"))?;
            if !budget.charge(charge) {
                return Err(self.error(BUDGET_EXCEEDED));
            }
        }
        Ok(n)
    }
    /// Charge materialized bytes that have no wire count of their own, such as
    /// expanded vocabulary names whose pool spans may overlap. The existing
    /// vocabulary-name limit is checked first by its decoder; this only adds
    /// the same bytes to the shared whole-file aggregate.
    pub(crate) fn charge(&mut self, amount: usize) -> Result<()> {
        match self.budget {
            Some(budget) if budget.charge(amount) => Ok(()),
            Some(_) => Err(self.error(BUDGET_EXCEEDED)),
            None => Ok(()),
        }
    }
    pub(crate) fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.count(1)?;
        let bytes = self.take(n)?;
        self.align()?;
        Ok(bytes)
    }
    pub(crate) fn list<T>(
        &mut self,
        minimum_width: usize,
        mut read: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let n = self.count(minimum_width)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(n)
            .map_err(|_| self.error("table allocation failed"))?;
        for _ in 0..n {
            values.push(read(self)?);
        }
        self.align()?;
        Ok(values)
    }
    pub(crate) fn u16_vec(&mut self) -> Result<Vec<u16>> {
        let recs = self.records(2)?;
        let mut out = Vec::new();
        out.try_reserve_exact(recs.len())
            .map_err(|_| self.error("table allocation failed"))?;
        out.extend(recs.raw().as_chunks::<2>().0.iter().map(|c| u16_at(c, 0)));
        Ok(out)
    }
    pub(crate) fn bool_vec(&mut self) -> Result<Vec<bool>> {
        let recs = self.records(1)?;
        let raw = recs.raw();
        if let Some(pos) = raw.iter().position(|&b| b > 1) {
            return Err(LangFileError {
                offset: recs.base() + pos + 1,
                reason: "invalid boolean",
            });
        }
        let mut out = Vec::new();
        out.try_reserve_exact(raw.len())
            .map_err(|_| self.error("table allocation failed"))?;
        out.extend(raw.iter().map(|&b| b != 0));
        Ok(out)
    }
    pub(super) fn records(&mut self, width: usize) -> Result<Records<'a>> {
        let n = self.count(width)?;
        let base = self.base + self.pos;
        let bytes = self.take(n * width)?; // count proved multiplication fits
        self.align()?;
        Ok(Records {
            bytes,
            width,
            base,
            budget: self.budget,
        })
    }
    pub(crate) fn finish(mut self) -> Result<()> {
        self.align()?;
        self.check(self.pos == self.bytes.len(), "trailing section data")
    }
}

#[cfg(feature = "compiler")]
pub(super) fn write_action(w: &mut Writer, action: crate::table::Action) {
    use crate::table::Action;
    let (tag, a, b) = match action {
        Action::Shift { state, extra } => (0, state, u32::from(extra)),
        Action::Reduce {
            production,
            child_count,
        } => (1, production, u32::from(child_count)),
        Action::Deferred { decision } => (2, decision, 0),
        Action::Accept => (3, 0, 0),
    };
    w.u32(tag);
    w.u32(a);
    w.u32(b);
    w.u32(0);
}

pub(super) fn read_action(r: &mut Reader<'_>) -> Result<crate::table::Action> {
    use crate::table::Action;
    let tag = r.u32()?;
    let a = r.u32()?;
    let b = r.u32()?;
    r.zero32()?;
    match tag {
        0 => {
            r.check(b <= 1, "invalid shift flags")?;
            Ok(Action::Shift {
                state: a,
                extra: b != 0,
            })
        }
        1 => {
            let child_count =
                u16::try_from(b).map_err(|_| r.error("reduce child count overflow"))?;
            Ok(Action::Reduce {
                production: a,
                child_count,
            })
        }
        2 => {
            r.check(b == 0, "invalid deferred flags")?;
            Ok(Action::Deferred { decision: a })
        }
        3 => {
            r.check(a == 0 && b == 0, "invalid accept flags")?;
            Ok(Action::Accept)
        }
        _ => Err(r.error("invalid parse action tag")),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Records<'a> {
    bytes: &'a [u8],
    width: usize,
    base: usize,
    budget: Option<&'a Budget>,
}

impl<'a> Records<'a> {
    pub(crate) fn len(self) -> usize {
        self.bytes.len() / self.width
    }
    /// The whole record array, for raw fixed-offset loops without a
    /// sub-reader per record (bounds were proven when the array was taken).
    pub(crate) fn raw(self) -> &'a [u8] {
        self.bytes
    }
    /// Absolute language file offset of record 0, valid even for an empty array.
    pub(crate) fn base(self) -> usize {
        self.base
    }
    pub(crate) fn at(self, index: usize) -> Result<Reader<'a>> {
        let range = self.range(index, 1)?;
        Ok(Reader::with_budget(range.bytes, range.base, self.budget))
    }
    pub(crate) fn range(self, start: usize, n: usize) -> Result<Self> {
        let end = start
            .checked_add(n)
            .filter(|&end| end <= self.len())
            .ok_or(LangFileError {
                offset: self.base,
                reason: "record range outside array",
            })?;
        Ok(Self {
            bytes: &self.bytes[start * self.width..end * self.width],
            width: self.width,
            base: self.base + start * self.width,
            budget: self.budget,
        })
    }
}
