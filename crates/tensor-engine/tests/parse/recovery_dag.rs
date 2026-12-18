//! Synthetic `<15`-token controls and unit tests for Invention 2 (`RecoveryDag`).

use super::dag::budget::{
    LOOKAHEAD_CONFIRM, MAX_ACTIVE_CLASSES, MAX_PACKED_EDGES, MAX_PRUNE_SPREAD,
    MIN_PURE_STRUCTURAL_SLOTS, STACK_VERIFY_DEPTH, active_beam_cap, max_packed_edges, pasts_cap,
    recovery_dag_active,
};
use super::dag::dominance::{
    EDGE_IN_ERROR, EDGE_LAYOUT_CROSSED, EDGE_PAUSED, JoinedSeedMask, RepairEdge, SavedErrorListId,
    cross_class_dominates, dominates, eof_short_tail_key, shallow_return_layout_blocked,
    strictly_dominates,
};
use super::dag::merge::{
    EquivalenceClass, RecoveryBucketKey, RecoveryDag, build_bucket_key,
    estimate_remaining_non_extra_tokens,
};
use super::dag::{better_exists_dag, condense_frontiers_dag, packed_handle_count};
use super::frontier::{
    Frontier, IslandCrossings, OriginSpan, Policy, SavedErrorFrame, SessionStats,
};
use super::machine::{Head, HeadPhase, Machine, Step};
use super::session::run;
use crate::control::{Invocation, Phase, RefusalKind, Work};
use crate::parse::deferred::{ProbeCursor, normal};
use crate::parse::input::Input;
use crate::table::StateId;

#[allow(clippy::too_many_arguments)]
fn make_edge(
    head: Head,
    cost: u32,
    missing_count: u16,
    confirmed_clean_shifts: u16,
    nodes: u32,
    pack_group: usize,
    owner: u16,
) -> RepairEdge {
    RepairEdge {
        head,
        cost,
        dynamic: 0,
        line_penalty: 0,
        visible_weight: 0,
        error_bytes: 0,
        missing_count,
        skipped_count: 0,
        confirmed_clean_shifts,
        stack_depth_non_extra: 1,
        owner,
        nodes,
        birth: u32::try_from(pack_group).expect("test group fits birth"),
        payload_idx: 0,
        pack_group,
        pack_pos: 0,
        saved_errors_head: None,
        joined_seeds: JoinedSeedMask::from_owner(usize::from(owner)),
        flags: 0,
        origin: None,
        halted_raw: None,
        public_leaf: None,
        contextual_end: None,
    }
}

fn make_frontier(head: Head, owner: usize, cost: u32, nodes: u32, birth: u32) -> Frontier {
    Frontier {
        head,
        owner,
        origin: None,
        cost,
        nodes,
        pops: 0,
        error_start: 0,
        stalls: 0,
        island_span: None,
        island_cost: 0,
        island_trees: 0,
        island_skips: 0,
        island_origin: ProbeCursor { pos: 0, snapshot: 0 },
        island_crossings: IslandCrossings::default(),
        alt: None,
        birth,
        pasts: Vec::new(),
        past_tags: Vec::new(),
        joined_seeds: Vec::new(),
        normal_path: normal::Path::default(),
        halted_raw: None,
        public_leaf: None,
        contextual_end: None,
        saved_errors: Vec::new(),
        swapped_at_merge: false,
        eof_substituted_skip: false,
    }
}

#[test]
fn journal_scoring_expires_repairs_and_keeps_branch_history() {
    let language = super::tests::fixture();
    let mut input = Input::with_ranges_and_control(&language, b"a", &[], None).unwrap();
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).unwrap();
    let super::machine::RecoveryOutcome::Continue(observed) = machine
        .apply(&mut input, seed, super::machine::Operator::Observe).unwrap()
    else { panic!("expected lookahead") };
    let look = observed.look.unwrap();
    let island = machine.arena.push_island(None, 0).unwrap();
    let skip = Step::Skip { look, island, extra: false };
    let shift = Step::Shift { look, target: 0, extra: false };
    let missing = Step::Missing {
        symbol: look.token.symbol, at: 0, source: 0, target: 0,
        from: observed.cursor, after: observed.cursor, leaf_body: false,
    };
    let mut head = seed;
    for step in [missing, shift, skip] {
        head.journal = Some(machine.arena.push_journal(head.journal, 0, step).unwrap());
    }
    let fork = head;
    let work = Work::new(None, Phase::Recover);
    for i in 1..=66 {
        head.journal = Some(machine.arena.push_journal(head.journal, 0, shift).unwrap());
        assert_eq!(
            super::dag::merge::journal_repair_metrics(&machine, head, work).unwrap(),
            (i.min(64), u16::from(i < 62), u16::from(i < 64)),
        );
    }
    head.journal = Some(machine.arena.push_journal(fork.journal, 0, Step::LeaveExtra).unwrap());
    assert_eq!(super::dag::merge::journal_repair_metrics(&machine, head, work).unwrap(), (0, 1, 1));
}

#[test]
fn packed_nominee_is_not_a_capacity_rejection() {
    use super::dag::budget::overflow_room;
    use super::dag::{ReturnAdmission, ReturnProgress};
    use super::frontier::NomineePlacement;

    let language = super::tests::fixture();
    let input = Input::with_ranges_and_control(&language, b"a", &[], None).unwrap();
    let (machine, head) = Machine::start(&language, None, input.recovery_start(0)).unwrap();
    let work = Work::new(None, Phase::Recover);
    let mut live = vec![make_frontier(head, 0, 500, 1, 0); overflow_room()];
    let first_new = live.len() - 1;
    let mut admission = ReturnAdmission::new(first_new, true);
    let first = make_frontier(head, 1, 500, 1, 1);
    assert_eq!(
        admission.offer_return(&machine, &mut live, first, false, work).unwrap(),
        NomineePlacement::Packed(first_new),
    );
    assert!(admission.represents(1));
    let second = make_frontier(head, 2, 500, 1, 2);
    assert_eq!(
        admission.offer_return(&machine, &mut live, second, true, work).unwrap(),
        NomineePlacement::AtCapacity,
    );
    assert!(!admission.represents(2));
    assert!(admission.progress() == ReturnProgress::Resumed);
    assert_eq!(live.len(), overflow_room());
    assert_eq!(live[first_new].alt.as_deref().unwrap().owner, 1);
}

#[test]
fn admission_preserves_distinct_histories() {
    use super::machine::{Operator, RecoveryOutcome};
    let language = super::tests::compile_fixture(
        r#"{"name":"observe","rules":{"prog":{"type":"STRING","value":"a"}}}"#,
        None,
    );
    let mut input = Input::with_ranges_and_control(&language, b"a", &[], None).unwrap();
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).unwrap();
    let RecoveryOutcome::Continue(observed) =
        machine.apply(&mut input, seed, Operator::Observe).unwrap()
    else {
        panic!("observation must progress");
    };
    let work = Work::new(None, Phase::Recover);
    let mut changed = observed;
    changed.look.as_mut().unwrap().after.snapshot += 1;
    let key = build_bucket_key(&machine, observed, 0, false, work).unwrap();
    for order in [[0, 1, 2], [2, 1, 0]] {
        let mut dag = RecoveryDag::new();
        for i in order {
            let head = if i == 1 { changed } else { observed };
            dag.insert_edge(
                &machine,
                key,
                &make_edge(head, 500, 0, 0, 1, i, 0),
                false,
                work,
            )
            .unwrap();
        }
        let mut snapshots = dag
            .classes
            .iter()
            .flat_map(EquivalenceClass::edges)
            .map(|edge| edge.head.look.unwrap().after.snapshot)
            .collect::<Vec<_>>();
        snapshots.sort_unstable();
        assert_eq!(
            snapshots,
            [
                observed.look.unwrap().after.snapshot,
                changed.look.unwrap().after.snapshot
            ]
        );
    }
}

#[test]
fn control_2a_1800_cliff_bypass_preserves_outer_error_return() {
    assert!(recovery_dag_active(), "RecoveryDag must be active by default");
    // <12-token abstract grammar: `prog -> "c" "id" "{" stmt* "}"`, `stmt -> "id" "=" "n" ";"`.
    let language = crate::compile_grammar_json(
        r#"{"name":"abstract_control_2a","extras":[{"type":"PATTERN","value":"[ \t\n]+"}],"rules":{
            "prog":{"type":"SEQ","members":[{"type":"STRING","value":"c"},{"type":"SYMBOL","name":"id"},{"type":"STRING","value":"{"},{"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},{"type":"STRING","value":"}"}]},
            "stmt":{"type":"SEQ","members":[{"type":"SYMBOL","name":"id"},{"type":"STRING","value":"="},{"type":"SYMBOL","name":"n"},{"type":"STRING","value":";"}]},
            "id":{"type":"PATTERN","value":"[a-z]+"},
            "n":{"type":"PATTERN","value":"[0-9]+"}
        }}"#,
        None,
    )
    .expect("compile control 2a grammar");

    let source = b"c a { x = 1; @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ @ y = 2; }";
    let tree = crate::parse::parse(&language, source);
    let root = tree.root();
    let sexp = root.to_sexp();
    assert_eq!(root.kind(), "prog");
    assert!(root.has_error());
    assert!(
        !sexp.contains("MISSING"),
        "control_2a should recover outer `}}` without synthetic MISSING: {sexp}"
    );
    let stmts: Vec<_> = (0..root.child_count())
        .filter_map(|i| root.child(i))
        .filter(|c| c.kind() == "stmt")
        .collect();
    assert_eq!(stmts.len(), 1, "expected `x = 1;` stmt node in {sexp}");
    let s0_range = stmts[0].byte_range();
    assert_eq!(&source[s0_range.start as usize..s0_range.end as usize], b"x = 1;");
    let last_child = root.child(root.child_count() - 1).expect("closing brace");
    assert_eq!(last_child.kind(), "}");
    let last_range = last_child.byte_range();
    assert_eq!(
        &source[last_range.start as usize..last_range.end as usize],
        b"}",
        "trailing outer `}}` must recover after ERROR in {}",
        crate::dump::dump2(&tree)
    );

    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");

    // Unconfirmed missing branch (cost=610, nodes=4) clears (2500-610)*5=9450 > 1800,
    // yet must NOT prune structural branch at 2500 when < LOOKAHEAD_CONFIRM and <= MAX_PRUNE_SPREAD.
    let unconfirmed_missing = make_edge(seed, 610, 1, 0, 4, 0, 0);
    let outer_structural = make_edge(seed, 2500, 0, 0, 1, 1, 0);
    assert!(!cross_class_dominates(&unconfirmed_missing, &outer_structural, 10, 60, false));

    let confirmed_missing = make_edge(seed, 610, 1, LOOKAHEAD_CONFIRM, 4, 0, 0);
    assert!(!cross_class_dominates(&confirmed_missing, &outer_structural, 10, 60, false));
    let above_spread = make_edge(seed, 610 + MAX_PRUNE_SPREAD + 1, 0, 0, 1, 2, 0);
    assert!(cross_class_dominates(&confirmed_missing, &above_spread, 10, 60, false));

    let work = Work::new(None, Phase::Recover);
    let mut mf = make_frontier(seed, 0, 610, 4, 0);
    mf.head.cursor.pos = 10;
    let mut sf = make_frontier(seed, 1, 2500, 1, 1);
    sf.head.cursor.pos = 10;
    assert!(
        better_exists_dag(&machine, &input, &[mf, sf], &None, 1, 2500, 10, None, None, work)
            .expect("better_exists_dag")
    );

    let edge_a = make_edge(seed, 500, 0, 2, 1, 0, 0);
    let mut edge_b = make_edge(seed, 600, 0, 2, 1, 1, 0);
    edge_b.error_bytes = 4;
    assert!(dominates(&edge_a, &edge_b));
    assert!(strictly_dominates(&edge_a, &edge_b));
    assert!(!strictly_dominates(&edge_a, &edge_a));
}

#[test]
fn control_2b_packed_edges_up_to_four_and_eof_short_tail() {
    assert_eq!((MAX_PACKED_EDGES, max_packed_edges()), (4, 4));
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_control_2b","extras":[{"type":"PATTERN","value":"[ \t\n]+"}],"rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"p"},{"type":"SYMBOL","name":"tag"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"q"},{"type":"SYMBOL","name":"tag"},{"type":"STRING","value":";"}]}
            ]},
            "tag":{"type":"PATTERN","value":"[a-z]+"}
        }}"#,
        None,
    );

    let source = b"p x; q y";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    let mut live: Vec<Frontier> = (0..4usize)
        .map(|i| {
            let mut f = make_frontier(seed, 0, 500, 1, u32::try_from(i).expect("birth"));
            f.origin = Some(OriginSpan {
                start: 0,
                end: u32::try_from(i + 1).expect("end"),
                live: true,
                closed: None,
            });
            f
        })
        .collect();

    let (mut settled_out, mut stats) = (None, SessionStats::default());
    let min_clean = condense_frontiers_dag(
        &mut machine,
        &input,
        Some(source),
        work,
        &mut live,
        Policy::TransitiveProgress,
        false,
        &mut settled_out,
        &mut stats,
    )
    .expect("condense_frontiers_dag");
    assert_eq!((min_clean, live.len(), packed_handle_count(&live[0])), (500, 1, 4));

    let mut fifth = make_frontier(seed, 0, 500, 1, 9);
    fifth.origin = Some(OriginSpan { start: 0, end: 9, live: true, closed: None });
    live.push(fifth);
    condense_frontiers_dag(
        &mut machine,
        &input,
        Some(source),
        work,
        &mut live,
        Policy::TransitiveProgress,
        false,
        &mut settled_out,
        &mut stats,
    )
    .expect("bounded condense");
    assert_eq!((live.len(), packed_handle_count(&live[0])), (1, MAX_PACKED_EDGES));

    let mut near_eof_head = seed;
    near_eof_head.cursor.pos = 7;
    assert_eq!(estimate_remaining_non_extra_tokens(near_eof_head, &input, Some(source)), 1);
    let eof_missing = make_edge(near_eof_head, 500, 1, 0, 5, 0, 0);
    let eof_structural = make_edge(near_eof_head, 1200, 0, 0, 1, 1, 0);
    assert!(
        eof_short_tail_key(&eof_missing, super::facts::MISSING)
            < eof_short_tail_key(&eof_structural, super::facts::MISSING)
    );
    assert!(cross_class_dominates(&eof_missing, &eof_structural, 1, 8, false));

    let tree = crate::parse::parse(&language, source);
    let root = tree.root();
    let sexp = root.to_sexp();
    assert_eq!(root.kind(), "prog");
    assert!(root.has_error());
    let items: Vec<_> = (0..root.child_count())
        .filter_map(|i| root.child(i))
        .filter(|c| c.kind() == "item")
        .collect();
    let first_range = items[0].byte_range();
    assert!(
        !items.is_empty() && &source[first_range.start as usize..first_range.end as usize] == b"p x;",
        "expected first item `p x;` recovered in {sexp}"
    );
    assert!(
        sexp.contains("(item (tag))") && sexp.contains("MISSING"),
        "expected trailing `q y` recovered with MISSING `;` in {sexp}"
    );
}

#[test]
fn control_2c_cursor_snapshot_layout_isolation_and_shallow_return_guard() {
    let language = super::tests::fixture();
    let damaged_layout = b"district alpha:\n  (a) >> b\n  @ @ @\n  (c) << d\n";
    let tree = crate::parse::parse(&language, damaged_layout);
    let root = tree.root();
    assert_eq!(root.kind(), "document");
    assert!(root.has_error());

    let input = Input::with_ranges_and_control(&language, damaged_layout, &[], None).expect("input");
    let (machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    let (mut head_a, mut head_b) = (seed, seed);
    head_a.cursor = ProbeCursor { pos: 12, snapshot: 0x1000_0001 };
    head_b.cursor = ProbeCursor { pos: 12, snapshot: 0x2000_0001 };
    let key_a = build_bucket_key(&machine, head_a, 0, false, work).expect("key a");
    let key_b = build_bucket_key(&machine, head_b, 0, false, work).expect("key b");
    assert_ne!(key_a, key_b);

    let mut dag = RecoveryDag::new();
    assert!(dag.insert_edge(&machine, key_a, &make_edge(head_a, 500, 0, 0, 1, 0, 0), false, work).expect("a").0);
    assert!(dag.insert_edge(&machine, key_b, &make_edge(head_b, 500, 0, 0, 1, 1, 0), false, work).expect("b").0);
    assert_eq!(dag.classes.len(), 2);

    let mut outer_return = make_edge(head_a, 500, 0, 1, 3, 0, 0);
    outer_return.error_bytes = 6;
    let mut layout_skip = make_edge(head_b, 1200, 0, 0, 1, 1, 0);
    layout_skip.flags = EDGE_IN_ERROR;
    layout_skip.skipped_count = 1;
    assert!(shallow_return_layout_blocked(&outer_return, &layout_skip));
    assert!(!cross_class_dominates(&outer_return, &layout_skip, 8, 40, false));

    layout_skip.flags |= EDGE_LAYOUT_CROSSED;
    assert!(!shallow_return_layout_blocked(&outer_return, &layout_skip));
    assert!(cross_class_dominates(&outer_return, &layout_skip, 8, 40, false));
}

#[test]
fn dag_eviction_reserves_min_pure_structural_slots_and_preserves_saved_errors() {
    assert_eq!(
        (active_beam_cap(), MAX_ACTIVE_CLASSES, MIN_PURE_STRUCTURAL_SLOTS, pasts_cap()),
        (16, 16, 4, 64)
    );
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_eviction_test","rules":{"prog":{"type":"STRING","value":"a"}}}"#,
        None,
    );
    let input = Input::with_ranges_and_control(&language, b"a", &[], None).expect("input");
    let (machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    let mut dag = RecoveryDag::new();
    for i in 0..20usize {
        let mut h = seed;
        h.cursor.snapshot = i + 1;
        let key = build_bucket_key(&machine, h, i, true, work).expect("key");
        let i_u32 = u32::try_from(i).expect("i fits u32");
        let (missing, cost) = if i < 16 { (1, 610 + i_u32) } else { (0, 1200 + i_u32 - 16) };
        let edge = make_edge(
            h,
            cost,
            missing,
            0,
            1,
            usize::from(u16::MAX) + i,
            u16::try_from(i).expect("owner"),
        );
        dag.insert_edge(&machine, key, &edge, true, work).expect("insert");
    }
    assert_eq!(dag.classes.len(), 20);
    let key = build_bucket_key(&machine, seed, 0, true, work).expect("key");
    let mut extra = make_edge(seed, 700, 1, 0, 1, 0, 0);
    extra.saved_errors_head = Some(SavedErrorListId(0));
    let fuel = Invocation::new(1);
    let limited = Work::new(Some(&fuel), Phase::Recover);
    let refusal = dag.insert_edge(&machine, key, &extra, true, limited)
        .expect_err("saved errors do not make a group search free");
    assert_eq!(refusal.kind, RefusalKind::Fuel);
    assert_eq!(dag.classes.len(), 20);
    assert_eq!(dag.evict_to_bound(work).expect("evict_to_bound"), 4);
    assert_eq!(dag.classes.len(), MAX_ACTIVE_CLASSES);
    assert_eq!(
        dag.classes.iter().filter(|cls| cls.is_pure_structural()).count(),
        MIN_PURE_STRUCTURAL_SLOTS
    );

    let mut saved = make_frontier(seed, 0, 700, 1, 1);
    saved.saved_errors.push(SavedErrorFrame {
        pasts: vec![seed],
        past_tags: Vec::new(),
        island_span: Some((1, 3)),
        island_cost: 500,
        island_trees: 1,
        island_skips: 2,
        island_origin: ProbeCursor { pos: 1, snapshot: 0 },
        island_crossings: IslandCrossings::default(),
        public_leaf: Some((1, 0)),
        outer_cost: 700,
    });
    let mut live = vec![saved, make_frontier(seed, 0, 700, 1, 2)];
    let mut machine = machine;
    condense_frontiers_dag(
        &mut machine, &input, None, work, &mut live, Policy::TransitiveProgress,
        false, &mut None, &mut SessionStats::default(),
    ).unwrap();
    assert_eq!(live.len(), 2);
    let roundtrip = &live[0].saved_errors;
    assert_eq!(roundtrip.len(), 1);
    assert_eq!((roundtrip[0].outer_cost, roundtrip[0].island_span, roundtrip[0].public_leaf), (700, Some((1, 3)), Some((1, 0))));

    let mut edge_with_saved = make_edge(seed, 700, 0, 0, 1, 99, 0);
    edge_with_saved.saved_errors_head = Some(SavedErrorListId(0));
    let mut cls = EquivalenceClass::new(
        RecoveryBucketKey {
            pos: 0,
            state: StateId::from(0_u16),
            snapshot: 0,
            phase_tag: 0,
            frame_base: None,
            owner_or_zero: 0,
            non_extra_depth: 1,
            enclosure_public: 0,
        },
        Some(SavedErrorListId(0)),
        0,
        &edge_with_saved,
    );
    assert!(cls.insert_edge(&machine, &edge_with_saved, 0, None, work).expect("insert").1 >= 1);
}

#[test]
fn recovery_dag_respects_work_budget_refusal_cleanly() {
    let language = super::tests::fixture();
    let source = b"district x:\n  (a) >> b\n  @ @\n";
    let mut base_input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut base_machine, base_seed) =
        Machine::start(&language, None, base_input.recovery_start(0)).expect("machine");
    let full = run(&mut base_machine, &mut base_input, source, base_seed, Policy::TransitiveProgress)
        .expect("unrestricted run")
        .expect("winning session");
    let expected_done = matches!(full.winner.phase, HeadPhase::Finished { .. });

    let (mut saw_refusal, mut saw_ok) = (false, false);
    for budget in [1u64, 5, 10, 50, 10_000, u64::MAX] {
        let fuel = Invocation::new(budget);
        let Some(mut input) = Input::with_ranges_and_control(&language, source, &[], Some(&fuel)) else {
            assert!(budget < u64::MAX);
            saw_refusal = true;
            continue;
        };
        let Ok((mut machine, seed)) = Machine::start(&language, Some(&fuel), input.recovery_start(0)) else {
            assert!(budget < u64::MAX);
            saw_refusal = true;
            continue;
        };
        match run(&mut machine, &mut input, source, seed, Policy::TransitiveProgress) {
            Err(refusal) => {
                assert!(budget < u64::MAX);
                assert_eq!(refusal.kind, RefusalKind::Fuel);
                saw_refusal = true;
            }
            Ok(Some(res)) => {
                assert_eq!(res.winner.cursor, full.winner.cursor);
                assert_eq!(matches!(res.winner.phase, HeadPhase::Finished { .. }), expected_done);
                saw_ok = true;
            }
            Ok(None) => panic!("unexpected None at budget {budget}"),
        }
    }
    assert!(saw_refusal && saw_ok);
}

#[test]
fn control_2d_pure_structural_keeps_1800_pruning_and_unconfirmed_missing_keeps_4000() {
    // <12-token abstract grammar: `prog -> "d" "{" stmt* "}"`, `stmt -> "k" id ";"`.
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_control_2d","extras":[{"type":"PATTERN","value":"[ \t\n]+"}],"rules":{
            "prog":{"type":"SEQ","members":[{"type":"STRING","value":"d"},{"type":"STRING","value":"{"},{"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},{"type":"STRING","value":"}"}]},
            "stmt":{"type":"SEQ","members":[{"type":"STRING","value":"k"},{"type":"SYMBOL","name":"id"},{"type":"STRING","value":";"}]},
            "id":{"type":"PATTERN","value":"[a-z]+"}
        }}"#,
        None,
    );
    let id_sym = language
        .symbols
        .iter()
        .position(|s| &*s.name == "id")
        .and_then(|idx| crate::language::SymbolId::try_from(idx).ok())
        .expect("id symbol");
    let source = b"d { k x; @ k x; }";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    // Negative control: confirmed pure-structural vs pure-structural (`missing_count == 0` for
    // both) must still enforce the `1800` spread.
    let clean_structural = make_edge(seed, 601, 0, 0, 2, 0, 0);
    let bloated_structural = make_edge(seed, 2000, 0, 0, 1, 1, 0);
    assert!(cross_class_dominates(&clean_structural, &bloated_structural, 10, 17, false));

    let mut clean_f = make_frontier(seed, 0, 601, 2, 0);
    clean_f.head.cursor.pos = 10;
    let mut bloated_f = make_frontier(seed, 1, 2000, 1, 1);
    bloated_f.head.cursor.pos = 10;
    assert!(
        better_exists_dag(&machine, &input, &[clean_f, bloated_f], &None, 1, 2000, 10, None, None, work)
            .expect("pure-structural better_exists_dag")
    );

    // Positive control: an unconfirmed `Step::Missing` frontier (0 clean shifts, `nodes=1`,
    // `cost=610`) must NOT prune a `missing_count == 0` structural branch (`cost=2359`,
    // `(2359 - 610) * 2 = 3498 <= MAX_PRUNE_SPREAD = 4000`), while pruning above `4000`.
    let mut unconfirmed_head = seed;
    unconfirmed_head.cursor.pos = 10;
    let unconfirmed_jid = machine
        .arena
        .push_journal(
            None,
            10,
            Step::Missing {
                symbol: id_sym,
                at: 10,
                source: StateId::from(0_u16),
                target: StateId::from(0_u16),
                from: unconfirmed_head.cursor,
                after: unconfirmed_head.cursor,
                leaf_body: false,
            },
        )
        .expect("push unconfirmed missing journal");
    unconfirmed_head.journal = Some(unconfirmed_jid);
    let unconfirmed_missing_f = make_frontier(unconfirmed_head, 0, 610, 1, 0);
    let mut struct_candidate_f = make_frontier(seed, 1, 2359, 1, 1);
    struct_candidate_f.head.cursor.pos = 10;
    assert!(
        !better_exists_dag(
            &machine,
            &input,
            &[unconfirmed_missing_f.clone(), struct_candidate_f.clone()],
            &None,
            1,
            2359,
            10,
            None,
            None,
            work,
        )
        .expect("unconfirmed missing within 4000 spread must not prune structural 2359")
    );
    assert!(
        better_exists_dag(
            &machine,
            &input,
            &[unconfirmed_missing_f, struct_candidate_f.clone()],
            &None,
            1,
            610 + MAX_PRUNE_SPREAD + 1,
            10,
            None,
            None,
            work,
        )
        .expect("unconfirmed missing above 4000 spread prunes structural")
    );
    // Negative control: once confirmed (`LOOKAHEAD_CONFIRM` clean shifts), `better_exists_dag`
    // restores `1800` pruning against `2600` (`1990 > 1800`).
    let mut confirmed_head = seed;
    confirmed_head.cursor.pos = 10;
    let mut c_jid = machine
        .arena
        .push_journal(
            None,
            10,
            Step::Missing {
                symbol: crate::language::END,
                at: 10,
                source: StateId::from(0_u16),
                target: StateId::from(0_u16),
                from: confirmed_head.cursor,
                after: confirmed_head.cursor,
                leaf_body: false,
            },
        )
        .expect("push confirmed missing");
    let fake_obs = super::machine::Observation {
        token: crate::lexer::Token {
            symbol: crate::language::END,
            start: 10,
            end: 11,
        },
        after: confirmed_head.cursor,
        provenance: super::machine::ObsOrigin::StateLexer(0),
        origin: crate::states::PublicState::default(),
        receiver: StateId::from(0_u16),
        keyword_fallback: None,
    };
    for _ in 0..LOOKAHEAD_CONFIRM {
        c_jid = machine
            .arena
            .push_journal(
                Some(c_jid),
                10,
                Step::Shift {
                    look: fake_obs,
                    target: StateId::from(0_u16),
                    extra: false,
                },
            )
            .expect("push confirmed shift");
    }
    confirmed_head.journal = Some(c_jid);
    let confirmed_missing_f = make_frontier(confirmed_head, 0, 610, 4, 0);
    assert!(
        better_exists_dag(
            &machine,
            &input,
            &[confirmed_missing_f, struct_candidate_f],
            &None,
            1,
            2600,
            10,
            None,
            None,
            work,
        )
        .expect("confirmed missing restores 1800 pruning")
    );

    let tree = crate::parse::parse(&language, source);
    let root = tree.root();
    let sexp = root.to_sexp();
    assert_eq!(root.kind(), "prog");
    assert!(root.has_error());
    assert!(
        !sexp.contains("MISSING"),
        "control_2d should recover trailing `k x;` without synthetic MISSING: {sexp}"
    );
    let stmts: Vec<_> = (0..root.child_count())
        .filter_map(|i| root.child(i))
        .filter(|c| c.kind() == "stmt")
        .collect();
    assert_eq!(
        stmts.len(),
        2,
        "expected both `k x;` statements recovered around `@`: {sexp}"
    );
    let r0 = stmts[0].byte_range();
    let r1 = stmts[1].byte_range();
    assert_eq!(&source[r0.start as usize..r0.end as usize], b"k x;");
    assert_eq!(&source[r1.start as usize..r1.end as usize], b"k x;");

    // Multi-node unconfirmed missing (`nodes >= LOOKAHEAD_CONFIRM`) enforces the 1800 spread
    // required by live parity (`(1300 - 610) * (4 + 1) = 3450 > 1800`).
    let unconfirmed_deep_missing = make_frontier(unconfirmed_head, 0, 610, 4, 0);
    let mut struct_deep_f = make_frontier(seed, 1, 1300, 1, 1);
    struct_deep_f.head.cursor.pos = 10;
    assert!(
        better_exists_dag(
            &machine,
            &input,
            &[unconfirmed_deep_missing, struct_deep_f],
            &None,
            1,
            1300,
            10,
            None,
            None,
            work,
        )
        .expect("nodes >= LOOKAHEAD_CONFIRM enforces 1800 spread")
    );
}

#[test]
fn control_2e_shallow_return_layout_guard_and_confirmed_snapshot_pricing() {
    let language = super::tests::fixture();
    let source = b"district a:\n  (x) >> y\n  @ @\n";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    let (mut head_a, mut head_b) = (seed, seed);
    head_a.cursor = ProbeCursor { pos: 14, snapshot: 0x1000_0001 };
    head_b.cursor = ProbeCursor { pos: 14, snapshot: 0x2000_0001 };

    let mut outer_return = make_edge(head_a, 603, 0, 1, 2, 0, 0);
    outer_return.error_bytes = 6;
    let mut layout_skip = make_edge(head_b, 1200, 0, 0, 1, 1, 0);
    layout_skip.flags = EDGE_IN_ERROR;
    layout_skip.skipped_count = 2;
    assert!(shallow_return_layout_blocked(&outer_return, &layout_skip));
    assert!(!cross_class_dominates(&outer_return, &layout_skip, 8, 28, false));

    layout_skip.flags |= EDGE_LAYOUT_CROSSED;
    assert!(!shallow_return_layout_blocked(&outer_return, &layout_skip));
    assert!(cross_class_dominates(&outer_return, &layout_skip, 8, 28, false));

    // In `better_exists_dag`, a depth-1 clean return (`cost=603`) must price out a later bloated
    // error return (`cost=2600`) once confirmed with >= LOOKAHEAD_CONFIRM shifts (or nodes >= 2).
    let island = machine.arena.push_island(None, 14).expect("island");
    let fake_obs = super::machine::Observation {
        token: crate::lexer::Token {
            symbol: crate::language::END,
            start: 14,
            end: 15,
        },
        after: head_a.cursor,
        provenance: super::machine::ObsOrigin::StateLexer(0),
        origin: crate::states::PublicState::default(),
        receiver: StateId::from(0_u16),
        keyword_fallback: None,
    };
    let mut jid = machine
        .arena
        .push_journal(
            None,
            14,
            Step::Shift {
                look: fake_obs,
                target: StateId::from(0_u16),
                extra: false,
            },
        )
        .expect("shift 1");
    jid = machine
        .arena
        .push_journal(
            Some(jid),
            14,
            Step::Shift {
                look: fake_obs,
                target: StateId::from(0_u16),
                extra: false,
            },
        )
        .expect("shift 2");
    head_a.journal = Some(jid);
    let mut clean_ret = make_frontier(head_a, 0, 603, 2, 0);
    clean_ret.error_start = 10;
    let mut err_head = head_b;
    err_head.phase = HeadPhase::ErrorMode(island);
    let err_f = make_frontier(err_head, 1, 1500, 1, 1);
    assert!(
        better_exists_dag(&machine, &input, &[clean_ret, err_f], &None, 1, 2600, 14, None, None, work)
            .expect("confirmed depth-1 return must price out 2600 error return")
    );
}

#[test]
fn control_2f_dag_orphan_alt_non_promotion_and_strict_sort_edges() {
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_control_2f","extras":[{"type":"PATTERN","value":"[ \t\n]+"}],"rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"m"},{"type":"STRING","value":"x"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"n"},{"type":"STRING","value":"x"},{"type":"STRING","value":";"}]}
            ]}
        }}"#,
        None,
    );
    let source = b"m x; n x;";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    // 1. Dynamic precedence arbitration keeps higher-dynamic winner cleanly merged.
    let mut h0 = seed;
    h0.dynamic = 5;
    let f0 = make_frontier(h0, 0, 600, 1, 0);
    let mut h1 = seed;
    h1.dynamic = 0;
    let f1 = make_frontier(h1, 0, 600, 1, 1);
    let mut live_dyn = vec![f0, f1];
    let (mut settled, mut stats) = (None, SessionStats::default());
    condense_frontiers_dag(
        &mut machine,
        &input,
        Some(source),
        work,
        &mut live_dyn,
        Policy::TransitiveProgress,
        false,
        &mut settled,
        &mut stats,
    )
    .expect("condense dynamic winner merges loser");
    assert_eq!(live_dyn.len(), 1);
    assert_eq!(live_dyn[0].head.dynamic, 5);

    // 2. Strict total-order sort_edges across mixed costs.
    let mut e0 = make_edge(seed, 600, 0, 0, 1, 0, 0);
    e0.pack_pos = 0;
    let mut e0_alt = make_edge(seed, 500, 0, 0, 1, 0, 0);
    e0_alt.pack_pos = 1;
    e0_alt.error_bytes = 10;
    let mut e1 = make_edge(seed, 550, 0, 0, 1, 1, 0);
    e1.pack_pos = 0;
    let key = RecoveryBucketKey {
        pos: 0,
        state: StateId::from(0_u16),
        snapshot: 0,
        phase_tag: 0,
        frame_base: None,
        owner_or_zero: 0,
        non_extra_depth: 1,
        enclosure_public: 0,
    };
    let mut cls = EquivalenceClass::new(key, None, 0, &e0);
    assert!(cls.insert_edge(&machine, &e0_alt, 0, None, work).expect("alt").0);
    let mut e1_diff = e1;
    e1_diff.visible_weight = 1;
    e1_diff.error_bytes = 5;
    e1_diff.origin = Some(OriginSpan { start: 0, end: 2, live: true, closed: None });
    assert!(cls.insert_edge(&machine, &e1_diff, 0, None, work).expect("e1").0);
    cls.sort_edges();
    let order: Vec<_> = cls.edges().map(|e| (e.pack_group, e.pack_pos)).collect();
    assert_eq!(order, vec![(1, 0), (0, 0), (0, 1)]);
    assert_ne!(EDGE_PAUSED, 0);
}

#[test]
fn dag_bucket_symmetry_and_incompatible_suffix_isolation() {
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_suffix_iso","extras":[{"type":"PATTERN","value":"[ \t\n]+"}],"rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"core"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"b"},{"type":"SYMBOL","name":"core"},{"type":"STRING","value":"."}]}
            ]},
            "core":{"type":"STRING","value":"x"}
        }}"#,
        None,
    );
    let source = b"a x; b x.";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    // Build two distinct stacks ending in the same top state (same depth with differing caller states).
    let s0 = machine.arena.stack(seed.stack).value.state;
    let stack_a = machine
        .arena
        .push_stack(
            Some(seed.stack),
            super::machine::StackValue::base(
                StateId::from(1_u16),
                crate::states::PublicState::default(),
                0,
            ),
        )
        .expect("stack_a");
    let stack_a2 = machine
        .arena
        .push_stack(
            Some(stack_a),
            super::machine::StackValue::base(
                s0,
                crate::states::PublicState::default(),
                1,
            ),
        )
        .expect("stack_a2");
    let stack_b = machine
        .arena
        .push_stack(
            Some(seed.stack),
            super::machine::StackValue::base(
                StateId::from(2_u16),
                crate::states::PublicState::default(),
                0,
            ),
        )
        .expect("stack_b");
    let stack_b2 = machine
        .arena
        .push_stack(
            Some(stack_b),
            super::machine::StackValue::base(
                s0,
                crate::states::PublicState::default(),
                1,
            ),
        )
        .expect("stack_b2");

    // 1. PausedAtError (`phase_tag == 2`) vs Normal (`phase_tag == 0`) must NEVER merge in either order.
    let mut paused_head = seed;
    paused_head.phase = HeadPhase::PausedAtError;
    let key_paused = build_bucket_key(&machine, paused_head, 0, false, work).expect("key_paused");
    let key_normal = build_bucket_key(&machine, seed, 0, false, work).expect("key_normal");
    for (first, second) in [
        (
            (key_paused, make_edge(paused_head, 500, 0, 0, 1, 0, 0)),
            (key_normal, make_edge(seed, 500, 0, 0, 1, 1, 0)),
        ),
        (
            (key_normal, make_edge(seed, 500, 0, 0, 1, 0, 0)),
            (key_paused, make_edge(paused_head, 500, 0, 0, 1, 1, 0)),
        ),
    ] {
        let mut dag = RecoveryDag::new();
        dag.insert_edge(&machine, first.0, &first.1, false, work).expect("first");
        dag.insert_edge(&machine, second.0, &second.1, false, work).expect("second");
        assert_eq!(dag.classes.len(), 2, "PausedAtError and Normal must never merge");
    }

    // 2. Incompatible stack suffixes (even with higher dynamic) must open separate EquivalenceClasses
    //    and never overwrite or pack into the same class.
    let mut h_a = seed;
    h_a.stack = stack_a2;
    let mut h_b = seed;
    h_b.stack = stack_b2;
    h_b.dynamic = 10;
    let key_a = build_bucket_key(&machine, h_a, 0, false, work).expect("key_a");
    let key_b = build_bucket_key(&machine, h_b, 0, false, work).expect("key_b");
    assert_eq!(key_a, key_b, "keys match on surface, differ in deep suffix");

    for (first, second) in [
        (
            make_edge(h_a, 500, 0, 0, 1, 0, 0),
            make_edge(h_b, 500, 0, 0, 1, 1, 0),
        ),
        (
            make_edge(h_b, 500, 0, 0, 1, 0, 0),
            make_edge(h_a, 500, 0, 0, 1, 1, 0),
        ),
    ] {
        let mut dag = RecoveryDag::new();
        dag.insert_edge(&machine, key_a, &first, false, work).expect("first");
        dag.insert_edge(&machine, key_b, &second, false, work).expect("second");
        assert_eq!(
            dag.classes.len(),
            2,
            "incompatible stack suffixes must occupy separate classes regardless of dynamic"
        );
    }

    // Direct EquivalenceClass::insert_edge rejects incompatible-suffix edges cleanly.
    let e_a = make_edge(h_a, 500, 0, 0, 1, 0, 0);
    let e_b = make_edge(h_b, 500, 0, 0, 1, 1, 0);
    let mut cls = EquivalenceClass::new(key_a, None, 0, &e_a);
    assert!(!cls.insert_edge(&machine, &e_b, 0, None, work).expect("reject").0);
    assert_eq!(cls.len(), 1);
}

#[test]
fn end_to_end_ambiguous_parse_exercises_recovery_dag_packing() {
    // <15-token ambiguous grammar where recovery pops multiple equal-cost caller handles
    // back to the same `(pos, state)` and merges them inside `RecoveryDag::condense_frontiers_dag`.
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_ambiguous_pack","word":"id","extras":[{"type":"PATTERN","value":"[ \t\n]+"}],"conflicts":[["_e"]],"rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},
            "stmt":{"type":"SEQ","members":[
                {"type":"STRING","value":":"},
                {"type":"SYMBOL","name":"_e"},
                {"type":"STRING","value":";"}
            ]},
            "_e":{"type":"CHOICE","members":[
                {"type":"SYMBOL","name":"id"},
                {"type":"SYMBOL","name":"op"},
                {"type":"SYMBOL","name":"bin"},
                {"type":"SYMBOL","name":"call"}
            ]},
            "call":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"op"},
                {"type":"STRING","value":"("},
                {"type":"SYMBOL","name":"_e"},
                {"type":"STRING","value":")"}
            ]},
            "bin":{"type":"PREC_LEFT","value":1,"content":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"_e"},
                {"type":"SYMBOL","name":"op"},
                {"type":"SYMBOL","name":"_e"}
            ]}},
            "op":{"type":"STRING","value":"*"},
            "id":{"type":"PATTERN","value":"[a-z]+"}
        }}"#,
        None,
    );
    let source = b": a * * = b ;";
    let (tree, stats) = super::experiment::parse_with_stats(&language, source);
    let root = tree.root();
    let sexp = root.to_sexp();
    assert_eq!(root.kind(), "prog", "sexp={sexp}");
    assert!(root.has_error());
    assert!(
        !sexp.contains("MISSING") && sexp.contains("(bin"),
        "expected recovered `(bin)` without MISSING in {sexp}"
    );
    assert!(
        stats.rounds > 0 && stats.merges > 0,
        "expected RecoveryDag condensation merges on ambiguous recovery, got stats={stats:?}, dump={}",
        crate::dump::dump2(&tree)
    );
}

#[test]
fn dag_separate_owners_settlement_is_order_independent() {
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_separate_owners","rules":{"prog":{"type":"STRING","value":"a"}}}"#,
        None,
    );
    let source = b"a";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) = Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);
    let closed = Some(super::super::deferred::ClosedPrefix {
        production: 0,
        state: StateId::from(0_u16),
        start: 0,
        end: 1,
        cost: 500,
        dynamic: 0,
    });
    let origin = Some(OriginSpan {
        start: 0,
        end: 1,
        live: true,
        closed,
    });

    // Owner 1 has an earlier `birth` (5) than owner 0 (10), plus an `alt` twin.
    // Regardless of insertion order or a co-located ErrorMode class for owner 2,
    // `separate_owners` must settle to owner 0 and drop owner 1 (and its alt).
    let mut err_head = seed;
    let island = machine.arena.push_island(None, 0).expect("island");
    err_head.phase = HeadPhase::ErrorMode(island);
    let mut err_f = make_frontier(err_head, 2, 500, 1, 1);
    err_f.origin = origin;

    let mut owner0 = make_frontier(seed, 0, 500, 1, 10);
    owner0.origin = origin;

    let mut owner1 = make_frontier(seed, 1, 500, 1, 5);
    owner1.origin = origin;
    let mut owner1_alt = make_frontier(seed, 1, 500, 1, 6);
    owner1_alt.origin = origin;
    owner1.alt = Some(Box::new(owner1_alt));

    for mut live in [
        vec![err_f.clone(), owner0.clone(), owner1.clone()],
        vec![err_f, owner1, owner0],
    ] {
        let (mut settled_out, mut stats) = (None, SessionStats::default());
        condense_frontiers_dag(
            &mut machine,
            &input,
            Some(source),
            work,
            &mut live,
            Policy::TransitiveProgress,
            true,
            &mut settled_out,
            &mut stats,
        )
        .expect("condense separate_owners");
        assert_eq!(settled_out, Some(0));
        assert_eq!(live.len(), 2);
        assert_eq!(live[0].owner, 0);
        assert!(live[0].alt.is_none());
        assert_eq!(live[1].owner, 2);
    }
}

#[test]
fn dag_duplicate_semantic_handle_reverse_order_evicts_distinct_twin() {
    let language = super::tests::compile_fixture(
        r#"{"name":"abstract_evict_twin","rules":{"prog":{"type":"STRING","value":"a"}}}"#,
        None,
    );
    let source = b"a";
    let input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, seed) =
        Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    let work = Work::new(None, Phase::Recover);

    // 4 distinct semantic handles (`f0` origin 0..1 birth=1, `f0_alt` origin 0..2 birth=2,
    // `f_t2` origin 0..3 birth=3, `f_t3` origin 0..4 birth=4) plus duplicate `f_dup`
    // (origin 0..1 birth=0, same semantic handle as `f0`).
    // In reverse order, `count_before >= 2` in `EquivalenceClass::insert_edge` skips
    // deduplicating `f0` against `f_dup`, wasting a `MAX_PACKED_EDGES = 4` slot and
    // evicting distinct twin `f_t3` (`birth = 4`).
    let mut f0 = make_frontier(seed, 0, 500, 1, 1);
    f0.origin = Some(OriginSpan { start: 0, end: 1, live: true, closed: None });
    let mut f0_alt = make_frontier(seed, 0, 500, 1, 2);
    f0_alt.origin = Some(OriginSpan { start: 0, end: 2, live: true, closed: None });
    f0.alt = Some(Box::new(f0_alt));

    let mut f_dup = make_frontier(seed, 0, 500, 1, 0);
    f_dup.origin = Some(OriginSpan { start: 0, end: 1, live: true, closed: None });

    let mut f_t2 = make_frontier(seed, 0, 500, 1, 3);
    f_t2.origin = Some(OriginSpan { start: 0, end: 3, live: true, closed: None });
    let mut f_t3 = make_frontier(seed, 0, 500, 1, 4);
    f_t3.origin = Some(OriginSpan { start: 0, end: 4, live: true, closed: None });

    let mut live_fwd = vec![f0.clone(), f_dup.clone(), f_t2.clone(), f_t3.clone()];
    let mut live_rev = vec![f_dup, f0, f_t2, f_t3];

    let (mut sf, mut stf) = (None, SessionStats::default());
    condense_frontiers_dag(
        &mut machine,
        &input,
        Some(source),
        work,
        &mut live_fwd,
        Policy::TransitiveProgress,
        false,
        &mut sf,
        &mut stf,
    )
    .expect("fwd");
    let (mut sr, mut str_) = (None, SessionStats::default());
    condense_frontiers_dag(
        &mut machine,
        &input,
        Some(source),
        work,
        &mut live_rev,
        Policy::TransitiveProgress,
        false,
        &mut sr,
        &mut str_,
    )
    .expect("rev");

    let collect_births = |f: &Frontier| -> Vec<u32> {
        let mut out = vec![f.birth];
        let mut cur = f.alt.as_deref();
        while let Some(a) = cur {
            out.push(a.birth);
            cur = a.alt.as_deref();
        }
        out.sort_unstable();
        out
    };
    assert_eq!(
        collect_births(&live_fwd[0]),
        collect_births(&live_rev[0]),
        "reverse order let duplicate semantic handle displace distinct twin at MAX_PACKED_EDGES"
    );
}

#[test]
fn dag_unequal_cost_merges_only_when_dynamic_agrees_on_full_stack() {
    let compiled = super::tests::compile_fixture(
        r#"{"name":"abstract_unequal_full_stack","rules":{"prog":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"},{"type":"STRING","value":"c"}]}}}"#,
        None,
    );
    let loaded = crate::Language::from_bytes(&compiled.to_bytes()).expect("from_bytes");
    let source = b"abc";

    let mut compiled_results = Vec::new();
    let mut loaded_results = Vec::new();
    for (lang, out) in [(&compiled, &mut compiled_results), (&loaded, &mut loaded_results)] {
        let input = Input::with_ranges_and_control(lang, source, &[], None).expect("input");
        let (mut machine, seed) =
            Machine::start(lang, None, input.recovery_start(0)).expect("machine");
        let work = Work::new(None, Phase::Recover);

        let key = build_bucket_key(&machine, seed, 0, false, work).expect("key");
        let winner = make_edge(seed, 700, 0, 0, 1, 0, 0);
        let mut loser = make_edge(seed, 900, 0, 0, 1, 1, 1);
        loser.dynamic = -1;

        for (first, second) in [(&winner, &loser), (&loser, &winner)] {
            let mut dag = RecoveryDag::new();
            assert!(dag.insert_edge(&machine, key, first, false, work).expect("first").0);
            let _ = dag.insert_edge(&machine, key, second, false, work).expect("second");
            assert_eq!(dag.classes.len(), 1);
            let best = dag.classes[0].best_edge().expect("best");
            assert_eq!((best.effective_cost(), best.dynamic), (700, 0));
            assert_eq!(
                dag.classes[0].joined_seeds,
                JoinedSeedMask::from_owner(0).union(JoinedSeedMask::from_owner(1))
            );
            out.push((dag.classes.len(), best.effective_cost(), best.dynamic));
        }

        // Negative 1: unequal cost with equal dynamic keeps separate classes.
        let mut dag_eq_dyn = RecoveryDag::new();
        dag_eq_dyn.insert_edge(&machine, key, &make_edge(seed, 600, 0, 0, 1, 0, 0), false, work).expect("n1a");
        dag_eq_dyn.insert_edge(&machine, key, &make_edge(seed, 700, 0, 0, 1, 1, 1), false, work).expect("n1b");
        assert_eq!(dag_eq_dyn.classes.len(), 2);
        out.push((dag_eq_dyn.classes.len(), 0, 0));

        // Negative 2: lower cost with lower dynamic keeps separate classes.
        let mut low_cost_low_dyn = make_edge(seed, 600, 0, 0, 1, 0, 0);
        low_cost_low_dyn.dynamic = -1;
        let mut dag_opp_dyn = RecoveryDag::new();
        dag_opp_dyn.insert_edge(&machine, key, &low_cost_low_dyn, false, work).expect("n2a");
        dag_opp_dyn.insert_edge(&machine, key, &make_edge(seed, 900, 0, 0, 1, 1, 1), false, work).expect("n2b");
        assert_eq!(dag_opp_dyn.classes.len(), 2);
        out.push((dag_opp_dyn.classes.len(), 0, 0));

        // Negative 3: lower cost and higher dynamic but higher missing_count keeps separate classes.
        let mut extra_missing = make_edge(seed, 600, 1, 0, 1, 0, 0);
        extra_missing.dynamic = 1;
        let mut dag_missing = RecoveryDag::new();
        dag_missing.insert_edge(&machine, key, &extra_missing, false, work).expect("n3a");
        dag_missing.insert_edge(&machine, key, &make_edge(seed, 900, 0, 0, 1, 1, 1), false, work).expect("n3b");
        assert_eq!(dag_missing.classes.len(), 2);
        out.push((dag_missing.classes.len(), 0, 0));

        // Negative 4: divergence below `STACK_VERIFY_DEPTH` separates full-stack twins.
        let top_state = machine.arena.stack(seed.stack).value.state;
        let push_chain = |m: &mut Machine<'_>, base_state: StateId| {
            let mut stack = m
                .arena
                .push_stack(
                    Some(seed.stack),
                    super::machine::StackValue::base(
                        base_state,
                        crate::states::PublicState::default(),
                        0,
                    ),
                )
                .expect("base frame");
            for i in 0..=(STACK_VERIFY_DEPTH + 1) {
                stack = m
                    .arena
                    .push_stack(
                        Some(stack),
                        super::machine::StackValue::base(
                            top_state,
                            crate::states::PublicState::default(),
                            u32::try_from(i + 1).expect("offset"),
                        ),
                    )
                    .expect("shared tail");
            }
            stack
        };
        let mut head_a = seed;
        head_a.stack = push_chain(&mut machine, StateId::from(1_u16));
        let mut head_b = seed;
        head_b.stack = push_chain(&mut machine, StateId::from(2_u16));
        let key_a = build_bucket_key(&machine, head_a, 0, false, work).expect("key_a");
        let key_b = build_bucket_key(&machine, head_b, 0, false, work).expect("key_b");
        assert_eq!(key_a, key_b);
        let mut loser_b = make_edge(head_b, 900, 0, 0, 1, 1, 1);
        loser_b.dynamic = -1;
        let mut dag_deep = RecoveryDag::new();
        dag_deep.insert_edge(&machine, key_a, &make_edge(head_a, 700, 0, 0, 1, 0, 0), false, work).expect("n4a");
        dag_deep.insert_edge(&machine, key_b, &loser_b, false, work).expect("n4b");
        assert_eq!(dag_deep.classes.len(), 2);
        out.push((dag_deep.classes.len(), 0, 0));

        // Fuel check: tight `Invocation::new(1)` refuses cleanly while checking deep stack.
        let fuel = Invocation::new(1);
        let tight = Work::new(Some(&fuel), Phase::Recover);
        let mut loser_c = make_edge(head_b, 900, 0, 0, 1, 2, 2);
        loser_c.dynamic = -1;
        let err = dag_deep
            .insert_edge(&machine, key_b, &loser_c, false, tight)
            .expect_err("fuel refusal");
        assert_eq!(err.kind, RefusalKind::Fuel);
    }
    assert_eq!(compiled_results, loaded_results);
}

#[test]
fn sibling_offer_charges_scanner() {
    use super::machine::{Operator, RecoveryOutcome, ReturnTarget};
    let spec = r#"{"name":"siblings","externals":[{"type":"SYMBOL","name":"stop"}],"rules":{
        "doc":{"type":"CHOICE","members":[{"type":"SEQ","members":[{"type":"STRING","value":"x"},{"type":"SYMBOL","name":"item"}]},{"type":"SYMBOL","name":"item"}]},
        "item":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}}}"#;
    let scanner = r#"{"version":1,"tokens":[{"external":"stop","primitive":"never","sentinel":true}]}"#;
    let lang = super::tests::compile_fixture(spec, Some(scanner));
    let mut input = Input::with_ranges_and_control(&lang, b"a", &[], None).unwrap();
    let (mut m, mut raw) = Machine::start(&lang, None, input.recovery_start(0)).unwrap();
    let RecoveryOutcome::Continue(h) = m.apply(&mut input, raw, Operator::Observe).unwrap() else { panic!() };
    let look = h.look.unwrap();
    let base = raw.stack;
    let mut v = m.arena.stack(base).value;
    let outer = v.state;
    let x = lang.id_for_kind("x", false).unwrap();
    let &[crate::table::Action::Shift { state, .. }] = lang.table.actions(outer, x) else { panic!() };
    assert_ne!(state, outer);
    assert_eq!(lang.table.actions(state, look.token.symbol), lang.table.actions(outer, look.token.symbol));
    v.state = state;
    v.symbol = crate::language::ERROR;
    v.flags = crate::tree::FLAG_EXTRA;
    v.is_error_node = true;
    v.span = (0, 1);
    let caller = m.arena.push_stack(Some(base), v).unwrap();
    v.symbol = lang.id_for_kind("item", true).unwrap();
    v.state = lang.table.goto(state, v.symbol).unwrap();
    v.flags = 0;
    v.is_error_node = false;
    v.span = (1, 2);
    raw.stack = m.arena.push_stack(Some(caller), v).unwrap();
    let island = m.arena.push_island(None, 0).unwrap();
    raw.phase = HeadPhase::ErrorMode(island);
    let mut folded = raw;
    v.contained_err = true;
    v.state = lang.table.goto(outer, v.symbol).unwrap();
    v.span = (0, 2);
    folded.stack = m.arena.push_stack(Some(base), v).unwrap();
    let skip = Step::Skip { look, island, extra: false };
    folded.journal = Some(m.arena.push_journal(None, 0, skip).unwrap());
    let mut f = make_frontier(raw, 0, 0, 0, 0);
    f.pasts = vec![raw, folded];
    f.island_skips = 1;
    let one = ReturnTarget { caller, state, depth: 1, past_idx: 0, end_pos: 1, is_empty_root: false };
    let targets = [one, ReturnTarget { caller: base, state: outer, past_idx: 1, ..one }];
    let fuel = Invocation::new(3);
    let work = Work::new(Some(&fuel), Phase::Recover);
    assert!(super::dag::return_offers(&m, &f, look, &targets, false, work).is_err());
}
