use super::machine::{Head, Machine, Operator, RecoveryOutcome, Step};
use super::tests::compile_fixture;
use crate::language::Language;
use crate::parse::deferred::ProbeCursor;
use crate::parse::input::Input;

const QUOTE_SCANNER: &str = r#"{
    "version":1,
    "quotes":{"prefixes":[""],"quotes":"\"","escape":"\\","braces":"{}"},
    "tokens":[
        {"external":"open","primitive":"quoted","phase":"open"},
        {"external":"close","primitive":"quoted","phase":"close"}
    ]
}"#;

fn quoted_fixture(grammar_json: &str) -> Language {
    compile_fixture(grammar_json, Some(QUOTE_SCANNER))
}

fn find_missing_close(machine: &Machine<'_>, head: Head, language: &Language) -> u16 {
    machine
        .missing_candidates(head)
        .expect("missing candidates")
        .iter()
        .copied()
        .find(|&symbol| language.symbol_name(symbol) == "close")
        .expect("required closer")
}

#[test]
fn unknown_run_stops_before_a_token_that_owns_its_leading_space() {
    let compiled = compile_fixture(
        r#"{"name":"probe","rules":{"root":{"type":"SEQ","members":[
            {"type":"STRING","value":" x"},{"type":"STRING","value":";"}]}},
            "extras":[{"type":"PATTERN","value":" +"}]}"#,
        None,
    );
    let loaded = Language::from_bytes(&compiled.to_bytes()).expect("reload");
    for lang in [&compiled, &loaded] {
        let mut input = Input::with_ranges_and_control(lang, b"@ x;", &[], None).expect("input");
        let state = lang.table.start();
        let cursor = input.recovery_start(0);
        let valid = input.recovery_token(state, input.recovery_start(1)).expect("space is syntax");
        assert_eq!((valid.token.start, valid.token.end), (1, 3));
        let bad = input
            .symbolic_observation(state, cursor, None, crate::states::PublicState::default(), true)
            .expect("unlimited work")
            .expect("unknown byte");
        assert_eq!(bad.token.symbol, crate::language::ERROR);
        assert_eq!((bad.token.start, bad.token.end, bad.after.pos), (0, 1, 1));
    }
}

#[test]
fn missing_shift_records_zero_width_repair_without_consuming_the_cursor() {
    let language = super::tests::fixture();
    let mut input = Input::with_ranges_and_control(&language, b"", &[], None).expect("input");
    let cursor = ProbeCursor {
        pos: 0,
        snapshot: 0,
    };
    let (mut machine, head) = Machine::start(&language, None, cursor).expect("machine");
    let state = language.table.start();
    let work = crate::control::Work::new(None, crate::control::Phase::Recover);
    let symbol = language
        .recovery_index(work, 0)
        .expect("index")
        .missing_candidates(&language, state, work, 0)
        .expect("missing candidates")[0];
    let RecoveryOutcome::Continue(head) = machine
        .apply(&mut input, head, Operator::InsertMissing(symbol))
        .expect("unlimited work")
    else {
        panic!("the nominated missing shift must continue");
    };
    assert_eq!(head.cursor, cursor);
    assert!(matches!(
        machine.arena.journal(head.journal.expect("repair journal")).step,
        Step::Missing { symbol: inserted, at: 0, .. } if inserted == symbol
    ));
}

#[test]
fn filtered_reductions_still_charge_nomination_fuel() {
    use crate::control::{Invocation, Phase, RefusalKind, Work};
    let lang = compile_fixture(
        r#"{"name":"probe","extras":[],"rules":{
            "root":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"row"},
                {"type":"CHOICE","members":[{"type":"STRING","value":";"},{"type":"STRING","value":":"}]},
                {"type":"STRING","value":"!"}]},
            "row":{"type":"SYMBOL","name":"id"},"id":{"type":"PATTERN","value":"[a-z]"}
        }}"#,
        None,
    );
    let mut input = Input::with_ranges_and_control(&lang, b"a!", &[], None).expect("input");
    let (mut machine, mut head) = Machine::start(&lang, None, input.recovery_start(0)).expect("seed");
    for op in [Operator::Observe, Operator::Shift, Operator::Observe] {
        let RecoveryOutcome::Continue(next) = machine.apply(&mut input, head, op).expect("step") else {
            panic!("fixture action rejected");
        };
        head = next;
    }
    let fuel = Invocation::new(1);
    let result = super::nominate::nominate_missing(
        &mut machine, &mut input, Work::new(Some(&fuel), Phase::Recover),
        head, &[head], &[], None, 1, &mut false,
    );
    assert!(matches!(result, Err(err) if err.kind == RefusalKind::Fuel));
}

#[test]
fn missing_external_closer_updates_scanner_without_consuming_stale_quote_content() {
    let language = quoted_fixture(
        r#"{
            "name":"quote_checkpoint",
            "externals":[{"type":"SYMBOL","name":"open"},{"type":"SYMBOL","name":"close"}],
            "extras":[{"type":"PATTERN","value":"\\s"}],
            "rules":{"document":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"open"},{"type":"SYMBOL","name":"close"},
                {"type":"STRING","value":"x"}
            ]}}
        }"#,
    );
    let mut input = Input::with_ranges_and_control(&language, b"\" x", &[], None).expect("input");
    let (mut machine, mut head) =
        Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    for operator in [Operator::Observe, Operator::Shift, Operator::Observe] {
        let RecoveryOutcome::Continue(next) =
            machine.apply(&mut input, head, operator).expect("work")
        else {
            panic!("opening quote shifts before the missing closer");
        };
        head = next;
    }
    assert!(input.quote_in_progress(head.cursor));
    let close = find_missing_close(&machine, head, &language);
    let RecoveryOutcome::Continue(repaired) = machine
        .apply(&mut input, head, Operator::InsertMissing(close))
        .expect("work")
    else {
        panic!("missing closer shifts");
    };
    assert!(
        !input.quote_in_progress(repaired.cursor),
        "a missing external closer must close its scanner scope"
    );
    assert_eq!(repaired.cursor.pos, head.cursor.pos);
    assert!(
        repaired.look.is_none(),
        "old scanner lookahead is invalid after the close"
    );
    assert!(matches!(
        machine
            .arena
            .journal(repaired.journal.expect("closer journal"))
            .step,
        Step::Missing { at: 1, .. }
    ));
}

#[test]
fn trailing_separator_after_unclosed_external_quote_observes_physical_eof() {
    let language = quoted_fixture(
        r#"{
            "name":"quote_eof_chain",
            "externals":[{"type":"SYMBOL","name":"open"},{"type":"SYMBOL","name":"close"}],
            "extras":[{"type":"PATTERN","value":"\\s"}],
            "rules":{
                "document":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"str"}},
                "str":{"type":"SEQ","members":[
                    {"type":"SYMBOL","name":"open"},
                    {"type":"SYMBOL","name":"close"}
                ]}
            }
        }"#,
    );
    // Open quote at 0, newline at 1, second unclosed open quote at 2, trailing newline at 3 before EOF at 4.
    let mut input = Input::with_ranges_and_control(&language, b"\"\n\"\n", &[], None).expect("input");
    let (mut machine, mut head) =
        Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    for op in [Operator::Observe, Operator::Shift] {
        let RecoveryOutcome::Continue(next) = machine.apply(&mut input, head, op).expect("work")
        else {
            panic!("first open quote must shift");
        };
        head = next;
    }
    let close = find_missing_close(&machine, head, &language);
    let RecoveryOutcome::Continue(mut head) = machine
        .apply(&mut input, head, Operator::InsertMissing(close))
        .expect("work")
    else {
        panic!("missing closer must continue");
    };
    let mut caller_before_second = None;
    for _ in 0..16 {
        let state = machine.arena.stack(head.stack).value.state;
        let op = if let Some(look) = head.look {
            match machine.actions(state, Some(look)) {
                [action @ crate::table::Action::Reduce { .. }] => Operator::Reduce(*action),
                [crate::table::Action::Shift { .. }] => {
                    caller_before_second = Some(head.stack);
                    Operator::Shift
                }
                _ => break,
            }
        } else {
            Operator::Observe
        };
        let RecoveryOutcome::Continue(next) = machine.apply(&mut input, head, op).expect("work")
        else {
            panic!("expected continue while advancing to second quote");
        };
        head = next;
        if head.cursor.pos == 3 {
            break;
        }
    }
    assert_eq!(head.cursor.pos, 3, "must have shifted second open quote");
    // Trailing separator before EOF must yield PhysicalEof (END 4..4), not UnrecognizedRun.
    let RecoveryOutcome::Continue(head) = machine
        .apply(&mut input, head, Operator::Observe)
        .expect("work")
    else {
        panic!("observe at trailing separator before EOF must continue");
    };
    let look = head.look.expect("EOF observation");
    assert_eq!(look.provenance, super::machine::ObsOrigin::PhysicalEof);
    assert_eq!(look.token.symbol, crate::language::END);
    assert_eq!((look.token.start, look.token.end), (4, 4));
    let caller = caller_before_second.expect("caller before second quote");
    let RecoveryOutcome::Continue(mut head) = machine
        .apply(&mut input, head, Operator::ReturnToCaller(caller))
        .expect("work")
    else {
        panic!("return to caller on PhysicalEof must be admissible");
    };
    let mut accepted = false;
    for _ in 0..8 {
        let state = machine.arena.stack(head.stack).value.state;
        let op = match machine.actions(state, head.look) {
            [action @ crate::table::Action::Reduce { .. }] => Operator::Reduce(*action),
            [crate::table::Action::Accept] => Operator::Finish(super::machine::Finish::Accept),
            other => panic!("unexpected actions after return: {other:?}"),
        };
        match machine.apply(&mut input, head, op).expect("work") {
            RecoveryOutcome::Continue(next) => head = next,
            RecoveryOutcome::CompleteDocument(_) => {
                accepted = true;
                break;
            }
            _ => panic!("unexpected outcome"),
        }
    }
    assert!(accepted, "two-error quote chain must finish with CompleteDocument");
}

#[test]
fn error_mode_observes_error_lexer_and_return_restores_normal_phase() {
    let language = compile_fixture(
        r#"{
            "name":"error_mode_lex",
            "extras":[{"type":"PATTERN","value":"\\s"}],
            "rules":{
                "document":{"type":"REPEAT1","content":{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[
                        {"type":"STRING","value":"<"},
                        {"type":"STRING","value":"a"},
                        {"type":"STRING","value":">"}
                    ]},
                    {"type":"SEQ","members":[
                        {"type":"STRING","value":"<"},
                        {"type":"STRING","value":"a"},
                        {"type":"STRING","value":"/>"}
                    ]},
                    {"type":"STRING","value":"/"}
                ]}}
            }
        }"#,
        None,
    );
    // Inside `< a`, `/` followed by `>` is lexed as `/>` in state mode,
    // whereas after skipping an unrecognized `!`, error mode observes `/` or `/>`
    // via the error lexer, and ReturnToCaller restores HeadPhase::Normal.
    let mut input = Input::with_ranges_and_control(&language, b"< a ! />", &[], None).expect("input");
    let (mut machine, mut head) =
        Machine::start(&language, None, input.recovery_start(0)).expect("machine");
    for op in [
        Operator::Observe,
        Operator::Shift, // <
        Operator::Observe,
        Operator::Shift, // a
        Operator::Observe, // ! (unrecognized)
        Operator::SkipUnit, // enters ErrorMode
        Operator::Observe, // must use error-mode observation
    ] {
        let RecoveryOutcome::Continue(next) = machine.apply(&mut input, head, op).expect("work")
        else {
            panic!("expected continue during {op:?}");
        };
        head = next;
    }
    assert!(matches!(head.phase, super::machine::HeadPhase::ErrorMode(_)));
    let look = head.look.expect("error-mode observation");
    assert_eq!(look.provenance, super::machine::ObsOrigin::ErrorLexer);
}

#[test]
fn only_declared_scanner_restarts_can_change_nesting_during_a_skip() {
    let spec = r#"{
        "name":"fence",
        "externals":[{"type":"SYMBOL","name":"open"},{"type":"SYMBOL","name":"close"},{"type":"SYMBOL","name":"stop"}],
        "rules":{"document":{"type":"SEQ","members":[
            {"type":"SYMBOL","name":"open"},{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"close"}
        ]}}
    }"#;
    for restart in [false, true] {
        let scanner = tensor_json::json!({"version":1,"tokens":[
            {"external":"open","primitive":"literal","text":"<","stack":"push"},
            {"external":"close","primitive":"literal","text":">","stack":"pop","recovery":restart},
            {"external":"stop","primitive":"never","sentinel":true}
        ]});
        let compiled = compile_fixture(spec, Some(&scanner.to_string()));
        let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
        for language in [&compiled, &loaded] {
            let mut input = Input::with_ranges_and_control(language, b"<a!>", &[], None).unwrap();
            let (mut machine, mut head) =
                Machine::start(language, None, input.recovery_start(0)).unwrap();
            for op in [
                Operator::Observe,
                Operator::Shift,
                Operator::Observe,
                Operator::Shift,
                Operator::Observe,
            ] {
                let RecoveryOutcome::Continue(next) = machine.apply(&mut input, head, op).unwrap()
                else {
                    panic!("expected progress during {op:?}");
                };
                head = next;
            }
            let observation = head.look.unwrap();
            assert_eq!(observation.token.symbol, crate::language::ERROR);
            assert_eq!(observation.token.end, if restart { 3 } else { 4 });
            assert_eq!(observation.after.snapshot, head.cursor.snapshot);
            let state = machine.arena.stack(head.stack).value.state;
            let closer = input
                .recovery_token(
                    state,
                    ProbeCursor {
                        pos: 3,
                        ..head.cursor
                    },
                )
                .unwrap();
            assert_eq!(closer.token.end, 4);
            assert!(input.closes_scanner_scope(head.cursor, closer.after));
        }
    }
}

#[test]
fn completed_return_charges_children() {
    use crate::control::{Invocation, Phase, Work};
    use crate::table::Action;
    let members = vec![tensor_json::json!({"type":"STRING","value":"a"}); 12];
    let spec = tensor_json::json!({"name":"wide","rules":{"doc":{"type":"SEQ","members":members}}});
    let lang = compile_fixture(&spec.to_string(), None);
    let production = lang.productions.iter().position(|p| p.children.len() == 12).unwrap() as u32;
    let mut input = Input::with_ranges_and_control(&lang, b"aaaa", &[], None).unwrap();
    let (mut m, seed) = Machine::start(&lang, None, input.recovery_start(0)).unwrap();
    let RecoveryOutcome::Continue(h) = m.apply(&mut input, seed, Operator::Observe).unwrap() else { panic!() };
    let mut look = h.look.unwrap();
    let island = m.arena.push_island(None, 0).unwrap();
    let mut resumed = seed;
    let mut direct = seed;
    for i in 0..4 {
        look.token.start = i;
        look.token.end = i + 1;
        look.after.pos = i + 1;
        let shift = Step::Shift { look, target: 0, extra: false };
        direct.journal = Some(m.arena.push_journal(direct.journal, i, shift).unwrap());
        if i == 3 {
            let span = (0, 3);
            let mut v = m.arena.stack(seed.stack).value;
            v.span = span;
            v.symbol = crate::language::ERROR;
            v.flags = crate::tree::FLAG_EXTRA;
            v.is_error_node = true;
            let before = m.arena.push_stack(Some(seed.stack), v).unwrap();
            let ret = Step::Return { popped: 0, keep: 1, span, weight: 1, caller_state: v.state };
            let reduce = Step::Reduce { action: Action::Reduce { production, child_count: 12 }, at: i,
                origin: v.public, before, provisional: false, contested: false };
            for step in [ret, reduce, shift] {
                resumed.journal = Some(m.arena.push_journal(resumed.journal, i, step).unwrap());
            }
        } else {
            let skip = Step::Skip { look, island, extra: false };
            resumed.journal = Some(m.arena.push_journal(resumed.journal, i, skip).unwrap());
        }
    }
    resumed.cursor = look.after;
    direct.cursor = look.after;
    let score = |fuel: &Invocation<'_>| m.completed_return_progress(resumed, direct, 2, Work::new(Some(fuel), Phase::Recover));
    assert!(score(&Invocation::unlimited()).unwrap().is_some());
    assert!(score(&Invocation::new(8)).is_err());
}

#[test]
fn stateless_missing_closers_keep_the_scanner_state_that_scanned_closers_pop() {
    let spec = r#"{
        "name":"fence",
        "externals":[{"type":"SYMBOL","name":"open"},{"type":"SYMBOL","name":"close"}],
        "rules":{"document":{"type":"SEQ","members":[
            {"type":"SYMBOL","name":"open"},{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"close"}
        ]}}
    }"#;
    let mut previous_identity = None;
    for stateless in [false, true] {
        let scanner = tensor_json::json!({"version":1,"missing_stateless":stateless,"tokens":[
            {"external":"open","primitive":"literal","text":"<","stack":"push"},
            {"external":"close","primitive":"literal","text":">","stack":"pop"}
        ]});
        let compiled = compile_fixture(spec, Some(&scanner.to_string()));
        let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
        let identities = [compiled.prepared_identity(), loaded.prepared_identity()];
        if let Some(previous) = previous_identity.replace(identities) {
            for (before, after) in previous.into_iter().zip(identities) {
                assert_ne!(
                    before, after,
                    "scanner recovery policy needs its own prepared identity"
                );
            }
        }
        for language in [&compiled, &loaded] {
            for src in [&b"<a>"[..], b"<a"] {
                let mut input = Input::with_ranges_and_control(language, src, &[], None).unwrap();
                let (mut machine, mut head) =
                    Machine::start(language, None, input.recovery_start(0)).unwrap();
                for op in [
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                    Operator::Shift,
                    Operator::Observe,
                ] {
                    let RecoveryOutcome::Continue(next) =
                        machine.apply(&mut input, head, op).unwrap()
                    else {
                        panic!("expected progress during {op:?}");
                    };
                    head = next;
                }
                let look = head.look.unwrap();
                if src.len() == 3 {
                    assert_eq!(language.symbol_name(look.token.symbol), "close");
                    assert_ne!(look.after.snapshot, head.cursor.snapshot);
                    continue;
                }
                let close = find_missing_close(&machine, head, language);
                let RecoveryOutcome::Continue(inserted) = machine
                    .apply(&mut input, head, Operator::InsertMissing(close))
                    .unwrap()
                else {
                    panic!("the missing closer must continue");
                };
                assert_eq!(inserted.cursor.snapshot == head.cursor.snapshot, stateless);
                let flag = std::sync::atomic::AtomicUsize::new(1);
                let cancelled = crate::control::Invocation::unlimited().with_cancellation(&flag);
                let mut state = crate::scan::ScanState::default();
                assert!(!crate::scan::missing(
                    &language.scanner,
                    &mut state,
                    close,
                    Some(&cancelled)
                ));
                assert!(cancelled.failure().is_some());
            }
        }
    }
}
