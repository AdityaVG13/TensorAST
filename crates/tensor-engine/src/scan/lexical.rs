//! Local byte primitives: guarded literals, line boundaries, quote runs,
//! delimiter-bounded runs and statement boundaries.
use super::{DEPTH, Effect, Matched, Primitive, ScanState, Skip, StackOp, Work, skip, word};

/// First-byte membership of string rows, computed once when a primitive loads.
pub(super) fn first_bytes(rows: &[super::model::SmallBytes]) -> [u64; 4] {
    let mut mask = [0_u64; 4];
    for row in rows {
        if let Some(&byte) = row.first() {
            mask[usize::from(byte) / 64] |= 1 << (byte % 64);
        }
    }
    mask
}

/// One stop row starts at `at`, using the primitive's first-byte mask so
/// ordinary content costs one bit test instead of one comparison per row.
#[inline]
fn stops_at(src: &[u8], at: usize, mask: [u64; 4], rows: &[super::model::SmallBytes]) -> bool {
    let Some(&byte) = src.get(at) else {
        return false;
    };
    if mask[usize::from(byte) / 64] & (1 << (byte % 64)) == 0 {
        return false;
    }
    rows.iter().any(|row| {
        row.first() == Some(&byte)
            && at
                .checked_add(row.len())
                .and_then(|end| src.get(at..end))
                .is_some_and(|prefix| prefix == &row[..])
    })
}

#[allow(clippy::too_many_lines)]
pub(super) fn scan(
    primitive: &Primitive,
    state: &ScanState,
    src: &[u8],
    original: usize,
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    match primitive {
        // A zero-width answer sits after the skipped trivia unless its row
        // declares `peek`; the primitive kind decides nothing (see `borrow`).
        Primitive::Eof => (pos == src.len()).then(|| Matched::plain(pos, pos)),
        // The scanner's own end verdict: the reference reports its end token
        // before the last byte only when nothing else can be lexed there and
        // ordinary content still follows, so the caller's next read resumes
        // (`_eof` mid-file; a document that only ends keeps the builtin end).
        Primitive::EofExhausted => {
            let follows = src.get(pos..).is_some_and(|rest| {
                rest.iter()
                    .any(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            });
            (pos == src.len() || (work.is_exhausted() && follows)).then(|| Matched::plain(pos, pos))
        }
        Primitive::Adjacent => (pos == original
            && src.get(pos).is_some_and(|b| !b.is_ascii_whitespace()))
        .then(|| Matched::plain(pos, pos)),
        Primitive::Pattern { tables, start } => {
            super::runs::pattern(tables, *start, src, pos, work).map(|end| Matched::plain(pos, end))
        }

        Primitive::Start => (!state.started && original == 0).then_some(Matched {
            start: 0,
            end: 0,
            effect: Effect::Start,
        }),
        Primitive::Literal {
            text,
            word: boundary,
            stack,
            suppress,
            newline,
        } => {
            if !work.starts(src, pos, text) {
                return None;
            }
            let effect = match *stack {
                StackOp::None => Effect::None,
                StackOp::Push if state.punctuation.len() < DEPTH => {
                    Effect::Punctuation(StackOp::Push, *suppress)
                }
                StackOp::Pop => Effect::Punctuation(StackOp::Pop, *suppress),
                StackOp::LayoutPush
                    if state.indents.len() > 1 && state.indents.len() < DEPTH =>
                {
                    Effect::Indent(super::layout::EXPLICIT)
                }
                StackOp::LayoutPop if super::layout::explicit(state) => Effect::Dedent,
                StackOp::Push | StackOp::LayoutPush | StackOp::LayoutPop => return None,
            };
            let end = pos + text.len();
            if *boundary && src.get(end).is_some_and(|b| word(*b)) {
                return None;
            }
            if !newline
                && state.punctuation.len() == 0
                && work.bytes(src, original, pos).any(|b| *b == b'\n')
            {
                return None;
            }
            Some(Matched {
                start: pos,
                end,
                effect,
            })
        }
        Primitive::LineEnd {
            eof,
            suppress,
            join,
            consume,
        } => {
            if *suppress && state.punctuation.len() > 0 && state.punctuation.last() == Some(&true) {
                return None;
            }
            if pos == src.len() {
                return eof.then(|| Matched::plain(pos, pos));
            }
            let end = super::geometry::line_break(src, pos, work)?;
            if !join.is_empty() && state.punctuation.len() > 0 {
                let after = skip(src, end, Skip::Space, work);
                if work.starts(src, after, join)
                    && !src.get(after + join.len()).is_some_and(|b| word(*b))
                {
                    return None;
                }
            }
            Some(Matched::plain(pos, if *consume { end } else { pos }))
        }
        Primitive::Boundary { following, unicode } => {
            if pos == original || !work.bytes(src, original, pos).any(u8::is_ascii_whitespace) {
                return None;
            }
            let &next = src.get(pos)?;
            (work.has(following, pos, next) || (*unicode && next >= 0x80 && next != 0xff))
                .then(|| Matched::plain(pos, pos))
        }
        Primitive::QuoteRun {
            quote,
            length,
            end,
            extra,
        } => {
            let mut count = 0;
            while src.get(pos + count) == Some(quote) {
                work.tick(pos + count)?;
                count += 1;
            }
            let length = usize::from(*length);
            if *end {
                (count >= length)
                    .then(|| Matched::plain(pos, pos + count.min(length + usize::from(*extra))))
            } else {
                (count > 0 && count < length).then(|| Matched::plain(pos, pos + count))
            }
        }

        Primitive::Until {
            prefixes,
            stops,
            mask,
            escape,
            empty,
            newline_content,
            require_stop,
            ..
        } => {
            let prefix = work
                .rows(prefixes, pos)
                .filter(|p| work.starts(src, pos, p))
                .max_by_key(|p| p.len())?;
            let mut end = pos + prefix.len();
            // One permission charge per byte, and a first-byte filter so a
            // stop list with many shared prefixes (Kotlin's 54 `$` stops)
            // costs one mask test per ordinary byte instead of one charged
            // prefix comparison per row. Same stops, same first match.
            while end < src.len() {
                if !work.allowed(end) {
                    return None;
                }
                if stops_at(src, end, *mask, stops) {
                    break;
                }
                if src.get(end).copied() == *escape && end + 1 < src.len() {
                    end += 2;
                } else {
                    end += 1;
                }
            }
            // PHP `"workspace;\n$version = 1;\n` (oracle): the string part after
            // `$version` runs to EOF unterminated and is refused, so `= 1;` lexes
            // as ordinary tokens inside the recovered assignment.
            if *require_stop && end >= src.len() {
                return None;
            }
            if *newline_content
                && work.bytes(src, pos, end).any(|b| *b == b'\n')
                && work.bytes(src, pos, end).all(u8::is_ascii_whitespace)
            {
                return None;
            }
            (*empty || end > pos).then(|| Matched::plain(pos, end))
        }
        Primitive::Terminator { .. } => terminator(primitive, state, src, original, work),
        _ => None,
    }
}

fn terminator(
    primitive: &Primitive,
    state: &ScanState,
    src: &[u8],
    original: usize,
    work: Work<'_>,
) -> Option<Matched> {
    let Primitive::Terminator {
        closers,
        continuation,
        prefixes,
        words,
        exceptions,
        comments,
        same_line,
        interior_newline,
        hold_comments,
    } = primitive
    else {
        return None;
    };
    let mut after = skip(src, original, Skip::Space, work);
    let mut newline = work.bytes(src, original, after).any(|b| *b == b'\n');
    // A hold (`ScanState::hold`) absorbs the first line break between the
    // held token and the next real token; a hold comment with a whitespace
    // closer (`// c\n`) spends the hold with its own break and no later
    // comment closer counts. MoonBit oracle: `for\n  i = 0` and
    // `for // a\n  // b\n  i = 0` insert nothing; `for\n\n  i` and
    // `for // a\n\n  i` insert.
    if let Some(held) = state.hold.map(|h| h as usize).filter(|h| *h <= original)
        && !hold_comments.is_empty()
        && let Some((end, breaks)) = held_breaks(hold_comments, src, held, original, work)
    {
        after = end;
        newline = breaks;
    }
    // Same-line comments are trivia before the boundary, so it stays before
    // them. JavaScript oracle: `let a // c\nlet b` and `let a /* c */\nlet b`
    // end the declaration at `a`. A whitespace closer (`\n`) is not part of
    // the comment. With `interior_newline`, a break inside a comment is the
    // boundary and the very next byte decides (`let a /* c\n */ = 1` inserts,
    // `let a /* c\n */= 1` does not), and a comment closed by a line break is
    // one (`let a // c` at EOF). Otherwise interior breaks are ignored (`x = a
    // /* c\n */ let b` inserts nothing) and a line-closed comment silences
    // the following trivia break, leaving only closers (`{ x = a // c\n}` inserts
    // before the comment, `x = a // c\n\nb` does not). EOF right after a
    // same-line comment inserts nothing (`let a /* c */`).
    let (mut settled, mut skipped) = (false, false);
    while !newline {
        let Some((open, close)) = work
            .rows(same_line, after)
            .find(|(open, _)| work.starts(src, after, open))
        else {
            break;
        };
        work.tick(after)?;
        skipped = true;
        let body = after + open.len();
        let mut end = body;
        while end < src.len() && !work.starts(src, end, close) {
            work.tick(end)?;
            end += 1;
        }
        let interior = work.bytes(src, body, end).any(|b| *b == b'\n');
        let line = close.iter().all(u8::is_ascii_whitespace);
        if end < src.len() && !line {
            end += close.len();
        }
        if interior && *interior_newline {
            (after, newline, settled) = (end, true, true);
            break;
        }
        if line {
            newline |= *interior_newline;
        }
        after = skip(src, end, Skip::Space, work);
        // A line comment absorbs its own terminating break. A subsequent
        // block comment has a distinct closer and does not absorb the next LF.
        newline |= !line && work.bytes(src, end, after).any(|b| *b == b'\n');
    }
    // A boundary before trivia depends on the first real byte after it. A
    // newline *inside* a block comment is not a physical layout boundary.
    if newline && !settled {
        while let Some((open, close)) = work
            .rows(comments, after)
            .find(|(open, _)| work.starts(src, after, open))
        {
            work.tick(after)?;
            after += open.len();
            while after < src.len() && !work.starts(src, after, close) {
                work.tick(after)?;
                after += 1;
            }
            if after < src.len() {
                after += close.len();
            }
            after = skip(src, after, Skip::Space, work);
        }
    }
    let next = src.get(after).copied();
    let exception = work
        .rows(exceptions, after)
        .any(|s| work.starts(src, after, s));
    if !exception
        && (next.is_some_and(|b| work.has(continuation, after, b))
            || work
                .rows(prefixes, after)
                .any(|s| work.starts(src, after, s))
            || work.rows(words, after).any(|s| {
                work.starts(src, after, s) && !src.get(after + s.len()).is_some_and(|b| word(*b))
            }))
    {
        return None;
    }
    (newline
        || next.is_some_and(|b| work.has(closers, after, b))
        || after == src.len() && !skipped)
        .then(|| Matched::plain(original, original))
}

/// Walks whitespace and hold comments from a hold to the next real token.
/// `None` when something else stands between the hold and `original` (the
/// hold is spent) or the walk is denied; otherwise the token start and
/// whether a line break remains after the absorbed one.
fn held_breaks(
    comments: &[super::CommentPair],
    src: &[u8],
    held: usize,
    original: usize,
    work: Work<'_>,
) -> Option<(usize, bool)> {
    let (mut pos, mut absorbed, mut breaks) = (held, false, false);
    loop {
        let end = skip(src, pos, Skip::Space, work);
        for _ in work.bytes(src, pos, end).filter(|b| **b == b'\n') {
            breaks |= absorbed;
            absorbed = true;
        }
        pos = end;
        let Some((open, close)) = comments
            .iter()
            .find(|(open, _)| work.starts(src, pos, open))
        else {
            break;
        };
        work.tick(pos)?;
        let mut end = pos + open.len();
        while end < src.len() && !work.starts(src, end, close) {
            work.tick(end)?;
            end += 1;
        }
        if end < src.len() {
            end += close.len();
        }
        if close.iter().all(u8::is_ascii_whitespace) {
            absorbed = true;
        }
        pos = end;
    }
    (pos >= original).then_some((pos, breaks))
}
