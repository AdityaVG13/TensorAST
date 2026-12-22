//! Grammar loading and preparation pinned to oracle-observed generator rules.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::path::Path;
use tensor_engine::compile::control::Budget;
use tensor_engine::grammar::{self, Assoc, Prec, PrecOrderEntry, Rule, Sym, SymKind, Visibility};

use crate::support::{lang_cache, par};

fn prepare_grammar(json: &str) -> grammar::PreparedGrammar {
    let budget = Budget::default();
    grammar::prepare::prepare(
        &grammar::load::from_json(json, &budget).expect("load scratch grammar"),
        &budget,
    )
    .expect("prepare scratch grammar")
}

#[test]
fn programmatic_grammar_nesting_is_bounded_before_normalization() {
    let mut input = grammar::load::from_json(
        r#"{"name":"depth","rules":{"root":{"type":"STRING","value":"a"}}}"#,
        &Budget::default(),
    )
    .unwrap();
    for _ in 0..100 {
        input.rules[0].1 = Rule::Token {
            content: Box::new(input.rules[0].1.clone()),
            immediate: false,
        };
    }
    let error = grammar::prepare::prepare(&input, &Budget::default())
        .expect_err("public InputGrammar must not bypass the compiler nesting bound");
    assert_eq!(
        error.kind,
        tensor_engine::CompileErrorKind::Resource,
        "{error}"
    );
    assert_eq!(error.stage, "prepare");
}

#[test]
fn scratch_and_json_grammars_load_and_prepare_deterministically() {
    for json in [
        r#"{"name":"det_a","rules":{"root":{"type":"REPEAT","content":{"type":"CHOICE","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}}}}"#.to_owned(),
        r#"{"name":"det_b","inline":["_h"],"rules":{"root":{"type":"SYMBOL","name":"_h"},"_h":{"type":"PATTERN","value":"[a-z]+"}}}"#.to_owned(),
        lang_cache::load_repo_grammar("json").0,
    ] {
        let input = grammar::load::from_json(&json, &Budget::default()).expect("load grammar");
        let output = grammar::prepare::prepare(&input, &Budget::default()).expect("prepare grammar");
        assert_eq!(output.variables[0].name, input.rules[0].0);
        assert_eq!(
            output,
            grammar::prepare::prepare(&input, &Budget::default()).expect("second preparation")
        );
    }
}

#[test]
#[ignore = "full grammars/ directory walk; run via --ignored"]
fn every_vendored_grammar_loads_and_prepares_deterministically() {
    // Mutant: rejecting a supported combinator/RESERVED, or unordered interning.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("grammars");
    let mut paths: Vec<_> = std::fs::read_dir(root)
        .expect("vendored grammars")
        .map(|entry| {
            entry
                .expect("grammar directory")
                .path()
                .join("grammar.json")
        })
        .filter(|path| path.is_file())
        .collect();
    paths.sort();
    assert!(
        paths.len() >= 9,
        "all nine pinned descriptions must be present"
    );
    par::map(&paths, |path| {
        let json = std::fs::read_to_string(path).expect("grammar.json text");
        let input = grammar::load::from_json(&json, &Budget::default())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let output = grammar::prepare::prepare(&input, &Budget::default())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(
            output.variables[0].name,
            input.rules[0].0,
            "{}",
            path.display()
        );
        assert_eq!(
            output,
            grammar::prepare::prepare(&input, &Budget::default()).expect("second preparation"),
            "{}",
            path.display()
        );
    });
}

#[test]
fn repository_json_round_trips_in_declaration_order() {
    // Lives here rather than in `tensor-json`, whose packaged tests must build
    // without the repository's `grammars/` directory.
    for text in [
        include_str!("../../../grammars/rust/grammar.json"),
        include_str!("../../../grammars/origins.json"),
    ] {
        let parsed = tensor_json::from_str(text).expect("repository JSON");
        let encoded = tensor_json::to_string(&parsed);
        let reparsed = tensor_json::from_str(&encoded).expect("reparse");
        assert_eq!(reparsed, parsed);
        assert_eq!(tensor_json::to_string(&reparsed), encoded, "key order changed");
    }
}

#[test]
fn ordered_loader_preserves_shapes_and_names_bad_paths() {
    // Mutants: sorting rule keys; ignoring flags/reserved; treating SYMBOL
    // precedence entries as names; silently accepting an unknown rule shape.
    let input = grammar::load::from_json(
        r#"{
      "name":"probe", "rules":{
        "z_start":{"type":"BLANK"},
        "a_pattern":{"type":"PATTERN","value":"a","flags":"i"}
      }, "precedences":[[{"type":"STRING","value":"high"},{"type":"SYMBOL","name":"z_start"}]],
      "reserved":{"global":[],"contextual":[{"type":"STRING","value":"if"}]}
    }"#,
        &Budget::default(),
    )
    .expect("ordered input");
    assert_eq!(&*input.rules[0].0, "z_start");
    assert!(matches!(&input.rules[1].1, Rule::Pattern { flags, .. } if &**flags == "i"));
    assert!(matches!(&input.precedences[0][0], PrecOrderEntry::Name(n) if &**n == "high"));
    assert!(matches!(&input.precedences[0][1], PrecOrderEntry::Symbol(n) if &**n == "z_start"));
    assert_eq!(&*input.reserved[0].0, "global");
    assert!(input.extras.is_empty() && input.inline.is_empty() && input.word.is_none());
    for (json, needle) in [
        (
            r#"{"name":"p","rules":{"root":{"type":"NOPE"}}}"#,
            "[\"root\"][\"type\"]",
        ),
        (
            r#"{"name":"p","rules":{"root":{"type":"SEQ","members":[false]}}}"#,
            "[\"members\"][0]",
        ),
        (
            r#"{"name":"p","rules":{"root":{"type":"PREC","value":1.5,"content":{"type":"BLANK"}}}}"#,
            "[\"value\"]",
        ),
    ] {
        let error = grammar::load::from_json(json, &Budget::default())
            .expect_err("invalid shape must fail");
        assert!(error.detail.contains(needle), "{error}");
    }
    let error = grammar::prepare::prepare(
        &grammar::load::from_json(
            r#"{"name":"p","rules":{"root":{"type":"SYMBOL","name":"absent"}}}"#,
            &Budget::default(),
        )
        .expect("valid JSON"),
        &Budget::default(),
    )
    .expect_err("undefined name");
    assert!(error.detail.contains("absent") && error.detail.contains("root"));
}

#[test]
fn repeat_sharing_hidden_visibility_and_bounded_choice_products() {
    // Mutants: visible repeat helpers, separate helpers for repeat/repeat1,
    // duplicate anonymous literals, or unbounded Cartesian choice expansion.
    let json = r#"{"name":"probe","rules":{
      "root":{"type":"SEQ","members":[
        {"type":"FIELD","name":"left","content":{"type":"ALIAS","value":"group","named":true,"content":{"type":"REPEAT1","content":{"type":"SYMBOL","name":"_item"}}}},
        {"type":"STRING","value":"!"},
        {"type":"FIELD","name":"right","content":{"type":"REPEAT","content":{"type":"SYMBOL","name":"_item"}}},
        {"type":"STRING","value":"!"}]},
      "_item":{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"PATTERN","value":"[a-z]+"},{"type":"STRING","value":")"}]}
    }}"#;
    let output = prepare_grammar(json);
    let helpers: Vec<_> = output
        .variables
        .iter()
        .enumerate()
        .filter(|(_, v)| v.visibility == Visibility::Auxiliary)
        .collect();
    assert_eq!(helpers.len(), 1);
    assert_eq!(&*helpers[0].1.name, "root_repeat1");
    let steps = &output.variables[0].productions[0].steps;
    assert_eq!(steps[0].field.as_deref(), Some("left"));
    assert!(
        steps[0]
            .alias
            .as_ref()
            .is_some_and(|a| &*a.value == "group")
    );
    assert_eq!(steps[2].field.as_deref(), Some("right"));
    assert_eq!(steps[0].symbol, steps[2].symbol);
    assert!(
        helpers[0]
            .1
            .productions
            .iter()
            .flat_map(|p| &p.steps)
            .all(|s| s.field.is_none() && s.alias.is_none())
    );
    assert!(helpers[0].1.productions.iter().any(|p| {
        p.steps
            .first()
            .is_some_and(|s| s.symbol == Sym::non_terminal(u16::try_from(helpers[0].0).unwrap()))
    }));
    assert_eq!(
        output
            .variables
            .iter()
            .find(|v| &*v.name == "_item")
            .expect("hidden rule")
            .visibility,
        Visibility::Hidden
    );
    assert_eq!(output.tokens.iter().filter(|t| &*t.name == "!").count(), 1);
    let mut input = grammar::load::from_json(json, &Budget::default()).expect("input");
    input.rules[0].1 = Rule::Seq(
        (0..8)
            .map(|_| Rule::Choice(vec![Rule::String("0".into()), Rule::String("1".into())]))
            .collect(),
    );
    let expanded = grammar::prepare::prepare(&input, &Budget::default())
        .expect("2^8 choice expansion stays bounded");
    assert_eq!(expanded.variables[0].productions.len(), 1 << 8);
}

#[test]
#[ignore = "heavy 2^24 choice-product cap; run via --ignored"]
fn choice_product_stays_under_the_production_cap() {
    let mut input = grammar::load::from_json(
        r#"{"name":"choice_cap","rules":{"root":{"type":"STRING","value":"x"}}}"#,
        &Budget::default(),
    )
    .expect("input");
    input.rules[0].1 = Rule::Seq(
        (0..24)
            .map(|_| Rule::Choice(vec![Rule::String("0".into()), Rule::String("1".into())]))
            .collect(),
    );
    let factored = grammar::prepare::prepare(&input, &Budget::default())
        .expect("2^24 strings without 2^24 productions");
    assert!(
        factored
            .variables
            .iter()
            .any(|v| v.visibility == Visibility::Auxiliary)
    );
    assert!(
        factored
            .variables
            .iter()
            .all(|v| v.productions.len() <= 1 << 16)
    );
}

#[test]
fn inline_fields_aliases_and_precedence_follow_the_right_step() {
    // Mutants: keeping an inline variable; aliasing a synthetic group instead
    // of both inlined children; leaking a child's precedence across a boundary.
    let output = prepare_grammar(
        r#"{"name":"probe","inline":["_inline"],"rules":{
      "root":{"type":"PREC_DYNAMIC","value":3,"content":{
        "type":"PREC_LEFT","value":5,"content":{"type":"SEQ","members":[
          {"type":"FIELD","name":"left","content":{"type":"FIELD","name":"ignored_inner","content":{"type":"ALIAS","value":"renamed","named":true,"content":{"type":"ALIAS","value":"ignored_inner","named":true,"content":{"type":"SYMBOL","name":"_inline"}}}}},
          {"type":"PREC_RIGHT","value":7,"content":{"type":"STRING","value":"!"}},
          {"type":"FIELD","name":"right","content":{"type":"STRING","value":"?"}}
        ]}}},
      "_inline":{"type":"SEQ","members":[{"type":"SYMBOL","name":"_hidden"},{"type":"STRING","value":":"}]},
      "_hidden":{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"STRING","value":")"}]}
    }}"#,
    );
    assert!(output.variables.iter().all(|v| &*v.name != "_inline"));
    let production = &output.variables[0].productions[0];
    assert_eq!(production.dynamic_prec, 3);
    assert_eq!(production.steps.len(), 4);
    for step in &production.steps[..2] {
        assert_eq!(step.field.as_deref(), Some("left"));
        assert!(
            step.alias
                .as_ref()
                .is_some_and(|a| &*a.value == "renamed" && a.named)
        );
    }
    assert_eq!(production.steps[2].prec, Prec::Int(7));
    assert_eq!(production.steps[2].assoc, Some(Assoc::Right));
    assert_eq!(production.steps[2].shift_prec, Prec::Int(5));
    assert_eq!(production.steps[3].prec, Prec::Int(5));
    assert_eq!(production.steps[3].assoc, Some(Assoc::Left));
    assert_eq!(production.steps[3].shift_prec, Prec::None);
    assert_eq!(production.steps[3].field.as_deref(), Some("right"));
    assert!(production.steps[3].alias.is_none());
}

#[test]
fn lexical_extras_externals_and_reserved_sets_keep_their_roles() {
    // Mutants: making whole lexical rules variables; dropping lexical PREC or
    // immediate; treating a named extra as whitespace; discarding reserved sets.
    let output = prepare_grammar(
        r##"{"name":"probe","word":"word","rules":{
      "root":{"type":"SEQ","members":[
        {"type":"RESERVED","context_name":"properties","content":{"type":"SYMBOL","name":"word"}},
        {"type":"IMMEDIATE_TOKEN","content":{"type":"PREC","value":9,"content":{"type":"PREC","value":1,"content":{"type":"STRING","value":"#"}}}},
        {"type":"STRING","value":"if"},{"type":"SYMBOL","name":"quoted"},{"type":"SYMBOL","name":"precedenced"},{"type":"SYMBOL","name":"keyword"}]},
      "word":{"type":"PATTERN","value":"[a-z]+","flags":"i"},
      "comment":{"type":"TOKEN","content":{"type":"SEQ","members":[{"type":"STRING","value":"//"},{"type":"PATTERN","value":"[^\\n]*"}]}},
      "quoted":{"type":"PATTERN","value":"[0-9]+"},
      "precedenced":{"type":"PREC","value":"high","content":{"type":"PATTERN","value":"[A-Z]+"}},
      "keyword":{"type":"STRING","value":"while"}
    },"extras":[{"type":"PATTERN","value":"\\s+"},{"type":"SYMBOL","name":"comment"}],
      "externals":[{"type":"SYMBOL","name":"quoted"},{"type":"STRING","value":"if"}],
      "reserved":{"global":[{"type":"STRING","value":"if"},{"type":"STRING","value":"while"}],"properties":[]},
      "conflicts":[["word","comment"]],
      "precedences":[[{"type":"STRING","value":"high"},{"type":"SYMBOL","name":"root"}]]}"##,
    );
    assert_eq!(output.variables.len(), 2);
    let precedenced = output
        .variables
        .iter()
        .find(|v| &*v.name == "precedenced")
        .expect("outer PREC is syntax");
    assert_eq!(
        precedenced.productions[0].steps[0].prec,
        Prec::Name("high".into())
    );
    assert_eq!(output.word.expect("word").kind, SymKind::Terminal);
    let word = &output.tokens[usize::from(output.word.expect("word").index)];
    assert_eq!(word.visibility, Visibility::Named);
    assert!(matches!(&word.rule, Rule::Pattern { flags, .. } if &**flags == "i"));
    assert!(
        output
            .tokens
            .iter()
            .any(|t| t.immediate && t.from_string && t.precedence == 9)
    );
    assert_eq!(output.separators.len(), 1);
    assert_eq!(output.extra_symbols.len(), 1);
    assert_eq!(output.extra_symbols[0].kind, SymKind::Terminal);
    assert_eq!(output.externals.len(), 2);
    assert!(output.externals.iter().all(|e| e.internal.is_some()));
    // Zero inherits; explicit properties (set index 1) is encoded as 2.
    assert_eq!(output.variables[0].productions[0].steps[0].reserved, 2);
    assert_eq!(output.reserved_sets[0].1.len(), 2);
    assert!(output.reserved_sets[1].1.is_empty());
    assert_eq!(output.conflicts[0].len(), 2);
    assert_eq!(output.precedence_orders[0].len(), 2);
}

#[test]
fn inlined_supertypes_remove_only_their_symbol_not_the_visible_children() {
    // CLI ta-w2d-super/{probe,wrapped}.dylib, dump2 + symbols-library: identical
    // visible trees, but the inlined supertype has no symbol-table entry.
    // Mutants: retain inline supertype ids, emit supertype nodes, or inline away
    // the visible group/number rules along with the hidden choice.
    for inlined in [false, true] {
        let mut input = tensor_json::json!({
            "name":"super_probe", "extras":[], "supertypes":["_expr"],
            "rules":{
                "root":{"type":"SEQ","members":[{"type":"SYMBOL","name":"_expr"},{"type":"STRING","value":";"}]},
                "_expr":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"number"},{"type":"SYMBOL","name":"group"}]},
                "group":{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"SYMBOL","name":"_expr"},{"type":"STRING","value":")"}]},
                "number":{"type":"PATTERN","value":"[0-9]+"}
            }
        });
        if inlined {
            input["inline"] = tensor_json::json!(["_expr"]);
        }
        let language = lang_cache::compile_grammar_json(&input.to_string(), None)
            .expect("supertype grammar");
        assert_eq!(
            language
                .symbols
                .iter()
                .any(|s| &*s.name == "_expr" && s.supertype),
            !inlined
        );
        let tree = tensor_engine::parse::parse(&language, b"(1);");
        assert!(!tree.root().has_error());
        assert_eq!(tree.root().child_count(), 2);
        let group = tree.root().child(0).expect("group");
        assert_eq!(group.kind(), "group");
        assert_eq!(group.child_count(), 3);
        assert_eq!(group.child(1).expect("number").kind(), "number");
    }
}

#[test]
fn lexical_start_keeps_the_oracle_root_shape() {
    // CLI v0.25.10 + ta-oracle --library observed these exact public shapes.
    // Mutant: promoting start to a named terminal with a hidden wrapper.
    for (body, children) in [
        (r#"{"type":"STRING","value":"abcd"}"#, 1),
        (r#"{"type":"PATTERN","value":"[a-z]+"}"#, 0),
        (
            r#"{"type":"TOKEN","content":{"type":"SEQ","members":[{"type":"STRING","value":"ab"},{"type":"STRING","value":"cd"}]}}"#,
            0,
        ),
    ] {
        let json = format!(r#"{{"name":"probe","rules":{{"source":{body}}},"extras":[]}}"#);
        let language =
            lang_cache::compile_grammar_json(&json, None).expect("compile lexical start");
        let tree = tensor_engine::parse::parse(&language, b"abcd");
        assert_eq!(tree.root().kind(), "source");
        assert!(tree.root().is_named() && !tree.root().has_error());
        assert_eq!(tree.root().child_count(), children);
        if children == 1 {
            let child = tree.root().child(0).expect("literal child");
            assert_eq!(child.kind(), "abcd");
            assert!(!child.is_named());
            assert_eq!(
                tensor_engine::dump::dump2(&tree),
                "TSDUMP/2\n0\tsource\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t1\n0.0\tabcd\t0\t4\t0\t0\t0\t4\t-\ta\t-\t-\t-\t-\t0\n"
            );
        }
    }
}
