#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use super::{advance, assert_token, choice, compile_grammar_json, pattern, seq, string, symbol};
use tensor_json::json;
use tensor_engine::{Language, dump::dump2, lexer::next_token, parse::parse, tree::NodeRef};

fn collect_errors<'a, 'l>(node: NodeRef<'a, 'l>, out: &mut Vec<NodeRef<'a, 'l>>) {
    if node.is_error() {
        out.push(node);
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i) {
            collect_errors(child, out);
        }
    }
}

fn contains_kind(node: NodeRef<'_, '_>, kind: &str) -> bool {
    if node.kind() == kind {
        return true;
    }
    (0..node.child_count()).any(|i| node.child(i).is_some_and(|c| contains_kind(c, kind)))
}

#[test]
fn control_3a_no_cross_mode_delimiter_leak_in_error() {
    let grammar = json!({
        "name": "control_3a",
        "extras": [pattern("[ \\t\\n]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![
                    string("m1"),
                    symbol("id"),
                    choice(vec![symbol("tick"), json!({"type": "BLANK"})]),
                    string(";"),
                ]),
                seq(vec![string("m2"), symbol("q")]),
            ]),
            "q": seq(vec![string("'"), string("a"), string("'")]),
            "tick": pattern("'[x-z]+"),
            "id": pattern("[x-z]+"),
        }
    });
    let lang = compile_grammar_json(&grammar.to_string(), None).expect("compile 3a");
    let reloaded = Language::from_bytes(&lang.to_bytes()).expect("roundtrip 3a");

    for language in [&lang, &reloaded] {
        assert!(!parse(language, b"m2 ' a '").root().has_error());
        assert!(!parse(language, b"m1 xy ;").root().has_error());
        assert!(!parse(language, b"m1 xy 'z ;").root().has_error());

        let stray = parse(language, b"m1 x ' ;");
        assert!(stray.root().has_error());
        let mut errors = Vec::new();
        collect_errors(stray.root(), &mut errors);
        assert!(!errors.is_empty());
        assert!(
            !contains_kind(stray.root(), "'"),
            "stray quote delimiter leaked into ERROR from another mode:\n{}",
            dump2(&stray)
        );
        for err in errors {
            assert_eq!(err.byte_range(), 5..6);
        }
    }
}

#[test]
fn control_3b_longest_match_prefix_protection_and_keyword_rank() {
    let grammar = json!({
        "name": "control_3b",
        "word": "word",
        "extras": [pattern("[ \\t\\n]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("m1"), symbol("word"), string(";")]),
                seq(vec![
                    string("m2"),
                    symbol("word"),
                    choice(vec![string("<"), string("<-")]),
                    symbol("word"),
                    string(";"),
                ]),
                seq(vec![
                    string("m3"),
                    choice(vec![string("kw"), symbol("word")]),
                    string(";"),
                ]),
            ]),
            "word": pattern("[a-z]+"),
        }
    });
    let lang = compile_grammar_json(&grammar.to_string(), None).expect("compile 3b");
    let reloaded = Language::from_bytes(&lang.to_bytes()).expect("roundtrip 3b");

    for language in [&lang, &reloaded] {
        assert!(!parse(language, b"m2 a < z ;").root().has_error());
        assert!(!parse(language, b"m2 x <- y ;").root().has_error());
        assert!(!parse(language, b"m3 kw ;").root().has_error());

        // Keyword rank: longer word match beats shorter "kw" prefix.
        let (state_kw, pos_kw) = advance(language, b"m3 kwx ;", 1);
        let (mode_kw, _) = language.table.modes(state_kw).unwrap();
        assert_token(language, mode_kw, b"m3 kwx ;", pos_kw, "word", (3, 6));

        // Longest-match prefix protection at recovery boundary: "<-" is NOT split into "<" + "-".
        let recovery_tree = parse(language, b"m1 k2 <- x ;");
        assert!(recovery_tree.root().has_error());
        assert!(
            !contains_kind(recovery_tree.root(), "<"),
            "split '<-' into '<' during recovery:\n{}",
            dump2(&recovery_tree)
        );
        assert!(
            contains_kind(recovery_tree.root(), "<-"),
            "expected '<-' in recovery:\n{}",
            dump2(&recovery_tree)
        );

        let (state_m1, pos_m1) = advance(language, b"m1 ", 1);
        let (mode_m1, _) = language.table.modes(state_m1).unwrap();
        let tok_lt = next_token(&language.lexer, mode_m1, b"m1 <-", pos_m1);
        assert!(
            tok_lt.is_none_or(|t| language.symbol_name(t.symbol) != "<"),
            "direct Mode A unexpectedly lexed '<' at '<-'"
        );
    }
}

#[test]
fn control_3c_external_scanner_delimited_run_arbitration() {
    let grammar = json!({
        "name": "control_3c",
        "externals": [symbol("ext_run")],
        "extras": [pattern("[ \\t]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("q"), symbol("ext_run"), string("}")]),
                seq(vec![string("p"), symbol("id"), string(";")]),
                seq(vec![string("k"), string("zz"), symbol("id"), string(";")]),
            ]),
            "id": pattern("[a-z]+"),
        }
    });
    let scanner = r#"{
        "version": 1,
        "tokens": [
            {
                "external": "ext_run",
                "primitive": "until",
                "prefixes": [""],
                "stops": ["}", "\n"],
                "recovery": true
            }
        ]
    }"#;
    let lang = compile_grammar_json(&grammar.to_string(), Some(scanner)).expect("compile 3c");
    let bytes = lang.to_bytes();
    let reloaded = Language::from_bytes(&bytes).expect("roundtrip 3c");

    for input in [
        &b"q body }"[..],
        &b"q bad ;\n"[..],
        &b"p abcd ;"[..],
        &b"p ! \n"[..],
        &b"k zz abcd ;"[..],
    ] {
        let d1 = dump2(&parse(&lang, input));
        let d2 = dump2(&parse(&reloaded, input));
        assert_eq!(d1, d2, "round-trip dump mismatch on {input:?}");
    }
    assert!(!parse(&lang, b"q body }").root().has_error());
    assert!(!parse(&lang, b"p abcd ;").root().has_error());
    assert!(!parse(&lang, b"k zz abcd ;").root().has_error());

    // `external_arb` arbitration: valid internal `id` outranks `ext_run` on `p abcd ;` and `k zz abcd ;`.
    let p_ok = parse(&reloaded, b"p abcd ;");
    assert!(!contains_kind(p_ok.root(), "ext_run"), "{}", dump2(&p_ok));
    assert!(contains_kind(p_ok.root(), "id"), "{}", dump2(&p_ok));
    let k_ok = parse(&reloaded, b"k zz abcd ;");
    assert!(!contains_kind(k_ok.root(), "ext_run"), "{}", dump2(&k_ok));
    assert!(contains_kind(k_ok.root(), "id"), "{}", dump2(&k_ok));

    // `q bad ;\n`: `ext_run` matches `bad ;` up to `\n`, leaving `q (0..1)`, `ext_run (1..7)`,
    // and trailing `ERROR (7..8)` inside `ERROR (0..8)`.
    let q_bad = parse(&reloaded, b"q bad ;\n");
    assert!(q_bad.root().has_error(), "expected error on `q bad ;\\n`:\n{}", dump2(&q_bad));
    assert!(
        contains_kind(q_bad.root(), "ext_run"),
        "expected `ext_run` in `q bad ;\\n`:\n{}",
        dump2(&q_bad)
    );
    let mut q_errors = Vec::new();
    collect_errors(q_bad.root(), &mut q_errors);
    assert!(!q_errors.is_empty(), "expected ERROR node in `q bad ;\\n`:\n{}", dump2(&q_bad));
    assert_eq!(q_errors[0].byte_range(), 0..8);
    assert!(
        !q_bad.root().to_sexp().contains("MISSING"),
        "unexpected MISSING in `q bad ;\\n`:\n{}",
        dump2(&q_bad)
    );

    // `p ! \n`: `!` forces recovery ERROR containing `ext_run` (1..4, `recovery: true`) and trailing ERROR (4..5, `\n`).
    let p_err = parse(&reloaded, b"p ! \n");
    assert!(p_err.root().has_error(), "expected error on `p ! \\n`:\n{}", dump2(&p_err));
    assert!(
        contains_kind(p_err.root(), "ext_run"),
        "expected recovery `ext_run` inside ERROR for `p ! \\n`:\n{}",
        dump2(&p_err)
    );
    let mut p_errors = Vec::new();
    collect_errors(p_err.root(), &mut p_errors);
    assert!(!p_errors.is_empty(), "expected ERROR node in `p ! \\n`:\n{}", dump2(&p_err));
    assert_eq!(p_errors[0].byte_range(), 0..5);
}

#[test]
fn partitioned_unified_dfa_fallback_under_reduced_max_states() {
    let grammar = json!({
        "name": "unified_partition_ctrl",
        "extras": [pattern("[ \\t]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("aa"), string("xx"), string(";")]),
                seq(vec![string("bb"), string("'"), string("yy"), string("'")]),
                seq(vec![string("cc"), pattern("[ \\t]+barxyz"), string(";")]),
                seq(vec![string("dd"), choice(vec![string("<"), string("<-")]), symbol("id"), string(";")]),
            ]),
            "id": pattern("[a-z]+"),
        }
    })
    .to_string();

    let baseline = compile_grammar_json(&grammar, None).expect("compile baseline");
    let mut partitioned = None;
    for limit in (6..=40).step_by(2) {
        if let Ok(lang) = tensor_engine::compile::compile_grammar_json_with_unified_max_states(
            &grammar, None, limit,
        ) && lang.lexer.unified_partitions_len() >= 2
        {
            partitioned = Some(lang);
            break;
        }
    }
    let partitioned = partitioned.expect("reduced max_states must trigger >=2 UnifiedDfa partitions");
    let reloaded = Language::from_bytes(&partitioned.to_bytes()).expect("roundtrip partitioned");
    assert_eq!(
        reloaded.lexer.unified_partitions_len(),
        partitioned.lexer.unified_partitions_len()
    );

    for sample in [
        &b"aa xx ;"[..],
        &b"bb ' yy '"[..],
        &b"cc barxyz ;"[..],
        &b"dd <- abc ;"[..],
        &b"dd z ' ;"[..],
        &b"dd ! <- abc ;"[..],
    ] {
        let expected = dump2(&parse(&baseline, sample));
        let got_compiled = dump2(&parse(&partitioned, sample));
        let got_reloaded = dump2(&parse(&reloaded, sample));
        assert_eq!(got_compiled, expected, "partitioned compiled mismatch on {sample:?}");
        assert_eq!(got_reloaded, expected, "partitioned reloaded mismatch on {sample:?}");
    }

    let stray = parse(&reloaded, b"dd z ' ;");
    assert!(stray.root().has_error());
    assert!(
        !contains_kind(stray.root(), "'"),
        "partitioned fallback leaked isolated quote delimiter:\n{}",
        dump2(&stray)
    );
}

#[test]
fn control_m4b_isolated_delimiter_with_non_separator_extra() {
    let grammar = json!({
        "name": "control_m4b_iso",
        "extras": [
            pattern("[ \\t\\n]+"),
            pattern("#[^\\n]*"),
        ],
        "rules": {
            "root": choice(vec![
                seq(vec![
                    string("m1"),
                    symbol("id"),
                    choice(vec![symbol("tick"), json!({"type": "BLANK"})]),
                    string(";"),
                ]),
                seq(vec![string("m2"), symbol("q")]),
                seq(vec![string("m3"), symbol("id"), string("+"), symbol("id"), string(";")]),
            ]),
            "q": seq(vec![string("'"), string("a"), string("'")]),
            "tick": pattern("'[x-z]+"),
            "id": pattern("[x-z]+"),
        }
    });
    let lang = compile_grammar_json(&grammar.to_string(), None).expect("compile m4b iso");
    let reloaded = Language::from_bytes(&lang.to_bytes()).expect("roundtrip m4b iso");

    for language in [&lang, &reloaded] {
        assert!(!parse(language, b"m2 ' a '").root().has_error());
        assert!(!parse(language, b"m1 xy # cmt\n ;").root().has_error());
        assert!(!parse(language, b"m1 xy 'z ;").root().has_error());
        assert!(!parse(language, b"m3 x + z ;").root().has_error());

        // Even with non-separator extras widening modes, an isolated cross-mode
        // delimiter never leaks into ERROR.
        let stray = parse(language, b"m1 x ' ;");
        assert!(stray.root().has_error());
        let mut errors = Vec::new();
        collect_errors(stray.root(), &mut errors);
        assert!(!errors.is_empty());
        assert!(
            !contains_kind(stray.root(), "'"),
            "stray isolated delimiter leaked into ERROR:\n{}",
            dump2(&stray)
        );
        for err in errors {
            assert_eq!(err.byte_range(), 5..6);
        }
    }
}

#[test]
fn control_m4b_tiebreak_direct_valid_vs_longest_global() {
    let grammar = json!({
        "name": "control_m4b_tiebreak",
        "word": "word",
        "extras": [pattern("[ \\t]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("m1"), symbol("word"), string("<"), symbol("word"), string(";")]),
                seq(vec![string("m2"), symbol("word"), string("<-"), symbol("word"), string(";")]),
                seq(vec![string("m3"), symbol("word"), string(";")]),
                seq(vec![string("m4"), string("kw"), string(";")]),
            ]),
            "word": pattern("[a-z]+"),
        }
    });
    let lang = compile_grammar_json(&grammar.to_string(), None).expect("compile m4b tiebreak");
    let reloaded = Language::from_bytes(&lang.to_bytes()).expect("roundtrip m4b tiebreak");

    for language in [&lang, &reloaded] {
        // Positive controls: direct valid parses cleanly.
        assert!(!parse(language, b"m1 a < b ;").root().has_error());
        assert!(!parse(language, b"m2 a <- b ;").root().has_error());
        assert!(!parse(language, b"m3 a ;").root().has_error());
        assert!(!parse(language, b"m4 kw ;").root().has_error());

        // Longest global operator prefix protection: when `m1` expects `<` after `a`,
        // an error token before `<-` must NOT split `<-` into `<` + `-`.
        let blocked = parse(language, b"m1 a ! <- b ;");
        assert!(blocked.root().has_error());
        assert!(
            !contains_kind(blocked.root(), "<"),
            "longest_global failed to block '<' prefix of '<-':\n{}",
            dump2(&blocked)
        );
        assert!(
            contains_kind(blocked.root(), "<-"),
            "expected '<-' recovery match:\n{}",
            dump2(&blocked)
        );

        // When NOT strictly prefix-blocked, valid `best_direct` `<` wins during recovery.
        let unblocked = parse(language, b"m1 a ! < b ;");
        assert!(unblocked.root().has_error());
        assert!(
            contains_kind(unblocked.root(), "<") && !contains_kind(unblocked.root(), "<-"),
            "valid direct '<' should win when not prefix-blocked:\n{}",
            dump2(&unblocked)
        );

        // Direct mode in `m3` preserves `word` (`kw` is only a keyword in `m4`).
        let direct_word = parse(language, b"m3 kw ;");
        assert!(!direct_word.root().has_error());
        assert!(
            contains_kind(direct_word.root(), "word") && !contains_kind(direct_word.root(), "kw"),
            "direct 'word' should outrank cross-mode keyword 'kw':\n{}",
            dump2(&direct_word)
        );
    }
}

#[test]
fn control_m4b_after_separator_external_arb_and_long_sep_run() {
    let grammar = json!({
        "name": "control_m4b_sep_arb",
        "externals": [symbol("ext_run")],
        "extras": [pattern("[ \\t]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("q"), symbol("ext_run"), string("}")]),
                seq(vec![string("p"), symbol("id"), string(";")]),
                seq(vec![string("k"), string("zz"), symbol("id"), string(";")]),
            ]),
            "id": pattern("[a-z]+"),
        }
    });
    let scanner = r#"{
        "version": 1,
        "tokens": [
            {
                "external": "ext_run",
                "primitive": "until",
                "prefixes": [""],
                "stops": ["}", "\n"],
                "recovery": true
            }
        ]
    }"#;
    let lang = compile_grammar_json(&grammar.to_string(), Some(scanner)).expect("compile m4b sep");
    let reloaded = Language::from_bytes(&lang.to_bytes()).expect("roundtrip m4b sep");

    let mut long_sep = b"p ".to_vec();
    long_sep.extend_from_slice(&vec![b' '; 256]);
    long_sep.extend_from_slice(b"! abcd ;");

    for input in [
        &b"   q body }"[..],
        &b"   q bad ;\n"[..],
        &b"   p   ! \n"[..],
        &b"   k   zz abcd ;"[..],
        &long_sep[..],
    ] {
        let d1 = dump2(&parse(&lang, input));
        let d2 = dump2(&parse(&reloaded, input));
        assert_eq!(d1, d2, "round-trip dump mismatch on {input:?}");
    }
    assert!(!parse(&reloaded, b"   q body }").root().has_error());
    assert!(!parse(&reloaded, b"   k   zz abcd ;").root().has_error());
    assert!(parse(&reloaded, &long_sep).root().has_error());
}

#[test]
fn control_m4b_no_scanner_quote_subset_empty_error() {
    let grammar = json!({
        "name": "control_m4b_quote_subset",
        "extras": [pattern("[ \\t\\n]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![string("m1"), symbol("id"), string(";")]),
                seq(vec![string("m2"), symbol("id"), string("+"), symbol("id"), string(";")]),
                seq(vec![string("m3"), symbol("id"), string("*"), symbol("id"), string(";")]),
                seq(vec![string("m4"), string("'"), symbol("id"), string("'"), string(";")]),
            ]),
            "id": pattern("[a-z]+"),
        }
    });
    let lang = compile_grammar_json(&grammar.to_string(), None).expect("compile quote subset");
    let reloaded = Language::from_bytes(&lang.to_bytes()).expect("roundtrip quote subset");

    for language in [&lang, &reloaded] {
        // Positive controls: quote delimiter works inside its own mode (`m4`),
        // and ordinary `m1` parses cleanly.
        assert!(!parse(language, b"m4 'abc' ;").root().has_error());
        assert!(!parse(language, b"m1 xyz ;").root().has_error());

        // Negative control: stray `'` in Mode A (`m1`) must NOT leak through
        // `error_mode` as a non-ERROR token child inside `ERROR 5..6`.
        let tree = parse(language, b"m1 x ' ;");
        assert!(tree.root().has_error());
        assert!(
            !contains_kind(tree.root(), "'"),
            "stray quote delimiter leaked into ERROR:\n{}",
            dump2(&tree)
        );
        let mut errors = Vec::new();
        collect_errors(tree.root(), &mut errors);
        assert!(!errors.is_empty());
        for err in errors {
            assert_eq!(err.byte_range(), 5..6);
            assert!(
                (0..err.child_count()).all(|i| err.child(i).is_some_and(|c| c.is_error())),
                "expected ERROR 5..6 with zero non-ERROR token children:\n{}",
                dump2(&tree)
            );
        }

        let extra_err = parse(language, b"m1 x ' y ;");
        assert!(extra_err.root().has_error());
        assert!(
            !contains_kind(extra_err.root(), "'"),
            "stray quote delimiter leaked before id:\n{}",
            dump2(&extra_err)
        );
    }
}

#[test]
fn control_m4b_donor_coadmits_double_respects_external_mask() {
    let scanner = r#"{
        "version": 1,
        "tokens": [
            {
                "external": "ext_a",
                "primitive": "until",
                "prefixes": ["@"],
                "stops": [" ", "\t", "="],
                "recovery": false
            }
        ]
    }"#;

    // Negative control: receiver `R` (`m1 ( = id | ext_a ) ;`) expects sole `=`
    // with external mask `[ext_a]`. Observing donor `D` (`m2 ( = | == ) id ;`)
    // has empty external mask `[] != [ext_a]`, so `==` must NOT be co-admitted into `R`.
    let disjoint_mask_grammar = json!({
        "name": "control_m4b_donor_disjoint",
        "externals": [symbol("ext_a")],
        "extras": [pattern("[ \\t]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![
                    string("m1"),
                    choice(vec![seq(vec![string("="), symbol("id")]), symbol("ext_a")]),
                    string(";"),
                ]),
                seq(vec![string("m2"), choice(vec![string("="), string("==")]), symbol("id"), string(";")]),
            ]),
            "id": pattern("[a-z]+"),
        }
    });
    let lang_neg = compile_grammar_json(&disjoint_mask_grammar.to_string(), Some(scanner))
        .expect("compile disjoint donor");
    let reloaded_neg =
        Language::from_bytes(&lang_neg.to_bytes()).expect("roundtrip disjoint donor");
    for language in [&lang_neg, &reloaded_neg] {
        let (state_r, pos_r) = advance(language, b"m1 ==", 1);
        let (mode_r, _) = language.table.modes(state_r).unwrap();
        assert_eq!(pos_r, 2);
        assert_token(language, mode_r, b"m1 ==", pos_r, "=", (3, 4));
    }

    // Positive control: when an observing donor shares exact external mask `[ext_a]`
    // (`m3 ( ( = | == ) id | ext_a ) ;`), `==` IS co-admitted into `R`.
    let matching_mask_grammar = json!({
        "name": "control_m4b_donor_matching",
        "externals": [symbol("ext_a")],
        "extras": [pattern("[ \\t]+")],
        "rules": {
            "root": choice(vec![
                seq(vec![
                    string("m1"),
                    choice(vec![seq(vec![string("="), symbol("id")]), symbol("ext_a")]),
                    string(";"),
                ]),
                seq(vec![
                    string("m3"),
                    choice(vec![
                        seq(vec![choice(vec![string("="), string("==")]), symbol("id")]),
                        symbol("ext_a"),
                    ]),
                    string(";"),
                ]),
            ]),
            "id": pattern("[a-z]+"),
        }
    });
    let lang_pos = compile_grammar_json(&matching_mask_grammar.to_string(), Some(scanner))
        .expect("compile matching donor");
    let reloaded_pos =
        Language::from_bytes(&lang_pos.to_bytes()).expect("roundtrip matching donor");
    for language in [&lang_pos, &reloaded_pos] {
        let (state_r, pos_r) = advance(language, b"m1 ==", 1);
        let (mode_r, _) = language.table.modes(state_r).unwrap();
        assert_eq!(pos_r, 2);
        assert_token(language, mode_r, b"m1 ==", pos_r, "==", (3, 5));
    }
}
