use crate::control::{Invocation, Phase, RefusalKind, Work};
use crate::parse::recovery::machine::{Arena, MergeEdge, StackValue};
use crate::states::PublicState;
use crate::tree::FLAG_EXTRA;

fn value(symbol: u16, flags: u8) -> StackValue {
    StackValue {
        state: 1,
        public: PublicState(0),
        symbol,
        span: (2, 3),
        flags,
        visible_weight: 1,
        contained_err: false,
        err_cost: 0,
        is_error_node: false,
        empty_end: None,
    }
}

#[test]
fn recovery_arena_shares_prefixes_and_preserves_non_extra_depth() {
    let mut arena = Arena::new(Work::new(None, Phase::Recover));
    let root = arena.push_stack(None, value(1, 0)).expect("root");
    let left = arena.push_stack(Some(root), value(2, 0)).expect("left");
    let right = arena
        .push_stack(Some(root), value(3, FLAG_EXTRA))
        .expect("right extra");
    assert_eq!(arena.stack(left).parent, Some(root));
    assert_eq!(arena.stack(left).depth_non_extra, 2);
    assert_eq!(arena.stack(right).parent, Some(root));
    assert_eq!(arena.stack(right).depth_non_extra, 1);
    let first = arena.push_journal(None, 3, 1u8).expect("shared journal");
    let second = arena.push_journal(Some(first), 3, 2).expect("left journal");
    let third = arena
        .push_journal(Some(first), 3, 3)
        .expect("right journal");
    let edge = arena
        .push_merge(
            MergeEdge {
                left: second,
                right: third,
            },
            3,
        )
        .expect("merge");
    assert_eq!(arena.journal(arena.merge(edge).left).parent, Some(first));
    assert_eq!(arena.journal(arena.merge(edge).right).parent, Some(first));
}

#[test]
fn recovery_parents_skip_plain_extras_but_preserve_repairs_and_forks() {
    let mut arena = Arena::<u8>::new(Work::new(None, Phase::Recover));
    let root = arena.push_stack(None, value(1, 0)).expect("root");
    let mut tip = root;
    for _ in 0..256 {
        let next = arena
            .push_stack(Some(tip), value(2, FLAG_EXTRA))
            .expect("padding");
        assert_eq!(arena.stack(next).parent, Some(tip));
        assert_eq!(arena.stack(next).recovery_parent, Some(root));
        tip = next;
    }
    let mut repair = value(3, FLAG_EXTRA);
    repair.err_cost = 1;
    repair.is_error_node = true;
    let error = arena.push_stack(Some(tip), repair).expect("error");
    let pad = arena
        .push_stack(Some(error), value(2, FLAG_EXTRA))
        .expect("extra");
    let repaired = arena.push_stack(Some(pad), value(4, 0)).expect("repaired");
    let other = arena.push_stack(Some(tip), value(4, 0)).expect("fork");
    assert_eq!(arena.stack(repaired).recovery_parent, Some(error));
    assert_eq!(arena.stack(repaired).parent, Some(pad));
    assert_eq!(arena.stack(other).recovery_parent, Some(root));
    assert_eq!(arena.stack(error).recovery_parent, Some(root));
}

#[test]
fn recovery_arena_refusal_is_sticky_across_storage_paths() {
    let fuel = Invocation::new(1);
    let mut arena = Arena::new(Work::new(Some(&fuel), Phase::Recover));
    let root = arena
        .push_stack(None, value(1, 0))
        .expect("first push fits");
    let failure = arena
        .push_stack(Some(root), value(2, 0))
        .expect_err("second push must refuse");
    assert_eq!(failure.kind, RefusalKind::Fuel);
    assert_eq!(failure.phase, Phase::Recover);
    assert_eq!(arena.push_journal(None, 4, 0u8), Err(failure));
    assert_eq!(arena.push_island(None, 6), Err(failure));
    assert_eq!(arena.stack(root).value.symbol, 1);
}
