//! One shift/reduce driver, with no competing stacks or speculative trees.

mod actions;
mod builder;
pub mod deferred;
pub(crate) mod encoding;
mod error;
pub(crate) mod facts;
mod frames;
mod input;
mod parser;
mod provenance;
pub(crate) mod recovery;
pub(crate) use facts::Shapes;
pub mod reuse;

use builder::{Builder, Edge, NONE};
use encoding::{SourceMap, ensure, refusal};
use frames::{StackOps, Stepped};
use input::{Input, permit};
use std::sync::Arc;

pub use encoding::{Decode, Endian};
pub use parser::{Logger, Parser};
pub use recovery::{LawId, RecoveryEvent, RecoveryTrace};
#[cfg(feature = "shadow_audit")]
pub use recovery::{ShadowMismatch, ShadowMode, ShadowReport, parse_with_shadow};

use crate::control::{Control, Invocation, Phase, Refusal, RefusalKind};
use crate::language::{ChildInfo, END, Language};
use crate::table::{Action, StateId};
use crate::tree::{Range, Tree};

#[derive(Clone, Copy)]
struct Entry {
    state: StateId,
    public_state: crate::states::PublicState,
    node: u32,
    extra: bool,
}

impl Entry {
    fn has_error(self, builder: &Builder) -> bool {
        if self.node == NONE {
            return false;
        }
        let node = builder.node(self.node);
        node.symbol == crate::language::ERROR
            || node.flags & (crate::tree::FLAG_HAS_ERROR | crate::tree::FLAG_MISSING) != 0
    }

    fn base(language: &Language, state: StateId) -> Self {
        Self {
            state,
            public_state: language.public_states.origin(state),
            node: NONE,
            extra: false,
        }
    }

    /// A nonterminal extra's entry state is not a grammar state callers
    /// observe: until the extra leaves, the host's public state continues.
    fn extra_entry(stack: &[Entry], state: StateId) -> Self {
        Self {
            state,
            public_state: provenance::current(stack),
            node: NONE,
            extra: false,
        }
    }
}

/// The driver's stack: every step builds tree nodes.
struct Building<'a> {
    language: &'a Language,
    builder: &'a mut Builder,
    stack: &'a mut Vec<Entry>,
    frames: &'a mut Vec<usize>,
    pos: u32,
    lookahead_origin: crate::states::PublicState,
    control: Option<&'a dyn Control>,
}

#[derive(Clone, Copy)]
struct CoreAction {
    state: StateId,
    observed: provenance::ObservedToken,
    action: Action,
    contextual_end: Option<(
        crate::parse::deferred::ProbeCursor,
        StateId,
        crate::language::SymbolId,
    )>,
}

impl StackOps for Building<'_> {
    type Token = provenance::ObservedToken;
    type Root = u32;
    fn frames(&mut self) -> &mut Vec<usize> {
        self.frames
    }
    fn depth(&self) -> usize {
        self.stack.len()
    }
    fn enter(&mut self, target: StateId) {
        let entry = Entry::extra_entry(self.stack, target);
        self.stack.push(entry);
    }
    fn shift(&mut self, state: StateId, target: StateId, extra: bool, lookahead: Self::Token) {
        let token = lookahead.token;
        let node = self
            .builder
            .leaf(token.symbol, token.start, token.end, extra);
        self.builder.states(node, state, target);
        let public_state = provenance::shift(
            self.language,
            self.builder,
            node,
            lookahead,
            provenance::current(self.stack),
        );
        self.stack.push(Entry {
            state: target,
            public_state,
            node,
            extra,
        });
    }
    fn reduce(&mut self, action: Action) -> Stepped<u32> {
        if reduce(
            self.language,
            self.builder,
            self.stack,
            self.frames,
            self.pos,
            provenance::Reduction::observed(action, self.lookahead_origin),
            self.control,
        ) {
            Stepped::Reduced
        } else {
            Stepped::Stuck
        }
    }
    fn root(&mut self, base: usize) -> Result<u32, Stepped<u32>> {
        let mut root = None;
        for entry in &self.stack[base + 1..] {
            if !permit(self.control, Phase::Recognize, self.pos, 1) {
                return Err(Stepped::Refused);
            }
            if !entry.extra && root.replace(entry.node).is_some() {
                return Err(Stepped::Stuck);
            }
        }
        root.ok_or(Stepped::Stuck)
    }
    fn leave(&mut self, base: usize) -> Stepped<u32> {
        let caller = self.stack[base - 1].state;
        let public_caller = self.stack[base - 1].public_state;
        if !permit(
            self.control,
            Phase::Recognize,
            self.pos,
            self.stack.len() - base,
        ) {
            return Stepped::Refused;
        }
        self.stack.remove(base);
        for entry in &mut self.stack[base..] {
            if !permit(self.control, Phase::Recognize, self.pos, 1) {
                return Stepped::Refused;
            }
            self.builder.mark_extra(entry.node);
            entry.extra = true;
            entry.state = caller;
            entry.public_state = public_caller;
        }
        Stepped::Left
    }
}

/// Whether `token` reads on past `pos` with something other than trivia.
fn resumable(source: &[u8], token: crate::lexer::Token, pos: u32) -> bool {
    token.symbol != END
        && token.end > pos
        && source
            .get(token.start as usize..token.end as usize)
            .is_some_and(|bytes| {
                bytes
                    .iter()
                    .any(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            })
}

/// Pop to the shallowest ancestor whose state lexes at `pos`, wrapping the
/// entries left behind as one ERROR. `true` when the driver can continue.
///
/// The state at the dead position is not always the state that can resume: a
/// lexer reports nothing at all when its mode expects a token the input cannot
/// offer, while an enclosing mode reads the same bytes as ordinary text. The
/// reference pops (`recover_to_previous`) and re-lexes there. The base frame is
/// never a resume target: popping it would drop the completed prefix and leave
/// a root that starts mid-input.
fn pop_to_lexable(
    language: &Language,
    source: &[u8],
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    input: &mut Input<'_, '_, '_>,
    pos: u32,
) -> bool {
    let mut keep = None;
    for index in (2..stack.len()).rev() {
        if stack[index - 1].extra {
            continue;
        }
        if input
            .current(stack[index - 1].state, pos)
            .is_some_and(|token| resumable(source, token, pos))
        {
            keep = Some(index);
            break;
        }
        if !permit(input.control(), Phase::Recover, pos, 1) {
            return false;
        }
    }
    let Some(keep) = keep else {
        return false;
    };
    let state = stack[keep - 1].state;
    let nodes: Vec<(u32, bool)> = stack[keep..]
        .iter()
        .filter(|entry| !entry.extra)
        .map(|entry| (entry.node, false))
        .collect();
    stack.truncate(keep);
    if nodes.is_empty() {
        return true;
    }
    recovery::attach(language, builder, stack, state, nodes, input).is_some()
}

fn layout_eof_tail(language: &Language, source: &[u8], pos: u32) -> bool {
    language.scanner.has_dedent_eof()
        && source
            .get(pos as usize..)
            .unwrap_or(&[])
            .iter()
            .all(|&b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
}

fn leftover_error_eof(
    language: &Language,
    source: &[u8],
    pos: u32,
    builder: &Builder,
    stack: &[Entry],
) -> bool {
    layout_eof_tail(language, source, pos)
        && stack.iter().rev().any(|entry| {
            entry.node != NONE && builder.node(entry.node).symbol == crate::language::ERROR
        })
}

/// Error mode never halts before EOF (a halt is a bug, not a mechanism). When
/// bounded recovery has no plan for a REAL lookahead, that token is skipped
/// into the adjacent ERROR (consecutive skips coalesce in `recover::attach`)
/// and parsing resumes with the next token, so recovery is retried there and
/// the root spans the whole input. Oracle: moonbit `half_call`/`missing_brace`
/// roots cover 0..261 / 0..332 (we stopped at 123 / 108, the newline after the
/// failed token); swift `missing_paren` `source_file>[..., ERROR 94..183]`; log
/// `detect_error` / `skip_token` per token until `recover_eof`. The only early
/// halt is a lexer that reports end of input early (yaml `missing_bracket`:
/// `lexed_lookahead sym:end, size:0` at byte 24 of 36, `recover_eof`, root
/// ERROR 0..24): that is the driver's `None` lookahead, which still stops, as
/// do END and zero-width tokens.
fn skip_token(
    language: &Language,
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    input: &mut Input<'_, '_, '_>,
    pos: &mut u32,
    lookahead: provenance::ObservedToken,
) -> bool {
    let token = lookahead.token;
    if token.symbol == END
        || token.end <= token.start
        || token.end <= *pos
        || token.end > input.end_byte()
        || input.refused()
        || !input.charge(Phase::Recover, token.start, 1)
    {
        return false;
    }
    let Some(state) = stack.last().map(|entry| entry.state) else {
        return false;
    };
    let node = builder.leaf(token.symbol, token.start, token.end, false);
    builder.states(node, 0, 0);
    provenance::discard(language, builder, node, token.symbol, lookahead.origin);
    if recovery::attach(language, builder, stack, state, vec![(node, false)], input).is_none() {
        return false;
    }
    *pos = token.end;
    if input.peek() == Some(token) {
        input.consume();
    } else {
        input.reset();
    }
    true
}

pub(super) fn step_budget(language: &Language, bytes: usize) -> usize {
    let grammar = language
        .table
        .state_count()
        .saturating_add(language.productions.len());
    bytes
        .saturating_add(1)
        .saturating_mul(grammar.saturating_add(16).max(64))
}

/// Parse with one shift/reduce stack and bounded, tree-free error recovery.
#[must_use]
pub fn parse<'l>(language: &'l Language, source: &[u8]) -> Tree<'l> {
    let (Some(tree), _) = parse_reusing(language, source, &[], None, None) else {
        unreachable!("uncontrolled parse");
    };
    tree
}

/// Parse under one caller-owned permission, retaining the old tree as read-only input.
///
/// # Errors
///
/// Returns a [`Refusal`] when the invocation budget, deadline, cancellation, or range checks fail.
pub fn parse_with_control<'l>(
    language: &'l Language,
    source: &[u8],
    ranges: &[Range],
    old: Option<&Tree<'_>>,
    control: &Invocation<'_>,
) -> Result<Tree<'l>, Refusal> {
    parse_text(language, Text::Utf8(source), ranges, old, control).map(|(tree, _)| tree)
}

/// Caller source in its original encoding.
#[derive(Clone, Copy)]
enum Text<'s> {
    Utf8(&'s [u8]),
    Utf16(&'s [u16], Endian),
}

fn parse_text<'l>(
    language: &'l Language,
    text: Text<'_>,
    ranges: &[Range],
    old: Option<&Tree<'_>>,
    control: &Invocation<'_>,
) -> Result<(Tree<'l>, reuse::ReuseTrace), Refusal> {
    let source = match text {
        Text::Utf8(source) => SourceMap::utf8(source, control)?,
        Text::Utf16(source, endian) => SourceMap::utf16(source, endian, control)?,
    };
    parse_source(language, source, ranges, old, control)
}

/// Validate UTF-16 units of one byte order under one original-coordinate permission.
///
/// # Errors
///
/// Returns a [`Refusal`] when UTF-16 validation, range checks, or the invocation permission fail.
pub fn parse_utf16_with_control<'l>(
    language: &'l Language,
    source: &[u16],
    endian: Endian,
    ranges: &[Range],
    old: Option<&Tree<'_>>,
    control: &Invocation<'_>,
) -> Result<Tree<'l>, Refusal> {
    parse_text(language, Text::Utf16(source, endian), ranges, old, control).map(|(tree, _)| tree)
}

/// Acquire borrowed UTF-8 chunks; an empty chunk is EOF.
///
/// # Errors
///
/// Returns a [`Refusal`] when chunk acquisition, range checks, or the invocation permission fail.
pub fn parse_with_reader_and_control<'l, 's>(
    language: &'l Language,
    read: impl FnMut(u32, crate::tree::Point) -> &'s [u8],
    ranges: &[Range],
    old: Option<&Tree<'_>>,
    control: &Invocation<'_>,
) -> Result<Tree<'l>, Refusal> {
    let source = SourceMap::utf8_chunks(read, control)?;
    parse_source(language, source, ranges, old, control).map(|(tree, _)| tree)
}

fn parse_source<'l>(
    language: &'l Language,
    source: Arc<SourceMap>,
    ranges: &[Range],
    old: Option<&Tree<'_>>,
    control: &Invocation<'_>,
) -> Result<(Tree<'l>, reuse::ReuseTrace), Refusal> {
    parse_source_with(language, source, ranges, old, Some(control))
}

pub(super) fn parse_source_uncontrolled<'l>(
    language: &'l Language,
    source: Arc<SourceMap>,
    ranges: &[Range],
    old: Option<&Tree<'_>>,
) -> Result<(Tree<'l>, reuse::ReuseTrace), Refusal> {
    parse_source_with(language, source, ranges, old, None)
}

fn effective_ranges(ranges: &[Range]) -> &[Range] {
    match ranges {
        [Range::FULL] => &[],
        _ => ranges,
    }
}

fn project_ranges(
    source: &SourceMap,
    ranges: &[Range],
    control: Option<&Invocation<'_>>,
) -> Result<Vec<Range>, Refusal> {
    if let Some(control) = control {
        ensure(control.checkpoint(Phase::Ranges, 0), control)?;
    }
    let mut projected = Vec::with_capacity(ranges.len());
    let mut previous = 0;
    let canonical = source.encoding == encoding::Encoding::Utf8 && source.invalid.is_empty();
    for range in ranges {
        let point = if control.is_some() {
            let p = source.original_point(range.start_byte);
            if let Some(c) = control {
                ensure(
                    c.charge_input(Phase::Ranges, range.start_byte, p, 1),
                    c,
                )?;
            }
            Some(p)
        } else {
            None
        };
        let Some((start_byte, end_byte)) = source
            .range_bytes(*range)
            .filter(|_| range.start_byte >= previous && range.end_byte >= range.start_byte)
        else {
            let point = point.unwrap_or_else(|| source.original_point(range.start_byte));
            return Err(match control {
                Some(control) => refusal(
                    control,
                    RefusalKind::Range,
                    Phase::Ranges,
                    range.start_byte,
                    point,
                ),
                None => Refusal {
                    kind: RefusalKind::Range,
                    phase: Phase::Ranges,
                    byte: range.start_byte,
                    point,
                    work: 0,
                },
            });
        };
        // A window's published points are the caller's declared `start_point`
        // plus the bytes consumed inside that window, so the declaration is the
        // origin, never a value to re-derive: `json --tree-ranges
        // 1 2 5 6 5 7 4 6 7 0 7 2` over `[1, 22]` reports 5:6 -> 7:2, not the
        // joined bytes' own 0:1 -> 0:6. A decoded window is still described in
        // the decoded point space until publication remaps it.
        let (start_point, end_point) = if canonical || *range == Range::FULL {
            (range.start_point, range.end_point)
        } else {
            (
                source.lexical_point(start_byte),
                source.lexical_point(end_byte),
            )
        };
        projected.push(Range {
            start_byte,
            end_byte,
            start_point,
            end_point,
        });
        previous = range.end_byte;
    }
    Ok(projected)
}

fn parse_source_with<'l>(
    language: &'l Language,
    source: Arc<SourceMap>,
    ranges: &[Range],
    old: Option<&Tree<'_>>,
    control: Option<&Invocation<'_>>,
) -> Result<(Tree<'l>, reuse::ReuseTrace), Refusal> {
    let ranges = effective_ranges(ranges);
    let projected = project_ranges(&source, ranges, control)?;
    let plan = if ranges.is_empty()
        && source.invalid.is_empty()
        && old.is_none_or(|tree| !tree.has_invalid_input())
    {
        let reuse_control = control.map(|c| c as &dyn Control);
        old.and_then(|tree| {
            reuse::build_plan(language, source.text.as_bytes(), tree, reuse_control)
        })
    } else {
        None
    };
    if let Some(control) = control
        && let Some(refusal) = control.failure()
    {
        return Err(refusal);
    }
    let decoded = control.map(input::coordinates::DecodedControl);
    let dyn_control = decoded.as_ref().map(|d| d as &dyn Control);
    let (tree, trace) = parse_reusing(language, source.lexical(), &projected, dyn_control, plan);
    let Some(mut tree) = tree else {
        let Some(control) = control else {
            return Err(Refusal {
                kind: RefusalKind::Resource,
                phase: Phase::Recognize,
                byte: 0,
                point: (0, 0),
                work: 0,
            });
        };
        if control.failure().is_none() {
            control.refuse(RefusalKind::Resource, Phase::Recognize, 0);
        }
        let Some(err) = control.failure() else {
            unreachable!("private parse refused");
        };
        return Err(err);
    };
    let Some(control) = control else {
        tree.set_unobserved_source(source);
        return Ok((tree, trace));
    };
    let end = u32::try_from(source.lexical().len()).unwrap_or(u32::MAX);
    ensure(
        tree.attach_source(source, ranges, control).is_some(),
        control,
    )?;
    if old.is_some() {
        ensure(
            control.checkpoint(Phase::Reconcile, tree.root().start_byte()),
            control,
        )?;
    }
    ensure(control.checkpoint(Phase::Publish, end), control)?;
    Ok((tree, trace))
}

/// Reparse after an edit, reusing proven-unchanged subtrees when the old tree,
/// the language file and the default parser entry prove the reuse sound.
/// Anything unproven falls back to a full deterministic parse, so the result
/// always equals a fresh parse. The old tree is only read, never mutated.
#[must_use]
pub fn parse_with_old_tree<'l>(
    language: &'l Language,
    source: &[u8],
    old: Option<&Tree<'_>>,
) -> Tree<'l> {
    parse_with_old_tree_and_trace(language, source, old).0
}

/// [`parse_with_old_tree`] plus its bounded reuse trace: the skipped spans
/// and the recognition work the driver actually performed.
#[must_use]
pub fn parse_with_old_tree_and_trace<'l>(
    language: &'l Language,
    source: &[u8],
    old: Option<&Tree<'_>>,
) -> (Tree<'l>, reuse::ReuseTrace) {
    let plan = old.and_then(|tree| reuse::build_plan(language, source, tree, None));
    let (Some(tree), trace) = parse_reusing(language, source, &[], None, plan) else {
        unreachable!("uncontrolled parse");
    };
    (tree, trace)
}

/// Parse UTF-8 source and return a structured trace of recovery decisions.
#[must_use]
pub fn parse_with_recovery_trace<'l>(
    language: &'l Language,
    source: &[u8],
) -> (Tree<'l>, RecoveryTrace) {
    recovery::trace::capture(|| parse(language, source))
}

/// Parse only the ordered included byte/point ranges, retaining source offsets.
///
/// # Errors
///
/// Returns an [`IncludedRangesError`](crate::tree::IncludedRangesError) if `ranges` is unordered or inverted.
pub fn parse_with_ranges<'l>(
    language: &'l Language,
    source: &[u8],
    ranges: &[crate::tree::Range],
) -> Result<Tree<'l>, crate::tree::IncludedRangesError> {
    let ranges = effective_ranges(ranges);
    crate::tree::validate_ranges(ranges)?;
    let (Some(tree), _) = parse_reusing(language, source, ranges, None, None) else {
        unreachable!("uncontrolled ranged parse");
    };
    Ok(tree)
}

/// Recognize with an optional reuse plan; the trace is the run that produced the tree.
fn parse_reusing<'l>(
    language: &'l Language,
    source: &[u8],
    ranges: &[Range],
    control: Option<&dyn Control>,
    plan: Option<reuse::ReusePlan<'_, '_>>,
) -> (Option<Tree<'l>>, reuse::ReuseTrace) {
    // Bytes the reference lexes as themselves: an ill-formed sequence becomes
    // one invalid atom per byte, so it parses instead of stopping the atom
    // stream. The controlled entries reach the same view through its map.
    if control.is_none()
        && ranges.is_empty()
        && plan.is_none()
        && source.iter().any(|&byte| byte >= 0x80)
        && std::str::from_utf8(source).is_err()
    {
        let invocation = crate::control::Invocation::unlimited();
        return match parse_text(language, Text::Utf8(source), &[], None, &invocation) {
            Ok((tree, trace)) => (Some(tree), trace),
            Err(_) => (None, reuse::ReuseTrace::default()),
        };
    }
    let mut trace = reuse::ReuseTrace::default();
    let tree = parse_core(language, source, ranges, control, plan, &mut trace);
    if trace.reused.is_empty() || !tree.as_ref().is_some_and(|tree| tree.root().has_error()) {
        return (tree, trace);
    }
    // Recovery ran below a forged entry, so the recovered shape may not
    // match a full parse. Redo without reuse for exact agreement; the old
    // tree stays untouched throughout.
    let mut trace = reuse::ReuseTrace::default();
    let tree = parse_core(language, source, ranges, control, None, &mut trace);
    (tree, trace)
}

enum EagerStep {
    NotReady,
    Reduced,
    Stuck,
    Refused,
}

enum LookaheadStep {
    Token(crate::lexer::Token, StateId),
    Recovered,
    Stuck,
}

enum SelectedAction {
    Chosen(
        Action,
        Option<(deferred::ProbeCursor, StateId, crate::language::SymbolId)>,
    ),
    None,
    Refused,
}

struct ParseDriver<'a, 's, 'l, 'c> {
    language: &'l Language,
    source: &'s [u8],
    builder: &'a mut Builder,
    input: &'a mut Input<'s, 'l, 'c>,
    stack: &'a mut Vec<Entry>,
    frames: &'a mut Vec<usize>,
    callers: &'a mut Vec<StateId>,
    geometry: &'a mut Vec<facts::State>,
    units: &'a mut actions::UnitRows,
    control: Option<&'c dyn Control>,
}

impl ParseDriver<'_, '_, '_, '_> {
    fn run_step(
        &mut self,
        pos: &mut u32,
        lookahead: &mut provenance::PendingLookahead,
        plan: Option<&mut reuse::ReusePlan<'_, '_>>,
        trace: &mut reuse::ReuseTrace,
        state: StateId,
    ) -> StepLoopOutcome {
        let origin = *lookahead.origin.get_or_insert(
            self.stack
                .last()
                .map_or(self.language.public_states.origin(state), |e| {
                    e.public_state
                }),
        );
    if lookahead.token.is_none() {
            match self.try_eager_reduction(*pos, origin) {
                EagerStep::Reduced => return StepLoopOutcome::Continue,
                EagerStep::Stuck => return StepLoopOutcome::Break,
                EagerStep::Refused => return StepLoopOutcome::Refused,
                EagerStep::NotReady => {}
            }
        }
        let (token, lexed_in) = match self.acquire_or_recover(pos, lookahead, trace) {
            LookaheadStep::Token(token, lexed_in) => (token, lexed_in),
            LookaheadStep::Recovered => return StepLoopOutcome::Continue,
            LookaheadStep::Stuck => return StepLoopOutcome::Break,
        };
        if token.start > *pos {
            let Some(reused) = self.try_reuse(plan, token.start, state, lookahead, pos, trace)
            else {
                return StepLoopOutcome::Refused;
            };
            if reused {
                if self.control.is_some_and(|control| !control.advance_parse(*pos)) {
                    return StepLoopOutcome::Refused;
                }
                return StepLoopOutcome::Continue;
            }
        }
        let (action, contextual_end) = match self.select_action(*pos, token, lexed_in, origin) {
            SelectedAction::Chosen(action, contextual_end) => (action, contextual_end),
            SelectedAction::Refused => return StepLoopOutcome::Refused,
            SelectedAction::None => {
                let base = self.frames.last().copied().unwrap_or(0);
                let mut entries = self.stack[base..]
                    .iter()
                    .rev()
                    .map(|entry| (!entry.extra).then_some((entry.state, entry.public_state)));
                let live = input::KeywordStack {
                    origin,
                    pos: *pos,
                    entries: &mut entries,
                };
                if let Some(word) = self
                    .input
                    .keyword_as_word(lexed_in, state, token, Some(live))
                {
                    lookahead.token = Some((word, lexed_in));
                    return StepLoopOutcome::Continue;
                }
                if self.on_error(pos, Some(provenance::ObservedToken { token, origin })) {
                    *lookahead = provenance::PendingLookahead::default();
                    return StepLoopOutcome::Continue;
                }
                return StepLoopOutcome::Break;
            }
        };
        self.apply_core_action(
            pos,
            lookahead,
            CoreAction {
                state,
                observed: provenance::ObservedToken { token, origin },
                action,
                contextual_end,
            },
        )
    }

    /// After a failed action: recover, or else skip a real lookahead into the
    /// adjacent ERROR. False halts the driver.
    fn on_error(
        &mut self,
        pos: &mut u32,
        lookahead: Option<provenance::ObservedToken>,
    ) -> bool {
        self.input.normal_path = deferred::normal::Path::default();
        if self.control.is_some_and(|c| !c.advance_parse(*pos)) {
            return false;
        }
        let lookahead = lookahead.map(|mut look| {
            if let Some(token) =
                recovery::hold_repeated_entry(self.builder, self.stack, self.input, look.token)
            {
                look.token = token;
            }
            look
        });
        if self.input.refused() {
            return false;
        }
        if recovery::run(
            self.language,
            self.source,
            self.builder,
            self.stack,
            self.frames,
            self.input,
            pos,
            lookahead,
        ) {
            return !leftover_error_eof(self.language, self.source, *pos, self.builder, self.stack);
        }
        lookahead.is_some_and(|look| {
            skip_token(
                self.language,
                self.builder,
                self.stack,
                self.input,
                pos,
                look,
            )
        })
    }

    /// Forge the plan's verified unit at `at`. `None`: the forge was refused.
    fn try_reuse(
        &mut self,
        plan: Option<&mut reuse::ReusePlan<'_, '_>>,
        at: u32,
        state: StateId,
        lookahead: &mut provenance::PendingLookahead,
        pos: &mut u32,
        trace: &mut reuse::ReuseTrace,
    ) -> Option<bool> {
        let Some(plan) = plan else {
            return Some(false);
        };
        let public_state = provenance::current(self.stack);
        let Some((index, exit)) =
            plan.take_verified(at, state, public_state, lookahead, self.input)
        else {
            return (!self.input.refused()).then_some(false);
        };
        let unit = &plan.units[index];
        let node = reuse::forge_into(self.builder, unit, self.control)?;
        plan.commit_scanner(unit, exit, self.input)?;
        self.stack.push(Entry {
            state: unit.exit,
            public_state: plan.advance_public(unit, public_state),
            node,
            extra: unit.extra,
        });
        *pos = unit.end;
        *lookahead = provenance::PendingLookahead {
            token: None,
            origin: unit.completion(),
        };
        trace.reused.push((unit.start, unit.end));
        Some(true)
    }

    fn apply_core_action(
        &mut self,
        pos: &mut u32,
        lookahead: &mut provenance::PendingLookahead,
        step: CoreAction,
    ) -> StepLoopOutcome {
        let CoreAction {
            state,
            observed,
            action,
            contextual_end,
        } = step;
        let observe = match action {
            Action::Shift {
                state: target,
                extra,
            } => !extra || target == state,
            Action::Accept => self.frames.is_empty() && !self.input.recovery_accepted,
            _ => false,
        };
        if observe && self.control.is_some_and(|c| !c.advance_parse(*pos)) {
            return StepLoopOutcome::Refused;
        }
        let mut building = Building {
            language: self.language,
            builder: self.builder,
            stack: self.stack,
            frames: self.frames,
            pos: *pos,
            lookahead_origin: observed.origin,
            control: self.control,
        };
        match frames::step(&mut building, state, action, observed) {
            // An entered extra acts on the caller-lexed lookahead (lua `-- --`:
            // the nested `--` 2-5 keeps the space); leaving re-lexes.
            Stepped::Entered => StepLoopOutcome::Continue,
            Stepped::Left => {
                *lookahead = provenance::PendingLookahead::default();
                self.input.reset();
                StepLoopOutcome::Continue
            }
            Stepped::Shifted => {
                *pos = observed.token.end;
                self.input.consume();
                self.input.contextual_end = None;
                *lookahead = provenance::PendingLookahead::default();
                StepLoopOutcome::Continue
            }
            Stepped::Reduced => {
                self.input.contextual_end = contextual_end;
                StepLoopOutcome::Continue
            }
            Stepped::Finished(root) => StepLoopOutcome::Finished(root),
            Stepped::Stuck => StepLoopOutcome::Break,
            Stepped::Refused => StepLoopOutcome::Refused,
        }
    }

    fn try_complete_extra_frame(
        &mut self,
        state: StateId,
        pos: u32,
        origin: crate::states::PublicState,
    ) -> EagerStep {
        let Some(&base) = self.frames.last() else {
            return EagerStep::NotReady;
        };
        let Some(action @ Action::Reduce { child_count, .. }) =
            self.language.table.eager_candidate(state, None)
        else {
            return EagerStep::NotReady;
        };
        if child_count == 0 {
            return EagerStep::NotReady;
        }
        let non_extra = self.stack[base + 1..]
            .iter()
            .take_while(|_| permit(self.control, Phase::Recognize, pos, 1))
            .filter(|entry| !entry.extra)
            .count();
        if non_extra != usize::from(child_count) {
            return EagerStep::NotReady;
        }
        let Some((lhs, _)) = actions::node(self.language, action) else {
            return EagerStep::NotReady;
        };
        let Some(target) = self.language.table.goto(self.stack[base].state, lhs) else {
            return EagerStep::NotReady;
        };
        if !self.language.table.actions(target, END).contains(&Action::Accept) {
            return EagerStep::NotReady;
        }
        if !reduce(
            self.language,
            self.builder,
            self.stack,
            self.frames,
            pos,
            provenance::Reduction::observed(action, origin),
            self.control,
        ) {
            return EagerStep::Stuck;
        }
        let Some(left_base) = self.frames.pop() else {
            return EagerStep::Stuck;
        };
        let mut building = Building {
            language: self.language,
            builder: self.builder,
            stack: self.stack,
            frames: self.frames,
            pos,
            lookahead_origin: origin,
            control: self.control,
        };
        match building.leave(left_base) {
            Stepped::Left => {
                self.input.reset();
                EagerStep::Reduced
            }
            Stepped::Refused => EagerStep::Refused,
            _ => EagerStep::Stuck,
        }
    }

    fn try_eager_reduction(
        &mut self,
        pos: u32,
        origin: crate::states::PublicState,
    ) -> EagerStep {
        let Some(&top) = self.stack.last() else {
            return EagerStep::NotReady;
        };
        let state = top.state;
        match self.try_complete_extra_frame(state, pos, origin) {
            EagerStep::NotReady => {}
            step => return step,
        }
        let Some(action @ Action::Reduce { child_count, .. }) =
            actions::eager_reduction(self.language, state, pos, self.control, Phase::Recognize)
        else {
            return EagerStep::NotReady;
        };
        let base = self.frames.last().copied().unwrap_or(0);
        let below = self.stack[base..]
            .iter()
            .rev()
            .take_while(|_| permit(self.control, Phase::Recognize, pos, 1))
            .filter(|entry| !entry.extra)
            .nth(usize::from(child_count))
            .map(|entry| entry.state);
        let target = below.and_then(|below| {
            actions::node(self.language, action)
                .and_then(|(lhs, _)| self.language.table.goto(below, lhs))
        });
        let safe = target.is_some_and(|next| {
            actions::scanner_free(self.language, next, pos, self.control, Phase::Recognize)
        });
        let can_reduce = child_count > 0
            && safe
            && self.stack[base..]
                .iter()
                .rev()
                .take_while(|_| permit(self.control, Phase::Recognize, pos, 1))
                .find(|entry| !entry.extra && entry.node != NONE)
                .map(|entry| self.builder.node(entry.node))
                .is_some_and(|subject| {
                    below.is_some_and(|below| {
                        self.input.reduction_lookahead(
                            state,
                            self.input.recovery_start(pos),
                            action,
                            below,
                            crate::lexer::Token {
                                symbol: subject.symbol,
                                start: subject.start,
                                end: subject.end,
                            },
                            Phase::Recognize,
                        )
                    })
                });
        if !can_reduce {
            return EagerStep::NotReady;
        }
        if reduce(
            self.language,
            self.builder,
            self.stack,
            self.frames,
            pos,
            provenance::Reduction::observed(action, origin),
            self.control,
        ) {
            EagerStep::Reduced
        } else {
            EagerStep::Stuck
        }
    }

    fn acquire_or_recover(
        &mut self,
        pos: &mut u32,
        lookahead: &mut provenance::PendingLookahead,
        trace: &mut reuse::ReuseTrace,
    ) -> LookaheadStep {
        if let Some((token, lexed_in)) = lookahead.token {
            return LookaheadStep::Token(token, lexed_in);
        }
        let Some(&top) = self.stack.last() else {
            return LookaheadStep::Stuck;
        };
        let state = top.state;
        trace.lex_probes += 1;
        if let Some(token) = self.input.acquire(state, *pos, || {
            self.stack[self.frames.last().copied().unwrap_or(0)..]
                .iter()
                .rev()
                .take_while(|_| permit(self.control, Phase::Lex, *pos, 1))
                .find(|entry| !entry.extra && entry.node != NONE)
                .map(|entry| self.builder.node(entry.node).symbol)
        }) {
            let token = self.input.hold_public_token(state, top.public_state, token);
            lookahead.token = Some((token, state));
            return LookaheadStep::Token(token, state);
        }
        if self.on_error(pos, None) {
            *lookahead = provenance::PendingLookahead::default();
            return LookaheadStep::Recovered;
        }
        // A state whose lex mode offers nothing before the end
        // of the input cannot finish the parse when the scanner
        // reports its own end verdict there: the reference pops
        // to an ancestor that does lex and reads on. Without
        // that data-opted verdict the input simply ends. A
        // replayed lexical end has already settled that byte.
        if *pos < self.input.end_byte()
            && self.input.recovery_final_at != Some(*pos)
            && self.input.scanner_end(*pos).is_some()
            && pop_to_lexable(
                self.language,
                self.source,
                self.builder,
                self.stack,
                self.input,
                *pos,
            )
        {
            *lookahead = provenance::PendingLookahead::default();
            return LookaheadStep::Recovered;
        }
        LookaheadStep::Stuck
    }

    fn select_action(
        &mut self,
        pos: u32,
        token: crate::lexer::Token,
        lexed_in: StateId,
        origin: crate::states::PublicState,
    ) -> SelectedAction {
        let Some(&top) = self.stack.last() else {
            return SelectedAction::None;
        };
        let state = top.state;
        let base = self.frames.last().copied().unwrap_or(0);
        let mut chosen = self
            .input
            .action_for(state, top.public_state, token, None)
            .or_else(|| {
                actions::observed_boundary_reduction(
                    self.language,
                    self.input,
                    (state, top.public_state),
                    (lexed_in, provenance::ObservedToken { token, origin }),
                    pos,
                    self.stack[base..].iter().rev().map(|entry| {
                        (!entry.extra && entry.node != NONE)
                            .then(|| self.builder.node(entry.node).symbol)
                    }),
                )
            });

        if chosen.is_none() && (token.symbol == END || pos >= self.input.end_byte()) {
            chosen = actions::hidden_end_reduction(self.language, state, pos, self.control);
        }
        let mut contextual_end = None;
        if chosen.is_none()
            && token.symbol == END
            && let Some([below, leaf]) = self.stack.last_chunk()
            && !below.extra
            && !leaf.extra
            && leaf.node != NONE
        {
            let node = self.builder.node(leaf.node);
            if node.start < node.end
                && node.end == pos
                && let Some((action, next, symbol)) = facts::contextual_end_unit(
                    self.language,
                    state,
                    (below.state, below.public_state),
                    node.symbol,
                    pos,
                    self.control,
                )
            {
                chosen = Some(action);
                contextual_end = Some((self.input.recovery_start(pos), next, symbol));
            }
        }
        if let Some(follow) = chosen.and_then(|action| {
            actions::ReductionFollow::of(self.language, state, action, token)
        }) && let Some((first, end)) =
            reduction_span(self.stack, self.frames, follow.count, &|n| {
                permit(self.control, Phase::Recognize, pos, n)
            })
            && follow.loses_nested_receiver(
                self.input,
                self.stack[first - 1].state,
                self.stack[first..end]
                    .iter()
                    .filter(|e| !e.extra)
                    .map(|e| (e.state, self.builder.node(e.node).symbol)),
                Phase::Recognize,
            )
        {
            return SelectedAction::None;
        }
        let chosen = self.filter_unit_or_error_unit(state, base, pos, token, chosen);
        if self.input.refused() {
            return SelectedAction::Refused;
        }
        match chosen {
            None => SelectedAction::None,
            Some(Action::Deferred { decision }) => {
                match self.resolve_deferred_action(decision, pos, token) {
                    Ok(Some(action)) => SelectedAction::Chosen(
                        action,
                        contextual_end.filter(|_| chosen == Some(action)),
                    ),
                    Ok(None) => SelectedAction::None,
                    Err(()) => SelectedAction::Refused,
                }
            }
            Some(action) => {
                SelectedAction::Chosen(action, contextual_end.filter(|_| chosen == Some(action)))
            }
        }
    }

    fn filter_unit_or_error_unit(
        &mut self,
        state: StateId,
        base: usize,
        pos: u32,
        token: crate::lexer::Token,
        mut chosen: Option<Action>,
    ) -> Option<Action> {
        let mut prefix = self.stack[base..]
            .iter()
            .rev()
            .take_while(|_| permit(self.control, Phase::Recognize, pos, 1))
            .filter(|entry| !entry.extra);
        if let Some(action @ Action::Reduce { child_count: 1, .. }) = chosen
            && let Some(subject) = prefix
                .next()
                .filter(|entry| entry.node != NONE)
                .map(|entry| self.builder.node(entry.node))
            && let Some(below) = prefix.next()
            && !self.units.caller_unit_continues(
                self.language,
                self.input,
                state,
                (below.state, below.public_state),
                action,
                crate::lexer::Token {
                    symbol: subject.symbol,
                    start: subject.start,
                    end: subject.end,
                },
                token,
                prefix.map(|entry| (entry.state, entry.public_state)),
            )
        {
            chosen = None;
        }
        if self.input.refused() {
            return None;
        }
        chosen.or_else(|| self.owned_error_unit(state, base, pos, token))
    }

    #[inline(never)]
    fn owned_error_unit(
        &mut self,
        state: StateId,
        base: usize,
        pos: u32,
        token: crate::lexer::Token,
    ) -> Option<Action> {
        let subject = self.stack[base..]
            .iter()
            .rev()
            .take_while(|_| permit(self.control, Phase::Recognize, pos, 1))
            .find(|entry| !entry.extra && entry.node != NONE)?;
        let subject = self.builder.node(subject.node);
        actions::owned_error_unit(
            self.language,
            self.input,
            state,
            crate::lexer::Token {
                symbol: subject.symbol,
                start: subject.start,
                end: subject.end,
            },
            token,
            self.stack[base..]
                .iter()
                .rev()
                .take_while(|_| permit(self.control, Phase::Recognize, pos, 1))
                .filter(|entry| !entry.extra)
                .map(|entry| {
                    (
                        entry.state,
                        if entry.node == NONE {
                            END
                        } else {
                            self.builder.node(entry.node).symbol
                        },
                    )
                }),
            self.control,
            Phase::Recognize,
        )
    }

    fn resolve_deferred_action(
        &mut self,
        decision: u32,
        pos: u32,
        token: crate::lexer::Token,
    ) -> Result<Option<Action>, ()> {
        let token_end = token.end;
        let base = self.frames.last().copied().unwrap_or(0);
        if !permit(self.control, Phase::Recognize, pos, self.stack.len() - base) {
            return Err(());
        }
        let mechanism = self
            .language
            .deferred
            .summary(decision)
            .map(|s| s.mechanism);
        let final_tie = token.symbol == END && mechanism == Some(deferred::Mechanism::RuleOrder);
        let mut repaired_end = false;
        self.callers.clear();
        for entry in &self.stack[base..] {
            if final_tie && entry.has_error(self.builder) {
                repaired_end = true;
            }
            if !entry.extra {
                self.callers.push(entry.state);
            }
        }
        let has_geometry = if self.frames.is_empty()
            && (self.input.normal_path.pending()
                || mechanism == Some(deferred::Mechanism::Recognizers)
                || repaired_end)
        {
            facts::summarize_into(
                self.language,
                self.builder,
                &self.stack[base..],
                self.control,
                self.geometry,
            )
            .is_some()
        } else {
            false
        };
        let selected = self.input.decide_with_stack(
            decision,
            token_end,
            self.callers,
            has_geometry.then_some(self.geometry.as_slice()),
        );
        Ok(selected.or_else(|| {
            if self.input.refused()
                || !self.frames.is_empty()
                || has_geometry
                || mechanism? == deferred::Mechanism::Recognizers
            {
                return None;
            }
            facts::summarize_into(
                self.language,
                self.builder,
                &self.stack[base..],
                self.control,
                self.geometry,
            )?;
            self.input
                .decide_with_stack(decision, token_end, self.callers, Some(self.geometry))
        }))
    }
}

fn publish_error_tree<'l>(
    language: &'l Language,
    source: &[u8],
    ranges: &[Range],
    mut builder: Builder,
    input: &mut Input<'_, 'l, '_>,
    stack: &[Entry],
    pos: u32,
) -> Option<Tree<'l>> {
    let control = input.control();
    let state = stack
        .last()
        .map_or(language.table.start, |entry| entry.state);
    let lexical_end = input
        .recovery_final_at
        .filter(|&end| end == pos && end < input.end_byte());
    let tail =
        if lexical_end.is_some() || leftover_error_eof(language, source, pos, &builder, stack) {
            Vec::new()
        } else {
            recovery::tail(language, source, input, state, pos, &mut builder)
        };
    let prefix = stack
        .iter()
        .filter(|entry| entry.node != NONE)
        .map(|entry| entry.node)
        .chain(tail);
    let mut tree = error::finish_with_control(
        language,
        source,
        builder,
        prefix,
        (pos, input.recovery_final_at.unwrap_or(pos)),
        lexical_end.unwrap_or_else(|| input.end_byte()),
        control,
    )?;
    tree.set_included_ranges_with_control(ranges, control)?;
    Some(tree)
}

enum StepLoopOutcome {
    Continue,
    Break,
    Refused,
    Finished(u32),
}

fn finish_recognized_tree<'l>(
    language: &'l Language,
    source: &[u8],
    ranges: &[Range],
    mut builder: Builder,
    mut input: Input<'_, '_, '_>,
    (stack, root, pos): (&[Entry], u32, u32),
    control: Option<&dyn Control>,
) -> Option<Tree<'l>> {
    builder.document_with_control(
        root,
        stack[1..].iter().map(|entry| entry.node),
        input.recovery_final_at.unwrap_or_else(|| input.end_byte()),
        control,
    )?;
    let mut tree = builder.finish_with_control(language, root, source, pos, control)?;
    tree.set_included_ranges_with_control(ranges, control)?;
    if !tree.root().has_error() {
        tree.set_scanner_checkpoints(input.take_checkpoints());
    }
    Some(tree)
}

fn parse_core<'l>(
    language: &'l Language,
    source: &[u8],
    ranges: &[Range],
    control: Option<&dyn Control>,
    mut plan: Option<reuse::ReusePlan<'_, '_>>,
    trace: &mut reuse::ReuseTrace,
) -> Option<Tree<'l>> {
    if let Some(control) = control {
        control.mark_parse_eof(false);
    }
    if control.is_some_and(|c| !c.checkpoint(Phase::Recognize, 0)) {
        return None;
    }
    let mut builder = Builder::new(source.len());
    let mut input = Input::with_ranges_and_control(language, source, ranges, control)?;
    let mut stack = Vec::with_capacity(64);
    stack.push(Entry::base(language, language.table.start));
    let mut frames = Vec::new();
    let mut callers: Vec<StateId> = Vec::new();
    let mut geometry: Vec<facts::State> = Vec::new();
    let mut units = actions::UnitRows::default();
    let mut pos = input.start_byte();
    let mut lookahead = provenance::PendingLookahead::default();
    let budget = step_budget(language, source.len());
    let mut steps = 0;
    for _ in 0..budget {
        if !permit(control, Phase::Recognize, pos, 1) {
            return None;
        }
        steps += 1;
        trace.recognized_steps += 1;
        let Some(&top) = stack.last() else { break };
        let state = top.state;
        let mut driver = ParseDriver {
            language,
            source,
            builder: &mut builder,
            input: &mut input,
            stack: &mut stack,
            frames: &mut frames,
            callers: &mut callers,
            geometry: &mut geometry,
            units: &mut units,
            control,
        };
        if driver.try_reuse(plan.as_mut(), pos, state, &mut lookahead, &mut pos, trace)? {
            if control.is_some_and(|control| !control.advance_parse(pos)) {
                return None;
            }
            continue;
        }
        match driver.run_step(&mut pos, &mut lookahead, plan.as_mut(), trace, state) {
            StepLoopOutcome::Continue => {}
            StepLoopOutcome::Break => break,
            StepLoopOutcome::Refused => return None,
            StepLoopOutcome::Finished(root) => {
                return finish_recognized_tree(
                    language,
                    source,
                    ranges,
                    builder,
                    input,
                    (&stack, root, pos),
                    control,
                );
            }
        }
    }
    if input.refused() {
        return None;
    }
    if steps == budget
        && let Some(control) = control
    {
        control.refuse(RefusalKind::Resource, Phase::Recognize, pos);
        return None;
    }
    publish_error_tree(language, source, ranges, builder, &mut input, &stack, pos)
}

fn reduce(
    language: &Language,
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    frames: &[usize],
    pos: u32,
    reduction: impl Into<provenance::Reduction>,
    control: Option<&dyn crate::control::Control>,
) -> bool {
    build_reduction(
        language,
        builder,
        stack,
        frames,
        pos,
        reduction.into(),
        control,
    ) && control.is_none_or(|control| control.advance_parse(pos))
}

/// Build the same fields and aliases whether recognizing or replaying a reduction.
fn build_reduction(
    language: &Language,
    builder: &mut Builder,
    stack: &mut Vec<Entry>,
    frames: &[usize],
    pos: u32,
    reduction: provenance::Reduction,
    control: Option<&dyn crate::control::Control>,
) -> bool {
    let allowed =
        |work| control.is_none_or(|c| c.charge(crate::control::Phase::Recognize, pos, work));
    if !allowed(1) {
        return false;
    }
    let Action::Reduce {
        production,
        child_count,
    } = reduction.action
    else {
        return false;
    };
    let Some(production) = language.productions.get(production as usize) else {
        return false;
    };
    if production.children.len() != usize::from(child_count) {
        return false;
    }
    let Some((first, end)) = reduction_span(stack, frames, child_count, &allowed) else {
        return false;
    };
    let before = stack[first - 1].state;
    let Some(target) = language.table.goto(before, production.lhs) else {
        return false;
    };
    let (start_byte, end_byte) = if first == end {
        (pos, pos)
    } else {
        (
            builder.node(stack[first].node).start,
            builder.node(stack[end - 1].node).end,
        )
    };
    let mut step = 0;
    let children = stack[first..end].iter().map(|entry| {
        let info = if entry.extra {
            ChildInfo::default()
        } else {
            let info = production.children[step];
            step += 1;
            info
        };
        Edge {
            node: entry.node,
            info,
        }
    });
    let Some(node) =
        builder.branch_with_control(production.lhs, start_byte, end_byte, children, control)
    else {
        return false;
    };
    builder.states(node, before, target);
    if reduction.provisional
        && child_count == 1
        && production.children[0].field != 0
        && !language.is_visible(production.lhs)
        && builder
            .mark_pending_group_field(language, node, control)
            .is_none()
    {
        return false;
    }
    if reduction.contested {
        let invalid = crate::states::PublicState::INVALID;
        builder.public_states(node, invalid, invalid);
    }
    let public_state = provenance::record(language, builder, &stack[..first], node, production.lhs);
    builder.completion(node, reduction.completion);
    if !allowed(stack.len() - first) {
        return false;
    }
    let entry = Entry {
        state: target,
        public_state,
        node,
        extra: false,
    };
    collapse_reduction_stack(stack, first, end, entry, &allowed)
}

fn reduction_span(
    stack: &[Entry],
    frames: &[usize],
    child_count: u16,
    allowed: &impl Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let base = frames.last().copied().unwrap_or(0);
    let mut end = stack.len();
    while end > base + 1 && stack[end - 1].extra {
        if !allowed(1) {
            return None;
        }
        end -= 1;
    }
    let mut first = end;
    let mut remaining = usize::from(child_count);
    while remaining > 0 && first > base + 1 {
        if !allowed(1) {
            return None;
        }
        first -= 1;
        if !stack[first].extra {
            remaining -= 1;
        }
    }
    (remaining == 0 && first > 0).then_some((first, end))
}

fn collapse_reduction_stack(
    stack: &mut Vec<Entry>,
    first: usize,
    end: usize,
    entry: Entry,
    allowed: &impl Fn(usize) -> bool,
) -> bool {
    let target = entry.state;
    let public_state = entry.public_state;
    if first < end {
        stack[first] = entry;
        let len = stack.len();
        stack.copy_within(end.., first + 1);
        stack.truncate(len - (end - first - 1));
    } else {
        stack.insert(first, entry);
    }
    for extra in &mut stack[first + 1..] {
        if !allowed(1) {
            return false;
        }
        extra.state = target;
        extra.public_state = public_state;
    }
    true
}
