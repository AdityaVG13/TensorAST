//! Focused N2.3 unit tests for unified `deferred/` rejected frontiers (`Session::from_deferred`).

use super::session::{rejected, rejected_joined};
use super::tests::{compile_fixture, symbol_id};
use crate::control::Invocation;
use crate::language::{END, Language};
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;
use crate::parse::recovery::facts::State;
use std::sync::OnceLock;

fn conflict_grammar() -> &'static Language {
    static LANG: OnceLock<Language> = OnceLock::new();
    LANG.get_or_init(|| {
        compile_fixture(
            r#"{
        "name": "deferred_conflict_test",
        "conflicts": [["lhs", "rhs"]],
        "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
        "rules": {
            "program": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
            "stmt": {
                "type": "CHOICE",
                "members": [
                    { "type": "SEQ", "members": [
                        { "type": "SYMBOL", "name": "lhs" },
                        { "type": "STRING", "value": "=" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": ";" }
                    ]},
                    { "type": "SEQ", "members": [
                        { "type": "SYMBOL", "name": "rhs" },
                        { "type": "STRING", "value": ":" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": ";" }
                    ]}
                ]
            },
            "lhs": { "type": "SYMBOL", "name": "id" },
            "rhs": { "type": "SYMBOL", "name": "id" },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#,
            None,
        )
    })
}

fn base_state(language: &Language) -> State {
    State {
        state: language.table.start,
        symbol: END,
        extra: false,
        start: 0,
        end: 0,
        cost: 0,
        has_error: false,
        empty_end: Some(0),
    }
}

fn owner_path(language: &Language, symbol: u16) -> Vec<State> {
    let base = base_state(language);
    let next = language.table.goto(base.state, symbol).expect("goto symbol");
    vec![
        base,
        State {
            state: next,
            symbol,
            extra: false,
            start: 0,
            end: 1,
            cost: 1,
            has_error: false,
            empty_end: None,
        },
    ]
}

#[test]
fn deferred_rejected_certifies_complete_cost_without_early_resume() {
    let language = conflict_grammar();
    let source = b"a = b; c = ; d = e;";
    let mut input = Input::with_ranges_and_control(language, source, &[], None).expect("input");
    let cursor = ProbeCursor {
        pos: 0,
        snapshot: 0,
    };
    let witness = rejected(
        language,
        source,
        vec![base_state(language)],
        0,
        cursor,
        None,
        &mut input,
    )
    .expect("complete witness");
    assert!(!witness.eof, "complete witness must accept the document");
    assert!(witness.cost > 0, "damaged input must carry positive repair cost");
}

#[test]
fn deferred_rejected_joined_selects_cheaper_owner_and_respects_fuel() {
    let language = conflict_grammar();
    let owner_lhs = owner_path(language, symbol_id(language, "lhs"));
    let owner_rhs = owner_path(language, symbol_id(language, "rhs"));
    // Damaged token `!` at byte 2 followed by `: y;` so `rhs` owner wins with lower cost.
    let damaged = b"x ! : y;";
    let cursor = ProbeCursor {
        pos: 1,
        snapshot: 0,
    };
    let mut input = Input::with_ranges_and_control(language, damaged, &[], None).expect("input");
    let plan = rejected_joined(
        language,
        damaged,
        &[(owner_lhs.clone(), 0), (owner_rhs.clone(), 0)],
        cursor,
        None,
        &mut input,
        false,
    )
    .expect("joined plan");
    assert_eq!(
        plan.owner(),
        1,
        "rhs owner (expecting `:`) must win when `:` follows the skipped `!`"
    );
    assert!(plan.finished(), "joined proof must run to completion");

    // Tiny fuel budget must cleanly refuse (return None with control failure set).
    let invocation = Invocation::new(1);
    let mut budgeted = Input::with_ranges_and_control(language, damaged, &[], Some(&invocation))
        .expect("budgeted input");
    let refused = rejected_joined(
        language,
        damaged,
        &[(owner_lhs, 0), (owner_rhs, 0)],
        cursor,
        None,
        &mut budgeted,
        false,
    );
    assert!(refused.is_none());
    assert!(
        invocation.failure().is_some() || budgeted.refused(),
        "tiny fuel budget must record Refusal, not silently pick a plan"
    );
}
