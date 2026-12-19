use super::tree_shape::assert_dump;
use super::{Grammar, cached_pair, compile_grammar_json, compile_pair};
use crate::support::lang_cache;
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

pub(super) fn assert_recovery_family(frozen: &str) {
    let family: tensor_json::Value = tensor_json::from_str(frozen).expect("frozen CLI family");
    assert_recovery_probes(&family["grammar"].to_string(), &family);
}

pub(super) fn assert_recovery_probes(grammar_json: &str, family: &tensor_json::Value) {
    let scanner_json = family.get("scanner").map(tensor_json::Value::to_string);
    let (compiled, loaded) = compile_pair(grammar_json, scanner_json.as_deref());
    assert_pair_probes(&compiled, &loaded, family);
}

/// [`assert_recovery_probes`] for a full repo grammar: the fingerprinted cached pair
/// under `key` ([`lang_cache::cached_pair`]) instead of a live compile on every run.
fn assert_cached_recovery_probes(key: &str, grammar_json: &str, family: &tensor_json::Value) {
    let scanner_json = family.get("scanner").map(tensor_json::Value::to_string);
    let pair = lang_cache::cached_pair(key, grammar_json, scanner_json.as_deref());
    assert_pair_probes(&pair.0, &pair.1, family);
}

fn assert_pair_probes(
    compiled: &tensor_engine::Language,
    loaded: &tensor_engine::Language,
    family: &tensor_json::Value,
) {
    for probe in family["probes"].as_array().expect("oracle probes") {
        let source = probe["input"].as_str().expect("probe input");
        let mut expected = probe["dump"]
            .as_array()
            .expect("oracle rows")
            .iter()
            .map(|line| line.as_str().expect("TSDUMP row"))
            .collect::<Vec<_>>()
            .join("\n");
        expected.push('\n');
        for language in [compiled, loaded] {
            let actual = dump2(&parse(language, source.as_bytes()));
            assert_eq!(actual, expected, "{} / {}", language.name, probe["id"]);
            let invocation = tensor_engine::control::Invocation::unlimited();
            let tree = tensor_engine::parse::parse_with_control(
                language,
                source.as_bytes(),
                &[],
                None,
                &invocation,
            )
            .unwrap();
            assert_eq!(
                dump2(&tree),
                expected,
                "controlled {} / {}",
                language.name,
                probe["id"]
            );
        }
    }
}

#[test]
fn recovery_inserts_only_before_reductions_and_keeps_accepting_ancestors() {
    // Mutants: unrestricted edit-distance insertion; repeatedly insert at EOF;
    // discard a whole document; retain fields on ERROR children; a simple
    // alias blocks (or any alias permits) hidden unit elimination.
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/nest.json"
    ));
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/unit-alias.json"
    ));
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/repeat.json"
    ));
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/choice.json"
    ));
}

#[test]
fn recovery_skips_preserve_spans_raw_error_flags_extras_and_boundary_ties() {
    // Mutants: error leaves have hasError; split unknown runs at whitespace;
    // mark skipped children extra; always delete instead of popping the prefix;
    // always retain either the earliest or the latest duplicated terminal.
    let enclosures: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/failed-enclosure.json"
    ))
    .unwrap();
    assert_cached_recovery_probes(
        "go failed-enclosure",
        include_str!("../../../../grammars/go/grammar.json"),
        &enclosures,
    );
    assert_recovery_family(include_str!("../../../../corpora/engine-recovery-v1/seq.json"));
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/four.json"
    ));
}

#[test]
fn recovery_cost_counts_public_forest_bytes_lines_and_deletion_ties() {
    // Mutants: lexical-leaf cost; raw LR-stack cost for hidden rules; character
    // rather than byte extent; omit line penalties; insert on equal error cost.
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/cost.json"
    ));
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/cost-hidden.json"
    ));
    // Counting named nodes only would make the three anonymous children free
    // and incorrectly delete them instead of inserting the missing semicolon.
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/anonymous-cost.json"
    ));
    let json: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/json-cost.json"
    ))
    .expect("pinned JSON oracle");
    assert_cached_recovery_probes(
        "json cost",
        include_str!("../../../../grammars/json/grammar.json"),
        &json,
    );
    let mut raw: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/raw-layout.json"
    ))
    .unwrap();
    raw["scanner"] =
        tensor_json::from_str(include_str!("../../../../grammars/python/scanner.json")).unwrap();
    assert_cached_recovery_probes(
        "python raw-layout",
        include_str!("../../../../grammars/python/grammar.json"),
        &raw,
    );
    let checkpoints: tensor_json::Value = tensor_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/scanner-checkpoints.json"
    ))
    .unwrap();
    for variant in checkpoints["variants"].as_array().unwrap() {
        assert_recovery_probes(&checkpoints["grammar"].to_string(), variant);
    }
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/scanner-conflict-pasts.json"
    ));
}

#[test]
fn recovery_error_lexing_keeps_contextual_token_boundaries() {
    // Mutant: the all-token lexer admits a greedy IMMEDIATE_TOKEN and swallows
    // the synchronization tokens b/c into chunk, or skips recognized punctuation.
    assert_recovery_family(include_str!(
        "../../../../corpora/engine-recovery-v1/immediate.json"
    ));
    // CLI recover_nested_compound/[[?]]: the normal lexer admits both openers,
    // but ERROR must preserve the adjacent single closers of a nested value.
    // Removing the nested alternative instead makes ]] one recoverable token.
    let grammar = r#"{
      "name":"recover_nested_compound",
      "rules":{
        "root":{"type":"REPEAT","content":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"single"},{"type":"SYMBOL","name":"compound"}]}},
        "single":{"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"single"}]},{"type":"STRING","value":"]"}]},
        "compound":{"type":"SEQ","members":[{"type":"STRING","value":"[["},{"type":"SYMBOL","name":"word"},{"type":"STRING","value":"]]"}]},
        "word":{"type":"PATTERN","value":"[a-z]+"}
      },"extras":[{"type":"PATTERN","value":"\\s"}]
    }"#;
    assert_dump(
        grammar,
        b"[[?]]",
        "TSDUMP/2\n\
0\troot\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tERROR\t0\t5\t0\t0\t0\t5\t-\tn\t+\t-\t+\t+\t4\n\
0.0.0\t[[\t0\t2\t0\t0\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\tERROR\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t+\t-\t0\n\
0.0.2\t]\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3\t]\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
    );
}

#[test]
fn last_resort_error_retains_an_unrecognized_suffix() {
    // CLI 0.25.10, source_file: seq("a", "b"). The raw unexpected byte is
    // an ERROR child, not whitespace that the final projection may discard.
    let language = compile_grammar_json(
        r#"{
      "name":"suffix",
      "rules":{"source_file":{"type":"SEQ","members":[
        {"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}},
      "extras":[{"type":"PATTERN","value":"\\s"}]
    }"#,
        None,
    )
    .unwrap();
    for source in [b"a ?".as_slice(), b"a ?\n", b"a ?  \n"] {
        let tree = parse(&language, source);
        let root = tree.root_node();
        assert_eq!(
            (root.kind(), root.start_byte(), root.end_byte()),
            ("ERROR", 0, u32::try_from(source.len()).unwrap()),
            "{}",
            dump2(&tree)
        );
        assert!(root.has_error());
        assert_eq!(root.child_count(), 2);
        assert_eq!(root.child(0).unwrap().kind(), "a");
        let unexpected = root.child(1).unwrap();
        assert_eq!(
            (
                unexpected.kind(),
                unexpected.start_byte(),
                unexpected.end_byte()
            ),
            ("ERROR", 2, 3)
        );
    }
}
#[test]
fn recovery_pasts_include_actions_inside_declared_conflicts() {
    // CLI 0.25.10: after skipping ?, the original shift/reduce state must
    // remain resumable. Completing short before seeing x y loses long.
    let (compiled, loaded) = compile_pair(r#"{
      "name":"recovery_past",
      "rules":{
        "source_file":{"type":"SEQ","members":[
          {"type":"CHOICE","members":[{"type":"SYMBOL","name":"short"},{"type":"SYMBOL","name":"long"}]},
          {"type":"CHOICE","members":[{"type":"STRING","value":"x"},{"type":"STRING","value":"y"}]}
        ]},
        "short":{"type":"STRING","value":"a"},
        "long":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"x"}]}
      },
      "conflicts":[["short","long"]],
      "extras":[{"type":"PATTERN","value":"\\s"}]
    }"#, None);
    for language in [&compiled, &loaded] {
        for (source, kind, end, has_error) in [
            (b"a x\n".as_slice(), "short", 1, false),
            (b"a x y\n".as_slice(), "long", 3, false),
            (b"a ? x y\n".as_slice(), "long", 5, true),
        ] {
            let tree = parse(language, source);
            let root = tree.root_node();
            let value = root.child(0).unwrap();
            assert_eq!(
                (value.kind(), value.start_byte(), value.end_byte()),
                (kind, 0, end),
                "{}",
                dump2(&tree)
            );
            assert_eq!(root.has_error(), has_error);
            assert_eq!(
                root.child(1).unwrap().kind(),
                if kind == "short" { "x" } else { "y" }
            );
            assert_eq!(root.end_byte(), u32::try_from(source.len()).unwrap());
        }
    }
}
#[test]
fn recovery_relexes_the_uncovered_state_before_consuming_its_resume_token() {
    // Pinned Julia oracle: the error lexer skips the newline and observes c.
    // That observation permits the pop, but the uncovered ordinary state must
    // consume the newline first rather than joining two assignments.
    // A repair must keep its prefix through a later nonterminal-extra failure.
    // Neither opaque extra tokens nor eager reduction of its rejected word
    // preserve this complete ERROR payload.
    let (compiled, loaded) = cached_pair(Grammar::Julia);
    let source = include_bytes!("../../../../corpora/engine-julia-malformed-v1/half_call.jl");
    let expected = include_str!("../../../../corpora/engine-julia-malformed-v1/half_call.ts2");
    lang_cache::assert_pair_dumps_and_controlled(
        &[compiled, loaded],
        &[(source, expected)],
        "julia half_call",
    );
    assert_eq!(
        dump2(&parse(compiled, b"a = 1\nb = 2 )\nc = 3\n")),
        "TSDUMP/2\n\
0\tsource_file\t0\t20\t0\t0\t3\t0\t-\tn\t-\t-\t-\t+\t4\n\
0.0\tassignment\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\toperator\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.0.2\tinteger_literal\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tassignment\t6\t11\t1\t0\t1\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.1.0\tidentifier\t6\t7\t1\t0\t1\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.1.1\toperator\t8\t9\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1.2\tinteger_literal\t10\t11\t1\t4\t1\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tERROR\t12\t13\t1\t6\t1\t7\t-\tn\t+\t-\t+\t+\t1\n\
0.2.0\t)\t12\t13\t1\t6\t1\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.3\tassignment\t14\t19\t2\t0\t2\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.3.0\tidentifier\t14\t15\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.3.1\toperator\t16\t17\t2\t2\t2\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.3.2\tinteger_literal\t18\t19\t2\t4\t2\t5\t-\tn\t-\t-\t-\t-\t0\n"
    );
    // EOF and a continued document can select different minimal repairs.
    // A hidden word still owns an ERROR region; a skipped hidden operator
    // must not acquire the alias belonging to a successful reduction.
    assert_eq!(
        dump2(&parse(compiled, b"a + * b\n")),
        "TSDUMP/2\n\
0\tsource_file\t0\t8\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t2\n\
0.0\tbinary_expression\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\toperator\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.0.2\toperator\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tERROR\t6\t7\t0\t6\t0\t7\t-\tn\t+\t-\t+\t+\t0\n"
    );
}

#[test]
fn malformed_frozen_eof_regions_keep_the_real_document_root() {
    // Mutants: first failure replaces the whole document, missing closers do not
    // propagate hasError, trailing comment extras are swallowed into ERROR.
    let grammar = r#"{
        "name": "root_eof_retention",
        "extras": [
            {"type": "PATTERN", "value": "[ \\t\\r\\n]+"},
            {"type": "SYMBOL", "name": "comment"}
        ],
        "rules": {
            "doc": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "group"}},
            "group": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "("},
                {"type": "SYMBOL", "name": "id"},
                {"type": "STRING", "value": ")"}
            ]},
            "id": {"type": "PATTERN", "value": "[a-z]+"},
            "comment": {"type": "PATTERN", "value": "//[^\\n]*"}
        }
    }"#;
    let (compiled, loaded) = lang_cache::compile_pair(grammar, None);
    let src = b"(a // trailing\n";
    let expected = dump2(&parse(&compiled, src));
    assert_eq!(dump2(&parse(&loaded, src)), expected);
    assert!(
        expected.contains("\tdoc\t") && !expected.starts_with("TSDUMP/2\n0\tERROR\t"),
        "real document root must survive unclosed EOF damage:\n{expected}"
    );
    assert!(parse(&compiled, src).root().has_error(), "{expected}");
    assert!(
        expected.contains("\tcomment\t"),
        "trailing comment extra must remain outside ERROR:\n{expected}"
    );
}

#[test]
fn recovery_go_nested_bracket_error_ties() {
    let (compiled, loaded) = cached_pair(Grammar::Go);
    let mut failures = Vec::new();
    let mut check = |source: &str, range: std::ops::Range<u32>, named: bool, via_parent: bool, expected_kind: &str| {
        for (label, language) in [("compiled", compiled), ("loaded", loaded)] {
            let tree = parse(language, source.as_bytes());
            let root = tree.root();
            let mut node = if named {
                root.named_descendant_for_byte_range(range.start, range.end)
            } else {
                root.descendant_for_byte_range(range.start, range.end)
            }
            .unwrap();
            if via_parent {
                node = node.parent().unwrap();
            }
            let actual = (node.kind(), node.start_byte()..node.end_byte());
            if actual != (expected_kind, range.clone()) {
                failures.push(format!(
                    "{source} ({label}): expected ({expected_kind:?}, {range:?}), got {actual:?}"
                ));
            }
        }
    };
    for (source, discarded) in [
        (r#"[[d]]e""#, 4..5),
        (r#".c[[d]]e""#, 5..6),
        (".c[[d]]e{}", 5..6),
        (".c[[d]]e,", 5..6),
        ("{,c[[d]]e\"\"", 6..7),
    ] {
        check(source, discarded, false, true, "ERROR");
    }
    for (source, discarded) in [("c[[d]]e(x)", 5..7), (".p.q[[t]]v(x)", 8..10)] {
        check(source, discarded, false, false, "ERROR");
    }
    for (source, lit_span) in [
        ("a[b[]e{}", 2..8),
        (r#"a[b[[[]{""}s]t{}"#, 2..16),
    ] {
        check(source, lit_span, true, false, "composite_literal");
    }
    check("a[[b]].e", 0..6, true, false, "type_instantiation_expression");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn parse_with_recovery_trace_captures_damage_without_leaking_to_clean_parses() {
    use tensor_engine::parse::{RecoveryEvent, parse_with_recovery_trace};

    let (compiled, _) = cached_pair(Grammar::C);
    let clean_src = b"int ok(void) { return 0; }\n";
    let (clean_tree, clean_trace) = parse_with_recovery_trace(compiled, clean_src);
    assert!(!clean_tree.root().has_error());
    assert!(clean_trace.events.is_empty(), "clean parse should emit zero recovery events");
    assert_eq!(dump2(&clean_tree), dump2(&parse(compiled, clean_src)));

    let damaged_src = b"int bad(void) { if (a) { return 1; ";
    let (damaged_tree, damaged_trace) = parse_with_recovery_trace(compiled, damaged_src);
    assert_eq!(dump2(&damaged_tree), dump2(&parse(compiled, damaged_src)));
    assert!(
        damaged_trace
            .events
            .iter()
            .any(|ev| matches!(ev, RecoveryEvent::EnterRecovery { .. }))
            && damaged_trace
                .events
                .iter()
                .any(|ev| matches!(ev, RecoveryEvent::SessionWinner { .. })),
        "damaged parse must record EnterRecovery and SessionWinner, got: {:?}",
        damaged_trace.events
    );

    let (_, after_clean_trace) = parse_with_recovery_trace(compiled, clean_src);
    assert!(
        after_clean_trace.events.is_empty(),
        "thread-local trace buffer must not leak across calls"
    );
}
