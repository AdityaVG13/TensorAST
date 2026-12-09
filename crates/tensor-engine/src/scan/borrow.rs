//! Where a zero-width external token sits, and how often it may answer.
//!
//! A row's `skip` normally moves the token start, as a reference scanner's
//! skipped trivia does, so an answer that consumes nothing sits *after* the
//! trivia. A row whose skip only looks ahead (`Entry::peek`) reports the
//! *unskipped* cursor instead. Which side a row lands on is a row datum, never
//! a consequence of the primitive kind:
//!
//! * `peek`: PHP `_eof` (an `eof` row) and every nullable `pattern` row (PHP
//!   and Perl `_automatic_semicolon`, Haskell `_cond_*`, C# `_optional_semi`).
//!   Oracle `<?php echo 1; ?>\n`: `text_interpolation` ends at 16, the closing
//!   tag's end, although the row's `skip` looked past the trailing LF.
//! * default: every other row, e.g. Perl's `eof` `_automatic_semicolon`, YAML
//!   `_eof`, Haskell layout. Oracle Perl `clean-error-forest.pl`
//!   (`for ($i=0,$j=0; $j<4; $j++) { }\n`): `block 28..32` owns the trailing
//!   break.
//!
//! An empty match makes no progress, so a row that is a pure function of the
//! cursor has one answer per cursor: repeating it is the same observation, and
//! the caller is better served by internal lexing. Rows with a layout context or
//! a state effect stay admissible, because their repetition is state-driven and
//! only the parser can tell the repetitions apart (scala `_outdent` per level).
use super::{Context, Entry, Matched, Primitive, ScanState, TagAction};

/// How many distinct zero-width answers one cursor may record. A cursor
/// collects at most one answer per `peek` row its valid sets admit there
/// (bash's `_empty_value`/`_concat` pair is the observed case); a full set
/// drops its oldest entry rather than refusing a first answer.
const ANSWERED: usize = 8;

/// The rows that already answered zero-width at the current cursor.
///
/// Refusal is per (cursor, row): two keyed empty rows can alternate at one
/// cursor, and a one-slot record let them answer forever. A different cursor
/// starts an empty set, so the record is bounded by one cursor's row count; a
/// full set drops its oldest answer (unreachable in the shipped data) rather
/// than refusing a first answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) struct Answered {
    rows: [Option<(u32, u32)>; ANSWERED],
}

impl Answered {
    pub(super) fn relocate(&mut self, f: impl Fn(u32) -> Option<u32>) -> bool {
        for (byte, _) in self.rows.iter_mut().flatten() {
            let Some(mapped) = f(*byte) else {
                return false;
            };
            *byte = mapped;
        }
        true
    }

    fn holds(&self, key: (u32, u32)) -> bool {
        self.rows.iter().flatten().any(|held| *held == key)
    }

    fn at_cursor(&self, cursor: u32) -> bool {
        self.rows.iter().flatten().any(|held| held.0 == cursor)
    }

    fn record(&mut self, key: (u32, u32)) {
        if self.holds(key) {
            return;
        }
        if let Some(slot) = self.rows.iter_mut().find(|slot| slot.is_none()) {
            *slot = Some(key);
        } else {
            self.rows.rotate_left(1);
            self.rows[ANSWERED - 1] = Some(key);
        }
    }
}

/// The position a match that consumed no bytes reports: the unskipped cursor.
/// `None` when the match consumed bytes, when the row owns a `lead` (whose
/// consumed prefix stays outside the token by contract), or when its row does
/// not `peek`, so its skip moved the token start.
pub(super) fn position(entry: &Entry, found: Matched, pos: usize) -> Option<usize> {
    (found.start == found.end && found.start != pos && entry.lead.is_none() && entry.peek)
        .then_some(pos)
}

/// The cursor-and-row key of a repeatable-observation token, or `None` when the
/// token may legitimately answer again. A row with a layout context is driven
/// by state this snapshot cannot see (scala `_outdent` per level), so its
/// repetition stays admissible. `found` is the committed match, so the key is
/// the cursor the parser actually receives.
pub(super) fn key(entry: &Entry, found: Matched, index: usize) -> Option<(u32, u32)> {
    let raw_body = matches!(
        entry.primitive,
        Primitive::Tag {
            action: TagAction::Raw,
            ..
        }
    );
    (found.start == found.end && entry.context == Context::default() && (entry.peek || raw_body))
        .then_some((u32::try_from(found.start).ok()?, u32::try_from(index).ok()?))
}

/// The record carried into the successor snapshot: a new cursor forgets the
/// old answers, a keyed answer joins the current set, and an unkeyed answer
/// leaves it alone (same cursor, nothing repeated).
pub(super) fn advance(prior: Answered, at: u32, key: Option<(u32, u32)>) -> Answered {
    let mut next = if prior.at_cursor(at) {
        prior
    } else {
        Answered::default()
    };
    if let Some(key) = key {
        next.record(key);
    }
    next
}

/// Whether `next` is the observation `state` already produced: the same row at
/// the same cursor, committing nothing else. A commit with any other effect
/// leaves the duplicate admissible.
pub(super) fn repeated(state: &ScanState, next: &ScanState, key: Option<(u32, u32)>) -> bool {
    key.is_some_and(|key| next == state && state.borrowed.holds(key))
}
