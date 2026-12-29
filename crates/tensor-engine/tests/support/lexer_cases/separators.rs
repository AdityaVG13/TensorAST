use super::{after_prefix, assert_token, choice, compile, immediate, initial, lang_cache, pattern, precedence, seq, string, symbol};
use tensor_json::json;
use tensor_engine::{Language, language::SymbolRole, lexer::next_token};

#[test]
fn separator_prefixes_are_shared_only_between_compatible_modes() {
    for (rival, start) in [(" ?[0-9]+", 1), (" ?[a-z0-9]+", 2), (" +", 2), (" y", 2)] {
        let language = compile(
            vec![
                (
                    "root",
                    choice(vec![
                        seq(vec![string("@"), symbol("item"), string(";")]),
                        seq(vec![string("!"), symbol("other"), string(";")]),
                    ]),
                ),
                ("item", pattern("[a-z]+")),
                ("other", pattern(rival)),
            ],
            None,
            vec![pattern("\\s")],
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            for (source, begin) in [(b"@ x;", start), (b"@\tx;", 2)] {
                let (mode, pos) = after_prefix(image, source);
                assert_token(image, mode, source, pos, "item", (begin, 3));
            }
            let tree = tensor_engine::parse::parse(image, b"@ 3;");
            assert!(tree.root().has_error());
        }
    }
}

#[test]
fn separator_sharing_uses_the_full_caller_row_not_only_its_terminal_count() {
    for (nested, keyword_start, plain_start) in [(false, 1, 2), (true, 2, 1)] {
        let mut plain = vec![symbol("item"), symbol("short")];
        if nested {
            plain.push(symbol("long"));
        }
        let language = compile(
            vec![
                (
                    "root",
                    choice(vec![
                        seq(vec![string("@"), choice(vec![symbol("item"), string("key")]), string(";")]),
                        seq(vec![string("!"), symbol("amount"), string(";")]),
                        seq(vec![string(":"), choice(plain), string(";")]),
                        seq(vec![string("load"), string(";")]),
                        string("*"),
                    ]),
                ),
                ("item", pattern("[a-z]+")),
                ("amount", pattern(" ?[0-9]+|[*]x")),
                ("short", seq(vec![symbol("item"), string(")")])),
                ("long", seq(vec![symbol("short"), string(")")])),
            ],
            None,
            vec![pattern("\\s")],
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            for (source, start) in [(b"@ x;", keyword_start), (b": x;", plain_start)] {
                let tree = tensor_engine::parse::parse(image, source);
                assert!(!tree.root().has_error());
                let item = tree.root().child(1).unwrap();
                assert_eq!((item.kind(), item.start_byte(), item.end_byte()), ("item", start, 3));
            }
        }
    }
}

#[test]
fn a_separator_continuation_preserves_all_matches_on_the_accepted_byte() {
    for (priority, kind, end) in [(0, "space", 2), (1, "size", 3)] {
        let language = compile(
            vec![
                (
                    "root",
                    seq(vec![
                        string("$"),
                        choice(vec![symbol("space"), json!({"type":"BLANK"})]),
                        choice(vec![symbol("size"), symbol("unit")]),
                        string(";"),
                    ]),
                ),
                ("space", pattern(" +")),
                ("size", pattern("[0-9]+")),
                ("unit", precedence(priority, pattern("[0-9]+pt"))),
            ],
            None,
            vec![pattern("\\s")],
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            let (mode, pos) = after_prefix(image, b"$ 3;");
            assert_token(image, mode, b"$ 3;", pos, kind, (1, end));
            if priority == 1 {
                assert_token(image, mode, b"$ 3pt;", pos, "unit", (1, 5));
            }
        }
    }
}

#[test]
fn a_repeated_item_can_share_the_first_byte_of_a_longer_closer() {
    let language = compile(
        vec![
            (
                "root",
                seq(vec![
                    string("@"),
                    json!({"type":"REPEAT1", "content":symbol("unit")}),
                    string("!>"),
                ]),
            ),
            ("unit", pattern("[x! ]")),
        ],
        None,
        vec![pattern("\\s")],
    );
    for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
        let tree = tensor_engine::parse::parse(image, b"@x !>");
        assert!(!tree.root().has_error());
        let closer = tree.root().child(2).unwrap();
        assert_eq!(
            (closer.kind(), closer.start_byte(), closer.end_byte()),
            ("!>", 2, 5)
        );
    }
}

#[test]
fn a_completed_gap_blocks_a_rival_body_only_at_a_separator_boundary() {
    for (gap, extras, source, kind, end) in [
        (
            immediate(pattern(" +")),
            vec![pattern("\\s")],
            "=  b;",
            "gap",
            3,
        ),
        (pattern(" +"), vec![pattern("\\s")], "= b;", "gap", 2),
        (immediate(pattern(" +")), vec![], "= b;", "body", 3),
        (
            immediate(pattern(" +")),
            vec![pattern("\\s")],
            "=b c;",
            "body",
            4,
        ),
        (
            immediate(pattern(" +z")),
            vec![pattern("\\s")],
            "= b;",
            "body",
            3,
        ),
    ] {
        let language = compile(
            vec![
                (
                    "root",
                    seq(vec![
                        string("="),
                        choice(vec![symbol("gap"), json!({"type":"BLANK"})]),
                        symbol("body"),
                        string(";"),
                    ]),
                ),
                ("gap", gap),
                ("body", pattern("[^;]+")),
            ],
            None,
            extras,
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            let (mode, pos) = after_prefix(image, source.as_bytes());
            assert_token(image, mode, source.as_bytes(), pos, kind, (1, end));
            let tree = tensor_engine::parse::parse(image, source.as_bytes());
            assert!(!tree.root().has_error());
            if kind == "gap" {
                assert_eq!(tree.root().child(2).unwrap().start_byte(), end);
            }
        }
    }
}

#[test]
fn an_all_immediate_choice_has_no_restart_after_padding() {
    let language = compile(
        vec![
            ("root", choice(vec![symbol("one"), symbol("pair")])),
            ("one", immediate(string("x"))),
            ("pair", immediate(pattern("xy"))),
        ],
        None,
        vec![pattern("[x]")],
    );
    for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
        assert_token(image, initial(image), b"xy", 0, "pair", (0, 2));
    }
}

#[test]
fn a_named_token_spelled_as_an_extra_keeps_its_identity() {
    for (extra, visible) in [
        (pattern("x+"), true),
        (pattern("[x]+"), false),
        (immediate(pattern("x+")), false),
    ] {
        let language = compile(
            vec![
                ("root", seq(vec![string(":"), symbol("unit"), string("!")])),
                ("unit", pattern("x+")),
            ],
            None,
            vec![extra],
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            let tree = tensor_engine::parse::parse(image, b"x:xx!");
            assert!(!tree.root().has_error());
            assert_eq!(tree.root().child(0).unwrap().is_extra(), visible);
        }
    }
}

#[test]
fn tokens_and_separator_paths_compete_in_one_automaton() {
    // CLI --library /private/tmp/ta-w2d-separators/probe.dylib: leading spaces
    // belong to a token that can consume them, even with negative precedence.
    // Mutant: greedily skip extras before looking for a token (Lua/TOML residue).
    for (rule, source, span) in [
        (immediate(pattern("[^!]+")), "@  a!", (1, 4)),
        (pattern("[^!]+"), "@  a!", (1, 4)),
        (precedence(-1, pattern("[^!]+")), "@  a!", (1, 4)),
        (pattern(" "), "@  !", (1, 3)),
    ] {
        let language = compile(
            vec![
                (
                    "source",
                    seq(vec![string("@"), symbol("body"), string("!")]),
                ),
                ("body", rule),
            ],
            None,
            vec![pattern("\\s+")],
        );
        let (mode, pos) = after_prefix(&language, source.as_bytes());
        assert_token(&language, mode, source.as_bytes(), pos, "body", span);
    }
}

#[test]
fn an_accepted_separator_token_cannot_turn_into_a_different_token() {
    // CLI 0.25.10 token_origins: newline is both an extra and a public token.
    // Once accepted it must not be replaced by a comment reached only by
    // restarting the separator path. Ordinary longer token prefixes still win.
    let language = compile(
        vec![
            (
                "source",
                json!({"type":"REPEAT", "content":choice(vec![
                    symbol("newline"), symbol("comment"), symbol("word")
                ])}),
            ),
            ("newline", pattern("\\n")),
            ("comment", pattern("//[^\\n]*")),
            ("word", pattern("[a-z]+")),
        ],
        None,
        vec![pattern("\\s+")],
    );
    let source = b"\n//x\nword\n";
    for (pos, kind, end) in [
        (0, "newline", 1),
        (1, "comment", 4),
        (4, "newline", 5),
        (5, "word", 9),
        (9, "newline", 10),
    ] {
        assert_token(&language, initial(&language), source, pos, kind, (pos, end));
    }
    let tree = tensor_engine::parse::parse(&language, source);
    let children: Vec<_> = (0..tree.root().child_count())
        .map(|index| {
            let node = tree.root().child(index).expect("oracle child");
            (node.kind().to_owned(), node.start_byte(), node.end_byte())
        })
        .collect();
    assert_eq!(
        children,
        [
            ("newline".to_owned(), 0, 1),
            ("comment".to_owned(), 1, 4),
            ("newline".to_owned(), 4, 5),
            ("word".to_owned(), 5, 9),
            ("newline".to_owned(), 9, 10),
        ]
    );
    // Fresh CLI 0.25.10 origin_boundaries observations (2026-10-31): LF runs
    // may extend the same token; CR before LF is skipped, while CR and U+2028
    // inside a comment belong to that token. These are complete dumps, including
    // byte-based Points and every anonymous/extra/error flag.
    for (source, expected) in [
        (
            "\n\n//λ\nword\n",
            "TSDUMP/2\n\
0\tsource\t0\t12\t0\t0\t4\t0\t-\tn\t-\t-\t-\t-\t5\n\
0.0\tnewline\t0\t2\t0\t0\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tcomment\t2\t6\t2\t0\t2\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tnewline\t6\t7\t2\t4\t3\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.3\tword\t7\t11\t3\t0\t3\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.4\tnewline\t11\t12\t3\t4\t4\t0\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            "\r\n//λ\r\nword\r\n",
            "TSDUMP/2\n\
0\tsource\t1\t14\t0\t1\t3\t0\t-\tn\t-\t-\t-\t-\t5\n\
0.0\tnewline\t1\t2\t0\t1\t1\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tcomment\t2\t7\t1\t0\t1\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tnewline\t7\t8\t1\t5\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.3\tword\t8\t12\t2\t0\t2\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.4\tnewline\t13\t14\t2\t5\t3\t0\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            "//λ\u{2028}word\n",
            "TSDUMP/2\n\
0\tsource\t0\t12\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t2\n\
0.0\tcomment\t0\t11\t0\t0\t0\t11\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tnewline\t11\t12\t0\t11\t1\t0\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            "\n\r\n //λ\r\n\tword\n",
            "TSDUMP/2\n\
0\tsource\t0\t16\t0\t0\t4\t0\t-\tn\t-\t-\t-\t-\t6\n\
0.0\tnewline\t0\t1\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tnewline\t2\t3\t1\t1\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tcomment\t4\t9\t2\t1\t2\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.3\tnewline\t9\t10\t2\t6\t3\t0\t-\tn\t-\t-\t-\t-\t0\n\
0.4\tword\t11\t15\t3\t1\t3\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.5\tnewline\t15\t16\t3\t5\t4\t0\t-\tn\t-\t-\t-\t-\t0\n",
        ),
    ] {
        assert_eq!(
            tensor_engine::dump::dump2(&tensor_engine::parse::parse(&language, source.as_bytes())),
            expected,
            "source: {source:?}"
        );
    }
}

#[test]
fn frozen_go_newline_comment_boundaries_match_the_complete_tree() {
    let go = lang_cache::cached_repo_pair("go");
    let source = include_bytes!("../../../../../corpora/kernel-go-heldout-v1/gh_os_rawconn_test.go");
    assert_eq!(source.len(), 1173);
    let actual = tensor_engine::dump::dump2(&tensor_engine::parse::parse(&go.0, source));
    let expected = include_str!("../../../../../corpora/kernel-go-heldout-v1/gh_os_rawconn_test.ts2");
    // Keep the entire frozen observation, not just the previously suspect leaves.
    assert_eq!(actual, expected);
}

#[test]
fn optional_empty_text_cannot_preempt_a_delimiter_without_a_separator_path() {
    for (extras, count) in [
        (vec![], 2),
        (vec![symbol("pad")], 2),
        (vec![pattern(" ")], 3),
    ] {
        let language = compile(
            vec![
                (
                    "root",
                    seq(vec![
                        string("$"),
                        choice(vec![symbol("note"), json!({"type":"BLANK"})]),
                        string("!"),
                    ]),
                ),
                ("note", pattern("x*")),
                ("pad", pattern(" +")),
            ],
            None,
            extras,
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            for (src, expected) in [("$!", count), ("$xx!", 3)] {
                let tree = tensor_engine::parse::parse(image, src.as_bytes());
                assert!(!tree.root().has_error());
                assert_eq!(tree.root().child_count(), expected);
            }
        }
    }
}

#[test]
fn a_nullable_field_and_reusable_terminator_share_one_boundary() {
    let language = compile(
        vec![
            (
                "root",
                seq(vec![string("$"), symbol("value"), symbol("end")]),
            ),
            ("value", pattern("[^;]*")),
            ("end", pattern(";")),
        ],
        None,
        vec![symbol("end")],
    );
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for image in [&language, &loaded] {
        for text in [b"$a;", b"$ ;"] {
            let tree = tensor_engine::parse::parse(image, text);
            assert!(!tree.root().has_error());
            let value = tree.root().child(1).unwrap();
            assert_eq!(
                (value.kind(), value.start_byte(), value.end_byte()),
                ("value", 1, 2)
            );
        }
    }
}

#[test]
fn nullable_content_precedes_separators_and_end_of_input() {
    // CLI --library /private/tmp/ta-w2d-nullable/probe.dylib. Mutants: skip the
    // first newline into the next comment, drop content's leading space, or
    // return END before a required nullable token at EOF.
    let language = compile(
        vec![
            (
                "source",
                json!({"type":"REPEAT", "content":symbol("comment")}),
            ),
            (
                "comment",
                seq(vec![
                    string("--"),
                    json!({"type":"ALIAS", "value":"content", "named":true, "content":pattern("[^\\r\\n]*")}),
                ]),
            ),
        ],
        None,
        vec![pattern("\\s+")],
    );
    for source in ["--\n-- next\n", "--"] {
        let tree = tensor_engine::parse::parse(&language, source.as_bytes());
        let dump = tensor_engine::dump::dump2(&tree);
        assert!(!tree.root().has_error(), "{dump}");
        assert!(dump.contains("0.0.1\tcontent\t2\t2\t"), "{dump}");
        if source.len() > 2 {
            assert_eq!(tree.root().child_count(), 2, "{dump}");
            assert!(dump.contains("0.1.1\tcontent\t5\t10\t"), "{dump}");
        }
    }
}

#[test]
fn named_extras_restart_immediate_adjacency() {
    // CLI --library /private/tmp/ta-w2d-extra/probe.dylib: a named extra is a
    // token boundary, unlike an anonymous separator. Mutant: keep an extras-
    // consumed flag across named extra shifts and disable the following token.
    let language = compile(
        vec![
            (
                "source",
                seq(vec![
                    string("@"),
                    choice(vec![symbol("adjacent"), symbol("ordinary")]),
                ]),
            ),
            ("adjacent", immediate(string("y"))),
            ("ordinary", pattern("y")),
            ("comment", pattern("/\\*[^*]*\\*/")),
        ],
        None,
        vec![pattern("\\s+"), symbol("comment")],
    );
    for (source, expected) in [
        ("@/*c*/y", "adjacent"),
        ("@ /*c*/y", "adjacent"),
        ("@/*c*/ y", "ordinary"),
    ] {
        let tree = tensor_engine::parse::parse(&language, source.as_bytes());
        let dump = tensor_engine::dump::dump2(&tree);
        assert!(!tree.root().has_error(), "{dump}");
        assert_eq!(
            tree.root().child(2).expect("after comment").kind(),
            expected,
            "{dump}"
        );
    }
}

#[test]
fn immediate_tokens_are_disabled_only_when_a_separator_was_skipped() {
    // Mutants: immediate tokens consume leading whitespace; separator skipping
    // always disables immediate tokens, even at an adjacent token boundary;
    // nullable separators loop forever; END retains the pre-separator position.
    let language = compile(
        vec![
            (
                "source",
                seq(vec![
                    string(":"),
                    choice(vec![symbol("adjacent"), symbol("spaced")]),
                ]),
            ),
            ("adjacent", immediate(pattern("y"))),
            ("spaced", pattern("y")),
        ],
        None,
        vec![pattern("\\s*")],
    );
    let (mode, pos) = after_prefix(&language, b":y");
    assert_token(&language, mode, b":y", pos, "adjacent", (1, 2));
    assert_token(&language, mode, b": y", pos, "spaced", (2, 3));
    let end = next_token(&language.lexer, mode, b" \r\n", 0).expect("END after separators");
    assert_eq!((end.start, end.end), (3, 3));
    assert_eq!(
        language.symbol(end.symbol).map(|s| s.role),
        Some(SymbolRole::End)
    );

    let only_immediate = compile(
        vec![
            ("source", seq(vec![string(":"), symbol("adjacent")])),
            ("adjacent", immediate(pattern("y"))),
        ],
        None,
        vec![pattern("\\s+")],
    );
    let (mode, pos) = after_prefix(&only_immediate, b": y");
    assert_eq!(next_token(&only_immediate.lexer, mode, b": y", pos), None);

    // CLI 0.25.10: immediacy gates the separator edge, not lexical-mode
    // compatibility. A disjoint immediate token shares ordinary recognition
    // in both directions, but is still unavailable after whitespace.
    let shared = compile(
        vec![
            (
                "source",
                choice(vec![
                    seq(vec![string("$"), symbol("payload")]),
                    seq(vec![string("let"), string(";")]),
                ]),
            ),
            ("payload", immediate(string("+"))),
        ],
        None,
        vec![pattern(r"\s")],
    );
    let loaded = Language::from_bytes(&shared.to_bytes()).unwrap();
    for language in [&shared, &loaded] {
        let (mode, pos) = after_prefix(language, b"$ let;");
        assert_token(language, mode, b"$ let;", pos, "let", (2, 5));
        assert_token(language, mode, b"$+", pos, "payload", (1, 2));
        assert_eq!(next_token(&language.lexer, mode, b"$ +", pos), None);
        assert_token(language, initial(language), b"+", 0, "payload", (0, 1));
        assert_eq!(
            next_token(&language.lexer, initial(language), b" +", 0),
            None
        );
    }
}

#[test]
fn invocation_bounds_lexing_and_separator_rescans_without_shortening_tokens() {
    use tensor_engine::control::{Invocation, Phase, RefusalKind};
    use tensor_engine::lexer::{next_token_with_control, separator_end_with_control};
    let language = compile(
        vec![("source", pattern("[a-z]+"))],
        None,
        vec![pattern(" +")],
    );
    let mode = initial(&language);
    let source = vec![b'a'; 8192];
    let mut poll = |p: &tensor_engine::control::Progress| p.phase != Phase::Lex || p.byte < 512;
    let stopped = Invocation::unlimited().with_progress(&mut poll);
    assert_eq!(
        next_token_with_control(&language.lexer, mode, &source, 0, Some(&stopped)),
        None
    );
    let refusal = stopped.failure().unwrap();
    assert_eq!(refusal.kind, RefusalKind::Callback);
    assert!((512..=768).contains(&refusal.byte));
    let zero = Invocation::new(0);
    assert_eq!(
        next_token_with_control(&language.lexer, mode, &source, 0, Some(&zero)),
        None
    );
    assert_eq!(zero.failure().unwrap().kind, RefusalKind::Fuel);
    assert_eq!(
        next_token_with_control(&language.lexer, mode, b"a", 0, Some(&stopped)),
        None
    );
    let fresh = Invocation::unlimited();
    assert_eq!(
        next_token_with_control(&language.lexer, mode, &source, 0, Some(&fresh)),
        next_token(&language.lexer, mode, &source, 0)
    );
    assert_eq!(
        next_token_with_control(&language.lexer, mode, &source, 0, Some(&fresh))
            .unwrap()
            .end,
        8192
    );
    let spaces = vec![b' '; 8192];
    let fuel = Invocation::new(512);
    assert_eq!(
        separator_end_with_control(&language.lexer, &spaces, 0, Some(&fuel)),
        0
    );
    assert_eq!(fuel.failure().unwrap().phase, Phase::Lex);
    assert_eq!(
        separator_end_with_control(&language.lexer, &spaces, 0, Some(&fresh)),
        8192
    );
}

#[test]
fn incomplete_separator_prefix_preserves_longer_ordinary_token() {
    let language = compile(
        vec![("root", choice(vec![string("x"), string("xy")]))],
        None,
        vec![pattern("xz")],
    );
    for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
        assert_token(image, initial(image), b"xy", 0, "xy", (0, 2));
        let tree = tensor_engine::parse::parse(image, b"xy");
        assert!(!tree.root().has_error());
        let child = tree.root().child(0).unwrap();
        assert_eq!((child.kind(), child.start_byte(), child.end_byte()), ("xy", 0, 2));

        let short = tensor_engine::parse::parse(image, b"x");
        assert!(!short.root().has_error());
        let short_child = short.root().child(0).unwrap();
        assert_eq!(
            (short_child.kind(), short_child.start_byte(), short_child.end_byte()),
            ("x", 0, 1)
        );

        // A recognized token beats a skip-only separator continuation ('z').
        assert_token(image, initial(image), b"xz", 0, "x", (0, 1));
    }

    // Negative control: when the separator itself completes on 'x', it forms a
    // real boundary and stops the lower-precedence continuation to "xy".
    let completed = compile(
        vec![("root", choice(vec![string("x"), string("xy")]))],
        None,
        vec![pattern("x")],
    );
    for image in [&completed, &Language::from_bytes(&completed.to_bytes()).unwrap()] {
        assert_token(image, initial(image), b"xy", 0, "x", (0, 1));
    }
}

#[test]
fn token_wrapped_extra_matches_its_declared_literal_token() {
    for (extra, expected_kind, expected_extra) in [
        (json!({"type": "TOKEN", "content": string("x")}), "x", true),
        (immediate(string("x")), ":", false),
    ] {
        let language = compile(
            vec![("root", seq(vec![string(":"), string("x"), string("!")]))],
            None,
            vec![extra],
        );
        for image in [&language, &Language::from_bytes(&language.to_bytes()).unwrap()] {
            let tree = tensor_engine::parse::parse(image, b"x:x!");
            assert!(!tree.root().has_error());
            let first = tree.root().child(0).unwrap();
            assert_eq!((first.kind(), first.is_extra()), (expected_kind, expected_extra));
        }
    }
}
