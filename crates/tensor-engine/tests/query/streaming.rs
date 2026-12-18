use super::{root, languages, compile_grammar_json};
use crate::support::lang_cache;
use std::fs;
use tensor_engine::query::{Query, QueryCursor};
use tensor_engine::parse::parse;

#[test]
#[cfg(feature = "compiler")]
fn definite_captures_stream_on_scratch_grammar() {
    type StreamCase<'a> = (&'a str, usize, &'a [(u32, u32)]);
    let grammar = r#"{
        "name": "stream_captures",
        "extras": [{"type": "PATTERN", "value": "[ \\t\\n]+"}],
        "rules": {
            "source": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "block"}},
            "block": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "hdr"},
                {"type": "SYMBOL", "name": "id"},
                {"type": "SYMBOL", "name": "body"}
            ]},
            "body": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "{"},
                {"type": "REPEAT", "content": {"type": "CHOICE", "members": [
                    {"type": "SYMBOL", "name": "fn_item"},
                    {"type": "SYMBOL", "name": "var_item"},
                    {"type": "SYMBOL", "name": "alt_item"}
                ]}},
                {"type": "STRING", "value": "}"}
            ]},
            "fn_item": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "fn"},
                {"type": "SYMBOL", "name": "id"}
            ]},
            "var_item": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "var"},
                {"type": "SYMBOL", "name": "id"}
            ]},
            "alt_item": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "alt"},
                {"type": "SYMBOL", "name": "id"}
            ]},
            "id": {"type": "PATTERN", "value": "[a-z]+"}
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");
    let assert_method_stream = |query: &Query, cases: &[StreamCase<'_>]| {
        for &(source, expected_matches, expected_stream) in cases {
            let tree = parse(&language, source.as_bytes());
            let mut cursor = QueryCursor::new();
            assert_eq!(
                cursor.matches(query, tree.root(), source.as_bytes()).len(),
                expected_matches,
                "{source}"
            );
            let stream: Vec<(u32, u32)> = cursor
                .captures(query, tree.root(), source.as_bytes())
                .iter()
                .filter(|(matched, cap)| {
                    &*query.capture_names()[matched.captures[*cap].index as usize] == "method"
                })
                .map(|(matched, cap)| {
                    let node = matched.captures[*cap].node;
                    (node.start_byte(), node.end_byte())
                })
                .collect();
            assert_eq!(stream, expected_stream, "{source}");
        }
    };
    let definite = Query::new(
        &language,
        "(block (id) (body [(var_item) (fn_item \"fn\" (id) @name)])) @method",
    )
    .expect("definite query");
    assert_method_stream(
        &definite,
        &[
            ("hdr p { alt x }", 0, &[(0, 15)]),
            ("hdr p { fn f fn g }", 2, &[(0, 19)]),
        ],
    );
    let indefinite = Query::new(
        &language,
        "(block (id) (body (fn_item \"fn\" (id) @name))) @method",
    )
    .expect("indefinite query");
    assert_method_stream(
        &indefinite,
        &[
            ("hdr c { alt x }", 0, &[]),
            ("hdr c { fn f fn g }", 2, &[(0, 19), (0, 19)]),
        ],
    );
}

#[test]
#[cfg(feature = "compiler")]
#[ignore = "holdout fixture; run via --ignored"]
fn definite_captures_stream_with_or_without_a_completed_match() {
    // A rooted pattern releases its captures as soon as it sits on a definite
    // step, whether or not it ever completes there, and a release that happens
    // before a second match of the same pattern forks off streams once. Oracle
    // (`~/Downloads/ts-oracles/ta-oracle/target-new/release/ta-query-observer
    // swift --query grammars/swift/queries/tags.scm`, source on stdin, `C`
    // rows): the `definition.method` pattern over
    //   `protocol P {\n  var x: Int { get }\n}\n`     -> one capture, no match
    //   `protocol P {\n  func f()\n  func g()\n}\n`    -> one capture, two matches
    //   `class C {\n  func f() {}\n  func g() {}\n}\n` -> two captures, two matches
    // (the class body releases only inside each member, after the fork).
    // Mutants: simulate only roots that completed; drop the root capture from
    // the simulated state; treat a body-less alternation arm as a completed
    // body.
    let (grammar, scanner) = lang_cache::load_repo_grammar("swift");
    let language = compile_grammar_json(&grammar, scanner.as_deref()).expect("swift grammar compiles");
    let tags = fs::read_to_string(root().join("grammars/swift/queries/tags.scm"))
        .expect("swift tags query pack");
    let query = Query::new(&language, &tags).expect("swift tags pack compiles");
    for (source, matches, streamed) in [
        ("protocol P {\n  var x: Int { get }\n}\n", 0, vec![(0, 35)]),
        (
            "protocol P {\n  func f()\n  func g()\n}\n",
            2,
            vec![(0, 36)],
        ),
        (
            "class C {\n  func f() {}\n  func g() {}\n}\n",
            2,
            vec![(0, 39), (0, 39)],
        ),
    ] {
        let tree = parse(&language, source.as_bytes());
        let mut cursor = QueryCursor::new();
        let reported = cursor
            .matches(&query, tree.root(), source.as_bytes())
            .iter()
            .filter(|matched| {
                matched.captures.iter().any(|capture| {
                    &*query.capture_names()[capture.index as usize] == "definition.method"
                })
            })
            .count();
        assert_eq!(reported, matches, "{source:?} completed matches");
        let stream: Vec<(u32, u32)> = cursor
            .captures(&query, tree.root(), source.as_bytes())
            .iter()
            .filter(|(matched, capture)| {
                &*query.capture_names()[matched.captures[*capture].index as usize]
                    == "definition.method"
            })
            .map(|(matched, capture)| {
                let node = matched.captures[*capture].node;
                (node.start_byte(), node.end_byte())
            })
            .collect();
        assert_eq!(stream, streamed, "{source:?} streamed captures");
    }
}

#[test]
fn query_refusal_is_private_bounded_and_retry_preserves_retained_handles() {
    use tensor_engine::control::{Invocation, Phase, RefusalKind};
    let language = &languages()["json"];
    let source = format!("[\"{}\",1,2]", "a".repeat(16_384));
    let source = source.as_bytes();
    let tree = parse(language, source);
    let retained = tree.root();
    let shape = retained.to_sexp();
    let query = Query::new(language, "((string) @s (#not-match? @s \"z\"))").unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(1..u32::try_from(source.len()).unwrap() - 5);
    cursor.set_match_limit(0);
    assert!(cursor.matches(&query, retained, source).is_empty());
    assert!(cursor.did_exceed_match_limit());
    cursor.set_match_limit(8);

    for capture_mode in [false, true] {
        let mut interior = false;
        let mut progress = |p: &tensor_engine::control::Progress| {
            assert_eq!(p.phase, Phase::Query);
            if p.work >= 512 {
                interior = true;
                false
            } else {
                true
            }
        };
        let control = Invocation::unlimited().with_progress(&mut progress);
        let refusal = if capture_mode {
            cursor
                .captures_with_control(&query, retained, source, &control)
                .unwrap_err()
        } else {
            cursor
                .matches_with_control(&query, retained, source, &control)
                .unwrap_err()
        };
        assert_eq!(
            (refusal.kind, refusal.phase),
            (RefusalKind::Callback, Phase::Query)
        );
        assert!(
            refusal.work <= 768,
            "predicate polling must bound interior work"
        );
        let sticky = cursor
            .matches_with_control(&query, retained, source, &control)
            .unwrap_err();
        assert_eq!(sticky, refusal, "the same permission cannot be renewed");
        drop(control);
        assert!(
            interior,
            "the callback must interrupt inside a long predicate"
        );
        assert_eq!(cursor.match_limit(), 8);
        assert!(cursor.did_exceed_match_limit());
    }
    let zero = Invocation::new(0);
    let refusal = cursor
        .matches_with_control(&query, retained, source, &zero)
        .expect_err("zero fuel must not publish query matches");
    assert_eq!(
        (refusal.kind, refusal.phase),
        (RefusalKind::Fuel, Phase::Query)
    );
    assert!(
        cursor.did_exceed_match_limit(),
        "denial must retain previous cursor status"
    );
    assert_eq!(tree.root(), retained);
    assert_eq!(retained.to_sexp(), shape);
    let retry = Invocation::unlimited();
    let matched = cursor
        .matches_with_control(&query, retained, source, &retry)
        .unwrap();
    assert_eq!(matched.len(), 1);
    assert_eq!(matched[0].captures[0].node.start_byte(), 1);
    assert_eq!(
        matched[0].captures[0].node.end_byte(),
        u32::try_from(source.len()).unwrap() - 5
    );
    let before = retry.work();
    let captures = cursor
        .captures_with_control(&query, retained, source, &retry)
        .unwrap();
    assert_eq!(captures.len(), 1);
    assert!(
        retry.work() > before,
        "successive operations share monotonically spent work"
    );
    assert!(!cursor.did_exceed_match_limit());
}

#[test]
fn an_invocation_does_not_extend_a_closed_query_lists_lifetime() {
    let language = &languages()["json"];
    let source = br#"{"a":[1,2],"b":[3]}"#;
    let tree = parse(language, source);
    let query = Query::new(language, "(number) @n\n(array (number) @n) @a").unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(3);
    let control = tensor_engine::control::Invocation::unlimited();
    let matches = cursor
        .matches_with_control(&query, tree.root(), source, &control)
        .unwrap();
    assert_eq!(matches.len(), 6);
    assert!(!cursor.did_exceed_match_limit());
    let captures = cursor
        .captures_with_control(&query, tree.root(), source, &control)
        .unwrap();
    assert_eq!(captures.len(), 7);
    assert!(!cursor.did_exceed_match_limit());
}

#[test]
fn ranged_query_binary_search_probes_charge_fuel() {
    use tensor_engine::control::{Invocation, Phase, RefusalKind};
    let language = &languages()["json"];
    let source = b"[0,1,2,3,4,5,6,7,8,9]";
    let tree = parse(language, source);
    let query = Query::new(language, "(number) @n").unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(19..20);
    let tight = Invocation::new(5);
    let refusal = cursor
        .matches_with_control(&query, tree.root(), source, &tight)
        .expect_err("binary search probes must charge query fuel instead of returning Ok(empty)");
    assert_eq!(
        (refusal.kind, refusal.phase),
        (RefusalKind::Fuel, Phase::Query)
    );
}
