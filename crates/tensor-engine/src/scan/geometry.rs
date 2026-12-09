//! Physical line geometry shared by every primitive: line breaks, byte
//! columns, layout blanks and indentation bytes.
use super::{PositionOrigin, Work};

/// The end of a CRLF or LF line break at `pos`.
pub(super) fn line_break(src: &[u8], pos: usize, work: Work<'_>) -> Option<usize> {
    if work.starts(src, pos, b"\r\n") {
        Some(pos + 2)
    } else if src.get(pos) == Some(&b'\n') {
        Some(pos + 1)
    } else {
        None
    }
}

/// [`line_break`], where a lone CR also ends a line.
pub(super) fn any_break(src: &[u8], pos: usize, work: Work<'_>) -> Option<usize> {
    line_break(src, pos, work).or_else(|| (src.get(pos) == Some(&b'\r')).then_some(pos + 1))
}

/// Byte column of `pos` (a tab is one byte): counted from the last LF in
/// `origin.byte..pos`, else from the origin's column.
pub(super) fn column_at(src: &[u8], pos: usize, origin: PositionOrigin, work: Work<'_>) -> u32 {
    let base = origin.byte as usize;
    work.rposition(src, base, pos, |b| b == b'\n').map_or_else(
        || origin.column.saturating_add(u32::try_from(pos - base).unwrap_or(u32::MAX)),
        |n| u32::try_from(pos - n - 1).unwrap_or(u32::MAX),
    )
}

/// The layout column after blank `b`: tab stops every `tab`, a form feed
/// resets it; `None` for any other byte.
pub(super) fn blank_column(column: u16, b: u8, tab: u16) -> Option<u16> {
    match b {
        b' ' => Some(column.saturating_add(1)),
        b'\t' => Some((column / tab).saturating_add(1).saturating_mul(tab)),
        b'\x0c' => Some(0),
        _ => None,
    }
}

/// [`blank_column`]'s indentation sibling: a space advances one byte column, a
/// tab advances to the next stop, and any other byte ends the run (`None`).
pub(super) fn indent_column(column: usize, b: u8, tab: usize) -> Option<usize> {
    let tab = tab.max(1);
    match b {
        b' ' => Some(column.saturating_add(1)),
        b'\t' => Some((column / tab).saturating_add(1).saturating_mul(tab)),
        _ => None,
    }
}

/// Whether `b` indents a heredoc line under `policy`.
/// 1: tabs. 2: space and tab. 3: POSIX ASCII whitespace except LF
/// (tab, VT, FF, CR, space). 0 and any other value indent nothing.
/// LF stays a line break. A CR that begins CRLF is a break, not indent;
/// callers recognize that pair before consulting this predicate.
pub(super) fn indent_byte(policy: u8, b: u8) -> bool {
    match policy {
        1 => b == b'\t',
        2 => matches!(b, b' ' | b'\t'),
        3 => matches!(b, b' ' | b'\t' | b'\x0b' | b'\x0c' | b'\r'),
        _ => false,
    }
}

/// The leading spaces of the line that starts at `line` (read up to `end`):
/// where they end, and the line's physical width there.
pub(super) fn spaces(
    src: &[u8],
    line: usize,
    end: usize,
    origin: PositionOrigin,
    work: Work<'_>,
) -> (usize, usize) {
    let count = work
        .bytes(src, line, end)
        .take_while(|b| **b == b' ')
        .count();
    let width = if line == origin.byte as usize {
        origin.column as usize + count
    } else {
        count
    };
    (line + count, width)
}
