//! Derived row filters, built from the rows on first use, never written to
//! the language file and never compared. Each drops only rows that would
//! decline anyway, so a scan's result is identical:
//! - per-row first-byte sets: which bytes at a row's skipped start can begin
//!   a match (one bit test per row);
//! - per-mode candidate lists: the rows a valid-external set can ever make
//!   eligible, so an attempt walks those instead of every row of the grammar.
use super::{Entry, LayoutAction, Primitive, Skip};
use crate::derived::Derived;
use crate::lexer::{DEAD, LexTables};
use std::sync::OnceLock;

/// A 256-bit byte set; every bit set means "no constraint".
type Set = [u64; 4];
const ANY: Set = [u64::MAX; 4];

pub(super) type Starts = Derived<Box<[Head]>>;

/// A row's compact copy of what the candidate walk reads first. Entries are
/// large (about 1.5 KiB), so testing a declined row through its entry costs
/// several cache misses; its head is 40 bytes (haskell `perf_10k`: the
/// entry field loads were a third of `scan_core`'s own samples).
pub(super) struct Head {
    set: Set,
    pub(super) skip: Skip,
    /// An `align` layout row: its eligibility depends on the scan state.
    pub(super) align: bool,
}

impl Head {
    /// Whether the row can match with `byte` at its skipped start. The
    /// caller asks only when a byte exists (EOF matches are never filtered).
    pub(super) fn admits(&self, byte: u8) -> bool {
        self.set[usize::from(byte >> 6)] >> (byte & 63) & 1 == 1
    }
}

/// The head of row `index` (None past the rows).
pub(super) fn head<'a>(starts: &'a Starts, entries: &[Entry], index: usize) -> Option<&'a Head> {
    starts
        .get_or_init(|| {
            entries
                .iter()
                .map(|entry| Head {
                    set: row(entry),
                    skip: entry.skip,
                    align: matches!(
                        entry.primitive,
                        Primitive::Layout {
                            action: LayoutAction::Align,
                            ..
                        }
                    ),
                })
                .collect()
        })
        .get(index)
}

/// Per-mode candidate row lists, indexed by the parse table's valid-set id.
pub(super) type ModeRows = Derived<Box<[OnceLock<Box<[u16]>>]>>;

/// Rows `valid` (valid-set `mode` of `modes`) can make eligible in normal
/// lexing: a valid row, or an `align` layout row that `layout::eager` may
/// admit (no `open` row valid); minus rows whose `absent`/`present` guard
/// the set refuses. Everything else `scan_core` would skip for every state.
pub(super) fn mode_rows<'a>(
    lists: &'a ModeRows,
    entries: &[Entry],
    valid: &[bool],
    mode: usize,
    modes: usize,
) -> Option<&'a [u16]> {
    let lists = lists.get_or_init(|| (0..modes).map(|_| OnceLock::new()).collect());
    let on = |i: &usize| valid.get(*i) == Some(&true);
    let list = lists.get(mode)?.get_or_init(|| {
        let open = entries.iter().any(|e| {
            matches!(
                e.primitive,
                Primitive::Layout {
                    action: LayoutAction::Open,
                    ..
                }
            ) && on(&e.external)
        });
        (0..entries.len().min(usize::from(u16::MAX)))
            .filter(|&i| {
                let e = &entries[i];
                let align = !open
                    && matches!(
                        e.primitive,
                        Primitive::Layout {
                            action: LayoutAction::Align,
                            ..
                        }
                    );
                !e.context.recovery_from_caller
                    && (on(&e.external) || align || e.context.unconditional)
                    && !e.guard.absent.iter().any(on)
                    && (e.guard.present.is_empty() || e.guard.present.iter().any(on))
            })
            .map(|i| u16::try_from(i).unwrap_or(u16::MAX))
            .collect()
    });
    Some(list)
}

fn with(mut set: Set, byte: u8) -> Set {
    set[usize::from(byte >> 6)] |= 1 << (byte & 63);
    set
}

/// Bytes that leave `start` alive. Only valid as a constraint when the
/// pattern needs at least one byte (start not accepting, or a lead, which
/// must consume).
fn pattern(tables: &LexTables, start: u32) -> Set {
    (0..=255u8).fold([0; 4], |set, byte| {
        let class = tables.byte_class(byte);
        if tables.transition(start, class).0 == DEAD {
            set
        } else {
            with(set, byte)
        }
    })
}

fn firsts(strings: &[super::model::SmallBytes]) -> Set {
    strings
        .iter()
        .try_fold([0; 4], |set, s| s.first().map(|&b| with(set, b)))
        .unwrap_or(ANY)
}

/// A row's own matcher begins at the skipped start (`lexical::scan` and
/// `runs::pattern`); a lead must consume first, so it alone constrains.
fn row(entry: &Entry) -> Set {
    if let Some((tables, start)) = &entry.lead {
        return pattern(tables, *start);
    }
    match &entry.primitive {
        Primitive::Never | Primitive::Eof => [0; 4],
        Primitive::Literal { text, .. } => text.first().map_or(ANY, |&b| with([0; 4], b)),
        Primitive::Pattern { tables, start } if tables.accept(*start).is_none() => {
            pattern(tables, *start)
        }
        // A zero-width boundary (its pattern accepts only the empty string)
        // matches exactly at its skipped start, where `guard::accepts` then
        // needs some `followed_by` string to begin; with no "" among them, a
        // byte none of them starts with declines (haskell's `_cond_*` rows).
        Primitive::Pattern { tables, start } if pattern(tables, *start) == [0; 4] => {
            if entry.guard.follow.is_empty() {
                ANY
            } else {
                firsts(&entry.guard.follow)
            }
        }
        Primitive::QuoteRun {
            quote, length, end, ..
        } if !(*end && *length == 0) => with([0; 4], *quote),
        Primitive::Until { prefixes, .. } => firsts(prefixes),
        _ => ANY,
    }
}

/// Whether every scanner entry for `external` begins only on non-word,
/// non-whitespace bytes under a concrete first-byte constraint.
#[cfg(feature = "compiler")]
pub(super) fn non_word_external(entries: &[Entry], external: usize) -> bool {
    let mut seen = false;
    for entry in entries.iter().filter(|entry| entry.external == external) {
        seen = true;
        let set = row(entry);
        if matches!(entry.primitive, Primitive::Literal { word: true, .. })
            || set == [0; 4]
            || set == ANY
        {
            return false;
        }
        let admits_word_or_space = (0..=127u8).any(|byte| {
            (byte.is_ascii_alphanumeric() || byte == b'_' || byte.is_ascii_whitespace())
                && set[usize::from(byte >> 6)] >> (byte & 63) & 1 == 1
        });
        if admits_word_or_space {
            return false;
        }
    }
    seen
}
