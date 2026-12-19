//! CLI v0.25.10 probes live in /private/tmp/ta-e3-oracles during development.
//! Expected shapes below are CLI observations, not snapshots of this engine.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use tensor_json::{Value, json};
use tensor_engine::compile::control::Budget;
use tensor_engine::grammar::{self, PreparedGrammar};
use tensor_engine::lr::LrAction;

fn build_with_lookahead(
    grammar: &PreparedGrammar,
) -> Result<tensor_engine::lr::Automaton, tensor_engine::CompileError> {
    tensor_engine::lr::build(
        grammar,
        &Budget::default(),
        tensor_engine::lr::MergeLaw::Lookahead,
    )
}
use crate::support::{lang_cache, par};
use lang_cache::{compile_grammar_json, named_shape};
use tensor_engine::{dump, parse};

fn lit(value: &str) -> Value {
    json!({"type":"STRING", "value":value})
}
fn symbol(name: &str) -> Value {
    json!({"type":"SYMBOL", "name":name})
}
#[allow(clippy::needless_pass_by_value)]
fn seq(members: Vec<Value>) -> Value {
    json!({"type":"SEQ", "members":members})
}
#[allow(clippy::needless_pass_by_value)]
fn choice(members: Vec<Value>) -> Value {
    json!({"type":"CHOICE", "members":members})
}
#[allow(clippy::needless_pass_by_value)]
fn prec(kind: &str, value: Value, content: Value) -> Value {
    json!({"type":kind, "value":value, "content":content})
}
#[allow(clippy::needless_pass_by_value)]
fn grammar(rules: Value) -> Value {
    json!({"name":"lr_probe", "rules":rules, "extras":[]})
}
fn prepared(input: &Value) -> PreparedGrammar {
    let loaded =
        grammar::load::from_json(&input.to_string(), &Budget::default()).expect("load probe");
    grammar::prepare::prepare(&loaded, &Budget::default()).expect("prepare probe")
}
fn parse_shape(input: &Value, source: &str) -> String {
    let language = compile_grammar_json(&input.to_string(), None).expect("compile probe");
    let tree = parse::parse(&language, source.as_bytes());
    assert!(!tree.root().has_error(), "{}", dump::dump2(&tree));
    named_shape(tree.root())
}
fn compile_pair(grammar: &str, scanner: Option<&str>) -> [tensor_engine::Language; 2] {
    let (compiled, loaded) = lang_cache::compile_pair(grammar, scanner);
    [compiled, loaded]
}
fn sym_id(language: &tensor_engine::Language, name: &str) -> u16 {
    u16::try_from(
        language
            .symbols
            .iter()
            .position(|info| &*info.name == name)
            .expect(name),
    )
    .unwrap()
}
fn expression(kind: &str) -> Value {
    grammar(json!({
        "root":symbol("expr"),
        "expr":choice(vec![lit("x"), prec(kind, json!(0), seq(vec![symbol("expr"), lit("+"), symbol("expr")]))])
    }))
}

#[test]
fn association_and_numeric_or_named_precedence_match_cli_trees() {
    // Mutants: always shift, always reduce, reverse precedence ordering, or
    // assign named precedences their declaration index instead of list order.
    assert_eq!(
        parse_shape(&expression("PREC_LEFT"), "x+x+x"),
        "(root (expr (expr (expr) (expr)) (expr)))"
    );
    assert_eq!(
        parse_shape(&expression("PREC_RIGHT"), "x+x+x"),
        "(root (expr (expr) (expr (expr) (expr))))"
    );
    for named in [false, true] {
        let lo = if named { json!("lo") } else { json!(1) };
        let hi = if named { json!("hi") } else { json!(2) };
        let mut input = grammar(json!({
            "root":symbol("expr"),
            "expr":choice(vec![lit("x"), symbol("plus"), symbol("times")]),
            "plus":prec("PREC_LEFT", lo, seq(vec![symbol("expr"), lit("+"), symbol("expr")])),
            "times":prec("PREC_LEFT", hi, seq(vec![symbol("expr"), lit("*"), symbol("expr")]))
        }));
        if named {
            input["precedences"] = json!([[lit("hi"), lit("lo")]]);
        }
        assert_eq!(
            parse_shape(&input, "x+x*x"),
            "(root (expr (plus (expr) (expr (times (expr) (expr))))))"
        );
        assert_eq!(
            parse_shape(&input, "x*x+x"),
            "(root (expr (plus (expr (times (expr) (expr))) (expr))))"
        );
    }
}

#[test]
fn reduction_final_step_and_open_boundary_scopes_are_distinct() {
    // Mutants: take maximum step precedence, leak a closed child's precedence,
    // use next-step precedence for shifts, or let the inner same-span prec win.
    let base = seq(vec![symbol("a"), lit("y")]);
    let spanning = prec("PREC", json!(2), base);
    let separate = seq(vec![prec("PREC", json!(2), symbol("a")), lit("y")]);
    for (long, expected) in [(spanning, "long"), (separate, "short")] {
        let input = grammar(json!({
            "root":choice(vec![seq(vec![symbol("short"), lit("y")]), symbol("long")]),
            "short":prec("PREC", json!(1), symbol("a")),
            "long":long,
            "a":seq(vec![lit("x"), lit("z")])
        }));
        assert_eq!(
            parse_shape(&input, "xzy"),
            format!("(root ({expected} (a)))")
        );
    }
    let nested = grammar(json!({
        "root":choice(vec![symbol("a"), symbol("b")]),
        "a":prec("PREC", json!(1), prec("PREC", json!(2), seq(vec![lit("x"), lit("y")]))),
        "b":prec("PREC", json!(2), seq(vec![lit("x"), lit("y")]))
    }));
    assert_eq!(parse_shape(&nested, "xy"), "(root (b))");
    let mut first_only = expression("PREC");
    first_only["rules"]["expr"] = choice(vec![
        lit("x"),
        seq(vec![
            prec("PREC_LEFT", json!(1), symbol("expr")),
            lit("+"),
            symbol("expr"),
        ]),
    ]);
    assert!(build_with_lookahead(&prepared(&first_only)).is_err());
    first_only["rules"]["expr"] = choice(vec![
        lit("x"),
        seq(vec![
            symbol("expr"),
            lit("+"),
            prec("PREC_LEFT", json!(1), symbol("expr")),
        ]),
    ]);
    assert_eq!(
        parse_shape(&first_only, "x+x+x"),
        "(root (expr (expr (expr) (expr)) (expr)))"
    );
}

#[test]
fn kernel_parent_precedence_reaches_an_unannotated_child_first_set() {
    // Mutant: consult only the closure item immediately shifting 'y', dropping
    // the long production's active precedence while entering child b.
    let input = grammar(json!({
        "root":choice(vec![seq(vec![symbol("short"), lit("y"), lit("z")]), symbol("long")]),
        "short":prec("PREC", json!(1), symbol("a")),
        "long":prec("PREC", json!(2), seq(vec![symbol("a"), symbol("b")])),
        "a":lit("x"), "b":seq(vec![lit("y"), lit("z")])
    }));
    assert_eq!(parse_shape(&input, "xyz"), "(root (long (a) (b)))");
}

#[test]
fn merged_lookaheads_cannot_suppress_another_callers_shift() {
    // The comma follows short only in the second caller. Importing that
    // reduction into the first caller must not defeat its required comma shift.
    for nested in [true, false] {
        let child = if nested { "wrapper" } else { "value" };
        let input = grammar(json!({
            "root":choice(vec![
                seq(vec![lit("a"), symbol(child), lit("!")]),
                seq(vec![lit("b"), symbol(child), lit(",")])]),
            "wrapper":seq(vec![lit("p"), symbol("value")]),
            "value":choice(vec![symbol("short"), symbol("long")]),
            "short":prec("PREC", json!(15), symbol("atom")),
            "long":seq(vec![symbol("atom"), lit(","), lit("y")]),
            "atom":lit("x")
        }));
        let (long, short) = if nested {
            ("apx,y!", "bpx,")
        } else {
            ("ax,y!", "bx,")
        };
        let wrap = |shape| {
            if nested {
                format!("(wrapper {shape})")
            } else {
                shape
            }
        };
        assert_eq!(
            parse_shape(&input, long),
            format!("(root {})", wrap("(value (long (atom)))".to_owned()))
        );
        assert_eq!(
            parse_shape(&input, short),
            format!("(root {})", wrap("(value (short (atom)))".to_owned()))
        );
    }
}

#[test]
fn ordinary_lookahead_survives_an_eof_only_caller() {
    for delimited in [false, true] {
        let mut statement = vec![lit("$"), symbol("value")];
        if delimited {
            statement.push(lit(";"));
        }
        let input = json!({"name":"partition_probe", "word":"label", "rules":{
            "document":choice(vec![symbol("statement"), symbol("binding"), symbol("guard")]),
            "statement":seq(statement),
            "binding":seq(vec![lit("{"), symbol("value"), lit("="), symbol("label"), lit("}")]),
            "guard":seq(vec![lit("["), symbol("value"), lit("if"), symbol("label"), lit("]")]),
            "value":symbol("atom"), "atom":symbol("label"), "label":{"type":"PATTERN","value":"[a-z]+"}
        }, "extras":[{"type":"PATTERN","value":"[ \\t\\r\\n]+"}]});
        for language in &compile_pair(&input.to_string(), None) {
            for token in ["=", "if"] {
                assert_recovered_statement(language, token, delimited);
            }
        }
    }
}

fn assert_recovered_statement(language: &tensor_engine::Language, token: &str, delimited: bool) {
    let suffix = if delimited { ";" } else { "" };
    let source = format!("$ z {token} q{suffix}");
    let tree = parse::parse(language, source.as_bytes());
    let root = tree.root();
    assert_eq!(root.child_count(), 1, "{}", dump::dump2(&tree));
    let statement = root.child(0).unwrap();
    assert_eq!(statement.kind(), "statement");
    let error = statement.child(if delimited { 2 } else { 1 }).unwrap();
    assert_eq!(error.kind(), "ERROR");
    let children: Vec<_> = error.children().map(|node| node.kind()).collect();
    let expected = if delimited { [token, "label"] } else { ["value", token] };
    assert_eq!(children, expected);
}

#[test]
fn caller_context_preserves_expression_before_recovery() {
    for lang in &compile_pair(
        include_str!("../../../grammars/hcl/grammar.json"),
        Some(include_str!("../../../grammars/hcl/scanner.json")),
    ) {
        for (source, expected) in [
            (
                include_bytes!("../../../corpora/engine-hcl-v1/expressions.hcl").as_slice(),
                include_str!("../../../corpora/engine-hcl-v1/expressions.ts2"),
            ),
            (
                include_bytes!("../../../corpora/engine-hcl-malformed-v1/half_expression.hcl")
                    .as_slice(),
                include_str!("../../../corpora/engine-hcl-malformed-v1/half_expression.ts2"),
            ),
        ] {
            assert_eq!(dump::dump2(&parse::parse(lang, source)), expected);
        }
    }
}

#[test]
fn undeclared_conflict_refuses_with_items_and_lookahead() {
    // Mutants: silently prefer shift or let lexical token precedence decide S/R.
    let error = build_with_lookahead(&prepared(&expression("PREC"))).expect_err("ambiguous expression");
    assert_eq!(error.stage, "lr");
    assert!(error.detail.contains("lookahead \"+\""), "{error}");
    assert!(
        error.detail.contains("expr ->") && error.detail.contains('•'),
        "{error}"
    );
    for lexical in [0, 9] {
        let input = grammar(json!({
            "root":choice(vec![seq(vec![symbol("short"), symbol("y")]), symbol("long")]),
            "short":symbol("a"), "long":seq(vec![symbol("a"), symbol("y")]),
            "a":lit("x"),
            "y":{"type":"TOKEN", "content":prec("PREC", json!(lexical), lit("y"))}
        }));
        assert!(
            build_with_lookahead(&prepared(&input)).is_err(),
            "lexical {lexical} is not syntactic"
        );
    }
}

#[test]
fn declared_conflict_keeps_all_actions_and_requires_exact_rule_set() {
    // Mutants: discard declared alternatives, accept a conflict superset, or
    // apply reduce-side associativity separately instead of unanimously.
    let mut input = expression("PREC");
    input["conflicts"] = json!([["expr"]]);
    let automaton = build_with_lookahead(&prepared(&input)).expect("declared conflict");
    assert!(
        automaton
            .states
            .iter()
            .flat_map(|s| &s.actions)
            .any(|(_, actions)| {
                actions.iter().any(|a| matches!(a, LrAction::Shift { .. }))
                    && actions.iter().any(|a| matches!(a, LrAction::Reduce { .. }))
            })
    );
    input["conflicts"] = json!([["root", "expr"]]);
    assert!(build_with_lookahead(&prepared(&input)).is_err());
    let mut triple = grammar(json!({
        "root":choice(vec![seq(vec![symbol("a"), lit("y")]), seq(vec![symbol("b"), lit("y")]), symbol("long")]),
        "a":prec("PREC_LEFT", json!(0), symbol("atom")),
        "b":prec("PREC_RIGHT", json!(0), symbol("atom")),
        "long":seq(vec![symbol("atom"), lit("y")]), "atom":lit("x")
    }));
    triple["conflicts"] = json!([["a", "b", "long"]]);
    let automaton = build_with_lookahead(&prepared(&triple)).expect("all three declared");
    assert!(
        automaton
            .states
            .iter()
            .flat_map(|s| &s.actions)
            .any(|(_, actions)| actions.len() == 3)
    );
}

#[test]
fn lr_one_not_lalr_one_has_no_spurious_reduce_reduce_conflict() {
    // Mutant: merge identical LR(0) cores unconditionally (ordinary LALR).
    // CLI accepts all four and chooses left/left/right/right respectively.
    let input = grammar(json!({
        "root":choice(vec![
            seq(vec![lit("a"), symbol("left"), lit("d")]),
            seq(vec![lit("b"), symbol("left"), lit("e")]),
            seq(vec![lit("a"), symbol("right"), lit("e")]),
            seq(vec![lit("b"), symbol("right"), lit("d")])]),
        "left":symbol("atom"), "right":symbol("atom"), "atom":lit("c")
    }));
    let prepared = prepared(&input);
    let automaton = build_with_lookahead(&prepared).expect("LR(1), not LALR(1)");
    assert!(automaton.conflict_cells().is_empty());
    assert_eq!(
        automaton,
        build_with_lookahead(&prepared).expect("deterministic rebuilding")
    );
    for (text, which) in [
        ("acd", "left"),
        ("bce", "left"),
        ("ace", "right"),
        ("bcd", "right"),
    ] {
        assert_eq!(
            parse_shape(&input, text),
            format!("(root ({which} (atom)))")
        );
    }
}

#[test]
fn named_precedence_lists_are_direct_and_reduce_reduce_ignores_assoc() {
    // Mutants: transitively close separate ordering lists, or use associativity
    // to silently resolve two reductions. Both grammars are refused by CLI.
    let mut input = grammar(json!({
        "root":choice(vec![symbol("a"), symbol("b")]),
        "a":prec("PREC", json!("hi"), seq(vec![lit("x"), lit("y")])),
        "b":prec("PREC", json!("lo"), seq(vec![lit("x"), lit("y")]))
    }));
    input["precedences"] = json!([[lit("hi"), lit("mid")], [lit("mid"), lit("lo")]]);
    assert!(build_with_lookahead(&prepared(&input)).is_err());
    input["rules"]["a"] = prec("PREC_LEFT", json!(0), seq(vec![lit("x"), lit("y")]));
    input["rules"]["b"] = seq(vec![lit("x"), lit("y")]);
    assert!(build_with_lookahead(&prepared(&input)).is_err());
}

#[test]
fn multi_token_extras_enter_and_return_without_consuming_the_caller_token() {
    // Mutants: treat a syntactic extra as a single terminal, consume its opener
    // twice, require EOF after its root, or lose the caller state on return.
    let mut input = grammar(json!({
        "root":seq(vec![lit("a"), lit("b")]),
        "comment":seq(vec![lit("/"), lit("*"), lit("/")])
    }));
    input["extras"] = json!([symbol("comment")]);
    let automaton = build_with_lookahead(&prepared(&input)).expect("nonterminal extra");
    assert!(automaton.states.iter().enumerate().any(|(i, state)| state.actions.iter().any(|(_, actions)| {
        actions.iter().any(|action| matches!(action, LrAction::Shift {state, extra:true} if *state as usize != i))
    })));
    let language = compile_grammar_json(&input.to_string(), None).expect("compile extra");
    for text in ["a/*/b", "/*/ab", "ab/*/"] {
        let tree = parse::parse(&language, text.as_bytes());
        let dump = dump::dump2(&tree);
        assert!(!tree.root().has_error(), "{dump}");
        assert_eq!(named_shape(tree.root()), "(root (comment))");
        let row = dump
            .lines()
            .find(|line| line.split('\t').nth(1) == Some("comment"))
            .expect("comment row");
        assert_eq!(row.split('\t').nth(10), Some("+"), "{dump}");
    }
}

#[test]
fn shared_repeat_folds_greedily_without_a_spurious_helper_conflict() {
    // Mutants: treat two folds of the same hidden repeat as an undeclared R/R,
    // or prefer the base fold and give only one item to the left repetition.
    let repeat = json!({"type":"REPEAT1", "content":symbol("item")});
    let input = grammar(json!({
        "root":seq(vec![
            json!({"type":"FIELD", "name":"left", "content":repeat.clone()}),
            json!({"type":"FIELD", "name":"right", "content":repeat})]),
        "item":{"type":"PATTERN", "value":"a"}
    }));
    let language = compile_grammar_json(&input.to_string(), None).expect("shared repeat");
    let tree = parse::parse(&language, b"aaaa");
    let dump = dump::dump2(&tree);
    assert!(!tree.root().has_error(), "{dump}");
    let fields: Vec<_> = dump
        .lines()
        .filter(|line| line.split('\t').nth(1) == Some("item"))
        .filter_map(|line| line.split('\t').nth(8))
        .collect();
    assert_eq!(fields, ["left", "left", "left", "right"], "{dump}");
}

#[test]
fn reduce_reduce_numeric_and_symbol_orders_match_cli() {
    // Mutants: default to first reduction, ignore negative precedence, or give
    // symbol order priority over an unequal pair of numeric precedences.
    for value in [-1, 1] {
        let input = grammar(json!({
            "root":choice(vec![symbol("a"), symbol("b")]),
            "a":prec("PREC", json!(value), seq(vec![lit("x"), lit("y")])),
            "b":seq(vec![lit("x"), lit("y")])
        }));
        assert_eq!(
            parse_shape(&input, "xy"),
            if value > 0 {
                "(root (a))"
            } else {
                "(root (b))"
            }
        );
    }
    let mut input = grammar(json!({
        "root":choice(vec![symbol("a"), symbol("b")]),
        "a":seq(vec![lit("x"), lit("y")]), "b":seq(vec![lit("x"), lit("y")])
    }));
    input["precedences"] = json!([[symbol("a"), symbol("b")]]);
    assert_eq!(parse_shape(&input, "xy"), "(root (a))");
    input["rules"]["a"] = prec("PREC", json!(1), seq(vec![lit("x"), lit("y")]));
    input["rules"]["b"] = prec("PREC", json!(2), seq(vec![lit("x"), lit("y")]));
    assert_eq!(parse_shape(&input, "xy"), "(root (b))");
}

#[test]
fn merging_must_preserve_tokenization_through_common_separators() {
    // CLI --library ta-w2d-merge-extra/probe.dylib: `ab` and `b` are disjoint,
    // but with extra `a`, #xyab must skip a and lex b, whereas @xyab lexes ab.
    // Mutant: prove merge safety only by pairwise disjoint terminal languages.
    let mut input = grammar(json!({
        "root":choice(vec![
            seq(vec![lit("@"), symbol("item"), lit("ab")]),
            seq(vec![lit("#"), symbol("item"), lit("b")])]),
        "item":seq(vec![lit("x"), lit("y")])
    }));
    input["extras"] = json!([lit("a")]);
    let assert_rows = |language: &tensor_engine::Language, cases: &[(&str, &str)]| {
        for &(source, row) in cases {
            let tree = parse::parse(language, source.as_bytes());
            let dump = dump::dump2(&tree);
            assert!(!tree.root().has_error(), "{dump}");
            assert!(dump.contains(row), "{dump}");
        }
    };
    let language = compile_grammar_json(&input.to_string(), None).expect("separator contexts");
    assert_rows(&language, &[("@xyab", "0.2\tab\t3\t5\t"), ("#xyab", "0.2\tb\t4\t5\t")]);
    // CLI prefixes.dylib also pins the pre-existing pairwise prefix guard:
    // broadening a reduce state's {':'} to {':','::'} is not safe LALR merging.
    input["extras"] = json!([]);
    input["rules"]["root"] = choice(vec![
        seq(vec![lit("@"), symbol("item"), lit(":"), lit(":")]),
        seq(vec![lit("#"), symbol("item"), lit("::")]),
    ]);
    let language = compile_grammar_json(&input.to_string(), None).expect("prefix contexts");
    assert_rows(&language, &[("@xy::", "0.2\t:\t3\t4\t"), ("#xy::", "0.2\t::\t3\t5\t")]);
}

#[test]
fn externals_are_action_terminals_not_syntax_gotos() {
    // Mutant: classify external declarations as nonterminals and omit scanner
    // actions from the table's valid-terminal set.
    let mut input = grammar(json!({"root":seq(vec![symbol("external"), lit("x")])}));
    input["externals"] = json!([symbol("external")]);
    let automaton = build_with_lookahead(&prepared(&input)).expect("external terminal");
    let external = grammar::Sym::external(0);
    assert!(automaton.states[0].actions.iter().any(|(sym, actions)| {
        *sym == external
            && actions
                .iter()
                .any(|action| matches!(action, LrAction::Shift { extra: false, .. }))
    }));
    assert!(
        !automaton.states[0]
            .gotos
            .iter()
            .any(|(sym, _)| *sym == external)
    );
    assert_eq!(automaton.decision_base as usize, automaton.states.len());
}

#[test]
fn shared_repeat_conflict_membership_is_state_wide_not_follow_filtered() {
    // CLI v0.25.10 /private/tmp/ta-w3d-java: conflict on `a` asks for
    // [other,array,modifiers], although other can only be followed by `b`.
    // Mutant: filter auxiliary origins by the cell's lookahead => triple refuses.
    let repeat = json!({"type":"REPEAT1", "content":symbol("annotation")});
    let mut input = grammar(json!({
        "root":choice(vec![
            seq(vec![symbol("array"), lit("a")]),
            seq(vec![symbol("other"), lit("b")]),
            seq(vec![symbol("modifiers"), lit("a")])]),
        "other":repeat.clone(),
        "array":repeat,
        "modifiers":{"type":"REPEAT1", "content":choice(vec![symbol("annotation"), lit("p")])},
        "annotation":{"type":"PATTERN", "value":"@"}
    }));
    input["conflicts"] = json!([["other", "array", "modifiers"]]);
    let automaton = build_with_lookahead(&prepared(&input)).expect("state-wide owner set declared");
    assert!(
        automaton
            .states
            .iter()
            .flat_map(|state| &state.actions)
            .any(|(_, actions)| {
                actions.len() == 2
                    && actions
                        .iter()
                        .all(|action| matches!(action, LrAction::Reduce { .. }))
            })
    );
    input["conflicts"] = json!([["array", "modifiers"]]);
    assert!(
        build_with_lookahead(&prepared(&input)).is_err(),
        "partial owner set is not a declaration"
    );
}

#[test]
fn shift_precedence_is_a_range_not_independently_eliminable_items() {
    // CLI w3d-shift: reduce 1 beats shifts {0,1}; {0,2} straddles 1 and
    // refuses even for a right-associative reduction. Mutant: pairwise prune
    // shift candidates => first case refuses and the second silently shifts.
    let mut input = grammar(json!({
        "root":choice(vec![seq(vec![symbol("short"), lit("y"), lit("z")]), symbol("low"), symbol("high")]),
        "short":prec("PREC_RIGHT", json!(1), symbol("atom")),
        "low":prec("PREC", json!(0), seq(vec![symbol("atom"), lit("y"), lit("z")])),
        "high":prec("PREC", json!(1), seq(vec![symbol("atom"), lit("y"), lit("w")])),
        "atom":{"type":"PATTERN", "value":"x"}
    }));
    assert_eq!(parse_shape(&input, "xyz"), "(root (short (atom)))");
    input["rules"]["high"] = prec(
        "PREC",
        json!(2),
        seq(vec![symbol("atom"), lit("y"), lit("w")]),
    );
    assert!(
        build_with_lookahead(&prepared(&input)).is_err(),
        "crossing range stays ambiguous"
    );
    input["conflicts"] = json!([["short", "low", "high"]]);
    let automaton = build_with_lookahead(&prepared(&input)).expect("entire crossing range declared");
    assert!(!automaton.conflict_cells().is_empty());
}

#[test]
fn one_strict_named_comparison_resolves_the_entire_reduction_range() {
    // CLI w3d-reduce-range: long > a, long incomparable with b. Both
    // reductions disappear on `y`, and xy is (root (long (atom))).
    // Mutant: compare shift separately to each reduce => keep b and refuse.
    let mut input = grammar(json!({
        "root":choice(vec![seq(vec![symbol("a"), lit("y")]), seq(vec![symbol("b"), lit("y")]), symbol("long")]),
        "a":symbol("atom"), "b":symbol("atom"),
        "long":seq(vec![symbol("atom"), lit("y")]),
        "atom":{"type":"PATTERN", "value":"x"}
    }));
    input["precedences"] = json!([[symbol("long"), symbol("a")]]);
    assert_eq!(parse_shape(&input, "xy"), "(root (long (atom)))");
}

#[test]
fn repeated_statement_terminator_does_not_steal_the_callers_terminator() {
    // CLI w3d-bash: adding the preceding repeat makes the shift range {0,1},
    // so the prec1 reduction wins; without the repeat CLI reports a conflict.
    // Mutant: retain the tied shift candidate after dropping the prec0 one.
    let terminator = choice(vec![lit(";"), lit(";;")]);
    let mut input = grammar(json!({
        "root":seq(vec![lit("("), symbol("_statements"), prec("PREC", json!(1), lit(";;"))]),
        "_statements":prec("PREC", json!(1), seq(vec![
            json!({"type":"REPEAT", "content":seq(vec![symbol("statement"), symbol("_terminator")])}),
            symbol("statement"), choice(vec![symbol("_terminator"), json!({"type":"BLANK"})])])),
        "statement":{"type":"PATTERN", "value":"a"},
        "_terminator":terminator
    }));
    input["inline"] = json!(["_terminator"]);
    assert_eq!(parse_shape(&input, "(a;;"), "(root (statement))");
}

#[test]
fn negative_assignment_shift_and_neutral_capture_shift_lose_together() {
    // CLI w3d-cpp: at &x the shifts are assignment(-2) and capture(0),
    // versus expression reduction(0). The reduction wins the entire range;
    // &x=x is the binary reading, not capture or assignment.
    // Mutant: prune only assignment's shift rank and retain capture's tie.
    let input = grammar(json!({
        "root":choice(vec![seq(vec![lit("&"), symbol("expression")]), symbol("capture")]),
        "capture":seq(vec![lit("&"), symbol("identifier"), lit("="), symbol("expression")]),
        "expression":choice(vec![symbol("identifier"), symbol("assignment"), symbol("binary")]),
        "assignment":prec("PREC_RIGHT", json!(-2), seq(vec![symbol("identifier"), lit("="), symbol("expression")])),
        "binary":prec("PREC_LEFT", json!(1), seq(vec![symbol("expression"), lit("="), symbol("expression")])),
        "identifier":{"type":"PATTERN", "value":"x"}
    }));
    assert_eq!(
        parse_shape(&input, "&x=x"),
        "(root (expression (binary (expression (identifier)) (expression (identifier)))))"
    );
}

#[test]
fn literal_external_and_internal_fallback_have_one_lr_identity() {
    // CLI w3d-identity with a no-op test scanner: one esac symbol and axyesac
    // parses with item(x,y). Mutant: expand an external/internal pair into two
    // independent LR terminals => duplicate action keys for one public symbol.
    let mut input = grammar(json!({
        "root":seq(vec![lit("a"), symbol("item"), lit("esac")]),
        "item":seq(vec![lit("x"), lit("y")])
    }));
    input["externals"] = json!([lit("esac")]);
    let loaded = grammar::load::from_json(&input.to_string(), &Budget::default())
        .expect("load external identity");
    let prepared =
        grammar::prepare::prepare(&loaded, &Budget::default()).expect("prepare external identity");
    let vocab =
        tensor_engine::vocab::number(&prepared, &Budget::default()).expect("public numbering");
    let automaton = build_with_lookahead(&prepared).expect("one LR terminal identity");
    for state in &automaton.states {
        let mut ids = std::collections::BTreeSet::new();
        for (symbol, _) in &state.actions {
            assert!(
                ids.insert(vocab.id(*symbol)),
                "same terminal appeared twice: {symbol:?}"
            );
        }
    }
}

#[test]
#[ignore = "covered by single-pass soak::roster_; run via --ignored"]
fn required_c_admission_retains_all_declared_decisions() {
    let (source, _) = lang_cache::load_repo_grammar("c");
    let loaded = grammar::load::from_json(&source, &Budget::default()).expect("load C pin");
    let prepared = grammar::prepare::prepare(&loaded, &Budget::default()).expect("prepare C pin");
    let raw = build_with_lookahead(&prepared).expect("C LR admission");
    assert!(
        !raw.conflict_cells().is_empty(),
        "exercise the real C decisions"
    );
    let (resolved, _) = tensor_engine::resolve::resolve(&prepared, raw, &Budget::default())
        .expect("required C admission");
    assert!(resolved.conflict_cells().is_empty());
}

#[test]
#[ignore = "covered by single-pass soak::roster_; run via --ignored"]
fn oracle_generating_roster_has_no_undeclared_lr_conflicts() {
    // All five generate with the pinned CLI v0.25.10 without declarations being
    // added. Admission must not be weakened by moving refusals to the resolver.
    par::map(&["typescript", "tsx", "cpp", "java", "bash"], |name| {
        let path = format!(
            "{}/../../grammars/{name}/grammar.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let source = std::fs::read_to_string(path).expect("vendored grammar specification");
        let loaded =
            grammar::load::from_json(&source, &Budget::default()).expect("load oracle grammar");
        let prepared = grammar::prepare::prepare(&loaded, &Budget::default())
            .expect("normalize oracle grammar");
        build_with_lookahead(&prepared).unwrap_or_else(|error| panic!("{name}: {error}"));
    });
}

#[test]
#[allow(clippy::too_many_lines)]
fn repeat_helper_fold_does_not_suppress_outer_rule_shift() {
    // Witness: consecutive optional repeats followed by a rule body create a
    // real shift/reduce conflict on the outer rule's shift token (`x`) after
    // two folded repeats, which must require declaration and expose its shift
    // in the public graph instead of being silently suppressed by a synthetic
    // left-associativity on `repeat -> repeat repeat`.
    // Opposite control: a single repeat still resolves its own `#` continuation
    // via helper-only fold with zero conflict cells and exposes `#` as a shift.
    let repeat_attr = json!({"type": "REPEAT", "content": symbol("attr")});
    let mut input = grammar(json!({
        "root": symbol("arr"),
        "arr": seq(vec![
            lit("["),
            repeat_attr.clone(),
            choice(vec![
                seq(vec![symbol("expr"), lit(";")]),
                choice(vec![
                    seq(vec![repeat_attr.clone(), symbol("expr")]),
                    json!({"type": "BLANK"}),
                ]),
            ]),
            lit("]"),
        ]),
        "attr": seq(vec![lit("#"), lit("a")]),
        "expr": lit("x"),
    }));
    assert!(
        build_with_lookahead(&prepared(&input)).is_err(),
        "outer shift against repeat fold must refuse without a declared conflict"
    );
    input["conflicts"] = json!([["arr"]]);
    let raw = build_with_lookahead(&prepared(&input)).expect("declared outer/repeat conflict");
    assert!(
        !raw.conflict_cells().is_empty(),
        "declared shift/reduce on `x` after two repeats must stay a conflict cell"
    );
    let language = compile_grammar_json(&input.to_string(), None).expect("compile declared arr");
    let public_states = &language.public_states;
    let lbrack = sym_id(&language, "[");
    let repeat = sym_id(&language, "arr_repeat1");
    let x = sym_id(&language, "expr");
    let hash = sym_id(&language, "#");
    let rbrack = sym_id(&language, "]");
    let after_lbrack = public_states.next_state(1, lbrack);
    let after_one = public_states.next_state(after_lbrack, repeat);
    let after_two = public_states.next_state(after_one, repeat);
    assert_ne!(after_two, 0);
    assert_ne!(
        public_states.next_state(after_two, x),
        0,
        "outer shift on `x` must remain observable after two repeats"
    );
    assert_ne!(
        public_states.next_state(after_two, hash),
        0,
        "helper repeat continuation shift on `#` must remain observable"
    );
    assert_eq!(
        public_states.next_state(after_two, rbrack),
        0,
        "plain closer `]` reduces rather than shifting"
    );
    for source in [b"[#a#ax;]" as &[u8], b"[#a#ax]"] {
        let tree = parse::parse(&language, source);
        assert!(
            !tree.root().has_error(),
            "{}: {}",
            String::from_utf8_lossy(source),
            dump::dump2(&tree)
        );
    }

    // Opposite control: single repeat has no outer shift after two repeats,
    // compiles with no conflict declaration, and folds `#` via helper-only rule.
    let single = grammar(json!({
        "root": symbol("arr"),
        "arr": seq(vec![
            lit("["),
            repeat_attr,
            choice(vec![symbol("expr"), json!({"type": "BLANK"})]),
            lit("]"),
        ]),
        "attr": seq(vec![lit("#"), lit("a")]),
        "expr": lit("x"),
    }));
    let raw_single = build_with_lookahead(&prepared(&single)).expect("single repeat compiles cleanly");
    assert!(
        raw_single.conflict_cells().is_empty(),
        "helper-only repeat fold must not leave a conflict cell"
    );
    let single_language =
        compile_grammar_json(&single.to_string(), None).expect("compile single repeat");
    let single_states = &single_language.public_states;
    let after_lbrack = single_states.next_state(1, sym_id(&single_language, "["));
    let after_one = single_states.next_state(after_lbrack, sym_id(&single_language, "arr_repeat1"));
    let after_two = single_states.next_state(after_one, sym_id(&single_language, "arr_repeat1"));
    assert_ne!(after_two, 0);
    assert_ne!(
        single_states.next_state(after_two, sym_id(&single_language, "#")),
        0
    );
    assert_eq!(
        single_states.next_state(after_two, sym_id(&single_language, "expr")),
        0
    );
}
