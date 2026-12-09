//! Shared regular, balanced, and indentation-continued byte runs.
use super::geometry::{column_at, line_break};
use super::{DEPTH, Matched, Position, PositionOrigin, Primitive, ScanState, ScannerConfig, Work};
use crate::lexer::{DEAD, LexTables};

/// The end of the longest accepted prefix of `src[pos..]` from `node`.
/// Packed rows run the language file's token walk (one dynamic call, cell
/// memo) instead of two dynamic cell/accept calls per byte (haskell `perf_10k`:
/// 70 of 600 samples). That walk keeps an accept only if its precedence is at
/// least the previous one's, so it equals the longest end exactly when every
/// accept the rows can return shares one precedence.
pub(super) fn pattern(
    tables: &LexTables,
    mut node: u32,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<usize> {
    if let Some(packed) = &tables.packed {
        let pool = packed.pool();
        if pool.iter().all(|a| a.precedence == pool[0].precedence) {
            let (best, _) = packed.walk(&tables.byte_classes, node, src, pos, true, false, work);
            return best.map(|(_, _, end)| end);
        }
    }
    let mut end = tables.accept(node).map(|_| pos);
    for (at, byte) in work.atoms(&src[pos..], pos) {
        node = tables.transition(node, tables.byte_class(byte)).0;
        if node == DEAD {
            break;
        }
        if tables.accept(node).is_some() {
            end = Some(at);
        }
    }
    if work.denied() { None } else { end }
}

/// A line opening with a `terminator` literal (guard accepted) ends an
/// `indented` run: YAML `a\n--- b` / `a\n...` close the scalar before the marker.
pub(super) fn terminated(
    config: &ScannerConfig,
    src: &[u8],
    at: usize,
    column: u32,
    work: Work<'_>,
) -> bool {
    work.rows(&config.entries, at).any(|row| {
        row.context.terminator
            && (row.context.position != Position::Line || column == 0)
            && matches!(
                &row.primitive,
                Primitive::Literal { text, .. } if work.starts(src, at, text)
                    && super::guard::accepts(
                        &row.guard,
                        &[],
                        src,
                        at,
                        &Matched::plain(at, at + text.len()),
                        PositionOrigin { byte: u32::try_from(at).unwrap_or(u32::MAX), column, ..PositionOrigin::default() },
                        work,
                    )
            )
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn indented(
    config: &ScannerConfig,
    primitive: &Primitive,
    state: &ScanState,
    src: &[u8],
    pos: usize,
    origin: PositionOrigin,
    work: Work<'_>,
) -> Option<Matched> {
    let Primitive::Indented {
        tables,
        start,
        repeat_boundary,
    } = primitive
    else {
        return None;
    };
    let mut end = pattern(tables, *start, src, pos, work)?;
    if end == pos {
        return None;
    }
    let mut continued = false;
    loop {
        work.tick(end)?;
        let mut at = end;
        while src.get(at).is_some_and(|b| matches!(b, b' ' | b'\t')) {
            work.tick(at)?;
            at += 1;
        }
        let Some(mut at) = line_break(src, at, work) else {
            break;
        };
        loop {
            work.tick(at)?;
            while src.get(at).is_some_and(|b| matches!(b, b' ' | b'\t')) {
                work.tick(at)?;
                at += 1;
            }
            match line_break(src, at, work) {
                Some(next) => at = next,
                None => break,
            }
        }
        // Byte columns: a tab is one column here, unlike layout rows.
        let column = column_at(src, at, origin, work);
        if state.indents.len() > 1
            && column <= u32::from(state.indents[state.indents.len() - 1].column)
        {
            break;
        }
        if terminated(config, src, at, column, work) {
            break;
        }
        let mut next = pattern(tables, *start, src, at, work);
        if let Some(boundary) = repeat_boundary {
            let mut suffix = next.unwrap_or(at);
            while src
                .get(suffix)
                .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
            {
                work.tick(suffix)?;
                suffix += 1;
            }
            let begin = suffix;
            while src.get(suffix) == Some(boundary) {
                work.tick(suffix)?;
                suffix += 1;
            }
            if suffix - begin > 1 {
                next = Some(suffix - 1);
            }
        }
        let Some(next) = next else {
            break;
        };
        if next <= at {
            break;
        }
        end = next;
        continued = true;
    }
    continued.then(|| Matched::plain(pos, end))
}

pub(super) fn balanced(
    primitive: &Primitive,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    let Primitive::Balanced {
        prefixes,
        pairs,
        stops,
        escape,
        trim,
    } = primitive
    else {
        return None;
    };
    let prefix = work
        .rows(prefixes, pos)
        .filter(|p| work.starts(src, pos, p))
        .max_by_key(|p| p.len())?;
    if let Some(trim) = trim {
        return counted(prefix, pairs, stops, *escape, trim, src, pos, work);
    }
    let mut stack = [0u8; DEPTH];
    let mut depth = 0;
    for &b in work.rows(prefix, pos) {
        if let Some(pair) = pairs
            .as_chunks::<2>()
            .0
            .iter()
            .take_while(|_| work.allowed(pos))
            .find(|p| p[0] == b)
        {
            if depth == DEPTH {
                return None;
            }
            stack[depth] = pair[1];
            depth += 1;
        }
    }
    let enclosed = depth > 0;
    let mut end = pos + prefix.len();
    while let Some(&b) = src.get(end) {
        work.tick(end)?;
        if depth == 0 && work.has(stops, end, b) {
            break;
        }
        if Some(b) == *escape && end + 1 < src.len() {
            end += 2;
            continue;
        }
        if depth > 0 && stack[depth - 1] == b {
            depth -= 1;
            end += 1;
            if enclosed && depth == 0 {
                return Some(Matched::plain(pos, end));
            }
            continue;
        }
        if let Some(pair) = pairs
            .as_chunks::<2>()
            .0
            .iter()
            .take_while(|_| work.allowed(end))
            .find(|p| p[0] == b)
        {
            if depth == DEPTH {
                return None;
            }
            stack[depth] = pair[1];
            depth += 1;
        } else if pairs
            .as_chunks::<2>()
            .0
            .iter()
            .take_while(|_| work.allowed(end))
            .any(|p| p[1] == b)
        {
            break;
        }
        end += 1;
    }
    (depth == 0 && end > pos).then(|| Matched::plain(pos, end))
}

/// Counted balanced run: every pair keeps its own count, so `(` stays open
/// across `[...]` and `}` (bash `${f%[a(b]c}` is one regex, `${f%(a}b)}` stops
/// at `}`); an unmatched closer ends the token and unclosed openers are kept.
/// Trailing `trim` bytes stay out unless the first pair is open.
#[allow(clippy::too_many_arguments)]
fn counted(
    prefix: &[u8],
    pairs: &[u8],
    stops: &[u8],
    escape: Option<u8>,
    trim: &[u8],
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    let mut open = [0u32; DEPTH];
    if pairs.len() / 2 > DEPTH {
        return None;
    }
    for &b in prefix {
        if let Some(i) = pairs.as_chunks::<2>().0.iter().position(|p| p[0] == b) {
            open[i] += 1;
        }
    }
    let mut end = pos + prefix.len();
    let mut solid = end;
    while let Some(&b) = src.get(end) {
        work.tick(end)?;
        if open.iter().all(|&c| c == 0) && work.has(stops, end, b) {
            break;
        }
        if Some(b) == escape && end + 1 < src.len() {
            end += 2;
            solid = end;
            continue;
        }
        if let Some(i) = pairs.as_chunks::<2>().0.iter().position(|p| p[1] == b) {
            if open[i] == 0 {
                break;
            }
            open[i] -= 1;
        } else if let Some(i) = pairs.as_chunks::<2>().0.iter().position(|p| p[0] == b) {
            open[i] = open[i].checked_add(1)?;
        }
        end += 1;
        if !trim.contains(&b) {
            solid = end;
        }
    }
    let end = if open[0] > 0 { end } else { solid };
    (end > pos).then(|| Matched::plain(pos, end))
}
