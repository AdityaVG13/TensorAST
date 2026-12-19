//! Scanner data model: the compiled configuration, the runtime snapshot, and
//! the primitives they are made of.
//!
//! These are definitions, not behavior. `mod.rs` owns the scan loop and
//! re-exports this model, so every existing path (`scan::Entry`,
//! `scan::Primitive`, the public `ScannerConfig`/`ScanState`) is unchanged.
//! Fields are `pub(super)` because the member modules (`layout`, `lexical`,
//! `families`, ...) read them directly; the privacy boundary is the `scan`
//! module, as it was before the split.
use super::borrow::Answered;
use super::families::{Heredoc, Pending, Region, RegionFrame};
use super::stack::Stack;
use super::{guard, heads};
use crate::language::SymbolId;

/// Inline-first immutable byte slice for scanner literals, prefixes, stops, and
/// byte sets. Avoids heap allocation for the vast majority of scanner entries
/// (`<= 15` bytes) while falling back to `Box<[u8]>` for longer slices.
#[derive(Clone)]
pub(super) enum SmallBytes {
    Inline { len: u8, buf: [u8; 15] },
    Heap(Box<[u8]>),
}

impl Default for SmallBytes {
    #[inline]
    fn default() -> Self {
        Self::Inline {
            len: 0,
            buf: [0; 15],
        }
    }
}

impl SmallBytes {
    #[inline]
    pub(super) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Inline { len, buf } => &buf[..usize::from(*len)],
            Self::Heap(b) => b,
        }
    }
}

impl std::ops::Deref for SmallBytes {
    type Target = [u8];
    #[inline]
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl<'a> IntoIterator for &'a SmallBytes {
    type Item = &'a u8;
    type IntoIter = std::slice::Iter<'a, u8>;
    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl AsRef<[u8]> for SmallBytes {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl From<&[u8]> for SmallBytes {
    #[inline]
    fn from(bytes: &[u8]) -> Self {
        if bytes.len() <= 15 {
            let mut buf = [0; 15];
            buf[..bytes.len()].copy_from_slice(bytes);
            Self::Inline {
                len: u8::try_from(bytes.len()).unwrap_or(0),
                buf,
            }
        } else {
            Self::Heap(bytes.into())
        }
    }
}

impl From<Vec<u8>> for SmallBytes {
    #[inline]
    fn from(bytes: Vec<u8>) -> Self {
        if bytes.len() <= 15 {
            Self::from(bytes.as_slice())
        } else {
            Self::Heap(bytes.into_boxed_slice())
        }
    }
}

impl PartialEq for SmallBytes {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl Eq for SmallBytes {}

impl std::fmt::Debug for SmallBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_slice().fmt(f)
    }
}

pub(super) type CommentPair = (SmallBytes, SmallBytes);
pub(super) type Relation = (SmallBytes, Vec<SmallBytes>);

/// Word-at-a-time multiplicative hasher for [`ScanState::fingerprint`].
struct Mix(u64);

impl std::hash::Hasher for Mix {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let (chunks, remainder) = bytes.as_chunks::<8>();
        for &c in chunks {
            self.write_u64(u64::from_le_bytes(c));
        }
        for &b in remainder {
            self.write_u64(u64::from(b));
        }
    }
    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.write_u64(u64::from(v));
    }
    #[inline]
    fn write_u16(&mut self, v: u16) {
        self.write_u64(u64::from(v));
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn finish(&self) -> u64 {
        // Slots take the low bits: fold the well-mixed high half down.
        self.0 ^ (self.0 >> 29)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Skip {
    #[default]
    None,
    Horizontal,
    Space,
    /// `Space` that also crosses `layout_continuation` line joins (see
    /// `skip_joined`).
    Joined,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Phase {
    Open,
    Content,
    Close,
    Escape,
    /// Opener, body and closer of a delimiter group as one token.
    Whole,
    /// An explicit region with no delimiter at physical EOF.
    EmptyOpen,
    EmptyBoundary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Primitive {
    Pattern {
        tables: crate::lexer::LexTables,
        start: u32,
    },
    Indented {
        tables: crate::lexer::LexTables,
        start: u32,
        repeat_boundary: Option<u8>,
    },
    Balanced {
        prefixes: Vec<SmallBytes>,
        pairs: SmallBytes,
        stops: SmallBytes,
        escape: Option<u8>,
        /// `Some(blanks)`: each pair is counted on its own, an unmatched closer
        /// ends the token, openers may stay unclosed, and trailing `blanks`
        /// stay out unless the first pair is open (bash `${f%(*}`, `${f%[a)}`,
        /// `${f#ref: }` -> `ref:` + blank regex, but `${f%(a }` keeps it).
        trim: Option<SmallBytes>,
    },
    Eof,
    /// `eof` that also answers when the caller's lex found nothing.
    EofExhausted,
    Adjacent,
    Region {
        group: u16,
        phase: Phase,
    },
    Heredoc {
        group: u16,
        phase: HeredocPhase,
    },
    Block {
        phase: BlockPhase,
        markers: SmallBytes,
        /// Header bytes after the marker; ASCII digits among them set the
        /// content indentation relative to the header line.
        indicators: SmallBytes,
    },
    Never,
    Start,
    Literal {
        text: SmallBytes,
        word: bool,
        stack: StackOp,
        suppress: bool,
        newline: bool,
    },
    LineEnd {
        eof: bool,
        suppress: bool,
        join: SmallBytes,
        consume: bool,
    },
    Boundary {
        following: SmallBytes,
        unicode: bool,
    },
    QuoteRun {
        quote: u8,
        length: u8,
        end: bool,
        extra: u8,
    },
    Delimiter {
        group: u16,
        phase: Phase,
    },
    Quoted {
        phase: Phase,
    },
    Layout {
        action: LayoutAction,
        /// A dedent row also ends a block at a line on the block's own
        /// column (see `layout::indent`).
        same_column: bool,
    },
    Tag {
        action: TagAction,
        names: Vec<SmallBytes>,
    },
    Until {
        prefixes: Vec<SmallBytes>,
        stops: Vec<SmallBytes>,
        /// First-byte membership of `stops`, computed when the primitive loads.
        mask: [u64; 4],
        escape: Option<u8>,
        empty: bool,
        newline_content: bool,
        /// A run that reaches EOF before any stop is not a token.
        require_stop: bool,
        /// A run that reaches EOF before any stop is this external (index,
        /// symbol) when that external is valid, and no token otherwise.
        eof: Option<(usize, SymbolId)>,
    },
    Terminator {
        closers: SmallBytes,
        continuation: SmallBytes,
        prefixes: Vec<SmallBytes>,
        words: Vec<SmallBytes>,
        exceptions: Vec<SmallBytes>,
        comments: Vec<CommentPair>,
        /// Comments skipped before any line break (a whitespace closer such
        /// as a line comment's `\n` stays outside the comment).
        same_line: Vec<CommentPair>,
        /// A line break inside a same-line comment is the boundary and the
        /// byte right after the comment decides; otherwise it is ignored.
        interior_newline: bool,
        /// Comments that may stand between a hold (`ScanState::hold`) and its
        /// line break; one with a whitespace closer defers the break.
        hold_comments: Vec<CommentPair>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Guard {
    pub(super) reject: Vec<SmallBytes>,
    pub(super) allow: Vec<SmallBytes>,
    pub(super) follow: Vec<SmallBytes>,
    pub(super) adjacent: Vec<usize>,
    pub(super) absent: Vec<usize>,
    /// `if_valid`: the row is eligible only while one of these is valid
    /// (bash `${u:-a b}`: `_concat` before the blank only inside expansions).
    pub(super) present: Vec<usize>,
    pub(super) lookahead: Option<Lookahead>,
    pub(super) line_boundary: Option<LineBoundary>,
    /// Derived lookup tables (built on first use, never serialized).
    pub(super) index: guard::Index,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct LineBoundary {
    pub(super) tab: u16,
    pub(super) comment: SmallBytes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Lookahead {
    pub(super) when: SmallBytes,
    pub(super) unless: Vec<SmallBytes>,
    pub(super) stops: SmallBytes,
    pub(super) accept: SmallBytes,
    pub(super) eof: bool,
    /// Bracket pairs `opener closer ...`; stops apply outside them only.
    pub(super) nest: SmallBytes,
    /// Nonzero tab width allows rejected line breaks to continue only onto
    /// lines indented beyond the line where this lookahead began.
    pub(super) indent: u16,
    /// Literal boundaries outside balanced delimiters; accepting prefixes win
    /// before rejecting prefixes and single-byte stops.
    pub(super) stop_prefixes: Vec<SmallBytes>,
    pub(super) accept_prefixes: Vec<SmallBytes>,
}

impl Lookahead {
    pub(super) fn extended(&self) -> bool {
        self.indent != 0 || !self.stop_prefixes.is_empty() || !self.accept_prefixes.is_empty()
    }
    /// `nest` holds opener/closer pairs of distinct bytes outside `stops`.
    pub(super) fn nest_valid(&self) -> bool {
        self.nest.len().is_multiple_of(2)
            && self
                .nest
                .iter()
                .enumerate()
                .all(|(i, b)| !self.stops.contains(b) && !self.nest[..i].contains(b))
    }
}

/// Scanner modes: a variant's discriminant is its language-file byte (signed
/// modes as `i8`) and its string is the `scanner.json` spelling, so config,
/// codec and runtime read one table. An empty spelling is not selectable.
macro_rules! modes {
    ($(
        $(#[$doc:meta])*
        enum $name:ident: $repr:ty {
            $(#[$default_doc:meta])* $default:ident = $default_wire:literal $default_text:literal,
            $($(#[$vdoc:meta])* $variant:ident = $wire:literal $text:literal,)*
        }
    )*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
        #[repr($repr)]
        pub(super) enum $name {
            $(#[$default_doc])* #[default] $default = $default_wire,
            $($(#[$vdoc])* $variant = $wire,)*
        }

        impl $name {
            pub(super) const ALL: &'static [(Self, &'static str)] = &[
                (Self::$default, $default_text),
                $((Self::$variant, $text),)*
            ];
            #[allow(clippy::cast_sign_loss)]
            pub(super) fn wire(self) -> u8 {
                self as $repr as u8
            }
            pub(super) fn from_wire(byte: u8) -> Option<Self> {
                Self::ALL.iter().map(|(m, _)| *m).find(|m| m.wire() == byte)
            }
        }
    )*};
}

modes! {
    /// Where a context row's token sits relative to the layout stack
    /// (`context.position`).
    enum Position: u8 {
        /// No `context`: the row never reads or commits layout context.
        Unchecked = 0 "",
        Any = 1 "any",
        Same = 2 "same",
        Indented = 3 "indented",
        Aligned = 4 "aligned",
        /// Column 0: a line-anchored literal (`---` / `...`).
        Line = 5 "line",
    }
    /// An indent-stack (`context.stack`, or literal `layout_push` /
    /// `layout_pop`) or punctuation-stack (literal `push` / `pop`) effect.
    enum StackOp: i8 {
        None = 0 "none",
        Push = 1 "push",
        Pop = -1 "pop",
        LayoutPush = 2 "layout_push",
        LayoutPop = -2 "layout_pop",
    }
    /// `layout` rows. `Newline`/`Indent`/`Dedent`/`DedentEof` decide by the
    /// valid set; the rest are block commands (see `layout::indent`).
    enum LayoutAction: i8 {
        Newline = 0 "newline",
        Indent = 1 "indent",
        Dedent = -1 "dedent",
        DedentEof = -2 "dedent_eof",
        Open = 2 "open",
        Align = 3 "align",
        Close = 4 "close",
        Offside = 5 "offside",
        Frame = 6 "frame",
        Unframe = 7 "unframe",
        /// `close` that pops only while a bracket frame is open below.
        CloseFramed = 8 "close_framed",
    }
    /// `tag` rows over the name stack (see `markup::tag`).
    enum TagAction: i8 {
        Open = 1 "open",
        Close = -1 "close",
        Error = -2 "error",
        Implicit = -3 "implicit",
        Raw = 2 "raw",
        SelfClose = -4 "self_close",
    }
    /// `heredoc` rows (see `families::heredoc`).
    enum HeredocPhase: u8 {
        Open = 0 "open",
        Begin = 1 "begin",
        Content = 2 "content",
        Whole = 3 "whole",
        Close = 4 "close",
        Plain = 5 "plain",
    }
    /// `block` rows: the header line, then the indented body.
    enum BlockPhase: u8 {
        Open = 0 "open",
        Content = 1 "content",
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Context {
    pub(super) position: Position,
    pub(super) stack: StackOp,
    /// The next token on the same line starts a new node (see `layout::commit`).
    pub(super) separator: bool,
    /// A line that begins with this literal row (guard accepted) ends an
    /// `indented` run (see `runs::indented`).
    pub(super) terminator: bool,
    pub(super) pending_heredoc: Option<bool>,
    /// Eligible outside the parser valid set; guards and the primitive still apply.
    pub(super) unconditional: bool,
    /// Recovery only. Validity guards read the failed caller's scanner mask.
    pub(super) recovery_from_caller: bool,
}

/// Effect of a winning scanner entry on `ScanState::hold`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum HoldAction {
    /// Leave `ScanState::hold` unchanged.
    #[default]
    Keep,
    /// Arm `ScanState::hold` at this token's end byte (`"hold": true`).
    Arm,
    /// Clear any armed `ScanState::hold` (`"clear_hold": true`).
    Clear,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub(super) external: usize,
    pub(super) symbol: SymbolId,
    pub(super) skip: Skip,
    pub(super) guard: Guard,
    pub(super) context: Context,
    pub(super) primitive: Primitive,
    /// Also valid in the error lexing mode.
    pub(super) recovery: bool,
    /// A pattern (tables, start) consumed after `skip` that stays out of the token.
    pub(super) lead: Option<(crate::lexer::LexTables, u32)>,
    /// A pattern (tables, start) that, matching at the token start, makes the row decline.
    pub(super) refuse: Option<(crate::lexer::LexTables, u32)>,
    /// How winning on this row updates `ScanState::hold`.
    pub(super) hold: HoldAction,
    /// One final `\n` of the match stays out of the token (Haskell `#else`
    /// skipped-section `cpp`: the oracle ends it before the break that
    /// precedes `#endif`, EOF, or a blank-line tail; `\r` stays inside).
    pub(super) trim_break: bool,
    /// The row's `skip` only looks ahead: a zero-width answer reports the
    /// unskipped cursor. Without it, skipped trivia moves the token start, so
    /// an empty answer sits after the trivia (the reference's skip semantics).
    /// Declared per row from oracle observation (`peek` in `scanner.json`,
    /// `INVENTORY.md`), never derived from a primitive kind. See `borrow`.
    pub(super) peek: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Delimiter {
    pub(super) prefixes: Vec<SmallBytes>,
    pub(super) tails: Vec<SmallBytes>,
    pub(super) marker: Option<u8>,
    pub(super) pairs: Vec<(u8, u8)>,
    /// 32-byte membership bitmap of captured-name bytes; empty = no capture.
    pub(super) capture: SmallBytes,
    pub(super) capture_max: u16,
    pub(super) empty: bool,
    /// Body policy: escape pairs, self-nesting, unterminated-to-EOF, a bound
    /// on body units, and other groups whose spans the body jumps over.
    pub(super) escape: Option<u8>,
    pub(super) nested: bool,
    pub(super) eof: bool,
    pub(super) max: u16,
    pub(super) skips: Vec<u16>,
    /// Pair bytes are grammar tokens: open/close tokens span only the name.
    pub(super) bare: bool,
    /// The tail is required after the closer but left to the grammar.
    pub(super) peek: bool,
    /// A block comment the off-side measure looks past (see `layout::indent`).
    pub(super) layout_comment: bool,
    /// Patterns (tables, start). `lead` is consumed (when it matches) between
    /// the prefix and the name (OCaml `{%ext.id x|..|x}`); a `word` match in a
    /// body is one unit jumped over whole, so no opener starts inside it (OCaml
    /// `(* f' '"' *)`: `f'` is an identifier, `'"'` a char); `escape_unit`
    /// extends an escape pair over its match (OCaml `'\o170'` is one unit).
    pub(super) lead: Option<(crate::lexer::LexTables, u32)>,
    pub(super) word: Option<(crate::lexer::LexTables, u32)>,
    pub(super) escape_unit: Option<(crate::lexer::LexTables, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_field_names)]
pub(super) struct Quotes {
    pub(super) prefixes: Vec<SmallBytes>,
    pub(super) raw: SmallBytes,
    pub(super) interpolate: SmallBytes,
    pub(super) quotes: SmallBytes,
    /// Quote bytes that may open a tripled (`"""`) string; `true` in data means
    /// every quote byte. Python oracle: `` ```x``` `` is three backtick strings.
    pub(super) triple: SmallBytes,
    pub(super) escape: Option<u8>,
    pub(super) braces: SmallBytes,
    /// Prefix letters that mark a byte string, and the bytes that, after the
    /// escape byte, are plain content there (no escape in a byte string).
    pub(super) bytes: SmallBytes,
    pub(super) bytes_plain: SmallBytes,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Tags {
    pub(super) void: Vec<SmallBytes>,
    pub(super) implicit: Vec<Relation>,
    pub(super) children: Vec<Relation>,
    /// Start-tag and end-tag openers and the self-closing end.
    pub(super) open: SmallBytes,
    pub(super) close: SmallBytes,
    pub(super) self_close: SmallBytes,
    /// Name bytes besides ASCII alphanumerics and non-ASCII bytes.
    pub(super) name: SmallBytes,
}

/// Physical point at the first byte of the current projected input range.
/// Columns count bytes, not display cells. A newline resets the column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PositionOrigin {
    /// Projected byte at which this origin applies.
    pub byte: u32,
    /// Physical zero-based row.
    pub row: u32,
    /// Physical zero-based byte column.
    pub column: u32,
}

/// Compiled, immutable scanner data; public token ids come only from vocabulary.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ScannerConfig {
    pub(super) entries: Vec<Entry>,
    pub(super) delimiters: Vec<Delimiter>,
    pub(super) regions: Vec<Region>,
    pub(super) heredocs: Vec<Heredoc>,
    pub(super) quotes: Quotes,
    pub(super) tags: Tags,
    pub(super) longest: bool,
    /// Successful scans retain a checkpoint even when its payload is neutral.
    pub(super) neutral_checkpoint: bool,
    /// A synthesized `MISSING` external leaves the scanner state unchanged.
    pub(super) missing_stateless: bool,
    pub(super) sentinel: Option<usize>,
    pub(super) tab: u16,
    pub(super) layout_comment: SmallBytes,
    /// A byte that, directly before a line break, joins the lines for layout
    /// (`\` in Python); 0 = none. See `layout`.
    pub(super) layout_continuation: u8,
    /// Derived while loading rows, so validity checks need no row scan.
    pub(super) unconditional: bool,
    /// Recovery observations depend on the current external mode.
    pub(super) receiver_recovery: bool,
    /// Derived per-row first-byte sets (built on first use, never serialized).
    pub(super) starts: heads::Starts,
    /// Derived per-valid-set candidate rows (built on first use, never serialized).
    pub(super) modes: heads::ModeRows,
}

impl ScannerConfig {
    pub(crate) fn has_delayed_bodies(&self) -> bool {
        !self.heredocs.is_empty()
    }

    pub(crate) fn begins_heredoc_content(&self, begin: u32, content: u32) -> bool {
        let row = |i: u32| self.entries.get(i as usize).map(|entry| &entry.primitive);
        matches!(
            (row(begin), row(content)),
            (
                Some(Primitive::Heredoc { group: a, phase: HeredocPhase::Begin }),
                Some(Primitive::Heredoc { group: b, phase: HeredocPhase::Content }),
            ) if a == b
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Frame {
    pub(super) group: u16,
    pub(super) prefix: u16,
    pub(super) count: u32,
    pub(super) close: u8,
    pub(super) stage: u8,
    pub(super) capture_start: u32,
    pub(super) capture_end: u32,
}

/// An indentation frame: its column and the first byte of the literal row
/// that pushed it (0: none).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Indent {
    pub(super) column: u16,
    pub(super) opener: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct QuoteFrame {
    pub(super) quote: u8,
    pub(super) length: u8,
    pub(super) raw: bool,
    pub(super) interpolate: bool,
    pub(super) bytes: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Span {
    pub(super) start: u32,
    pub(super) end: u32,
}

/// What a matched row asks the caller to commit.
#[derive(Clone, Copy)]
pub(super) enum Effect {
    None,
    Start,
    Push(Frame),
    Content,
    Pop,
    QuotePush(QuoteFrame),
    QuotePop,
    TagPush(Span),
    TagPop,
    Indent(u16),
    Dedent,
    Newline(u32),
    Break(u32),
    Punctuation(StackOp, bool),
    RegionPush(RegionFrame),
    RegionUpdate(RegionFrame),
    RegionPop,
    Enqueue(Pending),
    Activate,
    Dequeue,
    BlockHeader(u16, u16),
    BlockIndent(u16),
}

#[derive(Clone, Copy)]
pub(super) struct Matched {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) effect: Effect,
}

impl Matched {
    pub(super) fn plain(start: usize, end: usize) -> Self {
        Self {
            start,
            end,
            effect: Effect::None,
        }
    }
}

/// Value-comparable scanner snapshot. Each stack holds its first frames inline
/// and is bounded at `DEPTH` frames; overflow refuses a token, never truncates
/// state.
/// Names/delimiters are source spans, not copied strings. A snapshot is valid for
/// its source revision; incremental callers must relocate spans after edits.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct ScanState {
    pub(super) frames: Stack<Frame, 8>,
    pub(super) strings: Stack<QuoteFrame, 8>,
    pub(super) tags: Stack<Span, 16>,
    pub(super) indents: Stack<Indent, 16>,
    pub(super) punctuation: Stack<bool, 16>,
    pub(super) started: bool,
    /// Presence survives neutralization and snapshot compaction, not failed scans.
    pub(super) checkpoint: bool,
    pub(super) newline_at: Option<u32>,
    /// A statement boundary still pending after a comment (`layout::comment_break`).
    pub(super) break_at: Option<u32>,
    pub(super) regions: Stack<RegionFrame, 8>,
    pub(super) pending: Stack<Pending, 4>,
    pub(super) context_row: Option<u32>,
    pub(super) context_pos: u32,
    pub(super) context_column: u32,
    /// Column of the first token of the line's current node: its properties
    /// and scalar tokens keep it; a separator or stack push opens a new one.
    pub(super) token_start_column: u16,
    pub(super) lead_open: bool,
    /// Minimum body column of the open block row, and its body indent + 1
    /// (0: auto-detect).
    pub(super) block_column: u16,
    pub(super) block_indent: u16,
    /// A block header was scanned and its closing layout row has not yet run.
    pub(super) block_open: bool,
    /// End of the last token that holds the next line break (`hold` rows):
    /// a terminator absorbs the first break before the next real token.
    pub(super) hold: Option<u32>,
    /// Set from the most recently opened quote's `interpolate` flag and cleared
    /// whenever any quote closes; suppresses non-EOF layout dedents outside the quote body.
    pub(super) inside_interpolated_quote: bool,
    /// Zero-width answers already given at the current cursor.
    pub(super) borrowed: Answered,
}

impl Default for ScanState {
    fn default() -> Self {
        Self {
            frames: Stack::default(),
            strings: Stack::default(),
            tags: Stack::default(),
            indents: Stack::of(Indent::default()),
            punctuation: Stack::default(),
            started: false,
            checkpoint: false,
            newline_at: None,
            break_at: None,
            regions: Stack::default(),
            pending: Stack::default(),
            context_row: None,
            context_pos: 0,
            context_column: 0,
            token_start_column: 0,
            lead_open: false,
            block_column: 0,
            block_indent: 0,
            block_open: false,
            hold: None,
            inside_interpolated_quote: false,
            borrowed: Answered::default(),
        }
    }
}

impl ScanState {
    pub(super) fn has_source_scope(&self) -> bool {
        self.frames.last().is_some()
            || self.strings.last().is_some()
            || self.tags.last().is_some()
            || self.regions.last().is_some()
            || self.pending.last().is_some()
    }

    /// Scalar observations such as a remembered newline do not open scopes.
    pub(crate) fn context_depth(&self) -> usize {
        self.frames.len()
            + self.strings.len()
            + self.tags.len()
            + self.indents.len()
            + self.punctuation.len()
            + self.regions.len()
            + self.pending.len()
            + usize::from(self.block_open)
    }

    /// An exhausted document can release its outer layout frame before a restart.
    pub(crate) fn can_restart_document(&self) -> bool {
        self.indents.len() <= 2
            && !self.has_source_scope()
            && self.punctuation.last().is_none()
            && !self.block_open
    }

    pub(crate) fn has_open_quote(&self) -> bool {
        self.strings.last().is_some()
    }

    pub(crate) fn inside_layout_bracket(&self) -> bool {
        super::layout::framed(self)
    }

    /// The live state: every stack's occupied prefix plus every scalar. Both
    /// snapshot hashing and snapshot dedup read this one list.
    #[allow(clippy::type_complexity)]
    fn live(
        &self,
    ) -> (
        (
            &[Frame],
            &[QuoteFrame],
            &[Span],
            &[Indent],
            &[bool],
            &[RegionFrame],
            &[Pending],
        ),
        (
            (bool, bool, Option<u32>),
            Option<u32>,
            Option<u32>,
            Option<u32>,
            u32,
            u32,
            (u16, bool, bool, bool),
            u16,
            u16,
            Answered,
        ),
    ) {
        (
            (
                self.frames.as_slice(),
                self.strings.as_slice(),
                self.tags.as_slice(),
                self.indents.as_slice(),
                self.punctuation.as_slice(),
                self.regions.as_slice(),
                self.pending.as_slice(),
            ),
            (
                (self.started, self.checkpoint, self.hold),
                self.newline_at,
                self.break_at,
                self.context_row,
                self.context_pos,
                self.context_column,
                (
                    self.token_start_column,
                    self.lead_open,
                    self.block_open,
                    self.inside_interpolated_quote,
                ),
                self.block_column,
                self.block_indent,
                self.borrowed,
            ),
        )
    }
    /// Slot hint for snapshot interning only (equality is always rechecked),
    /// so a multiplicative mix replaces `SipHash`: r `perf_10k` spent ~5% of
    /// samples in Sip13 rounds here.
    pub(crate) fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = Mix(0);
        self.live().hash(&mut hash);
        hash.finish()
    }
    pub(crate) fn opened_heredoc(&self, prior: &Self) -> bool {
        self.pending.len() > prior.pending.len()
    }
    pub(crate) fn only_remembers_zero_width_answer(&self, prior: &Self) -> bool {
        if self.borrowed == prior.borrowed {
            return false;
        }
        self.frames.as_slice() == prior.frames.as_slice()
            && self.strings.as_slice() == prior.strings.as_slice()
            && self.tags.as_slice() == prior.tags.as_slice()
            && self.indents.as_slice() == prior.indents.as_slice()
            && self.punctuation.as_slice() == prior.punctuation.as_slice()
            && self.regions.as_slice() == prior.regions.as_slice()
            && self.pending.as_slice() == prior.pending.as_slice()
            && self.started == prior.started
            && self.checkpoint == prior.checkpoint
            && self.hold == prior.hold
            && self.newline_at == prior.newline_at
            && self.break_at == prior.break_at
            && self.context_row == prior.context_row
            && self.context_pos == prior.context_pos
            && self.context_column == prior.context_column
            && self.token_start_column == prior.token_start_column
            && self.lead_open == prior.lead_open
            && self.block_open == prior.block_open
            && self.inside_interpolated_quote == prior.inside_interpolated_quote
            && self.block_column == prior.block_column
            && self.block_indent == prior.block_indent
    }
    pub(crate) fn equivalent(&self, other: &Self) -> bool {
        self.live() == other.live()
    }
}
