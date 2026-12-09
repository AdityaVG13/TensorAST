//! Test-only session statistics hook (`parse_with_stats`) over the real recovery path.

use super::frontier::SessionStats;
use crate::language::Language;
use std::cell::RefCell;

thread_local! {
    static ACTIVE_STATS: RefCell<Option<SessionStats>> = const { RefCell::new(None) };
}

struct StatsGuard(Option<SessionStats>);

impl Drop for StatsGuard {
    fn drop(&mut self) {
        let prior = self.0.take();
        ACTIVE_STATS.with_borrow_mut(|slot| *slot = prior);
    }
}

pub(in crate::parse::recovery) fn record_stats(stats: SessionStats) {
    ACTIVE_STATS.with_borrow_mut(|slot| {
        if let Some(acc) = slot.as_mut() {
            acc.rounds += stats.rounds;
            acc.pops_emitted += stats.pops_emitted;
            acc.missing_emitted += stats.missing_emitted;
            acc.skips_emitted += stats.skips_emitted;
            acc.merges += stats.merges;
            acc.paused_retired += stats.paused_retired;
            acc.evictions += stats.evictions;
        }
    });
}

pub(super) fn parse_with_stats<'a>(
    language: &'a Language,
    source: &[u8],
) -> (crate::tree::Tree<'a>, SessionStats) {
    let prior = ACTIVE_STATS.with_borrow_mut(|slot| slot.replace(SessionStats::default()));
    let _guard = StatsGuard(prior);
    let tree = crate::parse::parse(language, source);
    let stats = ACTIVE_STATS
        .with_borrow_mut(Option::take)
        .unwrap_or_default();
    (tree, stats)
}
