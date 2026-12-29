use crate::support::scan::{self as support, dump, fixtures, scan, shared_scanner, valid};
use tensor_engine::compile::control::Budget;
use tensor_engine::grammar::Sym;
use tensor_engine::scan::{configure, missing, PositionOrigin, ScanState, scan as scan_with};

#[test]
fn config_is_exhaustive_and_flags_are_transactional() {
    // Mutants: silently accepting an uncovered external; running invalid
    // primitives; scanning during error-sentinel recovery; no public-id mapping.
    for name in [
        "lua",
        "toml",
        "css",
        "html",
        "r",
        "python",
        "javascript",
        "rust",
        "cpp",
        "typescript",
        "tsx",
        "ruby",
        "bash",
        "php",
        "yaml",
    ] {
        let (grammar, vocab, config) = &*shared_scanner(name);
        let error = configure(grammar, vocab, None, &Budget::default()).unwrap_err();
        assert!(error.detail.contains(&*grammar.externals[0].name));
        let mut state = ScanState::default();
        let before = state.clone();
        assert!(scan(
            config,
            &mut state,
            &vec![false; grammar.externals.len()],
            b"[[]]",
            0
        )
        .is_none());
        assert_eq!(state, before);
        let mut all = vec![true; grammar.externals.len()];
        if let Some(i) = grammar
            .externals
            .iter()
            .position(|e| &*e.name == "_error_sentinel" || &*e.name == "__error_recovery")
        {
            all[i] = true;
            assert!(scan(config, &mut state, &all, b"(foo)", 0).is_none());
            assert_eq!(state, before);
        }
    }
}

#[test]
fn longest_selection_defers_effect_until_winner() {
    // Oracle new r, x[[1]] uses [[, not two [ tokens. Mutants: treating
    // longest as first; committing both candidate push effects.
    let (grammar, vocab, _) = &*shared_scanner("r");
    let (_, scanner_json) = fixtures("r");
    let mut value: tensor_json::Value = tensor_json::from_str(&scanner_json).unwrap();
    value["selection"] = "longest".into();
    let tokens = value["tokens"].as_array_mut().unwrap();
    let short = tokens
        .iter()
        .position(|t| t["external"] == "_external_open_bracket")
        .unwrap();
    let long = tokens
        .iter()
        .position(|t| t["external"] == "_external_open_bracket2")
        .unwrap();
    tokens.swap(short, long); // A first-only mutant now observes the shorter candidate.
    let reordered_scanner = value.to_string();
    let config =
        configure(grammar, vocab, Some(&reordered_scanner), &Budget::default()).unwrap();
    let mut state = ScanState::default();
    let token = scan(
        &config,
        &mut state,
        &valid(
            grammar,
            &["_external_open_bracket", "_external_open_bracket2"],
        ),
        b"x[[1]]",
        1,
    )
    .unwrap();
    assert_eq!((token.start, token.end), (1, 3));
    scan(
        &config,
        &mut state,
        &valid(grammar, &["_external_close_bracket2"]),
        b"x[[1]]",
        4,
    )
    .unwrap();
    assert_eq!(state, ScanState::default());
}

#[test]
fn missing_closers_apply_only_source_independent_scanner_effects() {
    // R oracle suppresses a newline while '(' is outstanding, but not after ')'.
    // Mutant: synthesized recovery closers never update the scanner snapshot.
    let (r_grammar, r_vocab, r_config) = &*shared_scanner("r");
    let mut state = ScanState::default();
    scan(
        r_config,
        &mut state,
        &valid(r_grammar, &["_external_open_parenthesis"]),
        b"(\n",
        0,
    )
    .unwrap();
    assert!(scan(r_config, &mut state, &valid(r_grammar, &["_newline"]), b"(\n", 1).is_none());
    let index = r_grammar
        .externals
        .iter()
        .position(|e| &*e.name == "_external_close_parenthesis")
        .unwrap();
    assert!(missing(
        r_config,
        &mut state,
        r_vocab.id(Sym::external(u16::try_from(index).unwrap())).unwrap(),
        None,
    ));
    assert!(scan(r_config, &mut state, &valid(r_grammar, &["_newline"]), b"(\n", 1).is_some());
    assert_eq!(
        dump("html", b"</x>"),
        r"TSDUMP/2
0	document	0	4	0	0	0	4	-	n	-	-	-	+	1
0.0	ERROR	0	4	0	0	0	4	-	n	+	-	+	+	3
0.0.0	</	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	ERROR	2	3	0	2	0	3	-	n	-	-	+	-	0
0.0.2	>	3	4	0	3	0	4	-	a	-	-	-	-	0
"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn new_family_boundaries_are_transactional_without_full_grammar_admission() {
    // Independent contract: an explicitly empty EOF region publishes ordinary
    // boundary tokens, not MISSING nodes or content. The marker is syntax data.
    let grammar_json = r#"{
      "name":"empty_envelope",
      "rules":{"document":{"type":"SEQ","members":[
        {"type":"STRING","value":"~"},
        {"type":"SYMBOL","name":"begin"},
        {"type":"SYMBOL","name":"bridge"},
        {"type":"SYMBOL","name":"finish"}
      ]}},
      "externals":[
        {"type":"SYMBOL","name":"begin"},
        {"type":"SYMBOL","name":"bridge"},
        {"type":"SYMBOL","name":"finish"}
      ],
      "extras":[]
    }"#;
    let scanner_json = r#"{
      "version":1,
      "regions":[{"prefixes":[""],"quotes":"[]","pairs":"[]"}],
      "tokens":[
        {"external":"begin","primitive":"region","phase":"empty_open"},
        {"external":"bridge","primitive":"region","phase":"empty_boundary"},
        {"external":"finish","primitive":"region","phase":"close"}
      ]
    }"#;
    let compiled = support::compile_grammar_json(grammar_json, Some(scanner_json)).unwrap();
    let loaded = tensor_engine::Language::from_owned_bytes(compiled.to_bytes()).unwrap();
    let expected = "TSDUMP/2\n\
0\tdocument\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t4\n\
0.0\t~\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tbegin\t1\t1\t0\t1\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tbridge\t1\t1\t0\t1\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.3\tfinish\t1\t1\t0\t1\t0\t1\t-\tn\t-\t-\t-\t-\t0\n";
    support::assert_pair_dumps_and_controlled(&[&compiled, &loaded], &[(b"~", expected)], "empty_open");
    let (grammar, _, config) = support::scanner_from_str(grammar_json, scanner_json);
    let mut state = ScanState::default();
    let begin = valid(&grammar, &["begin"]);
    assert!(scan(&config, &mut state, &begin, b"~", 0).is_none());
    assert_eq!(state, ScanState::default());
    for name in ["begin", "bridge", "finish"] {
        let enabled = valid(&grammar, &[name]);
        let before = state.clone();
        let denied = tensor_engine::control::Invocation::new(0);
        assert!(scan_with(
            &config,
            &mut state,
            &enabled,
            b"~",
            1,
            PositionOrigin::default(),
            Some(&denied),
        )
        .is_none());
        assert_eq!(state, before);
        assert_eq!(
            denied.failure().unwrap().kind,
            tensor_engine::control::RefusalKind::Fuel
        );
        let token = scan(&config, &mut state, &enabled, b"~", 1).unwrap();
        assert_eq!((token.start, token.end), (1, 1));
        if name == "bridge" {
            assert_eq!(state, before);
        }
    }
    assert_eq!(state, ScanState::default());
    // The same boundaries appear in the frozen real-language dumps above. These
    // checks isolate scanners from resolver refusals. Mutants: skip a word-array
    // separator, reject empty raw content, or stop a regex at its inner ')'.
    let (ruby_grammar, _, ruby_config) = &*shared_scanner("ruby");
    let mut state = ScanState::default();
    let source = b"%w(one two)";
    let open = valid(ruby_grammar, &["_string_array_start"]);
    assert_eq!(scan(ruby_config, &mut state, &open, source, 0).unwrap().end, 3);
    let content = valid(ruby_grammar, &["string_content"]);
    assert_eq!(scan(ruby_config, &mut state, &content, source, 3).unwrap().end, 6);
    let before = state.clone();
    assert!(scan(ruby_config, &mut state, &content, source, 6).is_none());
    assert_eq!(state, before);
    assert_eq!(scan(ruby_config, &mut state, &content, source, 7).unwrap().end, 10);
    let close = valid(ruby_grammar, &["_string_end"]);
    scan(ruby_config, &mut state, &close, source, 10).unwrap();
    assert_eq!(state, ScanState::default());
    let (cpp_grammar, _, cpp_config) = &*shared_scanner("cpp");
    let token = scan(
        cpp_config,
        &mut state,
        &valid(cpp_grammar, &["raw_string_content"]),
        b"R\"()\"",
        3,
    )
    .unwrap();
    assert_eq!((token.start, token.end), (3, 3));
    let (bash_grammar, _, bash_config) = &*shared_scanner("bash");
    let token = scan(
        bash_config,
        &mut state,
        &valid(bash_grammar, &["regex"]),
        b"[[ x =~ (a(b|c))* ]]\n",
        7,
    )
    .unwrap();
    assert_eq!((token.start, token.end), (8, 17));
    let (yaml_grammar, _, yaml_config) = &*shared_scanner("yaml");
    let token = scan(
        yaml_config,
        &mut state,
        &valid(yaml_grammar, &["_r_mtl_pln_str_blk"]),
        b"one\n  two\n  three\n",
        0,
    )
    .unwrap();
    assert_eq!((token.start, token.end), (0, 17));
}
