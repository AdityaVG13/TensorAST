//! Compiler-owned lexical receiver selection.
//!
//! Pinned shapes: Swift `private(setset)` (execution state after `private(`
//! `set` admits only `)`; the leftover `set` must lex as the hidden identifier,
//! even when a neighbouring state shifts that spelling as a literal).

use super::lang_cache::cached_repo_pair;
use super::*;

#[test]
fn an_exhausted_scanner_tail_preserves_completed_syntax() {
    let yaml = cached_repo_pair("yaml/v0.5.0");
    // TSDUMP/2 from ta-oracle-old 065dd3d4 and libyaml050 97d39bf4.
    let expected = "ce75de9e1ff56e6e6f63dad607d22d792f53d11ca66edd11659d572a8c4c403a";
    expect_dump_digests(
        &[&yaml.0, &yaml.1],
        &[("a: x\nb true\n", expected), ("a: x\nb true", expected)],
        "yaml/v0.5.0",
    );
}

#[test]
fn counted_quote_recovery_requires_a_declared_delimiter() {
    let yaml = cached_repo_pair("yaml/v0.5.0");
    // YAML 0.5.0, observed with ta-oracle-old (065dd3d4) and libyaml050 (97d39bf4).
    // The doubled apostrophe is an escape inside an unfinished scalar.
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tERROR\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t+\t+\t4\n",
        "0.0\tflow_node\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0\tplain_scalar\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0.0\tstring_scalar\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n",
        "0.1\t:\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.2\t'\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
        "0.3\tescape_sequence\t5\t7\t0\t5\t0\t7\t-\tn\t-\t-\t-\t-\t0\n",
    );
    for language in [&yaml.0, &yaml.1] {
        assert_eq!(
            tensor_engine::dump::dump2(&tensor_engine::parse::parse(
                language,
                b"a: 'x''\nb: \"\"\n"
            )),
            expected
        );
    }

    let toml = cached_repo_pair("toml");
    for language in [&toml.0, &toml.1] {
        assert_eq!(
            tensor_engine::dump::dump2(&tensor_engine::parse::parse(
                language,
                include_bytes!("../../../../corpora/kernel-toml-probes-v1/up_custom_002.toml"),
            )),
            include_str!("../../../../corpora/kernel-toml-probes-v1/up_custom_002.ts2")
        );
    }
}

#[test]
fn donor_pattern_preserves_the_next_template() {
    let hcl = cached_repo_pair("hcl");
    // HCL 1.1.0 oracle. The rejected digits after the quote are a hidden
    // postfix token. A real heredoc opener still gives those bytes to
    // the scanner, and an expression receiver still admits the number.
    expect_dump_digests(
        &[&hcl.0, &hcl.1],
        &[
            (
                "x=\"\"/a/b\"\ny=\"10.0\"\nz=\"ok\"\n",
                "d6810366127147a661564ad8632ec59f507584e9e4e575634efbeaa2b832fc04",
            ),
            (
                "x=\"\" 10.0",
                "f3edb5537818f67704a8fb5fd2d2a6ab3418c24d087c2119b705a8a37d36fa1e",
            ),
            (
                "x=\"\"10q",
                "95c9ce0bcfdccd0cf672948cbde3f39327660ecb7e74810bc7f684aec8ad574d",
            ),
            (
                "x=\"\".10",
                "284d5250372137053358016cd2d691e72294929b8f814a8ff785ed8dac660b96",
            ),
            (
                "x=10",
                "2132a952ea7ed4d844028664944f82fa2557ffe086654a3e19fd913dc4e515ee",
            ),
            (
                "x=<<10\nbody\n10\n",
                "de516174f90e7d24f6786cec492a52352da345bf7815bcaaf0902d1d705fd506",
            ),
        ],
        "hcl",
    );
}

#[test]
fn recovery_keeps_the_scanner_boundary_after_a_rejected_literal() {
    let hcl = cached_repo_pair("hcl");
    // HCL 1.1.0, ta-oracle-new a29d1592 and libhcl110 2cbcb69e. The
    // scanner's empty opener keeps the repeated separator under ERROR.
    // A real closer or operator can still anchor a MISSING repair.
    expect_dump_digests(
        &[&hcl.0, &hcl.1],
        &[
            (
                r#"a =} "x""#,
                "62595385bc0145c972071cc6f627b8c15b86a0ca7dd10490b3fbac3376f1ff20",
            ),
            (
                r#"a == "x""#,
                "6241b8bf0fb2c8ca739db8f3f697a42b99516754c87505f456fb737d7f10b966",
            ),
            (
                "a == 1",
                "b1ca6e0203b4db5c49dd33ce553a3e740110052d9af74b83a6d43eb1747dca5a",
            ),
            (
                "a =} 1",
                "1d6e6a6e32d1e25ad2ef031a2ee8e4810b56897fbca10aefb37c06357e38483a",
            ),
            (
                "a =. 1",
                "6559539d710f185f7b27aee42fc08a29868b0f04ad4e66bda3852a57717a47f2",
            ),
            (
                "a = + 1",
                "59d1810f4d3c7dc5633ca26a38f7a95745e046c077a8397dc8a6211b7fb843ae",
            ),
        ],
        "hcl",
    );
}

#[test]
fn template_context_stack_changes_only_on_scanned_tokens() {
    let hcl = cached_repo_pair("hcl");
    // HCL 1.1.0 oracle. A scanned quote opener pushes the scanner's context
    // stack, so the skipping error version halts once a return resumes. A
    // MISSING directive closer leaves that stack alone, so `;}` stays outside
    // the template.
    expect_dump_digests(
        &[&hcl.0, &hcl.1],
        &[
            (
                r#"t=v"")"#,
                "ccc71038c189698901f3216aef6c6ff9e7468f654dcfb72d135b2c5ab0886f47",
            ),
            (
                "x=\"%{ if a }b%{ endif ;}\"\n",
                "edbdff7e5f7ab7111736eb7b6e5bb65cc68f5c0ddde82b18b2ff6a44cd51d0ec",
            ),
            (
                "c = \"%{ if a }on%{ else }off%{ endif ;}\"\nl = \"x\"\n",
                "afdf5425f3f9857183fbcdfab66774f206995c9f33680c39fcde76dc821967e7",
            ),
        ],
        "hcl",
    );
}

#[test]
fn donor_pattern_requires_the_same_scanner_mask() {
    let grammar = json!({
        "name": "different_observers",
        "externals": [symbol("marker")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("l"), choice(vec![symbol("id"), symbol("_short")]), string(";")]),
                seq(vec![string("r"), choice(vec![symbol("id"), string("(")]), string(";")]),
                seq(vec![string("s"), choice(vec![symbol("id"), symbol("_long"), symbol("marker")]), string(";")]),
            ]),
            "id": pattern("[a-z]+"),
            "_short": pattern("[0-9]+"),
            "_long": pattern("[0-9]+\\.[0-9]+"),
        }
    });
    let scanner = r#"{
        "version": 1,
        "tokens": [{"external":"marker","primitive":"literal","text":"@"}]
    }"#;
    let language = compile_grammar_json(&grammar.to_string(), Some(scanner)).unwrap();
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        for (text, name, end, admitted) in [
            ("r10.0;", "_short", 3, false),
            ("l10;", "_short", 3, true),
            ("s10.0;", "_long", 5, true),
        ] {
            let (state, pos) = advance(language, text.as_bytes(), 1);
            let (mode, _) = language.table.modes(state).unwrap();
            let token = next_token(&language.lexer, mode, text.as_bytes(), pos).unwrap();
            assert_eq!(language.symbol_name(token.symbol), name, "{text}");
            assert_eq!(token.end, end, "{text}");
            assert_eq!(
                !language.table.actions(state, token.symbol).is_empty(),
                admitted,
                "{text}"
            );
        }
    }
}

fn receiver() -> Language {
    compile(
        vec![
            (
                "source",
                choice(vec![
                    // Legal `private(set)` and `private(set:)`.
                    seq(vec![string("("), string("set"), string(")")]),
                    seq(vec![string("("), string("set"), string(":"), string(")")]),
                    // A state that admits the literal itself.
                    seq(vec![string("set"), string("set"), string(")")]),
                    // An unrelated spelling that is only ever borrowed.
                    seq(vec![string("["), string(".."), string("]")]),
                    // A wider hidden identifier, as Swift's leftover `set`
                    // lexes through `simple_identifier_token1`.
                    seq(vec![string("["), symbol("_identifier"), string("]")]),
                    // Direct shifts can distinguish a literal from its wider
                    // spelling, without making both global continuations.
                    seq(vec![
                        string("!"),
                        choice(vec![
                            string(")"),
                            string(":"),
                            string("set"),
                            symbol("_identifier"),
                        ]),
                    ]),
                    seq(vec![
                        symbol("prefix"),
                        choice(vec![string("case"), symbol("_identifier")]),
                        string("]"),
                    ]),
                ]),
            ),
            ("prefix", seq(vec![string("%"), string(">")])),
            ("_identifier", pattern("[a-z]+")),
        ],
        None,
        vec![],
    )
}

#[test]
fn punctuation_receiver_owns_a_borrowed_spelling_through_its_wider_token() {
    let language = receiver();
    // The identifier's identity, taken from a context that admits it.
    let (identifier_state, _) = advance(&language, b"[abc", 1);
    let (identifier_mode, _) = language
        .table
        .modes(identifier_state)
        .expect("identifier state mode");
    let identifier = next_token(&language.lexer, identifier_mode, b"[abc", 1).expect("identifier");
    assert_eq!(identifier.end, 4);

    // The state after `(` `set` admits only `)`/`:`, so the prefix shift is
    // unambiguous; the identifier is valid only in another context.
    let (state, _) = advance(&language, b"(setset)", 2);
    let (mode, _) = language.table.modes(state).expect("punctuation state mode");
    // Mutant: trusting the raw union keeps the visible literal `set` (the
    // engine's pre-refactor Swift witness).
    let leftover = next_token(&language.lexer, mode, b"(setset)", 4).expect("leftover token");
    assert_eq!(leftover.symbol, identifier.symbol);
    assert_eq!((leftover.start, leftover.end), (4, 7));
    // Mutants: a rule keyed on receiver shape alone would also lose the
    // punctuation controls and the legal literal.
    assert_token(&language, mode, b"(set)", 4, ")", (4, 5));
    assert_token(&language, mode, b"(set:)", 4, ":", (4, 5));
    assert_token(&language, mode, b"(set..", 4, "..", (4, 6));
    assert_token(&language, mode, b"(setcase)", 4, "case", (4, 8));
    let (literal, _) = advance(&language, b"set set)", 1);
    let (mode, _) = language.table.modes(literal).expect("literal state mode");
    assert_token(&language, mode, b"set set)", 4, "set", (4, 7));
}

fn historical_tsx() -> std::sync::Arc<(Language, Language)> {
    cached_repo_pair("tsx/v0.20.3")
}

#[test]
fn word_prefix_can_conflict_with_a_separator() {
    // The oracle keeps a literal when replacing it with `word` would hide
    // the other token's separator. Changing the word's first byte or the
    // peer's lexical language restores whole-word extraction.
    let grammar = r#"{"name":"separator_peer","word":"word",
      "extras":[{"type":"PATTERN","value":"\\s|~"}],
      "rules":{
        "start":{"type":"CHOICE","members":[
          {"type":"SEQ","members":[{"type":"STRING","value":"["},
            {"type":"CHOICE","members":[{"type":"STRING","value":"run"},
              {"type":"STRING","value":"!"}]},{"type":"STRING","value":"]"}]},
          {"type":"SYMBOL","name":"word"}]},
        "word":{"type":"PATTERN","value":"[a-z~]+"}}}"#;
    for (grammar, expected) in [
        (
            grammar.to_owned(),
            "a0ac47a43a675220eba39d4f305bc83b52f24ce63c47cb3761d5788bedbb95fd",
        ),
        (
            grammar.replace("[a-z~]+", "[a-z][a-z~]*"),
            "92e3725b8011d214c23e7c97ca8376a06f6c6bb19d92e158f1f144d0c9b6f2c6",
        ),
        (
            grammar.replace("\"!\"", "\"hop\""),
            "92e3725b8011d214c23e7c97ca8376a06f6c6bb19d92e158f1f144d0c9b6f2c6",
        ),
    ] {
        let compiled = compile_grammar_json(&grammar, None).unwrap();
        let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
        expect_dump_digests(&[&compiled, &loaded], &[("[runx]", expected)], "word_prefix");
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn lexical_cohorts_preserve_literal_keyword_boundaries() {
    use tensor_engine::parse::parse;

    let javascript = cached_repo_pair("javascript/v0.20.1");
    // ta-oracle-old 065dd3d4 javascript --dump2.
    expect_dump_digests(
        &[&javascript.0, &javascript.1],
        &[
            (
                r#"x = "s" letx;"#,
                "2b97044ea0140df8ad664e06cff9a49097f7ee1431b020b94331f0e31fee7985",
            ),
            (
                r#"x = "s" let;"#,
                "922f187ed0e496a6ddffb2f01d54cbe12721269d2266d683b60c18cc1dd8d8f7",
            ),
            (
                "x = (n) letx;",
                "509e5e5532527d1e2f3f5f652deef922adb6241c3b7351250ead64909ef22912",
            ),
            (
                "f((n) letx);",
                "1c5ea55c2ca40d4865ca2b9a79cfbe7dff258d4f69f43d903276d702fadd708c",
            ),
            (
                r#"f("s" elsex);"#,
                "5a15fd029ed9844be3948ad2d09f1e925b5340a04855c45d750cd9dd311bf7fd",
            ),
            (
                r#"x = {"s" asx};"#,
                "35a054c8a4018335419c84526cd8400c9240d32259a9bc2f93c2950331ab9275",
            ),
            (
                r#"x = {"s" awaitx};"#,
                "b19a9d4da0b27ccc9bef7fc2e31356a2c3e3af0d2d1438998713912ef64e801f",
            ),
            (
                "x = 1 letx;",
                "2d541c5fdc1977cdcc46dad39d9737fac167d31eb150d86cbcc2810d61c0ec50",
            ),
            (
                r#"x = "s" fromx;"#,
                "a5a42ba7fe5f9952bb94a264bf4c69ee5837ca9bb8e319c74b5270b3186a1a8e",
            ),
            (
                r#"x = "s" async;"#,
                "75a9c2be414a56ae83d6fe1df48acef703ff56d706236608d625e8d61ca03ef2",
            ),
            (
                "x = 1 fromx;",
                "3161de17a84a8d8a6dbcb37812397594ab24e2ea6acbe56513d7da2d3e28ede4",
            ),
            (
                "x = (n) fromx;",
                "eaa879b1e440f96b9be0c06e22820e07b171bd54f07f9c0be05f3f685bd2586f",
            ),
            (
                "x = (n) asx;",
                "d832531d3a79e7219b0fcaae610f1ccdfe566c4a384a9a35d0c0a9c0ad1fead4",
            ),
            (
                "x = (n) async;",
                "a007dca5f9340b47c6405cc87c354f52683b141fd21f463d5ff6734fe196ba3e",
            ),
            (
                "let fromx = 1;",
                "3d02e52bf3ebac0a769ee00ecd32cbbe8ddb4d41a3352866ebc20ccac516b9f3",
            ),
            (
                r#"export ** as "s" from "x";"#,
                "09128a40dc64ec2e32f500c63edc2a7d6ec6d666dde783c81536107579a52226",
            ),
            (
                r#"export ** as "s" /*c*/ from "x";"#,
                "a67998e1c19157d9de9b80906302fb89c63fa0c39a6642a3fdb31ec9f2d78143",
            ),
            (
                r#"export ** as "s" /*c*/ /*d*/ from "x";"#,
                "b64de426ef8fed9481fea8cae02362e28475ca6715c098850314f90db2184573",
            ),
            (
                "export ** as \"s\" //c\nfrom \"x\";",
                "00fb053b698c2fa5f3dcc54cad1e5ed92e3ae27581a75ca1331a8160199a9a69",
            ),
            (
                r#"export ** as "s" /*c*/ return "x";"#,
                "3ed50264e81f761146162fa4604a9d69f67efe828d903e263a883052a8a4c8d7",
            ),
        ],
        "javascript/v0.20.1",
    );
    for language in [&javascript.0, &javascript.1] {

        let direct = parse(language, br#"export ** from "x";"#);
        let binary = direct.root().child(0).unwrap().child(0).unwrap();
        let word = binary.child(2).unwrap().child(0).unwrap();
        assert_eq!((word.kind(), word.byte_range()), ("identifier", 10..14));

        let plain = parse(language, br#"x = "s" return;"#);
        assert_eq!(
            tensor_engine::dump::dump2(&plain),
            concat!(
                "TSDUMP/2\n",
                "0\tprogram\t0\t15\t0\t0\t0\t15\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\texpression_statement\t0\t15\t0\t0\t0\t15\t-\tn\t-\t-\t-\t+\t2\n",
                "0.0.0\tassignment_expression\t0\t14\t0\t0\t0\t14\t-\tn\t-\t-\t-\t+\t4\n",
                "0.0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\tleft\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.2\tERROR\t4\t7\t0\t4\t0\t7\t-\tn\t+\t-\t+\t+\t1\n",
                "0.0.0.2.0\tstring\t4\t7\t0\t4\t0\t7\t-\tn\t-\t-\t-\t-\t3\n",
                "0.0.0.2.0.0\t\"\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.2.0.1\tstring_fragment\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.0.2.0.2\t\"\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.0.3\tidentifier\t8\t14\t0\t8\t0\t14\tright\tn\t-\t-\t-\t-\t0\n",
                "0.0.1\t;\t14\t15\t0\t14\t0\t15\t-\ta\t-\t-\t-\t-\t0\n",
            )
        );

        let damaged = parse(language, br#"x = as "s" return;"#);
        let assignment = damaged.root().child(0).unwrap().child(0).unwrap();
        assert_eq!(
            (assignment.kind(), assignment.byte_range()),
            ("assignment_expression", 0..17)
        );
        let value = assignment.child_by_field_name("right").unwrap();
        assert_eq!((value.kind(), value.byte_range()), ("identifier", 11..17));
    }

    // ta-oracle-new go --dump2. The immediate closer has a separate token.
    let go = cached_repo_pair("go");
    for language in [&go.0, &go.1] {
        let tree = parse(language, b"package p\nimport (\n \"x\"go/x\"\n)\n");
        let imports = tree.root().child(1).unwrap().child(1).unwrap();
        let error = imports.child(1).unwrap();
        assert_eq!((error.kind(), error.byte_range()), ("ERROR", 20..28));
        let word = error.child(1).unwrap();
        assert_eq!((word.kind(), word.byte_range()), ("identifier", 23..25));
    }
}

#[test]
fn a_shared_quote_respects_the_current_lexical_receivers() {
    let javascript = cached_repo_pair("javascript");
    let typescript = cached_repo_pair("typescript/v0.20.3");
    let current_tsx = cached_repo_pair("tsx");
    for (name, pair) in [
        ("JavaScript", javascript),
        ("TSX 0.20.3", historical_tsx()),
        ("TypeScript 0.20.3", typescript),
        ("TSX", current_tsx),
    ] {
        // ta-oracle-new a29d1592 and ta-oracle-old 065dd3d4 --dump2.
        expect_dump_digests(
            &[&pair.0, &pair.1],
            &[
                (
                    r#"x = "s" fromx;"#,
                    "3a10439c89216c0f8d4da668f8a0c1357eac7ae04b8f2ce9a5c054f42d44fcdf",
                ),
                (
                    r#"export ** as "s" from "x";"#,
                    "f91a4c2c559215263c22ac9ac169c47c3d943e0e37488c63bf651b734459e5cb",
                ),
                (
                    r#"export ** as "s" /*c*/ from "x";"#,
                    "61e193cb3afdd846237dcb09f7757517e1addcdddf9bf715506b5a6d54234932",
                ),
                (
                    r#"export ** as "s" return "x";"#,
                    "9ac3b37954d03a0c1839b829b9165734e4097433539fdaffaf103b410e3e3e15",
                ),
                (
                    r#"export ** as "s" with "x";"#,
                    "f91a4c2c559215263c22ac9ac169c47c3d943e0e37488c63bf651b734459e5cb",
                ),
            ],
            name,
        );
    }
}

#[test]
fn an_observed_keyword_reduces_before_the_caller_decides_whether_it_is_a_word() {
    let lua = cached_repo_pair("lua");
    // ta-oracle-new a29d1592 lua --dump2. The assignment's caller can
    // rename the keyword, while the completed return has to skip it.
    expect_dump_digests(
        &[&lua.0, &lua.1],
        &[
            (
                "return 1 end",
                "ff529b0d876b0a0b0798a35da85e1405fd41e349cb52f84a3547cebdc6a2257e",
            ),
            (
                "return 1 then",
                "a12f13d9b7d0f0c54b3fb904403f86e4d5ff4c4434296b0e44331cfd3427e471",
            ),
            (
                "return 1; end",
                "db15aa7b67d2a52abdfc77157b0b309560fb900b6ae675e4c7e132da80632fe7",
            ),
            (
                "return; end",
                "db06848f8474a7ebead992f1190ef4dd35ff1bb78518524fdf69c9ebb407abdd",
            ),
            (
                "x=1; end",
                "73e5033febf40d9606b4cd108d2ac99d61fa75558e83cc244ca1ccecc0d92992",
            ),
            (
                "return 1; endx",
                "cecce63ca47aa04a1f951ec7cb232febb4a7b0e12c7670408d2c624766bba105",
            ),
            (
                "return 1 endx",
                "1701a8cb04cf5a91a2fa6d34841d679699a52066104185f260c0858e6b7ce8ef",
            ),
            (
                "x=1 end",
                "3761aa9ef1142ff55f27d64f53efdb8930484c43e3eea1bbfd6f2a071af8a660",
            ),
            (
                "local end = 1",
                "6e83161771ec812dd27f36822876f9571f28b10182e3cff620d116c68627a556",
            ),
            (
                "do return 1 end",
                "3fc9b3bc913bbadce3793034d9271c250a04879783d76834f274d9175db671bb",
            ),
            (
                r#"return "s" end"#,
                "b5883ed0b5ce6d9092b7f80f3e69dc9b2509da2e70ceb59090d6eac7f2952023",
            ),
        ],
        "lua",
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn borrowing_compounds_preserves_receiver_token_boundaries() {
    // ta-oracle-new (a29d1592), go, javascript, r and perl --dump2.
    let go = cached_repo_pair("go");
    let go_old = cached_repo_pair("go/v0.20.0");
    let javascript = cached_repo_pair("javascript");
    let r = cached_repo_pair("r");
    let perl = cached_repo_pair("perl");
    for (pair, cases) in [
        (
            &go,
            &[
                (
                    "package p\nfunc f(){ := 1 }\n",
                    "cb7b08ee2fe5d49a75da302d115ddcdea440946b9284ede16f77a3fe15d95517",
                ),
                (
                    "package p\nfunc f(){ a := 1 }\n",
                    "a6673e363c750a4cd7c811f98da87c9df80642fc31b30a219bdb511a8b483bfd",
                ),
                (
                    "package p\nfunc f(){ L: := 1 }\n",
                    "40adad1a7a7ed3b0174eff35a98136d23c2560fb10de7995dccf13413404947b",
                ),
                (
                    "package p\ntype T := int\n",
                    "9322719df22718ee2e48a52e688cc4924881892c4a5c1a360354d5d2083b4c07",
                ),
            ][..],
        ),
        (
            &go_old,
            // ta-oracle-old (065dd3d4). The two halves are foreign at
            // statement entry. A valid assignment and a type followed by
            // an admitted equals keep the compound intact.
            &[
                (
                    "package p\nfunc f(){ := 1 }",
                    "0632aff51528ffc3d0decd9636452d43e0b023a207f83134df72d90d879133df",
                ),
                (
                    "package p\nfunc f(){ loop: for := 0; ; {} }",
                    "ba215ce64514d8812b32496a212b27ebd28389afe2cd49cbf5918e6ccf11e326",
                ),
                (
                    "package p\nfunc f(){ for i := 0; ; {} }",
                    "3268585f4b82b5bb9509566b982d05465896190473ced7e36d5f84d531c4b0b7",
                ),
                (
                    "package p\nvar x int := 1",
                    "b14ba1447904edc2c4bc74ed53608e08c050629f29e7780d78bdcf1cdee4fc52",
                ),
            ][..],
        ),
        (
            &javascript,
            &[(
                "function f(){ => 1 }\n",
                "99e91575ed3840005f2a714b07e4ae4f00ebd707589c48bea827fb734568e8c8",
            )][..],
        ),
        (
            &r,
            &[
                (
                    " <- Inf",
                    "ad785af6b4662ac80020200a9c291f353ed536e835cba184dc98cda22c25255f",
                ),
                (
                    "x <-<- Inf",
                    "3a36316139a5e5de37d582701d69e6c1b9d5af3c46618090044cb8fd7cd319cc",
                ),
                (
                    "< -1",
                    "9f182d8eff44249f216d4f5bb4a40309f4027c01744a78d2cc4756b54208760c",
                ),
                (
                    "x < -y",
                    "1f6376b8b8fb02d90a3eec0a66270068210ac21ee68464c61364e97abaec541f",
                ),
            ][..],
        ),
        (
            &perl,
            &[
                (
                    "$x =~=~ /a/;",
                    "f8d36133b6b7ea843cf85933aaf0029e178bb245c32bb5a8c0636fcbad01d231",
                ),
                (
                    "$x =~ ~ /a/;",
                    "b7e9ba7351ef9bbbc71d3a6a190a8534dac08846a00bc1c94ef73caa36ed1b20",
                ),
            ][..],
        ),
    ] {
        expect_dump_digests(&[&pair.0, &pair.1], cases, "borrowing_compounds");
    }
}

#[test]
fn resolver_lexical_contexts_do_not_split_rejected_compounds() {
    let moonbit = cached_language_pair(
        "moonbit/compound_follow",
        &include_str!("../../../../grammars/moonbit/grammar.json").replacen(
            "\"name\": \"moonbit\"",
            "\"name\": \"compound_follow\"",
            1,
        ),
        Some(include_str!("../../../../grammars/moonbit/scanner.json")),
    );
    // ta-oracle-new a29d1592, moonbit --dump2. The ordinary expression mode
    // still observes a minus where the parser can begin a binary operation.
    expect_dump_digests(
        &[&moonbit.0, &moonbit.1],
        &[
            (
                "fn f() -> Int { 0 }\n",
                "405572b393b053d906012291d1407ad25efdb6d369e132549174928deb0acb4f",
            ),
            (
                "fn f() { 1 -> 2 }\n",
                "46637d5218b1b315d7ba57cb7be603ca4e3148068e5226ea2a531f87b9a9242b",
            ),
            (
                "fn f() != Int { 0 }\n",
                "304b9a7913fdfbddfd7cbdcb1ab70303e68ca3d8d689e305dc765fe3afe8f7a2",
            ),
            (
                "fn f() { 1 += 2 }\n",
                "93ce240d62b31cd0a006aa9c811d673912de7f150614b53b74b00f114c71fac5",
            ),
            (
                "->\n",
                "eed8b6e0fceb088b5d967a9d840125a16c9c8e5238d12406a7e73ed0b6d3f56d",
            ),
            (
                "# -> 0\n",
                "6be4e0f98f62ca484bbd6daf69e51281173e93ef9ad9792532cecbded8356f39",
            ),
            (
                "->->\n",
                "cf2b1ac064d4adeda3711566093ae3dddd0602dfe150bf678dbc695dbbd02736",
            ),
            (
                "fn f() ->-> Int { 0 }\n",
                "c218d0fbf338e52ed085b463317cdf984833a3f209762367bb4e0277260dfbcd",
            ),
            (
                "fn f() >-> Int { 0 }\n",
                "18dedf39ba10faa88cc90985130fb9b916266663fa0a963f9c5a42010ee546a0",
            ),
        ],
        "moonbit",
    );
}

#[test]
fn literal_prefix_before_an_admitted_extra_retains_its_recovery_extent() {
    let tsx = historical_tsx();
    let source = b"/x\n</a>;\n";
    // ta-oracle-old tsx --dump2.
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tprogram\t0\t9\t0\t0\t2\t0\t-\tn\t-\t-\t-\t+\t1\n",
        "0.0\texpression_statement\t0\t8\t0\t0\t1\t5\t-\tn\t-\t-\t-\t+\t2\n",
        "0.0.0\tbinary_expression\t0\t7\t0\t0\t1\t4\t-\tn\t-\t-\t-\t+\t3\n",
        "0.0.0.0\tregex\t0\t6\t0\t0\t1\t3\tleft\tn\t-\t-\t-\t+\t5\n",
        "0.0.0.0.0\t/\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.0.0.1\tregex_pattern\t1\t2\t0\t1\t0\t2\tpattern\tn\t-\t-\t-\t-\t0\n",
        "0.0.0.0.2\tERROR\t3\t4\t1\t0\t1\t1\t-\tn\t+\t-\t+\t+\t1\n",
        "0.0.0.0.2.0\t<\t3\t4\t1\t0\t1\t1\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.0.0.3\t/\t4\t5\t1\t1\t1\t2\t-\ta\t-\t-\t-\t-\t0\n",
        "0.0.0.0.4\tregex_flags\t5\t6\t1\t2\t1\t3\tflags\tn\t-\t-\t-\t-\t0\n",
        "0.0.0.1\t>\t6\t7\t1\t3\t1\t4\toperator\ta\t-\t-\t-\t-\t0\n",
        "0.0.0.2\tidentifier\t7\t7\t1\t4\t1\t4\tright\tn\t-\t+\t-\t+\t0\n",
        "0.0.1\t;\t7\t8\t1\t4\t1\t5\t-\ta\t-\t-\t-\t-\t0\n",
    );
    for language in [&tsx.0, &tsx.1] {
        let tree = tensor_engine::parse::parse(language, source);
        assert_eq!(tensor_engine::dump::dump2(&tree), expected);

        let (state, pos) = advance(language, source, 2);
        let (mode, _) = language.table.modes(state).unwrap();
        assert_token(language, mode, source, pos, "<", (3, 4));
        assert_token(language, mode, b"/x\n<!-- note", pos, "comment", (3, 12));
        assert_token(
            language,
            language.lexer.error_mode,
            b"</a>",
            0,
            "</",
            (0, 2),
        );
        assert!(
            !tensor_engine::parse::parse(language, b"/x/; <a></a>;")
                .root()
                .has_error()
        );
    }
}

#[test]
fn equal_cost_repairs_keep_distinct_callers_of_one_shift() {
    let tsx = historical_tsx();
    for language in [&tsx.0, &tsx.1] {
        // ta-oracle-old tsx --dump2 preserves the real tag closer when the
        // next child could also finish the damaged attribute.
        for (source, child) in [
            (
                &b"const t = <b n=x}>{y}</b>;\n"[..],
                ("jsx_expression", 18..21),
            ),
            (&b"const t = <b n=x}>z</b>;\n"[..], ("jsx_text", 18..19)),
        ] {
            let tree = tensor_engine::parse::parse(language, source);
            let element = tree
                .root()
                .child(0)
                .and_then(|node| node.child(1))
                .and_then(|node| node.child_by_field_name("value"))
                .unwrap();
            let tag = element.child_by_field_name("open_tag").unwrap();
            assert_eq!(tag.byte_range(), 10..18);
            let error = tag.child(3).unwrap();
            assert_eq!((error.kind(), error.byte_range()), ("ERROR", 14..17));
            let closer = tag.child(4).unwrap();
            assert_eq!((closer.kind(), closer.byte_range()), (">", 17..18));
            let body = element.child(1).unwrap();
            assert_eq!((body.kind(), body.byte_range()), child);
        }
    }
}

fn scanner_prefix_fixture(next: Value, unconditional: bool) -> Language {
    let grammar = json!({
        "name": "extra_prefix_with_external",
        "externals": [symbol("marker")],
        "extras": [pattern(r"\s"), symbol("comment")],
        "rules": {
            "source": choice(vec![
                seq(vec![string("a"), next]),
                seq(vec![string("b"), choice(vec![string("/"), symbol("marker")])]),
            ]),
            "comment": json!({"type": "TOKEN", "content": pattern(r"//[^\n]*")}),
        },
    });
    let scanner = json!({
        "version": 1,
        "tokens": [{
            "external": "marker", "primitive": "literal", "text": "/", "skip": "none",
            "guard": {"not_followed_by": ["/"]},
            "context": {"unconditional": unconditional},
        }],
    });
    compile_grammar_json(&grammar.to_string(), Some(&scanner.to_string())).unwrap()
}

#[test]
fn borrowing_an_extra_prefix_preserves_an_external_after_padding() {
    let language = scanner_prefix_fixture(symbol("marker"), false);
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        for source in [&b"a /"[..], &b"a/"[..], &b"a // note\n/"[..]] {
            let tree = tensor_engine::parse::parse(language, source);
            let root = tree.root();
            assert!(!root.has_error(), "{}", tensor_engine::dump::dump2(&tree));
            let marker = root.child(root.child_count() - 1).unwrap();
            assert_eq!(marker.kind(), "marker");
        }
    }
}

#[test]
fn borrowing_an_extra_prefix_keeps_an_unconditionally_observed_marker() {
    let language = scanner_prefix_fixture(string("!"), true);
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    for language in [&language, &loaded] {
        let tree = tensor_engine::parse::parse(language, b"a /!");
        let error = tree.root().child(1).unwrap();
        assert_eq!((error.kind(), error.byte_range()), ("ERROR", 2..3));
        assert_eq!(error.child(0).unwrap().kind(), "marker");
        assert_eq!(tree.root().child(2).unwrap().kind(), "!");
    }
}

#[test]
fn yaml_plain_keys_leave_the_mapping_separator_to_the_caller() {
    let yaml_072 = cached_repo_pair("yaml");
    let yaml_050 = cached_repo_pair("yaml/v0.5.0");
    for (pin, yaml) in [("0.7.2", yaml_072), ("0.5.0", yaml_050)] {
        // ta-oracle-new a29d1592 --library libyaml072.dylib (5fc8ba77)
        // and ta-oracle-old 065dd3d4, yaml --dump2.
        let colon_runs = (
            "alpha:: value\nbeta::: |-\n  payload\ngamma::literal: ok\nflow: {x:: y, z::: w}\n",
            "53a20415cef79fe18a240b266ad9dbbe8718d3174659ae846527d9fc7562bfb0",
        );
        let empty_key = (
            "a: &a\n  : 3\n  b: 4\nc: 5\n",
            "63eaa2e2e6f3ffddb361ec1bfc11dad4738eb7412c6a0f6904825ca9dadc69f7",
        );
        let initial_empty_key = (
            ": 3\nb: 4\n",
            "d81dc72650c0dbf7a4a70cac370e518fd702c9e9c0b099c7602becc407d3539e",
        );
        let typed_prefixes = (
            "null:: text\n123:part: value\n12.5:: x\nflag: true\nrate: 2.5\nflow: {false::: other, 7: 1, nil: null}\n",
            "1ef8fb57b30f5c7615f82ba468a455f1892d35d568acef7a98583880dca87fe0",
        );
        let flow_keys = (
            "flow: {?: value, ? explicit: other}\nseq: [?::]\n",
            "f00101a8b81c86cbc0c67787dbd1f538bff909b911947ee8a3a3d1aae43880d2",
        );
        let continued_flow_keys = (
            "a: [x\n b::]\nb: [x\n y:::, z]\nc: [x\n ::]\nd: [x\n y::z]\n",
            "c6e585f94b9f63d4739f8e55d0cbff38ac0cc4fb5d55d36e0ae26d469e12702d",
        );
        let plain_content = (
            "spaced: a :b\nnonbreaking: k::\u{a0}value\ntyped: 1 foo\nflow: [true x, 1:\u{a0}v, a :b]\nmap: {1 : x, empty: \u{a0}}\n",
            "12605c4ff687c9ec064b8f1b23a2b1259903f46da4cd53584bff31b5708a1237",
        );
        let aligned_content = (
            "value:\n  1 x\n\u{a0}key: value\nother: 1 # control\nnumber: true\n",
            "915b057b0f1fe15e98e0850c5905ab51c49d5b709fdc9e3044767d058fe18dbc",
        );
        let spaced_colons = (
            "a :b :: value\nnested:\n  1 ::: value\n  key: [a :: b, a::c :: d]\n",
            "8130b00510121617928fd14a3dd680375d1ddd91685f6bfbd698eea006825f0c",
        );
        let ending_colons = (
            "a ::",
            "f2feb8d3f5c4e8d5831371d3f8abe7cb231d2266bb1ccb24e5650b41accf6ae3",
        );
        let tabs = (
            "tabs:\n  1\t: true\n  null\t: 1\n  plain: [2\t, 3, true\t, false]\n",
            "25337446734554eada5d632708c85738da4a8bc965dd06e21a57b186a94f4e97",
        );
        let quotes_and_comment = (
            "a: \"# inside\"\nb: '# inside'\n# outside\nc: 3\n",
            "a1f2f2dfaefc5a2b2ff25b77fc152dfc45283997e30abfe59226a36fe75312dd",
        );
        expect_dump_digests(
            &[&yaml.0, &yaml.1],
            &[
                colon_runs,
                empty_key,
                initial_empty_key,
                typed_prefixes,
                flow_keys,
                continued_flow_keys,
                plain_content,
                aligned_content,
                spaced_colons,
                ending_colons,
                tabs,
                quotes_and_comment,
            ],
            pin,
        );
    }
}

#[test]
fn a_scanner_exhausted_quote_leaves_the_next_complete_pair_to_its_caller() {
    let yaml = cached_repo_pair("yaml");
    let long_suffix = format!("a: \"x\nb: \"y\"\n{}", "k: v\n".repeat(16));
    // ta-oracle-new a29d1592 --library libyaml072.dylib (5fc8ba77), yaml --dump2.
    expect_dump_digests(
        &[&yaml.0, &yaml.1],
        &[
            (
                "a: \"\nb: \"x\"\n",
                "97754c642a2e12043a63dc06551ff56e35e6ca9d7d8a5d59b314640b6624cf06",
            ),
            (
                "a: '\nb: 'x'\n",
                "dc2778356e3cf87b30f22a56dd2fba53b09c5865a12d9bb8aa6bbf135333f1aa",
            ),
            (
                "a: \" \nb: \"x\"\n",
                "432fa02f1351e2e18ed5d3256c870f45342feb2da99524da63d14bf032818f6f",
            ),
            (
                "a: \"x\\n\nb: \"y\"\n",
                "2872f7d3d709ea515ca459249a1f22dc1303d19652341b15e27672ade4de0ed8",
            ),
            (
                long_suffix.as_str(),
                "4d4fffb562a1cdea57043d79662d8a0854919be904b43c7c9a0cbb9d0d2d19f5",
            ),
            (
                "a: \"\nb: \"x\n",
                "dc0c609f0fa78f2c721f91c946d090cd56018744effbb2b4f01ab59c6f8473f5",
            ),
            (
                "a: [1, 2\nb: 3\n",
                "d3d8eb895cd3aa9b5a44109c2c84be3ea5ac50235110b9ebad84bf7148f6beb8",
            ),
            (
                "a: \"\n  b: x\"\n",
                "761eb35134c50d704a04526cf1632afa0f78b48b6b17d048fd96c44a421a69c4",
            ),
        ],
        "YAML",
    );
}

#[test]
fn an_exhausted_document_restarts_with_its_own_indentation() {
    let yaml = cached_repo_pair("yaml");
    // ta-oracle-new a29d1592 --library libyaml072.dylib (5fc8ba77), yaml --dump2.
    expect_dump_digests(
        &[&yaml.0, &yaml.1],
        &[
            (
                "a\nb: x\n",
                "1fd3727b4a3c7ead4aea8a3ee764e5a43da3d11e184a799c6a68d19f01045ff4",
            ),
            (
                "a: x\n b::\n",
                "d546ef86636ed23f7b213be2836425eef4aebe24c028eb3bbeeca5c2bb97a4f0",
            ),
            (
                "a: x\n b: v\n",
                "9417c63f38f7275aa1fa0b195fd1df9428181302b6e049eacca65372b771abb9",
            ),
            (
                "a: x\n b : v\n",
                "3e9934d9f8c8c0c4d702695396e0d6c8e375fa682489549fbb074f2a62a88926",
            ),
            (
                "a: [x\n b:: v\n",
                "fd331ef491b388bbd4e12b404e215b4dacb9af1ecdb05fbcdcbb4a0c41e7ffe3",
            ),
            (
                "good: 1\n---\na: x\n b:: v\n",
                "99455dffa2804ed6058c36525f7f75b5cec0791c42963f62e3fb46956e57a99a",
            ),
            (
                "a\nb: x\nc: y\n",
                "ebceaa46b8007e2b73371b103e2ba74ae8b12325f76714322fef3fb598bbc035",
            ),
            (
                "a\nb: x\n c: y\n",
                "57cd59d34abed2d3f3c8bc0b1e239071584ffc97e87beb3005472da38dab6d1e",
            ),
            (
                "good: 1\n---\na\nb: x\n",
                "0cda9b7af0f4fd676b4700769c3ecfc16ee36fc96a3d59a8e4174869ad2bb595",
            ),
        ],
        "YAML",
    );
}

#[test]
fn the_first_rejected_word_keeps_its_lexical_extent() {
    let dart = cached_repo_pair("dart");
    // ta-oracle-new a29d1592, dart --dump2.
    expect_dump_digests(
        &[&dart.0, &dart.1],
        &[
            (
                "f() _$x();",
                "c80e3fd55cf845694af6df3c16389fb93c40a9355daa44f4f916fe80b8b1ed65",
            ),
            (
                "f()a+9$",
                "90718e28e107c1d6d7e9f4f7fe9edee667b786ae7b67d90e1c5f20d467677e56",
            ),
            (
                "f()9$",
                "11fe683d45c75d9afdab482b00a5391c5f510249ae9fccf91ec102165097a78c",
            ),
            (
                "f()#9$",
                "2132117ea2da2d130f7775b03d776b70c769e16f5344e25922d4a2ef6ad7fdf4",
            ),
            (
                "f()async 9$",
                "2d994a961f151272f86e50af8ecaed869a31b80a04d36eaaaad0704668608947",
            ),
            (
                "f()9;",
                "a076b21da25c6aabda83400f7c58cf07084a52aac0bb798de97ab6f61a23d1b3",
            ),
            (
                "a ) _$x(",
                "5fa2f101970a2fb8ec6204986280486d13a96f3ba672f9df67fd2308c1126472",
            ),
            (
                "void f() { var a = \"_$x\"; }",
                "71e37f4af52cf2707e1e836dc176225bc3575b80c1320b409fb70abf0e72eb39",
            ),
        ],
        "Dart",
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn recovery_keeps_callers_that_shifted_the_same_token() {
    let dart = cached_repo_pair("dart");
    let cpp = cached_repo_pair("cpp");
    let elixir = cached_repo_pair("elixir");
    let annotations = include_str!("../../../../corpora/engine-dart-v1/annotations.dart");
    let mut missing_arrow = annotations.to_owned();
    assert_eq!(&missing_arrow[677..679], "=>");
    missing_arrow.replace_range(677..679, "");
    let mut duplicate_bracket =
        include_str!("../../../../corpora/engine-elixir-v1/protocols.ex").to_owned();
    duplicate_bracket.insert(346, '[');
    // ta-oracle-new a29d1592, dart, cpp and elixir --dump2.
    for (pair, cases) in [
        (
            &dart,
            &[
                (
                    "void f(int a +) {}\n",
                    "0d5d21dd57aefc5bc91796ad734e5cc5999f85057508c93645696a073958d803",
                ),
                (
                    "void f(int a 1) {}\n",
                    "9131d9e2763dbfe8833e082d95d99b7f41e24ba08ca1082d3c769b8e5318f617",
                ),
                (
                    "void f(int a;) {}\n",
                    "eb77accffbb3374e81f86d616ed0dd840b615ddd3cb7bf1560c870162a6ac41b",
                ),
                (
                    "void f(int a, int b) {}\n",
                    "596d33aac32113f4eddc4fa4e28dd15ab8a822f4b71f4781dddcfee31336b4c6",
                ),
                (
                    "void f(int a {}) {}\n",
                    "770d9f276d151fd96bdda2e6e61d1b88a42b110c5fa0c1d46d142ebb83eada78",
                ),
                (
                    "void f(int a {int b}) {}\n",
                    "eaf777317c357b3728a11f5d7d9a576b0066a7a7d9c9958a78e58c5af292e9ec",
                ),
                (
                    "void f(int a []) {}\n",
                    "aa8af3ed60eb47cb3348c8745991fc97d92839134bdebe880d6c9278eb81b8c8",
                ),
                (
                    "int x = 0;\nMap<String, dynamic> toJson()  _$UserToJson(this);\n@immutable\nclass Handler {\n}\n",
                    "2b36f675744763d2a6561936d9523749f767ab1646db19bd679993392cbb71bc",
                ),
                (
                    missing_arrow.as_str(),
                    "aba5692490669a966f5c456866c1312b9c6c1008a82a9e2b2f30e661a74b378c",
                ),
                (
                    "void f({\n@a int x() async => 1;\n@b int y() => 2;\n}) {}\n",
                    "a256d5e2d1943938498ff246d97697dcda91c8e5341e82b1f1852c2c29565e3c",
                ),
            ][..],
        ),
        (
            &cpp,
            &[
                (
                    "using X = std::map<std::string, >;\n",
                    "72564aa1ed8b0f96f5cafa7a900728f3f45260a930feec6bd6fa8b032d108850",
                ),
                (
                    "std::map<std::string, int> x;\n",
                    "89be8fba40c79b77fdd74bef87b67903e72b1d2b285a9c860198b1a66a07e700",
                ),
            ][..],
        ),
        (
            &elixir,
            &[(
                duplicate_bracket.as_str(),
                "aecd8ebce46fe049f27177a33b21671af388c0681bacaf3144c5f9ed799a71c4",
            )][..],
        ),
    ] {
        expect_dump_digests(&[&pair.0, &pair.1], cases, "recovery_keeps_callers");
    }
}

#[test]
fn a_borrowed_doubled_terminal_does_not_cover_its_admitted_prefix() {
    let csharp = cached_repo_pair("c_sharp");
    // ta-oracle-new a29d1592, c_sharp --dump2.
    expect_dump_digests(
        &[&csharp.0, &csharp.1],
        &[
            (
                "using A..B;\n",
                "d8deaf5c0424873dcc41b22ef0eda1b11bd0f1c7bf6261db018341fb1ff0eb65",
            ),
            (
                "using A...B;\n",
                "6a5421b86271c6c3facd2159eb111efc1f51edd80fd056739eb416eb54acf384",
            ),
            (
                "var r = 1..2;\n",
                "727c569db83d6e786985d88c6d962a254e605b11f6b8fe98390aee787f47fbee",
            ),
            (
                "using A.B;\n",
                "61926d451926e9753261531dc0fc27656cc0f6d563106c282cb4d8f402abee84",
            ),
        ],
        "C#",
    );
}

#[test]
fn a_shorter_literal_stays_available_when_the_admitted_spelling_fails() {
    let kotlin = cached_repo_pair("kotlin");
    let duplicate_opener = include_str!("../../../../corpora/engine-kotlin-v1/annotations.kt")
        .replacen("Password(private", "Password((private", 1);

    // ta-oracle-new a29d1592, kotlin --dump2. The valid method
    // reference takes both colons. The failed parameter has one colon
    // before the recovery scanner starts its string content.
    expect_dump_digests(
        &[&kotlin.0, &kotlin.1],
        &[
            (
                "val ref = list.map(Int::toString)\n",
                "0bda29a8a89e55abcd2a74ff05a9423edfbcdaa761fcbf99934930916ca69570",
            ),
            (
                duplicate_opener.as_str(),
                "e717649d1ed44734e91b8f769290d2e17d9af4859d25594cee739c4831fda4e1",
            ),
        ],
        "kotlin",
    );
}

#[test]
fn a_closing_literal_can_be_observed_across_scanner_masks() {
    let kotlin = cached_language_pair(
        "kotlin/delimiter_receiver",
        &include_str!("../../../../grammars/kotlin/grammar.json").replacen(
            "\"name\": \"kotlin\"",
            "\"name\": \"delimiter_receiver\"",
            1,
        ),
        Some(include_str!("../../../../grammars/kotlin/scanner.json")),
    );
    let missing_opener = include_str!("../../../../corpora/engine-kotlin-v1/annotations.kt")
        .replacen(
            "@Suppress(\"UNUSED_VARIABLE\")",
            "@Suppress\"UNUSED_VARIABLE\")",
            1,
        );
    let missing_quote_end = include_str!("../../../../corpora/engine-kotlin-v1/enums_objects.kt")
        .replacen("val c = Config.create()", "val c = \"Config.create()", 1);
    let last_observed_byte = missing_quote_end
        .find(")}\")\n    when (d)")
        .expect("closing quote in the interpolation")
        + 3;

    // ta-oracle-new a29d1592, kotlin --dump2. The scanner owns the punctuation
    // inside a real string and in the recovery run after a complete value.
    expect_dump_digests(
        &[&kotlin.0, &kotlin.1],
        &[
            (
                "val text = \"\"\"a) b}\"\"\"\n",
                "987577996b65cf02f4f95f7cfba4fdee5863275daedba4eb53a16e48ce297480",
            ),
            (
                "fun f() { println(\"text\") }\n",
                "61bf2128326174acb9bc56225e4e21cd82fc88454e15583da7d7c68213d451d0",
            ),
            (
                "val x = 1)\nval b = \"$z\"\n",
                "033126577a396aa9717682f2875d7299aa6128e27e25dda92b4e37e28241f335",
            ),
            (
                "val x = 1 )\nval b = \"$z\"\n",
                "89e20c99df9f8e5a3780182cc1135cd78b07f41bda9891845b99fc1f865bed86",
            ),
            (
                missing_opener.as_str(),
                "9ffd59fc7e483371b7864e0e75cb0c9245ff0b17e8fe0c273a6cfdc9398b8be6",
            ),
        ],
        "kotlin",
    );
    for language in [&kotlin.0, &kotlin.1] {
        // The oracle's last leaf is the quote. A mode with only extras must
        // not use an unrelated ordinary vocabulary to read past this point.
        let dump = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
            language,
            missing_quote_end.as_bytes(),
        ));
        let last: Vec<_> = dump.lines().last().unwrap().split('\t').collect();
        assert_eq!(last[1], "\"");
        assert_eq!(last[3].parse::<usize>().unwrap(), last_observed_byte);
    }
}

#[test]
fn entry_eof_borrowing_requires_rival_free_vocabulary_and_matching_eof_externals() {
    use tensor_engine::compile::{CompileErrorKind, CompileLimits, compile_grammar_json_with_limits};

    let build_grammar = |name: &str, with_at_rival: bool, with_dot_in_rx: bool| {
        let mut stmt_alts = vec![
            seq(vec![symbol("id"), string(";")]),
            seq(vec![symbol("flt"), string(";")]),
            seq(vec![symbol("ext_open"), string(";")]),
            seq(vec![string("{"), symbol("inner"), symbol("ext_mark")]),
        ];
        if with_at_rival {
            stmt_alts.push(seq(vec![symbol("at_id"), string(";")]));
        }
        let mut inner_tail = vec![
            seq(vec![string(","), string("k")]),
            string("k"),
            json!({"type": "BLANK"}),
        ];
        if with_dot_in_rx {
            inner_tail.push(seq(vec![string("."), string("k")]));
        }
        let mut rules = tensor_json::Map::new();
        rules.insert("root".into(), json!({"type": "REPEAT", "content": symbol("stmt")}));
        rules.insert("stmt".into(), choice(stmt_alts));
        rules.insert("inner".into(), seq(vec![symbol("num"), choice(inner_tail)]));
        rules.insert("id".into(), pattern("[a-z]+"));
        rules.insert("flt".into(), pattern("\\.[0-9]+"));
        rules.insert("num".into(), pattern("[0-9]+"));
        if with_at_rival {
            rules.insert("at_id".into(), pattern("[a-z]+@"));
        }
        json!({
            "name": name,
            "word": "id",
            "externals": [symbol("ext_open"), symbol("ext_mark")],
            "extras": [pattern("[ \\t]+")],
            "rules": rules,
        })
        .to_string()
    };

    let scanner_json = |open_prim: &str, mark_prim: &str| {
        let open_entry = if open_prim == "eof" {
            json!({"external": "ext_open", "primitive": "eof"})
        } else {
            json!({"external": "ext_open", "primitive": "literal", "text": "\""})
        };
        let mark_entry = if mark_prim == "eof" {
            json!({"external": "ext_mark", "primitive": "eof"})
        } else {
            json!({"external": "ext_mark", "primitive": "literal", "text": "}"})
        };
        json!({"version": 1, "tokens": [open_entry, mark_entry]}).to_string()
    };

    let check_eof = |grammar: &str, scanner: &str, expect_end: bool, label: &str| {
        let compiled = compile_grammar_json(grammar, Some(scanner)).expect(label);
        let reloaded = Language::from_bytes(&compiled.to_bytes()).expect(label);
        for lang in [&compiled, &reloaded] {
            let (state, pos) = advance(lang, b"{ 1", 2);
            let (mode, _) = lang.table.modes(state).expect("state has mode");
            let tok = next_token(&lang.lexer, mode, b"{ 1", pos);
            if expect_end {
                let tok = tok.expect(label);
                assert_eq!(lang.symbol_name(tok.symbol), "end", "{label}");
                assert_eq!((tok.start, tok.end), (3, 3), "{label}");
            } else {
                assert!(tok.is_none(), "{label}: expected None, got {tok:?}");
            }
        }
    };

    // Positive control: zero rivals and matching empty EOF external sets borrow Eof::End.
    let pos_grammar = build_grammar("synth_eof_pos", false, false);
    let pos_scanner = scanner_json("literal", "literal");
    check_eof(&pos_grammar, &pos_scanner, true, "positive");

    // Negative 1: receiver-only '.' is rivaled by entry's '\\.[0-9]+'.
    check_eof(
        &build_grammar("synth_eof_neg_dot", false, true),
        &pos_scanner,
        false,
        "receiver-only rival",
    );

    // Negative 2: entry-only '[a-z]+@' rivals receiver's shared word/keyword.
    check_eof(
        &build_grammar("synth_eof_neg_at", true, false),
        &pos_scanner,
        false,
        "entry-only word rival",
    );

    // Negative 3a & 3b: donor-only or receiver-only EOF-capable external blocks borrowing.
    check_eof(
        &pos_grammar,
        &scanner_json("eof", "literal"),
        false,
        "donor-only eof external",
    );
    check_eof(
        &pos_grammar,
        &scanner_json("literal", "eof"),
        false,
        "receiver-only eof external",
    );

    // Budget control: tight lexgen stage budget refuses cleanly without panicking.
    let mut tight = CompileLimits::default();
    tight.max_stage_work[5] = 1;
    let err = compile_grammar_json_with_limits(&pos_grammar, Some(&pos_scanner), tight)
        .expect_err("tight lexgen budget must refuse cleanly");
    assert_eq!(err.kind, CompileErrorKind::Resource, "{err}");
}
