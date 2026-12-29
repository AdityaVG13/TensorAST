//! Finite lexical predicates shared by literals and zero-width boundaries.
//! Lookahead is bounded by the remaining source, consumes nothing, and inspects
//! raw bytes: quotes/comments have no meaning unless the configuration says so.
use super::{Guard, Matched, Work, geometry};
use std::sync::OnceLock;

/// First-byte tables derived from a [`Guard`] on first use: the candidate
/// strings of each list by first byte and byte sets for the lookahead scan.
/// Not part of the language file (never written, never compared): a guard's
/// identity is its lists. Haskell's `followed_by`/`except_followed_by` rows
/// hold up to 385 strings each, and the linear walk per scanner attempt was
/// 21% of haskell `perf_10k`.
#[derive(Default)]
pub(super) struct Index(OnceLock<Box<Tables>>);

impl Clone for Index {
    fn clone(&self) -> Self {
        Self::default()
    }
}
impl std::fmt::Debug for Index {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Index")
    }
}
impl PartialEq for Index {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Index {}

pub(super) struct Tables {
    follow: Heads,
    reject: Heads,
    allow: Heads,
    unless: Heads,
    stops: [bool; 256],
    accept: [bool; 256],
    // Position + 1 of the byte's first occurrence in `nest` (0: absent).
    nest: [u16; 256],
}

/// A string list grouped by first byte; `empty`: the list holds "".
#[derive(Default)]
#[allow(clippy::struct_field_names)]
struct Heads {
    empty: bool,
    heads: Box<[u32]>,
    items: Box<[u32]>,
}

impl Heads {
    fn new(strings: &[super::model::SmallBytes]) -> Self {
        let empty = strings.iter().any(|s| s.is_empty());
        if strings.iter().all(|s| s.is_empty()) {
            return Self {
                empty,
                ..Self::default()
            };
        }
        let mut heads = vec![0_u32; 257];
        for s in strings {
            if let Some(&b) = s.first() {
                heads[usize::from(b) + 1] += 1;
            }
        }
        for i in 1..257 {
            heads[i] += heads[i - 1];
        }
        let mut fill = heads.clone();
        let mut items = vec![0_u32; heads[256] as usize];
        for (i, s) in strings.iter().enumerate() {
            if let Some(&b) = s.first() {
                let at = &mut fill[usize::from(b)];
                items[*at as usize] = u32::try_from(i).unwrap_or(u32::MAX);
                *at += 1;
            }
        }
        Self {
            empty,
            heads: heads.into(),
            items: items.into(),
        }
    }
    /// Whether some non-empty string of `strings` (the list this was built
    /// from) is a prefix of `src[pos..]`.
    fn prefix(&self, strings: &[super::model::SmallBytes], src: &[u8], pos: usize) -> bool {
        let Some(&b) = src.get(pos) else {
            return false;
        };
        if self.heads.is_empty() {
            return false;
        }
        let rest = &src[pos..];
        let (from, to) = (self.heads[usize::from(b)], self.heads[usize::from(b) + 1]);
        self.items[from as usize..to as usize]
            .iter()
            .any(|&i| rest.starts_with(&strings[i as usize]))
    }

    fn matches_boundary(&self, strings: &[super::model::SmallBytes], src: &[u8], pos: usize) -> bool {
        (self.empty && pos == src.len()) || self.prefix(strings, src, pos)
    }
}

impl Tables {
    fn new(guard: &Guard) -> Self {
        let mut tables = Self {
            follow: Heads::new(&guard.follow),
            reject: Heads::new(&guard.reject),
            allow: Heads::new(&guard.allow),
            unless: Heads::default(),
            stops: [false; 256],
            accept: [false; 256],
            nest: [0; 256],
        };
        if let Some(look) = &guard.lookahead {
            tables.unless = Heads::new(&look.unless);
            for &b in &look.stops {
                tables.stops[usize::from(b)] = true;
            }
            for &b in &look.accept {
                tables.accept[usize::from(b)] = true;
            }
            for (i, &b) in look.nest.iter().enumerate().rev() {
                tables.nest[usize::from(b)] = u16::try_from(i + 1).unwrap_or(u16::MAX);
            }
        }
        tables
    }
}

/// [`accepts`] past the valid-set checks, without a permission: every
/// `allowed` is true and nothing is denied, so the list walks reduce to
/// order-free membership tests answered from [`Tables`].
fn accepts_free(guard: &Guard, src: &[u8], pos: usize) -> bool {
    let tables = guard.index.0.get_or_init(|| Box::new(Tables::new(guard)));
    if !guard.follow.is_empty() && !tables.follow.matches_boundary(&guard.follow, src, pos) {
        return false;
    }
    if tables.reject.matches_boundary(&guard.reject, src, pos)
        && !tables.allow.matches_boundary(&guard.allow, src, pos)
    {
        return false;
    }
    let Some(look) = &guard.lookahead else {
        return true;
    };
    if !src
        .get(pos..)
        .is_some_and(|rest| rest.starts_with(&look.when))
        || tables.unless.empty
        || tables.unless.prefix(&look.unless, src, pos)
    {
        return true;
    }
    let mut depth = 0usize;
    for &byte in &src[pos..] {
        let nest = tables.nest[usize::from(byte)];
        if nest != 0 {
            if (nest - 1).is_multiple_of(2) {
                depth += 1;
            } else if depth == 0 {
                return false;
            } else {
                depth -= 1;
            }
            continue;
        }
        if depth == 0 && tables.stops[usize::from(byte)] {
            return tables.accept[usize::from(byte)];
        }
    }
    look.eof
}

/// Leading indentation of the physical line containing the probe. Columns are
/// byte columns with grammar-supplied tab stops, never character counts.
fn line_indent(src: &[u8], mut at: usize, tab: usize, work: Work<'_>) -> Option<usize> {
    while at > 0 && !matches!(src[at - 1], b'\n' | b'\r') {
        work.tick(at)?;
        at -= 1;
    }
    let mut column = 0usize;
    while let Some(byte) = src.get(at) {
        work.tick(at)?;
        let Some(next) = geometry::indent_column(column, *byte, tab) else {
            break;
        };
        column = next;
        at += 1;
    }
    Some(column)
}

/// Locate a strictly indented next nonblank line without consuming input.
fn continuation_line(
    src: &[u8],
    mut at: usize,
    base: usize,
    tab: usize,
    work: Work<'_>,
) -> Option<usize> {
    let mut column = 0usize;
    while let Some(byte) = src.get(at) {
        work.tick(at)?;
        if matches!(byte, b'\r' | b'\n') {
            column = 0;
        } else {
            let Some(next) = geometry::indent_column(column, *byte, tab) else {
                return (column > base).then_some(at);
            };
            column = next;
        }
        at += 1;
    }
    None
}
pub(super) fn accepts(
    guard: &Guard,
    valid: &[bool],
    src: &[u8],
    original: usize,
    found: &Matched,
    origin: super::PositionOrigin,
    work: Work<'_>,
) -> bool {
    let enabled = |indices: &[usize]| {
        work.rows(indices, original)
            .any(|i| valid.get(*i) == Some(&true))
    };
    if enabled(&guard.absent)
        || (!guard.present.is_empty() && !enabled(&guard.present))
        || (found.start != original && enabled(&guard.adjacent))
    {
        return false;
    }
    if let Some(boundary) = &guard.line_boundary
        && super::layout::allows_following_line(boundary, src, found, origin, work) != Some(true)
    {
        return false;
    }
    let pos = found.end;
    if work.free() && guard.lookahead.as_ref().is_none_or(|look| !look.extended()) {
        return accepts_free(guard, src, pos);
    }
    let matches_boundary = |prefix: &[u8]| {
        if prefix.is_empty() {
            pos == src.len()
        } else {
            work.starts(src, pos, prefix)
        }
    };
    if !guard.follow.is_empty() && !work.rows(&guard.follow, pos).any(|p| matches_boundary(p)) {
        return false;
    }
    if work.rows(&guard.reject, pos).any(|p| matches_boundary(p))
        && !work.rows(&guard.allow, pos).any(|p| matches_boundary(p))
    {
        return false;
    }
    let Some(look) = &guard.lookahead else {
        return true;
    };
    if !work.starts(src, pos, &look.when)
        || work
            .rows(&look.unless, pos)
            .any(|s| work.starts(src, pos, s))
    {
        return true;
    }
    // `nest` pairs (opener, closer) bracket the scan: inside a bracket stops
    // are inert (newlines included), and a closer with no opener in the
    // examined suffix ends the scan unaccepted. Haskell oracle `_cond_context`
    // (stops `-\n>,;`, accept `>`): `f :: (A w, B w) => w` and
    // `class (Eq a) => C a` lex no nested context after `(` (the `)` or `,`
    // ends it first) but one before `(`, giving `context (tuple ..)`;
    // `f :: (a - b) => c` and `f :: (A w,\n  B w) => w` are contexts;
    // `f :: a) => b` and `f :: (A w, B => C) => w`'s first element are not.
    let tab = usize::from(look.indent);
    let base = if tab != 0 {
        let Some(base) = line_indent(src, pos, tab, work) else {
            return false;
        };
        base
    } else {
        0
    };
    let mut depth = 0usize;
    let mut at = pos;
    while let Some(byte) = src.get(at) {
        if !work.allowed(at) {
            return false;
        }
        if depth == 0 {
            if work
                .rows(&look.accept_prefixes, at)
                .any(|prefix| work.starts(src, at, prefix))
            {
                return true;
            }
            if work
                .rows(&look.stop_prefixes, at)
                .any(|prefix| work.starts(src, at, prefix))
            {
                return false;
            }
        }
        if let Some(i) = work.rows(&look.nest, at).position(|b| b == byte) {
            if i % 2 == 0 {
                depth += 1;
            } else if depth == 0 {
                return false;
            } else {
                depth -= 1;
            }
        } else if depth == 0 && work.has(&look.stops, at, *byte) {
            if tab != 0 && matches!(byte, b'\n' | b'\r') && !work.has(&look.accept, at, *byte) {
                let Some(next) = continuation_line(src, at, base, tab, work) else {
                    return false;
                };
                at = next;
                continue;
            }
            return work.has(&look.accept, at, *byte);
        }
        at += 1;
    }
    !work.denied() && look.eof
}
