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

pub(super) fn record_admission(owner: usize, placement: super::frontier::NomineePlacement) {
    ACTIVE_STATS.with_borrow_mut(|slot| {
        if let Some(acc) = slot {
            acc.last_admission = Some((acc.rounds, owner, placement));
        }
    });
}

pub(super) fn record_pair(reused: bool) {
    ACTIVE_STATS.with_borrow_mut(|slot| {
        if let Some(acc) = slot {
            acc.checked_pairs += 1;
            acc.reused_pairs += usize::from(reused);
        }
    });
}

pub(super) fn record_round(width: usize) {
    ACTIVE_STATS.with_borrow_mut(|slot| {
        if let Some(acc) = slot {
            acc.rounds += 1;
            acc.multiple_live_rounds += usize::from(width > 1);
        }
    });
}

pub(in crate::parse::recovery) fn record_stats(stats: SessionStats) {
    ACTIVE_STATS.with_borrow_mut(|slot| {
        if let Some(acc) = slot.as_mut() {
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

#[test]
fn one_shared_history_does_not_get_rechecked_from_the_beginning() {
    let language = super::tests::compile_fixture(
        r#"{"name":"probe","rules":{"root":{"type":"SEQ","members":[
            {"type":"STRING","value":":"},
            {"type":"CHOICE","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]},
            {"type":"CHOICE","members":[{"type":"STRING","value":","},{"type":"STRING","value":";"}]},
            {"type":"STRING","value":"."}
        ]}}}"#,
        None,
    );
    let run = |length| {
        let source = format!(":ab{},.", ",b".repeat(length));
        let (tree, stats) = parse_with_stats(&language, source.as_bytes());
        assert!(tree.root().has_error());
        assert_eq!(tree.root().kind(), "root");
        assert!(stats.reused_pairs > 0, "{stats:?}");
        assert!(stats.reused_pairs < stats.checked_pairs, "{stats:?}");
        eprintln!(
            "{length} repeats: {} pairs, {} reused",
            stats.checked_pairs, stats.reused_pairs
        );
        stats.checked_pairs
    };
    let short = run(32);
    assert!(run(64) < short * 3);
    let (_, clean) = parse_with_stats(&language, b":a,.");
    assert_eq!((clean.checked_pairs, clean.reused_pairs), (0, 0));
}
