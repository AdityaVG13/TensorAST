use super::machine::{Finish, Machine, Operator, RecoveryOutcome};
use super::publish::Publication;
use crate::parse::{Entry, builder::Builder, input::Input};

#[test]
fn replay_publishes_missing_leaf_in_reduced_document() {
    let source = b"a";
    let language = super::tests::compile_fixture(
        r#"{"name":"pair_fixture","rules":{"document":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}}}"#,
        None,
    );
    let mut input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut machine, mut head) =
        Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    for step in [Operator::Observe, Operator::Shift, Operator::Observe] {
        let RecoveryOutcome::Continue(next) = machine.apply(&mut input, head, step).expect("work")
        else {
            panic!("the physical prefix shifts before the missing symbol");
        };
        head = next;
    }
    let state = machine.arena.stack(head.stack).value.state;
    let symbol = language
        .table
        .action_cells(state)
        .find_map(|(symbol, actions)| {
            matches!(actions, [crate::table::Action::Shift { extra: false, .. }]).then_some(symbol)
        })
        .expect("the fixture requires a second token");
    let RecoveryOutcome::Continue(next) = machine
        .apply(&mut input, head, Operator::InsertMissing(symbol))
        .expect("work")
    else {
        panic!("missing shift");
    };
    let state = machine.arena.stack(next.stack).value.state;
    let action = language.table.actions(state, crate::language::END)[0];
    let RecoveryOutcome::Continue(next) = machine
        .apply(&mut input, next, Operator::Reduce(action))
        .expect("work")
    else {
        panic!("reduce the repaired document");
    };
    let RecoveryOutcome::CompleteDocument(winner) = machine
        .apply(&mut input, next, Operator::Finish(Finish::Accept))
        .expect("work")
    else {
        panic!("repaired document accepts");
    };
    let mut builder = Builder::new(1);
    let mut stack = vec![Entry::base(&language, language.table.start())];
    let mut position = 0;
    let mut frames = Vec::new();
    let published = Publication {
        language: &language,
        builder: &mut builder,
        stack: &mut stack,
        frames: &mut frames,
        input: &mut input,
        pos: &mut position,
    }
    .replay(
        &machine,
        winner,
        crate::parse::deferred::normal::Path::default(),
    )
    .expect("unlimited work");
    assert!(published, "the selected journal must publish");
    let root = stack.last().expect("root entry").node;
    let tree = builder
        .finish_with_control(&language, root, source, position, None)
        .expect("published document");
    let missing = tree.root().child(1).expect("required child");
    assert!(missing.is_missing());
    assert_eq!((missing.start_byte(), missing.end_byte()), (1, 1));
}
