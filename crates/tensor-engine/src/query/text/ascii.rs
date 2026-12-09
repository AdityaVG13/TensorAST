//! Bounded std-only ASCII regex lowering for query text predicates.
//!
//! Covers concatenations of ASCII literal bytes and ASCII-only `[...]` classes
//! with `*`/`+`/`?` repetitions, an optional leading `^`, and an optional
//! trailing `$`. Output is the same dense DFA tables the query executor already
//! walks: NFA positions `0..=n` become subset bitsets (`u128`), epsilon
//! closure skips nullable (`*`/`?`) atoms, and determinization runs over a
//! bounded `BTreeMap<u128, u32>`. Unanchored patterns reintroduce the start
//! closure on every byte (bytes `>= 128` match no ASCII atom, so they only
//! restart), which keeps suffix and overlap matches alive in one
//! left-to-right walk. Empty optional/star bodies accept through the closure,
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
//! One outer `(...)` wrapping
//! top-level `|` concatenations is lowered (`^(a|b)$`); nested groups, counts,
//! `.`, Unicode classes, and assertions beyond leading `^` /
//! trailing `$` return `None`, so the caller keeps the full-compiler fallback
//! or refuses explicitly. Never approximates: unsupported input is an error.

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
        byte if byte.is_ascii_punctuation() => 1u128 << byte,
        _ => return None,
    })
}

enum Parsed {
    Pattern(Vec<Vec<Atom>>, Assertion, Assertion),
    Never(Assertion),
}

/// Lower the ASCII class/repetition subset to executor-ready DFA tables. The
/// flag is true when the result reads a Unicode property class (`\d\w\s` and
/// complements) as its ASCII part, i.e. is exact only on ASCII subjects.
pub(super) fn lower(pattern: &str) -> Option<(Regex, bool)> {
    match parse(pattern)? {
        // `$` followed by a required atom cannot consume after the end
        // assertion: one dead state, entered at 0, accepting only at text end.
        Parsed::Never(begin) => Some((
            super::finish_regex(vec![[DEAD; 256]], vec![None], begin, Assertion::Text),
            false,
        )),
        Parsed::Pattern(alts, begin, end) => {
            let bytes = pattern.as_bytes();
            let mut unicode = false;
            let mut at = 0;
            while at < bytes.len() {
                if bytes[at] == b'\\' {
                    unicode |= bytes.get(at + 1).is_some_and(|b| b"dDwWsS".contains(b));
                    at += 1;
                }
                at += 1;
            }
            Some((build(alts, begin, end)?, unicode))
        }
    }
}

fn parse(pattern: &str) -> Option<Parsed> {
    if pattern.len() > super::QUERY_REGEX_MAX_SOURCE {
        return None;
    }
    let bytes = pattern.as_bytes();
    if bytes.iter().any(|byte| !byte.is_ascii()) {
        return None;
    }
    let mut at = 0;
    let mut begin = Assertion::Any;
    if bytes.first() == Some(&b'^') {
        begin = Assertion::Text;
        at = 1;
    }
    let mut end = Assertion::Any;
    let mut stop = bytes.len();
    if stop > at && bytes[stop - 1] == b'$' && !escaped_at(bytes, stop - 1) {
        end = Assertion::Text;
        stop -= 1;
    }
    let inner = &bytes[at..stop];
    let body = unwrap_outer_group(inner)?;
    let parts = split_alts(body)?;
    // Anchors bind to the outer alternatives only: oracle `#match? @x "^a|b$"`
    // captures `ab` and `xb` (`(?:^a)|(?:b$)`), which `^(?:a|b)$` would not.
    if parts.len() > 1
        && body.len() == inner.len()
        && (begin != Assertion::Any || end != Assertion::Any)
    {
        return None;
    }
    let mut alts = Vec::new();
    for part in parts {
        match parse_concat(part, begin)? {
            Parsed::Never(never) => return Some(Parsed::Never(never)),
            Parsed::Pattern(mut inner, rest_begin, rest_end) => {
                if rest_begin != begin || rest_end != Assertion::Any || inner.len() != 1 {
                    return None;
                }
                alts.push(inner.pop()?);
            }
        }
    }
    if alts.is_empty() {
        return None;
    }
    Some(Parsed::Pattern(alts, begin, end))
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

fn unwrap_outer_group(bytes: &[u8]) -> Option<&[u8]> {
    if bytes.first() != Some(&b'(') || bytes.last() != Some(&b')') {
        return Some(bytes);
    }
    let mut depth = 0i32;
    for (index, &byte) in bytes.iter().enumerate() {
        if escaped_at(bytes, index) {
            continue;
        }
        match byte {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
                if depth == 0 && index + 1 != bytes.len() {
                    return Some(bytes);
                }
            }
            _ => {}
        }
    }
    if depth == 0 {
        Some(&bytes[1..bytes.len() - 1])
    } else {
        None
    }
}

fn split_alts(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    let mut class = false;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = index.checked_add(2)?;
            continue;
        }
        if class {
            if bytes[index] == b']' {
                class = false;
            }
            index += 1;
            continue;
        }
        if bytes[index] == b'[' {
            class = true;
            index += 1;
            continue;
        }
        if bytes[index] == b'|' {
            parts.push(&bytes[start..index]);
            start = index + 1;
        }
        index += 1;
    }
    parts.push(&bytes[start..]);
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    Some(parts)
}

fn parse_concat(bytes: &[u8], begin: Assertion) -> Option<Parsed> {
    let mut atoms: Vec<Atom> = Vec::new();
    let mut at = 0;
    // True once the last atom carries an explicit quantifier: rejects `a**`,
    // `a*?`, and leading quantifiers with no preceding atom.
    let mut quantified = false;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte == b'\\' {
            let escaped = *bytes.get(at + 1)?;
            push(&mut atoms, escape_set(escaped)?, false)?;
            quantified = false;
            at += 2;
            continue;
        }
        if byte == b'$' {
            at += 1;
            if at == bytes.len() {
                return None;
            }
            // Mid-pattern `$` asserts the end. A required tail after it cannot
            // consume input, matching JS/regex-crate `abc$'` never-match.
            match parse_concat(&bytes[at..], begin)? {
                Parsed::Never(never) => return Some(Parsed::Never(never)),
                Parsed::Pattern(rest, rest_begin, rest_end) => {
                    if rest_begin != begin || rest_end != Assertion::Any || rest.len() != 1 {
                        return None;
                    }
                    if rest[0].iter().any(|atom| !atom.quant.nullable()) {
                        return Some(Parsed::Never(begin));
                    }
                }
            }
            break;
        }
        match byte {
            b'*' | b'+' | b'?' => {
                if quantified {
                    return None;
                }
                let last = atoms.last_mut()?;
                last.quant = match byte {
                    b'*' => Quant::Star,
                    b'+' => Quant::Plus,
                    _ => Quant::Optional,
                };
                quantified = true;
                at += 1;
            }
            b'[' => {
                at = parse_class(bytes, at, &mut atoms)?;
                quantified = false;
            }
            // Nested groups, counts, `.`, and mid-pattern `^` stay with the
            // full compiler. A bare `]` outside a class is a literal.
            b'^' | b'(' | b')' | b'|' | b'{' | b'}' | b'.' => return None,
            _ => {
                push(&mut atoms, 1u128 << u32::from(byte), false)?;
                quantified = false;
                at += 1;
            }
        }
    }
    Some(Parsed::Pattern(vec![atoms], begin, Assertion::Any))
}

fn push(atoms: &mut Vec<Atom>, set: u128, wide: bool) -> Option<()> {
    if atoms.len() >= super::QUERY_REGEX_MAX_UNITS {
        return None;
    }
    atoms.push(Atom {
        set,
        wide,
        quant: Quant::One,
    });
    Some(())
}

/// Parse one `[...]` class starting at `open`; returns the byte past `]`.
/// Rejects nested `[`, unclosed classes, empty classes, descending
/// ranges, and non-punctuation escapes. A `-` forms a range only between two
/// literals with `lo <= hi`; elsewhere it is a literal.
fn parse_class(bytes: &[u8], open: usize, atoms: &mut Vec<Atom>) -> Option<usize> {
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
                items.push(ClassItem::Lit(u8::try_from(set.trailing_zeros()).unwrap_or(u8::MAX)));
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
            ClassItem::Dash => match (pending.take(), items.get(index + 1)) {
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
    push(atoms, set, negated)?;
    Some(at)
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
    let mut id_of: BTreeMap<u128, u32> = BTreeMap::new();
    let mut sets: Vec<u128> = Vec::new();
    let mut rows: Vec<[u32; 256]> = Vec::new();
    id_of.insert(start, 0);
    sets.push(start);
    rows.push([DEAD; 256]);
    let mut head = 0usize;
    while head < sets.len() {
        let state = sets[head];
        // Unanchored search may also start a fresh match at the next byte, so
        // every alternative's (closed) start joins before consuming input:
        // oracle `#match? @x "(xy|b)"` captures `xb`.
        let from = if unanchored { state | start } else { state };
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
            let closed = close(raw);
            // An idle unanchored state has the same successors as the start
            // closure, so merge them instead of keeping both.
            let key = if unanchored && closed == 0 {
                start
            } else {
                closed
            };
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
