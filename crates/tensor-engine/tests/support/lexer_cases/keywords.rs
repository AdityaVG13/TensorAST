use super::{after_prefix, assert_token, choice, compile, compile_grammar_json, immediate, pattern, precedence, seq, string, symbol};
use tensor_json::{json, Value};
use tensor_engine::{Language, lexer::next_token};

#[test]
fn keywords_are_exact_state_local_replacements_of_the_complete_word() {
    // Mutants: globally reserve `if`; accept a keyword prefix of `ifx`; fail
    // to inject the word recognizer when only a keyword is syntactically valid;
    // or incorrectly apply ordinary string specificity in keyword extraction.
    let language = compile(
        vec![
            (
                "source",
                choice(vec![
                    seq(vec![
                        string("@"),
                        choice(vec![string("if"), symbol("identifier")]),
                    ]),
                    seq(vec![string("#"), symbol("identifier")]),
                    seq(vec![string("$"), string("if")]),
                    seq(vec![
                        string("%"),
                        choice(vec![
                            string("if"),
                            symbol("pattern_key"),
                            symbol("identifier"),
                        ]),
                    ]),
                ]),
            ),
            ("pattern_key", precedence(0, pattern("if"))),
            ("identifier", pattern("[a-z]+")),
        ],
        Some("identifier"),
        vec![pattern("\\s+")],
    );
    for (source, expected) in [
        ("@if", "if"),
        ("@ifx", "identifier"),
        ("#if", "identifier"),
        ("$if", "if"),
        ("%if", "pattern_key"),
        ("%ifx", "identifier"),
    ] {
        let (mode, pos) = after_prefix(&language, source.as_bytes());
        assert_token(
            &language,
            mode,
            source.as_bytes(),
            pos,
            expected,
            (1, u32::try_from(source.len()).unwrap()),
        );
    }
    let (mode, pos) = after_prefix(&language, b"$ifx");
    assert_eq!(next_token(&language.lexer, mode, b"$ifx", pos), None);
    // Recovery asks about the grammar's word language, not the winning token
    // in the union lexer. The competing pattern must not erase that witness.
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        for source in [b"if".as_slice(), b"ifx"] {
            let word = tensor_engine::lexer::word_at(&language.lexer, source, 0).unwrap();
            assert_eq!(language.symbol_name(word.symbol), "identifier");
            assert_eq!((word.start, word.end), (0, u32::try_from(source.len()).unwrap()));
        }
        assert!(tensor_engine::lexer::word_at(&language.lexer, b"!", 0).is_none());
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn keyword_state_merging_preserves_the_words_non_keyword_rivals() {
    // CLI 0.25.10 keyword-juxtaposition-probe: the mixed operator overlaps
    // the word on "a" without itself being a keyword. Replacing it with "^"
    // permits the keyword import and makes "(2 end)" erroneous instead.
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t8\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0\tparen\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t3\n",
        "0.0.0\t(\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.1\texpression\t1\t6\t0\t1\t0\t6\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.1.0\tjuxtaposition\t1\t6\t0\t1\t0\t6\t-\tn\t-\t-\t-\t-\t2\n",
        "0.0.1.0.0\tinteger\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n",
        "0.0.1.0.1\tprimary\t3\t6\t0\t3\t0\t6\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.1.0.1.0\tidentifier\t3\t6\t0\t3\t0\t6\t-\tn\t-\t-\t-\t-\t0\n",
        "0.0.2\t)\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
    );
    for rival in [true, false] {
        let operator = if rival {
            json!({"type":"TOKEN", "content":choice(vec![string("^"), string("a")])})
        } else {
            string("^")
        };
        let language = compile(
            vec![
                (
                    "source",
                    choice(vec![
                        seq(vec![string("f"), symbol("type_head"), string("end")]),
                        seq(vec![string("p"), symbol("integer"), string("end")]),
                        symbol("paren"),
                        seq(vec![
                            string("z"),
                            symbol("expression"),
                            choice(vec![pattern("\\n"), pattern(";+"), json!({"type":"BLANK"})]),
                            string("end"),
                        ]),
                    ]),
                ),
                (
                    "expression",
                    choice(vec![
                        symbol("integer"),
                        symbol("primary"),
                        symbol("fraction"),
                        symbol("juxtaposition"),
                        symbol("binary"),
                    ]),
                ),
                (
                    "integer",
                    choice(vec![pattern("[0-9]+"), pattern("0x[0-9a-f]+")]),
                ),
                (
                    "fraction",
                    seq(vec![pattern("[0-9]+"), immediate(pattern("\\.[0-9]*"))]),
                ),
                (
                    "type_head",
                    json!({"type":"PREC", "value":-3,
                    "content":choice(vec![symbol("primary"), symbol("binary")])}),
                ),
                (
                    "primary",
                    choice(vec![symbol("identifier"), symbol("paren")]),
                ),
                (
                    "paren",
                    seq(vec![
                        string("("),
                        symbol("expression"),
                        choice(vec![string(")"), seq(vec![string(";"), string(")")])]),
                    ]),
                ),
                (
                    "binary",
                    json!({"type":"PREC_LEFT", "value":1,
                    "content":seq(vec![symbol("expression"), operator, symbol("expression")])}),
                ),
                (
                    "juxtaposition",
                    json!({"type":"PREC_LEFT", "value":0,
                    "content":seq(vec![
                        choice(vec![symbol("integer"), symbol("fraction")]), symbol("primary"),
                    ])}),
                ),
                ("identifier", symbol("_word")),
                ("_word", pattern("[a-z]+")),
            ],
            Some("_word"),
            vec![pattern("\\s")],
        );
        let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
        for language in [&language, &loaded] {
            let tree = tensor_engine::parse::parse(language, b"(2 end)\n");
            if rival {
                assert_eq!(tensor_engine::dump::dump2(&tree), expected);
                let invocation = tensor_engine::control::Invocation::unlimited();
                let controlled = tensor_engine::parse::parse_with_control(
                    language,
                    b"(2 end)\n",
                    &[],
                    None,
                    &invocation,
                )
                .unwrap();
                assert_eq!(tensor_engine::dump::dump2(&controlled), expected);
            } else {
                assert!(tree.root().has_error());
            }
            assert!(!tensor_engine::parse::parse(language, b"p 2 end")
                .root()
                .has_error());
        }
    }
}

#[test]
fn widened_word_recognition_does_not_reserve_unaccepted_keywords() {
    // CLI 0.25.10 lexes the second word of 'd a' as identifier in normal
    // mode, not keyword a: lexical reachability is not syntactic acceptance.
    let language = compile(
        vec![
            (
                "root",
                choice(vec![
                    seq(vec![string("a"), string("::"), string("!")]),
                    seq(vec![string("b"), string(":"), string(":"), string("!")]),
                    seq(vec![string("c"), symbol("identifier"), string("!")]),
                    seq(vec![string("d"), string(";")]),
                    seq(vec![
                        string("z"),
                        choice(vec![string("a"), symbol("foreign_identifier")]),
                    ]),
                ]),
            ),
            ("identifier", pattern("[a-z]+")),
            ("foreign_identifier", pattern("[a-z]+(?:[.][a-z]+)*")),
        ],
        Some("identifier"),
        vec![pattern(r"\s")],
    );
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        let (mode, pos) = after_prefix(language, b"d a");
        assert_token(language, mode, b"d a", pos, "identifier", (2, 3));
        let tree = tensor_engine::parse::parse(language, b"d a");
        assert!(
            tree.nodes().iter().any(|node| {
                node.start == 2
                    && node.end == 3
                    && language.symbol_name(node.symbol) == "identifier"
            }),
            "{}",
            tensor_engine::dump::dump2(&tree)
        );
    }
}

#[test]
fn keyword_extraction_requires_language_inclusion_not_a_word_like_prefix() {
    // Mutant: extract every token that merely overlaps the word language.
    // Oracle: prec(5,/if[a-m]*/) yields identifier on ifx, but /if|!/ takes if.
    for (key, expected, end) in [("if[a-m]*", "identifier", 4), ("if|!", "key", 3)] {
        let language = compile(
            vec![
                (
                    "source",
                    seq(vec![
                        string("%"),
                        choice(vec![symbol("key"), symbol("identifier")]),
                    ]),
                ),
                ("key", precedence(5, pattern(key))),
                ("identifier", pattern("[a-z]+")),
            ],
            Some("identifier"),
            vec![],
        );
        let (mode, pos) = after_prefix(&language, b"%ifx");
        assert_token(&language, mode, b"%ifx", pos, expected, (1, end));
    }
}

#[test]
fn keyword_candidate_shadowed_by_a_higher_ranked_candidate_is_plain() {
    // Mutants: extract every word-like pattern; or only finite ones. CLI
    // 0.25.10 `generate --log` (/tmp/ta-lx g6/g7): "exclude key because it
    // matches the same string as val"; alone, the infinite key is a keyword.
    for shadowed in [false, true] {
        let mut source = vec![
            seq(vec![string("#"), symbol("key")]),
            seq(vec![string("@"), symbol("identifier")]),
        ];
        if shadowed {
            source.push(string("val"));
        }
        let language = compile(
            vec![
                ("source", choice(source)),
                ("key", pattern("[a-z][a-z0-9]*")),
                ("identifier", pattern("[a-z$][a-z$0-9]*")),
            ],
            Some("identifier"),
            vec![],
        );
        let (mode, pos) = after_prefix(&language, b"#y$z");
        if shadowed {
            assert_token(&language, mode, b"#y$z", pos, "key", (1, 2));
        } else {
            assert_eq!(next_token(&language.lexer, mode, b"#y$z", pos), None);
        }
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn reserved_sets_replace_intersect_and_stop_at_named_rule_boundaries() {
    // True ABI15 CLI ta-w2d-reserved{,-shapes,-scope/global-first.dylib}.
    // Mutants: ignore RESERVED; union contextual+default; propagate through a
    // named rule; union shared-state restrictions; merge modes by actions alone;
    // reorder sets by the name `global`; or suppress valid keywords under none.
    let reserved = |context: &str, content: Value| json!({"type":"RESERVED", "context_name":context, "content":content});
    let mut input = json!({
        "name":"reserved_probe", "word":"identifier", "extras":[],
        "reserved":{"global":[string("if")], "none":[], "contextual":[string("while")]},
        "rules":{
            "source":choice(vec![
                seq(vec![string("@"), symbol("identifier")]),
                seq(vec![string("#"), reserved("none", symbol("identifier"))]),
                seq(vec![string("$"), reserved("contextual", symbol("identifier"))]),
                seq(vec![string("&"), reserved("none", choice(vec![string("if"), symbol("identifier")]))]),
                seq(vec![string("!"), string("while")]),
                seq(vec![string("^"), reserved("none", symbol("wrapped")), symbol("identifier")]),
                seq(vec![string("("), reserved("none", seq(vec![symbol("identifier"), string(";"), symbol("identifier")])), string(")")]),
                seq(vec![string("%"), symbol("identifier"), string("!")]),
                seq(vec![string("%"), reserved("none", symbol("identifier")), string("?")])]),
            "wrapped":seq(vec![symbol("identifier"), string(";"), symbol("identifier"), string(";")]),
            "identifier":pattern("[a-z]+")
        }
    });
    let language = compile_grammar_json(&input.to_string(), None).expect("reserved grammar");
    for (source, expected) in [
        ("@if", "if"),
        ("#if", "identifier"),
        ("$if", "identifier"),
        ("$while", "while"),
        ("&if", "if"),
        ("@while", "identifier"),
    ] {
        let (mode, pos) = after_prefix(&language, source.as_bytes());
        assert_token(
            &language,
            mode,
            source.as_bytes(),
            pos,
            expected,
            (1, u32::try_from(source.len()).unwrap()),
        );
    }
    for source in ["^x;x;x", "%if!", "%if?", "(if;if)"] {
        let tree = tensor_engine::parse::parse(&language, source.as_bytes());
        assert!(
            !tree.root().has_error(),
            "{source}: {}",
            tensor_engine::dump::dump2(&tree)
        );
    }
    // The wrapper's annotation does not change a named rule's word steps.
    for source in ["^if;x;x", "^x;x;if"] {
        assert!(tensor_engine::parse::parse(&language, source.as_bytes())
            .root()
            .has_error());
    }
    // Reservation is distributed before inline substitution, not into its body.
    input["inline"] = json!(["wrapped"]);
    let language = compile_grammar_json(&input.to_string(), None).expect("inline reserved");
    assert!(tensor_engine::parse::parse(&language, b"^if;if;x")
        .root()
        .has_error());
    // CLI 0.25.10: a repeated method contributes its contextual FIRST word to
    // its predecessor. A second caller expecting a bare word changes that
    // same body's reduction lookahead, even on the original input.
    let mut boundary = json!({
        "name":"reserved_reductions", "word":"identifier", "extras":[pattern("\\s+")],
        "reserved":{"global":[string("finally")], "properties":[]},
        "rules":{
            "source":choice(vec![seq(vec![string("["), json!({"type":"REPEAT", "content":symbol("method")}), string("]")]), string("finally")]),
            "method":seq(vec![reserved("properties", symbol("identifier")), symbol("body")]),
            "body":seq(vec![string("("), string(")"), string("{"), string("}")]),
            "identifier":pattern("[a-z]+")
        }
    });
    for mixed in [false, true] {
        if mixed {
            boundary["rules"]["source"]["members"]
                .as_array_mut()
                .unwrap()
                .push(seq(vec![string("#"), symbol("body"), symbol("identifier")]));
        }
        let scoped = compile_grammar_json(&boundary.to_string(), None).unwrap();
        let loaded = Language::from_bytes(&scoped.to_bytes()).unwrap();
        for language in [&scoped, &loaded] {
            for (source, clean) in [
                ("[finally(){}]", true),
                ("[foo(){}bar(){}]", true),
                ("[foo(){}finally(){}]", !mixed),
            ] {
                let tree = tensor_engine::parse::parse(language, source.as_bytes());
                assert_eq!(
                    !tree.root().has_error(),
                    clean,
                    "{source} mixed={mixed}: {}",
                    tensor_engine::dump::dump2(&tree)
                );
            }
        }
    }
    // CLI 0.25.10, solo-reserved-mode: widening the ':' mode can recognize
    // a word, but cannot import another state's reserved-word substitutions.
    let orphan = json!({
        "name":"reserved_mode", "word":"identifier", "extras":[pattern("\\s+")],
        "reserved":{"global":[string("a"), string("b"), string("return")]},
        "rules":{
            "source_file":json!({"type":"REPEAT", "content":choice(vec![
                seq(vec![string("a"), symbol("identifier"), string(":")]),
                seq(vec![string("b"), string("return"), string(";")])
            ])}),
            "identifier":pattern("[a-z]+")
        }
    });
    let orphan = compile_grammar_json(&orphan.to_string(), None).unwrap();
    let loaded = Language::from_bytes(&orphan.to_bytes()).unwrap();
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource_file\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t+\t1\n",
        "0.0\tERROR\t0\t11\t0\t0\t0\t11\t-\tn\t+\t-\t+\t+\t4\n",
        "0.0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.1\tidentifier\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n",
        "0.0.2\tidentifier\t4\t10\t0\t4\t0\t10\t-\tn\t-\t-\t-\t-\t0\n",
        "0.0.3\t;\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n",
    );
    for language in [&orphan, &loaded] {
        assert_eq!(
            tensor_engine::dump::dump2(&tensor_engine::parse::parse(language, b"a x return;")),
            expected
        );
    }
    // The first property is the default, irrespective of its spelling.
    input["reserved"] = json!({"none":[], "global":[string("if")], "contextual":[string("while")]});
    let language = compile_grammar_json(&input.to_string(), None).expect("first-set default");
    let (mode, pos) = after_prefix(&language, b"@if");
    assert_token(&language, mode, b"@if", pos, "identifier", (1, 3));
}
