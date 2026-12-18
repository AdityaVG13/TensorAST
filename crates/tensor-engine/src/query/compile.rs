//! The query grammar is deliberately separate from tree traversal.
use super::structure::{self, Graph};
use super::types::{
    CaptureQuantifier, Expr, Operand, Pattern, Plan, Query, QueryError, QueryErrorKind,
    QueryPredicate, QueryPredicateArg, QueryProperty, Selector, Sequence, Step, TextPredicate,
};
use crate::language::{FieldId, Language, SymbolId};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Open,
    Close,
    Left,
    Right,
    String,
    Name,
    Capture,
    Predicate,
    Negated,
    Colon,
    Dot,
    Plus,
    Star,
    Question,
    Slash,
}
#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    text: String,
    at: usize,
}
struct Parser<'a> {
    language: &'a Language,
    graph: Graph<'a>,
    source: &'a str,
    regex: &'a mut dyn FnMut(&str) -> Result<super::text::Regex, String>,
    tokens: Vec<Token>,
    next: usize,
    names: Vec<Box<str>>,
    predicates: Vec<QueryPredicate>,
}

/// Source budget for every query source, compiled directly or from a prepared
/// file: the parser below recurses once per nesting level.
const MAX_SOURCE: usize = 1024 * 1024;
const MAX_DEPTH: usize = 128;

pub(super) fn compile(language: &Language, source: &str) -> Result<Query, QueryError> {
    let mut remaining = super::codec::MAX_CELLS;
    compile_with(language, source, &mut |pattern| {
        let regex = super::text::Regex::new(pattern)?;
        remaining = remaining
            .checked_sub(regex.tables.transitions.len())
            .ok_or("aggregate query regex cell budget exceeded")?;
        Ok(regex)
    })
}

pub(super) fn compile_with(
    language: &Language,
    source: &str,
    regex: &mut dyn FnMut(&str) -> Result<super::text::Regex, String>,
) -> Result<Query, QueryError> {
    if source.len() > MAX_SOURCE {
        return Err(located(
            source,
            MAX_SOURCE,
            QueryErrorKind::Syntax,
            "query source byte budget exceeded",
        ));
    }
    let tokens = tokenize(source)?;
    let mut depth = 0_usize;
    for token in &tokens {
        match token.kind {
            Kind::Open | Kind::Left => depth += 1,
            Kind::Close | Kind::Right => depth = depth.saturating_sub(1),
            _ => continue,
        }
        if depth > MAX_DEPTH {
            return Err(located(
                source,
                token.at,
                QueryErrorKind::Syntax,
                "query source nesting budget exceeded",
            ));
        }
    }
    let mut parser = Parser {
        language,
        graph: Graph::new(language),
        source,
        regex,
        tokens,
        next: 0,
        names: Vec::new(),
        predicates: Vec::new(),
    };
    let mut patterns = Vec::new();
    while parser.next < parser.tokens.len() {
        patterns.push(parser.pattern()?);
    }
    for pattern in &mut patterns {
        let counts = counts(&pattern.step);
        pattern.quantifiers = (0..parser.names.len())
            .map(|index| {
                u32::try_from(index)
                    .ok()
                    .and_then(|id| counts.get(&id).copied())
                    .map_or(CaptureQuantifier::Zero, |(min, max)| match (min, max) {
                        (_, 0) => CaptureQuantifier::Zero,
                        (0, 1) => CaptureQuantifier::ZeroOrOne,
                        (0, _) => CaptureQuantifier::ZeroOrMore,
                        (1, 1) => CaptureQuantifier::One,
                        _ => CaptureQuantifier::OneOrMore,
                    })
            })
            .collect();
    }
    Ok(Query {
        #[cfg(feature = "compiler")]
        source: source.into(),
        #[cfg(feature = "compiler")]
        grammar_digest: language.grammar_digest,
        disabled_captures: vec![false; parser.names.len()],
        capture_names: parser.names,
        patterns,
        kinds: language
            .symbols
            .iter()
            .map(|s| (s.name.clone(), s.named))
            .collect(),
        canon: parser.graph.canonical_symbols().to_vec(),
    })
}

/// A pattern's guarantee facts stop at its own source extent. Inside the query
/// text the frozen rows (`corpora/engine-query-v1/guarantee.tsv`) are exactly
/// the owning pattern's own facts, and its last pattern stays definite through
/// the final byte, so the bound is `bytes.end + 1` exclusive. The reference's
/// answer past the query text is unobservable (`--metadata` enumerates
/// `0..=len`); stopping at the extent is our own invariant, kept so a terminal
/// definite step cannot claim every later byte.
fn within_extent(steps: &mut Vec<Range<usize>>, bytes: &Range<usize>) {
    let end = bytes.end.saturating_add(1);
    for range in steps.iter_mut() {
        range.start = range.start.max(bytes.start);
        range.end = range.end.min(end);
    }
    steps.retain(|range| range.start < range.end);
}

/// Splice transparent sibling groups into their surrounding sequence so the
/// shared finite pool schedules one flat fixed sibling list. A group is
/// transparent only when it adds no matching state of its own: single-pass,
/// uncaptured, unfielded, unanchored, with a nonempty anchor-free body of
/// fixed siblings. Quantified, captured, anchored, or fielded wrappers,
/// empty or anchor-tailed bodies, alternations, and repetitions keep their
/// boundaries, as do the capture-stream group shapes.
fn normalize_step(step: &mut Step) {
    match &mut step.expr {
        Expr::Node(_, sequence, _) | Expr::Group(sequence) => normalize_sequence(sequence),
        Expr::Alternation(alternatives) => {
            for alternative in alternatives {
                normalize_step(alternative);
            }
        }
    }
}

fn normalize_sequence(sequence: &mut Sequence) {
    for step in &mut sequence.steps {
        normalize_step(step);
    }
    let mut index = 0;
    while index < sequence.steps.len() {
        if !transparent_sibling(&sequence.steps[index]) {
            index += 1;
            continue;
        }
        let Expr::Group(body) = std::mem::replace(
            &mut sequence.steps[index].expr,
            Expr::Group(Sequence::default()),
        ) else {
            unreachable!("transparent sibling holds a group");
        };
        let width = body.steps.len();
        sequence.steps.splice(index..=index, body.steps);
        index += width;
    }
}

fn transparent_sibling(step: &Step) -> bool {
    if !matches!(step.quant, CaptureQuantifier::One)
        || !step.captures.is_empty()
        || step.field.is_some()
        || step.anchor
    {
        return false;
    }
    let Expr::Group(body) = &step.expr else {
        return false;
    };
    !body.steps.is_empty() && !body.trailing_anchor && body.steps.iter().all(fixed_sibling)
}

fn fixed_sibling(step: &Step) -> bool {
    if !matches!(step.quant, CaptureQuantifier::One) {
        return false;
    }
    match &step.expr {
        Expr::Node(_, sequence, _) => sequence.steps.iter().all(fixed_sibling),
        Expr::Group(_) | Expr::Alternation(_) => false,
    }
}

fn located(source: &str, at: usize, kind: QueryErrorKind, message: &str) -> QueryError {
    let at = at.min(source.len());
    let prefix = &source.as_bytes()[..at];
    QueryError {
        kind,
        offset: at,
        row: prefix.iter().fold(0, |acc, &b| acc + usize::from(b == b'\n')),
        column: prefix
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(at, |i| at - i - 1),
        message: message.into(),
    }
}

fn error(source: &str, at: usize, kind: QueryErrorKind, detail: &str) -> QueryError {
    let mut error = located(source, at, kind, "");
    error.message = match kind {
        QueryErrorKind::NodeType | QueryErrorKind::Field | QueryErrorKind::Capture => {
            let name = source
                .get(error.offset..)
                .unwrap_or_default()
                .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
                .next()
                .unwrap_or_default();
            format!("{name:?}")
        }
        QueryErrorKind::Structure | QueryErrorKind::Syntax => {
            let line = source[error.offset - error.column..].lines().next();
            line.map_or_else(
                || "Unexpected EOF".into(),
                |line| format!("{line}\n{:width$}^", "", width = error.column),
            )
        }
        QueryErrorKind::Language | QueryErrorKind::Predicate => detail.into(),
    };
    error
}

fn predicate_error(source: &str, start: usize, message: &str) -> QueryError {
    // Binding-level predicate errors retain the pattern's row but report zero
    // offset/column, unlike C-level syntax, kind, field and structure errors.
    let mut error = error(source, start, QueryErrorKind::Predicate, message);
    error.offset = 0;
    error.column = 0;
    error
}

fn scan_string(source: &str, bytes: &[u8], start: usize) -> Result<(Token, usize), QueryError> {
    let mut i = start + 1;
    let mut text = Vec::new();
    while i < bytes.len() && bytes[i] != b'"' {
        if bytes[i] == b'\\' {
            i += 1;
            if i == bytes.len() {
                break;
            }
            text.push(match bytes[i] {
                b'n' => b'\n',
                b'r' => b'\r',
                b't' => b'\t',
                b'0' => 0,
                b => b,
            });
        } else {
            text.push(bytes[i]);
        }
        i += 1;
    }
    if i == bytes.len() {
        return Err(error(
            source,
            start,
            QueryErrorKind::Syntax,
            "unterminated string",
        ));
    }
    Ok((
        Token {
            kind: Kind::String,
            text: String::from_utf8_lossy(&text).into_owned(),
            at: start,
        },
        i + 1,
    ))
}

fn scan_sigil(
    source: &str,
    bytes: &[u8],
    start: usize,
    lead: u8,
) -> Result<(Token, usize), QueryError> {
    let kind = match lead {
        b'@' => Kind::Capture,
        b'#' => Kind::Predicate,
        _ => Kind::Negated,
    };
    let mut i = start + 1;
    let begin = i;
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !b"()[];:\"@#".contains(&bytes[i])
        && (kind == Kind::Predicate || !b"?*+!".contains(&bytes[i]))
    {
        i += 1;
    }
    if begin == i {
        return Err(error(source, i, QueryErrorKind::Syntax, "expected a name"));
    }
    Ok((
        Token {
            kind,
            text: source[begin..i].into(),
            at: start,
        },
        i,
    ))
}

fn tokenize(source: &str) -> Result<Vec<Token>, QueryError> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let at = i;
        // Legacy predicate spelling: `(.match? @c "re")` is `(#match? ...)`
        let legacy_predicate = bytes[i] == b'.'
            && out.last().is_some_and(|t: &Token| t.kind == Kind::Open)
            && bytes.get(i + 1).is_some_and(u8::is_ascii_alphabetic);
        let lead = if legacy_predicate { b'#' } else { bytes[i] };
        let kind = match lead {
            b if b.is_ascii_whitespace() => {
                i += 1;
                continue;
            }
            b';' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            b'(' => Kind::Open,
            b')' => Kind::Close,
            b'[' => Kind::Left,
            b']' => Kind::Right,
            b':' => Kind::Colon,
            b'.' => Kind::Dot,
            b'+' => Kind::Plus,
            b'*' => Kind::Star,
            b'?' => Kind::Question,
            b'/' => Kind::Slash,
            b'"' => {
                let (token, next) = scan_string(source, bytes, at)?;
                out.push(token);
                i = next;
                continue;
            }
            b'@' | b'#' | b'!' => {
                let (token, next) = scan_sigil(source, bytes, at, lead)?;
                out.push(token);
                i = next;
                continue;
            }
            _ => {
                // Dots continue a name; a leading dot remains a sibling anchor.
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !b"()[];:\"@#!?*+/".contains(&bytes[i])
                {
                    i += 1;
                }
                if at == i {
                    return Err(error(
                        source,
                        at,
                        QueryErrorKind::Syntax,
                        "unexpected character",
                    ));
                }
                out.push(Token {
                    kind: Kind::Name,
                    text: source[at..i].into(),
                    at,
                });
                continue;
            }
        };
        i += 1;
        out.push(Token {
            kind,
            text: source[at..i].into(),
            at,
        });
    }
    Ok(out)
}

impl Parser<'_> {
    fn pattern(&mut self) -> Result<Pattern, QueryError> {
        let start = self.at();
        let start_token = self.next;
        let directive = self.is(Kind::Open)
            && self.tokens.get(self.next + 1).is_some_and(|token| token.kind == Kind::Predicate);
        let (step, mut definite_steps) = if directive {
            self.predicate()?;
            (Step {
                expr: Expr::Group(Sequence::default()),
                captures: Vec::new(),
                quant: CaptureQuantifier::One,
                field: None,
                anchor: false,
                offset: start,
            }, std::iter::once(start..usize::MAX).collect())
        } else {
            let mut step = self.step()?;
            self.structure(&step)?;
            let predicate_offsets: Vec<_> = self.tokens[start_token..self.next]
                .windows(2)
                .filter(|pair| pair[0].kind == Kind::Open && pair[1].kind == Kind::Predicate)
                .map(|pair| pair[0].at)
                .collect();
            let ranges = structure::definite_steps(&mut self.graph, &step, &self.predicates, &predicate_offsets);
            normalize_step(&mut step);
            (step, ranges)
        };
        let bytes = start..self.at();
        within_extent(&mut definite_steps, &bytes);
        let mut pattern = Pattern {
            step,
            bytes,
            predicates: std::mem::take(&mut self.predicates),
            text: Vec::new(),
            general: Vec::new(),
            settings: Vec::new(),
            properties: Vec::new(),
            quantifiers: Vec::new(),
            regexes: Vec::new(),
            disabled: false,
            directive,
            rooted: !directive,
            non_local: false,
            definite_steps,
            exposure: Plan::default(),
        };
        self.classify(&mut pattern)?;
        if !directive {
            pattern.non_local = self.graph.non_local(&pattern.step);
            pattern.exposure = structure::plan(&mut self.graph, &pattern.step, !pattern.predicates.is_empty());
        }
        Ok(pattern)
    }

    fn at(&self) -> usize {
        self.tokens
            .get(self.next)
            .map_or(self.source.len(), |t| t.at)
    }
    fn is(&self, kind: Kind) -> bool {
        self.tokens.get(self.next).is_some_and(|t| t.kind == kind)
    }
    fn take(&mut self) -> Result<Token, QueryError> {
        let token = self
            .tokens
            .get(self.next)
            .cloned()
            .ok_or_else(|| self.err(QueryErrorKind::Syntax, "unexpected end of query"))?;
        self.next += 1;
        Ok(token)
    }
    fn err(&self, kind: QueryErrorKind, message: &str) -> QueryError {
        error(self.source, self.at(), kind, message)
    }
    fn symbol(&self, token: &Token, named: bool) -> Result<SymbolId, QueryError> {
        self.language
            .id_for_kind(&token.text, named)
            .ok_or_else(|| {
                error(
                    self.source,
                    token.at + usize::from(token.kind == Kind::String),
                    QueryErrorKind::NodeType,
                    &format!("Invalid node type {:?}", token.text),
                )
            })
    }
    fn field(&self, token: &Token) -> Result<FieldId, QueryError> {
        self.language.field_id(&token.text).ok_or_else(|| {
            error(
                self.source,
                token.at + usize::from(token.kind == Kind::Negated),
                QueryErrorKind::Field,
                &format!("Invalid field name {:?}", token.text),
            )
        })
    }
    fn kind_selector(
        &mut self,
        name: &Token,
        offset: usize,
        missing: bool,
    ) -> Result<Selector, QueryError> {
        let named = name.kind == Kind::Name;
        let wildcard = !missing && named && name.text == "_";
        let id = if wildcard {
            None
        } else {
            Some(self.symbol(name, named)?)
        };
        let supertype = id.filter(|&id| self.language.is_supertype(id));
        let kind = if self.is(Kind::Slash) {
            let attached = if named {
                self.at() == name.at + name.text.len()
            } else {
                self.source.as_bytes().get(self.at().wrapping_sub(1)) == Some(&b'"')
            };
            if !attached {
                return Err(self.err(QueryErrorKind::Syntax, "detached subtype selector"));
            }
            let parent = supertype.ok_or_else(|| {
                error(
                    self.source,
                    offset,
                    QueryErrorKind::Structure,
                    "not a supertype",
                )
            })?;
            let at = self.take()?.at + 1;
            if self.at() != at || !(self.is(Kind::Name) || self.is(Kind::String)) {
                return Err(error(
                    self.source,
                    at,
                    QueryErrorKind::Syntax,
                    "expected a subtype",
                ));
            }
            let sub = self.take()?;
            let child = self
                .language
                .id_for_kind(&sub.text, sub.kind == Kind::Name)
                .ok_or_else(|| {
                    error(self.source, at, QueryErrorKind::NodeType, "unknown subtype")
                })?;
            if self.language.has_subtype_table()
                && !self
                    .language
                    .subtypes_for_supertype(parent)
                    .contains(&child)
            {
                return Err(error(
                    self.source,
                    offset,
                    QueryErrorKind::Structure,
                    "not a declared subtype",
                ));
            }
            Some(child)
        } else {
            id.filter(|_| supertype.is_none())
        };
        Ok(if missing {
            Selector::Missing { kind, supertype }
        } else if let Some(id) = supertype {
            Selector::Super(id, kind)
        } else if let Some(id) = kind {
            Selector::Symbol(id)
        } else {
            Selector::Named
        })
    }

    fn parse_alternation(&mut self) -> Result<Expr, QueryError> {
        let mut alternatives = Vec::new();
        while !self.is(Kind::Right) {
            if self.next == self.tokens.len() {
                return Err(self.err(QueryErrorKind::Syntax, "unclosed alternation"));
            }
            // A predicate member applies to the whole pattern, as in a group.
            if self.is(Kind::Open)
                && self
                    .tokens
                    .get(self.next + 1)
                    .is_some_and(|t| t.kind == Kind::Predicate)
            {
                self.predicate()?;
                continue;
            }
            alternatives.push(self.step()?);
        }
        if alternatives.is_empty() {
            return Err(self.err(QueryErrorKind::Syntax, "empty alternation"));
        }
        self.next += 1;
        Ok(Expr::Alternation(alternatives))
    }

    fn parse_parenthesized(&mut self, offset: usize) -> Result<Expr, QueryError> {
        if self.is(Kind::Name) {
            let name = self.take()?;
            let selector = if name.text == "MISSING" {
                if self.is(Kind::Name) || self.is(Kind::String) {
                    let name = self.take()?;
                    self.kind_selector(&name, offset, true)?
                } else {
                    Selector::Missing {
                        kind: None,
                        supertype: None,
                    }
                }
            } else {
                self.kind_selector(&name, offset, false)?
            };
            let (sequence, negated) = self.sequence(true)?;
            return Ok(Expr::Node(selector, sequence, negated));
        }
        let (sequence, _) = self.sequence(false)?;
        if sequence.steps.is_empty() {
            return Err(error(
                self.source,
                offset + 1,
                QueryErrorKind::Syntax,
                "empty group",
            ));
        }
        Ok(Expr::Group(sequence))
    }

    fn step(&mut self) -> Result<Step, QueryError> {
        // A field prefix may lead any pattern: node children, group members and
        // alternatives alike (reference highlights packs use `[alias: (name)]`
        // and `(a) [ ... ] field: (_)` inside groups). Loop iteratively so
        // chained `field:` prefixes cannot bypass `MAX_DEPTH` and overflow the
        // stack while preserving outermost `(offset, field)` precedence.
        let mut outer_field: Option<(usize, FieldId)> = None;
        while self.is(Kind::Name)
            && self
                .tokens
                .get(self.next + 1)
                .is_some_and(|t| t.kind == Kind::Colon)
        {
            let offset = self.at();
            let token = self.take()?;
            let field = self.field(&token)?;
            self.next += 1;
            outer_field.get_or_insert((offset, field));
        }
        let token = self.take()?;
        let offset = token.at;
        let expr = match token.kind {
            Kind::Name if token.text == "_" => {
                Expr::Node(Selector::Any, Sequence::default(), Vec::new())
            }
            Kind::String => Expr::Node(
                Selector::Symbol(self.symbol(&token, false)?),
                Sequence::default(),
                Vec::new(),
            ),
            Kind::Left => self.parse_alternation()?,
            Kind::Open => self.parse_parenthesized(offset)?,
            _ => {
                return Err(error(
                    self.source,
                    offset,
                    QueryErrorKind::Syntax,
                    "expected a node, group, or alternation",
                ));
            }
        };
        let mut step = Step {
            expr,
            captures: Vec::new(),
            quant: CaptureQuantifier::One,
            field: None,
            anchor: false,
            offset,
        };
        loop {
            if self.is(Kind::Capture) {
                let capture = self.take()?;
                let index = self
                    .names
                    .iter()
                    .position(|n| **n == capture.text)
                    .unwrap_or_else(|| {
                        self.names.push(capture.text.into_boxed_str());
                        self.names.len() - 1
                    });
                step.captures.push(
                    u32::try_from(index)
                        .map_err(|_| self.err(QueryErrorKind::Syntax, "too many captures"))?,
                );
            } else if self.is(Kind::Question) || self.is(Kind::Star) || self.is(Kind::Plus) {
                let operator = self.take()?.kind;
                let optional = matches!(
                    step.quant,
                    CaptureQuantifier::ZeroOrOne | CaptureQuantifier::ZeroOrMore
                ) || matches!(operator, Kind::Question | Kind::Star);
                let many = matches!(
                    step.quant,
                    CaptureQuantifier::OneOrMore | CaptureQuantifier::ZeroOrMore
                ) || matches!(operator, Kind::Plus | Kind::Star);
                step.quant = match (optional, many) {
                    (true, true) => CaptureQuantifier::ZeroOrMore,
                    (true, false) => CaptureQuantifier::ZeroOrOne,
                    (false, true) => CaptureQuantifier::OneOrMore,
                    (false, false) => CaptureQuantifier::One,
                };
            } else {
                break;
            }
        }
        if let Some((offset, field)) = outer_field {
            step.offset = offset;
            step.field = Some(field);
        }
        Ok(step)
    }
    fn sequence(&mut self, fields: bool) -> Result<(Sequence, Vec<FieldId>), QueryError> {
        let mut sequence = Sequence::default();
        let mut negated = Vec::new();
        let mut anchor = false;
        while !self.is(Kind::Close) {
            if self.next == self.tokens.len() {
                return Err(self.err(QueryErrorKind::Syntax, "unclosed pattern"));
            }
            if self.is(Kind::Dot) {
                if anchor {
                    return Err(self.err(QueryErrorKind::Syntax, "consecutive anchors"));
                }
                self.next += 1;
                anchor = true;
                continue;
            }
            if fields && self.is(Kind::Negated) {
                let token = self.take()?;
                negated.push(self.field(&token)?);
                continue;
            }
            if self.is(Kind::Open)
                && self
                    .tokens
                    .get(self.next + 1)
                    .is_some_and(|t| t.kind == Kind::Predicate)
            {
                self.predicate()?;
                continue;
            }
            let mut step = self.step()?;
            step.anchor = anchor;
            anchor = false;
            sequence.steps.push(step);
        }
        if anchor && sequence.steps.is_empty() {
            return Err(self.err(QueryErrorKind::Syntax, "anchor without a child"));
        }
        self.next += 1;
        sequence.trailing_anchor = anchor;
        Ok((sequence, negated))
    }
    fn predicate(&mut self) -> Result<(), QueryError> {
        self.next += 1;
        let token = self.take()?;
        // Every reference predicate or directive name ends in `?` or `!`; any
        // other name is a syntax error reported just past the name, before its
        // arguments are examined (`#eq`, `#x`, `#` are rejected, `#foo?`,
        // `#foo!` and `#a/b?` are caller-owned predicates).
        if !token.text.ends_with('?') && !token.text.ends_with('!') {
            return Err(error(
                self.source,
                token.at + 1 + token.text.len(),
                QueryErrorKind::Syntax,
                "invalid predicate name",
            ));
        }
        let operator = token.text.into_boxed_str();
        let mut args = Vec::new();
        while !self.is(Kind::Close) {
            let token = self.take()?;
            match token.kind {
                Kind::Capture => {
                    let index = self
                        .names
                        .iter()
                        .position(|n| **n == token.text)
                        .ok_or_else(|| {
                            error(
                                self.source,
                                token.at + 1,
                                QueryErrorKind::Capture,
                                "unknown capture",
                            )
                        })?;
                    args.push(QueryPredicateArg::Capture(
                        u32::try_from(index).unwrap_or(u32::MAX),
                    ));
                }
                Kind::String | Kind::Name => {
                    args.push(QueryPredicateArg::String(token.text.into_boxed_str()));
                }
                _ => {
                    return Err(error(
                        self.source,
                        token.at,
                        QueryErrorKind::Syntax,
                        "invalid predicate argument",
                    ));
                }
            }
        }
        self.next += 1;
        self.predicates.push(QueryPredicate {
            operator,
            args: args.into_boxed_slice(),
        });
        Ok(())
    }
    fn classify(&mut self, pattern: &mut Pattern) -> Result<(), QueryError> {
        pattern.regexes = vec![None; pattern.predicates.len()];
        for index in 0..pattern.predicates.len() {
            let text = self.classify_predicate(pattern, index)?;
            pattern.text.push(text);
        }
        Ok(())
    }

    fn classify_predicate(
        &mut self,
        pattern: &mut Pattern,
        index: usize,
    ) -> Result<TextPredicate, QueryError> {
        use QueryPredicateArg::{Capture, String as Text};
        let predicate = &pattern.predicates[index];
        let bad = || {
            predicate_error(
                self.source,
                pattern.bytes.start,
                "invalid standard predicate arguments",
            )
        };
        let operator = &*predicate.operator;
        let any = operator.starts_with("any-");
        let negate = operator.starts_with("not-") || operator == "any-not-eq?";
        let first = match predicate.args.first() {
            Some(Capture(id)) => Some(*id),
            _ => None,
        };
        let opaque = first.map_or(TextPredicate::Vacuous, |capture| TextPredicate::Opaque {
            capture,
        });
        match operator {
            "eq?" | "not-eq?" | "any-eq?" | "any-not-eq?" => {
                let (Some(capture), [_, rhs]) = (first, &*predicate.args) else {
                    return Err(bad());
                };
                let rhs = match rhs {
                    Capture(id) => Operand::Capture(*id),
                    Text(text) => Operand::Text(text.clone()),
                };
                Ok(if any && matches!(rhs, Operand::Text(_)) {
                    TextPredicate::Vacuous
                } else {
                    TextPredicate::Eq {
                        capture,
                        rhs,
                        negate,
                        any,
                    }
                })
            }
            "match?" | "not-match?" | "any-match?" | "any-not-match?" => {
                let [Capture(capture), Text(regex)] = &*predicate.args else {
                    return Err(bad());
                };
                pattern.regexes[index] = Some((self.regex)(regex).map_err(|detail| {
                    predicate_error(self.source, pattern.bytes.start, &detail)
                })?);
                Ok(if any {
                    TextPredicate::Vacuous
                } else {
                    TextPredicate::Match {
                        capture: *capture,
                        negate,
                    }
                })
            }
            "any-of?" | "not-any-of?" => {
                let Some(capture) = first else {
                    return Err(bad());
                };
                let values = predicate.args[1..]
                    .iter()
                    .map(|arg| match arg {
                        Text(text) => Ok(text.clone()),
                        Capture(_) => Err(bad()),
                    })
                    .collect::<Result<_, _>>()?;
                Ok(TextPredicate::AnyOf {
                    capture,
                    values,
                    negate,
                })
            }
            "set!" | "is?" | "is-not?" => {
                classify_property_predicate(
                    operator,
                    &predicate.args,
                    &mut pattern.settings,
                    &mut pattern.properties,
                    pattern.bytes.start,
                    self.source,
                )?;
                Ok(opaque)
            }
            _ => {
                pattern.general.push(predicate.clone());
                Ok(opaque)
            }
        }
    }
    fn structure(&mut self, step: &Step) -> Result<(), QueryError> {
        match &step.expr {
            Expr::Node(selector, sequence, _) => {
                if let Selector::Symbol(parent) = selector
                    && *parent != crate::language::ERROR
                    && let Some(offset) =
                        self.graph.invalid_prefix(*parent, &sequence.steps)
                {
                    return Err(error(
                        self.source,
                        offset,
                        QueryErrorKind::Structure,
                        "impossible child constraint",
                    ));
                }
                for child in &sequence.steps {
                    self.structure(child)?;
                }
            }
            Expr::Alternation(steps) => {
                for child in steps {
                    self.structure(child)?;
                }
            }
            Expr::Group(sequence) => {
                for child in &sequence.steps {
                    self.structure(child)?;
                }
            }
        }
        Ok(())
    }
}
fn counts(step: &Step) -> std::collections::BTreeMap<u32, (u32, u32)> {
    let mut out: std::collections::BTreeMap<u32, (u32, u32)> = std::collections::BTreeMap::new();
    let nested: Vec<&Step> = match &step.expr {
        Expr::Node(_, seq, _) | Expr::Group(seq) => seq.steps.iter().collect(),
        Expr::Alternation(alts) => alts.iter().collect(),
    };
    let alt = matches!(step.expr, Expr::Alternation(_));
    for (i, nested) in nested.iter().enumerate() {
        let child = counts(nested);
        if alt && i > 0 {
            for (id, slot) in &mut out {
                if let Some(&(min, max)) = child.get(id) {
                    *slot = (slot.0.min(min), slot.1.max(max));
                } else {
                    slot.0 = 0;
                }
            }
            for (id, (_, max)) in child {
                out.entry(id).or_insert((0, max));
            }
        } else {
            for (id, (min, max)) in child {
                let slot = out.entry(id).or_insert((0, 0));
                *slot = (slot.0.saturating_add(min), slot.1.saturating_add(max));
            }
        }
    }
    for &id in &step.captures {
        let slot = out.entry(id).or_insert((0, 0));
        slot.0 = slot.0.saturating_add(1);
        slot.1 = slot.1.saturating_add(1);
    }
    for (min, max) in out.values_mut() {
        match step.quant {
            CaptureQuantifier::ZeroOrOne => *min = 0,
            CaptureQuantifier::ZeroOrMore => {
                *min = 0;
                if *max > 0 {
                    *max = u32::MAX;
                }
            }
            CaptureQuantifier::OneOrMore if *max > 0 => {
                *max = u32::MAX;
            }
            _ => {}
        }
    }
    out
}

fn classify_property_predicate(
    operator: &str,
    args: &[QueryPredicateArg],
    settings: &mut Vec<QueryProperty>,
    properties: &mut Vec<(QueryProperty, bool)>,
    err_pos: usize,
    source: &str,
) -> Result<(), QueryError> {
    let mut capture_id = None;
    let mut strings = Vec::new();
    for arg in args {
        match arg {
            QueryPredicateArg::Capture(id) if capture_id.is_none() => {
                capture_id = Some(*id as usize);
            }
            QueryPredicateArg::String(s) => strings.push(s.clone()),
            QueryPredicateArg::Capture(_) => {
                return Err(predicate_error(
                    source,
                    err_pos,
                    "invalid standard predicate arguments",
                ));
            }
        }
    }
    if strings.is_empty() || strings.len() > 2 {
        return Err(predicate_error(
            source,
            err_pos,
            "invalid standard predicate arguments",
        ));
    }
    let property = QueryProperty {
        key: strings[0].clone(),
        value: strings.get(1).cloned(),
        capture_id,
    };
    if operator == "set!" {
        settings.push(property);
    } else {
        properties.push((property, operator == "is?"));
    }
    Ok(())
}
