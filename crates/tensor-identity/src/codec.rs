//! Canonical snapshot bytes and shared binary cursor primitives.

use crate::evidence::Evidence;
use crate::index::Index;
use crate::intern::Interner;
use crate::orbit::{Ambiguity, Event, Orbit, OrbitId, Worldline};
use crate::reference::Reference;
use crate::relation::{Family, Relation};
use core::fmt;
use core::ops::Range;

const MAGIC: &[u8; 4] = b"TAID";
const VERSION: u16 = 9;

/// Shared little-endian snapshot encoding/decoding helpers for identity, index,
/// relation and receipt layers.
pub mod wire {
    use crate::evidence::{Channel, Evidence, Grade};
    use crate::orbit::OrbitId;
    use core::ops::Range;

    /// Saturating `usize -> u32` length tag.
    #[must_use]
    pub fn count(value: usize) -> u32 {
        u32::try_from(value).unwrap_or(u32::MAX)
    }

    /// Append one byte.
    pub fn put_u8(out: &mut Vec<u8>, value: u8) {
        out.push(value);
    }

    /// Append little-endian `u16`.
    pub fn put_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    /// Append little-endian `u32`.
    pub fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    /// Append little-endian `u128`.
    pub fn put_u128(out: &mut Vec<u8>, value: u128) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    /// Append `u32`-prefixed byte slice.
    pub fn put_bytes(out: &mut Vec<u8>, value: &[u8]) {
        put_u32(out, count(value.len()));
        out.extend_from_slice(value);
    }

    /// Append `u32`-prefixed UTF-8 string.
    pub fn put_str(out: &mut Vec<u8>, value: &str) {
        put_bytes(out, value.as_bytes());
    }

    /// Append `(u64, u64)` byte span.
    pub fn put_span(out: &mut Vec<u8>, span: &Range<usize>) {
        out.extend_from_slice(&(span.start as u64).to_le_bytes());
        out.extend_from_slice(&(span.end as u64).to_le_bytes());
    }

    /// Append canonical `(grade, channel, span)` evidence triple.
    pub fn put_evidence(out: &mut Vec<u8>, evidence: &Evidence) {
        put_u8(out, evidence.grade().to_byte());
        put_u8(out, evidence.channel().to_byte());
        put_span(out, &evidence.span());
    }

    /// Checked little-endian byte cursor.
    pub struct Cursor<'a> {
        data: &'a [u8],
        pos: usize,
        truncated: &'static str,
    }

    impl<'a> Cursor<'a> {
        /// Borrow `data`, reporting `truncated` when a slice read runs past end.
        #[must_use]
        pub const fn new(data: &'a [u8], truncated: &'static str) -> Self {
            Self { data, pos: 0, truncated }
        }

        /// Current byte offset.
        #[must_use]
        pub const fn pos(&self) -> usize {
            self.pos
        }

        /// Unread byte count.
        #[must_use]
        pub const fn remaining(&self) -> usize {
            self.data.len().saturating_sub(self.pos)
        }

        /// Consume `len` bytes.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than `len` bytes remain or `len` overflows.
        pub fn take(&mut self, len: usize) -> Result<&'a [u8], &'static str> {
            let end = self.pos.checked_add(len).ok_or("length overflow")?;
            let slice = self.data.get(self.pos..end).ok_or(self.truncated)?;
            self.pos = end;
            Ok(slice)
        }

        /// Consume fixed-size byte array.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than `N` bytes remain.
        pub fn array<const N: usize>(&mut self) -> Result<[u8; N], &'static str> {
            let slice = self.take(N)?;
            let mut out = [0_u8; N];
            out.copy_from_slice(slice);
            Ok(out)
        }

        /// Consume one byte.
        ///
        /// # Errors
        ///
        /// Returns an error message if no bytes remain.
        pub fn u8(&mut self) -> Result<u8, &'static str> {
            Ok(self.take(1)?[0])
        }

        /// Consume little-endian `u16`.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than 2 bytes remain.
        pub fn u16(&mut self) -> Result<u16, &'static str> {
            Ok(u16::from_le_bytes(self.array::<2>()?))
        }

        /// Consume little-endian `u32`.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than 4 bytes remain.
        pub fn u32(&mut self) -> Result<u32, &'static str> {
            Ok(u32::from_le_bytes(self.array::<4>()?))
        }

        /// Consume little-endian `u64`.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than 8 bytes remain.
        pub fn u64(&mut self) -> Result<u64, &'static str> {
            Ok(u64::from_le_bytes(self.array::<8>()?))
        }

        /// Consume little-endian `u128`.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than 16 bytes remain.
        pub fn u128(&mut self) -> Result<u128, &'static str> {
            Ok(u128::from_le_bytes(self.array::<16>()?))
        }

        /// Consume `OrbitId`.
        ///
        /// # Errors
        ///
        /// Returns an error message if fewer than 16 bytes remain.
        pub fn orbit_id(&mut self) -> Result<OrbitId, &'static str> {
            Ok(OrbitId::from_bits(self.u128()?))
        }

        /// Consume `u32`-prefixed byte slice.
        ///
        /// # Errors
        ///
        /// Returns an error message if the length prefix or payload is truncated.
        pub fn bytes(&mut self) -> Result<&'a [u8], &'static str> {
            let len = self.u32()? as usize;
            self.take(len)
        }

        /// Consume `u32`-prefixed UTF-8 slice.
        ///
        /// # Errors
        ///
        /// Returns an error message if truncated or invalid UTF-8.
        pub fn text(&mut self) -> Result<&'a str, &'static str> {
            let bytes = self.bytes()?;
            core::str::from_utf8(bytes).map_err(|_| "invalid utf-8")
        }

        /// Consume `u32`-prefixed boxed UTF-8 string.
        ///
        /// # Errors
        ///
        /// Returns an error message if truncated or invalid UTF-8.
        pub fn string(&mut self) -> Result<Box<str>, &'static str> {
            self.text().map(Into::into)
        }

        /// Consume `u32` item count bounded by `minimum` bytes per item.
        ///
        /// # Errors
        ///
        /// Returns an error message if truncated or `count * minimum` exceeds remaining bytes.
        pub fn count(&mut self, minimum: usize) -> Result<usize, &'static str> {
            let value = self.u32()? as usize;
            if minimum != 0 && value > self.remaining() / minimum {
                return Err("count exceeds remaining bytes");
            }
            Ok(value)
        }

        /// Consume `(u64, u64)` span bounded by `source_len`.
        ///
        /// # Errors
        ///
        /// Returns an error message if truncated, reversed, or beyond `source_len`.
        pub fn span(&mut self, source_len: u32) -> Result<Range<usize>, &'static str> {
            let start = self.u64()?;
            let end = self.u64()?;
            if start > end || end > u64::from(source_len) {
                return Err("span outside source");
            }
            let start = usize::try_from(start).map_err(|_| "span outside source")?;
            let end = usize::try_from(end).map_err(|_| "span outside source")?;
            Ok(start..end)
        }

        /// Consume evidence bounded by `source_len`.
        ///
        /// # Errors
        ///
        /// Returns an error message if the grade, channel, or span is invalid.
        pub fn evidence(&mut self, source_len: u32) -> Result<Evidence, &'static str> {
            let grade = Grade::from_byte(self.u8()?).ok_or("unknown evidence grade")?;
            let channel = Channel::from_byte(self.u8()?).ok_or("unknown evidence channel")?;
            Ok(Evidence::from_parts(grade, channel, self.span(source_len)?))
        }

        /// Consume evidence whose span only requires `start <= end`.
        ///
        /// # Errors
        ///
        /// Returns an error message if the grade, channel, or span is invalid.
        pub fn evidence_unbounded(&mut self) -> Result<Evidence, &'static str> {
            let grade = Grade::from_byte(self.u8()?).ok_or("unknown evidence grade")?;
            let channel = Channel::from_byte(self.u8()?).ok_or("unknown evidence channel")?;
            let start = usize::try_from(self.u64()?).map_err(|_| "evidence span overflow")?;
            let end = usize::try_from(self.u64()?).map_err(|_| "evidence span overflow")?;
            if start > end {
                return Err("evidence span is reversed");
            }
            Ok(Evidence::from_parts(grade, channel, start..end))
        }
    }
}

use wire::{count, put_evidence, put_span, put_str, put_u8, put_u16, put_u32, put_u128, Cursor};

/// Why snapshot bytes were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    offset: usize,
    reason: &'static str,
}

impl DecodeError {
    fn new(offset: usize, reason: &'static str) -> Self {
        Self { offset, reason }
    }

    /// Byte offset where decoding stopped.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// Stable reason.
    #[must_use]
    pub const fn reason(&self) -> &'static str {
        self.reason
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.reason, self.offset)
    }
}

impl std::error::Error for DecodeError {}

struct Reader<'a>(Cursor<'a>);

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self(Cursor::new(data, "truncated snapshot"))
    }
    const fn pos(&self) -> usize {
        self.0.pos()
    }
    const fn remaining(&self) -> usize {
        self.0.remaining()
    }
    fn map<T>(&mut self, f: impl FnOnce(&mut Cursor<'a>) -> Result<T, &'static str>) -> Result<T, DecodeError> {
        f(&mut self.0).map_err(|reason| DecodeError::new(self.0.pos(), reason))
    }
    fn take(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        self.map(|c| c.take(len))
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        self.map(Cursor::array::<N>)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> {
        self.map(Cursor::u8)
    }
    fn u16(&mut self) -> Result<u16, DecodeError> {
        self.map(Cursor::u16)
    }
    fn u32(&mut self) -> Result<u32, DecodeError> {
        self.map(Cursor::u32)
    }
    fn u128(&mut self) -> Result<u128, DecodeError> {
        self.map(Cursor::u128)
    }
    fn string(&mut self) -> Result<Box<str>, DecodeError> {
        self.map(Cursor::string)
    }
    fn count(&mut self, minimum: usize) -> Result<usize, DecodeError> {
        self.map(|c| c.count(minimum))
    }
    fn span(&mut self, source_len: u32) -> Result<Range<usize>, DecodeError> {
        self.map(|c| c.span(source_len))
    }
    fn evidence(&mut self, source_len: u32) -> Result<Evidence, DecodeError> {
        self.map(|c| c.evidence(source_len))
    }
}

struct BufferedHasher<'a> {
    hasher: &'a mut tensor_digest::Hasher,
    buf: [u8; 512],
    used: usize,
}

impl<'a> BufferedHasher<'a> {
    fn new(hasher: &'a mut tensor_digest::Hasher) -> Self {
        Self {
            hasher,
            buf: [0; 512],
            used: 0,
        }
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        if bytes.len() <= self.buf.len() - self.used {
            self.buf[self.used..self.used + bytes.len()].copy_from_slice(bytes);
            self.used += bytes.len();
            return;
        }
        if self.used > 0 {
            self.hasher.update(&self.buf[..self.used]);
            self.used = 0;
        }
        if bytes.len() >= self.buf.len() {
            self.hasher.update(bytes);
        } else {
            self.buf[..bytes.len()].copy_from_slice(bytes);
            self.used = bytes.len();
        }
    }

    #[inline]
    fn u8(&mut self, value: u8) {
        self.write(&[value]);
    }

    #[inline]
    fn u16(&mut self, value: u16) {
        self.write(&value.to_le_bytes());
    }

    #[inline]
    fn u32(&mut self, value: u32) {
        self.write(&value.to_le_bytes());
    }

    #[inline]
    fn u128(&mut self, value: u128) {
        self.write(&value.to_le_bytes());
    }

    #[inline]
    fn bytes(&mut self, value: &[u8]) {
        self.u32(count(value.len()));
        self.write(value);
    }

    #[inline]
    fn str(&mut self, value: &str) {
        self.bytes(value.as_bytes());
    }

    #[inline]
    fn span(&mut self, span: &Range<usize>) {
        let mut tmp = [0u8; 16];
        tmp[..8].copy_from_slice(&(span.start as u64).to_le_bytes());
        tmp[8..].copy_from_slice(&(span.end as u64).to_le_bytes());
        self.write(&tmp);
    }

    #[inline]
    fn evidence(&mut self, evidence: &Evidence) {
        let span = evidence.span();
        let mut tmp = [0u8; 18];
        tmp[0] = evidence.grade().to_byte();
        tmp[1] = evidence.channel().to_byte();
        tmp[2..10].copy_from_slice(&(span.start as u64).to_le_bytes());
        tmp[10..18].copy_from_slice(&(span.end as u64).to_le_bytes());
        self.write(&tmp);
    }

    fn flush(self) {
        if self.used > 0 {
            self.hasher.update(&self.buf[..self.used]);
        }
    }
}

impl Index {
    /// Exact byte length of [`Self::encode`] without allocating.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        let mut len = 4 + 2 + 2;
        len += 4 + self.language.len();
        len += 32;
        len += 4 + self.file.len();
        len += 4 + 32 + 4;
        len += 4 + self.source_bytes.len();
        len += 4;
        for orbit in &self.orbits {
            len += 16
                + (4 + orbit.kind().len())
                + (4 + orbit.name().len())
                + (4 + orbit.scope().len())
                + (4 + orbit.slot().len())
                + 16
                + 16
                + 18;
        }
        len += 4 + self.retired.len() * 16;
        len += 4;
        for reference in &self.references {
            len += (4 + reference.kind().len())
                + (4 + reference.name().len())
                + (4 + reference.scope().len())
                + 16
                + 16;
        }
        len += 4;
        for relation in &self.relations {
            len += 1
                + 16
                + if relation.source().is_some() { 17 } else { 1 }
                + (4 + relation.name().len())
                + 16
                + 16
                + 18;
        }
        len += 4;
        for line in &self.worldlines {
            len += 16 + 4 + line.events().len();
        }
        len += 4;
        for ambiguity in &self.ambiguities {
            len += (4 + ambiguity.name().len())
                + (4 + ambiguity.scope().len())
                + 16
                + 4
                + ambiguity.candidates().len() * 16;
        }
        len
    }

    /// Stream the exact canonical bytes of [`Self::encode`] into `hasher`
    /// without heap allocation.
    pub fn hash_canonical(&self, hasher: &mut tensor_digest::Hasher) {
        let mut h = BufferedHasher::new(hasher);
        h.write(MAGIC);
        h.u16(VERSION);
        h.u16(0);
        h.str(&self.language);
        h.write(&self.language_digest);
        h.str(&self.file);
        h.u32(self.epoch);
        h.write(&self.source);
        h.u32(self.source_len);
        h.bytes(&self.source_bytes);
        h.u32(count(self.orbits.len()));
        for orbit in &self.orbits {
            h.u128(orbit.id().bits());
            h.str(orbit.kind());
            h.str(orbit.name());
            h.str(orbit.scope());
            h.str(orbit.slot());
            h.span(&orbit.name_span());
            h.span(&orbit.span());
            h.evidence(orbit.evidence());
        }
        h.u32(count(self.retired.len()));
        for id in &self.retired {
            h.u128(id.bits());
        }
        h.u32(count(self.references.len()));
        for reference in &self.references {
            h.str(reference.kind());
            h.str(reference.name());
            h.str(reference.scope());
            h.span(&reference.span());
            h.span(&reference.name_span());
        }
        h.u32(count(self.relations.len()));
        for relation in &self.relations {
            h.u8(match relation.family() {
                Family::Bind => 0,
                Family::Invoke => 1,
            });
            h.u128(relation.target().bits());
            match relation.source() {
                Some(source) => {
                    h.u8(1);
                    h.u128(source.bits());
                }
                None => h.u8(0),
            }
            h.str(relation.name());
            h.span(&relation.span());
            h.span(&relation.name_span());
            h.evidence(relation.evidence());
        }
        h.u32(count(self.worldlines.len()));
        for line in &self.worldlines {
            h.u128(line.id().bits());
            h.u32(count(line.events().len()));
            for event in line.events() {
                h.u8(event.to_byte());
            }
        }
        h.u32(count(self.ambiguities.len()));
        for ambiguity in &self.ambiguities {
            h.str(ambiguity.name());
            h.str(ambiguity.scope());
            h.span(&ambiguity.span());
            h.u32(count(ambiguity.candidates().len()));
            for id in ambiguity.candidates() {
                h.u128(id.bits());
            }
        }
        h.flush();
    }

    /// Encode canonically. Equal indexes produce identical bytes.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(MAGIC);
        put_u16(&mut out, VERSION);
        put_u16(&mut out, 0);
        put_str(&mut out, &self.language);
        out.extend_from_slice(&self.language_digest);
        put_str(&mut out, &self.file);
        put_u32(&mut out, self.epoch);
        out.extend_from_slice(&self.source);
        put_u32(&mut out, self.source_len);
        put_u32(&mut out, count(self.source_bytes.len()));
        out.extend_from_slice(&self.source_bytes);
        put_u32(&mut out, count(self.orbits.len()));
        for orbit in &self.orbits {
            put_u128(&mut out, orbit.id().bits());
            put_str(&mut out, orbit.kind());
            put_str(&mut out, orbit.name());
            put_str(&mut out, orbit.scope());
            put_str(&mut out, orbit.slot());
            put_span(&mut out, &orbit.name_span());
            put_span(&mut out, &orbit.span());
            put_evidence(&mut out, orbit.evidence());
        }
        put_u32(&mut out, count(self.retired.len()));
        for id in &self.retired {
            put_u128(&mut out, id.bits());
        }
        put_u32(&mut out, count(self.references.len()));
        for reference in &self.references {
            put_str(&mut out, reference.kind());
            put_str(&mut out, reference.name());
            put_str(&mut out, reference.scope());
            put_span(&mut out, &reference.span());
            put_span(&mut out, &reference.name_span());
        }
        put_u32(&mut out, count(self.relations.len()));
        for relation in &self.relations {
            put_u8(
                &mut out,
                match relation.family() {
                    Family::Bind => 0,
                    Family::Invoke => 1,
                },
            );
            put_u128(&mut out, relation.target().bits());
            match relation.source() {
                Some(source) => {
                    put_u8(&mut out, 1);
                    put_u128(&mut out, source.bits());
                }
                None => put_u8(&mut out, 0),
            }
            put_str(&mut out, relation.name());
            put_span(&mut out, &relation.span());
            put_span(&mut out, &relation.name_span());
            put_evidence(&mut out, relation.evidence());
        }
        put_u32(&mut out, count(self.worldlines.len()));
        for line in &self.worldlines {
            put_u128(&mut out, line.id().bits());
            put_u32(&mut out, count(line.events().len()));
            for event in line.events() {
                put_u8(&mut out, event.to_byte());
            }
        }
        put_u32(&mut out, count(self.ambiguities.len()));
        for ambiguity in &self.ambiguities {
            put_str(&mut out, ambiguity.name());
            put_str(&mut out, ambiguity.scope());
            put_span(&mut out, &ambiguity.span());
            put_u32(&mut out, count(ambiguity.candidates().len()));
            for id in ambiguity.candidates() {
                put_u128(&mut out, id.bits());
            }
        }
        out
    }

    /// Decode canonical bytes. A trailing byte, bad enum, out-of-range span or
    /// truncated section is refused rather than partially accepted.
    ///
    /// # Errors
    ///
    /// Returns [`DecodeError`] if `bytes` are truncated, malformed, or violate snapshot invariants.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != MAGIC {
            return Err(DecodeError::new(0, "not an identity snapshot"));
        }
        if r.u16()? != VERSION {
            return Err(DecodeError::new(4, "unsupported snapshot version"));
        }
        if r.u16()? != 0 {
            return Err(DecodeError::new(6, "unsupported snapshot flags"));
        }
        let language = r.string()?;
        let language_digest = r.array::<32>()?;
        let file = r.string()?;
        let epoch = r.u32()?;
        let source = r.array::<32>()?;
        let source_len = r.u32()?;
        let source_size = r.u32()? as usize;
        let source_bytes = r.take(source_size)?;
        if source_bytes.len() != source_len as usize || crate::sha256(source_bytes) != source {
            return Err(DecodeError::new(
                r.pos(),
                "source bytes disagree with their digest",
            ));
        }
        let source_bytes: Box<[u8]> = source_bytes.into();
        let mut interner = Interner::default();
        let orbits = decode_orbits(&mut r, source_len, &mut interner)?;
        let retired = decode_retired(&mut r)?;
        let references = decode_references(&mut r, source_len, &mut interner)?;
        let relations = decode_relations(&mut r, source_len, &mut interner)?;
        let worldlines = decode_worldlines(&mut r)?;
        let ambiguities = decode_ambiguities(&mut r, source_len, &mut interner)?;
        if r.remaining() != 0 {
            return Err(DecodeError::new(r.pos(), "trailing bytes"));
        }
        let index = Self {
            language,
            language_digest,
            file,
            epoch,
            source,
            source_len,
            source_bytes,
            orbits,
            retired,
            references,
            relations,
            worldlines,
            ambiguities,
        };
        index.validate()?;
        Ok(index)
    }

    fn validate(&self) -> Result<(), DecodeError> {
        if self.source_bytes.len() != self.source_len as usize
            || crate::sha256(&self.source_bytes) != self.source
        {
            return Err(DecodeError::new(
                0,
                "source bytes disagree with their digest",
            ));
        }
        let by_id = self.validate_orbits()?;
        let retired = self.validate_retired(&by_id)?;
        self.validate_relations(&by_id)?;
        self.validate_references()?;
        self.validate_worldlines(&by_id, &retired)?;
        self.validate_ambiguities(&by_id, &retired)?;
        Ok(())
    }

    fn validate_orbits(&self) -> Result<std::collections::BTreeMap<OrbitId, &Orbit>, DecodeError> {
        let by_id: std::collections::BTreeMap<_, _> = self
            .orbits
            .iter()
            .map(|orbit| (orbit.id(), orbit))
            .collect();
        if by_id.len() != self.orbits.len() {
            return Err(DecodeError::new(0, "duplicate orbit identity"));
        }
        for orbit in &self.orbits {
            if self
                .source_bytes
                .get(orbit.name_span())
                .and_then(|bytes| core::str::from_utf8(bytes).ok())
                != Some(orbit.name())
            {
                return Err(DecodeError::new(
                    0,
                    "orbit name disagrees with its source span",
                ));
            }
        }
        Ok(by_id)
    }

    fn validate_retired(
        &self,
        by_id: &std::collections::BTreeMap<OrbitId, &Orbit>,
    ) -> Result<std::collections::BTreeSet<OrbitId>, DecodeError> {
        let retired: std::collections::BTreeSet<_> = self.retired.iter().copied().collect();
        if retired.len() != self.retired.len() {
            return Err(DecodeError::new(0, "duplicate retired identity"));
        }
        if retired.iter().any(|id| by_id.contains_key(id)) {
            return Err(DecodeError::new(0, "retired identity is also live"));
        }
        Ok(retired)
    }

    fn validate_relations(
        &self,
        by_id: &std::collections::BTreeMap<OrbitId, &Orbit>,
    ) -> Result<(), DecodeError> {
        for relation in &self.relations {
            if self
                .source_bytes
                .get(relation.name_span())
                .and_then(|bytes| core::str::from_utf8(bytes).ok())
                != Some(relation.name())
            {
                return Err(DecodeError::new(
                    0,
                    "relation name disagrees with its source span",
                ));
            }
            let Some(target) = by_id.get(&relation.target()) else {
                return Err(DecodeError::new(0, "relation target is not an orbit"));
            };
            if target.name() != relation.name() {
                return Err(DecodeError::new(
                    0,
                    "relation name disagrees with its target",
                ));
            }
            if relation
                .source()
                .is_some_and(|source| !by_id.contains_key(&source))
            {
                return Err(DecodeError::new(0, "relation source is not an orbit"));
            }
            if relation.name_span().start < relation.span().start
                || relation.name_span().end > relation.span().end
            {
                return Err(DecodeError::new(
                    0,
                    "relation name span is outside its role span",
                ));
            }
        }
        Ok(())
    }

    fn validate_references(&self) -> Result<(), DecodeError> {
        for reference in &self.references {
            if self
                .source_bytes
                .get(reference.name_span())
                .and_then(|bytes| core::str::from_utf8(bytes).ok())
                != Some(reference.name())
            {
                return Err(DecodeError::new(
                    0,
                    "reference name disagrees with its source span",
                ));
            }
            if reference.name_span().start < reference.span().start
                || reference.name_span().end > reference.span().end
            {
                return Err(DecodeError::new(
                    0,
                    "reference name span is outside its role span",
                ));
            }
        }
        Ok(())
    }

    fn validate_worldlines(
        &self,
        by_id: &std::collections::BTreeMap<OrbitId, &Orbit>,
        retired: &std::collections::BTreeSet<OrbitId>,
    ) -> Result<(), DecodeError> {
        let mut lines = std::collections::BTreeSet::new();
        for line in &self.worldlines {
            if !lines.insert(line.id()) {
                return Err(DecodeError::new(0, "duplicate worldline identity"));
            }
            if line.events().first() != Some(&Event::Birth) {
                return Err(DecodeError::new(0, "worldline does not begin with birth"));
            }
            for (position, event) in line.events().iter().enumerate() {
                if position > 0 && *event == Event::Birth {
                    return Err(DecodeError::new(0, "worldline repeats birth"));
                }
                if position > 0 && line.events()[position - 1] == Event::Retire {
                    return Err(DecodeError::new(0, "worldline has events after retire"));
                }
            }
        }
        for orbit in &self.orbits {
            if !lines.contains(&orbit.id()) {
                return Err(DecodeError::new(0, "live orbit has no worldline"));
            }
        }
        for id in retired {
            if !lines.contains(id) {
                return Err(DecodeError::new(0, "retired identity has no worldline"));
            }
        }
        for line in &self.worldlines {
            let ends_retired = line.events().last() == Some(&Event::Retire);
            if by_id.contains_key(&line.id()) {
                if ends_retired {
                    return Err(DecodeError::new(0, "live orbit worldline ends retired"));
                }
            } else if !ends_retired {
                return Err(DecodeError::new(
                    0,
                    "non-live worldline does not end retired",
                ));
            } else if !retired.contains(&line.id()) {
                return Err(DecodeError::new(0, "non-live worldline is not retired"));
            }
        }
        Ok(())
    }

    fn validate_ambiguities(
        &self,
        by_id: &std::collections::BTreeMap<OrbitId, &Orbit>,
        retired: &std::collections::BTreeSet<OrbitId>,
    ) -> Result<(), DecodeError> {
        for ambiguity in &self.ambiguities {
            if ambiguity.candidates().is_empty() {
                return Err(DecodeError::new(0, "ambiguity has no candidates"));
            }
            let unique: std::collections::BTreeSet<_> =
                ambiguity.candidates().iter().copied().collect();
            if unique.len() != ambiguity.candidates().len() {
                return Err(DecodeError::new(0, "ambiguity repeats a candidate"));
            }
            if ambiguity
                .candidates()
                .iter()
                .any(|candidate| !by_id.contains_key(candidate) && !retired.contains(candidate))
            {
                return Err(DecodeError::new(
                    0,
                    "ambiguity candidate is not live or retired",
                ));
            }
        }
        Ok(())
    }
}

fn decode_orbits(
    r: &mut Reader<'_>,
    source_len: u32,
    interner: &mut Interner,
) -> Result<Vec<Orbit>, DecodeError> {
    let orbits = r.count(32)?;
    let mut orbit_out = Vec::with_capacity(orbits);
    for _ in 0..orbits {
        let id = OrbitId::from_bits(r.u128()?);
        let kind = r.string()?;
        let name = r.string()?;
        let scope = r.string()?;
        let slot = r.string()?;
        let name_span = r.span(source_len)?;
        let span = r.span(source_len)?;
        if name_span.start < span.start || name_span.end > span.end {
            return Err(DecodeError::new(
                r.pos(),
                "orbit name span is outside its definition",
            ));
        }
        let evidence = r.evidence(source_len)?;
        orbit_out.push(Orbit::new(
            id,
            interner.intern(&kind),
            interner.intern(&name),
            interner.intern(&scope),
            interner.intern(&slot),
            (name_span, span),
            evidence,
        ));
    }
    Ok(orbit_out)
}

fn decode_retired(r: &mut Reader<'_>) -> Result<Vec<OrbitId>, DecodeError> {
    let retired = r.count(16)?;
    let mut retired_out = Vec::with_capacity(retired);
    for _ in 0..retired {
        retired_out.push(OrbitId::from_bits(r.u128()?));
    }
    Ok(retired_out)
}

fn decode_references(
    r: &mut Reader<'_>,
    source_len: u32,
    interner: &mut Interner,
) -> Result<Vec<Reference>, DecodeError> {
    let references = r.count(28)?;
    let mut reference_out = Vec::with_capacity(references);
    for _ in 0..references {
        let kind = r.string()?;
        let name = r.string()?;
        let scope = r.string()?;
        let span = r.span(source_len)?;
        let name_span = r.span(source_len)?;
        reference_out.push(Reference::new(
            interner.intern(&kind),
            interner.intern(&name),
            interner.intern(&scope),
            span,
            name_span,
        ));
    }
    Ok(reference_out)
}

fn decode_relations(
    r: &mut Reader<'_>,
    source_len: u32,
    interner: &mut Interner,
) -> Result<Vec<Relation>, DecodeError> {
    let relations = r.count(32)?;
    let mut relation_out = Vec::with_capacity(relations);
    for _ in 0..relations {
        let family = match r.u8()? {
            0 => Family::Bind,
            1 => Family::Invoke,
            _ => return Err(DecodeError::new(r.pos(), "unknown relation family")),
        };
        let target = OrbitId::from_bits(r.u128()?);
        let source = match r.u8()? {
            0 => None,
            1 => Some(OrbitId::from_bits(r.u128()?)),
            _ => return Err(DecodeError::new(r.pos(), "invalid relation source flag")),
        };
        let name = r.string()?;
        let span = r.span(source_len)?;
        let name_span = r.span(source_len)?;
        let evidence = r.evidence(source_len)?;
        relation_out.push(Relation::new(
            family,
            target,
            source,
            interner.intern(&name),
            span,
            name_span,
            evidence,
        ));
    }
    Ok(relation_out)
}

fn decode_worldlines(r: &mut Reader<'_>) -> Result<Vec<Worldline>, DecodeError> {
    let worldlines = r.count(20)?;
    let mut line_out = Vec::with_capacity(worldlines);
    for _ in 0..worldlines {
        let id = OrbitId::from_bits(r.u128()?);
        let events = r.count(1)?;
        let mut list = Vec::with_capacity(events);
        for _ in 0..events {
            list.push(
                Event::from_byte(r.u8()?)
                    .ok_or_else(|| DecodeError::new(r.pos(), "unknown worldline event"))?,
            );
        }
        line_out.push(Worldline::new(id, list));
    }
    Ok(line_out)
}

fn decode_ambiguities(
    r: &mut Reader<'_>,
    source_len: u32,
    interner: &mut Interner,
) -> Result<Vec<Ambiguity>, DecodeError> {
    let ambiguities = r.count(28)?;
    let mut ambiguity_out = Vec::with_capacity(ambiguities);
    for _ in 0..ambiguities {
        let name = r.string()?;
        let scope = r.string()?;
        let span = r.span(source_len)?;
        let candidates = r.count(16)?;
        let mut ids = Vec::with_capacity(candidates);
        for _ in 0..candidates {
            ids.push(OrbitId::from_bits(r.u128()?));
        }
        ambiguity_out.push(Ambiguity::new(
            interner.intern(&name),
            interner.intern(&scope),
            span,
            ids,
        ));
    }
    Ok(ambiguity_out)
}
