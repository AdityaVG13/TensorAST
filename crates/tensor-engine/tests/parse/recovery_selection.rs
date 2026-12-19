use super::compile_grammar_json;
use super::recovery_cases::{assert_recovery_family, assert_recovery_probes};
use super::tree_shape::assert_dump;

pub(super) fn terminated_mark(comment: &str) -> (tensor_engine::Language, tensor_engine::Language) {
    let grammar = tensor_json::json!({
        "name": "probe",
        "rules": {
            "root": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "!"}, {"type": "STRING", "value": ";"}
            ]},
            (comment): {"type": "PATTERN", "value": "#+"}
        },
        "extras": [{"type": "PATTERN", "value": "[ \n]+"}, {"type": "SYMBOL", "name": comment}]
    });
    crate::parse::compile_pair(&grammar.to_string(), None)
}

#[test]
fn an_empty_error_starts_after_padding_but_includes_hidden_tokens() {
    let (compiled, loaded) = terminated_mark("_comment");
    for language in [&compiled, &loaded] {
        for (source, span, point) in [
            (" \n  ", 4..4, (1, 2)),
            ("  #  ", 2..5, (0, 2)),
            ("", 0..0, (0, 0)),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            assert_eq!((root.kind(), root.child_count()), ("ERROR", 0));
            assert_eq!(root.start_byte()..root.end_byte(), span, "{source:?}");
            assert_eq!(root.range().start_point, point);
        }
    }
}

#[test]
fn a_leading_comment_does_not_turn_a_duplicate_into_an_inner_operand() {
    let (compiled, loaded) = terminated_mark("comment");
    for language in [&compiled, &loaded] {
        for source in ["#! !;", "#! !;!", "#! !;@", "#!!;!"] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            assert_eq!(root.kind(), "root", "{source:?}");
            assert_eq!(root.child(0).unwrap().kind(), "comment");
            let error = root.child(1).unwrap();
            assert_eq!(error.kind(), "ERROR", "{source:?}");
            assert_eq!(error.start_byte()..error.end_byte(), 1..2);
            let kept = root.child(2).unwrap();
            assert_eq!(kept.kind(), "!");
            assert_eq!(kept.end_byte(), root.child(3).unwrap().start_byte());
        }
    }
}

#[test]
fn an_unrecognized_byte_before_a_required_token_preserves_the_earlier_repair() {
    let grammar = r#"{"name":"probe","rules":{"root":{"type":"SEQ","members":[
        {"type":"STRING","value":"!"},{"type":"STRING","value":";"},
        {"type":"STRING","value":"!"},{"type":"STRING","value":";"}]}},
        "extras":[{"type":"PATTERN","value":" +"}]}"#;
    let (compiled, loaded) = super::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        for (source, errors) in [
            ("!; ;!@;!", &[(2, 3..4), (4, 5..6), (6, 7..8)][..]),
            ("!; ;!@;@", &[(2, 3..4), (4, 5..6), (6, 7..8)]),
            ("!; ;!@;;", &[(2, 3..4), (4, 5..7)]),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            assert_eq!(root.child_count() as usize, 4 + errors.len(), "{source:?}");
            for (index, span) in errors {
                let error = root.child(*index).unwrap();
                assert_eq!(error.kind(), "ERROR", "{source:?}");
                assert_eq!(&(error.start_byte()..error.end_byte()), span);
            }
        }
    }
}

#[test]
fn a_completed_item_stays_clean_when_its_parent_cannot_finish() {
    let grammar = r#"{"name":"probe","rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"("},
            {"type":"SYMBOL","name":"row"},{"type":"STRING","value":")"}]},
        "row":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"STRING","value":";"}]}}}"#;
    let (compiled, loaded) = super::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        for (source, kind, last, missing) in [
            ("(!!;", "root", ")", true),
            ("(!!;@", "ERROR", "ERROR", false),
            ("(!!;)", "root", ")", false),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            assert_eq!(root.kind(), kind, "{source:?}");
            let error = root.child(1).unwrap();
            assert_eq!(error.kind(), "ERROR", "{source:?}");
            assert_eq!(error.start_byte()..error.end_byte(), 1..2);
            let row = root.child(2).unwrap();
            assert_eq!(row.kind(), "row");
            assert_eq!(row.start_byte()..row.end_byte(), 2..4);
            assert!(!row.has_error());
            let ending = root.child(3).unwrap();
            assert_eq!(ending.kind(), last);
            assert_eq!(ending.is_missing(), missing);
        }
    }
}

#[test]
fn an_incomplete_pair_keeps_the_first_operand_until_the_second_item_can_finish() {
    let grammar = r##"{"name":"probe","rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"STRING","value":";"},
            {"type":"STRING","value":"!"},{"type":"STRING","value":";"}]},
        "comment":{"type":"PATTERN","value":"#+"}},
        "extras":[{"type":"PATTERN","value":" +"},{"type":"SYMBOL","name":"comment"}]}"##;
    let (compiled, loaded) = super::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        for (source, kind, index, span) in [
            ("!!;", "ERROR", 1, 1..2),
            ("!@!;", "ERROR", 1, 1..3),
            ("!#!;", "ERROR", 2, 2..3),
            ("!#!;!;", "root", 0, 0..1),
            ("!!;!", "root", 0, 0..1),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            assert_eq!(root.kind(), kind, "{source:?}");
            let error = root.child(index).unwrap();
            assert_eq!(error.kind(), "ERROR", "{source:?}");
            assert_eq!(error.start_byte()..error.end_byte(), span, "{source:?}");
            if source.contains('#') {
                assert_eq!(root.child(1).unwrap().kind(), "comment");
            }
        }
    }
}

#[test]
fn a_completed_prefix_keeps_the_next_pair_free_to_insert_its_terminator() {
    let grammar = r#"{"name":"probe","rules":{
        "root":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"pair"}},
        "pair":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"STRING","value":";"},
            {"type":"STRING","value":"!"},{"type":"STRING","value":";"}]}},
        "extras":[{"type":"PATTERN","value":" +"}]}"#;
    let (compiled, loaded) = super::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        let tree = tensor_engine::parse::parse(language, b"!;!;! !;!");
        let root = tree.root();
        let first = root.child(0).unwrap();
        assert_eq!(first.kind(), "pair");
        assert!(!first.has_error());
        let error = root.child(1).unwrap();
        assert_eq!(error.kind(), "ERROR");
        assert_eq!(error.start_byte()..error.end_byte(), 4..5);
        let second = root.child(2).unwrap();
        assert_eq!(second.kind(), "pair");
        assert_eq!(second.start_byte()..second.end_byte(), 6..9);
        let missing = second.child(3).unwrap();
        assert_eq!(missing.kind(), ";");
        assert!(missing.is_missing());
    }
}

#[test]
fn a_second_duplicate_leaves_the_complete_row_between_the_two_errors() {
    let grammar = r##"{"name":"probe","rules":{
        "root":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"row"}},
        "row":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"STRING","value":";"}]},
        "comment":{"type":"PATTERN","value":"#+"}},
        "extras":[{"type":"PATTERN","value":" +"},{"type":"SYMBOL","name":"comment"}]}"##;
    let (compiled, loaded) = super::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        for (source, start) in [("!!;;", 1), ("! !;;", 2), ("!#!;;", 2)] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            let row = root.child(root.child_count() - 2).unwrap();
            assert_eq!(row.kind(), "row", "{source:?}");
            assert!(!row.has_error());
            assert_eq!(row.start_byte()..row.end_byte(), start..start + 2);
            assert_eq!(root.child(0).unwrap().kind(), "ERROR");
            assert_eq!(root.child(root.child_count() - 1).unwrap().kind(), "ERROR");
        }
    }
}

#[test]
fn a_line_break_before_a_comment_does_not_hide_the_final_terminator() {
    let (compiled, loaded) = terminated_mark("comment");
    for language in [&compiled, &loaded] {
        for source in ["!;#!;;", "!;\n#!;;", "!;\n#!@;", "!;\n#!@;;"] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            let error = root.child(1).unwrap();
            assert_eq!(error.kind(), "ERROR", "{source:?}");
            assert_eq!(error.start_byte(), 1);
            assert_eq!(error.end_byte() as usize, source.len() - 1);
            assert_eq!(root.child(2).unwrap().kind(), ";");
        }
    }
}

#[test]
fn a_long_comment_can_make_preserving_the_first_terminator_cheaper() {
    let (compiled, loaded) = terminated_mark("comment");
    for language in [&compiled, &loaded] {
        for (width, error_index, expected) in [(103, 1, 1..107), (104, 3, 106..109)] {
            let source = format!("!;{}!;;", "#".repeat(width));
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let error = tree.root().child(error_index).unwrap();
            assert_eq!(error.kind(), "ERROR", "{width}");
            assert_eq!(error.start_byte()..error.end_byte(), expected);
        }
    }
}

fn assert_uses_recognizers(language: &tensor_engine::Language) {
    assert!((0..language.deferred.len()).any(|id| {
        language
            .deferred
            .summary(u32::try_from(id).unwrap())
            .unwrap()
            .mechanism
            == tensor_engine::parse::deferred::Mechanism::Recognizers
    }));
}

fn lower_apply_precedence(grammar_json: &str) -> tensor_json::Value {
    let mut lower: tensor_json::Value = tensor_json::from_str(grammar_json).unwrap();
    lower["rules"]["apply"] = tensor_json::json!({
        "type": "PREC_DYNAMIC",
        "value": -2,
        "content": lower["rules"]["apply"].take()
    });
    lower["rules"]["_pat"] = tensor_json::json!({"type": "SYMBOL", "name": "apply"});
    lower
}

#[test]
#[allow(clippy::too_many_lines)]
fn recovery_selection_is_visible_prefix_guarded_and_version_ordered() {
    // Mutants: insert an invisible regex; sort missing symbols by dynamic
    // precedence; resume by arbitrary reductions after popping the comma;
    // allow a missing first symbol; let a hidden greedy regex eat b/c.
    let selection: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/selection.json"
    ))
    .expect("frozen CLI selection probes");
    for family in selection["families"].as_array().expect("families") {
        assert_recovery_probes(&family["grammar"].to_string(), family);
    }
    // The same nested frontier must spend room when its head is a word,
    // rather than qualifying only for the literal-only lexical proof.
    let mut nested_word = selection["families"]
        .as_array()
        .unwrap()
        .iter()
        .find(|family| family["grammar"]["name"] == "decision_nested_room_probe")
        .unwrap()["grammar"]
        .clone();
    nested_word["name"] = tensor_json::json!("decision_nested_word_room_probe");
    nested_word["word"] = tensor_json::json!("identifier");
    nested_word["rules"]["identifier"] = tensor_json::json!({"type":"PATTERN","value":"[x]"});
    for i in 0..3 {
        nested_word["rules"][format!("head_{i}")] =
            tensor_json::json!({"type":"SYMBOL","name":"identifier"});
    }
    let observed: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/decision-room-nested-word.json"
    ))
    .unwrap();
    assert_recovery_probes(&nested_word.to_string(), &observed);
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/decision-room-word.json"
    ));
    // A repeated word cannot use the singleton proof. Independent oracle
    // observations retain these same three complete trees on the fallback.
    let mut word_run: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/decision-room-word.json"
    ))
    .unwrap();
    word_run["grammar"]["name"] = tensor_json::json!("decision_room_word_run_probe");
    word_run["grammar"]["rules"]["identifier"]["value"] = tensor_json::json!("[x]+");
    assert_recovery_probes(&word_run["grammar"].to_string(), &word_run);
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/decision-room-padding.json"
    ));
    // CLI 0.25.10 failed-forest-probe: eliminating a hidden unit also removes
    // its dynamic contribution (the complete root logs score 0, not -2).
    let unit = r#"{
      "name":"failed_forest","word":"identifier",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"_fun"},{"type":"SYMBOL","name":"_pat"}]},{"type":"STRING","value":"="},{"type":"STRING","value":"("},{"type":"STRING","value":"x"},{"type":"STRING","value":")"},{"type":"STRING","value":"z"}]},
        "_fun":{"type":"PREC_DYNAMIC","value":-1,"content":{"type":"SEQ","members":[{"type":"SYMBOL","name":"_name"},{"type":"SYMBOL","name":"parameters"}]}},
        "_pat":{"type":"PREC_DYNAMIC","value":-2,"content":{"type":"SYMBOL","name":"apply"}},
        "_name":{"type":"SYMBOL","name":"identifier"},
        "parameters":{"type":"SYMBOL","name":"identifier"},
        "apply":{"type":"SEQ","members":[{"type":"SYMBOL","name":"identifier"},{"type":"SYMBOL","name":"identifier"}]},
        "identifier":{"type":"PATTERN","value":"[a-z]+"}
      },
      "conflicts":[["_name","apply"]],
      "extras":[{"type":"PATTERN","value":"\\s"}]
    }"#;
    // Distinct recursive tails force the caller-sensitive recognizer instead
    // of a finite proof. CLI recognizer-forest-probe has the same public trees.
    let mut nested: tensor_json::Value = tensor_json::from_str(unit).unwrap();
    nested["rules"]["root"] = tensor_json::json!({"type":"SEQ","members":[
        {"type":"STRING","value":"a"},{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"SYMBOL","name":"_fun"},{"type":"STRING","value":"="},{"type":"SYMBOL","name":"_left"}]},
            {"type":"SEQ","members":[{"type":"SYMBOL","name":"_pat"},{"type":"STRING","value":"="},{"type":"SYMBOL","name":"_right"}]}
        ]},{"type":"STRING","value":"z"}
    ]});
    for name in ["_left", "_right"] {
        nested["rules"][name] = tensor_json::json!({"type":"SEQ","members":[
            {"type":"STRING","value":"("},{"type":"CHOICE","members":[
                {"type":"STRING","value":"x"},{"type":"SYMBOL","name":name}
            ]},{"type":"STRING","value":")"}
        ]});
    }
    let nested = nested.to_string();
    let language = compile_grammar_json(&nested, None).unwrap();
    assert_uses_recognizers(&language);
    for grammar in [unit, nested.as_str()] {
        assert_dump(
            grammar,
            b"a f r = (x) z\n",
            "TSDUMP/2\n\
0\troot\t0\t14\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t7\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tapply\t2\t5\t0\t2\t0\t5\t-\tn\t-\t-\t-\t-\t2\n\
0.1.0\tidentifier\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1.1\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.2\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.3\t(\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.4\tx\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
0.5\t)\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.6\tz\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n",
        );
        let broken = "TSDUMP/2\n\
0\tERROR\t0\t11\t0\t0\t1\t0\t-\tn\t-\t-\t+\t+\t5\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tapply\t2\t5\t0\t2\t0\t5\t-\tn\t-\t-\t-\t-\t2\n\
0.1.0\tidentifier\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1.1\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.2\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.3\t(\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.4\tx\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n";
        assert_dump(grammar, b"a f r = (x\n", broken);
        if grammar == unit {
            // CLI lower-score-forest-probe: valid input keeps dynamic -1
            // over -2; ERROR instead keeps the cheaper one-root forest.
            let lower = lower_apply_precedence(grammar).to_string();
            assert_dump(
                &lower,
                b"a f r = (x) z\n",
                "TSDUMP/2\n\
0\troot\t0\t14\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t8\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tidentifier\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tparameters\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t1\n\
0.2.0\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.3\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.4\t(\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.5\tx\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
0.6\t)\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.7\tz\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n",
            );
            assert_dump(&lower, b"a f r = (x\n", broken);
        }
    }
    // The CLI recursive variant merges the wrapper continuations before
    // the unfinished suffix. Its failed head compares cost, not precedence.
    let mut lower = lower_apply_precedence(&nested);
    lower["rules"]["root"]["members"]
        .as_array_mut()
        .unwrap()
        .splice(
            2..2,
            [
                tensor_json::json!({"type":"STRING","value":"("}),
                tensor_json::json!({"type":"STRING","value":"x"}),
                tensor_json::json!({"type":"STRING","value":")"}),
            ],
        );
    let lower = lower.to_string();
    let language = compile_grammar_json(&lower, None).unwrap();
    assert_uses_recognizers(&language);
    let valid = "TSDUMP/2\n\
0\troot\t0\t18\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t11\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tidentifier\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tparameters\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t1\n\
0.2.0\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.3\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.4\t(\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.5\tx\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
0.6\t)\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.7\t(\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n\
0.8\tx\t13\t14\t0\t13\t0\t14\t-\ta\t-\t-\t-\t-\t0\n\
0.9\t)\t14\t15\t0\t14\t0\t15\t-\ta\t-\t-\t-\t-\t0\n\
0.10\tz\t16\t17\t0\t16\t0\t17\t-\ta\t-\t-\t-\t-\t0\n";
    assert_dump(&lower, b"a f r = (x) (x) z\n", valid);
    // CLI: one absent final token still keeps parameters, with MISSING z.
    assert_dump(
        &lower,
        b"a f r = (x) (x)\n",
        &valid
            .replace(
                "18\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t11",
                "16\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t11",
            )
            .replace(
                "z\t16\t17\t0\t16\t0\t17\t-\ta\t-\t-\t-\t-\t0",
                "z\t15\t15\t0\t15\t0\t15\t-\ta\t-\t+\t-\t+\t0",
            ),
    );
    assert_dump(
        &lower,
        b"a f r = (x) (x\n",
        "TSDUMP/2\n\
0\tERROR\t0\t15\t0\t0\t1\t0\t-\tn\t-\t-\t+\t+\t8\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tapply\t2\t5\t0\t2\t0\t5\t-\tn\t-\t-\t-\t-\t2\n\
0.1.0\tidentifier\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1.1\tidentifier\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.2\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.3\t(\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.4\tx\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
0.5\t)\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.6\t(\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n\
0.7\tx\t13\t14\t0\t13\t0\t14\t-\ta\t-\t-\t-\t-\t0\n",
    );
}
