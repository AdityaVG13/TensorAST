//! Zero-overhead, call-scoped structured trace of error-recovery decisions.

use std::cell::{Cell, RefCell};

use crate::language::SymbolId;
use crate::table::StateId;

/// Named recovery law or gate evaluated by the shared kernel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LawId {
    /// Eager `Primitive::Eof` explicit-end prefix accepted in place.
    ExhaustedPrefixEof,
    /// Multiline external token recovered via fresh-document parse.
    ExhaustedDocument,
    /// Exhausted-scanner `Primitive::EofExhausted` explicit-end prefix accepted.
    ExhaustedPrefixExhausted,
    /// Line-tail forest with sole prefix reductions resolved exhausted layout.
    ExhaustedLineForest,
    /// Unclosed quoted construct resumed at enclosing caller.
    ExhaustedQuoteCaller,
    /// Ancestor caller resumed past exhausted `ERROR` or scanner-end boundary.
    ExhaustedErrorCaller,
    /// `try_exhausted_prefix` skipped because top symbol was not `External`.
    ExhaustedPrefixSkipRole,
    /// `try_exhausted_prefix` found no matching explicit-end terminal.
    ExhaustedPrefixNoTerm,
    /// Return candidate rejected because an active clean/finished path priced it out.
    PricedOut,
    /// Empty-document return rejected under version cap by `!cheaper_than_missing`.
    CheaperThanMissing,
    /// Return candidate rejected by `same_line_pop`.
    BlockedSameLine,
    /// Return candidate rejected by `extra_end_prices_out`.
    BlockedExtraEnd,
    /// Return fell back to empty root (`k = 1`) via live `inserted_peer` at EOF.
    SiblingEofCaller,
    /// Return candidate admitted into the search frontier.
    ReturnAdmitted,
    /// EOF arbitration discarded a stalled `MISSING` insertion in favor of halt.
    DiscardsStalledEofInsertion,
    /// EOF arbitration kept halted body before repeated borrowed closers.
    KeepsBodyBeforeRepeatedEofClosers,
    /// EOF arbitration kept halted sibling completion (`SiblingEof::Halt`).
    UnfinishedSiblingCaller,
    /// EOF arbitration kept halted forest with closed group.
    KeepsClosedGroup,
    /// EOF arbitration kept halted forest completing EOF prefix.
    KeepsEofCompletion,
    /// EOF arbitration kept halted forest over unfinished insertion suffix.
    KeepsUnfinishedInsertionSuffix,
    /// EOF arbitration kept halted forest owning unfinished EOF suffix.
    OwnsUnfinishedEofSuffix,
    /// EOF arbitration tie-break kept unfinished inner group.
    KeepsUnfinishedInnerGroup,
    /// Standard EOF cost/dynamic-precedence comparison decided winner.
    DefaultEofCost,
}

impl LawId {
    /// Stable `snake_case` identifier for traces and differential log alignment.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExhaustedPrefixEof => "exhausted_prefix_eof",
            Self::ExhaustedDocument => "exhausted_document",
            Self::ExhaustedPrefixExhausted => "exhausted_prefix_exhausted",
            Self::ExhaustedLineForest => "exhausted_line_forest",
            Self::ExhaustedQuoteCaller => "exhausted_quote_caller",
            Self::ExhaustedErrorCaller => "exhausted_error_caller",
            Self::ExhaustedPrefixSkipRole => "exhausted_prefix_skip_role",
            Self::ExhaustedPrefixNoTerm => "exhausted_prefix_no_term",
            Self::PricedOut => "priced_out",
            Self::CheaperThanMissing => "cheaper_than_missing",
            Self::BlockedSameLine => "blocked_same_line",
            Self::BlockedExtraEnd => "blocked_extra_end",
            Self::SiblingEofCaller => "sibling_eof_caller",
            Self::ReturnAdmitted => "return_admitted",
            Self::DiscardsStalledEofInsertion => "discards_stalled_eof_insertion",
            Self::KeepsBodyBeforeRepeatedEofClosers => "keeps_body_before_repeated_eof_closers",
            Self::UnfinishedSiblingCaller => "unfinished_sibling_caller",
            Self::KeepsClosedGroup => "keeps_closed_group",
            Self::KeepsEofCompletion => "keeps_eof_completion",
            Self::KeepsUnfinishedInsertionSuffix => "keeps_unfinished_insertion_suffix",
            Self::OwnsUnfinishedEofSuffix => "owns_unfinished_eof_suffix",
            Self::KeepsUnfinishedInnerGroup => "keeps_unfinished_inner_group",
            Self::DefaultEofCost => "default_eof_cost",
        }
    }
}

/// Structured event recorded during one recovery invocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryEvent {
    /// Recovery invocation entered at error boundary.
    EnterRecovery {
        /// Byte offset where recovery started.
        pos: u32,
        /// Top parser state at entry.
        state: StateId,
        /// Rejected lookahead symbol, if any.
        look: Option<SymbolId>,
        /// Whether recovery entered at physical EOF (or trailing separator to EOF).
        at_end: bool,
        /// Whether recovery entered inside a nonterminal extra frame.
        in_extra: bool,
    },
    /// Exhausted-layout gate evaluation outcome.
    ExhaustedOutcome {
        /// Cursor byte offset.
        pos: u32,
        /// Gate or outcome law identifier.
        law: LawId,
        /// Whether the gate produced an `ExhaustedOutcome`.
        matched: bool,
        /// Symbol at the top of the parser stack.
        top_sym: SymbolId,
        /// Current stack height.
        height: usize,
    },
    /// A `MISSING` token candidate was nominated during recovery.
    MissingNominated {
        /// Byte offset where the missing token was nominated.
        pos: u32,
        /// Symbol ID of the nominated missing terminal.
        symbol: SymbolId,
        /// Number of pre-shift reductions walked before inserting `symbol`.
        pre_reduces: usize,
        /// Cost delta added by the missing nomination.
        cost_delta: u32,
        /// Whether nomination occurred at EOF.
        at_end: bool,
    },
    /// Return-to-caller admission or rejection decision.
    ReturnDecision {
        /// Cursor byte offset.
        pos: u32,
        /// Target caller state id.
        target_state: StateId,
        /// Stack depth popped back to target.
        depth: usize,
        /// Whether target is the empty document root.
        is_empty_root: bool,
        /// Candidate recovery cost.
        cost: u32,
        /// Whether the candidate was admitted.
        admitted: bool,
        /// Deciding gate or law identifier.
        law: LawId,
    },
    /// EOF potential-past pruning summary in `retain_eof_reachable`.
    RetainEofReachable {
        /// Cursor byte offset.
        pos: u32,
        /// Number of candidate pasts before pruning.
        before_pasts: usize,
        /// Number of candidate pasts after pruning.
        after_pasts: usize,
        /// Expanded EOF insertion version count.
        versions_len: usize,
        /// Configured `VERSION_INDEX_CAP`.
        cap: usize,
    },
    /// Finished-vs-halted arbitration at physical EOF.
    EofArbitration {
        /// Cursor byte offset.
        pos: u32,
        /// Cost of the halted forest candidate.
        halted_cost: u32,
        /// Cost of the accepted completion candidate.
        accepted_cost: u32,
        /// Whether halted and accepted adjusted costs tied.
        equal_price: bool,
        /// Whether the halted forest won arbitration.
        winner_halt: bool,
        /// Arbitrating law identifier.
        law: LawId,
    },
    /// Detailed EOF missing-token viability probe inside `eof_missing_reaches_goal_ctx`.
    EofMissingProbe {
        /// Byte offset where the candidate was evaluated.
        pos: u32,
        /// Candidate missing terminal symbol.
        symbol: SymbolId,
        /// Number of pre-shift reductions before inserting `symbol`.
        pre_reduces: usize,
        /// Matched `EofSlotKind` label (`"none"`, `"direct"`, `"word"`, `"caller"`, `"enclosing"`, `"shared"`, `"scanner"`).
        slot: &'static str,
        /// Gate verdict label (e.g., `"no_slot"`, `"gate_b_invis"`, `"gate_e_req_term"`, `"accept"`).
        verdict: &'static str,
    },
    /// Final winning session result selected for publication.
    SessionWinner {
        /// Winner cursor byte offset.
        pos: u32,
        /// Winner total recovery cost.
        cost: u32,
        /// `Some(true)` for EOF halt, `Some(false)` for EOF accept, `None` for non-EOF resume.
        eof_halt: Option<bool>,
        /// Lockstep search rounds executed.
        rounds: u32,
        /// Pop returns emitted during search.
        pops_emitted: u32,
    },
}

/// Ordered trace of recovery decisions emitted during one traced parse call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryTrace {
    /// Chronological recovery events recorded for the invocation.
    pub events: Vec<RecoveryEvent>,
}

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static EVENTS: RefCell<Vec<RecoveryEvent>> = const { RefCell::new(Vec::new()) };
}

struct TraceGuard {
    was_active: bool,
    prior: Vec<RecoveryEvent>,
}

impl Drop for TraceGuard {
    fn drop(&mut self) {
        let prior = std::mem::take(&mut self.prior);
        EVENTS.with(|buf| {
            if let Ok(mut b) = buf.try_borrow_mut() {
                *b = prior;
            }
        });
        ACTIVE.with(|flag| flag.set(self.was_active));
    }
}

/// True only inside a `capture(...)` scope on the current thread.
#[inline]
#[must_use]
fn is_active() -> bool {
    ACTIVE.with(Cell::get)
}

/// Record a recovery event when tracing is active; zero work when inactive.
#[inline]
pub(crate) fn emit(make: impl FnOnce() -> RecoveryEvent) {
    if !is_active() {
        return;
    }
    EVENTS.with(|buf| {
        if let Ok(mut b) = buf.try_borrow_mut() {
            b.push(make());
        }
    });
}

/// Capture all recovery events emitted during `f` on the current thread.
pub(crate) fn capture<R>(f: impl FnOnce() -> R) -> (R, RecoveryTrace) {
    let was_active = ACTIVE.with(|flag| flag.replace(true));
    let prior = EVENTS.with(|buf| {
        buf.try_borrow_mut()
            .map(|mut b| std::mem::take(&mut *b))
            .unwrap_or_default()
    });
    let _guard = TraceGuard { was_active, prior };
    let result = f();
    let events = EVENTS.with(|buf| {
        buf.try_borrow_mut()
            .map(|mut b| std::mem::take(&mut *b))
            .unwrap_or_default()
    });
    (result, RecoveryTrace { events })
}
