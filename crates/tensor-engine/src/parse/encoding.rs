//! Validated original-encoding coordinates shared by decoding and retained trees.
use crate::control::{Invocation, Phase, Refusal, RefusalKind};
use crate::tree::{Point, Range};
use std::sync::Arc;

/// Byte order of caller-supplied UTF-16 units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endian {
    /// Units stored little-endian.
    Little,
    /// Units stored big-endian.
    Big,
}

/// A caller's decoder for one Unicode code point and its original byte width.
pub trait Decode {
    /// Decode the next code point, returning it and the number of bytes consumed.
    fn decode(bytes: &[u8]) -> (i32, u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    Utf8,
    Utf16,
    Custom,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Boundary {
    pub text: u32,
    pub original: u32,
    pub point: Point,
    pub utf16: Point,
}

#[derive(Clone, Debug)]
pub(crate) struct SourceMap {
    pub text: String,
    lexical: Option<Vec<u8>>,
    pub boundaries: Vec<Boundary>,
    pub original_len: u32,
    pub encoding: Encoding,
    /// Canonical starts of replacement scalars emitted for undecodable input.
    pub invalid: Vec<u32>,
    pub lines: Vec<u32>,
}
#[allow(clippy::cast_possible_truncation)]
impl SourceMap {
    fn empty(encoding: Encoding, original_len: u32) -> Self {
        Self {
            text: String::new(),
            lexical: None,
            boundaries: Vec::new(),
            original_len,
            encoding,
            invalid: Vec::new(),
            lines: vec![0],
        }
    }
    fn boundary(&mut self, text: u32, original: u32, point: Point, utf16: Point) {
        self.boundaries.push(Boundary {
            text,
            original,
            point,
            utf16,
        });
    }
    pub(crate) fn is_identity_utf8(&self) -> bool {
        self.encoding == Encoding::Utf8 && self.invalid.is_empty()
    }
    pub(crate) fn utf8_unobserved(text: &str) -> Result<Arc<Self>, Refusal> {
        let len = u32::try_from(text.len()).map_err(|_| Refusal {
            kind: RefusalKind::Resource,
            phase: Phase::Input,
            byte: 0,
            point: (0, 0),
            work: 0,
        })?;
        Ok(Arc::new(Self {
            text: text.to_owned(),
            lexical: None,
            boundaries: Vec::new(),
            original_len: len,
            encoding: Encoding::Utf8,
            invalid: Vec::new(),
            lines: Vec::new(),
        }))
    }
    pub(crate) fn utf8(source: &[u8], control: &Invocation<'_>) -> Result<Arc<Self>, Refusal> {
        let mut owner = Vec::new();
        let mut point = (0_u32, 0_u32);
        ensure(control.checkpoint_input(Phase::Input, 0, point), control)?;
        acquire(&mut owner, &mut point, source, control)?;
        Self::decode_utf8(&owner, control)
    }
    /// Borrowed UTF-8 chunks from a host callback; an empty chunk is EOF.
    pub(crate) fn utf8_chunks<T: AsRef<[u8]>>(
        mut read: impl FnMut(u32, Point) -> T,
        control: &Invocation<'_>,
    ) -> Result<Arc<Self>, Refusal> {
        let mut owner = Vec::new();
        let mut point = (0_u32, 0_u32);
        loop {
            let Ok(at) = u32::try_from(owner.len()) else {
                return Err(refusal(
                    control,
                    RefusalKind::Resource,
                    Phase::Input,
                    u32::MAX,
                    point,
                ));
            };
            ensure(control.checkpoint_input(Phase::Input, at, point), control)?;
            let chunk = read(at, point);
            // Host callbacks may cancel or reenter even when they return EOF.
            ensure(control.checkpoint_input(Phase::Input, at, point), control)?;
            let chunk = chunk.as_ref();
            if chunk.is_empty() {
                break;
            }
            if owner
                .len()
                .checked_add(chunk.len())
                .is_none_or(|len| len > u32::MAX as usize)
            {
                return Err(refusal(
                    control,
                    RefusalKind::Resource,
                    Phase::Input,
                    at,
                    point,
                ));
            }
            acquire(&mut owner, &mut point, chunk, control)?;
        }
        Self::decode_utf8(&owner, control)
    }
    fn decode_utf8(source: &[u8], control: &Invocation<'_>) -> Result<Arc<Self>, Refusal> {
        let len = u32::try_from(source.len())
            .map_err(|_| refusal(control, RefusalKind::Resource, Phase::Input, 0, (0, 0)))?;
        let mut map = Self::empty(Encoding::Utf8, len);
        let mut point = (0_u32, 0_u32);
        let mut units = (0_u32, 0_u32);
        let mut at = 0;
        ensure(control.checkpoint_input(Phase::Decode, 0, point), control)?;
        while at < source.len() {
            let mut end = (at + 256).min(source.len());
            let text = match std::str::from_utf8(&source[at..end]) {
                Ok(text) => text,
                Err(error) if error.valid_up_to() != 0 => {
                    // Only commit the valid prefix. The next window starts at
                    // the undecided byte with a full scalar of lookahead or EOF.
                    end = at + error.valid_up_to();
                    match std::str::from_utf8(&source[at..end]) {
                        Ok(prefix) => prefix,
                        Err(_) => unreachable!("validated prefix"),
                    }
                }
                Err(_) => "",
            };
            for ch in text.chars() {
                let text_at = u32::try_from(map.text.len()).map_err(|_| {
                    refusal(
                        control,
                        RefusalKind::Resource,
                        Phase::Decode,
                        at as u32,
                        point,
                    )
                })?;
                map.boundary(text_at, at as u32, point, units);
                ensure(
                    control.charge_input(Phase::Decode, at as u32, point, ch.len_utf8()),
                    control,
                )?;
                map.text.push(ch);
                at += ch.len_utf8();
                advance(&mut point, ch == '\n', ch.len_utf8() as u32);
                advance(&mut units, ch == '\n', ch.len_utf16() as u32);
                if ch == '\n' {
                    let line_at = u32::try_from(map.text.len()).map_err(|_| {
                        refusal(
                            control,
                            RefusalKind::Resource,
                            Phase::Decode,
                            at as u32,
                            point,
                        )
                    })?;
                    map.lines.push(line_at);
                }
            }
            if at < end {
                // An ill-formed sequence is input, not permission refusal: the
                // reference lexes bytes, so one byte becomes one invalid atom
                // with its own identity, one column and one UTF-16 unit.
                let text_at = u32::try_from(map.text.len()).map_err(|_| {
                    refusal(
                        control,
                        RefusalKind::Resource,
                        Phase::Decode,
                        at as u32,
                        point,
                    )
                })?;
                map.boundary(text_at, at as u32, point, units);
                ensure(
                    control.charge_input(Phase::Decode, at as u32, point, 1),
                    control,
                )?;
                map.invalid.push(text_at);
                map.text.push(char::REPLACEMENT_CHARACTER);
                at += 1;
                advance(&mut point, false, 1);
                advance(&mut units, false, 1);
            }
        }
        let end_text = u32::try_from(map.text.len())
            .map_err(|_| refusal(control, RefusalKind::Resource, Phase::Decode, len, point))?;
        map.boundary(end_text, len, point, units);
        ensure(control.checkpoint_input(Phase::Decode, len, point), control)?;
        map.preserve_invalid_atoms(control)?;
        let map = Arc::new(map);
        control.set_source(Arc::clone(&map));
        Ok(map)
    }
    pub(crate) fn utf16(
        source: &[u16],
        endian: Endian,
        control: &Invocation<'_>,
    ) -> Result<Arc<Self>, Refusal> {
        ensure(control.checkpoint_input(Phase::Input, 0, (0, 0)), control)?;
        let len = source
            .len()
            .checked_mul(2)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| refusal(control, RefusalKind::Resource, Phase::Input, 0, (0, 0)))?;
        let mut map = Self::empty(Encoding::Utf16, len);
        let mut point = (0_u32, 0_u32);
        let mut units = (0_u32, 0_u32);
        let mut at = 0;
        ensure(control.checkpoint_input(Phase::Decode, 0, point), control)?;
        while at < source.len() {
            let (ch, count) = Self::decode_utf16_unit(source, at, endian, control, point)?;
            let text_at = u32::try_from(map.text.len()).map_err(|_| {
                refusal(
                    control,
                    RefusalKind::Resource,
                    Phase::Decode,
                    (at * 2) as u32,
                    point,
                )
            })?;
            map.boundary(text_at, (at * 2) as u32, point, units);
            ensure(
                control.charge_input(Phase::Decode, (at * 2) as u32, point, count * 2),
                control,
            )?;
            map.text.push(ch);
            if map.text.len() > u32::MAX as usize {
                return Err(refusal(
                    control,
                    RefusalKind::Resource,
                    Phase::Decode,
                    (at * 2) as u32,
                    point,
                ));
            }
            at += count;
            advance(&mut point, ch == '\n', (count * 2) as u32);
            advance(&mut units, ch == '\n', count as u32);
            if ch == '\n' {
                let line_at = u32::try_from(map.text.len()).map_err(|_| {
                    refusal(
                        control,
                        RefusalKind::Resource,
                        Phase::Decode,
                        (at * 2) as u32,
                        point,
                    )
                })?;
                map.lines.push(line_at);
            }
        }
        let end_text = u32::try_from(map.text.len())
            .map_err(|_| refusal(control, RefusalKind::Resource, Phase::Decode, len, point))?;
        map.boundary(end_text, len, point, units);
        ensure(control.checkpoint_input(Phase::Decode, len, point), control)?;
        let map = Arc::new(map);
        control.set_source(Arc::clone(&map));
        Ok(map)
    }

    fn decode_utf16_unit(
        source: &[u16],
        at: usize,
        endian: Endian,
        control: &Invocation<'_>,
        point: Point,
    ) -> Result<(char, usize), Refusal> {
        let read = |pos| match endian {
            Endian::Big => u16::from_be(source[pos]),
            Endian::Little => u16::from_le(source[pos]),
        };
        let byte_at = (at * 2) as u32;
        let first = read(at);
        let (scalar, count) = if (0xd800..=0xdbff).contains(&first) {
            let Some(_) = source.get(at + 1) else {
                return Err(refusal(
                    control,
                    RefusalKind::Encoding,
                    Phase::Decode,
                    byte_at,
                    point,
                ));
            };
            let second = read(at + 1);
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err(refusal(
                    control,
                    RefusalKind::Encoding,
                    Phase::Decode,
                    byte_at,
                    point,
                ));
            }
            (
                0x10000 + ((u32::from(first) - 0xd800) << 10) + u32::from(second) - 0xdc00,
                2,
            )
        } else if (0xdc00..=0xdfff).contains(&first) {
            return Err(refusal(
                control,
                RefusalKind::Encoding,
                Phase::Decode,
                byte_at,
                point,
            ));
        } else {
            (u32::from(first), 1)
        };
        let Some(ch) = char::from_u32(scalar) else {
            unreachable!("validated UTF-16 scalar");
        };
        Ok((ch, count))
    }

    /// Acquire original-order units under the same permission used by decoding.
    pub(crate) fn utf16_chunks<T: AsRef<[u16]>>(
        mut read: impl FnMut(u32, Point) -> T,
        endian: Endian,
        control: &Invocation<'_>,
    ) -> Result<Arc<Self>, Refusal> {
        let mut owner = Vec::new();
        let mut point = (0_u32, 0_u32);
        loop {
            let at = (owner.len() * 2) as u32;
            ensure(control.checkpoint_input(Phase::Input, at, point), control)?;
            let chunk = read(at, point);
            ensure(control.checkpoint_input(Phase::Input, at, point), control)?;
            let chunk = chunk.as_ref();
            if chunk.is_empty() {
                break;
            }
            if owner
                .len()
                .checked_add(chunk.len())
                .is_none_or(|len| len > u32::MAX as usize / 2)
            {
                return Err(refusal(
                    control,
                    RefusalKind::Resource,
                    Phase::Input,
                    at,
                    point,
                ));
            }
            for part in chunk.chunks(128) {
                ensure(
                    control.charge_input(
                        Phase::Input,
                        (owner.len() * 2) as u32,
                        point,
                        part.len() * 2,
                    ),
                    control,
                )?;
                for &unit in part {
                    let unit = match endian {
                        Endian::Little => u16::from_le(unit),
                        Endian::Big => u16::from_be(unit),
                    };
                    advance(&mut point, unit == 10, 2);
                }
                owner.extend_from_slice(part);
            }
        }
        Self::utf16(&owner, endian, control)
    }

    /// Decode borrowed chunks before requesting the next original-coordinate view.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn custom_chunks<D: Decode, T: AsRef<[u8]>>(
        mut read: impl FnMut(u32, Point) -> T,
        control: &Invocation<'_>,
    ) -> Result<Arc<Self>, Refusal> {
        let mut map = Self::empty(Encoding::Custom, 0);
        let mut point = (0_u32, 0_u32);
        let mut units = (0_u32, 0_u32);
        let mut at = 0_u32;
        let mut chunk = read_custom_chunk(&mut read, at, point, control)?;
        let mut used = 0;
        let mut refreshed = false;
        loop {
            if used == chunk.as_ref().len() {
                if chunk.as_ref().is_empty() {
                    break;
                }
                chunk = read_custom_chunk(&mut read, at, point, control)?;
                used = 0;
                refreshed = false;
                continue;
            }
            ensure(control.checkpoint_input(Phase::Decode, at, point), control)?;
            let bytes = &chunk.as_ref()[used..];
            let (value, mut width) = D::decode(bytes);
            ensure(control.checkpoint_input(Phase::Decode, at, point), control)?;
            let scalar = u32::try_from(value).ok().and_then(char::from_u32);
            let fits = width != 0 && width as usize <= bytes.len();
            if !fits {
                if !refreshed {
                    // A chunk may end inside a scalar. Refresh at its unconsumed
                    // original start, not after the incomplete bytes.
                    chunk = read_custom_chunk(&mut read, at, point, control)?;
                    used = 0;
                    refreshed = true;
                    if chunk.as_ref().is_empty() {
                        return Err(refusal(
                            control,
                            RefusalKind::Encoding,
                            Phase::Decode,
                            at,
                            point,
                        ));
                    }
                    continue;
                }
                // A non-negative scalar with zero width, or with a width the host
                // never supplies, is a decoder protocol violation: publishing it
                // would invent coordinates past the input. Refuse explicitly.
                if value >= 0 {
                    return Err(refusal(
                        control,
                        RefusalKind::Encoding,
                        Phase::Decode,
                        at,
                        point,
                    ));
                }
                // A negative scalar with an unusable width stays one lexical byte.
                width = 1;
            }
            if value >= 0 && scalar.is_none() {
                // The runtime cannot represent this scalar as one code point
                // (surrogate or past U+10FFFF). The reference publishes the raw
                // number; refusing keeps every published coordinate in the
                // caller's encoding domain instead.
                return Err(refusal(
                    control,
                    RefusalKind::Encoding,
                    Phase::Decode,
                    at,
                    point,
                ));
            }
            // An undecodable scalar remains input, not permission refusal.
            // Retain its identity separately from a valid replacement character;
            // the ordinary lexer still decides its role.
            let invalid = value < 0;
            let ch = if invalid {
                char::REPLACEMENT_CHARACTER
            } else if let Some(ch) = scalar {
                ch
            } else {
                unreachable!("checked scalar");
            };
            if map
                .text
                .len()
                .checked_add(ch.len_utf8())
                .is_none_or(|len| len > u32::MAX as usize)
            {
                return Err(refusal(
                    control,
                    RefusalKind::Resource,
                    Phase::Decode,
                    at,
                    point,
                ));
            }
            ensure(
                control.charge_input(Phase::Decode, at, point, width as usize + ch.len_utf8()),
                control,
            )?;
            let text_at = u32::try_from(map.text.len())
                .map_err(|_| refusal(control, RefusalKind::Resource, Phase::Decode, at, point))?;
            if invalid {
                map.invalid.push(text_at);
            }
            map.boundary(text_at, at, point, units);
            map.text.push(ch);
            at += width; // The acquired chunk's end was checked before decoding.
            used += width as usize;
            refreshed = false;
            advance(&mut point, ch == '\n', width);
            advance(&mut units, ch == '\n', ch.len_utf16() as u32);
            if ch == '\n' {
                let line_at = u32::try_from(map.text.len()).map_err(|_| {
                    refusal(control, RefusalKind::Resource, Phase::Decode, at, point)
                })?;
                map.lines.push(line_at);
            }
        }
        map.original_len = at;
        let end_text = u32::try_from(map.text.len())
            .map_err(|_| refusal(control, RefusalKind::Resource, Phase::Decode, at, point))?;
        map.boundary(end_text, at, point, units);
        map.preserve_invalid_atoms(control)?;
        ensure(control.checkpoint_input(Phase::Decode, at, point), control)?;
        let map = Arc::new(map);
        control.set_source(Arc::clone(&map));
        Ok(map)
    }
    pub(crate) fn lexical(&self) -> &[u8] {
        self.lexical.as_deref().unwrap_or(self.text.as_bytes())
    }
    fn preserve_invalid_atoms(&mut self, control: &Invocation<'_>) -> Result<(), Refusal> {
        if self.invalid.is_empty() {
            return Ok(());
        }
        let mut bytes = Vec::with_capacity(self.text.len() - 2 * self.invalid.len());
        let mut from = 0;
        for &at in &self.invalid {
            self.copy_lexical(&mut bytes, from, at as usize, control)?;
            let (byte, point) = self.location(at);
            ensure(control.charge_input(Phase::Decode, byte, point, 1), control)?;
            bytes.push(0xff);
            from = at as usize + char::REPLACEMENT_CHARACTER.len_utf8();
        }
        self.copy_lexical(&mut bytes, from, self.text.len(), control)?;
        self.lexical = Some(bytes);
        Ok(())
    }
    fn copy_lexical(
        &self,
        bytes: &mut Vec<u8>,
        from: usize,
        end: usize,
        control: &Invocation<'_>,
    ) -> Result<(), Refusal> {
        for (index, part) in self.text.as_bytes()[from..end].chunks(256).enumerate() {
            let (byte, point) = self.location((from + index * 256) as u32);
            ensure(
                control.charge_input(Phase::Decode, byte, point, part.len()),
                control,
            )?;
            bytes.extend_from_slice(part);
        }
        Ok(())
    }
    /// The invalid atom has lexical width one and retained UTF-8 width three.
    pub(crate) fn canonical_byte(&self, byte: u32) -> u32 {
        let (mut low, mut high) = (0, self.invalid.len());
        while low < high {
            let mid = low + (high - low) / 2;
            if self.invalid[mid] - 2 * (mid as u32) < byte {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        byte.saturating_add(2 * low as u32)
    }
    pub(crate) fn lexical_byte(&self, byte: u32) -> u32 {
        let before = self.invalid.partition_point(|&at| at < byte);
        if before > 0 && byte - self.invalid[before - 1] < 3 {
            return self.invalid[before - 1] - 2 * (before - 1) as u32;
        }
        byte.saturating_sub(2 * before as u32)
    }
    pub(crate) fn lexical_location(&self, byte: u32) -> (u32, Point) {
        self.location(self.canonical_byte(byte))
    }
    fn utf8_point(&self, byte: u32) -> Point {
        let clamped = (byte as usize).min(self.text.len());
        let mut row = 0_u32;
        let mut line_start = 0;
        for (i, &b) in self.text.as_bytes()[..clamped].iter().enumerate() {
            if b == b'\n' {
                row += 1;
                line_start = i + 1;
            }
        }
        (
            row,
            (clamped - line_start) as u32 + byte.saturating_sub(clamped as u32),
        )
    }
    pub(crate) fn lexical_point(&self, byte: u32) -> Point {
        if self.boundaries.is_empty() && self.is_identity_utf8() {
            return self.utf8_point(byte);
        }
        let (row, _) = self.text_point(self.canonical_byte(byte));
        (
            row,
            byte.saturating_sub(self.lexical_byte(self.lines[row as usize])),
        )
    }
    pub(super) fn range_bytes(&self, range: Range) -> Option<(u32, u32)> {
        let project = |byte: u32| {
            if byte == u32::MAX {
                return Some(byte);
            }
            let text = self.text_byte(byte.min(self.original_len))?;
            Some(
                self.lexical_byte(text)
                    .saturating_add(byte.saturating_sub(self.original_len)),
            )
        };
        Some((project(range.start_byte)?, project(range.end_byte)?))
    }
    fn text_byte(&self, original: u32) -> Option<u32> {
        if original == self.original_len {
            return u32::try_from(self.text.len()).ok();
        }
        if self.boundaries.is_empty() && self.is_identity_utf8() {
            return self
                .text
                .is_char_boundary(original as usize)
                .then_some(original);
        }
        self.boundaries
            .binary_search_by_key(&original, |b| b.original)
            .ok()
            .map(|i| self.boundaries[i].text)
    }
    fn text_point(&self, byte: u32) -> Point {
        if self.boundaries.is_empty() && self.is_identity_utf8() {
            return self.utf8_point(byte);
        }
        let row = self
            .lines
            .partition_point(|&start| start <= byte)
            .saturating_sub(1);
        (row as u32, byte.saturating_sub(self.lines[row]))
    }
    fn boundary_at(&self, original: u32) -> Option<&Boundary> {
        let i = self
            .boundaries
            .partition_point(|b| b.original <= original)
            .saturating_sub(1);
        self.boundaries.get(i)
    }
    pub(crate) fn utf16_point(&self, byte: u32) -> Point {
        self.boundary_at(byte).map_or((0, 0), |b| b.utf16)
    }
    pub(crate) fn location(&self, byte: u32) -> (u32, Point) {
        if self.boundaries.is_empty() && self.is_identity_utf8() {
            return (byte, self.utf8_point(byte));
        }
        let i = self
            .boundaries
            .partition_point(|b| b.text <= byte)
            .saturating_sub(1);
        self.boundaries.get(i).map_or((0, (0, 0)), |b| {
            let delta = if self.encoding != Encoding::Utf8
                && u32::try_from(self.text.len()).is_ok_and(|len| byte <= len)
            {
                0
            } else {
                byte.saturating_sub(b.text)
            };
            (
                b.original.saturating_add(delta),
                (b.point.0, b.point.1.saturating_add(delta)),
            )
        })
    }
    pub(crate) fn original_point(&self, byte: u32) -> Point {
        if self.boundaries.is_empty() && self.is_identity_utf8() {
            return self.utf8_point(byte);
        }
        self.boundary_at(byte).map_or((0, 0), |b| {
            (
                b.point.0,
                b.point.1.saturating_add(byte.saturating_sub(b.original)),
            )
        })
    }
}

fn read_custom_chunk<T: AsRef<[u8]>>(
    read: &mut impl FnMut(u32, Point) -> T,
    at: u32,
    point: Point,
    control: &Invocation<'_>,
) -> Result<T, Refusal> {
    ensure(control.checkpoint_input(Phase::Input, at, point), control)?;
    let chunk = read(at, point);
    ensure(control.checkpoint_input(Phase::Input, at, point), control)?;
    if chunk.as_ref().len() > (u32::MAX - at) as usize {
        return Err(refusal(
            control,
            RefusalKind::Resource,
            Phase::Input,
            at,
            point,
        ));
    }
    // Charge the entire acquired view, including an overlapping refreshed tail.
    // Its decoded position stays at `at` until the codec consumes a scalar.
    for part in chunk.as_ref().chunks(256) {
        ensure(
            control.charge_input(Phase::Input, at, point, part.len()),
            control,
        )?;
    }
    Ok(chunk)
}

pub(super) fn ensure(allowed: bool, control: &Invocation<'_>) -> Result<(), Refusal> {
    if allowed {
        Ok(())
    } else if let Some(err) = control.failure() {
        Err(err)
    } else {
        unreachable!("denied invocation stores its first failure");
    }
}
pub(super) fn refusal(
    control: &Invocation<'_>,
    kind: RefusalKind,
    phase: Phase,
    byte: u32,
    point: Point,
) -> Refusal {
    control.refuse_input(kind, phase, byte, point);
    let Some(err) = control.failure() else {
        unreachable!("explicit refusal");
    };
    err
}
/// Input-phase acquisition: one charge per 256 bytes at the chunk's start point.
#[allow(clippy::cast_possible_truncation)]
fn acquire(
    owner: &mut Vec<u8>,
    point: &mut Point,
    bytes: &[u8],
    control: &Invocation<'_>,
) -> Result<(), Refusal> {
    for chunk in bytes.chunks(256) {
        let Ok(at) = u32::try_from(owner.len()) else {
            return Err(refusal(
                control,
                RefusalKind::Resource,
                Phase::Input,
                u32::MAX,
                *point,
            ));
        };
        ensure(
            control.charge_input(Phase::Input, at, *point, chunk.len()),
            control,
        )?;
        for &byte in chunk {
            advance(point, byte == b'\n', 1);
        }
        owner.extend_from_slice(chunk);
    }
    Ok(())
}
fn advance(point: &mut Point, newline: bool, width: u32) {
    if newline {
        *point = (point.0.saturating_add(1), 0);
    } else {
        point.1 = point.1.saturating_add(width);
    }
}
