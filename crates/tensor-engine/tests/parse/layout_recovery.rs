use super::{Grammar, cached_language, cached_pair, compile_grammar_json};
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

#[test]
fn nonterminal_extra_completion_skips_lookahead_before_external() {
    // When a nonterminal extra (shebang `#!...`) completes at a reduction-only state whose
    // next goto immediately accepts the frame, the parser leaves the extra frame without
    // scanning lookahead in that inner state (which would let a whitespace-skipping
    // external token swallow the following keyword, e.g. `\nuse`).
    let grammar_json = r##"{
        "name": "nonterm_extra_no_lookahead",
        "externals": [{ "type": "SYMBOL", "name": "ext_word" }],
        "extras": [
            { "type": "PATTERN", "value": "[ \t\r\n]+" },
            { "type": "SYMBOL", "name": "shebang" }
        ],
        "rules": {
            "program": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
            "stmt": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": "use" },
                            { "type": "SYMBOL", "name": "id" },
                            { "type": "STRING", "value": ";" }
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": "fn" },
                            { "type": "SYMBOL", "name": "ext_word" },
                            { "type": "STRING", "value": ";" }
                        ]
                    }
                ]
            },
            "shebang": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "#" },
                    { "type": "PATTERN", "value": "[^\n]*" }
                ]
            },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"##;
    let scanner_json = r#"{
        "version": 1,
        "tokens": [{
            "external": "ext_word",
            "primitive": "pattern",
            "skip": "space",
            "pattern": "use"
        }]
    }"#;
    let compiled = compile_grammar_json(grammar_json, Some(scanner_json)).expect("compile");
    let bytes = compiled.to_bytes();
    let loaded = tensor_engine::Language::from_bytes(&bytes).expect("decode");
    let src = b"#!header\nuse foo;";
    for (label, language) in [("compiled", &compiled), ("loaded", &loaded)] {
        let tree = parse(language, src);
        let d = dump2(&tree);
        assert!(
            !tree.root().has_error() && d.contains("\tuse\t9\t12\t"),
            "{label}: shebang completion must leave frame before lexing `use`, got:\n{d}"
        );
    }
}

#[test]
fn hcl_space_skipping_quote_start_beats_symbol_whitespace_extra() {
    let language = cached_language(Grammar::Hcl);
    let src = b"resource \"aws_instance\" \"x\" {\n  a = 1\n}\n";
    let tree = parse(language, src);
    let d = dump2(&tree);
    assert!(
        !tree.root().has_error() && d.contains("\tquoted_template_start\t9\t10\t"),
        "expected quoted_template_start at 9..10 without error:\n{d}"
    );
}

#[test]
fn yaml_eof_exhausted_prefix_halts_header_after_exhausted_document() {
    let (compiled, loaded) = cached_pair(Grammar::Yaml);
    let src_tag = b"%TAG !e! tag:example.org,2026:app/\n---\n!! x\n";
    let src_bare = b"---\n!! x\n";
    for lang in [compiled, loaded] {
        let d_tag = dump2(&parse(lang, src_tag));
        assert!(
            d_tag.contains("0\tstream\t0\t38\t")
                && d_tag.contains("0.0\tdocument\t0\t38\t")
                && d_tag.contains("0.0.0\ttag_directive\t0\t34\t"),
            "expected stream(document(tag_directive, ---)) halt at 38:\n{d_tag}"
        );
        let d_bare = dump2(&parse(lang, src_bare));
        assert!(
            d_bare.contains("0\tERROR\t0\t3\t") && d_bare.contains("0.0\t---\t0\t3\t"),
            "expected bare --- to remain ERROR(0..3):\n{d_bare}"
        );
    }
}

#[test]
fn python_v0_20_4_unconditional_dedent_closes_case_after_ellipsis() {
    let (compiled, loaded) = cached_pair(Grammar::PythonV0_20_4);
    let src = b"match x:\n    case _:\n        f(()\n        ...\n    case x:\n        g()\n";
    for lang in [compiled, loaded] {
        let d = dump2(&parse(lang, src));
        assert!(
            d.contains("\tcase_clause\t50\t")
                && d.contains("\tcall\t66\t69\t"),
            "expected trailing `case x: g()` to parse as its own case_clause after unconditional dedent:\n{d}"
        );
    }
}

#[test]
#[ignore = "holdout fixture; run via --ignored"]
fn scala_outdent_before_closing_brace_after_block_comment() {
    let (compiled, loaded) = cached_pair(Grammar::Scala);
    let src = b"class A {\n  def f: Int =\n    1 /* c */}\n";
    for lang in [compiled, loaded] {
        let tree = parse(lang, src);
        let d = dump2(&tree);
        assert!(
            !tree.root().has_error() && d.contains("\tblock_comment\t"),
            "expected clean class_definition with _outdent before `}}` after block_comment:\n{d}"
        );
    }
}

#[test]
fn wave5_dart_pre_shift_head_merge_extra_pricing_and_retain_prefix() {
    let (compiled, loaded) = cached_pair(Grammar::Dart);
    for lang in [compiled, loaded] {
        // 1. Pre-shift KeptHead merge blocks bogus EOF `}` and keeps source_file(ERROR).
        let merged = dump2(&parse(lang, b"void f(){if(a){g();}"));
        assert!(
            merged.contains("0\tsource_file\t0\t20\t")
                && merged.contains("0.0\tERROR\t0\t20\t")
                && merged.contains("\tif_statement\t9\t20\t"),
            "expected source_file(ERROR) via pre-shift KeptHead merge:\n{merged}"
        );

        // 2. Potential-reduction extra_end_prices_out + post-entry stack visible_weight
        // prices out deep block_repeat1 return so halted ERROR wins.
        let priced_out = dump2(&parse(lang, b"int g() => 0;\nvoid f(){var i=0   ;if(a){g();}"));
        assert!(
            priced_out.contains("0\tERROR\t0\t45\t")
                && priced_out.contains("0.4\tif_statement\t34\t45\t"),
            "expected halted ERROR when extra_end_prices_out blocks deep return:\n{priced_out}"
        );

        // 3. Pre-existing for_loop_parts frame counts as 1 (not visible_weight = 4)
        // so extra_end_prices_out does not over-block `source_file(ERROR)`.
        let preexisting = dump2(&parse(lang, b"void f(){for(final x in xs){"));
        assert!(
            preexisting.contains("0\tsource_file\t0\t28\t")
                && preexisting.contains("0.0\tERROR\t0\t28\t"),
            "expected source_file(ERROR) without over-blocking preexisting frame:\n{preexisting}"
        );

        // 4. retain_eof_reachable reachable-prefix fallback keeps if_statement under cap.
        let retained = dump2(&parse(lang, b"void f(){if(a){}"));
        assert!(
            retained.contains("0\tsource_file\t0\t16\t")
                && retained.contains("0.0\tERROR\t0\t16\t")
                && retained.contains("\tidentifier\t12\t13\t"),
            "expected source_file(ERROR) with retain_eof reachable-prefix fallback:\n{retained}"
        );
    }
}

#[test]
fn wave5_yaml_mid_buffer_eof_substituted_exhausted_layout() {
    let (compiled, loaded) = cached_pair(Grammar::Yaml);
    let src = b"%TAG !e! tag:example.org,2026:app/\n---\n!!str!!str x\n";
    for lang in [compiled, loaded] {
        let d = dump2(&parse(lang, src));
        assert!(
            d.contains("0\tstream\t0\t44\t")
                && d.contains("0.0\tdocument\t0\t44\t")
                && d.contains("0.0.0\ttag_directive\t0\t34\t")
                && d.contains("0.0.2\tflow_node\t39\t44\t")
                && d.contains("0.0.2.0\ttag\t39\t44\t"),
            "expected exhausted-prefix YAML document recovery past mid-buffer eof_substituted:\n{d}"
        );
    }
}

#[test]
fn wave5_moonbit_multi_child_lexical_unit_eof_slot() {
    let (compiled, loaded) = cached_pair(Grammar::Moonbit);
    let src = b"fn f() -> Int {\n if a {\n abort()";
    for lang in [compiled, loaded] {
        let d = dump2(&parse(lang, src));
        assert!(
            d.contains("0\tERROR\t0\t32\t")
                && d.contains("0.4\treturn_type\t10\t13\t")
                && d.contains("0.9\tapply_expression\t25\t32\t"),
            "expected halted ERROR retaining multi-child left operand:\n{d}"
        );
    }
}
