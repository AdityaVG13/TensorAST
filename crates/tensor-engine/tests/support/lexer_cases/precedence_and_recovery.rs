use super::{
    after_prefix, assert_token, choice, compile, immediate, initial, pattern, precedence, seq,
    string, symbol,
};
use tensor_json::{Value, json};
use tensor_engine::{Language, lexer::next_token};

#[test]
fn nested_token_wrappers_consume_bytes_without_exporting_anonymous_literals() {
    let token = |content: Value| json!({"type":"TOKEN", "content":content});
    let annotated_inner = json!({
        "type":"ALIAS","named":true,"value":"name","content":{
            "type":"FIELD","name":"edge","content":{
                "type":"PREC_DYNAMIC","value":4,"content":token(string("!"))
            }
        }
    });
    for (wrapped, expected) in [
        (token(token(string("!"))), 1),
        (token(immediate(string("!"))), 1),
        (immediate(token(string("!"))), 1),
        (immediate(immediate(string("!"))), 1),
        (token(token(immediate(string("!")))), 1),
        // Tree-sitter 0.25.10 also hides the inner token when metadata
        // sits between the wrappers, but not with metadata and only one wrapper.
        (precedence(1, token(string("!"))), 1),
        (token(annotated_inner), 1),
        (precedence(1, string("!")), 2),
    ] {
        let grammar = choice(vec![
            seq(vec![string("a"), string("!")]),
            seq(vec![string("b"), wrapped]),
        ]);
        let compiled = compile(vec![("root", grammar)], None, vec![pattern(" +")]);
        let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
        for language in [&compiled, &loaded] {
            for (source, children) in [("a!", 2), ("b!", expected)] {
                let tree = tensor_engine::parse::parse(language, source.as_bytes());
                let root = tree.root();
                assert!(!root.has_error(), "{source:?}");
                assert_eq!(root.end_byte(), 2);
                assert_eq!(root.child_count(), children, "{source:?}");
            }
        }
    }
}

#[test]
fn a_keyword_context_keeps_its_own_word_before_recovery() {
    for (word, expected) in [(None, "path"), (Some("id"), "id")] {
        let statement = choice(vec![
            seq(vec![string("take"), symbol("id"), string(";")]),
            seq(vec![string("put"), symbol("path"), string(";")]),
        ]);
        let language = compile(
            vec![
                ("root", json!({"type":"REPEAT", "content":statement})),
                ("id", pattern("[a-z]+")),
                ("path", precedence(1, pattern("[a-z][a-z./]*"))),
            ],
            word,
            vec![pattern("\\s")],
        );
        let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
        for lang in [&language, &loaded] {
            let tree = tensor_engine::parse::parse(lang, b"take a; x");
            let error = tree.root().child(3).unwrap();
            assert!(error.is_error());
            assert_eq!((error.start_byte(), error.end_byte()), (8, 9));
            assert_eq!(error.child(0).unwrap().kind(), expected);
        }
    }
}

#[test]
fn recovery_preserves_the_winner_at_a_shared_token_boundary() {
    let repeat = |content: Value| json!({"type":"REPEAT", "content":content});
    for (run, rival, rival_first, end) in [
        (pattern("~+"), pattern("[~!]"), false, 4),
        (pattern("~+"), pattern("[~!]"), true, 6),
        (pattern("~+"), string("~"), false, 6),
        (precedence(1, pattern("~+")), string("~"), true, 4),
        (pattern("~~+"), pattern("~"), false, 6),
    ] {
        let mut rules = vec![
            ("root", repeat(symbol("_item"))),
            (
                "_item",
                choice(vec![run, symbol("group"), symbol("id"), symbol("box")]),
            ),
            (
                "group",
                seq(vec![string("("), repeat(symbol("_item")), string(")")]),
            ),
            ("id", pattern("[a-z]+")),
            ("box", seq(vec![string("<"), repeat(rival), string(">")])),
        ];
        if rival_first {
            rules[1..].rotate_right(1);
        }
        let compiled = compile(rules, None, vec![]);
        let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
        for language in [&compiled, &loaded] {
            let tree = tensor_engine::parse::parse(language, b"(a))~~(b)");
            let error = tree.root().child(1).unwrap();
            assert_eq!(
                (error.kind(), error.start_byte(), error.end_byte()),
                ("ERROR", 3, end)
            );
            assert_eq!(tree.root().child(2).unwrap().start_byte(), 6);
        }
    }
}

#[test]
fn lexical_precedence_outranks_length_but_equal_precedence_uses_longest_match() {
    // Mutants: first accepting state wins; or longest match outranks precedence.
    for (priority, expected, end) in [(0, "long", 2), (2, "short", 1)] {
        let language = compile(
            vec![
                (
                    "source",
                    choice(vec![
                        seq(vec![symbol("short"), string("b")]),
                        symbol("long"),
                    ]),
                ),
                ("short", precedence(priority, pattern("a"))),
                ("long", pattern("ab")),
            ],
            None,
            vec![],
        );
        assert_token(&language, initial(&language), b"ab", 0, expected, (0, end));
    }
}

#[test]
fn lexical_precedence_is_outermost_and_does_not_leak_from_combinator_members() {
    // Mutants: propagate a branch-local PREC to token acceptance, or choose
    // the innermost nested lexical PREC rather than the outermost root one.
    let annotated =
        |value: i32, content: Value| json!({"type":"PREC", "value":value, "content":content});
    let cases = [
        (
            seq(vec![annotated(2, string("a")), string("b")]),
            1,
            "baseline",
        ),
        (
            seq(vec![string("a"), annotated(2, string("b"))]),
            1,
            "baseline",
        ),
        (
            choice(vec![annotated(2, string("ab")), string("cd")]),
            1,
            "baseline",
        ),
        (
            annotated(5, seq(vec![annotated(1, string("a")), string("b")])),
            3,
            "candidate",
        ),
        (annotated(5, annotated(1, pattern("ab"))), 3, "candidate"),
    ];
    for (content, baseline, expected) in cases {
        let language = compile(
            vec![
                (
                    "source",
                    choice(vec![symbol("candidate"), symbol("baseline")]),
                ),
                ("candidate", json!({"type":"TOKEN", "content":content})),
                ("baseline", precedence(baseline, pattern("ab|cd"))),
            ],
            None,
            vec![],
        );
        assert_token(&language, initial(&language), b"ab", 0, expected, (0, 2));
        assert_token(&language, initial(&language), b"cd", 0, "baseline", (0, 2));
    }
}

#[test]
fn sharing_a_matcher_does_not_move_a_distinct_declaration_ahead_of_its_rival() {
    let name = pattern("[a-z0-9]+");
    let token = |content: Value| json!({"type":"TOKEN", "content":content});
    for (early, later, expected) in [
        (name.clone(), token(name.clone()), "name"),
        (token(name.clone()), token(token(name.clone())), "amount"),
        (token(token(name.clone())), token(name.clone()), "amount"),
        (
            token(token(name.clone())),
            token(token(name.clone())),
            "name",
        ),
        (name.clone(), precedence(0, name), "amount"),
    ] {
        let language = compile(
            vec![
                (
                    "root",
                    choice(vec![
                        seq(vec![string("@"), early]),
                        symbol("amount"),
                        symbol("name"),
                    ]),
                ),
                ("amount", pattern("[0-9]+")),
                ("name", later),
            ],
            None,
            vec![],
        );
        let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
        for image in [&language, &loaded] {
            for (text, kind) in [("5", expected), ("4b", "name"), ("@5", "@")] {
                let tree = tensor_engine::parse::parse(image, text.as_bytes());
                assert!(!tree.root().has_error());
                assert_eq!(tree.root().child(0).unwrap().kind(), kind, "{text:?}");
            }
        }
    }
}

#[test]
fn ordinary_ties_use_string_specificity_then_earlier_rule_order() {
    // Mutants: pattern beats an equal-length string; or later token wins ties.
    let language = compile(
        vec![
            ("source", choice(vec![symbol("identifier"), string("if")])),
            ("identifier", pattern("[a-z]+")),
        ],
        None,
        vec![],
    );
    assert_token(&language, initial(&language), b"if", 0, "if", (0, 2));
    let language = compile(
        vec![
            ("source", choice(vec![symbol("first"), symbol("second")])),
            ("first", pattern("[a-z]")),
            ("second", pattern("[m-z]")),
        ],
        None,
        vec![],
    );
    assert_token(&language, initial(&language), b"z", 0, "first", (0, 1));
}

#[test]
fn recovery_lexing_excludes_immediate_only_content() {
    // CLI ta-w2c-immediate: on a?bc the oracle skips only '?', not a greedy
    // string-content chunk spanning ?bc. Mutant: put IMMEDIATE_TOKEN in recovery.
    let language = compile(
        vec![
            (
                "source",
                choice(vec![
                    seq(vec![string("a"), string("b"), string("c")]),
                    seq(vec![string("["), symbol("chunk"), string("]")]),
                ]),
            ),
            ("chunk", immediate(pattern("[^\\]]+"))),
        ],
        None,
        vec![pattern("\\s+")],
    );
    let mode = language.lexer.error_mode;
    assert_eq!(next_token(&language.lexer, mode, b"?bc", 0), None);
    assert_token(&language, mode, b"bc", 0, "b", (0, 1));
    assert_eq!(
        tensor_engine::lexer::separator_end(&language.lexer, b"  ?bc", 0),
        2
    );
    // An immediate escape still establishes a boundary for another token.
    // CLI 0.25.10 error-mode observations after an unrecognized '%': adding
    // the escape+word context excludes 'other', but leaves its own mode intact.
    for (with_boundary, with_noise, with_comment) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (true, true, true),
    ] {
        let language = boundary_language(with_boundary, with_noise, with_comment);
        let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
        for language in [&language, &loaded] {
            assert_token(
                language,
                language.lexer.error_mode,
                b"abc",
                0,
                if with_boundary { "word" } else { "other" },
                (0, 3),
            );
            let source = br"!abc\_def";
            let (mode, pos) = after_prefix(language, source);
            assert_token(language, mode, source, pos, "other", (1, 9));
            if with_comment {
                assert!(!tensor_engine::parse::parse(language, br"/* */!abc\_def")
                    .root()
                    .has_error());
            }
        }
    }
}

fn boundary_language(with_boundary: bool, with_noise: bool, with_comment: bool) -> Language {
    let mut branches = vec![
        seq(vec![string("!"), symbol("other")]),
        seq(vec![string("?"), symbol("word")]),
        seq(vec![string("if"), string(";")]),
    ];
    if with_boundary {
        branches.push(seq(vec![string("~"), symbol("escape"), symbol("word")]));
    }
    if with_noise {
        branches.push(seq(vec![string("#"), symbol("noise"), string("_")]));
    }
    let mut rules = vec![
        ("source", choice(branches)),
        ("other", pattern(r"([a-z]|\\_)+")),
        ("word", pattern("[a-z$]+")),
    ];
    if with_boundary {
        rules.push(("escape", immediate(string(r"\_"))));
    }
    // A separator-consuming contextual token cannot invalidate that boundary.
    if with_noise {
        rules.push(("noise", pattern(".")));
    }
    let mut extras = vec![pattern(r"\s")];
    if with_comment {
        // Completing a multi-token extra performs a common return action;
        // its broad lookahead set is not a competing-token context.
        rules.push(("comment", seq(vec![string("/*"), string("*/")])));
        extras.push(symbol("comment"));
    }
    compile(rules, Some("word"), extras)
}

#[test]
fn recovery_excludes_invisible_regex_but_keeps_literal_punctuation() {
    // CLI v0.25.10 w3c_lex: a?bc skips only '?' despite a non-immediate
    // invisible chunk regexp matching ?bc; a[]bc retains both bracket leaves.
    // Mutant: include every non-immediate regex => it greedily swallows ?bc.
    let language = compile(
        vec![
            (
                "source",
                choice(vec![
                    seq(vec![string("a"), string("b"), string("c")]),
                    seq(vec![string("["), symbol("_chunk"), string("]")]),
                ]),
            ),
            ("_chunk", choice(vec![pattern("[^\\]]+"), string("x")])),
        ],
        None,
        vec![pattern("\\s")],
    );
    let mode = language.lexer.error_mode;
    assert_eq!(next_token(&language.lexer, mode, b"?bc", 0), None);
    assert_token(&language, mode, b"bc", 0, "b", (0, 1));
    assert_token(&language, mode, b"]", 0, "]", (0, 1));
    assert_token(&language, mode, b"x", 0, "x", (0, 1));
}

#[test]
fn context_filters_before_length_modes_are_deduplicated_and_recovery_sees_all_tokens() {
    // Mutants: lex globally before checking context; allocate a mode per LR
    // state instead of per token set; admit every token in recovery. The
    // error mode drops `long`, which swallows `short` plus its follower `b`:
    // CLI 0.25.10 on this grammar skips `\x01 ab` as ERROR, short, b.
    let language = compile(
        vec![
            (
                "source",
                choice(vec![
                    seq(vec![string("@"), symbol("short"), string("b")]),
                    seq(vec![string("%"), symbol("short"), string("c")]),
                    seq(vec![string("#"), symbol("long")]),
                ]),
            ),
            ("short", pattern("a")),
            ("long", pattern("ab")),
        ],
        None,
        vec![],
    );
    let (short_mode, pos) = after_prefix(&language, b"@ab");
    let (same_set, _) = after_prefix(&language, b"%ac");
    let (long_mode, _) = after_prefix(&language, b"#ab");
    assert_eq!(short_mode, same_set);
    assert_token(&language, short_mode, b"@ab", pos, "short", (1, 2));
    assert_token(&language, long_mode, b"#ab", pos, "long", (1, 3));
    assert_token(
        &language,
        language.lexer.error_mode,
        b"ab",
        0,
        "short",
        (0, 1),
    );
    // CLI 0.25.10, independently authored nullable-boundary-probe: after
    // '^ ', '#*|:' cannot establish a boundary that splits '::', whereas
    // '#+|:' can. Nullability excludes the entire token from recovery, not
    // just its empty accepts. Ordinary modes still recognize both forms.
    for (pattern_text, expected, end) in [("#*|:", "::", 4), ("#+|:", ":", 3)] {
        let language = compile(
            vec![
                (
                    "source",
                    choice(vec![
                        seq(vec![string("@"), symbol("unit"), string(":"), symbol("id")]),
                        seq(vec![string("!"), string("::"), symbol("id")]),
                    ]),
                ),
                ("unit", pattern(pattern_text)),
                ("id", pattern("[a-z]+")),
            ],
            None,
            vec![pattern(r"\s")],
        );
        let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
        for language in [&language, &loaded] {
            assert_token(
                language,
                language.lexer.error_mode,
                b"^ ::a",
                1,
                expected,
                (2, end),
            );
            let (mode, pos) = after_prefix(language, b"@#:a");
            assert_token(language, mode, b"@#:a", pos, "unit", (1, 2));
            assert!(!tensor_engine::parse::parse(language, b"@#:a")
                .root()
                .has_error());
        }
    }
}
