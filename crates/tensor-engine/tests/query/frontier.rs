use super::compile_grammar_json;
use tensor_engine::parse::parse;
use tensor_engine::query::{Query, QueryCursor};

fn window_languages() -> [tensor_engine::Language; 2] {
    let grammar = r#"{"name":"window","rules":{
        "doc":{"type":"SYMBOL","name":"group"},
        "group":{"type":"SEQ","members":[
            {"type":"STRING","value":"("},
            {"type":"SYMBOL","name":"atom"},
            {"type":"STRING","value":")"}]},
        "atom":{"type":"STRING","value":"abc"}
    }}"#;
    let compiled = compile_grammar_json(grammar, None).unwrap();
    let loaded = tensor_engine::Language::from_bytes(&compiled.to_bytes()).unwrap();
    [compiled, loaded]
}

#[test]
fn finite_lists_preserve_ancestor_visibility_at_a_region_boundary() {
    for language in &window_languages() {
        let src = b"(abc";
        let tree = parse(language, src);
        let query = Query::new(language, r#"")" @close"#).unwrap();
        for limit in [u32::MAX, 1, 64] {
            let mut cursor = QueryCursor::new();
            cursor.set_match_limit(limit);
            let matches = cursor.matches(&query, tree.root(), src);
            assert_eq!(matches.len(), 1);
            let close = matches[0].captures[0].node;
            assert!(close.is_missing());
            cursor.set_byte_range(4..5);
            assert!(
                cursor.matches(&query, tree.root(), src).is_empty(),
                "limit {limit}"
            );
            assert!(cursor.captures(&query, tree.root(), src).is_empty());
            assert!(!cursor.did_exceed_match_limit());
            assert_eq!(cursor.matches(&query, close, src).len(), 1);
        }
    }
}

#[test]
fn zero_width_windows_select_the_nodes_that_contain_them() {
    use tensor_engine::control::{Invocation, RefusalKind};

    for language in &window_languages() {
        let src = b"(abc)";
        let tree = parse(language, src);
        let query = Query::new(language, "(atom) @a").unwrap();
        let mut cursor = QueryCursor::new();
        for limit in [u32::MAX, 64] {
            cursor.set_match_limit(limit);
            for (at, expected) in [(1, 0), (2, 1), (3, 1), (4, 0), (5, 0)] {
                cursor.set_point_range((0, 0)..(0, 0));
                cursor.set_byte_range(at..at);
                assert_eq!(cursor.matches(&query, tree.root(), src).len(), expected, "byte {at}");
                assert_eq!(cursor.captures(&query, tree.root(), src).len(), expected, "byte {at}");
                cursor.set_byte_range(0..0);
                cursor.set_point_range((0, at)..(0, at));
                assert_eq!(cursor.matches(&query, tree.root(), src).len(), expected, "point {at}");
                assert_eq!(cursor.captures(&query, tree.root(), src).len(), expected, "point {at}");
            }
        }
        cursor.set_match_limit(u32::MAX);
        cursor.set_point_range((0, 2)..(0, 3));
        cursor.set_max_start_depth(Some(1));
        assert!(cursor.matches(&query, tree.root(), src).is_empty());
        cursor.set_max_start_depth(Some(2));
        let denied = cursor
            .matches_with_control(&query, tree.root(), src, &Invocation::new(0))
            .unwrap_err();
        assert_eq!(denied.kind, RefusalKind::Fuel);
        assert_eq!(cursor.matches(&query, tree.root(), src).len(), 1);
    }
}

#[cfg(feature = "compiler")]
#[test]
fn waiting_arm_death_preserves_optional_prefix_next_positions() {
    // `waiting_arm_death` calls `sequence` with `only_first = false` yet reads
    // `partial.next` to check whether the waiting step's field can appear after the
    // matched prefix (and distinct `partial.next` values from `(opt)?` must stay distinct).
    let grammar = r#"{
        "name": "abstract_arm_death_next",
        "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
        "rules": {
            "prog": { "type": "SYMBOL", "name": "item" },
            "item": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "a" },
                    {
                        "type": "REPEAT",
                        "content": {
                            "type": "FIELD",
                            "name": "b",
                            "content": {
                                "type": "CHOICE",
                                "members": [
                                    { "type": "SYMBOL", "name": "opt" },
                                    { "type": "SYMBOL", "name": "tail" }
                                ]
                            }
                        }
                    }
                ]
            },
            "a": { "type": "STRING", "value": "a" },
            "opt": { "type": "STRING", "value": "o" },
            "tail": { "type": "STRING", "value": "t" }
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");
    let tree_two_opts = parse(&language, b"a o o");
    let query = Query::new(
        &language,
        "[(item (a) @x) (item (a) @x (opt)? (opt) b: (tail))] (a) @p",
    )
    .expect("compile query");
    let mut cursor = QueryCursor::new();
    let matches_opt: Vec<&str> = cursor
        .matches(&query, tree_two_opts.root(), b"a o o")
        .into_iter()
        .map(|m| query.capture_names()[m.captures[0].index as usize].as_ref())
        .collect();
    // Skipping interior `(opt)?` lets the following `(opt)` match `o_0` (`partial.next = 2`),
    // where `b: (opt)` (`o_1`) is still ahead, advancing arm 0's `finish` to `o_1 * 2` so `(a) @p` comes first.
    assert_eq!(matches_opt, vec!["p", "x"]);

    // Negative control when `b: (opt)` already occurred inside the prefix (`next = 2`,
    // with `out.len() == 2` from `[(opt) (opt)]` exercising `dedup_sequence_out`):
    // `partial.next` must NOT be zeroed (which would falsely re-scan `b: (opt)` at index 1).
    let tree = parse(&language, b"a o");
    let query_past = Query::new(
        &language,
        "[(item (a) @x) (item (a) @x [(opt) (opt)] b: (tail))] (a) @p",
    )
    .expect("compile past query");
    let matches_past: Vec<&str> = cursor
        .matches(&query_past, tree.root(), b"a o")
        .into_iter()
        .map(|m| query_past.capture_names()[m.captures[0].index as usize].as_ref())
        .collect();
    assert_eq!(matches_past, vec!["x", "p"]);
}

#[cfg(feature = "compiler")]
#[test]
fn sequence_preserves_distinct_finish_multiplicity_in_cursor() {
    let grammar = r#"{
        "name": "abstract_finish_cursor",
        "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
        "rules": {
            "prog": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
            "item": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "(" },
                    { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "a" } },
                    { "type": "STRING", "value": ")" }
                ]
            },
            "a": { "type": "STRING", "value": "a" }
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");
    let tree = parse(&language, b"( a a a )");
    let query = Query::new(&language, "(item (a) (a)) @m (a) @leaf").expect("compile");
    let mut cursor = QueryCursor::new();
    let matches = cursor.matches(&query, tree.root(), b"( a a a )");
    assert_eq!(matches.len(), 4);
    let names: Vec<&str> = matches
        .iter()
        .map(|m| query.capture_names()[m.captures[0].index as usize].as_ref())
        .collect();
    // `(item (a) (a)) @m` completes at the 2nd `(a)` (`finish = a_1 * 2`), sharing that finish with
    // `(a) @leaf` on `a_1` and preceding it by pattern order before the 3rd `(a)` (`a_2 * 2`).
    assert_eq!(names, vec!["leaf", "m", "leaf", "leaf"]);
}

#[cfg(feature = "compiler")]
#[test]
fn pool_capture_mode_retains_duplicate_root_captures_under_match_limit() {
    let grammar = r#"{
        "name": "abstract_pool_dup_caps",
        "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
        "rules": {
            "prog": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
            "item": { "type": "FIELD", "name": "val", "content": { "type": "SYMBOL", "name": "atom" } },
            "atom": { "type": "STRING", "value": "x" }
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");
    let src = b"x x x x";
    let tree = parse(&language, src);
    let query = Query::new(&language, "(prog (item val: (atom)) (item val: (atom))) @all")
        .expect("compile");
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(1024);

    let matches = cursor.matches(&query, tree.root(), src);
    assert_eq!(matches.len(), 1);
    assert!(!cursor.did_exceed_match_limit());

    let captures = cursor.captures(&query, tree.root(), src);
    assert_eq!(
        captures.len(),
        3,
        "capture_mode must retain duplicate root-only matches under set_match_limit"
    );
    assert!(!cursor.did_exceed_match_limit());
}

#[cfg(feature = "compiler")]
#[test]
fn pool_joined_skip_releases_transfer_waiter_without_false_progress_or_exhaustion() {
    let grammar = r#"{
        "name": "abstract_pool_skip_release",
        "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
        "rules": {
            "prog": {
                "type": "REPEAT",
                "content": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "FIELD", "name": "a", "content": { "type": "SYMBOL", "name": "item_a" } },
                        { "type": "FIELD", "name": "b", "content": { "type": "SYMBOL", "name": "item_b" } }
                    ]
                }
            },
            "item_a": { "type": "STRING", "value": "a" },
            "item_b": { "type": "SYMBOL", "name": "tok_b" },
            "tok_b": { "type": "STRING", "value": "b" }
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");
    let src = b"a a b";
    let tree = parse(&language, src);
    // At `a_1` (last `a:` child), `w0` at step 0 has `field_commit == true` (`transfer == true`)
    // and is subsumed by `w1` at step 1 (`JoinedStatus::Skip`). Releasing `w0` frees its
    // owned list so the 2-list pool (`match_limit(2)`) admits container `(item_b (tok_b)) @b`
    // and finishes both patterns without pressure.
    let query = Query::new(
        &language,
        "(prog a: (item_a) b: (item_b)) @p\n(item_b (tok_b)) @b",
    )
    .expect("compile");
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(2);
    let matches = cursor.matches(&query, tree.root(), src);
    assert_eq!(matches.len(), 2);
    assert!(
        !cursor.did_exceed_match_limit(),
        "JoinedStatus::Skip must release transfer/field_commit source without false progress or list exhaustion"
    );
}
