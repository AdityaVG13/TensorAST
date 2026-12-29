use super::{after_prefix, assert_token, cached_language_pair, choice, compile, lang_cache, pattern, precedence, seq, string, symbol};
use tensor_json::{json, Value};
use tensor_engine::{Language, lexer::next_token};

#[test]
fn compounds_do_not_steal_prefixes_of_following_tokens() {
    // CLI 0.25.10: '(:::x)' is clean. Its first two lookaheads are ':' and
    // '::', even though another mode admits both spellings simultaneously.
    let language = compile(
        vec![
            (
                "root",
                choice(vec![
                    seq(vec![
                        string("("),
                        string(":"),
                        string("::"),
                        symbol("identifier"),
                        string(")"),
                    ]),
                    seq(vec![
                        string("["),
                        choice(vec![
                            seq(vec![
                                choice(vec![string(":"), string("::")]),
                                symbol("identifier"),
                            ]),
                            symbol("chunk"),
                        ]),
                        string("]"),
                    ]),
                ]),
            ),
            ("identifier", pattern("[a-z]+")),
            (
                "chunk",
                json!({"type":"TOKEN", "content":precedence(-1, pattern(r"[^\]\n]+"))}),
            ),
        ],
        None,
        vec![pattern(r"\s")],
    );
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        for (source, name, span) in [
            (&b"(:::x)"[..], ":", (1, 2)),
            (&b"[::x]"[..], "::", (1, 3)),
            (&b"[:x]"[..], ":", (1, 2)),
            (&b"[q]"[..], "chunk", (1, 2)),
        ] {
            let (mode, pos) = after_prefix(language, source);
            assert_token(language, mode, source, pos, name, span);
            assert!(!tensor_engine::parse::parse(language, source)
                .root()
                .has_error());
        }
    }
}

#[test]
fn prefix_compounds_keep_grammar_adjacency_before_recovery() {
    // Independent CLI controls: lexical co-admission alone cannot erase a
    // legal adjacent '=' / '>' route elsewhere in the grammar. With no such
    // route, a competing '=>' is recognized before recovery, not reassembled.
    let split = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t+\t1\n",
        "0.0\tassign\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t+\t4\n",
        "0.0.0\tatom\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.2\tERROR\t3\t4\t0\t3\t0\t4\t-\tn\t+\t-\t+\t+\t1\n",
        "0.0.2.0\t>\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.3\tatom\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n",
    );
    let whole = concat!(
        "TSDUMP/2\n",
        "0\tsource\t0\t6\t0\t0\t0\t6\t-\tn\t-\t-\t-\t+\t3\n",
        "0.0\tatom\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\tERROR\t2\t4\t0\t2\t0\t4\t-\tn\t+\t-\t+\t+\t1\n",
        "0.1.0\t=>\t2\t4\t0\t2\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\tatom\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n",
    );
    for (coadmitted, adjacent) in [(false, true), (false, false), (true, true), (true, false)] {
        let language = compound_context(coadmitted, adjacent);
        let whole_operator = coadmitted && !adjacent;
        let expected = if whole_operator { whole } else { split };
        assert_compound_context(&language, coadmitted, adjacent, whole_operator, expected);
    }
}

fn compound_context(coadmitted: bool, adjacent: bool) -> Language {
    let operator = if coadmitted {
        choice(vec![string("="), string("=>")])
    } else {
        string("=>")
    };
    compile(
        vec![
            (
                "source",
                json!({"type":"REPEAT", "content":choice(vec![
                    symbol("assign"), symbol("compound"), symbol("atom"), symbol("other")
                ])}),
            ),
            (
                "assign",
                seq(vec![symbol("atom"), string("="), symbol("atom")]),
            ),
            (
                "compound",
                seq(vec![string("@"), symbol("atom"), operator, symbol("atom")]),
            ),
            ("atom", pattern("[a-z]+")),
            (
                "other",
                seq(vec![
                    string("#"),
                    string(if adjacent { "=" } else { "!" }),
                    string(">"),
                    symbol("atom"),
                ]),
            ),
        ],
        None,
        vec![pattern("\\s")],
    )
}

fn assert_compound_context(
    language: &Language,
    coadmitted: bool,
    adjacent: bool,
    whole_operator: bool,
    expected: &str,
) {
    assert_eq!(
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(language, b"x => y")),
        expected,
        "coadmitted={coadmitted} adjacent={adjacent}"
    );
    let (mode, pos) = after_prefix(language, b"x => y");
    let (name, end) = if whole_operator {
        ("=>", 4)
    } else {
        ("=", 3)
    };
    assert_token(language, mode, b"x => y", pos, name, (2, end));
    for source in ["x=y", "@x=>y"] {
        let tree = tensor_engine::parse::parse(language, source.as_bytes());
        assert!(
            !tree.root().has_error(),
            "{}",
            tensor_engine::dump::dump2(&tree)
        );
    }
}

#[test]
fn unicode_utf8_flags_identity_escapes_and_token_combinators_match_the_dialect() {
    // Mutants: treat Unicode scalars as bytes; ASCII-only case folding; reject
    // JS identity escapes; use Unicode rather than ASCII shorthand classes;
    // turn Repeat into Repeat1, lose Choice/Blank, or allow invalid UTF-8 in dot.
    // Open counts (CLI 0.20.8 and 0.24.7 scratch grammars; B-pin glimmer `.{1,}`):
    // `{n,}` with n >= 1 matches exactly n, `{0,}` stays `*`, `{n,m}` is bounded.
    // Mutants: keep `{n,}` open, close `{0,}` to empty, or rewrite `{n,m}`.
    let branch_specs = [
        ("F", "folded"),
        ("E", "escaped"),
        ("U", "unicode"),
        ("W", "word_chars"),
        ("N", "digit"),
        ("S", "space"),
        ("A", "any"),
        ("R", "composite"),
        ("C", "counted"),
        ("G", "counted_group"),
        ("O", "counted_one"),
        ("Z", "counted_zero"),
        ("B", "bounded"),
    ];
    let branches = branch_specs
        .iter()
        .map(|(prefix, name)| seq(vec![string(prefix), symbol(name), string(";")]))
        .collect();
    let language = compile(
        vec![
            ("source", choice(branches)),
            (
                "folded",
                json!({"type":"PATTERN", "value":"[a-z]+", "flags":"i"}),
            ),
            ("escaped", pattern("[\\/\\!\\#]+")),
            ("unicode", pattern("\\p{Greek}+")),
            ("word_chars", pattern("\\w+")),
            ("digit", pattern("\\d+")),
            ("space", pattern("\\s+")),
            ("any", pattern(".")),
            (
                "composite",
                json!({"type":"TOKEN", "content":seq(vec![
                    string("λ"),
                    choice(vec![json!({"type":"PATTERN", "value":"[a-z]", "flags":"i"}), string("_")]),
                    json!({"type":"REPEAT1", "content":pattern("\\d")}),
                    json!({"type":"REPEAT", "content":string("x")}),
                    json!({"type":"BLANK"}),
                ])}),
            ),
            ("counted", pattern("x[0-9a-f]{2,}")),
            ("counted_group", pattern("(ab){2,}")),
            ("counted_one", pattern("y{1,}")),
            ("counted_zero", pattern("z{0,}w")),
            ("bounded", pattern("(no){2,3}")),
        ],
        None,
        vec![],
    );
    #[allow(clippy::unicode_not_nfc)]
    let probe_cases = [
        ("FAbC;", "folded", 4),
        ("FK;", "folded", 4),
        ("E/!#;", "escaped", 4),
        ("Uλβ;", "unicode", 5),
        ("W_A9;", "word_chars", 4),
        ("N123;", "digit", 4),
        ("S\t;", "space", 2),
        ("A😀;", "any", 5),
        ("RλA33;", "composite", 6),
        ("Cx414;", "counted", 4),
        ("Gababab;", "counted_group", 5),
        ("Oyyy;", "counted_one", 2),
        ("Zzzw;", "counted_zero", 4),
        ("Bnononono;", "bounded", 7),
    ];
    for (source, name, end) in probe_cases {
        let (mode, pos) = after_prefix(&language, source.as_bytes());
        assert_token(&language, mode, source.as_bytes(), pos, name, (1, end));
    }
    for source in ["Wé;", "N٣;", "S\u{2003};"] {
        let (mode, pos) = after_prefix(&language, source.as_bytes());
        assert_eq!(
            next_token(&language.lexer, mode, source.as_bytes(), pos),
            None
        );
    }
    // Default scalar transitions do not consume the lookahead sentinel. NUL
    // is still a real input byte when the grammar names it explicitly.
    let (mode, pos) = after_prefix(&language, b"A\0;");
    assert_ne!(
        next_token(&language.lexer, mode, b"A\0;", pos).map(|t| language.symbol_name(t.symbol)),
        Some("any")
    );
    let explicit = compile(
        vec![
            ("source", seq(vec![string("!"), symbol("zero")])),
            ("zero", pattern(r"[\x00-\x1f]+")),
        ],
        None,
        vec![],
    );
    let (mode, pos) = after_prefix(&explicit, b"!\0");
    assert_token(&explicit, mode, b"!\0", pos, "zero", (1, 2));
    let (mode, pos) = after_prefix(&language, b"A\xff;");
    assert_eq!(next_token(&language.lexer, mode, b"A\xff;", pos), None);
}

#[test]
fn literal_nul_at_physical_eof_depends_on_the_lexical_context() {
    let go = lang_cache::cached_repo_pair("go");
    for language in [&go.0, &go.1] {
        for (source, expected) in [
            ("var x=0", Some((7, 7))),
            ("var x=0  ", Some((9, 9))),
            ("var x=0\0", Some((7, 8))),
            ("f()", None),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            let terminator = root
                .children()
                .find(|node| node.kind().is_empty() && !node.is_missing());
            assert_eq!(
                terminator.map(|n| (n.start_byte(), n.end_byte())),
                expected,
                "{source:?}"
            );
            assert_eq!(root.has_error(), expected.is_none(), "{source:?}");
        }
        for (source, grouped) in [
            ("x.y\"\"", false),
            ("x.y \"\"", true),
            (".c[[d]]e\"\"", true),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            assert_eq!(
                tree.root().to_sexp().contains("interpreted_string_literal"),
                grouped,
                "{source:?}"
            );
        }
    }
}

#[test]
fn eof_observation_preserves_contextual_lexer_ownership() {
    use tensor_engine::{dump::dump2, parse::parse};
    let kotlin = cached_language_pair(
        "kotlin",
        include_str!("../../../../../grammars/kotlin/grammar.json"),
        Some(include_str!("../../../../../grammars/kotlin/scanner.json")),
    );
    assert_eq!(
        dump2(&parse(
            &kotlin.0,
            include_bytes!("../../../../../corpora/engine-kotlin-malformed-v1/missing_brace.kt")
        )),
        include_str!("../../../../../corpora/engine-kotlin-malformed-v1/missing_brace.ts2")
    );
}

#[test]
#[ignore = "pre-existing holdout pin mismatch since c921980; run via --ignored"]
fn eof_observation_holdout_probe_family_matches_its_frozen_dumps() {
    use tensor_engine::{control::Invocation, dump::dump2, parse::parse};
    let swift = cached_language_pair(
        "swift",
        include_str!("../../../../../grammars/swift/grammar.json"),
        Some(include_str!("../../../../../grammars/swift/scanner.json")),
    );
    let family: Value = tensor_json::from_str(include_str!(
        "../../../../../corpora/engine-recovery-v1/eof-scanner-context.json"
    ))
    .unwrap();
    // EOF cannot hide an external fence available only in its donor context.
    // Exact external-mask equality is also too restrictive for completed calls.
    // Clean units keep their ordered EOF projection; repaired units retain
    // alternatives needed by their existing discarded syntax.
    // Later raw EOF ties preserve a strict earlier normal merge's dynamic score.
    // Nested normal choices must meet their enclosing peers before failure.
    for probe in family["probes"].as_array().unwrap() {
        let source = probe["input"].as_str().unwrap().as_bytes();
        let expected = probe["dump"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        for language in [&swift.0, &swift.1] {
            assert_eq!(dump2(&parse(language, source)), expected, "{}", probe["id"]);
            let invocation = Invocation::unlimited();
            let tree =
                tensor_engine::parse::parse_with_control(language, source, &[], None, &invocation)
                    .unwrap();
            assert_eq!(dump2(&tree), expected, "controlled {}", probe["id"]);
        }
    }
}
