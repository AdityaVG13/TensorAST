//! One explicit, call-owned permission. Refusal is sticky; no helper can renew it.
//!
//! Work counts bytes or visited rows, not elapsed CPU instructions. Polls occur
//! at entry/publication checkpoints and after at most 256 charged work units.
//! Allocator calls, standard-library sorts and user callbacks are synchronous:
//! their duration cannot be preempted. Permission is checked again on return.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use crate::tree::Point;

/// The operation that is currently asking for permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Source acquisition and validation.
    Input,
    /// Original-encoding validation and conversion.
    Decode,
    /// Included-window validation and projection.
    Ranges,
    /// Ordinary lexical automata.
    Lex,
    /// Data-configured stateful scanning.
    Scan,
    /// Shift/reduce recognition and deferred decisions.
    Recognize,
    /// Tree-free recovery search and committed repairs.
    Recover,
    /// Tree flattening, coordinates and final publication.
    Publish,
    /// Reconciliation with a retained tree or changed-range traversal.
    Reconcile,
    /// Query traversal, predicates and result publication.
    Query,
}

/// Why no result may be published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalKind {
    /// Caller work allowance was exhausted.
    Fuel,
    /// The caller's cancellation flag is set.
    Cancelled,
    /// The absolute deadline has expired.
    Timeout,
    /// A progress callback withheld permission or reentered itself.
    Callback,
    /// The original input is not a valid encoding.
    Encoding,
    /// An included window is invalid for this source.
    Range,
    /// A finite engine representation or work limit was reached.
    Resource,
}

/// Original-source coordinates, never decoded UTF-8 offsets for UTF-16 input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Current operation.
    pub phase: Phase,
    /// Original byte offset.
    pub byte: u32,
    /// Zero-based row and original byte column.
    pub point: Point,
    /// Cumulative charged work across all helpers.
    pub work: u64,
}

/// A private invocation failure. It contains no partial syntax or query result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// Failure classification.
    pub kind: RefusalKind,
    /// Operation at the first refusal.
    pub phase: Phase,
    /// Original source byte at the first refusal.
    pub byte: u32,
    /// Original source Point at the first refusal.
    pub point: Point,
    /// Work spent before refusal.
    pub work: u64,
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} during {:?} at {}:{} (byte {}, work {})",
            self.kind, self.phase, self.point.0, self.point.1, self.byte, self.work
        )
    }
}
impl std::error::Error for Refusal {}

pub(crate) mod sealed {
    pub(crate) trait Sealed {
        fn bind_source(&self, _source: std::sync::Arc<crate::parse::encoding::SourceMap>) {}
        fn bind_lines(&self, _lines: std::sync::Arc<crate::tree::Lines>) {}
        /// Only the source owner's lexical view can contain decoded FF atoms.
        fn decoded_atoms(&self) -> bool {
            false
        }
        fn observes_parse(&self) -> bool {
            false
        }
        fn advance_parse(&self, byte: u32) -> bool {
            self.advance_parse_in(super::Phase::Recognize, byte, 1)
        }
        // Finalization observes the raw EOF handoff, not its nullable replay.
        fn mark_parse_eof(&self, _error: bool) {}
        fn advance_parse_in(&self, _phase: super::Phase, _byte: u32, _decisions: usize) -> bool {
            true
        }
    }
}

/// A borrowed view of the same permission, optionally translating projected
/// lexer positions. Sealed: callers construct [`Invocation`], not new policies.
#[allow(private_bounds)] // Internal adapters bind coordinates without exposing SourceMap.
pub trait Control: sealed::Sealed {
    /// Charge before work. A false answer must abort the current helper.
    fn charge(&self, phase: Phase, byte: u32, work: usize) -> bool;
    /// Force a poll at an operation boundary, even with no intervening work.
    fn checkpoint(&self, phase: Phase, byte: u32) -> bool;
    /// First failure, shared by all borrowed views.
    fn failure(&self) -> Option<Refusal>;
    /// Refuse an engine limit or invalid input without publishing a partial value.
    fn refuse(&self, kind: RefusalKind, phase: Phase, byte: u32) -> bool;
}

impl dyn Control + '_ {
    /// The refusal a denied charge or checkpoint has already recorded.
    pub(crate) fn refusal(&self) -> Refusal {
        self.failure().unwrap_or(Refusal {
            kind: RefusalKind::Resource,
            phase: Phase::Input,
            byte: 0,
            point: (0, 0),
            work: 0,
        })
    }
}

/// Charge an optional permission; `None` is uncontrolled and always permits.
pub(crate) fn charge(control: Option<&dyn Control>, phase: Phase, byte: u32, work: usize) -> bool {
    control.is_none_or(|control| control.charge(phase, byte, work))
}

/// Poll an optional permission at an operation boundary; `None` always permits.
pub(crate) fn checkpoint(control: Option<&dyn Control>, phase: Phase, byte: u32) -> bool {
    control.is_none_or(|control| control.checkpoint(phase, byte))
}

/// Stable sort under a permission: the standard-library sort cannot be
/// preempted, so comparison-scale work is charged before it and permission
/// is polled on both sides of it.
pub(crate) fn sort_charged<T, K: Ord>(
    values: &mut [T],
    key: impl FnMut(&T) -> K,
    control: Option<&dyn Control>,
    phase: Phase,
    byte: u32,
) -> bool {
    let levels = values.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    if !charge(control, phase, byte, values.len().saturating_mul(levels))
        || !checkpoint(control, phase, byte)
    {
        return false;
    }
    values.sort_by_key(key);
    checkpoint(control, phase, byte)
}

/// An explicit borrowed permission, shared by byte loops and configuration walks.
/// Iterator exhaustion on denial is never acceptance: callers check `denied`
/// or force a publication checkpoint before exposing their result.
#[derive(Clone, Copy)]
pub(crate) struct Work<'a> {
    control: Option<&'a dyn Control>,
    phase: Phase,
    raw_unicode: bool,
    /// The caller found nothing else at this position and asks the scanner for
    /// its own end verdict. One row datum opts into answering it.
    exhausted: bool,
}

impl<'a> Work<'a> {
    pub(crate) fn new(control: Option<&'a dyn Control>, phase: Phase) -> Self {
        Self {
            control,
            phase,
            raw_unicode: phase == Phase::Lex && !control.is_some_and(<dyn Control>::decoded_atoms),
            exhausted: false,
        }
    }
    /// The same permission, marking an exhausted request.
    pub(crate) fn exhausted(control: Option<&'a dyn Control>, phase: Phase) -> Self {
        Self {
            exhausted: true,
            ..Self::new(control, phase)
        }
    }
    pub(crate) fn is_exhausted(self) -> bool {
        self.exhausted
    }
    /// Charged byte walk shared by ordinary and exact DFA consumers.
    pub(crate) fn atoms<'b>(
        self,
        bytes: &'b [u8],
        start: usize,
    ) -> impl Iterator<Item = (usize, u8)> + use<'a, 'b> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let value = *bytes.get(at)?;
            self.tick(start + at)?;
            if self.raw_unicode && value == 0xff {
                return None;
            }
            at += 1;
            Some((start + at, value))
        })
    }
    pub(crate) fn allowed(self, byte: usize) -> bool {
        self.control
            .is_none_or(|c| c.charge(self.phase, u32::try_from(byte).unwrap_or(u32::MAX), 1))
    }
    pub(crate) fn tick(self, byte: usize) -> Option<()> {
        self.allowed(byte).then_some(())
    }
    /// `units` ticks charged at once at `byte` (a skipped run of plain bytes).
    pub(crate) fn ticks(self, byte: usize, units: usize) -> Option<()> {
        self.control
            .is_none_or(|c| c.charge(self.phase, u32::try_from(byte).unwrap_or(u32::MAX), units))
            .then_some(())
    }
    pub(crate) fn require(self, byte: usize, units: usize) -> Result<(), Refusal> {
        if let Some(control) = self.control
            && !control.charge(self.phase, u32::try_from(byte).unwrap_or(u32::MAX), units)
        {
            return Err(control.refusal());
        }
        Ok(())
    }

    pub(crate) fn require_checkpoint(self, byte: usize) -> Result<(), Refusal> {
        if let Some(control) = self.control
            && !control.checkpoint(self.phase, u32::try_from(byte).unwrap_or(u32::MAX))
        {
            return Err(control.refusal());
        }
        Ok(())
    }
    pub(crate) fn finish(self, byte: usize) -> bool {
        self.control
            .is_none_or(|c| c.checkpoint(self.phase, u32::try_from(byte).unwrap_or(u32::MAX)))
    }
    pub(crate) fn denied(self) -> bool {
        self.control.is_some_and(|c| c.failure().is_some())
    }
    /// No permission is attached: charges are unobservable, so a loop may
    /// take an equivalent uncharged shortcut (`scan::guard` first-byte index).
    pub(crate) fn free(self) -> bool {
        self.control.is_none()
    }
    pub(crate) fn control(self) -> Option<&'a dyn Control> {
        self.control
    }
    pub(crate) fn rows<T>(self, rows: &[T], byte: usize) -> impl Iterator<Item = &T> {
        rows.iter().take_while(move |_| self.allowed(byte))
    }
    pub(crate) fn bytes(self, src: &[u8], start: usize, end: usize) -> impl Iterator<Item = &u8> {
        src[start..end]
            .iter()
            .enumerate()
            .take_while(move |(i, _)| self.allowed(start + i))
            .map(|(_, b)| b)
    }
    pub(crate) fn rposition(
        self,
        src: &[u8],
        start: usize,
        end: usize,
        predicate: impl Fn(u8) -> bool,
    ) -> Option<usize> {
        for at in (start..end).rev() {
            self.tick(at)?;
            if predicate(src[at]) {
                return Some(at);
            }
        }
        None
    }
    pub(crate) fn equal(self, a: &[u8], b: &[u8], byte: usize, folded: bool) -> bool {
        if a.len() != b.len() {
            return false;
        }
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            if !self.allowed(byte + i)
                || if folded {
                    !a.eq_ignore_ascii_case(b)
                } else {
                    a != b
                }
            {
                return false;
            }
        }
        !self.denied()
    }
    pub(crate) fn has(self, bytes: &[u8], byte: usize, needle: u8) -> bool {
        self.rows(bytes, byte).any(|b| *b == needle)
    }
    pub(crate) fn starts(self, src: &[u8], byte: usize, text: &[u8]) -> bool {
        if !self.allowed(byte) {
            return false;
        }
        byte.checked_add(text.len())
            .and_then(|end| src.get(byte..end))
            .is_some_and(|prefix| self.equal(prefix, text, byte, false))
    }
}

/// Stack-owned state, shared only by explicit borrows. No ambient thread state,
/// daemon or resettable helper budget is part of this permission.
type ProgressCallback<'a> = &'a mut dyn FnMut(&Progress) -> bool;

enum Location {
    Source(std::sync::Arc<crate::parse::encoding::SourceMap>),
    Lines(std::sync::Arc<crate::tree::Lines>),
}

/// One caller-owned operation with optional limits and progress callbacks.
pub struct Invocation<'a> {
    is_unobserved: bool,
    has_callback: bool,
    poll_needs_progress: bool,
    remaining: Cell<u64>,
    spent: Cell<u64>,
    since_poll: Cell<usize>,
    cancellation: Option<&'a AtomicUsize>,
    deadline: Option<Instant>,
    callback: RefCell<Option<ProgressCallback<'a>>>,
    parse_work: Option<Cell<usize>>,
    parse_error_at_end: Cell<bool>,
    logger: Option<&'a dyn Fn(&Progress)>,
    failure: Cell<Option<Refusal>>,
    location: RefCell<Option<Location>>,
}

impl<'a> Invocation<'a> {
    /// A finite allowance shared across decoding, recognition and publication.
    #[must_use]
    pub fn new(fuel: u64) -> Self {
        Self {
            is_unobserved: fuel == u64::MAX,
            has_callback: false,
            poll_needs_progress: false,
            remaining: Cell::new(fuel),
            spent: Cell::new(0),
            since_poll: Cell::new(0),
            cancellation: None,
            deadline: None,
            callback: RefCell::new(None),
            parse_work: None,
            parse_error_at_end: Cell::new(false),
            logger: None,
            failure: Cell::new(None),
            location: RefCell::new(None),
        }
    }
    /// No caller fuel limit; finite engine representation limits still apply.
    #[must_use]
    pub fn unlimited() -> Self {
        Self::new(u64::MAX)
    }
    /// Observe the caller-owned flag with relaxed atomic loads.
    #[must_use]
    pub fn with_cancellation(mut self, flag: &'a AtomicUsize) -> Self {
        self.cancellation = Some(flag);
        self.is_unobserved = false;
        self
    }
    /// Set an absolute deadline; helpers never renew it.
    #[must_use]
    pub fn with_deadline(mut self, deadline: Instant) -> Self {
        self.deadline = Some(deadline);
        self.is_unobserved = false;
        self
    }
    /// A false callback answer permanently refuses this invocation.
    #[must_use]
    pub fn with_progress(mut self, callback: &'a mut dyn FnMut(&Progress) -> bool) -> Self {
        self.callback = RefCell::new(Some(callback));
        self.parse_work = None;
        self.has_callback = true;
        self.poll_needs_progress = true;
        self.is_unobserved = false;
        self
    }
    /// Use recognition steps rather than private permission polls for progress.
    #[doc(hidden)]
    #[must_use]
    pub fn with_parser_progress(mut self, callback: &'a mut dyn FnMut(&Progress) -> bool) -> Self {
        self.callback = RefCell::new(Some(callback));
        self.parse_work = Some(Cell::new(0));
        self.has_callback = true;
        self.poll_needs_progress = self.logger.is_some();
        self.is_unobserved = false;
        self
    }
    /// Observe bounded internal permission polls, not public parser notifications.
    #[must_use]
    pub fn with_logger(mut self, logger: &'a dyn Fn(&Progress)) -> Self {
        self.logger = Some(logger);
        self.poll_needs_progress = true;
        self.is_unobserved = false;
        self
    }
    /// Total work charged so far; it cannot decrease.
    #[must_use]
    pub fn work(&self) -> u64 {
        self.spent.get()
    }
    /// The first refusal, if any.
    #[must_use]
    pub fn failure(&self) -> Option<Refusal> {
        self.failure.get()
    }
    /// Final publication poll at the bound source's end. Adapters write side
    /// effects, such as DOT output, only after it passes.
    #[doc(hidden)]
    pub fn checkpoint_source_end(&self) -> bool {
        let end = self.location.borrow().as_ref().map_or(0, |loc| match loc {
            Location::Source(map) => u32::try_from(map.lexical().len()).unwrap_or(u32::MAX),
            Location::Lines(lines) => lines.end,
        });
        self.checkpoint(Phase::Publish, end)
    }

    pub(crate) fn set_source(&self, map: std::sync::Arc<crate::parse::encoding::SourceMap>) {
        *self.location.borrow_mut() = Some(Location::Source(map));
    }
    /// True when no limit or observer can change a charge's answer.
    ///
    /// The fast path skips the source-map point lookup that every observed
    /// charge needs; an unlimited invocation with no deadline, cancellation,
    /// progress callback, logger or recorded failure has nothing to report.
    #[inline]
    fn unobserved(&self) -> bool {
        self.is_unobserved && self.failure.get().is_none()
    }
    /// Account work without computing a progress point or polling.
    fn charge_work(&self, work: usize) {
        let work = u64::try_from(work).unwrap_or(u64::MAX);
        self.remaining
            .set(self.remaining.get().saturating_sub(work));
        self.spent.set(self.spent.get().saturating_add(work));
    }
    fn progress(&self, phase: Phase, byte: u32) -> Progress {
        let (byte, point) = match self.location.borrow().as_ref() {
            None => (byte, (0, byte)),
            Some(Location::Lines(lines)) => (byte, lines.point(byte)),
            Some(Location::Source(map)) if matches!(phase, Phase::Query | Phase::Reconcile) => {
                (byte, map.original_point(byte))
            }
            Some(Location::Source(map)) => map.lexical_location(byte),
        };
        Progress {
            phase,
            byte,
            point,
            work: self.spent.get(),
        }
    }
    fn fail(&self, kind: RefusalKind, progress: Progress) -> bool {
        if self.failure.get().is_none() {
            self.failure.set(Some(Refusal {
                kind,
                phase: progress.phase,
                byte: progress.byte,
                point: progress.point,
                work: progress.work,
            }));
        }
        false
    }
    fn cancelled(&self) -> Option<RefusalKind> {
        if self
            .cancellation
            .is_some_and(|flag| flag.load(Ordering::Relaxed) != 0)
        {
            Some(RefusalKind::Cancelled)
        } else if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            Some(RefusalKind::Timeout)
        } else {
            None
        }
    }
    fn poll_lazy(&self, progress: &mut impl FnMut() -> Progress) -> bool {
        if self.failure.get().is_some() {
            return false;
        }
        if let Some(kind) = self.cancelled() {
            return self.fail(kind, progress());
        }
        if !self.poll_needs_progress {
            return true;
        }
        let event = progress();
        if let Some(logger) = self.logger {
            logger(&event);
        }
        if self.parse_work.is_none() {
            if self.has_callback {
                self.notify(event)
            } else if let Some(kind) = self.cancelled() {
                self.fail(kind, event)
            } else {
                self.failure.get().is_none()
            }
        } else if let Some(kind) = self.cancelled() {
            self.fail(kind, event)
        } else {
            self.failure.get().is_none()
        }
    }
    fn notify(&self, progress: Progress) -> bool {
        let permitted = match self.callback.try_borrow_mut() {
            Ok(mut callback) => callback.as_mut().is_none_or(|callback| callback(&progress)),
            Err(_) => false,
        };
        // Cancellation requested by a callback, or by a logger that sets the
        // cancellation flag or outruns the deadline, applies before publication.
        if let Some(kind) = self.cancelled() {
            return self.fail(kind, progress);
        }
        if !permitted {
            return self.fail(RefusalKind::Callback, progress);
        }
        self.failure.get().is_none()
    }
    pub(crate) fn charge_input(&self, phase: Phase, byte: u32, point: Point, work: usize) -> bool {
        self.charge_at(
            || Progress {
                phase,
                byte,
                point,
                work: self.spent.get(),
            },
            work,
            false,
        )
    }
    pub(crate) fn checkpoint_input(&self, phase: Phase, byte: u32, point: Point) -> bool {
        self.charge_at(
            || Progress {
                phase,
                byte,
                point,
                work: self.spent.get(),
            },
            1,
            true,
        )
    }
    pub(crate) fn refuse_input(
        &self,
        kind: RefusalKind,
        phase: Phase,
        byte: u32,
        point: Point,
    ) -> bool {
        self.fail(
            kind,
            Progress {
                phase,
                byte,
                point,
                work: self.spent.get(),
            },
        )
    }
    /// `progress` reports the current work; it is evaluated only to poll or fail.
    fn charge_at(&self, progress: impl Fn() -> Progress, work: usize, force: bool) -> bool {
        const WORK_PER_PERMISSION_POLL: usize = 256;
        if self.failure.get().is_some() {
            return false;
        }
        let work64 = u64::try_from(work).unwrap_or(u64::MAX);
        let remaining = self.remaining.get();
        if remaining < work64 {
            return self.fail(RefusalKind::Fuel, progress());
        }
        let since = self.since_poll.get();
        if !force && work < WORK_PER_PERMISSION_POLL - since {
            self.remaining.set(remaining - work64);
            self.spent.set(self.spent.get().saturating_add(work64));
            self.since_poll.set(since + work);
            return true;
        }
        // A logger can bind another source between polls of the same charge.
        let mut origin = None;
        let mut current = || {
            let mut event = *origin.get_or_insert_with(&progress);
            event.work = self.spent.get();
            event
        };
        let mut left = work;
        while left != 0 {
            let step = left.min(WORK_PER_PERMISSION_POLL - self.since_poll.get());
            self.remaining.set(self.remaining.get() - step as u64);
            self.spent.set(self.spent.get().saturating_add(step as u64));
            self.since_poll.set(self.since_poll.get() + step);
            left -= step;
            if self.since_poll.get() == WORK_PER_PERMISSION_POLL {
                self.since_poll.set(0);
                if !self.poll_lazy(&mut current) {
                    return false;
                }
            }
        }
        if force {
            self.since_poll.set(0);
            self.poll_lazy(&mut current)
        } else {
            true
        }
    }
}
impl sealed::Sealed for Invocation<'_> {
    fn observes_parse(&self) -> bool {
        self.parse_work.is_some()
    }

    fn mark_parse_eof(&self, error: bool) {
        self.parse_error_at_end.set(error);
    }

    fn advance_parse_in(&self, phase: Phase, byte: u32, decisions: usize) -> bool {
        // A recognition action or a complete balancing pass checks once.
        const DECISIONS_PER_NOTIFICATION: usize = 100;
        let Some(work) = &self.parse_work else {
            return true;
        };
        let next = work.get().saturating_add(decisions);
        if next < DECISIONS_PER_NOTIFICATION {
            work.set(next);
            return true;
        }
        work.set(0);
        let phase = if phase == Phase::Publish && self.parse_error_at_end.get() {
            Phase::Recover
        } else {
            phase
        };
        let progress = self.progress(phase, byte);
        if self.failure.get().is_some() {
            return false;
        }
        if let Some(kind) = self.cancelled() {
            return self.fail(kind, progress);
        }
        self.notify(progress)
    }
    fn bind_source(&self, source: std::sync::Arc<crate::parse::encoding::SourceMap>) {
        self.set_source(source);
    }
    fn bind_lines(&self, lines: std::sync::Arc<crate::tree::Lines>) {
        *self.location.borrow_mut() = Some(Location::Lines(lines));
    }
}
impl Control for Invocation<'_> {
    fn charge(&self, phase: Phase, byte: u32, work: usize) -> bool {
        if self.unobserved() {
            self.charge_work(work);
            return true;
        }
        self.charge_at(|| self.progress(phase, byte), work, false)
    }
    fn checkpoint(&self, phase: Phase, byte: u32) -> bool {
        if self.unobserved() {
            self.charge_work(1);
            return true;
        }
        self.charge_at(|| self.progress(phase, byte), 1, true)
    }
    fn failure(&self) -> Option<Refusal> {
        self.failure.get()
    }
    fn refuse(&self, kind: RefusalKind, phase: Phase, byte: u32) -> bool {
        self.fail(kind, self.progress(phase, byte))
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    #[test]
    fn observed_invocation_modes_match_unobserved_work_and_refusal_contracts() {
        // 1. Unlimited vs cancellation (unset) vs future deadline: identical work accounting.
        let cancel = AtomicUsize::new(0);
        let unlimited = Invocation::unlimited();
        let with_cancel = Invocation::unlimited().with_cancellation(&cancel);
        let with_deadline =
            Invocation::unlimited().with_deadline(Instant::now() + Duration::from_secs(61));
        let log_count = Cell::new(0usize);
        let logger = |_p: &Progress| {
            log_count.set(log_count.get() + 1);
        };
        let with_logger = Invocation::unlimited().with_logger(&logger);
        let cb_count = Cell::new(0usize);
        let mut progress_cb = |_p: &Progress| {
            cb_count.set(cb_count.get() + 1);
            true
        };
        let with_progress = Invocation::unlimited().with_progress(&mut progress_cb);

        for i in 0..1024u32 {
            assert!(unlimited.charge(Phase::Recognize, i, 3));
            assert!(with_cancel.charge(Phase::Recognize, i, 3));
            assert!(with_deadline.charge(Phase::Recognize, i, 3));
            assert!(with_logger.charge(Phase::Recognize, i, 3));
            assert!(with_progress.charge(Phase::Recognize, i, 3));
        }
        assert!(unlimited.checkpoint(Phase::Publish, 1024));
        assert!(with_cancel.checkpoint(Phase::Publish, 1024));
        assert!(with_deadline.checkpoint(Phase::Publish, 1024));
        assert!(with_logger.checkpoint(Phase::Publish, 1024));
        assert!(with_progress.checkpoint(Phase::Publish, 1024));

        assert_eq!(unlimited.work(), with_cancel.work());
        assert_eq!(unlimited.work(), with_deadline.work());
        assert_eq!(unlimited.work(), with_logger.work());
        assert_eq!(unlimited.work(), with_progress.work());
        assert!(log_count.get() > 0);
        assert_eq!(log_count.get(), cb_count.get());
        assert!(unlimited.failure().is_none());
        assert!(with_cancel.failure().is_none());
        assert!(with_deadline.failure().is_none());
        assert!(with_logger.failure().is_none());
        assert!(with_progress.failure().is_none());

        // 2. Setting cancellation flag produces sticky RefusalKind::Cancelled.
        cancel.store(1, Ordering::Relaxed);
        assert!(!with_cancel.checkpoint(Phase::Lex, 1025));
        assert_eq!(
            with_cancel.failure().expect("cancelled refusal").kind,
            RefusalKind::Cancelled
        );
        cancel.store(0, Ordering::Relaxed);
        assert!(!with_cancel.charge(Phase::Lex, 1026, 1));
        assert_eq!(
            with_cancel.failure().expect("sticky refusal").kind,
            RefusalKind::Cancelled
        );

        // 3. Fuel exhaustion produces sticky RefusalKind::Fuel.
        let low_fuel = Invocation::new(10);
        assert!(low_fuel.charge(Phase::Recognize, 0, 10));
        assert!(!low_fuel.charge(Phase::Recognize, 1, 1));
        assert_eq!(
            low_fuel.failure().expect("fuel refusal").kind,
            RefusalKind::Fuel
        );

        // 4. Progress callback returning false produces sticky RefusalKind::Callback.
        let mut deny = |_p: &Progress| false;
        let denied = Invocation::unlimited().with_progress(&mut deny);
        assert!(!denied.checkpoint(Phase::Publish, 0));
        assert_eq!(
            denied.failure().expect("callback refusal").kind,
            RefusalKind::Callback
        );
    }
}
