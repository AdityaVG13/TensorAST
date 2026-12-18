//! Bounded std-only ASCII regex lowering for query text predicates.
//!
//! Covers ASCII literal bytes, ASCII-only `[...]` classes and scalar `.`, each
//! with an optional `*`/`+`/`?`, joined by `|` and by groups that may be
//! optional as a unit (`(...)?`). Groups expand into a bounded set of linear
//! branches. Anchors are an optional leading `^`, an optional trailing `$`,
//! and one top-level interior `$`. Output is the same dense DFA tables the
//! query executor already walks: NFA positions `0..=n` become subset bitsets
//! (`u128`), epsilon closure skips nullable (`*`/`?`) atoms, and
//! determinization runs over a bounded `BTreeMap<u128, u32>`. Every state of
//! an unanchored pattern keeps the start closure, so a match can begin at any
//! scalar boundary and a nullable pattern accepts at the end (`(ab)?$`
//! matches `a`). Empty optional/star bodies accept through the closure,
//! preserving the compiler's empty-match semantics.
//!
//! Class/atom escapes `\n\t\r` are single bytes. The query dialect is the
//! Unicode regex dialect: oracle `(identifier) @x (#match? @x "^A[\\d]$")`
//! captures `A١`, `^a\\w$` captures `aé`, `^a[^b]$` captures `aé`. A negated
//! class therefore also matches every non-ASCII scalar (`wide`): its lead byte
//! moves the subset state and UTF-8 continuation bytes keep it (the subject is
//! validated UTF-8, so a continuation only ever follows a lead byte). The class
//! escapes `\d\D\w\W\s\S` name Unicode properties; the caller prefers the
//! compiler's exact UTF-8 automata for them, else keeps their ASCII reading.

use super::{Assertion, Regex};
use crate::lexer::{Accept, DEAD};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quant {
    One,
    Optional,
    Star,
    Plus,
}

impl Quant {
    #[inline]
    fn nullable(self) -> bool {
        matches!(self, Quant::Optional | Quant::Star)
    }
    #[inline]
    fn loopable(self) -> bool {
        matches!(self, Quant::Star | Quant::Plus)
    }
}

#[derive(Clone, Copy)]
struct Atom {
    set: u128,
    /// Every non-ASCII scalar matches too (negated classes).
    wide: bool,
    quant: Quant,
}

enum ClassItem {
    Lit(u8),
    Dash,
    Set(u128),
}

fn digit_set() -> u128 {
    let mut set = 0u128;
    for byte in b'0'..=b'9' {
        set |= 1u128 << byte;
    }
    set
}

fn word_set() -> u128 {
    let mut set = digit_set() | (1u128 << b'_');
    for byte in b'A'..=b'Z' {
        set |= 1u128 << byte;
    }
    for byte in b'a'..=b'z' {
        set |= 1u128 << byte;
    }
    set
}

fn space_set() -> u128 {
    (1u128 << b' ')
        | (1u128 << b'\t')
        | (1u128 << b'\n')
        | (1u128 << b'\r')
        | (1u128 << 0x0b)
        | (1u128 << 0x0c)
}

/// ASCII class-escape sets. Letter escapes are the named sets; punctuation
/// stays a single-byte literal. Unknown letters refuse rather than matching
/// themselves.
fn escape_set(escaped: u8) -> Option<u128> {
    Some(match escaped {
        b'd' => digit_set(),
        b'D' => !digit_set(),
        b'w' => word_set(),
        b'W' => !word_set(),
        b's' => space_set(),
        b'S' => !space_set(),
        b'n' => 1u128 << b'\n',
        b't' => 1u128 << b'\t',
        b'r' => 1u128 << b'\r',
        byte if super::is_escaped_literal(byte) => 1u128 << byte,
        _ => return None,
    })
}

type Paths = Vec<Vec<Atom>>;

pub(super) struct Plan {
    paths: Paths,
    begin: Assertion,
    end: Assertion,
    ascii_only: bool,
    #[cfg(feature = "compiler")]
    composed: bool,
}

impl Plan {
    pub(super) fn lower(self) -> Option<Regex> {
        if self.paths.is_empty() {
            return Some(super::finish_regex(
                vec![[DEAD; 256]],
                vec![None],
                self.begin,
                Assertion::Text,
            ));
        }
        build(self.paths, self.begin, self.end)
    }

    #[cfg(feature = "compiler")]
    pub(super) fn prefers_compiler(&self) -> bool {
        self.composed || self.ascii_only
    }
}

pub(super) fn lower(pattern: &str) -> Option<(Regex, bool)> {
    let plan = plan(pattern)?;
    let ascii_only = plan.ascii_only;
    Some((plan.lower()?, ascii_only))
}

struct Expression<'a> {
    bytes: &'a [u8],
    at: usize,
    composed: bool,
    anchored: bool,
    end_at: Option<usize>,
    remaining: usize,
}

impl Expression<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn atom(&mut self, byte: u8) -> Option<Atom> {
        let (set, wide) = match byte {
            b'[' => {
                let (next, set, wide) = parse_class(self.bytes, self.at - 1)?;
                self.at = next;
                (set, wide)
            }
            b'\\' => {
                let escaped = self.peek()?;
                self.at += 1;
                (escape_set(escaped)?, false)
            }
            b'.' => {
                self.composed = true;
                (!(1u128 << b'\n'), true)
            }
            b'^' | b'{' | b'}' | b'*' | b'+' | b'?' => return None,
            _ => (1u128 << byte, false),
        };
        let quant = match self.peek() {
            Some(b'*') => Quant::Star,
            Some(b'+') => Quant::Plus,
            Some(b'?') => Quant::Optional,
            _ => Quant::One,
        };
        self.at += usize::from(quant != Quant::One);
        Some(Atom { set, wide, quant })
    }

    fn branches(&mut self, depth: usize) -> Option<Paths> {
        if depth > super::QUERY_REGEX_MAX_UNITS {
            return None;
        }
        let mut complete = Paths::new();
        let mut paths = vec![Vec::new()];
        let mut nonempty = false;
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b')' => {
                    if depth == 0 {
                        return None;
                    }
                    return finish(complete, paths, nonempty);
                }
                b'|' => {
                    if self.end_at.is_some() || (depth == 0 && self.anchored) {
                        return None;
                    }
                    complete = finish(complete, paths, nonempty)?;
                    paths = vec![Vec::new()];
                    nonempty = false;
                    continue;
                }
                b'(' => {
                    if self.end_at.is_some() {
                        return None;
                    }
                    let start = self.at - 1;
                    let mut group = self.branches(depth + 1)?;
                    if self.peek() == Some(b'?') {
                        self.at += 1;
                        group.push(Vec::new());
                        self.composed = true;
                    }
                    self.composed |= start != 0 || self.at != self.bytes.len();
                    paths = concatenate(paths, group, &mut self.remaining)?;
                }
                b'$' => {
                    if depth != 0
                        || !complete.is_empty()
                        || paths.len() != 1
                        || self.end_at.is_some()
                    {
                        return None;
                    }
                    self.end_at = Some(paths[0].len());
                    continue;
                }
                _ => {
                    let atom = self.atom(byte)?;
                    self.remaining = self.remaining.checked_sub(paths.len())?;
                    for path in &mut paths {
                        if path.len() >= super::QUERY_REGEX_MAX_UNITS {
                            return None;
                        }
                        path.push(atom);
                    }
                }
            }
            nonempty = true;
        }
        if depth != 0 {
            return None;
        }
        finish(complete, paths, nonempty)
    }
}

fn finish(mut complete: Paths, mut paths: Paths, nonempty: bool) -> Option<Paths> {
    if !nonempty || complete.len() + paths.len() > super::QUERY_REGEX_MAX_STATES {
        return None;
    }
    complete.append(&mut paths);
    Some(complete)
}

fn concatenate(left: Paths, right: Paths, remaining: &mut usize) -> Option<Paths> {
    if left.len() == 1 && left[0].is_empty() {
        return Some(right);
    }
    let count = left.len().checked_mul(right.len())?;
    if count > super::QUERY_REGEX_MAX_STATES {
        return None;
    }
    let mut joined = Paths::with_capacity(count);
    for prefix in left {
        for suffix in &right {
            if prefix.len() + suffix.len() > super::QUERY_REGEX_MAX_UNITS {
                return None;
            }
            *remaining = remaining.checked_sub(prefix.len() + suffix.len())?;
            joined.push([prefix.as_slice(), suffix.as_slice()].concat());
        }
    }
    Some(joined)
}

pub(super) fn plan(pattern: &str) -> Option<Plan> {
    if pattern.len() > super::QUERY_REGEX_MAX_SOURCE || !pattern.is_ascii() {
        return None;
    }
    let bytes = pattern.as_bytes();
    let (begin, body) = bytes
        .strip_prefix(b"^")
        .map_or((Assertion::Any, bytes), |b| (Assertion::Text, b));
    let (mut end, body) = if body.ends_with(b"$") && !escaped_at(body, body.len() - 1) {
        (Assertion::Text, &body[..body.len() - 1])
    } else {
        (Assertion::Any, body)
    };
    let mut parser = Expression {
        bytes: body,
        at: 0,
        composed: false,
        anchored: begin != Assertion::Any || end != Assertion::Any,
        end_at: None,
        remaining: super::QUERY_REGEX_MAX_SOURCE,
    };
    let mut paths = parser.branches(0)?;
    if let Some(limit) = parser.end_at {
        let tail = paths[0].get(limit..)?;
        if tail.is_empty() {
            return None;
        }
        if tail.iter().any(|atom| !atom.quant.nullable()) {
            paths.clear();
        } else {
            paths[0].truncate(limit);
        }
        end = Assertion::Text;
    }
    let mut chars = bytes.iter();
    let mut ascii_only = false;
    while let Some(&byte) = chars.next() {
        if byte == b'\\' && chars.next().is_some_and(|b| b"dDwWsS".contains(b)) {
            ascii_only = true;
            break;
        }
    }
    Some(Plan {
        ascii_only: !paths.is_empty() && ascii_only,
        paths,
        begin,
        end,
        #[cfg(feature = "compiler")]
        composed: parser.composed,
    })
}

fn escaped_at(bytes: &[u8], index: usize) -> bool {
    let mut slashes = 0usize;
    let mut i = index;
    while i > 0 && bytes[i - 1] == b'\\' {
        slashes += 1;
        i -= 1;
    }
    slashes % 2 == 1
}

/// Parse one `[...]` class starting at `open`; returns the byte past `]`.
/// Rejects nested `[`, unclosed classes, empty classes, descending
/// ranges, and non-punctuation escapes. A `-` forms a range only between two
/// literals with `lo <= hi`; elsewhere it is a literal.
fn parse_class(bytes: &[u8], open: usize) -> Option<(usize, u128, bool)> {
    debug_assert_eq!(bytes[open], b'[');
    let mut at = open + 1;
    let negated = if bytes.get(at) == Some(&b'^') {
        at += 1;
        true
    } else {
        false
    };
    let mut items: Vec<ClassItem> = Vec::new();
    loop {
        if at >= bytes.len() {
            return None;
        }
        let byte = bytes[at];
        // Regex classes reserve doubled punctuation for set algebra. This
        // union/range subset must not silently reinterpret those operators.
        if matches!(byte, b'&' | b'-' | b'~') && bytes.get(at + 1) == Some(&byte) {
            return None;
        }
        if byte == b']' {
            if items.is_empty() {
                return None;
            }
            at += 1;
            break;
        }
        if byte == b'[' {
            return None;
        }
        if byte == b'\\' {
            let escaped = *bytes.get(at + 1)?;
            let set = escape_set(escaped)?;
            if set.is_power_of_two() {
                items.push(ClassItem::Lit(
                    u8::try_from(set.trailing_zeros()).unwrap_or(u8::MAX),
                ));
            } else {
                items.push(ClassItem::Set(set));
            }
            at += 2;
            continue;
        }
        if byte == b'-' {
            items.push(ClassItem::Dash);
        } else {
            items.push(ClassItem::Lit(byte));
        }
        at += 1;
    }
    let mut set = 0u128;
    let mut index = 0;
    let mut pending: Option<u8> = None;
    while index < items.len() {
        match items[index] {
            // A `-` between two items is a range, and the reference rejects a
            // range that starts or ends at a class such as `\d`.
            ClassItem::Dash => match (pending.take(), items.get(index + 1)) {
                (Some(_), Some(ClassItem::Set(_))) => return None,
                (None, Some(_)) if index > 0 && matches!(items[index - 1], ClassItem::Set(_)) => {
                    return None;
                }
                (Some(lo), Some(ClassItem::Lit(hi))) => {
                    if lo > *hi {
                        return None;
                    }
                    for c in lo..=*hi {
                        set |= 1u128 << u32::from(c);
                    }
                    index += 2;
                }
                (Some(lo), _) => {
                    set |= 1u128 << u32::from(lo);
                    set |= 1u128 << u32::from(b'-');
                    index += 1;
                }
                (None, _) => {
                    set |= 1u128 << u32::from(b'-');
                    index += 1;
                }
            },
            ClassItem::Lit(c) => {
                if let Some(lo) = pending.take() {
                    set |= 1u128 << u32::from(lo);
                }
                pending = Some(c);
                index += 1;
            }
            ClassItem::Set(bits) => {
                if let Some(lo) = pending.take() {
                    set |= 1u128 << u32::from(lo);
                }
                set |= bits;
                index += 1;
            }
        }
    }
    if let Some(lo) = pending {
        set |= 1u128 << u32::from(lo);
    }
    if negated {
        set = !set;
    }
    Some((at, set, negated))
}

#[allow(clippy::too_many_lines)]
fn build(alts: Vec<Vec<Atom>>, begin: Assertion, end: Assertion) -> Option<Regex> {
    if let Some(words) = literal_words(&alts)
        && let Some(regex) = build_literal_trie(&words, begin, end)
    {
        return Some(regex);
    }
    let mut atoms = Vec::new();
    let mut ranges = Vec::new();
    for alt in alts {
        let start = atoms.len();
        if atoms.len().saturating_add(alt.len()) >= super::QUERY_REGEX_MAX_UNITS {
            return None;
        }
        atoms.extend(alt);
        ranges.push((start, atoms.len()));
    }
    let n = atoms.len();
    let successor = |q: usize| -> u128 {
        for &(start, end) in &ranges {
            if q >= start && q < end {
                return if q + 1 < end {
                    1u128 << (q + 1)
                } else {
                    1u128 << n
                };
            }
        }
        0
    };
    // Epsilon closure: nullable atoms (`*`/`?`) may be skipped. Skip edges
    // move forward inside an alternative, or to accept at its end.
    let close = |mut set: u128| -> u128 {
        for (q, atom) in atoms.iter().enumerate() {
            if (set >> q) & 1 == 1 && atom.quant.nullable() {
                set |= successor(q);
            }
        }
        set
    };
    let unanchored = begin == Assertion::Any;
    let mut origin = 0u128;
    for &(start, end) in &ranges {
        if start == end {
            origin |= 1u128 << n;
        } else {
            origin |= 1u128 << start;
        }
    }
    let start = close(origin);
    let restart = if unanchored { start } else { 0 };
    let mut id_of: BTreeMap<u128, u32> = BTreeMap::new();
    let mut sets: Vec<u128> = Vec::new();
    let mut rows: Vec<[u32; 256]> = Vec::new();
    id_of.insert(start, 0);
    sets.push(start);
    rows.push([DEAD; 256]);
    let mut head = 0usize;
    while head < sets.len() {
        let from = sets[head];
        for byte in 0..256usize {
            // A UTF-8 continuation byte belongs to the scalar whose lead byte
            // already moved the state.
            if u8::try_from(byte).is_ok_and(crate::is_utf8_continuation) {
                rows[head][byte] = u32::try_from(head).unwrap_or(u32::MAX);
                continue;
            }
            let mut raw = 0u128;
            for (q, atom) in atoms.iter().enumerate() {
                let hit = if byte < 128 {
                    (atom.set >> u32::try_from(byte).unwrap_or(0)) & 1 == 1
                } else {
                    atom.wide
                };
                if (from >> q) & 1 == 1 && hit {
                    raw |= successor(q);
                    if atom.quant.loopable() {
                        raw |= 1u128 << q;
                    }
                }
            }
            let key = close(raw) | restart;
            if key == 0 {
                continue;
            }
            let id = if let Some(&id) = id_of.get(&key) {
                id
            } else {
                if sets.len() >= super::QUERY_REGEX_MAX_STATES {
                    return None;
                }
                let id = u32::try_from(sets.len()).unwrap_or(u32::MAX);
                sets.push(key);
                rows.push([DEAD; 256]);
                id_of.insert(key, id);
                id
            };
            rows[head][byte] = id;
        }
        head += 1;
    }
    let states = sets.len();
    let accept = Accept {
        symbol: 1,
        precedence: 0,
        order: 0,
        from_string: false,
    };
    let mut accepts = vec![None; states];
    for (index, set) in sets.iter().enumerate() {
        if (set >> n) & 1 == 1 {
            accepts[index] = Some(accept);
        }
    }
    Some(super::finish_regex(rows, accepts, begin, end))
}

fn literal_words(alts: &[Vec<Atom>]) -> Option<Vec<Vec<u8>>> {
    let mut words = Vec::new();
    for alt in alts {
        if alt.is_empty() {
            return None;
        }
        let mut word = Vec::with_capacity(alt.len());
        for atom in alt {
            if atom.quant != Quant::One || atom.wide || atom.set.count_ones() != 1 {
                return None;
            }
            word.push(u8::try_from(atom.set.trailing_zeros()).unwrap_or(u8::MAX));
        }
        words.push(word);
    }
    Some(words)
}

/// Anchored `|` of unquantified literals: one DFA state per trie node, so a
/// long builtin-name list stays inside the state budget.
fn build_literal_trie(words: &[Vec<u8>], begin: Assertion, end: Assertion) -> Option<Regex> {
    if begin != Assertion::Text {
        return None;
    }
    let mut rows: Vec<[u32; 256]> = vec![[DEAD; 256]];
    let mut accept_at = vec![false];
    for word in words {
        let mut state = 0u32;
        for &byte in word {
            let next = rows[state as usize][byte as usize];
            if next == DEAD {
                if rows.len() >= super::QUERY_REGEX_MAX_STATES {
                    return None;
                }
                let id = u32::try_from(rows.len()).unwrap_or(u32::MAX);
                rows.push([DEAD; 256]);
                accept_at.push(false);
                rows[state as usize][byte as usize] = id;
                state = id;
            } else {
                state = next;
            }
        }
        accept_at[state as usize] = true;
    }
    let accept = Accept {
        symbol: 1,
        precedence: 0,
        order: 0,
        from_string: false,
    };
    let accepts = accept_at
        .into_iter()
        .map(|hit| if hit { Some(accept) } else { None })
        .collect();
    Some(super::finish_regex(rows, accepts, begin, end))
}
