//! A masked walk's reachability search stays within its budget and shares
//! confirmed answers on `ReachMemo` without colliding with `reaches_accept`.
use super::{
    DEAD, LexTables, ReachMemo, UnifiedAccept, UnifiedDfa, UnifiedDfaPartition, accept_reachable,
};
use crate::control::{Invocation, Phase, Work};

fn dead_loop_tables() -> LexTables {
    let partition = UnifiedDfaPartition {
        state_count: 2,
        transitions: vec![1, 1, 1, 1],
        skips: vec![false; 4],
        accept_index: vec![0, 0, 0],
        ..Default::default()
    };
    LexTables {
        class_count: 2,
        unified: UnifiedDfa {
            partitions: vec![partition],
            mode_bitsets: vec![1],
            mode_words: 1,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn search_gives_up_before_scanning_more_mode_words_than_its_budget() {
    let mut mode_bitsets = vec![0; 2048];
    mode_bitsets[0] = 1;
    mode_bitsets[1024] = 2;
    let partition = UnifiedDfaPartition {
        state_count: 2,
        transitions: vec![0, 1, DEAD, DEAD],
        skips: vec![false; 4],
        accept_index: vec![0, 0, 1024],
        accepts: (1..=1024)
            .map(|symbol| UnifiedAccept {
                symbol,
                precedence: 0,
                order: symbol,
                mode_bitset_id: 1,
                flags: UnifiedAccept::FLAG_START_CTX,
            })
            .collect(),
        ..Default::default()
    };
    let t = LexTables {
        class_count: 2,
        unified: UnifiedDfa {
            partitions: vec![partition],
            mode_bitsets,
            mode_words: 1024,
            ..Default::default()
        },
        ..Default::default()
    };
    let work = Work::new(None, Phase::Lex);
    assert_eq!(
        accept_reachable(&t, 0, 0, UnifiedAccept::FLAG_START_CTX, 0, 2048, 256, work),
        Some(true)
    );
}

#[test]
fn budget_bailout_is_not_cached_across_reach_memo_calls() {
    let t = dead_loop_tables();
    let mut memo = ReachMemo::default();

    let inv1 = Invocation::unlimited();
    assert_eq!(
        memo.walk_accept_reachable(
            &t,
            0,
            0,
            UnifiedAccept::FLAG_START_CTX,
            0,
            1,
            0,
            Work::new(Some(&inv1), Phase::Lex),
        ),
        Some(true)
    );
    assert_eq!(inv1.work(), 0);

    let inv2 = Invocation::unlimited();
    assert_eq!(
        memo.walk_accept_reachable(
            &t,
            0,
            0,
            UnifiedAccept::FLAG_START_CTX,
            0,
            100,
            0,
            Work::new(Some(&inv2), Phase::Lex),
        ),
        Some(false)
    );
    assert!(inv2.work() > 1);
}

#[test]
fn confirmed_unreachable_state_is_cached_for_one_tick_reuse() {
    let t = dead_loop_tables();
    let mut memo = ReachMemo::default();

    let inv1 = Invocation::unlimited();
    assert_eq!(
        memo.walk_accept_reachable(
            &t,
            0,
            0,
            UnifiedAccept::FLAG_START_CTX,
            0,
            100,
            0,
            Work::new(Some(&inv1), Phase::Lex),
        ),
        Some(false)
    );
    assert!(inv1.work() > 1);

    let inv2 = Invocation::unlimited();
    assert_eq!(
        memo.walk_accept_reachable(
            &t,
            0,
            0,
            UnifiedAccept::FLAG_START_CTX,
            0,
            100,
            0,
            Work::new(Some(&inv2), Phase::Lex),
        ),
        Some(false)
    );
    assert_eq!(inv2.work(), 1);
}

#[test]
fn reaches_accept_and_walk_accept_reachable_keep_separate_caches_across_skips() {
    let partition = UnifiedDfaPartition {
        state_count: 2,
        transitions: vec![1, DEAD, DEAD, DEAD],
        skips: vec![true, false, false, false],
        accept_index: vec![0, 0, 1],
        accepts: vec![UnifiedAccept {
            symbol: 1,
            precedence: 0,
            order: 1,
            mode_bitset_id: 0,
            flags: UnifiedAccept::FLAG_START_CTX,
        }],
        ..Default::default()
    };
    let t = LexTables {
        class_count: 2,
        unified: UnifiedDfa {
            partitions: vec![partition],
            mode_bitsets: vec![1],
            mode_words: 1,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut memo = ReachMemo::default();
    assert!(!memo.reaches_accept(
        &t,
        0,
        0,
        UnifiedAccept::FLAG_START_CTX,
        0,
        (Work::new(None, Phase::Lex), 0),
    ));
    assert_eq!(
        memo.walk_accept_reachable(
            &t,
            0,
            0,
            UnifiedAccept::FLAG_START_CTX,
            0,
            100,
            0,
            Work::new(None, Phase::Lex),
        ),
        Some(true)
    );

    let mut reverse = ReachMemo::default();
    assert_eq!(
        reverse.walk_accept_reachable(
            &t,
            0,
            0,
            UnifiedAccept::FLAG_START_CTX,
            0,
            100,
            0,
            Work::new(None, Phase::Lex),
        ),
        Some(true)
    );
    assert!(!reverse.reaches_accept(
        &t,
        0,
        0,
        UnifiedAccept::FLAG_START_CTX,
        0,
        (Work::new(None, Phase::Lex), 0),
    ));
}
