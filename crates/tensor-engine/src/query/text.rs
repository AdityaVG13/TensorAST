//! Standard text predicates. Regex compilation reuses lexgen's UTF-8 automata;
//! execution delegates to the same dense DFA transition loop as token matching.
use super::types::{Operand, Pattern, QueryCapture, QueryText, TextMode, TextPredicate, charge};
use crate::NodeRef;
use crate::control::{Control, Phase, Refusal, RefusalKind};
use crate::lexer::{Accept, DEAD, LexTables};

mod ascii;
#[cfg(feature = "compiler")]
use crate::lexgen::regex as compile;
pub(crate) use crate::lexer::regex::{Assertion, RegexBranch};
pub use crate::lexer::regex::Regex;

#[allow(clippy::too_many_lines)]
pub(super) fn satisfies<'t, 'l>(
    pattern: &Pattern,
    captures: &[QueryCapture<'t, 'l>],
    source: &[u8],
    mode: TextMode,
    text: &mut QueryText<'_, 't, 'l>,
    control: Option<&dyn Control>,
) -> bool {
    // A captured node without readable text makes the predicate fail. It must
    // never pass vacuously: that happens when a caller supplies bytes that
    // cannot cover the node's original coordinate span (for example UTF-8 text
    // for a UTF-16 tree), where the pinned runtime instead slices out of range.
    let nodes = |id: u32| {
        captures
            .iter()
            .take_while(|c| charge(control, c.node.start_byte(), 1))
            .filter(move |c| c.index == id)
            .map(|c| c.node)
    };
    let mut read = |node: NodeRef<'t, 'l>| match text {
        QueryText::Provider(provider) => provider(node),
        QueryText::Source => node
            .query_text(source, mode == TextMode::Provided)
            .map(<[u8]>::to_vec),
    };
    for (index, predicate) in pattern.text.iter().enumerate() {
        let byte = captures.first().map_or(0, |c| c.node.start_byte());
        if !charge(control, byte, 1) {
            return false;
        }
        let mut texts = |id| -> Option<Vec<_>> {
            nodes(id).map(|node| Some((node, read(node)?))).collect()
        };
        match predicate {
            TextPredicate::Vacuous => {}
            TextPredicate::Opaque { capture } => {
                let _ = texts(*capture);
            }
            TextPredicate::Eq {
                capture,
                rhs,
                negate,
                any,
            } => {
                match rhs {
                    Operand::Capture(other) => {
                        let mut left = nodes(*capture);
                        let mut right = nodes(*other);
                        loop {
                            let (a, b) = match (left.next(), right.next()) {
                                (None, None) => break,
                                (Some(a), Some(b)) => (a, b),
                                _ => return false,
                            };
                            let (Some(x), Some(y)) = (read(a), read(b)) else {
                                return false;
                            };
                            let hit = equal(&x, &y, control, a.start_byte()) != *negate;
                            if *any && hit {
                                break;
                            }
                            if !*any && !hit {
                                return false;
                            }
                        }
                    }
                    Operand::Text(value) => {
                        let Some(left) = texts(*capture) else {
                            return false;
                        };
                        for (node, a) in left {
                            if !charge(control, node.start_byte(), 1)
                                || equal(&a, value.as_bytes(), control, node.start_byte())
                                    == *negate
                            {
                                return false;
                            }
                        }
                    }
                }
            }
            TextPredicate::Match { capture, negate } => {
                let Some(left) = texts(*capture) else {
                    return false;
                };
                let Some(regex) = pattern.regexes.get(index).and_then(Option::as_ref) else {
                    return false;
                };
                for (node, value) in left {
                    if !charge(control, node.start_byte(), 1)
                        || regex.is_match(&value, node, mode, control) == *negate
                    {
                        return false;
                    }
                }
            }
            TextPredicate::AnyOf {
                capture,
                values: set,
                negate,
            } => {
                let Some(left) = texts(*capture) else {
                    return false;
                };
                for (node, value) in left {
                    let mut present = false;
                    for text in set {
                        if !charge(control, node.start_byte(), 1) {
                            return false;
                        }
                        if equal(&value, text.as_bytes(), control, node.start_byte()) {
                            present = true;
                            break;
                        }
                    }
                    if present == *negate {
                        return false;
                    }
                }
            }
        }
    }
    charge(
        control,
        captures.first().map_or(0, |c| c.node.start_byte()),
        0,
    )
}

pub(super) fn equal(a: &[u8], b: &[u8], control: Option<&dyn Control>, byte: u32) -> bool {
    if a.len() != b.len() {
        return false;
    }
    for (a, b) in a.chunks(128).zip(b.chunks(128)) {
        if !charge(control, byte, a.len()) || a != b {
            return false;
        }
    }
    true
}

// A borrowed coordinate adapter, never a nested or reset permission.
struct TextControl<'a, 't, 'l> {
    control: &'a dyn Control,
    node: NodeRef<'t, 'l>,
    len: u32,
    mode: TextMode,
}
impl TextControl<'_, '_, '_> {
    fn byte(&self, byte: u32) -> u32 {
        let byte = byte.min(self.len);
        match self.mode {
            TextMode::Provided => self.node.start_byte().saturating_add(byte),
            TextMode::Native => self.node.query_byte(byte),
        }
    }
}
impl crate::control::sealed::Sealed for TextControl<'_, '_, '_> {}
impl Control for TextControl<'_, '_, '_> {
    fn charge(&self, _: Phase, byte: u32, work: usize) -> bool {
        self.control.charge(Phase::Query, self.byte(byte), work)
    }
    fn checkpoint(&self, _: Phase, byte: u32) -> bool {
        self.control.checkpoint(Phase::Query, self.byte(byte))
    }
    fn failure(&self) -> Option<Refusal> {
        self.control.failure()
    }
    fn refuse(&self, kind: RefusalKind, _: Phase, byte: u32) -> bool {
        self.control.refuse(kind, Phase::Query, self.byte(byte))
    }
}

impl Regex {
    /// Compile one query text predicate pattern.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when `pattern` is invalid or unsupported.
    pub fn new(pattern: &str) -> Result<Self, String> {
        // Literal search and anchored literal/dot sequences lower directly in
        // both feature modes. Without the compiler the bounded ASCII plan
        // (classes, repetitions, groups, alternatives, dots) runs as is; with
        // it, composed plans and Unicode property escapes prefer the compiler
        // and keep the plan only as its fallback. Anything else needs the
        // compiler or is refused.
        if let Some(lowered) = lower(pattern) {
            return Ok(lowered);
        }
        let plan = ascii::plan(pattern);
        #[cfg(feature = "compiler")]
        {
            if let Some(plan) = plan {
                if plan.prefers_compiler() {
                    return compile::compile(pattern)
                        .or_else(|error| plan.lower().ok_or(error.detail));
                }
                if let Some(regex) = plan.lower() {
                    return Ok(regex);
                }
            }
            compile::compile(pattern).map_err(|error| error.detail)
        }
        #[cfg(not(feature = "compiler"))]
        plan.and_then(ascii::Plan::lower)
            .ok_or_else(|| "regex predicates require compiler support".into())
    }
    fn is_match(
        &self,
        value: &[u8],
        node: NodeRef<'_, '_>,
        mode: TextMode,
        control: Option<&dyn Control>,
    ) -> bool {
        let adapter = control.map(|control| TextControl {
            control,
            node,
            len: u32::try_from(value.len()).unwrap_or(u32::MAX),
            mode,
        });
        let control = adapter.as_ref().map(|adapter| adapter as &dyn Control);
        // Invalid bytes break scalar runs, but do not introduce text or line
        // boundaries. Visit empty runs too: `$` matches after a final bad byte.
        let mut start = 0;
        loop {
            let Some(end) = valid_end(value, start, control) else {
                return false;
            };
            if self.matches_run(value, start, end, control) {
                return true;
            }
            if end == value.len() || control.is_some_and(|c| c.failure().is_some()) {
                return false;
            }
            start = end + 1;
        }
    }

    fn matches_run(
        &self,
        bytes: &[u8],
        start: usize,
        end: usize,
        control: Option<&dyn Control>,
    ) -> bool {
        for branch in &self.branches {
            if !charge(control, u32::try_from(start).unwrap_or(u32::MAX), 1) {
                return false;
            }
            let accepts = |at| match branch.end {
                Assertion::Any => true,
                Assertion::Text => at == bytes.len(),
                Assertion::Line => at == bytes.len() || bytes.get(at) == Some(&b'\n'),
                Assertion::LineCRLF => {
                    at == bytes.len()
                        || bytes.get(at) == Some(&b'\r')
                        || (bytes.get(at) == Some(&b'\n') && (at == 0 || bytes[at - 1] != b'\r'))
                }
            };
            if matches!(branch.begin, Assertion::Any | Assertion::Text) {
                if start != 0 && branch.begin == Assertion::Text {
                    continue;
                }
                if crate::lexer::pattern_matches_with_control(
                    &self.tables,
                    branch.start,
                    &bytes[..end],
                    start,
                    accepts,
                    control,
                ) {
                    return true;
                }
            } else {
                for at in start..=end {
                    if !charge(control, u32::try_from(at).unwrap_or(u32::MAX), 1) {
                        return false;
                    }
                    if (at == 0
                        || bytes[at - 1] == b'\n'
                        || (branch.begin == Assertion::LineCRLF
                            && bytes[at - 1] == b'\r'
                            && bytes.get(at) != Some(&b'\n')))
                        && crate::lexer::pattern_matches_with_control(
                            &self.tables,
                            branch.start,
                            &bytes[..end],
                            at,
                            accepts,
                            control,
                        )
                    {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// One dense DFA over the identity byte classes, entered at state 0. Both
/// lowerers (`lower` here and `ascii::lower`) end in this construction, so the
/// table layout, the accept symbol and the branch shape have one owner.
pub(super) fn finish_regex(
    rows: Vec<[u32; 256]>,
    accepts: Vec<Option<Accept>>,
    begin: Assertion,
    end: Assertion,
) -> Regex {
    let states = rows.len();
    let byte_classes = std::array::from_fn(|byte| u8::try_from(byte).unwrap_or(u8::MAX));
    Regex {
        tables: LexTables {
            byte_classes,
            class_count: 256,
            transitions: rows.into_iter().flatten().collect(),
            skips: vec![false; states * 256],
            accepts,
            ..LexTables::default()
        },
        branches: vec![RegexBranch {
            start: 0,
            begin,
            end,
        }],
    }
}

/// Where one regex predicate pattern sits relative to the compiler-free runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegexHorizon {
    /// Bounded literal and scalar-dot subset; exact for every subject.
    Exact,
    /// Bounded ASCII subset (classes, repetitions, groups, alternatives and
    /// scalar dots) without Unicode property classes.
    AsciiExact,
    /// ASCII subset that reads a Unicode property as its ASCII part: exact on
    /// ASCII subjects only.
    AsciiOnly,
    /// Only the full regex compiler decides it.
    CompilerOnly,
    /// No current fragment decides it.
    Undecidable,
}

impl RegexHorizon {
    /// Classify one predicate pattern under the active feature set.
    ///
    /// This is the route [`Regex::new`] takes. A class of `Exact`, `AsciiExact`
    /// or `AsciiOnly` that the compiler-free runtime refuses is the
    /// disqualifying false-decidable error.
    #[must_use]
    pub fn classify(pattern: &str) -> Self {
        if lower(pattern).is_some() {
            return Self::Exact;
        }
        match ascii::lower(pattern) {
            Some((_, false)) => Self::AsciiExact,
            Some((_, true)) => Self::AsciiOnly,
            None => {
                #[cfg(feature = "compiler")]
                if compile::compile(pattern).is_ok() {
                    return Self::CompilerOnly;
                }
                Self::Undecidable
            }
        }
    }

    /// What this class does not cover.
    #[must_use]
    pub const fn residue(self) -> &'static str {
        match self {
            Self::Exact => "bounded literal and scalar-dot subset",
            Self::AsciiExact => "bounded groups, classes and repetitions",
            Self::AsciiOnly => "Unicode properties read as ASCII; ASCII subjects only",
            Self::CompilerOnly => "requires the full regex compiler",
            Self::Undecidable => "no current fragment decides it",
        }
    }
}

// Bounded std-only regex subset for compiler-free query predicates. Covers
// literal substring search (a KMP prefix/failure DFA, so overlapping prefixes
// match in one left-to-right walk) and `^`-anchored concatenations of literals
// plus scalar `.` (explicit UTF-8 continuation states), each with an optional
// trailing `$`. `^`/`$` lower to text edges, matching the full compiler's
// default-flag parse; `.` matches one Unicode scalar except `\n`. Returns None
// for anything richer (classes, repetitions, alternation, assertions, escapes
// outside ASCII punctuation) or over budget, so the caller falls back to the
// full compiler or refuses explicitly. Never a literal, never match-all:
// unsupported syntax is always an error.
const QUERY_REGEX_MAX_SOURCE: usize = 1024;
const QUERY_REGEX_MAX_UNITS: usize = 64;
const QUERY_REGEX_MAX_STATES: usize = 512;

/// Whether `\` before `byte` spells the byte itself. The reference dialect
/// reads `\<` and `\>` as word-boundary assertions, not as `<` and `>`.
fn is_escaped_literal(byte: u8) -> bool {
    byte.is_ascii_punctuation() && !matches!(byte, b'<' | b'>')
}

#[derive(Clone, Copy)]
enum QueryItem {
    Byte(u8),
    Dot,
}

#[allow(clippy::too_many_lines)]
fn lower(pattern: &str) -> Option<Regex> {
    if pattern.len() > QUERY_REGEX_MAX_SOURCE {
        return None;
    }
    let bytes = pattern.as_bytes();
    let mut at = 0;
    let mut begin = Assertion::Any;
    if bytes.first() == Some(&b'^') {
        begin = Assertion::Text;
        at = 1;
    }
    let mut end = Assertion::Any;
    let mut items: Vec<QueryItem> = Vec::new();
    let mut units = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte == b'\\' {
            let escaped = *bytes.get(at + 1)?;
            if !is_escaped_literal(escaped) {
                return None;
            }
            units += 1;
            if units > QUERY_REGEX_MAX_UNITS {
                return None;
            }
            items.push(QueryItem::Byte(escaped));
            at += 2;
            continue;
        }
        if byte == b'$' {
            if at + 1 != bytes.len() {
                return None;
            }
            end = Assertion::Text;
            break;
        }
        match byte {
            b'^' | b'*' | b'+' | b'?' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'|' => {
                return None;
            }
            b'.' => {
                if begin != Assertion::Text {
                    return None;
                }
                units += 1;
                if units > QUERY_REGEX_MAX_UNITS {
                    return None;
                }
                items.push(QueryItem::Dot);
                at += 1;
            }
            _ => {
                // Literal scalar: keep every UTF-8 byte so multi-byte
                // literals stay scalar-aligned in the DFA.
                let scalar = pattern[at..].chars().next()?;
                units += 1;
                if units > QUERY_REGEX_MAX_UNITS {
                    return None;
                }
                let width = scalar.len_utf8();
                items.extend(pattern[at..at + width].bytes().map(QueryItem::Byte));
                at += width;
            }
        }
    }
    let accept = Accept {
        symbol: 1,
        precedence: 0,
        order: 0,
        from_string: false,
    };
    let (rows, accept_at) = if begin == Assertion::Any {
        // No `.` can appear here (refused above): pure literal bytes.
        let lit: Vec<u8> = items
            .iter()
            .map(|item| match item {
                QueryItem::Byte(byte) => Some(*byte),
                QueryItem::Dot => None,
            })
            .collect::<Option<_>>()?;
        // Prefix function over the literal bytes; row `from` falls back to
        // the row of its longest proper prefix, so overlapping prefixes
        // (e.g. "aba" in "aaba") match without rescanning.
        let mut pi = vec![0usize; lit.len()];
        for i in 1..lit.len() {
            let mut back = pi[i - 1];
            while back > 0 && lit[i] != lit[back] {
                back = pi[back - 1];
            }
            if lit[i] == lit[back] {
                back += 1;
            }
            pi[i] = back;
        }
        let mut rows = vec![[0u32; 256]; lit.len() + 1];
        if let Some(&first) = lit.first() {
            rows[0][first as usize] = 1;
        }
        for from in 1..=lit.len() {
            let fallback = rows[pi[from - 1]];
            for (byte, cell) in rows[from].iter_mut().enumerate() {
                let next = if from < lit.len() && byte == usize::from(lit[from]) {
                    u32::try_from(from).unwrap_or(u32::MAX - 1) + 1
                } else {
                    fallback[byte]
                };
                *cell = next;
            }
        }
        (rows, lit.len())
    } else {
        // Anchored concatenations never fall back: the first mismatch dies.
        let mut rows = vec![[DEAD; 256]];
        let mut state = 0u32;
        for item in items {
            state = match item {
                QueryItem::Byte(byte) => {
                    let next = fresh(&mut rows)?;
                    rows[state as usize][byte as usize] = next;
                    next
                }
                QueryItem::Dot => dot(&mut rows, state)?,
            };
        }
        (rows, state as usize)
    };
    let states = rows.len();
    let mut accepts = vec![None; states];
    accepts[accept_at] = Some(accept);
    Some(finish_regex(rows, accepts, begin, end))
}

// One more bounded DFA row; None refuses instead of growing without limit.
fn fresh(rows: &mut Vec<[u32; 256]>) -> Option<u32> {
    if rows.len() >= QUERY_REGEX_MAX_STATES {
        return None;
    }
    let id = u32::try_from(rows.len()).ok()?;
    rows.push([DEAD; 256]);
    Some(id)
}

// Scalar `.` (any scalar except `\n`) as explicit UTF-8 continuation states.
// The walker only ever sees valid UTF-8 runs, so these coarse
// continuation ranges accept exactly the well-formed sequences present;
// every other byte stays DEAD.
fn dot(rows: &mut Vec<[u32; 256]>, from: u32) -> Option<u32> {
    let after = fresh(rows)?;
    let two = fresh(rows)?;
    let (three0, three1) = (fresh(rows)?, fresh(rows)?);
    let (four0, four1, four2) = (fresh(rows)?, fresh(rows)?, fresh(rows)?);
    for (byte, cell) in rows[from as usize].iter_mut().enumerate() {
        let next = match u8::try_from(byte).unwrap_or(u8::MAX) {
            0x00..=0x09 | 0x0B..=0x7F => after,
            0xC2..=0xDF => two,
            0xE0..=0xEF => three0,
            0xF0..=0xF4 => four0,
            _ => DEAD,
        };
        if next != DEAD {
            *cell = next;
        }
    }
    let [
        two_row,
        three0_row,
        three1_row,
        four0_row,
        four1_row,
        four2_row,
    ] = rows
        .get_disjoint_mut([
            two as usize,
            three0 as usize,
            three1 as usize,
            four0 as usize,
            four1 as usize,
            four2 as usize,
        ])
        .ok()?;
    for byte in 0x80..=0xBFusize {
        two_row[byte] = after;
        three0_row[byte] = three1;
        three1_row[byte] = after;
        four0_row[byte] = four1;
        four1_row[byte] = four2;
        four2_row[byte] = after;
    }
    Some(after)
}

// Controlled validation checks at most one scalar between fuel charges.
fn valid_end(value: &[u8], mut at: usize, control: Option<&dyn Control>) -> Option<usize> {
    if control.is_none() {
        return Some(match std::str::from_utf8(&value[at..]) {
            Ok(_) => value.len(),
            Err(error) => at + error.valid_up_to(),
        });
    }
    while at < value.len() {
        let width = match value[at] {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        let end = at.saturating_add(width).min(value.len());
        if !charge(control, u32::try_from(at).unwrap_or(u32::MAX), end - at) {
            return None;
        }
        if std::str::from_utf8(&value[at..end]).is_err() {
            break;
        }
        at = end;
    }
    Some(at)
}
