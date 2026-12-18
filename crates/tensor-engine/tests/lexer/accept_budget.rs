//! A masked walk's reachability search stays within its budget even when a
//! state carries many accepts with wide mode sets.
use super::{DEAD, LexTables, UnifiedAccept, UnifiedDfa, UnifiedDfaPartition, accept_reachable};
use crate::control::{Phase, Work};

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
