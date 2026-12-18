//! Single-member gzip (RFC 1952) around raw DEFLATE (RFC 1951): a table-driven
//! inflater and a deterministic compressor. Shared by the runtime loader and
//! the build script (`#[path]`), so shipped and caller-supplied language files
//! inflate identically.

/// Whether `bytes` start with the gzip magic.
pub(crate) fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// DEFLATE cannot expand beyond this ratio, so a larger declared size is malformed.
const MAX_DEFLATE_RATIO: usize = 1032;

/// Inflate a gzip member into exactly its trailer-declared size (one
/// allocation, no growth slack); `None` for anything malformed: a truncated
/// or invalid DEFLATE stream, bytes between the stream and the trailer, or a
/// stream that disagrees with its `CRC32` or `ISIZE` trailer.
#[cfg_attr(not(feature = "add"), allow(dead_code))]
pub(crate) fn inflate_gzip(bytes: &[u8]) -> Option<Vec<u8>> {
    Member::parse(bytes)?.inflate()
}

/// Compress `payload` into a deterministic single-member RFC 1952 gzip stream
/// (`MTIME = 0`, `OS = Unix`). Used by `build.rs` when `embed-compressed`
/// resolves an uncompressed `.tlang` file from a store or directory.
#[allow(dead_code)]
pub(crate) fn compress_gzip(payload: &[u8]) -> Vec<u8> {
    let header = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03];
    let mut out = Deflater::new(payload, header).run();
    out.extend_from_slice(&crc32(payload).to_le_bytes());
    let isize_mod32 = u32::try_from(payload.len() & 0xffff_ffff).unwrap_or(0);
    out.extend_from_slice(&isize_mod32.to_le_bytes());
    out
}

/// The parts of a gzip member around its DEFLATE body.
pub(crate) struct Member<'a> {
    body: &'a [u8],
    crc: u32,
    pub(crate) size: usize,
}

impl<'a> Member<'a> {
    pub(crate) fn inflate(self) -> Option<Vec<u8>> {
        if self.size > self.body.len().saturating_mul(MAX_DEFLATE_RATIO) {
            return None;
        }
        let mut payload = Vec::new();
        payload.try_reserve_exact(self.size).ok()?;
        payload.resize(self.size, 0);
        let used = Inflater::new(self.body)?.run(&mut payload)?;
        (used == self.body.len() && crc32(&payload) == self.crc).then_some(payload)
    }

    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        let &[_, _, 8, flags, _, _, _, _, _, _, ..] = bytes else {
            return None;
        };
        if !is_gzip(bytes) || flags & 0xe0 != 0 {
            return None;
        }
        let mut at = 10usize;
        if flags & 4 != 0 {
            let &[low, high] = bytes.get(at..at + 2)? else {
                return None;
            };
            at = at.checked_add(2 + usize::from(u16::from_le_bytes([low, high])))?;
        }
        for field in [8, 16] {
            if flags & field != 0 {
                at += bytes.get(at..)?.iter().position(|&byte| byte == 0)? + 1;
            }
        }
        if flags & 2 != 0 {
            let check = crc32(bytes.get(..at)?).to_le_bytes();
            if bytes.get(at..at + 2)? != &check[..2] {
                return None;
            }
            at += 2;
        }
        let end = bytes.len().checked_sub(8)?;
        let &[c0, c1, c2, c3, s0, s1, s2, s3] = bytes.get(end..)? else {
            return None;
        };
        Some(Self {
            body: bytes.get(at..end)?,
            crc: u32::from_le_bytes([c0, c1, c2, c3]),
            size: usize::try_from(u32::from_le_bytes([s0, s1, s2, s3])).ok()?,
        })
    }
}

/// Standard ISO 3309 / IEEE 802.3 CRC-32 (reflected polynomial `0xedb8_8320`),
/// sliced 16 bytes at a time: `CRC_TABLES[k][x]` is the CRC of byte `x`
/// followed by `k` zero bytes.
static CRC_TABLES: [[u32; 256]; 16] = {
    let mut tables = [[0u32; 256]; 16];
    let mut byte = 0u32;
    while byte < 256 {
        let mut crc = byte;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
            bit += 1;
        }
        tables[0][byte as usize] = crc;
        byte += 1;
    }
    let mut slice = 1;
    while slice < 16 {
        let mut index = 0;
        while index < 256 {
            let previous = tables[slice - 1][index];
            tables[slice][index] = (previous >> 8) ^ tables[0][(previous & 0xff) as usize];
            index += 1;
        }
        slice += 1;
    }
    tables
};

/// Compute the IEEE 802.3 CRC-32 checksum used by RFC 1952 gzip trailers.
fn crc32(bytes: &[u8]) -> u32 {
    let table = |slice: usize, byte: u8| CRC_TABLES[slice][usize::from(byte)];
    let mut crc = !0u32;
    let (blocks, rest) = bytes.as_chunks::<16>();
    for block in blocks {
        let mut tail = 0;
        for (slice, &byte) in (0..12).rev().zip(&block[4..]) {
            tail ^= table(slice, byte);
        }
        let [h0, h1, h2, h3] =
            (crc ^ u32::from_le_bytes([block[0], block[1], block[2], block[3]])).to_le_bytes();
        crc = (table(15, h0) ^ table(14, h1)) ^ (table(13, h2) ^ table(12, h3)) ^ tail;
    }
    for &byte in rest {
        crc = table(0, crc.to_le_bytes()[0] ^ byte) ^ (crc >> 8);
    }
    !crc
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order in which a dynamic block lists its code-length code lengths.
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Code lengths of the fixed literal/length code (RFC 1951 3.2.6).
fn fixed_litlen_lengths() -> [u8; 288] {
    let mut lengths = [8u8; 288];
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths
}

const LITLEN_ROOT: u32 = 11;
const DISTANCE_ROOT: u32 = 8;
const CODE_LENGTH_ROOT: u32 = 7;

/// Decode-table entry kinds. An entry packs
/// `value << 16 | extra << 8 | kind << 5 | bits`, where `bits` is the code
/// length to consume and `extra` counts the extra bits after it (for a
/// subtable pointer: the subtable's index width).
const INVALID: u32 = 0;
const LITERAL: u32 = 1;
const MATCH: u32 = 2;
const END: u32 = 3;
const SUBTABLE: u32 = 4;

const fn pack(value: u32, extra: u32, kind: u32) -> u32 {
    (value << 16) | (extra << 8) | (kind << 5)
}

const fn entry_bits(entry: u32) -> u32 {
    entry & 31
}

const fn entry_kind(entry: u32) -> u32 {
    (entry >> 5) & 7
}

const fn entry_extra(entry: u32) -> u32 {
    (entry >> 8) & 0xff
}

const fn entry_value(entry: u32) -> usize {
    (entry >> 16) as usize
}

fn litlen_entry(symbol: u32) -> u32 {
    match symbol {
        0..=255 => pack(symbol, 0, LITERAL),
        256 => pack(0, 0, END),
        257..=285 => {
            let code = (symbol - 257) as usize;
            pack(
                u32::from(LENGTH_BASE[code]),
                u32::from(LENGTH_EXTRA[code]),
                MATCH,
            )
        }
        _ => INVALID,
    }
}

fn distance_entry(symbol: u32) -> u32 {
    let code = symbol as usize;
    match (DISTANCE_BASE.get(code), DISTANCE_EXTRA.get(code)) {
        (Some(&base), Some(&extra)) => pack(u32::from(base), u32::from(extra), MATCH),
        _ => INVALID,
    }
}

fn code_length_entry(symbol: u32) -> u32 {
    pack(symbol, 0, LITERAL)
}

/// Build a canonical Huffman decode table for `lengths`: a root table of
/// `1 << root` entries indexed by the next `root` input bits, followed by one
/// subtable per root slot whose codes are longer than `root`. Refuses
/// over-subscribed codes; an incomplete code passes only when `incomplete`
/// allows it and no code is longer than one bit (zlib's rule), and its unused
/// slots stay `INVALID`.
fn build_table(
    table: &mut [u32],
    lengths: &[u8],
    root: u32,
    incomplete: bool,
    decode: fn(u32) -> u32,
) -> Option<()> {
    let mut count = [0u16; 16];
    for &length in lengths {
        *count.get_mut(usize::from(length))? += 1;
    }
    count[0] = 0;
    let mut left = 1i32;
    for &codes in &count[1..] {
        left = (left << 1) - i32::from(codes);
        if left < 0 {
            return None;
        }
    }
    let longest = count.iter().rposition(|&codes| codes != 0).unwrap_or(0);
    if left > 0 && !(incomplete && longest <= 1) {
        return None;
    }
    let mut next = [0u32; 16];
    let mut code = 0u32;
    for length in 1..16 {
        code = (code + u32::from(count[length - 1])) << 1;
        next[length] = code;
    }
    let size = 1usize << root;
    let mut reversed = [0u32; 288];
    let mut widest = [0u32; 1 << LITLEN_ROOT];
    for (symbol, &length) in lengths.iter().enumerate() {
        if length != 0 {
            let length = u32::from(length);
            let bits = next[length as usize].reverse_bits() >> (32 - length);
            next[length as usize] += 1;
            *reversed.get_mut(symbol)? = bits;
            if length > root {
                let slot = &mut widest[bits as usize & (size - 1)];
                *slot = (*slot).max(length - root);
            }
        }
    }
    table.get_mut(..size)?.fill(INVALID);
    let mut used = size;
    for (slot, &width) in widest[..size].iter().enumerate() {
        if width != 0 {
            table[slot] = pack(u32::try_from(used).ok()?, width, SUBTABLE) | root;
            let end = used + (1 << width);
            table.get_mut(used..end)?.fill(INVALID);
            used = end;
        }
    }
    for ((symbol, &length), &bits) in (0u32..).zip(lengths).zip(&reversed) {
        if length == 0 {
            continue;
        }
        let length = u32::from(length);
        let bits = bits as usize;
        let (base, width, rest, mut at) = if length <= root {
            (0, root, length, bits)
        } else {
            let pointer = table[bits & (size - 1)];
            (
                entry_value(pointer),
                entry_extra(pointer),
                length - root,
                bits >> root,
            )
        };
        let entry = decode(symbol) | rest;
        while at < 1 << width {
            table[base + at] = entry;
            at += 1 << rest;
        }
    }
    Some(())
}

/// An LSB-first bit reader over a DEFLATE body. Past the end it feeds zero
/// bytes (counted in `padding`) so table lookups never branch on the input
/// length; a stream that consumes them is refused.
struct Bits<'a> {
    input: &'a [u8],
    pos: usize,
    padding: usize,
    buf: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(input: &'a [u8]) -> Self {
        Self {
            input,
            pos: 0,
            padding: 0,
            buf: 0,
            count: 0,
        }
    }

    /// Top the buffer up to at least 56 bits; `None` once the stream has run
    /// a whole buffer past the end of its input.
    #[inline]
    fn refill(&mut self) -> Option<()> {
        if let Some(word) = self
            .input
            .get(self.pos..)
            .and_then(<[u8]>::first_chunk::<8>)
        {
            self.buf |= u64::from_le_bytes(*word) << self.count;
            self.pos += ((63 - self.count) >> 3) as usize;
            self.count |= 0x38;
            return Some(());
        }
        self.refill_tail()
    }

    #[cold]
    fn refill_tail(&mut self) -> Option<()> {
        while self.count <= 56 {
            let byte = if let Some(&byte) = self.input.get(self.pos) {
                self.pos += 1;
                byte
            } else {
                self.padding += 1;
                0
            };
            self.buf |= u64::from(byte) << self.count;
            self.count += 8;
        }
        (self.padding <= 8).then_some(())
    }

    #[inline]
    fn peek(&self, bits: u32) -> usize {
        usize::try_from(self.buf & ((1u64 << bits) - 1)).unwrap_or_default()
    }

    #[inline]
    fn consume(&mut self, bits: u32) {
        self.buf >>= bits;
        self.count -= bits;
    }

    #[inline]
    fn take(&mut self, bits: u32) -> usize {
        let value = self.peek(bits);
        self.consume(bits);
        value
    }

    #[inline]
    fn decode<const N: usize>(&mut self, table: &[u32; N], root: u32) -> u32 {
        let mut entry = table[self.peek(root)];
        if entry_kind(entry) == SUBTABLE {
            self.consume(root);
            entry = table[entry_value(entry) + self.peek(entry_extra(entry))];
        }
        self.consume(entry_bits(entry));
        entry
    }

    /// Input bytes the stream has touched so far, or `None` once it has
    /// consumed bits past the end of its input.
    fn used(&self) -> Option<usize> {
        let used = (self.pos + self.padding).checked_sub((self.count / 8) as usize)?;
        (used <= self.input.len()).then_some(used)
    }

    /// Drop the partial byte and restart byte-aligned at the first unread byte.
    fn align(&mut self) -> Option<usize> {
        let at = self.used()?;
        self.pos = at;
        self.padding = 0;
        self.buf = 0;
        self.count = 0;
        Some(at)
    }
}

/// Decode-table capacities: the root table plus the widest subtable for
/// every symbol that could need one (codes are at most 15 bits).
const LITLEN_TABLE: usize = (1 << LITLEN_ROOT) + 288 * (1 << (15 - LITLEN_ROOT));
const DISTANCE_TABLE: usize = (1 << DISTANCE_ROOT) + 32 * (1 << (15 - DISTANCE_ROOT));
const CODE_LENGTH_TABLE: usize = 1 << CODE_LENGTH_ROOT;

/// A decode table on the heap: the two larger ones outgrow a sensible stack frame.
fn decode_table<const N: usize>() -> Option<Box<[u32; N]>> {
    vec![INVALID; N].into_boxed_slice().try_into().ok()
}

struct Inflater<'a> {
    bits: Bits<'a>,
    litlen: Box<[u32; LITLEN_TABLE]>,
    distance: Box<[u32; DISTANCE_TABLE]>,
    code_length: [u32; CODE_LENGTH_TABLE],
}

impl<'a> Inflater<'a> {
    fn new(body: &'a [u8]) -> Option<Self> {
        Some(Self {
            bits: Bits::new(body),
            litlen: decode_table()?,
            distance: decode_table()?,
            code_length: [INVALID; CODE_LENGTH_TABLE],
        })
    }

    /// Inflate the whole stream into `out`, which it must fill exactly;
    /// returns the number of body bytes the stream used.
    fn run(mut self, out: &mut [u8]) -> Option<usize> {
        let mut pos = 0;
        loop {
            self.bits.refill()?;
            let last = self.bits.take(1) == 1;
            pos = match self.bits.take(2) {
                0 => self.stored(out, pos)?,
                1 => {
                    let fixed = fixed_litlen_lengths();
                    build_table(
                        &mut self.litlen[..],
                        &fixed,
                        LITLEN_ROOT,
                        false,
                        litlen_entry,
                    )?;
                    build_table(
                        &mut self.distance[..],
                        &[5; 32],
                        DISTANCE_ROOT,
                        false,
                        distance_entry,
                    )?;
                    self.block(out, pos)?
                }
                2 => {
                    self.dynamic()?;
                    self.block(out, pos)?
                }
                _ => return None,
            };
            if last {
                break;
            }
        }
        (pos == out.len()).then_some(())?;
        self.bits.used()
    }

    fn stored(&mut self, out: &mut [u8], pos: usize) -> Option<usize> {
        let input = self.bits.input;
        let at = self.bits.align()?;
        let &[l0, l1, n0, n1] = input.get(at..at + 4)? else {
            return None;
        };
        let length = u16::from_le_bytes([l0, l1]);
        if length != !u16::from_le_bytes([n0, n1]) {
            return None;
        }
        let start = at + 4;
        let end = pos + usize::from(length);
        out.get_mut(pos..end)?
            .copy_from_slice(input.get(start..start + usize::from(length))?);
        self.bits.pos = start + usize::from(length);
        Some(end)
    }

    fn dynamic(&mut self) -> Option<()> {
        let bits = &mut self.bits;
        bits.refill()?;
        let litlens = bits.take(5) + 257;
        let distances = bits.take(5) + 1;
        let code_lengths = bits.take(4) + 4;
        if litlens > 286 {
            return None;
        }
        let mut ordered = [0u8; 19];
        for &symbol in &CODE_LENGTH_ORDER[..code_lengths] {
            bits.refill()?;
            ordered[symbol] = bits.take(3).to_le_bytes()[0];
        }
        build_table(
            &mut self.code_length,
            &ordered,
            CODE_LENGTH_ROOT,
            false,
            code_length_entry,
        )?;
        let total = litlens + distances;
        let mut lengths = [0u8; 286 + 32];
        let mut at = 0;
        while at < total {
            bits.refill()?;
            let entry = bits.decode(&self.code_length, CODE_LENGTH_ROOT);
            if entry_kind(entry) != LITERAL {
                return None;
            }
            let (length, run) = match entry_value(entry) {
                16 => (*lengths.get(at.checked_sub(1)?)?, 3 + bits.take(2)),
                17 => (0, 3 + bits.take(3)),
                18 => (0, 11 + bits.take(7)),
                length => (u8::try_from(length).ok()?, 1),
            };
            if at + run > total {
                return None;
            }
            lengths[at..at + run].fill(length);
            at += run;
        }
        if lengths[256] == 0 {
            return None;
        }
        build_table(
            &mut self.litlen[..],
            &lengths[..litlens],
            LITLEN_ROOT,
            true,
            litlen_entry,
        )?;
        build_table(
            &mut self.distance[..],
            &lengths[litlens..total],
            DISTANCE_ROOT,
            true,
            distance_entry,
        )
    }

    /// Decode one Huffman-coded block into `out` from `pos`. After a refill
    /// the buffer holds at least 56 bits: three literals take at most 45, a
    /// length/distance pair at most 48.
    fn block(&mut self, out: &mut [u8], mut pos: usize) -> Option<usize> {
        let bits = &mut self.bits;
        let litlen = &*self.litlen;
        let distance = &*self.distance;
        loop {
            bits.refill()?;
            let mut entry = bits.decode(litlen, LITLEN_ROOT);
            if entry_kind(entry) == LITERAL {
                *out.get_mut(pos)? = entry.to_le_bytes()[2];
                pos += 1;
                entry = bits.decode(litlen, LITLEN_ROOT);
                if entry_kind(entry) == LITERAL {
                    *out.get_mut(pos)? = entry.to_le_bytes()[2];
                    pos += 1;
                    entry = bits.decode(litlen, LITLEN_ROOT);
                    if entry_kind(entry) == LITERAL {
                        *out.get_mut(pos)? = entry.to_le_bytes()[2];
                        pos += 1;
                        continue;
                    }
                }
                bits.refill()?;
            }
            match entry_kind(entry) {
                MATCH => {
                    let length = entry_value(entry) + bits.take(entry_extra(entry));
                    if length == MAX_MATCH && entry_extra(entry) != 0 {
                        return None;
                    }
                    let entry = bits.decode(distance, DISTANCE_ROOT);
                    if entry_kind(entry) != MATCH {
                        return None;
                    }
                    let back = entry_value(entry) + bits.take(entry_extra(entry));
                    pos = copy_match(out, pos, back, length)?;
                }
                END => return Some(pos),
                _ => return None,
            }
        }
    }
}

/// Append `length` bytes copied from `distance` bytes back; `None` when the
/// distance reaches before the start or the copy overruns the declared size.
#[inline]
fn copy_match(out: &mut [u8], pos: usize, distance: usize, length: usize) -> Option<usize> {
    let from = pos.checked_sub(distance)?;
    let end = pos + length;
    if end > out.len() {
        return None;
    }
    if distance >= 16 && end + 15 <= out.len() {
        let (mut src, mut dst) = (from, pos);
        while dst < end {
            out.copy_within(src..src + 16, dst);
            src += 16;
            dst += 16;
        }
    } else if distance >= 8 && end + 7 <= out.len() {
        let (mut src, mut dst) = (from, pos);
        while dst < end {
            out.copy_within(src..src + 8, dst);
            src += 8;
            dst += 8;
        }
    } else if distance >= length {
        out.copy_within(from..from + length, pos);
    } else if distance == 1 {
        let byte = out[from];
        out[pos..end].fill(byte);
    } else {
        let mut dst = pos;
        while dst < end {
            let run = (dst - from).min(end - dst);
            out.copy_within(from..from + run, dst);
            dst += run;
        }
    }
    Some(end)
}

const WINDOW: usize = 32_768;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: u32 = 15;
const MAX_CHAIN: usize = 128;
const GOOD_MATCH: usize = 8;
const LAZY_MATCH: usize = 16;
const NICE_MATCH: usize = 128;
const TOO_FAR: usize = 4096;
const BLOCK_SYMBOLS: usize = 16_384;
const STORED_MAX: usize = 65_535;
const NO_POSITION: usize = usize::MAX;

/// Index of the length code (symbol minus 257) for a match `length`.
fn length_code(length: usize) -> usize {
    match length {
        ..=10 => length - MIN_MATCH,
        MAX_MATCH => 28,
        _ => {
            let excess = length - MIN_MATCH;
            let log = excess.ilog2() as usize;
            4 * (log - 1) + ((excess >> (log - 2)) & 3)
        }
    }
}

/// Distance code for a match `distance`.
fn distance_code(distance: usize) -> usize {
    if distance <= 4 {
        distance - 1
    } else {
        let excess = distance - 1;
        let log = excess.ilog2() as usize;
        2 * log + ((excess >> (log - 1)) & 1)
    }
}

/// Length-limited Huffman code lengths for `freq`: an optimal tree whose
/// overlong codes are then redistributed (miniz's rule). At least two symbols
/// always get a code, so every emitted code is complete.
fn huffman_lengths(freq: &[u32], limit: usize, lengths: &mut [u8]) {
    lengths.fill(0);
    let mut leaves: Vec<(u32, usize)> = freq
        .iter()
        .enumerate()
        .filter(|&(_, &count)| count != 0)
        .map(|(symbol, &count)| (count, symbol))
        .collect();
    let mut filler = 0;
    while leaves.len() < 2 {
        if freq[filler] == 0 {
            leaves.push((1, filler));
        }
        filler += 1;
    }
    leaves.sort_unstable();
    let leaf_count = leaves.len();
    let nodes = 2 * leaf_count - 1;
    let mut weight: Vec<u64> = leaves.iter().map(|&(count, _)| u64::from(count)).collect();
    weight.resize(nodes, 0);
    let mut parent = vec![0usize; nodes];
    let (mut leaf, mut inner) = (0, leaf_count);
    for node in leaf_count..nodes {
        let mut children = [0usize; 2];
        for child in &mut children {
            if leaf < leaf_count && (inner >= node || weight[leaf] <= weight[inner]) {
                *child = leaf;
                leaf += 1;
            } else {
                *child = inner;
                inner += 1;
            }
        }
        weight[node] = weight[children[0]] + weight[children[1]];
        parent[children[0]] = node;
        parent[children[1]] = node;
    }
    let mut depth = vec![0usize; nodes];
    let mut count = vec![0usize; limit + 1];
    for node in (0..nodes - 1).rev() {
        depth[node] = depth[parent[node]] + 1;
    }
    for &leaf_depth in &depth[..leaf_count] {
        count[leaf_depth.min(limit)] += 1;
    }
    let mut total: usize = (1..=limit)
        .map(|length| count[length] << (limit - length))
        .sum();
    while total > 1 << limit {
        count[limit] -= 1;
        if let Some(length) = (1..limit).rev().find(|&length| count[length] != 0) {
            count[length] -= 1;
            count[length + 1] += 2;
        }
        total -= 1;
    }
    let mut frequent_first = leaves.iter().rev();
    for (length, &codes) in (1u8..).zip(&count[1..]) {
        for (_, symbol) in frequent_first.by_ref().take(codes) {
            lengths[*symbol] = length;
        }
    }
}

/// Bit-reversed canonical codes for `lengths`, ready for an LSB-first writer.
fn canonical_codes(lengths: &[u8], codes: &mut [u16]) {
    let mut count = [0u16; 16];
    for &length in lengths {
        count[usize::from(length)] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for length in 1..16 {
        code = (code + count[length - 1]) << 1;
        next[length] = code;
    }
    for (symbol, &length) in lengths.iter().enumerate() {
        if length != 0 {
            let length = usize::from(length);
            codes[symbol] = next[length].reverse_bits() >> (16 - length);
            next[length] += 1;
        }
    }
}

/// An LSB-first bit writer appending to a byte vector.
struct BitWriter {
    bytes: Vec<u8>,
    buf: u64,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, value: usize, bits: u8) {
        self.buf |= (value as u64) << self.count;
        self.count += u32::from(bits);
        while self.count >= 8 {
            self.bytes.push(self.buf.to_le_bytes()[0]);
            self.buf >>= 8;
            self.count -= 8;
        }
    }

    fn align(&mut self) {
        if self.count > 0 {
            self.bytes.push(self.buf.to_le_bytes()[0]);
            self.buf = 0;
            self.count = 0;
        }
    }
}

/// A run-length coded dynamic block header (RFC 1951 3.2.7).
struct DynamicHeader {
    litlens: usize,
    distances: usize,
    code_lengths: usize,
    runs: Vec<(usize, usize)>,
    lengths: [u8; 19],
    codes: [u16; 19],
    bits: usize,
}

impl DynamicHeader {
    fn new(litlen: &[u8], distance: &[u8]) -> Self {
        let used = |lengths: &[u8]| {
            lengths
                .iter()
                .rposition(|&length| length != 0)
                .map_or(0, |at| at + 1)
        };
        let litlens = used(litlen).max(257);
        let distances = used(distance).max(1);
        let all: Vec<u8> = litlen[..litlens]
            .iter()
            .chain(&distance[..distances])
            .copied()
            .collect();
        let runs = Self::runs(&all);
        let mut freq = [0u32; 19];
        for &(symbol, _) in &runs {
            freq[symbol] += 1;
        }
        let mut lengths = [0u8; 19];
        huffman_lengths(&freq, 7, &mut lengths);
        let mut codes = [0u16; 19];
        canonical_codes(&lengths, &mut codes);
        let code_lengths = CODE_LENGTH_ORDER
            .iter()
            .rposition(|&symbol| lengths[symbol] != 0)
            .map_or(0, |at| at + 1)
            .max(4);
        let mut bits = 5 + 5 + 4 + 3 * code_lengths;
        for &(symbol, _) in &runs {
            bits += usize::from(lengths[symbol] + Self::extra_bits(symbol));
        }
        Self {
            litlens,
            distances,
            code_lengths,
            runs,
            lengths,
            codes,
            bits,
        }
    }

    fn extra_bits(symbol: usize) -> u8 {
        match symbol {
            16 => 2,
            17 => 3,
            18 => 7,
            _ => 0,
        }
    }

    /// Code-length symbols with their extra-bit values: runs of a repeated
    /// length become 16, runs of zeros 17 or 18.
    fn runs(lengths: &[u8]) -> Vec<(usize, usize)> {
        let mut runs = Vec::new();
        let mut at = 0;
        while at < lengths.len() {
            let length = lengths[at];
            let mut run = lengths[at..]
                .iter()
                .take_while(|&&next| next == length)
                .count();
            at += run;
            if length == 0 {
                while run >= 11 {
                    let take = run.min(138);
                    runs.push((18, take - 11));
                    run -= take;
                }
                if run >= 3 {
                    runs.push((17, run - 3));
                    run = 0;
                }
            } else {
                runs.push((usize::from(length), 0));
                run -= 1;
                while run >= 3 {
                    let take = run.min(6);
                    runs.push((16, take - 3));
                    run -= take;
                }
            }
            runs.extend(std::iter::repeat_n((usize::from(length), 0), run));
        }
        runs
    }

    fn write(&self, out: &mut BitWriter) {
        out.put(self.litlens - 257, 5);
        out.put(self.distances - 1, 5);
        out.put(self.code_lengths - 4, 4);
        for &symbol in &CODE_LENGTH_ORDER[..self.code_lengths] {
            out.put(usize::from(self.lengths[symbol]), 3);
        }
        for &(symbol, extra) in &self.runs {
            out.put(usize::from(self.codes[symbol]), self.lengths[symbol]);
            out.put(extra, Self::extra_bits(symbol));
        }
    }
}

/// A deterministic LZ77 + Huffman compressor in the shape of zlib's level 6:
/// hash chains over the 32 KiB window, lazy matching, and a per-block choice
/// of stored, fixed or dynamic coding, whichever is smallest.
struct Deflater<'a> {
    data: &'a [u8],
    head: Vec<usize>,
    prev: Vec<usize>,
    symbols: Vec<u32>,
    litlen_freq: [u32; 286],
    distance_freq: [u32; 30],
    start: usize,
    covered: usize,
    out: BitWriter,
}

impl<'a> Deflater<'a> {
    fn new(data: &'a [u8], header: Vec<u8>) -> Self {
        Self {
            data,
            head: vec![NO_POSITION; 1 << HASH_BITS],
            prev: vec![NO_POSITION; WINDOW],
            symbols: Vec::with_capacity(BLOCK_SYMBOLS),
            litlen_freq: [0; 286],
            distance_freq: [0; 30],
            start: 0,
            covered: 0,
            out: BitWriter {
                bytes: header,
                buf: 0,
                count: 0,
            },
        }
    }

    fn run(mut self) -> Vec<u8> {
        let data = self.data;
        let mut at = 0;
        let mut previous = (MIN_MATCH - 1, 0);
        let mut pending = false;
        while at < data.len() {
            self.insert(at);
            let mut current = (MIN_MATCH - 1, 0);
            if previous.0 < LAZY_MATCH {
                let chain = if previous.0 >= GOOD_MATCH {
                    MAX_CHAIN / 4
                } else {
                    MAX_CHAIN
                };
                current = self.longest(at, previous.0, chain);
                if current.0 == MIN_MATCH && current.1 > TOO_FAR {
                    current.0 = MIN_MATCH - 1;
                }
            }
            if previous.0 >= MIN_MATCH && current.0 <= previous.0 {
                let end = at - 1 + previous.0;
                self.push_match(previous.0, previous.1);
                for skipped in at + 1..end {
                    self.insert(skipped);
                }
                at = end;
                pending = false;
                previous = (MIN_MATCH - 1, 0);
            } else {
                if pending {
                    self.push_literal(data[at - 1]);
                }
                pending = true;
                previous = current;
                at += 1;
            }
        }
        if pending {
            self.push_literal(data[data.len() - 1]);
        }
        self.flush(true);
        self.out.align();
        self.out.bytes
    }

    fn insert(&mut self, at: usize) {
        if let Some(&[a, b, c]) = self.data.get(at..at + MIN_MATCH) {
            let hash = (u32::from_le_bytes([a, b, c, 0]).wrapping_mul(0x9e37_79b1)
                >> (32 - HASH_BITS)) as usize;
            self.prev[at % WINDOW] = self.head[hash];
            self.head[hash] = at;
        }
    }

    /// The longest match at `at` longer than `previous` within `chain`
    /// candidates, as `(length, distance)`; `(previous, 0)` when none is.
    fn longest(&self, at: usize, previous: usize, mut chain: usize) -> (usize, usize) {
        let data = self.data;
        let limit = (data.len() - at).min(MAX_MATCH);
        let mut best = (previous.max(MIN_MATCH - 1), 0);
        if limit < MIN_MATCH || best.0 >= limit {
            return best;
        }
        let mut candidate = self.prev[at % WINDOW];
        while candidate != NO_POSITION && at - candidate <= WINDOW && chain > 0 {
            if data[candidate + best.0] == data[at + best.0] {
                let length = common_prefix(data, candidate, at, limit);
                if length > best.0 {
                    best = (length, at - candidate);
                    if length >= NICE_MATCH.min(limit) {
                        break;
                    }
                }
            }
            let next = self.prev[candidate % WINDOW];
            if next >= candidate {
                break;
            }
            candidate = next;
            chain -= 1;
        }
        best
    }

    fn push_literal(&mut self, byte: u8) {
        self.symbols.push(u32::from(byte));
        self.litlen_freq[usize::from(byte)] += 1;
        self.covered += 1;
        if self.symbols.len() == BLOCK_SYMBOLS {
            self.flush(false);
        }
    }

    fn push_match(&mut self, length: usize, distance: usize) {
        self.symbols
            .push(u32::try_from((distance << 9) | length).unwrap_or_default());
        self.litlen_freq[257 + length_code(length)] += 1;
        self.distance_freq[distance_code(distance)] += 1;
        self.covered += length;
        if self.symbols.len() == BLOCK_SYMBOLS {
            self.flush(false);
        }
    }

    /// Bits the block's symbols take under the given code lengths.
    fn data_bits(&self, litlen: &[u8], distance: &[u8]) -> usize {
        let mut bits = 0;
        for (symbol, &count) in self.litlen_freq.iter().enumerate() {
            let extra = symbol.checked_sub(257).map_or(0, |code| LENGTH_EXTRA[code]);
            bits += count as usize * usize::from(litlen[symbol] + extra);
        }
        for (symbol, &count) in self.distance_freq.iter().enumerate() {
            bits += count as usize * usize::from(distance[symbol] + DISTANCE_EXTRA[symbol]);
        }
        bits
    }

    fn flush(&mut self, last: bool) {
        self.litlen_freq[256] += 1;
        let mut litlen = [0u8; 286];
        huffman_lengths(&self.litlen_freq, 15, &mut litlen);
        let mut distance = [0u8; 30];
        huffman_lengths(&self.distance_freq, 15, &mut distance);
        let header = DynamicHeader::new(&litlen, &distance);
        let fixed_litlen = fixed_litlen_lengths();
        let dynamic_bits = header.bits + self.data_bits(&litlen, &distance);
        let fixed_bits = self.data_bits(&fixed_litlen[..286], &[5; 30]);
        let raw = &self.data[self.start..self.covered];
        let padding = (8 - (self.out.count as usize + 3) % 8) % 8;
        let later_chunks = raw.len().saturating_sub(1) / STORED_MAX;
        let stored_bits = padding + 32 + later_chunks * 40 + raw.len() * 8;
        let final_bit = usize::from(last);
        if !raw.is_empty() && stored_bits < dynamic_bits.min(fixed_bits) {
            let chunks = raw.chunks(STORED_MAX);
            let count = chunks.len();
            for (index, chunk) in chunks.enumerate() {
                self.out.put(usize::from(last && index + 1 == count), 3);
                self.out.align();
                let length = u16::try_from(chunk.len()).unwrap_or(u16::MAX);
                self.out.bytes.extend_from_slice(&length.to_le_bytes());
                self.out.bytes.extend_from_slice(&(!length).to_le_bytes());
                self.out.bytes.extend_from_slice(chunk);
            }
        } else if fixed_bits <= dynamic_bits {
            self.out.put(final_bit | (1 << 1), 3);
            self.write_symbols(&fixed_litlen, &[5; 30]);
        } else {
            self.out.put(final_bit | (2 << 1), 3);
            header.write(&mut self.out);
            self.write_symbols(&litlen, &distance);
        }
        self.symbols.clear();
        self.litlen_freq = [0; 286];
        self.distance_freq = [0; 30];
        self.start = self.covered;
    }

    fn write_symbols(&mut self, litlen: &[u8], distance: &[u8]) {
        let mut litlen_codes = [0u16; 288];
        canonical_codes(litlen, &mut litlen_codes[..litlen.len()]);
        let mut distance_codes = [0u16; 30];
        canonical_codes(distance, &mut distance_codes);
        let out = &mut self.out;
        for &symbol in &self.symbols {
            let back = (symbol >> 9) as usize;
            if back == 0 {
                let byte = (symbol & 0xff) as usize;
                out.put(usize::from(litlen_codes[byte]), litlen[byte]);
                continue;
            }
            let length = (symbol & 0x1ff) as usize;
            let code = length_code(length);
            out.put(usize::from(litlen_codes[257 + code]), litlen[257 + code]);
            out.put(length - usize::from(LENGTH_BASE[code]), LENGTH_EXTRA[code]);
            let code = distance_code(back);
            out.put(usize::from(distance_codes[code]), distance[code]);
            out.put(
                back - usize::from(DISTANCE_BASE[code]),
                DISTANCE_EXTRA[code],
            );
        }
        out.put(usize::from(litlen_codes[256]), litlen[256]);
    }
}

/// Length of the common prefix of `data[a..]` and `data[b..]`, at most `limit`.
fn common_prefix(data: &[u8], a: usize, b: usize, limit: usize) -> usize {
    let mut length = 0;
    while length + 8 <= limit {
        let (Some(x), Some(y)) = (
            data[a + length..].first_chunk::<8>(),
            data[b + length..].first_chunk::<8>(),
        ) else {
            break;
        };
        let diff = u64::from_le_bytes(*x) ^ u64::from_le_bytes(*y);
        if diff != 0 {
            return length + (diff.trailing_zeros() / 8) as usize;
        }
        length += 8;
    }
    while length < limit && data[a + length] == data[b + length] {
        length += 1;
    }
    length
}
