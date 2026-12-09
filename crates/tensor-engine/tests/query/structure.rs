use super::{root, languages, compile_grammar_json};
use crate::support::par;
use std::fs;
use std::fmt::Write;
use tensor_engine::query::{Query, QueryCursor};
use tensor_engine::parse::parse;

#[cfg(feature = "compiler")]
#[test]
#[allow(clippy::too_many_lines)]
fn guarantee_observations() {
    let cases: &[(&str, &[std::ops::RangeInclusive<usize>])] = &[
        ("(identifier) @c", &[]),
        (r#"(#set! role "x")"#, &[0..=16]),
        (r#"(identifier) @a (#eq? @a "x") (number) @n"#, &[16..=29]),
        (
            "((function_declaration (formal_parameters)) (identifier))",
            &[],
        ),
        (
            "((identifier) (function_declaration (formal_parameters)))",
            &[36..=57],
        ),
        (
            r#"(array [(number) (string)] @c (#eq? @c "a"))"#,
            &[30..=44],
        ),
        (
            "(function_declaration (formal_parameters !name) @p)",
            &[22..=51],
        ),
        ("(array (number) @n)", &[]),
        ("(array [(number) (pair)] @c)", &[17..=28]),
        ("(array [(number) (string)] @c)", &[17..=30]),
        ("[(number) (string)] @c", &[]),
        ("(array (number)? @n)", &[]),
        ("(array (number)* @n)", &[]),
        ("(array (number)+ @n)", &[]),
        ("(array (number) @n (string) @s)", &[]),
        ("(array (number) @n (string)? @s)", &[]),
        ("(pair key: (property_identifier) @k)", &[]),
        ("(pair value: (_) @v)", &[6..=20]),
        (
            "(pair key: (property_identifier) @k value: (_) @v)",
            &[36..=50],
        ),
        ("(pair \":\" @c)", &[6..=13]),
        ("(function_declaration (formal_parameters) @p)", &[22..=45]),
        (
            "(function_declaration (identifier) @n (formal_parameters) @p)",
            &[22..=61],
        ),
        ("(function_declaration (formal_parameters)? @p)", &[22..=46]),
        ("(function_declaration (formal_parameters)* @p)", &[22..=46]),
        ("(function_declaration (formal_parameters)+ @p)", &[22..=46]),
        (
            "(function_declaration (formal_parameters) @p (statement_block) @b)",
            &[22..=66],
        ),
        (
            "(function_declaration [(identifier) (formal_parameters)] @p)",
            &[22..=60],
        ),
        ("(array [(number) (string) (true)] @c)", &[17..=37]),
        ("(array [(number) (string (string_fragment))] @c)", &[]),
        (
            "(array [(string (string_fragment)) (number)] @c)",
            &[35..=48],
        ),
        ("(array [(number) (string)] @c (number) @n)", &[]),
        ("(array (number) @n [(string) (true)] @c)", &[]),
        ("(array [(number) (string)] @c \"]\" @e)", &[17..=37]),
        ("(array [(number) (string)] @c (number)? @n)", &[17..=29]),
        ("(array \"]\" @e)", &[7..=14]),
        ("(array (number) @n \"]\" @e)", &[19..=26]),
        (
            "(function_declaration body: (statement_block [(return_statement) (expression_statement)] @s))",
            &[22..=44, 65..=93],
        ),
        ("((identifier) @a)", &[]),
        ("((identifier) @a (#eq? @a \"x\"))", &[17..=31]),
        (
            "((function_declaration (formal_parameters) @p) (#eq? @p \"x\"))",
            &[47..=61],
        ),
        (
            "((function_declaration (formal_parameters) @p) (#set! role \"x\"))",
            &[23..=64],
        ),
        (
            "(function_declaration (identifier) @n (formal_parameters) @p (#eq? @n \"a\"))",
            &[38..=75],
        ),
        (
            "(function_declaration (identifier) @n (formal_parameters) @p (#set! role \"x\"))",
            &[22..=78],
        ),
        ("(pair key: (_) @k) (identifier) @i", &[6..=18]),
        // An alternation arm is entered for certain once every earlier arm was
        // ruled out, so a *group* arm after the first is definite from its own
        // step whatever its body can match; a lone group arm is not.
        ("(array [((number) (string))] @c)", &[]),
        ("(array [(true) ((number) (string))] @c)", &[15..=39]),
        ("(array [((number) (string)) (true)] @c)", &[28..=39]),
        (
            "(array [((number) (string)) ((string) (number))] @c)",
            &[28..=52],
        ),
        (
            "(array [((number) (string)) ((string) (number) (number))] @c)",
            &[28..=61],
        ),
    ];
    let batches = [
        ("javascript", cases),
        (
            "rust",
            &[
                ("(function_item (parameters) @p)", &[15..=31][..]),
                ("(function_item (block) @b)", &[15..=26][..]),
                ("(function_item (identifier) @n)", &[][..]),
                ("(function_item (parameters) @p (block) @b)", &[15..=42][..]),
                ("(function_item (parameters)? @p)", &[15..=32][..]),
                ("(function_item (parameters (parameter) @p))", &[][..]),
                (
                    "(call_expression arguments: (arguments [(string_literal) (float_literal)])) @c",
                    &[17..=38, 57..=78][..],
                ),
            ][..],
        ),
        (
            // A step reached across a repetition helper is not definite: every
            // `binary_operator` derivation puts `repeat(_newline)` between the
            // operator and `rhs`, so only `lhs` and `operator` forms are
            // guaranteed (live drop-in `r-basic` reported none of these three).
            "r",
            &[
                ("(binary_operator lhs: (_) @lhs)", &[17..=31][..]),
                (
                    "(binary_operator lhs: (_) @lhs operator: _ @op)",
                    &[17..=47][..],
                ),
                ("(binary_operator lhs: (_) @lhs rhs: (_) @rhs)", &[][..]),
                ("(binary_operator operator: _ @op rhs: (_) @rhs)", &[][..]),
            ][..],
        ),
    ];
    let failures: Vec<String> = par::map(&batches, |&(name, observations)| {
        let mut local = Vec::new();
        let directory = root().join("grammars").join(name);
        let grammar = fs::read_to_string(directory.join("grammar.json")).unwrap();
        let scanner = fs::read_to_string(directory.join("scanner.json")).ok();
        let language = compile_grammar_json(&grammar, scanner.as_deref()).unwrap();
        for &(text, ranges) in observations {
            let query = Query::new(&language, text).unwrap();
            let prepared = Query::from_bytes(&language, &query.to_bytes()).unwrap();
            let expected: Vec<_> = (0..=text.len())
                .filter(|byte| ranges.iter().any(|range| range.contains(byte)))
                .collect();
            for (mode, query) in [("direct", query), ("prepared", prepared)] {
                let actual: Vec<_> = (0..=text.len())
                    .filter(|&byte| query.is_pattern_guaranteed_at_step(byte))
                    .collect();
                if actual != expected {
                    local.push(format!(
                        "{name} {mode} {text:?}: expected {expected:?}, actual {actual:?}"
                    ));
                }
            }
        }
        local
    })
    .into_iter()
    .flatten()
    .collect();
    assert!(
        failures.is_empty(),
        "guarantee observations:\n{}",
        failures.join("\n")
    );
}

/// The reference renders one message shape with one-based coordinates.
/// `ta-query-observer json --query` reports `E NodeType 1 0 1` for
/// `(not_a_kind) @x` (offset 1, row 0, column 1) and `E Field 6 0 6` for
/// `(pair nope: (string) @s) @p`; the documented reference text is
/// `Query error at 1:2. Invalid node type "not_a_kind"`.
#[test]
fn query_errors_render_the_reference_message_with_one_based_coordinates() {
    let language = &languages()["json"];
    let Err(error) = Query::new(language, "(not_a_kind) @x") else {
        panic!("an unknown node kind is refused");
    };
    assert_eq!(
        error.to_string(),
        "Query error at 1:2. Invalid node type \"not_a_kind\""
    );
    let Err(error) = Query::new(language, "(pair nope: (string) @s) @p") else {
        panic!("an unknown field name is refused");
    };
    assert_eq!(
        error.to_string(),
        "Query error at 1:7. Invalid field name \"nope\""
    );
    // Reference `qerr` (tree-sitter 0.27.1, tree-sitter-json 0.24.8), full
    // `QueryError` Display, not the field-only observer lines.
    for (query, coords, display) in [
        (
            "(",
            (tensor_engine::query::QueryErrorKind::Syntax, 1, 0, 1),
            "Query error at 1:2. Invalid syntax:\n(\n ^",
        ),
        (
            "((pair) @p\n",
            (tensor_engine::query::QueryErrorKind::Syntax, 11, 1, 0),
            "Query error at 2:1. Invalid syntax:\nUnexpected EOF",
        ),
        (
            "((pair) @p",
            (tensor_engine::query::QueryErrorKind::Syntax, 10, 0, 10),
            "Query error at 1:11. Invalid syntax:\n((pair) @p\n          ^",
        ),
    ] {
        let Err(error) = Query::new(language, query) else {
            panic!("invalid query {query:?} must be refused");
        };
        assert_eq!((error.kind, error.offset, error.row, error.column), coords);
        assert_eq!(error.to_string(), display);
    }
}

#[test]
fn chained_field_prefixes_do_not_overflow_query_compiler_stack() {
    let language = &languages()["json"];
    let mut source = String::from("(pair ");
    for _ in 0..20_000 {
        source.push_str("key: ");
    }
    source.push_str("(string) @k)");
    let query = Query::new(language, &source).expect("iterative field prefix parsing");
    let input = b"{\"a\": 1}";
    let tree = parse(language, input);
    let mut cursor = QueryCursor::new();
    let matches = cursor.matches(&query, tree.root(), input);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].captures[0].node.byte_range(), 1..4);
}

#[test]
fn long_flat_sibling_sequence_does_not_overflow_query_matcher_stack() {
    let language = &languages()["json"];
    let mut source = String::from("(_ (number) @n");
    for _ in 0..20_000 {
        source.push_str(" (number)?");
    }
    source.push(')');
    let query = Query::new(language, &source).expect("long flat optional sequence compiles");
    let input = b"[1]";
    let tree = parse(language, input);
    let mut cursor = QueryCursor::new();
    let matches = cursor.matches(&query, tree.root(), input);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].captures[0].node.byte_range(), 1..2);
}

#[test]
fn long_flat_named_sequence_stays_bounded_in_structure_and_compile() {
    check_flat_named_sequence(500, 500, 500);
}

#[test]
#[ignore = "soak: checks 20,000 flat steps and 10,000 distinct patterns"]
fn long_flat_named_sequence_at_extreme_scale() {
    check_flat_named_sequence(20_000, 2_000, 10_000);
}

fn check_flat_named_sequence(steps: usize, impossible_after: usize, patterns: usize) {
    let language = &languages()["json"];
    let optional_array = format!("(array (number) @n{})", " (number)?".repeat(steps));
    let query =
        Query::new(language, &optional_array).expect("long flat named optional sequence compiles");
    let input = b"[1]";
    let tree = parse(language, input);
    let mut cursor = QueryCursor::new();
    let matches = cursor.matches(&query, tree.root(), input);
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].captures[0].node.byte_range(), 1..2);

    let required_array = format!("(array{})", " (number)".repeat(steps));
    let required_query =
        Query::new(language, &required_array).expect("long flat required sequence compiles");
    assert_eq!(required_query.pattern_count(), 1);

    let bad_tail = format!("(array{} (pair))", " (number)".repeat(impossible_after));
    let err = Query::new(language, &bad_tail).expect_err("impossible child past budget is refused");
    assert_eq!(err.kind, tensor_engine::query::QueryErrorKind::Structure);

    let mut many_patterns = String::new();
    for i in 0..patterns {
        let _ = writeln!(many_patterns, "(number) @c{i}");
    }
    let multi = Query::new(language, &many_patterns).expect("many distinct patterns compile");
    assert_eq!(multi.pattern_count(), patterns);
    assert_eq!(multi.capture_names().len(), patterns);
}

#[cfg(feature = "compiler")]
#[test]
fn flat_multi_step_sequence_does_not_explode_exponentially() {
    // 3-token synthetic grammar: `prog -> item*`, `item -> "(" inner: item ")" | val: atom`, `atom -> "x"`.
    // Both `Matcher::sequence` (unbounded cursor) and `pool::run_fixed_shared` (finite match_limit)
    // must match a flat N-step sequence over N siblings in polynomial work rather than 2^N.
    let grammar = r#"{
        "name":"abstract_flat_seq_perf",
        "extras":[{"type":"PATTERN","value":"[ \t\n]+"}],
        "rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"("},
                    {"type":"FIELD","name":"inner","content":{"type":"SYMBOL","name":"item"}},
                    {"type":"STRING","value":")"}
                ]},
                {"type":"FIELD","name":"val","content":{"type":"SYMBOL","name":"atom"}}
            ]},
            "atom":{"type":"STRING","value":"x"}
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");

    // 1. General matcher (`QueryCursor::new()`): 26 flat steps on 26 siblings.
    let mut q_gen = String::from("(prog");
    for _ in 0..26 {
        q_gen.push_str(" (item)");
    }
    q_gen.push_str(") @p");
    let query_gen = Query::new(&language, &q_gen).expect("compile 26-step query");
    let src_gen = "x ".repeat(26);
    let tree_gen = parse(&language, src_gen.as_bytes());
    let mut cur_gen = QueryCursor::new();
    let inv_gen = tensor_engine::control::Invocation::new(200_000);
    let m_gen = cur_gen
        .matches_with_control(&query_gen, tree_gen.root(), src_gen.as_bytes(), &inv_gen)
        .unwrap_or_else(|r| panic!("general matcher blew 200k fuel on 26-step flat seq: {r:?}"));
    assert_eq!(m_gen.len(), 1);

    // 2. Fixed pool (`QueryCursor::set_match_limit(1024)`): 16 nested-field steps on 16 siblings.
    let mut q_pool = String::from("(prog");
    for _ in 0..16 {
        q_pool.push_str(" (item val: (atom))");
    }
    q_pool.push_str(") @all");
    let query_pool = Query::new(&language, &q_pool).expect("compile 16-step pool query");
    let src_pool = "x ".repeat(16);
    let tree_pool = parse(&language, src_pool.as_bytes());
    let mut cur_pool = QueryCursor::new();
    cur_pool.set_match_limit(1024);
    let inv_pool = tensor_engine::control::Invocation::new(200_000);
    let m_pool = cur_pool
        .matches_with_control(&query_pool, tree_pool.root(), src_pool.as_bytes(), &inv_pool)
        .unwrap_or_else(|r| panic!("fixed pool blew 200k fuel on 16-step flat seq: {r:?}"));
    assert_eq!(m_pool.len(), 1);
    assert!(!cur_pool.did_exceed_match_limit());
}

#[cfg(feature = "compiler")]
#[test]
#[ignore = "300-step scaling benchmark; run via --ignored"]
fn flat_multi_step_sequence_scales_to_300_on_both_executors() {
    let grammar = r#"{
        "name":"abstract_flat_seq_scale",
        "extras":[{"type":"PATTERN","value":"[ \t\n]+"}],
        "rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"("},
                    {"type":"FIELD","name":"inner","content":{"type":"SYMBOL","name":"item"}},
                    {"type":"STRING","value":")"}
                ]},
                {"type":"FIELD","name":"val","content":{"type":"SYMBOL","name":"atom"}}
            ]},
            "atom":{"type":"STRING","value":"x"}
        }
    }"#;
    let language = compile_grammar_json(grammar, None).expect("compile");

    for n in [26usize, 64, 150, 300] {
        // Default QueryCursor (general matcher) with exact match, slack, and failing tail.
        let mut q_gen = String::from("(prog");
        for _ in 0..n {
            q_gen.push_str(" (item)");
        }
        q_gen.push_str(") @p");
        let query_gen = Query::new(&language, &q_gen).expect("compile general query");
        let src_exact = "x ".repeat(n);
        let tree_exact = parse(&language, src_exact.as_bytes());
        let mut cur_gen = QueryCursor::new();
        assert_eq!(
            cur_gen.matches(&query_gen, tree_exact.root(), src_exact.as_bytes()).len(),
            1
        );

        let src_slack = "x ".repeat(n + 25);
        let tree_slack = parse(&language, src_slack.as_bytes());
        assert_eq!(
            cur_gen.matches(&query_gen, tree_slack.root(), src_slack.as_bytes()).len(),
            1
        );

        let mut q_fail = String::from("(prog");
        for _ in 0..n {
            q_fail.push_str(" (item)");
        }
        q_fail.push_str(" (item inner: (item))) @p");
        let query_fail = Query::new(&language, &q_fail).expect("compile failing query");
        assert_eq!(
            cur_gen.matches(&query_fail, tree_slack.root(), src_slack.as_bytes()).len(),
            0
        );

        // Fixed pool (QueryCursor::set_match_limit(1024)) across N = 26..300.
        let mut q_pool = String::from("(prog");
        for _ in 0..n {
            q_pool.push_str(" (item val: (atom))");
        }
        q_pool.push_str(") @all");
        let query_pool = Query::new(&language, &q_pool).expect("compile pool query");
        let mut cur_pool = QueryCursor::new();
        cur_pool.set_match_limit(1024);
        let m_pool = cur_pool.matches(&query_pool, tree_exact.root(), src_exact.as_bytes());
        assert_eq!(m_pool.len(), 1);
        assert!(!cur_pool.did_exceed_match_limit());
        let m_pool_slack = cur_pool.matches(&query_pool, tree_slack.root(), src_slack.as_bytes());
        assert_eq!(m_pool_slack.len(), 1);
        assert!(!cur_pool.did_exceed_match_limit());
    }
}
