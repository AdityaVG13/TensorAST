//! A delimiter group is the one opener/body/closer span primitive: opener =
//! prefix, then a counted marker run or a captured name, then a pair-open
//! byte; closer = the pair-close byte, the same count or name, the prefix's
//! tail. Raw strings (`r#".."#`, `[==[..]==]`, `r"-(..)-"`, `R"d(..)d"`,
//! `{id|..|id}`) and block comments (`(*..*)`, `{-..-}`, `<!--..-->`) are all
//! rows of it. Quoted/interpolated content shares the bounded stacks.
//! Matching never allocates or copies an identifier out of the source.
use super::{
    DEPTH, Delimiter, Effect, Frame, Matched, Phase, QuoteFrame, ScanState, ScannerConfig, Work,
};

pub(super) fn counted(
    config: &ScannerConfig,
    state: &ScanState,
    group: u16,
    phase: Phase,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    let spec = config.delimiters.get(usize::from(group))?;
    // A bare group leaves its pair bytes to the grammar (C++ `R"d(` lexes `(`
    // itself); a peeked tail is required but not consumed (OCaml `|id` before
    // `}`: oracle `{x|a|xb|x}` has content `a|xb`).
    let bare = usize::from(spec.bare);
    let peek = |frame: &Frame| {
        spec.tails
            .get(usize::from(frame.prefix))
            .filter(|_| spec.peek)
            .map_or(0, |t| t.len())
    };
    match phase {
        Phase::Open => {
            if state.frames.len() == DEPTH {
                return None;
            }
            let (end, frame) = opener(spec, group, src, pos, work)?;
            // A bare name is optional: an empty one is no token (C++ `R"(`).
            let end = end - bare;
            return (end > pos).then_some(Matched {
                start: pos,
                end,
                effect: Effect::Push(frame),
            });
        }
        Phase::Whole => {
            let (open, frame) = opener(spec, group, src, pos, work)?;
            let end = match body(config, spec, &frame, src, open, true, work)? {
                (_, Some(end)) => end - peek(&frame),
                (end, None) if spec.eof => end,
                _ => return None,
            };
            return Some(Matched::plain(pos, end));
        }
        _ => {}
    }
    let content_end = |frame: &Frame| {
        let (stop, close) = body(config, spec, frame, src, pos, true, work)?;
        (close.is_some() || spec.eof).then_some(stop)
    };
    let top = state.frames.as_slice().last().filter(|f| f.group == group);
    let Some(frame) = top else {
        // Content with no open frame of its group follows an opener the
        // grammar lexed itself (Rust `/*`, C++ `R"(` with no name), so the
        // body ends at the group's first closer with no count and no name.
        if phase != Phase::Content {
            return None;
        }
        let frame = Frame {
            group,
            close: spec.pairs.first()?.1,
            ..Frame::default()
        };
        let stop = content_end(&frame)?;
        return (stop > pos || spec.empty).then(|| Matched::plain(pos, stop));
    };
    match phase {
        Phase::Close => {
            if spec.empty && frame.stage == 0 {
                return None;
            }
            let end = closer(spec, frame, src, pos.checked_sub(bare)?, work)? - peek(frame);
            Some(Matched {
                start: pos,
                end,
                effect: Effect::Pop,
            })
        }
        Phase::Content => {
            let stop = content_end(frame)?;
            if stop == pos && (!spec.empty || frame.stage != 0) {
                return None;
            }
            Some(Matched {
                start: pos,
                end: stop,
                effect: Effect::Content,
            })
        }
        _ => None,
    }
}

/// The longest opener of `spec` at `pos`: (end after its pair byte, frame).
fn opener(
    spec: &Delimiter,
    group: u16,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<(usize, Frame)> {
    let mut found: Option<(usize, Frame)> = None;
    for (i, prefix) in work.rows(&spec.prefixes, pos).enumerate() {
        if !work.starts(src, pos, prefix) {
            continue;
        }
        let mut end = pos + prefix.len();
        let mut count = 0;
        if let Some(marker) = spec.marker {
            while src.get(end) == Some(&marker) {
                work.tick(end)?;
                count += 1;
                end += 1;
            }
        }
        // OCaml oracle: `(* {%M.id x|*)|x} *)` and `(* {%id |*)|} *)` are one
        // comment each; the lead (extension id, blanks) is not the name.
        if let Some((tables, root)) = &spec.lead
            && let Some(lead) = super::runs::pattern(tables, *root, src, end, work)
        {
            end = lead.max(end);
        }
        // A captured name is a bounded run of class bytes (OCaml `{X|` is not
        // a quoted string in a comment: oracle ends `(* {X|x *) y|X} *)` at 10).
        let capture_start = end;
        while end - capture_start < usize::from(spec.capture_max)
            && src.get(end).is_some_and(|&b| {
                spec.capture
                    .get(usize::from(b >> 3))
                    .is_some_and(|m| (m >> (b & 7)) & 1 == 1)
            })
        {
            work.tick(end)?;
            end += 1;
        }
        let Some(&(_, close)) = work
            .rows(&spec.pairs, end)
            .find(|(open, _)| src.get(end) == Some(open))
        else {
            continue;
        };
        let frame = Frame {
            group,
            prefix: u16::try_from(i).ok()?,
            count,
            close,
            stage: 0,
            capture_start: u32::try_from(capture_start).ok()?,
            capture_end: u32::try_from(end).ok()?,
        };
        if found.is_none_or(|(e, _)| end + 1 > e) {
            found = Some((end + 1, frame));
        }
    }
    found
}

/// End of the frame's closer at `pos`, tail included.
fn closer(
    spec: &Delimiter,
    frame: &Frame,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<usize> {
    work.tick(pos)?;
    if src.get(pos) != Some(&frame.close) {
        return None;
    }
    let mut end = pos + 1;
    if let Some(marker) = spec.marker {
        for _ in 0..frame.count {
            work.tick(end)?;
            if src.get(end) != Some(&marker) {
                return None;
            }
            end += 1;
        }
    }
    let name = src.get(frame.capture_start as usize..frame.capture_end as usize)?;
    if !name.is_empty() {
        if !work.starts(src, end, name) {
            return None;
        }
        end += name.len();
    }
    let tail = spec.tails.get(usize::from(frame.prefix))?;
    work.starts(src, end, tail).then_some(end + tail.len())
}

/// Scans a body from `at` to the frame's closer at depth zero and returns
/// (closer start, closer end), or (EOF, None) when no closer follows. `None`
/// is a refusal: more than `max` body units (an escape pair is one unit).
/// With `skips`, spans of the listed groups are jumped over whole; one that
/// runs to EOF under its group's `eof` carries the body to EOF. Oracle (OCaml):
/// `(* a "x *) y" b *)`, `(* it's '"' ok *)` and `(* {|x *) y|} *)` are one
/// comment each; `(* "unterminated *)\nlet z = 1` is a comment to EOF.
fn body(
    config: &ScannerConfig,
    spec: &Delimiter,
    frame: &Frame,
    src: &[u8],
    mut at: usize,
    skips: bool,
    work: Work<'_>,
) -> Option<(usize, Option<usize>)> {
    let mut depth = 0usize;
    let mut units = 0u16;
    // A body with no nesting, skips, word runs or unit bound only stops at its
    // closer byte or an escape: the bytes between are one tick each (the closer
    // probe's), charged in one call. Lua `--[[` content probed with no open
    // frame scanned to EOF per probe byte by byte: all of perf_10k's 2.8 ms.
    let plain =
        !spec.nested && spec.skips.is_empty() && spec.word.is_none() && spec.max == u16::MAX;
    'scan: while at < src.len() {
        if plain {
            let next = src[at..]
                .iter()
                .position(|&b| b == frame.close || Some(b) == spec.escape)
                .map_or(src.len(), |i| at + i);
            if next > at {
                // Charged per 256-byte run at its last byte, so a progress
                // callback still observes the scan advancing.
                let mut from = at;
                while from < next {
                    let to = next.min(from + 256);
                    work.ticks(to - 1, to - from)?;
                    from = to;
                }
                at = next;
                if at == src.len() {
                    break;
                }
            }
        }
        if let Some(end) = closer(spec, frame, src, at, work) {
            if depth == 0 {
                return Some((at, Some(end)));
            }
            depth -= 1;
            at = end;
            continue;
        }
        if spec.nested
            && let Some((end, _)) = opener(spec, frame.group, src, at, work)
        {
            depth = depth.checked_add(1)?;
            at = end;
            continue;
        }
        for &group in work.rows(&spec.skips, at).take_while(|_| skips) {
            let Some(inner) = config.delimiters.get(usize::from(group)) else {
                continue;
            };
            let Some((open, span)) = opener(inner, group, src, at, work) else {
                continue;
            };
            match body(config, inner, &span, src, open, false, work) {
                Some((_, Some(end))) => {
                    at = end;
                    continue 'scan;
                }
                Some((end, None)) if inner.eof => return Some((end, None)),
                _ => {}
            }
        }
        if spec.max != u16::MAX {
            if units == spec.max {
                return None;
            }
            units += 1;
        }
        let unit = spec.word.as_ref().and_then(|(tables, root)| {
            super::runs::pattern(tables, *root, src, at, work).filter(|&end| end > at)
        });
        let step = if let Some(end) = unit {
            end - at
        } else if Some(src[at]) == spec.escape {
            1 + spec
                .escape_unit
                .as_ref()
                .and_then(|(tables, root)| super::runs::pattern(tables, *root, src, at + 1, work))
                .map_or(1, |end| (end - at - 1).max(1))
        } else {
            1
        };
        at = (at + step).min(src.len());
    }
    Some((src.len(), None))
}

pub(super) enum Quoted {
    Matched(Matched),
    Exhausted,
}

#[allow(clippy::too_many_lines)]
pub(super) fn quoted(
    config: &ScannerConfig,
    state: &ScanState,
    phase: Phase,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Quoted> {
    let spec = &config.quotes;
    if phase == Phase::Open {
        if state.strings.len() == DEPTH {
            return None;
        }
        // The prefix is any case-folded run of declared prefix letters, in any
        // order and length; the empty run only if `""` is declared. Python
        // oracles (A and B): `UR'x'`, `Rb'x'`, `rr'x'`, `rubf'x'`, `bbbbbb'x'`
        // each lex one string_start spanning the whole run plus the quote.
        let letter = |b: u8| {
            spec.prefixes
                .iter()
                .any(|p| p.iter().any(|c| c.eq_ignore_ascii_case(&b)))
        };
        let mut start = pos;
        while let Some(&b) = src.get(start) {
            work.tick(start)?;
            if !letter(b) {
                break;
            }
            start += 1;
        }
        if start == pos && !spec.prefixes.iter().any(|p| p.is_empty()) {
            return None;
        }
        let &quote = src.get(start)?;
        if !work.has(&spec.quotes, start, quote) {
            return None;
        }
        let length = if work.has(&spec.triple, start, quote) && work.starts(src, start, &[quote; 3])
        {
            3
        } else {
            1
        };
        let frame = QuoteFrame {
            quote,
            length,
            raw: work
                .bytes(src, pos, start)
                .any(|b| work.has(&spec.raw, pos, b.to_ascii_lowercase())),
            interpolate: work
                .bytes(src, pos, start)
                .any(|b| work.has(&spec.interpolate, pos, b.to_ascii_lowercase())),
            bytes: work
                .bytes(src, pos, start)
                .any(|b| work.has(&spec.bytes, pos, b.to_ascii_lowercase())),
        };
        return Some(Quoted::Matched(Matched {
            start: pos,
            end: start + usize::from(length),
            effect: Effect::QuotePush(frame),
        }));
    }
    let frame = state.strings.last()?;
    let close = |at| (0..usize::from(frame.length)).all(|n| src.get(at + n) == Some(&frame.quote));
    // In a raw string the escape byte before the quote, itself or a line break
    // forms a pair that is never content on its own; the escape before any
    // other byte is a lone byte that is not content either (what follows is).
    // Python oracle: `r"\\"` -> string_end spans `\\"`; `r"\""` likewise;
    // `r"a\\"` -> content `a\\`; `rf"\{0}"` -> no scanner content (the
    // grammar lexes `\`); `rf"a\{0}"` -> content `a\`; `r"\x"` -> content `\x`.
    let raw_pair = |at: usize| {
        frame.raw
            && src.get(at).copied() == spec.escape
            && src.get(at + 1).is_some_and(|&n| {
                n == frame.quote || Some(n) == spec.escape || matches!(n, b'\r' | b'\n')
            })
    };
    match phase {
        Phase::Close => {
            let mut at = pos;
            while raw_pair(at) {
                work.tick(at)?;
                at += 2;
            }
            close(at).then(|| {
                Quoted::Matched(Matched {
                    start: pos,
                    end: at + usize::from(frame.length),
                    effect: Effect::QuotePop,
                })
            })
        }
        Phase::Escape if frame.interpolate => {
            let &b = src.get(pos)?;
            (work.has(&spec.braces, pos, b) && src.get(pos + 1) == Some(&b))
                .then(|| Quoted::Matched(Matched::plain(pos, pos + 2)))
        }
        Phase::Content => {
            let mut end = pos;
            let mut content = false;
            while let Some(&b) = src.get(end) {
                work.tick(end)?;
                if b == 0 {
                    return None;
                }
                if close(end) {
                    break;
                }
                if b == frame.quote {
                    let stop = end + 1 + usize::from(src.get(end + 1) == Some(&b));
                    return Some(Quoted::Matched(Matched::plain(pos, stop)));
                }
                // A single-line quote consumes a leading LF when no content
                // precedes it (`"\nxyz"` and `f"{a}\nxyz"` are one string; `\r`
                // is ordinary content), and declines without popping or
                // emitting zero-width content once LF follows content.
                if frame.length == 1 && content && b == b'\n' {
                    return None;
                }
                if frame.interpolate && work.has(&spec.braces, end, b) {
                    break;
                }
                // A byte string has no text escapes: the escape byte before a
                // `bytes_plain` byte stays content with it. Python oracles (A and
                // B): `b"\N{A}"`, `B"\U12345678"`, `b"\u1234"` -> one
                // string_content, no escape_sequence; `b"\u1234\x12\n\101"` keeps
                // the last three escapes; `"\N{A}"` and `u"\N{A}"` are escapes.
                let plain = frame.bytes
                    && Some(b) == spec.escape
                    && src
                        .get(end + 1)
                        .is_some_and(|&n| work.has(&spec.bytes_plain, end, n));
                if Some(b) == spec.escape && !plain {
                    if !frame.raw {
                        break;
                    }
                    // A raw quote may be escaped but the backslash remains content.
                    end += if raw_pair(end) { 2 } else { 1 };
                } else {
                    content = true;
                    end += 1;
                }
            }
            if end == src.len() && end > pos {
                return Some(Quoted::Exhausted);
            }
            (end > pos && content).then(|| Quoted::Matched(Matched::plain(pos, end)))
        }
        _ => None,
    }
}
