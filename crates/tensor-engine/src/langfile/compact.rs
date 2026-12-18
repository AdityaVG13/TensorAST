//! Safe byte views and build-time row displacement, shared by parser and lexer.
use super::wire::Writer;
use super::{
    wire::{u16_at, u32_at, Reader},
    Result,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Bytes {
    Owned(Arc<Vec<u8>>),
    Static(&'static [u8]),
}
impl Bytes {
    pub(crate) fn owned(bytes: Vec<u8>) -> Self {
        Self::Owned(Arc::new(bytes))
    }
    #[inline]
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v.as_slice(),
            Self::Static(v) => v,
        }
    }
}

/// Little-endian unsigned integers of one width: 1, 2, 3 or 4 bytes. Width 3
/// is the narrowest form for ids up to 2^24 (parse-set and state ids of the
/// largest grammars exceed 65535 but not 16.7M): one byte per value less
/// than width 4, still one fixed-offset read per lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Numbers {
    pub(crate) offset: usize,
    pub(crate) len: usize,
    width: usize,
}
impl Numbers {
    #[inline]
    pub(crate) const fn width(self) -> usize {
        self.width
    }
    #[inline]
    pub(crate) fn get(self, bytes: &Bytes, index: usize) -> u32 {
        self.get_in(bytes.as_slice(), index)
    }
    #[inline]
    pub(super) fn get_in(self, bytes: &[u8], index: usize) -> u32 {
        let start = self.offset + index * self.width;
        let b = &bytes[start..start + self.width];
        match self.width {
            1 => u32::from(b[0]),
            2 => u32::from(u16_at(b, 0)),
            3 => u32::from_le_bytes([b[0], b[1], b[2], 0]),
            _ => u32_at(b, 0),
        }
    }
    /// Largest of elements `first..first + n` (0 when empty), for proving one
    /// row's values before its first lookup. The caller bounds the range.
    pub(super) fn max_range(self, bytes: &Bytes, first: usize, n: usize) -> u32 {
        let start = self.offset + first * self.width;
        let b = &bytes.as_slice()[start..start + n * self.width];
        match self.width {
            1 => max_le::<1>(b),
            2 => max_le::<2>(b),
            3 => max_le::<3>(b),
            _ => max_le::<4>(b),
        }
    }
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self> {
        let width = r.u32()? as usize;
        r.check(matches!(width, 1..=4), "invalid packed integer width")?;
        r.zero32()?;
        let count = r.count(width)?;
        let offset = r.offset();
        r.take(count * width)?;
        r.align()?;
        Ok(Self {
            offset,
            len: count,
            width,
        })
    }
}

pub(crate) fn numbers(w: &mut Writer, values: &[u32]) {
    let maximum = values.iter().copied().max().unwrap_or(0);
    let width = match maximum {
        0..=0xff => 1,
        0x100..=0xffff => 2,
        0x1_0000..=0xff_ffff => 3,
        _ => 4,
    };
    w.u32(width);
    w.u32(0);
    w.count(values.len());
    for &value in values {
        w.raw(&value.to_le_bytes()[..width as usize]);
    }
    w.align();
}

/// A checked comb. Check bytes are key+1; zero is the vacant sentinel.
/// Distinct nonempty rows have distinct bases, so a matching key proves ownership.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Comb {
    bases: Numbers,
    checks: Numbers,
    values: Numbers,
}
impl Comb {
    #[inline]
    pub(super) fn find_in(&self, bytes: &[u8], row: usize, key: u16) -> Option<u32> {
        let base = self.bases.get_in(bytes, row);
        if base == u32::MAX {
            return None;
        }
        let slot = (base as usize).checked_add(usize::from(key))?;
        (slot < self.checks.len && self.checks.get_in(bytes, slot) == u32::from(key) + 1)
            .then(|| self.values.get_in(bytes, slot))
    }
    pub(crate) fn rows(&self) -> usize {
        self.bases.len
    }

    /// Values are stored directly (no `+1` bias). Nothing is proven at load:
    /// `find_in` bounds the slot against the check array and compares the
    /// check with the queried key, and the caller bounds the row and the value
    /// it reads (`PackedDfa::cell_in`), so check/base/value contents are never
    /// trusted for memory safety and any bytes define one deterministic table.
    /// Every lexer DFA (main and nested scanner primitives) loads through here.
    /// Parse lanes use rank-indexed exception lists instead (`packed_table.rs`).
    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self> {
        let bases = Numbers::read(r)?;
        let checks = Numbers::read(r)?;
        let values = Numbers::read(r)?;
        r.check(checks.len == values.len, "comb dimensions differ")?;
        Ok(Self {
            bases,
            checks,
            values,
        })
    }
}

#[inline]
fn word<const W: usize>(bytes: &[u8]) -> u32 {
    match W {
        1 => u32::from(bytes[0]),
        2 => u32::from(u16_at(bytes, 0)),
        3 => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]),
        _ => u32_at(bytes, 0),
    }
}

/// Largest little-endian `W`-byte integer in `bytes`. Eight independent lanes
/// with no early exit let the compiler vectorize the whole array scan.
fn max_le<const W: usize>(bytes: &[u8]) -> u32 {
    let mut lanes = [0_u32; 8];
    let (words, _) = bytes.as_chunks::<W>();
    let (chunks, rest) = words.as_chunks::<8>();
    for chunk in chunks {
        for (lane, entry) in lanes.iter_mut().zip(chunk) {
            *lane = (*lane).max(word::<W>(entry));
        }
    }
    let mut max = lanes.into_iter().fold(0, u32::max);
    for entry in rest {
        max = max.max(word::<W>(entry));
    }
    max
}

pub(crate) struct Rows {
    pub(crate) rows: Vec<Vec<(u16, u32)>>,
    ids: std::collections::BTreeMap<Vec<(u16, u32)>, u32>,
}
impl Rows {
    pub(crate) fn new() -> Self {
        Self {
            rows: Vec::new(),
            ids: std::collections::BTreeMap::new(),
        }
    }
    pub(crate) fn intern(&mut self, row: Vec<(u16, u32)>) -> u32 {
        if let Some(&id) = self.ids.get(&row) {
            return id;
        }
        let id = u32::try_from(self.rows.len()).unwrap_or(u32::MAX);
        self.ids.insert(row.clone(), id);
        self.rows.push(row);
        id
    }
    /// First-fit displacement: each row (longest first) takes the smallest
    /// base that is not already a base and whose slots are all vacant.
    ///
    /// The chosen bases are exactly those of a one-by-one probe from base 0
    /// (language files stay byte-identical; replayed against every roster
    /// language file), which rescanned the whole occupied prefix for every
    /// row: quadratic, >95% of a 390 s grammar compile. Two exact cuts:
    /// `fit` tests 64 candidate bases per word, and a row resumes after the
    /// last base taken by a row with the same key set. Occupancy and used
    /// bases only grow, so every base that failed that key set still fails;
    /// tables have few key sets (171,699 action rows share 619).
    pub(crate) fn write(&self, w: &mut Writer) {
        let mut order: Vec<_> = (0..self.rows.len()).collect();
        order.sort_by_key(|&i| (std::cmp::Reverse(self.rows[i].len()), i));
        let mut bases = vec![u32::MAX; self.rows.len()];
        let mut checks = Vec::<u32>::new();
        let mut values = Vec::<u32>::new();
        let (mut used, mut occupied) = (Vec::<u64>::new(), Vec::<u64>::new());
        let mut resume = std::collections::HashMap::<Vec<u16>, usize>::new();
        for id in order {
            let row = &self.rows[id];
            if row.is_empty() {
                continue;
            }
            let keys = row.iter().map(|&(key, _)| key).collect();
            let start = resume.entry(keys).or_insert(0);
            let base = fit(row, &used, &occupied, *start);
            *start = base + 1;
            bases[id] = u32::try_from(base).unwrap_or(u32::MAX);
            set_bit(&mut used, base);
            let end = base + usize::from(row[row.len() - 1].0) + 1;
            checks.resize(checks.len().max(end), 0);
            values.resize(values.len().max(end), 0);
            for &(key, value) in row {
                let slot = base + usize::from(key);
                checks[slot] = u32::from(key) + 1;
                values[slot] = value;
                set_bit(&mut occupied, slot);
            }
        }
        numbers(w, &bases);
        numbers(w, &checks);
        numbers(w, &values);
    }
}

/// Smallest base `b` with bit `b` of `used` clear and bit `b + key` of
/// `occupied` clear for every key of `row`. Bit `j` of
/// `window(occupied, base + key)` is slot `base + j + key`, so OR-ing one
/// window per key marks every failing candidate in `base..base + 64`; the
/// lowest clear bit is the first fit. The key that last saturated the mask
/// is tried first, so dense regions cost one window per 64 bases. Bases
/// below `start` are known to fail.
fn fit(row: &[(u16, u32)], used: &[u64], occupied: &[u64], start: usize) -> usize {
    let (mut base, mut hot) = (start, 0);
    loop {
        let mut mask = window(used, base) | window(occupied, base + usize::from(row[hot].0));
        if mask != !0 {
            for (i, &(key, _)) in row.iter().enumerate() {
                mask |= window(occupied, base + usize::from(key));
                if mask == !0 {
                    hot = i;
                    break;
                }
            }
        }
        if mask != !0 {
            return base + (!mask).trailing_zeros() as usize;
        }
        base += 64;
    }
}

/// Bits `start..start + 64` of `bits` (bits past the end are clear).
fn window(bits: &[u64], start: usize) -> u64 {
    let (word, shift) = (start / 64, start % 64);
    let low = bits.get(word).copied().unwrap_or(0);
    if shift == 0 {
        return low;
    }
    (low >> shift) | (bits.get(word + 1).copied().unwrap_or(0) << (64 - shift))
}

fn set_bit(bits: &mut Vec<u64>, index: usize) {
    if bits.len() <= index / 64 {
        bits.resize(index / 64 + 1, 0);
    }
    bits[index / 64] |= 1 << (index % 64);
}

#[cfg(test)]
mod tests {
    use super::max_le;

    fn check_width<const W: usize>(peak: u32) {
        let encode = |values: &[u32]| {
            let mut out = Vec::with_capacity(values.len() * W);
            for &v in values {
                out.extend_from_slice(&v.to_le_bytes()[..W]);
            }
            out
        };
        for len in 0..=25 {
            let uniform = vec![1_u32; len];
            let expected = u32::from(len != 0);
            assert_eq!(
                max_le::<W>(&encode(&uniform)),
                expected,
                "width={W} len={len}"
            );
            for pos in 0..len {
                let mut values = vec![1_u32; len];
                values[pos] = peak;
                assert_eq!(
                    max_le::<W>(&encode(&values)),
                    peak,
                    "width={W} len={len} pos={pos}"
                );
            }
        }
    }

    #[test]
    fn max_le_handles_all_widths_and_lengths() {
        check_width::<1>(0xfe);
        check_width::<2>(0x1234);
        check_width::<3>(0x12_3456);
        check_width::<4>(0x1234_5678);
    }
}
