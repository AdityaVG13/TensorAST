//! Paired regions and FIFO line-delimited regions.
//! All spelling, interpolation and indentation policy comes from scanner data.
use super::geometry::{any_break, indent_byte};
use super::model::SmallBytes;
use super::{DEPTH, Effect, HeredocPhase, Matched, Phase, ScanState, ScannerConfig, Work, word};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Region {
    pub prefixes: Vec<SmallBytes>,
    pub quotes: SmallBytes,
    pub pairs: SmallBytes,
    pub raw: SmallBytes,
    pub words: SmallBytes,
    pub stops: Vec<SmallBytes>,
    pub escape: Option<u8>,
    pub suffix: SmallBytes,
    pub reject: SmallBytes,
    /// A nonempty content run that reaches EOF is no token.
    pub eof_fails: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct RegionFrame {
    pub group: u16,
    pub open: u8,
    pub close: u8,
    pub depth: u16,
    pub raw: bool,
    pub words: bool,
    pub empty: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Heredoc {
    pub prefixes: Vec<SmallBytes>,
    pub quotes: SmallBytes,
    pub raw_quotes: SmallBytes,
    pub name_class: SmallBytes,
    pub empty_name: bool,
    pub modifiers: SmallBytes,
    pub indent: u8,
    pub stops: Vec<SmallBytes>,
    pub escape: Option<u8>,
    /// The break opening the body, and one LF or lone CR opening a resumed
    /// content run, stay out of the token (bash oracle: `${v}\nb` content
    /// starts at `b`; `${v}\n${w}` leaves an empty content between them).
    /// A CRLF pair after an interpolation is content (`$x\r\nE` owns 11..13).
    /// The unopened body still skips its opening CRLF.
    pub skip_break: bool,
    pub trim_break: bool,
    pub end_follow: SmallBytes,
    /// A complete label closes before any following byte on the same line.
    pub end_at_label: bool,
    /// EOF right after the label also ends the body.
    pub end_eof: bool,
    /// The end token starts at its line start, owning the label's indentation.
    pub end_indent: bool,
    /// An escape pair is content text, not a boundary (bash oracle: `a \$x`
    /// is plain heredoc text, `a\\$x` still interpolates `$x`).
    pub escape_text: bool,
    /// A stop that is the first non-whitespace byte of an indented line is
    /// body text, not a split. Column 0 and a stop after a content byte still
    /// split. Bash sets this; PHP, Perl and Ruby do not.
    pub literal_indent_stops: bool,
    /// Nonempty `Content` that reaches EOF without a terminator owns that
    /// tail, final LF or not. Default off. `Begin` and `Plain` never gain it.
    /// `Whole` keeps its own completed-LF exception. `end_eof` still decides
    /// whether a label that actually matches closes at EOF.
    pub content_at_eof: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Pending {
    pub group: u16,
    pub start: u32,
    pub end: u32,
    pub indent: u8,
    pub raw: bool,
    pub active: bool,
}

#[allow(clippy::too_many_lines)]
pub(super) fn region(
    config: &ScannerConfig,
    state: &ScanState,
    group: u16,
    phase: Phase,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    if phase == Phase::EmptyOpen {
        config.regions.get(usize::from(group))?;
        return (pos == src.len() && state.regions.len() < DEPTH).then_some(Matched {
            start: pos,
            end: pos,
            effect: Effect::RegionPush(RegionFrame {
                group,
                empty: true,
                ..RegionFrame::default()
            }),
        });
    }
    if phase == Phase::Open {
        if state.regions.len() == DEPTH {
            return None;
        }
        let spec = config.regions.get(usize::from(group))?;
        let mut best: Option<Matched> = None;
        for prefix in work.rows(&spec.prefixes, pos) {
            if !work.starts(src, pos, prefix) {
                continue;
            }
            let at = pos + prefix.len();
            let &open = src.get(at)?;
            if if prefix.is_empty() {
                !work.has(&spec.quotes, at, open)
            } else {
                open.is_ascii_whitespace() || word(open) || work.has(&spec.reject, at, open)
            } {
                continue;
            }
            let close = spec
                .pairs
                .as_chunks::<2>()
                .0
                .iter()
                .take_while(|_| work.allowed(at))
                .find(|p| p[0] == open)
                .map_or(open, |p| p[1]);
            let frame = RegionFrame {
                group,
                open,
                close,
                depth: 0,
                raw: work.has(&spec.raw, at, open)
                    || prefix.last().is_some_and(|b| work.has(&spec.raw, at, *b)),
                words: prefix.last().is_some_and(|b| work.has(&spec.words, at, *b)),
                empty: false,
            };
            let found = Matched {
                start: pos,
                end: at + 1,
                effect: Effect::RegionPush(frame),
            };
            if best.is_none_or(|b| found.end > b.end) {
                best = Some(found);
            }
        }
        return best;
    }
    let mut frame = *state.regions.last()?;
    if frame.empty {
        let effect = match phase {
            Phase::Close => Effect::RegionPop,
            Phase::EmptyBoundary => Effect::None,
            _ => return None,
        };
        return (pos == src.len()).then_some(Matched {
            start: pos,
            end: pos,
            effect,
        });
    }
    let spec = config.regions.get(usize::from(frame.group))?;
    if phase == Phase::Close {
        let mut at = pos;
        if frame.words {
            while src.get(at).is_some_and(u8::is_ascii_whitespace) {
                work.tick(at)?;
                at += 1;
            }
        }
        if frame.depth != 0 || src.get(at) != Some(&frame.close) {
            return None;
        }
        let mut end = at + 1;
        while src
            .get(end)
            .is_some_and(|b| work.has(&spec.suffix, end, *b))
        {
            work.tick(end)?;
            end += 1;
        }
        return Some(Matched {
            start: at,
            end,
            effect: Effect::RegionPop,
        });
    }
    if phase != Phase::Content {
        return None;
    }
    // Array separators belong to the grammar, not the content repeat. Skipping
    // them here would join two bare elements into one string-content sequence.
    let start = pos;
    let mut end = start;
    while let Some(&b) = src.get(end) {
        work.tick(end)?;
        if b == frame.close {
            if frame.depth == 0 {
                break;
            }
            frame.depth -= 1;
        } else if b == frame.open && frame.open != frame.close {
            frame.depth = frame.depth.checked_add(1)?;
        }
        if frame.words && b.is_ascii_whitespace() {
            break;
        }
        if !frame.raw
            && work
                .rows(&spec.stops, end)
                .any(|s| work.starts(src, end, s))
        {
            break;
        }
        if Some(b) == spec.escape {
            if !frame.raw {
                break;
            }
            end += 1;
            if end < src.len() {
                end += 1;
            }
        } else {
            end += 1;
        }
    }
    // Ruby `x = "abc` (oracle): the content run reaches EOF and fails, so `"`
    // is an ERROR and `abc` an identifier. Perl's per-byte content does not.
    if spec.eof_fails && end == src.len() {
        return None;
    }
    (end > start).then_some(Matched {
        start,
        end,
        effect: Effect::RegionUpdate(frame),
    })
}

fn heredoc_indent(
    spec: &Heredoc,
    src: &[u8],
    pos: usize,
    mut at: usize,
    prefix_empty: bool,
    work: Work<'_>,
) -> (u8, usize) {
    let mut indent = spec.indent;
    if let Some(pair) = spec
        .modifiers
        .as_chunks::<2>()
        .0
        .iter()
        .take_while(|_| work.allowed(at))
        .find(|p| src.get(at) == Some(&p[0]))
    {
        indent = pair[1].saturating_sub(b'0').min(3);
        at += 1;
    } else if prefix_empty {
        let before = work.rposition(src, 0, pos, |b| !matches!(b, b' ' | b'\t'));
        if let Some(pair) = spec
            .modifiers
            .as_chunks::<2>()
            .0
            .iter()
            .take_while(|_| work.allowed(pos))
            .find(|p| before.is_some_and(|i| src[i] == p[0]))
        {
            indent = pair[1].saturating_sub(b'0').min(3);
        }
    }
    (indent, at)
}

fn heredoc_label(
    spec: &Heredoc,
    src: &[u8],
    mut at: usize,
    quote: Option<u8>,
    work: Work<'_>,
) -> Option<usize> {
    if let Some(quote) = quote {
        while src
            .get(at)
            .is_some_and(|b| *b != quote && !matches!(b, b'\r' | b'\n'))
        {
            work.tick(at)?;
            at += 1;
        }
        return (src.get(at) == Some(&quote)).then_some(at);
    }
    while src.get(at).is_some_and(|&b| {
        let member = if spec.name_class.is_empty() {
            word(b)
        } else {
            spec.name_class[usize::from(b / 8)] & (1 << (b % 8)) != 0
        };
        member || Some(b) == spec.escape
    }) {
        work.tick(at)?;
        if Some(src[at]) == spec.escape && at + 1 < src.len() {
            at += 1;
        }
        at += 1;
    }
    Some(at)
}

fn heredoc_open(
    spec: &Heredoc,
    state: &ScanState,
    group: u16,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    if state.pending.len() == DEPTH {
        return None;
    }
    let prefix = work
        .rows(&spec.prefixes, pos)
        .filter(|s| work.starts(src, pos, s))
        .max_by_key(|s| s.len())?;
    let (indent, mut at) = heredoc_indent(
        spec,
        src,
        pos,
        pos + prefix.len(),
        prefix.is_empty(),
        work,
    );
    let quote = src
        .get(at)
        .copied()
        .filter(|b| work.has(&spec.quotes, at, *b));
    if quote.is_some() {
        at += 1;
    }
    let start = at;
    let at = heredoc_label(spec, src, at, quote, work)?;
    if at == start && (!spec.empty_name || at == src.len()) {
        return None;
    }
    let end = at + usize::from(quote.is_some());
    Some(Matched {
        start: pos,
        end,
        effect: Effect::Enqueue(Pending {
            group,
            start: u32::try_from(start).unwrap_or(u32::MAX),
            end: u32::try_from(at).unwrap_or(u32::MAX),
            indent,
            raw: quote.is_some_and(|q| work.has(&spec.raw_quotes, start, q))
                || work.bytes(src, start, at).any(|b| Some(*b) == spec.escape),
            active: false,
        }),
    })
}

fn heredoc_close(
    spec: &Heredoc,
    frame: &Pending,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    let mut at = pos;
    if spec.trim_break {
        at = any_break(src, at, work).unwrap_or(at);
    }
    let line = work
        .rposition(src, 0, at, |b| b == b'\n')
        .map_or(0, |i| i + 1);
    if !work
        .bytes(src, line, at)
        .all(|b| indent_byte(frame.indent, *b))
    {
        return None;
    }
    let (start, end) = ending(spec, frame, src, line, work)?;
    if start < at {
        return None;
    }
    Some(Matched {
        start,
        end,
        effect: Effect::Dequeue,
    })
}

fn trim_heredoc_break(
    src: &[u8],
    start: usize,
    end: usize,
    indent_policy: u8,
    work: Work<'_>,
) -> Option<usize> {
    let mut boundary = end;
    // Space and tab stay the walk for policies 0–2. Policy 3 also
    // steps back over the indent `ending` consumed forward (VT, FF,
    // lone CR) so the break trim still sees the newline. The CR of
    // a CRLF is the break, not indent.
    while boundary > start {
        let b = src[boundary - 1];
        let indent = matches!(b, b' ' | b'\t')
            || (indent_byte(indent_policy, b)
                && !(b == b'\r' && src.get(boundary) == Some(&b'\n')));
        if !indent {
            break;
        }
        work.tick(boundary - 1)?;
        boundary -= 1;
    }
    if boundary > start && src[boundary - 1] == b'\n' {
        boundary -= 1;
        if boundary > start && src[boundary - 1] == b'\r' {
            boundary -= 1;
        }
        return Some(boundary);
    }
    Some(end)
}

fn scan_heredoc_body(
    spec: &Heredoc,
    frame: &Pending,
    phase: HeredocPhase,
    src: &[u8],
    start: usize,
    work: Work<'_>,
) -> Option<(usize, bool)> {
    // A preceding content token can own the terminator's indentation. At the
    // next call the cursor is on the label, not its physical line boundary.
    // Check that one prefix here; scanning it at every body byte is quadratic.
    let mut line = start;
    while line > 0
        && indent_byte(frame.indent, src[line - 1])
        && !(src[line - 1] == b'\r' && src.get(line) == Some(&b'\n'))
    {
        work.tick(line - 1)?;
        line -= 1;
    }
    let mut end = start;
    if line != start && ending(spec, frame, src, line, work).is_some_and(|(stop, _)| stop == start)
    {
        return Some((end, true));
    }
    let mut closed = false;
    while end < src.len() {
        work.tick(end)?;
        if let Some((stop, _)) = ending(spec, frame, src, end, work) {
            closed = true;
            end = if spec.trim_break {
                trim_heredoc_break(src, start, stop, frame.indent, work)?
            } else {
                stop
            };
            break;
        }
        if phase != HeredocPhase::Plain
            && !frame.raw
            && work
                .rows(&spec.stops, end)
                .any(|s| work.starts(src, end, s))
            && !line_leading_indent(spec, src, end, work)?
        {
            if phase == HeredocPhase::Whole {
                return None;
            }
            break;
        }
        if phase != HeredocPhase::Plain && Some(src[end]) == spec.escape && !frame.raw {
            if spec.escape_text {
                end = (end + 2).min(src.len());
                continue;
            }
            if phase == HeredocPhase::Whole {
                return None;
            }
            break;
        }
        end += 1;
    }
    Some((end, closed))
}

fn heredoc_body(
    spec: &Heredoc,
    frame: &Pending,
    phase: HeredocPhase,
    src: &[u8],
    pos: usize,
    after_break: bool,
    work: Work<'_>,
) -> Option<Matched> {
    let mut start = pos;
    let mut skipped = false;
    if !frame.active && spec.skip_break {
        if !after_break {
            if !matches!(src.get(pos), Some(b'\r' | b'\n')) {
                return None;
            }
            start = any_break(src, pos, work).unwrap_or(pos);
        }
    } else if spec.skip_break
        && phase == HeredocPhase::Content
        // Uncharged peek. `any_break` still charges a skipped LF or lone CR.
        // A CRLF is not that opening break: the content walk owns both bytes.
        && !(src.get(pos) == Some(&b'\r') && src.get(pos + 1) == Some(&b'\n'))
        && let Some(after) = any_break(src, pos, work)
    {
        start = after;
        skipped = true;
    }
    // A primitive that owns the body's opening break also owns the presentation
    // gap before its first content byte: the oracle's bash bodies start at the
    // first non-indent byte, with leading blank lines skipped entirely. A body
    // that is only blank lines is the empty token at the terminator. Content
    // runs after an interpolation keep their indentation (oracle
    // `cat <<E\\n${v}\\n  x\\nE\\n`: content 13..17 owns its two spaces).
    let head = if !frame.active && spec.skip_break {
        body_head(src, start, frame.indent, work)
    } else {
        None
    };
    let (end, closed) = scan_heredoc_body(spec, frame, phase, src, start, work)?;
    // Mid-line EOF never established a terminator: `cat <<E\nno end here` is
    // ERROR and the body does not own that unfinished line. Only the atomic
    // whole-body row may publish a completed line at EOF; missing-close
    // synthesis then owns the absent terminator (`cat <<E\n\x0eE\n` body
    // 8..11, MISSING `heredoc_end` 11..11). `content_at_eof` is the separate
    // opt-in for nonempty `Content` that reaches EOF with no terminator,
    // final LF or not. Begin and plain stay refused. `end_eof` still closes
    // a label that actually matches. This refusal adds no charge.
    let whole_completed_line =
        phase == HeredocPhase::Whole && end > start && src[end - 1] == b'\n';
    let content_tail = spec.content_at_eof && phase == HeredocPhase::Content && end > start;
    if !closed && spec.end_eof && end == src.len() && !whole_completed_line && !content_tail {
        return None;
    }
    if end == start
        && !skipped
        && phase != HeredocPhase::Begin
        && (phase != HeredocPhase::Whole || frame.active)
    {
        return None;
    }
    Some(Matched {
        start: head.filter(|head| *head <= end).unwrap_or(start),
        end,
        effect: Effect::Activate,
    })
}

pub(super) fn heredoc(
    config: &ScannerConfig,
    state: &ScanState,
    group: u16,
    phase: HeredocPhase,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<Matched> {
    let spec = config.heredocs.get(usize::from(group))?;
    if phase == HeredocPhase::Open {
        return heredoc_open(spec, state, group, src, pos, work);
    }
    let frame = state
        .pending
        .get(0)
        .filter(|p| state.pending.len() > 0 && p.group == group)?;
    // The grammar may own the opening break. Do not skip a second break when
    // the first content line is empty, or accept the middle of a CRLF pair.
    let after_break = pos > frame.end as usize
        && matches!(src.get(pos - 1), Some(b'\r' | b'\n'))
        && !(src.get(pos - 1) == Some(&b'\r') && src.get(pos) == Some(&b'\n'));
    if phase == HeredocPhase::Begin {
        if frame.active
            || !(matches!(src.get(pos), Some(b'\r' | b'\n')) || spec.skip_break && after_break)
        {
            return None;
        }
        if !spec.skip_break {
            return Some(Matched {
                start: pos,
                end: pos,
                effect: Effect::Activate,
            });
        }
    }
    if phase == HeredocPhase::Close {
        return heredoc_close(spec, frame, src, pos, work);
    }
    heredoc_body(spec, frame, phase, src, pos, after_break, work)
}

/// First non-indentation byte of a body the primitive opens at `start`, past the
/// horizontal gap and any leading blank lines. `None` when only blank lines reach
/// the end of the input, in which case the body keeps its ordinary start.
/// `literal_indent_stops`: the stop at `at` opens an indented line, so it is
/// text. A lone CR is indent only when the policy says so; LF, and the CR of a
/// CRLF, stay breaks. `cat <<E\n  ${v} y\nE\n` is one body; `${v} y` and
/// `  x ${v}` still split.
fn line_leading_indent(spec: &Heredoc, src: &[u8], at: usize, work: Work<'_>) -> Option<bool> {
    if !spec.literal_indent_stops {
        return Some(false);
    }
    let mut i = at;
    let mut saw = false;
    while i > 0 {
        let byte = src[i - 1];
        if byte == b'\n'
            || (byte == b'\r' && (src.get(i) == Some(&b'\n') || !indent_byte(spec.indent, byte)))
        {
            break;
        }
        if !indent_byte(spec.indent, byte) {
            return Some(false);
        }
        work.tick(i - 1)?;
        saw = true;
        i -= 1;
    }
    Some(saw)
}

fn body_head(src: &[u8], start: usize, policy: u8, work: Work<'_>) -> Option<usize> {
    let mut at = start;
    loop {
        // Space and tab are the presentation gap for every policy, including
        // 0 and 1. Policy 3 also skips VT, FF, and a lone CR. The CR of a
        // CRLF stays a break for `any_break`.
        while src.get(at).is_some_and(|&b| {
            matches!(b, b' ' | b'\t')
                || (policy == 3
                    && indent_byte(3, b)
                    && !(b == b'\r' && src.get(at + 1) == Some(&b'\n')))
        }) {
            work.tick(at)?;
            at += 1;
        }
        match src.get(at) {
            Some(b'\r' | b'\n') => at = any_break(src, at, work)?,
            Some(_) => return Some(at),
            None => return None,
        }
    }
}

fn ending(
    spec: &Heredoc,
    frame: &Pending,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<(usize, usize)> {
    work.tick(pos)?;
    if pos > 0 && !matches!(src[pos - 1], b'\r' | b'\n') {
        return None;
    }
    let mut at = pos;
    while src.get(at).is_some_and(|&b| {
        indent_byte(frame.indent, b) && !(b == b'\r' && src.get(at + 1) == Some(&b'\n'))
    }) {
        work.tick(at)?;
        at += 1;
    }
    let start = at;
    let name = src.get(frame.start as usize..frame.end as usize)?;
    let mut escaped = false;
    for &b in name {
        work.tick(at)?;
        if Some(b) == spec.escape && !escaped {
            escaped = true;
            continue;
        }
        if src.get(at) != Some(&b) {
            return None;
        }
        at += 1;
        escaped = false;
    }
    // Ruby `z = <<Q\na\nQ` (oracle): a label at EOF is content, not the end;
    // bash `cat <<Q\na\nQ`, PHP nowdoc and Perl `<<Q;` close there.
    // `end_indent`: the end token owns the indentation before the label, so
    // content stops at the line start (Perl `<<~HTML` ... `        HTML`,
    // oracle `heredoc_end_identifier 217-229 (11,0)`).
    let closes = src.get(at).map_or(spec.end_eof, |&byte| {
        spec.end_at_label || work.has(&spec.end_follow, at, byte)
    });
    closes.then_some((if spec.end_indent { pos } else { start }, at))
}
