//! Off-side layout: one column stack shared by every layout row. Valid-token
//! flags decide whether a physical newline is a statement boundary;
//! indentation changes are value-stack transitions. Rows measure the first
//! byte after whitespace; only `offside` also looks past whole comment lines.
use super::geometry::{any_break, blank_column, column_at, indent_column, spaces};
use super::{
    BlockPhase, DEPTH, Effect, LayoutAction, Matched, Phase, Position, PositionOrigin, Primitive,
    ScanState, ScannerConfig, Skip, StackOp, Work, delimited,
};

/// Column value of a bracket frame (`frame` / `unframe` rows). Inside the
/// innermost bracket no line starts at the block column (`align` never
/// matches) and `close`/`offside` cannot pop through it. Haskell oracle:
/// `f = (a +\nb)\n` and `f = [a,\nb]\n` lex no `;` at `b` although `b` sits
/// at the top-level column (`_cmd_texp_start` after `(`/`[`, `_cmd_texp_end`
/// after the closer); `data R = R {\n  a :: Int\n}\n` likewise
/// (`_cmd_brace_open` / `_cmd_brace_close`).
/// Column value of an explicit layout delimiter (`stack: "layout_push"` /
/// `"layout_pop"`). Inside an explicit block, `align` and `offside` stay
/// inert, `layout_pop` matches only when `EXPLICIT` is innermost, `close`
/// pops it on non-layout keywords/EOF, and `close_framed` treats it as an
/// enclosing delimiter for nested implicit layout blocks without closing the
/// explicit block itself.
pub(super) const EXPLICIT: u16 = u16::MAX - 1;
pub(super) const FRAME: u16 = u16::MAX;

pub(super) fn implicit(state: &ScanState) -> bool {
    state.indents.len() > 1 && state.indents[state.indents.len() - 1].column < EXPLICIT
}

pub(super) fn explicit(state: &ScanState) -> bool {
    state.indents.len() > 1 && state.indents[state.indents.len() - 1].column == EXPLICIT
}

pub(super) fn framed(state: &ScanState) -> bool {
    state.indents.len() > 1 && state.indents[state.indents.len() - 1].column == FRAME
}

/// Some bracket frame or explicit layout delimiter is open anywhere on the stack.
pub(super) fn in_frame(state: &ScanState) -> bool {
    state
        .indents
        .as_slice()
        .iter()
        .skip(1)
        .any(|i| i.column >= EXPLICIT)
}

/// `align` is decided by layout alone, not by the parser's valid set: inside
/// an opened layout block whose innermost context is not a bracket, a line at
/// the block column yields the separator even where it is invalid, so a parse
/// version that cannot take it dies instead of continuing the line. Haskell
/// oracle `f :: A\nf x y = 1\n`: the pattern-signature version (`f :: A f x y
/// = 1`) lexes `_cond_layout_semicolon` in a state without it (`detect_error`),
/// leaving `signature` + `function`; `f = a +\nb\n` -> `;` at `b`, then ERROR.
/// Before the first block opens nothing is aligned, and a valid `open` row
/// keeps precedence over an invalid separator: oracle `f = do\ng = 1\n` lexes
/// `_cmd_layout_start_do` (not `;`) after `do`, while `class C a where\nf = 1\n`
/// (separator valid) lexes `;` after `where`.
pub(super) fn eager(
    config: &ScannerConfig,
    primitive: &Primitive,
    state: &ScanState,
    valid: &[bool],
    pos: usize,
    measure: &mut Measure,
    work: Work<'_>,
) -> bool {
    matches!(
        primitive,
        Primitive::Layout {
            action: LayoutAction::Align,
            ..
        }
    ) && implicit(state)
        && !*measure.open_valid.get_or_insert_with(|| {
            work.rows(&config.entries, pos).any(|entry| {
                matches!(
                    entry.primitive,
                    Primitive::Layout {
                        action: LayoutAction::Open,
                        ..
                    }
                ) && valid.get(entry.external) == Some(&true)
            })
        })
}

/// Row-independent facts of one scan attempt, computed by the first layout
/// row that needs them and reused by the rest: every layout row measures the
/// same cursor, so the line scan and blank/comment walk run once per attempt
/// instead of once per row. A denied computation is never stored.
#[derive(Clone, Copy, Default)]
pub(super) struct Measure {
    open_valid: Option<bool>,
    quote_valid: Option<bool>,
    line: Option<Line>,
}

#[derive(Clone, Copy)]
struct Line {
    end: usize,
    column: u16,
    newline: bool,
    comment: bool,
    ahead: usize,
    ahead_column: u16,
}

pub(super) fn offside_alignment(state: &ScanState, measure: &Measure) -> bool {
    let current = state.indents[state.indents.len() - 1].column;
    current < EXPLICIT
        && measure
            .line
            .is_some_and(|line| line.newline && line.column < current)
}

fn measure_line(
    config: &ScannerConfig,
    src: &[u8],
    pos: usize,
    tab: u16,
    initial: PositionOrigin,
    work: Work<'_>,
) -> Option<Line> {
    let column = line_indent(src, pos, tab, initial, false, work)?;
    let join = config.layout_continuation;
    let (end, column, newline) = blank(src, pos, column, tab, join, work)?;
    let comment =
        !config.layout_comment.is_empty() && work.starts(src, end, &config.layout_comment);
    let (ahead, ahead_column) = if newline && comment {
        past_comments(config, src, end, column, tab, work)?
    } else {
        (end, column)
    };
    Some(Line {
        end,
        column,
        newline,
        comment,
        ahead,
        ahead_column,
    })
}

struct IndentCtx<'a> {
    config: &'a ScannerConfig,
    state: &'a ScanState,
    valid: &'a [bool],
    src: &'a [u8],
    pos: usize,
    origin: PositionOrigin,
    work: Work<'a>,
    skips: bool,
}

#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools)]
struct IndentFacts {
    here: usize,
    eof: bool,
    ahead_eof: bool,
    fresh: bool,
    at_line: bool,
    current: u16,
}

fn zero_at(at: usize, effect: Effect) -> Matched {
    Matched {
        start: at,
        end: at,
        effect,
    }
}

fn close_boundary(
    ctx: &IndentCtx<'_>,
    line: Line,
    current: u16,
    framed_only: bool,
) -> Option<Matched> {
    if ctx.state.indents.len() <= 1 {
        return None;
    }
    let valid_stack = if framed_only {
        current < EXPLICIT && in_frame(ctx.state)
    } else {
        current != FRAME
    };
    if !valid_stack {
        return None;
    }
    let unskipped = !line.newline
        && (framed_only || current < EXPLICIT)
        && line.column == current
        && line_start(ctx.src, ctx.pos, ctx.origin, ctx.work);
    if !(ctx.skips || unskipped) {
        return None;
    }
    let at = if line.end == ctx.src.len() {
        line.end
    } else {
        ctx.pos
    };
    Some(zero_at(at, Effect::Dedent))
}

fn indent_offside(ctx: &IndentCtx<'_>, line: Line, current: u16, tab: u16) -> Option<Matched> {
    let join = ctx.config.layout_continuation;
    let (mut next, mut col, mut has_newline) = (line.end, line.column, line.newline);
    while has_newline {
        if !ctx.config.layout_comment.is_empty()
            && ctx.work.starts(ctx.src, next, &ctx.config.layout_comment)
        {
            while ctx.src.get(next).is_some_and(|b| *b != b'\n') {
                ctx.work.tick(next)?;
                next += 1;
            }
            (next, col, has_newline) = blank(ctx.src, next, col, tab, join, ctx.work)?;
        } else if let Some(stop) = block_comment(ctx.config, ctx.state, ctx.src, next, ctx.work) {
            let at = line_indent(ctx.src, stop, tab, ctx.origin, false, ctx.work)?;
            (next, col, _) = blank(ctx.src, stop, at, tab, join, ctx.work)?;
        } else {
            break;
        }
    }
    if (has_newline || next == ctx.src.len())
        && col < current
        && current < EXPLICIT
        && ctx.state.indents.len() > 1
    {
        return Some(zero_at(ctx.pos, Effect::Dedent));
    }
    None
}

fn indent_command(
    ctx: &IndentCtx<'_>,
    line: Line,
    action: LayoutAction,
    current: u16,
    tab: u16,
) -> Option<Matched> {
    match action {
        // `open` pushes the column of the block's first token unconditionally
        // and sits before same-line space but at a next-line token: Haskell
        // `f = g where g = 1` -> local_binds 11-17 (`g` at 12, items align
        // there); `where\n    y = 2` -> local_binds starts at `y`. Its guard
        // alone restricts it: oracle `f = if c then t else e\n` lexes nothing
        // after `if` (a plain conditional), `f = if | c -> 1\n` lexes
        // `_cmd_layout_start_if` (multi-way if; row guard `followed_by: |`).
        LayoutAction::Open if ctx.state.indents.len() < DEPTH => Some(zero_at(
            if line.newline { line.end } else { ctx.pos },
            Effect::Indent(line.column.min(EXPLICIT - 1)),
        )),
        // `align` is a new item: the next line starts at the block's column.
        // `f = do\n  a\n  b` -> two statements; `f = do\n  a\n    b` -> one
        // (`a b` continues, column 4 > 2). A trailing line break at column 0
        // is a final separator (`f = x where\n` -> `;` at 12, then the close),
        // but EOF right after an opener is not (`module M where\n`: start,
        // end, no `;`).
        // When the current head cannot close the block, a lesser column
        // still observes the break. The caller may receive it as a close.
        LayoutAction::Align if line.newline && current < EXPLICIT && line.column <= current => {
            Some(zero_at(line.end, Effect::None))
        }
        // A comment that crossed the break keeps it pending at its end (see
        // [`comment_break`]); the separator then fires there once, when the
        // next token sits at the block column. Haskell oracle `x = 1\n{- open\n`
        // -> comment 6-15, zero-width `;` at EOF, declarations 0-15; `x = 1\n{-
        // open` (EOF at column 7) lexes no `;` and closes.
        LayoutAction::Align
            if !line.newline
                && current < EXPLICIT
                && line.column == current
                && ctx.state.break_at == u32::try_from(ctx.pos).ok()
                && ctx.state.newline_at != u32::try_from(ctx.pos).ok() =>
        {
            Some(zero_at(
                ctx.pos,
                Effect::Newline(u32::try_from(ctx.pos).ok()?),
            ))
        }
        // `close` pops the innermost block at the cursor; the row's guard
        // (probed past skipped space) names the tokens that cannot continue
        // it: `f = (case x of A -> 1)` -> alternatives 14-21, `)` at 21;
        // `f = if b then do a else c` -> do 14-18, `else` at 19. At end of
        // input it sits after the trailing space: `f = do\n  a\n    ` -> do
        // 4-15 (EOF), not 4-10.
        //
        // A `close` row that skips nothing closes only at a cursor that begins
        // its line at the block column, i.e. after that line's separator: the
        // row's guard then names the tokens that cannot start an item. Haskell
        // oracle `f = do\n  a\n  >>= b\n` -> `;` at `>>=`, then
        // `_cond_layout_end` (infix(do(a), >>=, b)); `f = do a>>=b\n` and
        // `f = do a >>= b\n` keep the operator inside the do (mid-line).
        //
        // `close_framed` closes an implicit block only while a bracket frame or
        // explicit layout delimiter sits somewhere on the stack (the closer
        // belongs to an enclosing delimiter). Haskell oracle: `f = (do a, b)`,
        // `f = [do a, b]`, and `let { x = do\n  a\n  b } in x` close the do;
        // `f = do a, b`, `f = do a )`, `f = do { a , b }`, and `f = 1, 2`
        // close nothing (ERROR).
        LayoutAction::Close => close_boundary(ctx, line, current, false),
        LayoutAction::CloseFramed => close_boundary(ctx, line, current, true),
        // `offside` pops when the next token on a later line (or EOF) is left
        // of the block, at the cursor and before any comment lines, which are
        // transparent to the measure: `f = do\n  a\n  -- c\ng = 1` -> do 4-10
        // and a top-level comment; `f = do\n  a\n-- c\n  b` -> the column-0
        // comment stays inside the do (`b` continues it). A comment on the
        // cursor's own line is scanned first: `  a -- c\ng` -> do 4-15.
        // A `layout_comment` block comment is looked past the same way, and
        // the column is the first token's after it: `f = do\n  a\n{- c -}  b`
        // continues `a b`; `f = do\n  a\n  {- c -}\nb` -> do 4-10.
        LayoutAction::Offside => indent_offside(ctx, line, current, tab),
        // `frame` opens a bracket context on the same stack and `unframe`
        // closes it, zero-width at the cursor (see [`FRAME`]). An `unframe`
        // whose frame is not innermost still yields its token, popping nothing.
        LayoutAction::Frame if ctx.state.indents.len() < DEPTH => {
            Some(zero_at(ctx.pos, Effect::Indent(FRAME)))
        }
        LayoutAction::Unframe => {
            let effect = if current == FRAME {
                Effect::Dedent
            } else {
                Effect::None
            };
            Some(zero_at(ctx.pos, effect))
        }
        _ => None,
    }
}

fn indent_dedent(
    ctx: &IndentCtx<'_>,
    line: Line,
    facts: IndentFacts,
    eof_rule: bool,
    same_column: bool,
) -> Option<Matched> {
    let IndentFacts {
        here,
        eof,
        ahead_eof,
        at_line,
        current,
        ..
    } = facts;
    // An open block body has consumed every line it owns, so its closer
    // sits right after it, before blank and comment lines (oracle
    // `|\n  text\n\n # c`: block_scalar 0-11, the comment is the stream's).
    if eof_rule && ctx.state.block_open {
        let boundary = if eof { line.end } else { here };
        let effect = if ctx.state.indents.len() > 1 {
            Effect::Dedent
        } else {
            Effect::None
        };
        return Some(zero_at(boundary, effect));
    }
    // An outer-indent layout comment closes the suite before the extra
    // advances. `column < current` already gates this branch, so a comment
    // at or inside the current indent never dedents here; suppressing every
    // dedent before a comment would nest a trailing outer comment inside
    // the closing suite instead of leaving it as a sibling.
    // `dedent` is a strict unindent (Python). A `same_column` row also
    // ends an indentless YAML block whose terminator sits at the same
    // column as the opener (`commands:\n- open\nsettings:`): first-match
    // still prefers a same-column content token when one is valid.
    // YAML `dedent_eof`: an unindent must land on a recorded frame.
    // `   -` after indent 4 with stack [0, 2, 4] is not a closer (oracle
    // `bad_indentation`); a sibling `-` at 2 is.
    let on_stack = ctx.state.indents.as_slice().iter().any(|i| i.column == line.column);
    let kept = line.newline && line.comment && !ahead_eof && line.ahead_column >= current;
    let shallower = !kept
        && (eof
            || (line.column < current && (!eof_rule || on_stack))
            || (same_column && line.column == current));
    // EOF `_bl` still closes the outermost YAML map after nested pops have
    // already returned the stack to the dummy frame (`indent_len == 1`).
    let stacked = ctx.state.indents.len() > 1 || (eof_rule && eof);
    if !(eof || at_line) || !stacked || !shallower {
        return None;
    }
    // Both actions stop before a following line. The data-selected
    // EOF form assigns final separators to the closing region only
    // when there is no following content; ordinary dedent is unchanged.
    let boundary = if eof_rule && eof { line.end } else { here };
    // Same-column `_bl` ends an indentless block without popping the
    // enclosing map's frame, except when a line-anchored marker (`...`,
    // `---`) follows: that marker starts a new document and must not
    // inherit the previous document's dummy indent.
    let marker = same_column && !eof && line_literal_ahead(ctx.config, ctx.src, line.end, ctx.work);
    // A frame duplicating its parent's column is a block of its own
    // (see `commit`), so a same-column `_bl` pops it.
    let own = ctx.state.indents.len() > 2
        && ctx.state.indents[ctx.state.indents.len() - 2].column == current;
    let effect = if (eof_rule && ctx.state.indents.len() <= 1)
        || (same_column && !eof && line.column == current && !marker && !own)
    {
        Effect::None
    } else {
        Effect::Dedent
    };
    Some(zero_at(boundary, effect))
}

fn indent_newline(ctx: &IndentCtx<'_>, line: Line, facts: IndentFacts) -> Option<Matched> {
    let IndentFacts {
        here,
        eof,
        ahead_eof,
        fresh,
        current,
        ..
    } = facts;
    if !(line.newline || eof || fresh || ctx.state.break_at == u32::try_from(ctx.pos).ok())
        || ctx.state.newline_at == u32::try_from(here).ok()
    {
        return None;
    }
    // A comment-only first line cannot turn an indented suite into the
    // grammar's empty-suite alternative. Let the comment extra advance.
    if line.comment
        && !(line.newline && (ahead_eof || line.ahead_column <= current))
        && ctx.work.rows(&ctx.config.entries, line.end).any(|entry| {
            matches!(
                &entry.primitive,
                Primitive::Layout {
                    action: LayoutAction::Indent,
                    ..
                }
            ) && ctx.valid.get(entry.external) == Some(&true)
        })
    {
        return None;
    }
    Some(zero_at(here, Effect::Newline(u32::try_from(here).ok()?)))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn indent(
    config: &ScannerConfig,
    state: &ScanState,
    valid: &[bool],
    (action, same_column): (LayoutAction, bool),
    skips: bool,
    src: &[u8],
    pos: usize,
    origin: PositionOrigin,
    measure: &mut Measure,
    work: Work<'_>,
) -> Option<Matched> {
    let tab = config.tab.max(1);
    let initial = origin;
    // A row that declares `skip` treats the skipped layout space as padding:
    // its indent/dedent/newline boundary sits at the first byte after it, and
    // a cursor with only blanks before it on its line already starts a line
    // (the break was crossed by an earlier boundary at this cursor). Scala
    // oracle: `def f(x: Int): Int =\n  x + 1\n` -> indented_block 23-29 (at
    // `x`), not 20-29; `object A:\n  def f =\n    if a then\n      b\n  def g`
    // -> both blocks end at `def g` (two outdents, then a zero-width `;`).
    let fresh = skips && line_start(src, pos, initial, work);
    let line = match measure.line {
        Some(line) => line,
        None => *measure
            .line
            .insert(measure_line(config, src, pos, tab, initial, work)?),
    };
    let current = state.indents[state.indents.len() - 1].column;
    let ctx = IndentCtx {
        config,
        state,
        valid,
        src,
        pos,
        origin: initial,
        work,
        skips,
    };
    if !matches!(
        action,
        LayoutAction::Newline
            | LayoutAction::Indent
            | LayoutAction::Dedent
            | LayoutAction::DedentEof
    ) {
        return indent_command(&ctx, line, action, current, tab);
    }
    let eof = line.end == src.len();
    let ahead_eof = line.ahead == src.len();
    let at_line = line.newline
        || fresh
        || pos == initial.byte as usize
        || state.newline_at == u32::try_from(pos).ok()
        || (pos > 0
            && src[pos - 1] == b'\n'
            && !joined(src, pos - 1, config.layout_continuation));
    let facts = IndentFacts {
        here: if skips { line.end } else { pos },
        eof,
        ahead_eof,
        fresh,
        at_line,
        current,
    };
    match action {
        LayoutAction::Indent => {
            if at_line
                && (line.newline || !line.comment)
                && !ahead_eof
                && line.ahead_column > current
                && state.indents.len() < DEPTH
            {
                Some(zero_at(facts.here, Effect::Indent(line.ahead_column)))
            } else {
                None
            }
        }
        LayoutAction::Dedent | LayoutAction::DedentEof => indent_dedent(
            &ctx,
            line,
            facts,
            action == LayoutAction::DedentEof,
            same_column,
        ),
        LayoutAction::Newline => indent_newline(&ctx, line, facts),
        _ => None,
    }
}

/// A comment is transparent to a pending statement boundary. When a skipping
/// `newline` row is valid and a line break lies before the comment (crossed by
/// its skip, or still pending from an earlier comment), the comment also takes
/// the blanks after it on its line and the break stays pending at its end,
/// where the `newline` row then fires with no further break; only `newline`
/// sees it (indent/dedent measure real line starts). Scala oracle:
/// `class A {\n  def v = x\n  /* c */   def t = 1\n}` -> `block_comment` 24-34
/// (3 trailing spaces), then a zero-width `_automatic_semicolon` at 34; `/* c
/// */  def` and `/* c */ /* d */  def` (24-32, 32-41) likewise; `/* c */  \n`
/// -> 24-33 (not the break); `x /* c */ \n` (no break before) -> 22-29 and
/// `val x =\n  /* c */  1` (no statement boundary valid) -> 10-17. A column-0
/// comment after an indented block does not close it: `def f =\n  x\n/* c */
/// def g = 1` keeps `def g` in the block (`indented_block` 10-31).
/// An `align` row (decided by layout alone) keeps the break pending too, but
/// the comment takes no trailing blanks: Haskell oracle `{- c -}  y` -> 6-13.
pub(super) fn comment_break(
    config: &ScannerConfig,
    state: &ScanState,
    valid: &[bool],
    src: &[u8],
    pos: usize,
    found: &Matched,
    work: Work<'_>,
) -> Option<usize> {
    let (mut boundary, mut align) = (false, false);
    for entry in work.rows(&config.entries, pos) {
        match entry.primitive {
            Primitive::Layout {
                action: LayoutAction::Newline,
                ..
            } => {
                boundary |= entry.skip != Skip::None && valid.get(entry.external) == Some(&true);
            }
            Primitive::Layout {
                action: LayoutAction::Align,
                ..
            } => align = true,
            _ => {}
        }
    }
    let pending = state.break_at == u32::try_from(pos).ok()
        || work.bytes(src, pos, found.start).any(|b| *b == b'\n');
    if !(boundary || align) || !pending || work.denied() {
        return None;
    }
    let mut end = found.end;
    if !boundary {
        return Some(end);
    }
    while matches!(src.get(end), Some(b' ' | b'\t')) {
        work.tick(end)?;
        end += 1;
    }
    Some(end)
}

/// The end of a `layout_comment` delimiter span at `pos`. The first group
/// whose whole span matches decides: Haskell oracle `f = do\n  a\n{-# X #-}
/// b` closes the do (a pragma, not a comment).
fn block_comment(
    config: &ScannerConfig,
    state: &ScanState,
    src: &[u8],
    pos: usize,
    work: Work<'_>,
) -> Option<usize> {
    if !config.delimiters.iter().any(|d| d.layout_comment) {
        return None;
    }
    let (comment, end) = config
        .delimiters
        .iter()
        .enumerate()
        .find_map(|(group, spec)| {
            let group = u16::try_from(group).ok()?;
            let found = delimited::counted(config, state, group, Phase::Whole, src, pos, work)?;
            Some((spec.layout_comment, found.end))
        })?;
    (comment && end > pos).then_some(end)
}

/// Only blanks lie between the cursor and the line break (or the column-0
/// origin) before it. The origin itself is no boundary: nothing was crossed
/// yet (Scala oracle `package app\n`: no `_automatic_semicolon` at 0).
fn line_start(src: &[u8], pos: usize, origin: PositionOrigin, work: Work<'_>) -> bool {
    let base = origin.byte as usize;
    let newline = work.rposition(src, base, pos, |b| b == b'\n');
    let start = newline.map_or(base, |n| n + 1);
    (newline.is_some() || (origin.column == 0 && pos > base))
        && work
            .bytes(src, start, pos)
            .all(|b| matches!(*b, b' ' | b'\t' | b'\x0c' | b'\r'))
        && !work.denied()
}

/// Past newline-led layout-comment lines from `end` (a comment start): the
/// first byte that is neither blank nor in such a comment, and its column.
fn past_comments(
    config: &ScannerConfig,
    src: &[u8],
    mut next: usize,
    mut column: u16,
    tab: u16,
    work: Work<'_>,
) -> Option<(usize, u16)> {
    let mut line = true;
    while line && work.starts(src, next, &config.layout_comment) {
        while src.get(next).is_some_and(|b| *b != b'\n') {
            work.tick(next)?;
            next += 1;
        }
        (next, column, line) = blank(src, next, column, tab, config.layout_continuation, work)?;
    }
    Some((next, column))
}

/// The line break at `lf` ends a joined line (see [`blank`]).
fn joined(src: &[u8], lf: usize, join: u8) -> bool {
    let before = if lf > 0 && src[lf - 1] == b'\r' {
        lf - 1
    } else {
        lf
    };
    join != 0 && before > 0 && src[before - 1] == join
}

/// Layout whitespace from `end`: the first other byte, its column, and whether
/// a line break was crossed.
///
/// A `join` byte directly before a line break continues the line: both are
/// skipped, the column runs on and no break is crossed. Python oracles (A and
/// B): `a = 1 \\\n+ 2` lexes no `_newline` at the join; `if a:\n    b\n\\\nc`
/// dedents before `c`, but `    \\\nc` and `\\\n    c` (column 4 + 0, 0 + 4)
/// do not; `def f():\n    pass \\\n\\\n\n` lexes zero-width `_newline` and
/// `_dedent` right after `pass` (the break is the final `\n`), and the joins
/// then lex as `line_continuation` extras outside the function.
fn blank(
    src: &[u8],
    mut end: usize,
    mut column: u16,
    tab: u16,
    join: u8,
    work: Work<'_>,
) -> Option<(usize, u16, bool)> {
    let mut newline = false;
    while let Some(&b) = src.get(end) {
        work.tick(end)?;
        if join != 0 && b == join {
            let next = end + 1 + usize::from(src.get(end + 1) == Some(&b'\r'));
            if src.get(next) != Some(&b'\n') {
                break;
            }
            end = next + 1;
            continue;
        }
        if let Some(next) = blank_column(column, b, tab) {
            column = next;
            end += 1;
            continue;
        }
        match b {
            b'\r' if src.get(end + 1) == Some(&b'\n') => {
                end += 1;
                newline = true;
                column = 0;
            }
            b'\n' => {
                newline = true;
                column = 0;
            }
            _ => break,
        }
        end += 1;
    }
    Some((end, column, newline))
}

fn line_indent(
    src: &[u8],
    pos: usize,
    tab: u16,
    origin: PositionOrigin,
    leading: bool,
    work: Work<'_>,
) -> Option<u16> {
    let base = origin.byte as usize;
    let newline = work.rposition(src, base, pos, |b| b == b'\n');
    if work.denied() {
        return None;
    }
    let start = newline.map_or(base, |n| n + 1);
    let mut column = if newline.is_none() {
        u16::try_from(origin.column).unwrap_or(u16::MAX)
    } else {
        0
    };
    for &b in work.bytes(src, start, pos) {
        column = match blank_column(column, b, tab) {
            Some(next) => next,
            None if leading => break,
            None => column.saturating_add(1),
        };
    }
    (!work.denied()).then_some(column)
}

/// The next content line may align with this line or leave its scope.
/// Empty and comment-only lines never establish a deeper continuation.
pub(super) fn allows_following_line(
    boundary: &super::LineBoundary,
    src: &[u8],
    found: &Matched,
    origin: PositionOrigin,
    work: Work<'_>,
) -> Option<bool> {
    let Some((offset, &next)) = work
        .bytes(src, found.end, src.len())
        .enumerate()
        .find(|(_, byte)| !matches!(byte, b' ' | b'\t'))
    else {
        return (!work.denied()).then_some(true);
    };
    if !matches!(next, b'\n' | b'\r') {
        return Some(true);
    }
    let base = usize::from(line_indent(
        src,
        found.start,
        boundary.tab,
        origin,
        true,
        work,
    )?);
    let mut column = 0;
    let mut at = found.end + offset + 1;
    let mut comment = false;
    while let Some(&byte) = src.get(at) {
        work.tick(at)?;
        if matches!(byte, b'\n' | b'\r') {
            column = 0;
            comment = false;
        } else if !comment {
            if let Some(next) = indent_column(column, byte, usize::from(boundary.tab)) {
                column = next;
            } else if !boundary.comment.is_empty() && work.starts(src, at, &boundary.comment) {
                comment = true;
            } else {
                return (!work.denied()).then_some(column <= base);
            }
        }
        at += 1;
    }
    (!work.denied()).then_some(true)
}

fn line_literal_ahead(config: &ScannerConfig, src: &[u8], pos: usize, work: Work<'_>) -> bool {
    work.rows(&config.entries, pos).any(|other| {
        other.context.position == Position::Line
            && matches!(
                &other.primitive,
                Primitive::Literal { text, .. } if work.starts(src, pos, text)
            )
    })
}

pub(super) fn point(
    src: &[u8],
    pos: usize,
    origin: PositionOrigin,
    work: Work<'_>,
) -> Option<(u32, u32)> {
    let base = origin.byte as usize;
    let rows = u32::try_from(work.bytes(src, base, pos).filter(|b| **b == b'\n').count())
        .unwrap_or(u32::MAX);
    let column = column_at(src, pos, origin, work);
    (!work.denied()).then_some((origin.row.saturating_add(rows), column))
}

/// The nearest known position at or before `pos`: the last committed context
/// end when it precedes `pos`, else `pos` itself derived backwards from that
/// later context (rows counted over the gap, column from its line start), so
/// probes behind the committed context never recount from the source origin.
fn checkpoint(state: &ScanState, src: &[u8], pos: usize, origin: PositionOrigin) -> PositionOrigin {
    let Some(row) = state.context_row else {
        return origin;
    };
    let context = state.context_pos as usize;
    if state.context_pos <= origin.byte || pos < origin.byte as usize || context > src.len() {
        return origin;
    }
    if context <= pos {
        return PositionOrigin {
            byte: state.context_pos,
            row,
            column: state.context_column,
        };
    }
    let back = src[pos..context]
        .iter()
        .fold(0_u32, |acc, &b| acc.saturating_add(u32::from(b == b'\n')));
    let Some(row) = row.checked_sub(back) else {
        return origin;
    };
    // Uncharged: the committed context already paid for these bytes.
    let free = Work::new(None, crate::control::Phase::Scan);
    PositionOrigin {
        byte: u32::try_from(pos).unwrap_or(u32::MAX),
        row,
        column: column_at(src, pos, origin, free),
    }
}

/// The scanner can retain a quote after syntax recovery pops past its opener.
/// While a quote body or closer is valid, the quote owns every layout break;
/// outside the quote body, `inside_interpolated_quote` suppresses non-EOF
/// dedents (until any quote closes or a non-interpolating quote opens), while
/// newlines and indents fire normally.
#[allow(clippy::too_many_arguments)]
pub(super) fn inside(
    config: &ScannerConfig,
    state: &ScanState,
    primitive: &Primitive,
    valid: &[bool],
    in_quote_scope: bool,
    measure: &mut Measure,
    pos: usize,
    eof: bool,
    work: Work<'_>,
) -> bool {
    if state.strings.last().is_none() && !state.inside_interpolated_quote {
        return false;
    }
    let Primitive::Layout { action, .. } = primitive else {
        return false;
    };
    let quote_valid = state.strings.last().is_some()
        && in_quote_scope
        && *measure.quote_valid.get_or_insert_with(|| {
            work.rows(&config.entries, pos).any(|row| {
                matches!(
                    row.primitive,
                    Primitive::Quoted {
                        phase: Phase::Content | Phase::Close
                    }
                ) && valid.get(row.external) == Some(&true)
            })
        });
    quote_valid
        || (!eof
            && state.inside_interpolated_quote
            && matches!(action, LayoutAction::Dedent | LayoutAction::DedentEof))
}

/// A declared peek dedent can answer at the original cursor when a
/// non-interpolated quote reaches physical EOF without producing content.
/// An active interpolated quote still suppresses non-EOF dedents; the real
/// content and close rows still own any observation they can emit.
pub(super) fn after_exhausted_quote(
    entry: &super::Entry,
    state: &ScanState,
    pos: usize,
) -> Option<Matched> {
    (!state.inside_interpolated_quote
        && state.strings.last().is_none_or(|frame| !frame.interpolate)
        && entry.peek
        && entry.context.unconditional
        && matches!(
            entry.primitive,
            Primitive::Layout {
                action: LayoutAction::Dedent,
                ..
            }
        )
        && state.indents.len() > 1
        && state.indents.as_slice().last()?.column < EXPLICIT)
        .then_some(Matched {
            start: pos,
            end: pos,
            effect: Effect::Dedent,
        })
}

pub(super) fn context(
    rule: super::Context,
    state: &ScanState,
    src: &[u8],
    pos: usize,
    origin: PositionOrigin,
    work: Work<'_>,
) -> bool {
    if rule
        .pending_heredoc
        .is_some_and(|pending| pending != (state.pending.len() != 0))
    {
        return false;
    }
    if rule.position == Position::Unchecked {
        return true;
    }
    // Only row-relative positions need the row; a column needs just the
    // line start. Counting rows from the origin on every probe made ocaml's
    // `Line` rule O(n) per token (perf_10k: 41% of the parse).
    let needs_row = rule.stack != StackOp::Pop
        && matches!(
            rule.position,
            Position::Same | Position::Indented | Position::Aligned
        );
    let (row, column) = if needs_row {
        let Some(point) = point(src, pos, checkpoint(state, src, pos, origin), work) else {
            return false;
        };
        point
    } else {
        let column = column_at(src, pos, origin, work);
        if work.denied() {
            return false;
        }
        (0, column)
    };
    let current = u32::from(state.indents[state.indents.len() - 1].column);
    if rule.stack == StackOp::Push && state.indents.len() == DEPTH {
        return false;
    }
    if rule.stack == StackOp::Pop {
        return state.indents.len() > 1 && (pos == src.len() || column < current);
    }
    match rule.position {
        Position::Unchecked => false,
        Position::Any => true,
        Position::Same => state.context_row.is_none_or(|last| last == row),
        Position::Indented => {
            state.context_row.is_some_and(|last| row > last)
                && (state.indents.len() == 1 || column > current)
        }
        Position::Aligned => state.context_row.is_some_and(|last| row > last) && column == current,
        Position::Line => column == 0,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn commit(
    rule: super::Context,
    spelling: u8,
    state: &mut ScanState,
    src: &[u8],
    start: usize,
    end: usize,
    origin: PositionOrigin,
    tab: u16,
    work: Work<'_>,
) -> Option<()> {
    if rule.position == Position::Unchecked {
        return Some(());
    }
    let anchor = checkpoint(state, src, start, origin);
    if rule.stack == StackOp::Push {
        // Same-line predecessor is the mapping key (`  - name:` must push 4,
        // not the colon column). A colon on the next line is not implicit.
        let (colon_row, opener_col) = point(src, start, anchor, work)?;
        let opener = u16::try_from(opener_col).unwrap_or(u16::MAX);
        // A push row that itself opens the line's next node (`- - a`,
        // `k: |`) measures from its own column.
        let column = if state.context_row == Some(colon_row) && !state.lead_open {
            state.token_start_column.min(opener)
        } else if rule.position == Position::Any {
            line_indent(src, start, tab, origin, true, work)?
        } else {
            opener
        };
        // YAML `_r_blk_imp_bgn` (`:`) pushes on every implicit pair. A second
        // pair at the same column must not add a frame: one `_bl` pops once,
        // and a leftover equal frame makes the next outer sibling look like
        // another closer. The first frame from the empty stack is kept so
        // EOF `_bl` still has something to pop.
        //
        // A frame remembers its opener's spelling, and a different opener at
        // the same column opens a block of its own: YAML's indentless sequence
        // (`-` aligned with its mapping key) closes with its own `_bl`. Oracle
        // `a:\n  s:\n  - x\nb: 1\n` lexes two `_bl` after `x` (sequence, then
        // the `s` mapping), so `b` is a pair of the outer mapping; a sibling
        // `- y` (same spelling) stays in the sequence.
        let top = state.indents.len() - 1;
        let current = state.indents[top].column;
        if column > current
            || state.indents.len() == 1
            || (column == current && spelling != 0 && state.indents[top].opener != spelling)
        {
            state.indents.push(super::Indent {
                column,
                opener: spelling,
            });
        }
    } else if rule.stack == StackOp::Pop && state.indents.len() > 1 {
        state.indents.pop();
    }
    // A zero-width boundary must not consume the following row context.
    if end > start {
        // The pushed column above is the key node's first token: properties
        // and multi-token scalars keep it, a new line or a separator / push
        // row (the `-`, `?`, `:` indicators) opens the next node. Oracle:
        // `&a a: b\nc: d`, `"a": b\nc: d`, `!t a: b\nc: d` are two-pair maps
        // (column 0); `- &a a: b\n  c: d` maps at 2; `? x\n: b: c\n  d: e`
        // maps at 2, after the explicit `:`.
        let (start_row, start_col) = point(src, start, anchor, work)?;
        if state.lead_open || state.context_row != Some(start_row) {
            state.token_start_column = u16::try_from(start_col).unwrap_or(u16::MAX);
        }
        state.lead_open = rule.separator || rule.stack == StackOp::Push;
        let end_anchor = checkpoint(state, src, end, origin);
        let (row, column) = point(src, end, end_anchor, work)?;
        state.context_row = Some(row);
        state.context_pos = u32::try_from(end).unwrap_or(u32::MAX);
        state.context_column = column;
    }
    (!work.denied()).then_some(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn block(
    config: &ScannerConfig,
    state: &ScanState,
    phase: BlockPhase,
    markers: &[u8],
    indicators: &[u8],
    src: &[u8],
    pos: usize,
    origin: PositionOrigin,
    work: Work<'_>,
) -> Option<Matched> {
    if phase == BlockPhase::Open {
        if !src.get(pos).is_some_and(|b| work.has(markers, pos, *b)) {
            return None;
        }
        // Body lines sit right of the enclosing frame (the parent node's
        // indentation); at the root (no frame) column 0 is already inside.
        // An indentation digit counts from that parent column. Oracle:
        // `--- >\nline1` folds `line1`; `f:\n   !t\n  >1\n value` is a body at
        // column 1 (mapping 0 + 1), not at the header line's 2 + 1.
        let min = if state.indents.len() > 1 {
            usize::from(state.indents[state.indents.len() - 1].column).saturating_add(1)
        } else {
            0
        };
        let mut end = pos + 1;
        // Stored as indent + 1; 0 means auto-detect.
        let mut indent = 0;
        while let Some(&b) = src.get(end) {
            work.tick(end)?;
            if !indicators.contains(&b) || (b.is_ascii_digit() && indent != 0) {
                break;
            }
            if b.is_ascii_digit() {
                indent = (min + usize::from(b - b'0')).max(1);
            }
            end += 1;
        }
        // A block-scalar header ends at whitespace, a line break or end of
        // input; a marker followed by any other byte is not a header. Oracle
        // yaml `a: |x`: the reference produces no token at `|` and the input
        // ends before it, while `a: | junk` keeps the bare `|` and ends at the
        // space.
        match src.get(end) {
            None | Some(b' ' | b'\t' | b'\r' | b'\n') => {}
            Some(_) => return None,
        }
        return Some(Matched {
            start: pos,
            end,
            effect: Effect::BlockHeader(
                u16::try_from(min).unwrap_or(u16::MAX),
                u16::try_from(indent).unwrap_or(u16::MAX),
            ),
        });
    }
    // The body begins on a later line; the rest of the header line (a
    // comment) belongs to other rows (oracle `- | # c\n x`: the comment is a
    // block_scalar child).
    let rest = work
        .bytes(src, pos, src.len())
        .take_while(|b| matches!(**b, b' ' | b'\t'))
        .count();
    if !matches!(src.get(pos + rest), None | Some(b'\r' | b'\n')) {
        return None;
    }
    let mut at = pos;
    let mut end = pos;
    let mut indent = usize::from(state.block_indent).checked_sub(1);
    // Auto-detection: no leading blank line may be wider than the first body
    // line (oracle `k: >\n \n  \n   \n # c` has no body: the comment line is
    // narrower than the 3-space blank; `a: |\n   \n  x` is an ERROR).
    let mut widest = 0;
    // Consume whole physical lines, but not the final separating line break.
    loop {
        work.tick(at)?;
        let line = any_break(src, at, work).unwrap_or(at);
        let (content, width) = spaces(src, line, src.len(), origin, work);
        if matches!(src.get(content), None | Some(b'\r' | b'\n')) {
            if content == src.len() {
                break;
            }
            if indent.is_none() {
                widest = widest.max(width);
            }
            at = content;
            continue;
        }
        if indent.is_none() {
            if width < usize::from(state.block_column) || width < widest {
                break;
            }
            indent = Some(width);
        }
        // A root body ends at a `terminator` line (oracle `--- |\nx\n...`).
        if indent.is_some_and(|indent| width < indent)
            || super::runs::terminated(
                config,
                src,
                content,
                u32::try_from(width).unwrap_or(u32::MAX),
                work,
            )
        {
            break;
        }
        at = content;
        while src.get(at).is_some_and(|b| !matches!(b, b'\r' | b'\n')) {
            work.tick(at)?;
            at += 1;
        }
        end = at;
        if at == src.len() {
            break;
        }
    }
    let stored = indent.map_or(0, |indent| indent.saturating_add(1));
    (end > pos).then_some(Matched {
        start: pos,
        end,
        effect: Effect::BlockIndent(u16::try_from(stored).unwrap_or(u16::MAX)),
    })
}

#[cfg(all(test, feature = "compiler"))]
#[allow(clippy::expect_used)]
mod wave3_s6_tests {
    use super::{PositionOrigin, ScanState};
    use crate::control::{Invocation, Refusal, RefusalKind};
    use crate::dump::dump2;
    use crate::parse::parse_with_control;
    use crate::{Language, compile_grammar_json};

    const GRAMMAR: &str = r#"{
      "name": "indented_quotes",
      "word": "ident",
      "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
      "externals": [
        {"type": "SYMBOL", "name": "_enter"},
        {"type": "SYMBOL", "name": "_leave"},
        {"type": "SYMBOL", "name": "_eol"},
        {"type": "SYMBOL", "name": "q_open"},
        {"type": "SYMBOL", "name": "_q_mid"},
        {"type": "SYMBOL", "name": "q_close"},
        {"type": "STRING", "value": "}"}
      ],
      "rules": {
        "doc": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "stmt"}},
        "stmt": {"type": "CHOICE", "members": [
          {"type": "SEQ", "members": [
            {"type": "STRING", "value": "do"},
            {"type": "STRING", "value": ":"},
            {"type": "SYMBOL", "name": "suite"}
          ]},
          {"type": "SEQ", "members": [
            {"type": "SYMBOL", "name": "expr"},
            {"type": "SYMBOL", "name": "_eol"}
          ]}
        ]},
        "suite": {"type": "SEQ", "members": [
          {"type": "SYMBOL", "name": "_enter"},
          {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "stmt"}},
          {"type": "SYMBOL", "name": "_leave"}
        ]},
        "expr": {"type": "CHOICE", "members": [
          {"type": "SYMBOL", "name": "ident"},
          {"type": "SYMBOL", "name": "quoted"}
        ]},
        "quoted": {"type": "SEQ", "members": [
          {"type": "SYMBOL", "name": "q_open"},
          {"type": "REPEAT", "content": {"type": "CHOICE", "members": [
            {"type": "ALIAS", "named": true, "value": "q_text", "content": {"type": "SYMBOL", "name": "_q_mid"}},
            {"type": "SYMBOL", "name": "splice"}
          ]}},
          {"type": "SYMBOL", "name": "q_close"}
        ]},
        "splice": {"type": "SEQ", "members": [
          {"type": "STRING", "value": "{"},
          {"type": "SYMBOL", "name": "expr"},
          {"type": "STRING", "value": "}"}
        ]},
        "ident": {"type": "PATTERN", "value": "[a-z0-9_]+"}
      }
    }"#;

    const SCANNER: &str = r#"{
      "version": 1,
      "selection": "first",
      "tab": 8,
      "quotes": {
        "prefixes": ["", "i"],
        "interpolate": "i",
        "quotes": "\"'",
        "triple": "\"",
        "escape": "\\",
        "braces": "{}"
      },
      "tokens": [
        {"external": "_enter", "primitive": "layout", "action": "indent", "recovery": true},
        {"external": "_leave", "primitive": "layout", "action": "dedent", "recovery": true},
        {"external": "_leave", "primitive": "layout", "action": "dedent", "context": {"unconditional": true}, "skip": "space", "peek": true, "guard": {"not_valid": ["_eol", "}", "q_open"]}},
        {"external": "_eol", "primitive": "layout", "action": "newline"},
        {"external": "q_open", "primitive": "quoted", "phase": "open", "skip": "space", "recovery": true},
        {"external": "_q_mid", "primitive": "quoted", "phase": "content"},
        {"external": "q_close", "primitive": "quoted", "phase": "close"},
        {"external": "}", "primitive": "never"}
      ]
    }"#;

    fn valid_mask(language: &Language, names: &[&str]) -> Vec<bool> {
        let count = language
            .table
            .valid_externals(0)
            .map_or(0, <[bool]>::len);
        let mut valid = vec![false; count];
        for entry in &language.scanner.entries {
            if names.contains(&language.symbol_name(entry.symbol))
                && let Some(slot) = valid.get_mut(entry.external)
            {
                *slot = true;
            }
        }
        valid
    }

    fn verify_direct_transitions(language: &Language) {
        let enter_mask = valid_mask(language, &["_enter"]);
        let open_mask = valid_mask(language, &["q_open"]);
        let body_mask = valid_mask(language, &["q_text", "q_close"]);

        // Negative: an unclosed interpolated quote reaching EOF does not emit `_leave`.
        let interp_src = b"do:\n  i\"x'y";
        let mut state = ScanState::default();
        assert!(crate::scan::scan(
            &language.scanner,
            &mut state,
            &enter_mask,
            interp_src,
            3,
            PositionOrigin::default(),
            None,
        )
        .is_some());
        assert!(crate::scan::scan(
            &language.scanner,
            &mut state,
            &open_mask,
            interp_src,
            6,
            PositionOrigin::default(),
            None,
        )
        .is_some());
        let snapshot = state.clone();
        assert!(crate::scan::scan(
            &language.scanner,
            &mut state,
            &body_mask,
            interp_src,
            8,
            PositionOrigin::default(),
            None,
        )
        .is_none());
        assert_eq!(state, snapshot);

        // Positive contrast: opening a subsequent non-interpolated quote clears the lock.
        let plain_open = crate::scan::scan(
            &language.scanner,
            &mut state,
            &open_mask,
            interp_src,
            9,
            PositionOrigin::default(),
            None,
        )
        .expect("plain quote open");
        assert_eq!((plain_open.start, plain_open.end), (9, 10));
        let dedent = crate::scan::scan(
            &language.scanner,
            &mut state,
            &body_mask,
            interp_src,
            10,
            PositionOrigin::default(),
            None,
        )
        .expect("plain exhausted quote emits dedent");
        assert_eq!(language.symbol_name(dedent.symbol), "_leave");
        assert_eq!((dedent.start, dedent.end), (10, 10));

        // Direct non-interpolated quote reaching EOF keeps exhausted dedent active.
        let plain_src = b"do:\n  \"ab";
        let mut plain_state = ScanState::default();
        crate::scan::scan(
            &language.scanner,
            &mut plain_state,
            &enter_mask,
            plain_src,
            3,
            PositionOrigin::default(),
            None,
        )
        .expect("enter");
        crate::scan::scan(
            &language.scanner,
            &mut plain_state,
            &open_mask,
            plain_src,
            6,
            PositionOrigin::default(),
            None,
        )
        .expect("open");
        let plain_dedent = crate::scan::scan(
            &language.scanner,
            &mut plain_state,
            &body_mask,
            plain_src,
            7,
            PositionOrigin::default(),
            None,
        )
        .expect("plain quote dedent");
        assert_eq!((plain_dedent.start, plain_dedent.end), (7, 7));
    }

    fn verify_roundtrip_parses(language: &Language) {
        let closed = parse_with_control(
            language,
            b"do:\n  i\"ab\"\nz\n",
            &[],
            None,
            &Invocation::unlimited(),
        )
        .expect("closed quote parses");
        assert!(!closed.root().has_error());
        assert!(dump2(&closed).contains("\tq_text\t8\t10\t"));

        let unclosed = parse_with_control(
            language,
            b"do:\n  i\"ab",
            &[],
            None,
            &Invocation::unlimited(),
        )
        .expect("unclosed parse completes");
        assert!(unclosed.root().has_error());
    }

    #[test]
    fn exhausted_interpolated_quote_suppresses_non_eof_dedent() {
        let compiled = compile_grammar_json(GRAMMAR, Some(SCANNER)).expect("compile");
        let loaded = Language::from_bytes(&compiled.to_bytes()).expect("roundtrip");
        for language in [&compiled, &loaded] {
            verify_direct_transitions(language);
            verify_roundtrip_parses(language);
        }
        assert_eq!(
            dump2(
                &parse_with_control(&compiled, b"do:\n  i\"ab", &[], None, &Invocation::unlimited())
                    .expect("compiled unclosed")
            ),
            dump2(
                &parse_with_control(&loaded, b"do:\n  i\"ab", &[], None, &Invocation::unlimited())
                    .expect("loaded unclosed")
            )
        );

        let low_fuel = Invocation::new(1);
        assert!(matches!(
            parse_with_control(&loaded, b"do:\n  i\"ab\"\nz\n", &[], None, &low_fuel),
            Err(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
        let scan_fuel = Invocation::new(2);
        let mut state = ScanState::default();
        let body_mask = valid_mask(&loaded, &["_q_mid", "q_close"]);
        let open_mask = valid_mask(&loaded, &["q_open"]);
        let long_src = b"i\"abcdefghij";
        crate::scan::scan(
            &loaded.scanner,
            &mut state,
            &open_mask,
            long_src,
            0,
            PositionOrigin::default(),
            None,
        )
        .expect("open for fuel test");
        let before = state.clone();
        assert!(crate::scan::scan(
            &loaded.scanner,
            &mut state,
            &body_mask,
            long_src,
            2,
            PositionOrigin::default(),
            Some(&scan_fuel),
        )
        .is_none());
        assert_eq!(state, before);
        assert!(matches!(
            scan_fuel.failure(),
            Some(Refusal {
                kind: RefusalKind::Fuel,
                ..
            })
        ));
    }
}
