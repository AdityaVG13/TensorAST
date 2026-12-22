use super::{Grammar, cached_language, cached_pair, compile_pair, sha256_hex};
use crate::support::par;
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

#[test]
#[ignore = "full-grammar and holdout frozen pins; run via --ignored"]
#[allow(clippy::too_many_lines)]
fn frozen_malformed_eof_regions_keep_the_real_document_root() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cases: &[(Grammar, &str, &str)] = &[
        (
            Grammar::Kotlin,
            "corpora/engine-kotlin-malformed-v1/unterminated_string.kt",
            "corpora/engine-kotlin-malformed-v1/unterminated_string.ts2",
        ),
        (
            Grammar::Kotlin,
            "corpora/engine-kotlin-malformed-v1/half_call.kt",
            "corpora/engine-kotlin-malformed-v1/half_call.ts2",
        ),
        (
            Grammar::Moonbit,
            "corpora/engine-moonbit-malformed-v1/unterminated_string.mbt",
            "corpora/engine-moonbit-malformed-v1/unterminated_string.ts2",
        ),
        (
            Grammar::Haskell,
            "corpora/engine-haskell-malformed-v1/stray_token.hs",
            "corpora/engine-haskell-malformed-v1/stray_token.ts2",
        ),
        (
            Grammar::Swift,
            "corpora/engine-swift-malformed-v1/unterminated_string.swift",
            "corpora/engine-swift-malformed-v1/unterminated_string.ts2",
        ),
        (
            Grammar::Swift,
            "corpora/engine-swift-malformed-v1/sweep_errors_duplicate.swift",
            "corpora/engine-swift-malformed-v1/sweep_errors_duplicate.ts2",
        ),
        (
            Grammar::Swift,
            "corpora/engine-swift-malformed-v1/missing_paren.swift",
            "corpora/engine-swift-malformed-v1/missing_paren.ts2",
        ),
        (
            Grammar::Swift,
            "corpora/engine-swift-malformed-v1/missing_brace.swift",
            "corpora/engine-swift-malformed-v1/missing_brace.ts2",
        ),
        (
            Grammar::Lua,
            "corpora/kernel-lua-probes-v1/pin_main_009.lua",
            "corpora/kernel-lua-probes-v1/pin_main_009.ts2",
        ),
        (
            Grammar::Ruby,
            "corpora/engine-ruby-malformed-v1/missing_paren.rb",
            "corpora/engine-ruby-malformed-v1/missing_paren.ts2",
        ),
        (
            Grammar::Ruby,
            "corpora/engine-ruby-malformed-v1/half_call.rb",
            "corpora/engine-ruby-malformed-v1/half_call.ts2",
        ),
        (
            Grammar::Ruby,
            "corpora/engine-ruby-malformed-v1/half_assignment.rb",
            "corpora/engine-ruby-malformed-v1/half_assignment.ts2",
        ),
        (
            Grammar::Ruby,
            "corpora/engine-ruby-malformed-v1/unterminated_heredoc.rb",
            "corpora/engine-ruby-malformed-v1/unterminated_heredoc.ts2",
        ),
        (
            Grammar::Perl,
            "corpora/engine-perl-malformed-v1/broken_regex.pl",
            "corpora/engine-perl-malformed-v1/broken_regex.ts2",
        ),
    ];
    for &(grammar, source_path, oracle_path) in cases {
        let source = std::fs::read(root.join(source_path)).expect("frozen source");
        let oracle = std::fs::read_to_string(root.join(oracle_path)).expect("oracle dump");
        assert_eq!(dump2(&parse(cached_language(grammar), &source)), oracle);
    }

    // The last call can complete during recovery. Extra open groups move
    // the caller across the summary boundary. Digests are complete oracle dumps.
    let swift = cached_language(Grammar::Swift);
    let source =
        "struct v{letv\n\n    funcv()->v{1\n        if 1((\"\"){}\n        v}}\n\n v=1()\n\n1";
    for (extra, expected) in [
        (0, "cf3b73fd1b2a7cb35cbfbe28e258bb0fc85df340e7e908a5144b59d9af511e84"),
        (2, "94a73fe2867b02b93d6c8ce0b02a38df1f904edea8cf32708de8ff8768d1eb9d"),
        (3, "fb22bea9d1d28fb3afaff8feb641c49f5e74d79af1270a049e6fb7da94f71d97"),
    ] {
        let input = source.replace("if 1", &format!("if 1{}", "(".repeat(extra)));
        let dump = dump2(&parse(swift, input.as_bytes()));
        assert_eq!(sha256_hex(&dump), expected, "extra open groups: {extra}");
    }
    // Complete reference trees pin nested choices, completed list fields and EOF ownership.
    for (input, expected) in [
        (
            "if 1((try? f()\nlet forced = 1\nfunc l() -> T<X,Y>{x}\ndefer{x}",
            "41d25002aec1654c92e294e3bc4c3ad0698e2e9df8ae8472935ee9a2b5326095",
        ),
        ("if 1((x,y", "8d2afce7966741db22d9714f48d643c2609dfde9d34e3ba62ec583f2881e7526"),
        (
            "if 1((try! f()\nfunc l() -> T<X,Y>{x}",
            "70d71d6ec466e3e41133edd5dfa8ee928db7ae66dcc4572d1fe3ad20c8913703",
        ),
        ("if 1((v=F() { 2 }", "1067c0dda477696f771b41179bc984a090fcb1d90729b82078a11fa80fc8f8fa"),
        (
            "if 1((v=F()\n\ndo { 2 } catch X.foo(let x) { g(x) }",
            "258bf8bb6ef52794056cfb6cd13ebe5d8365836c2bdaec37154e3884c3815ea0",
        ),
    ] {
        let dump = dump2(&parse(swift, input.as_bytes()));
        assert_eq!(sha256_hex(&dump), expected, "{input}");
    }

    // An empty external error lookahead is not EOF: it cannot justify a closer.
    // Other modes do admit EOF lexically, even when the parser needs repair.
    let (compiled, loaded) = cached_pair(Grammar::Bash);
    for language in [compiled, loaded] {
        for (source_path, oracle_path) in [
            (
                "corpora/engine-bash-malformed-v1/quoted_parameter_prefix.sh",
                "corpora/engine-bash-malformed-v1/quoted_parameter_prefix.ts2",
            ),
            (
                "corpora/engine-bash-malformed-v1/half_pipeline.sh",
                "corpora/engine-bash-malformed-v1/half_pipeline.ts2",
            ),
            (
                "corpora/engine-bash-malformed-v1/missing_fi.sh",
                "corpora/engine-bash-malformed-v1/missing_fi.ts2",
            ),
            (
                "corpora/engine-bash-malformed-v1/missing_done.sh",
                "corpora/engine-bash-malformed-v1/missing_done.ts2",
            ),
            (
                "corpora/engine-bash-malformed-v1/missing_substitution.sh",
                "corpora/engine-bash-malformed-v1/missing_substitution.ts2",
            ),
            (
                "corpora/engine-bash-malformed-v1/unterminated_string.sh",
                "corpora/engine-bash-malformed-v1/unterminated_string.ts2",
            ),
        ] {
            let source = std::fs::read(root.join(source_path)).expect("bash source");
            let expected = std::fs::read_to_string(root.join(oracle_path)).expect("bash oracle");
            assert_eq!(dump2(&parse(language, &source)), expected);
        }
    }
}

#[test]
#[ignore = "full-grammar/holdout corpus walk; run via --ignored"]
fn malformed_rows_match_every_frozen_node_and_scanner_boundary() {
    // Mutants: first locally viable repair wins; lose a document root; insert
    // hidden values at EOF; fail to pop the scanner on MISSING ')'; normalize
    // ERROR to its final visible child and lose a consumed line-ending fence.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pins: tensor_json::Value = tensor_json::from_str(
        &std::fs::read_to_string(root.join("corpora/engine-recovery-v1/real-pins.json"))
            .expect("real recovery pins file"),
    )
    .expect("real recovery pins");
    let rows = pins["malformed"].as_array().expect("malformed rows");
    let toml_stems: Vec<String> = pins["toml_regressions"]
        .as_array()
        .expect("TOML pins")
        .iter()
        .map(|stem| stem.as_str().expect("fixture stem").to_owned())
        .collect();
    let per_row = par::map(rows, |row| {
        let mut row_mismatches = Vec::new();
        let name = row["language"].as_str().expect("language");
        let extension = row["extension"].as_str().expect("extension");
        let pair_owned;
        let (language, loaded) = if let Some(kind) = Grammar::from_name(name) {
            let pair = cached_pair(kind);
            (&pair.0, &pair.1)
        } else {
            let grammar =
                std::fs::read_to_string(root.join(format!("grammars/{name}/grammar.json")))
                    .expect("pinned grammar");
            let scanner =
                std::fs::read_to_string(root.join(format!("grammars/{name}/scanner.json"))).ok();
            pair_owned = compile_pair(&grammar, scanner.as_deref());
            (&pair_owned.0, &pair_owned.1)
        };
        let corpus = root.join(row["corpus"].as_str().expect("corpus"));
        let mut sources: Vec<_> = std::fs::read_dir(corpus)
            .expect("frozen malformed corpus")
            .map(|entry| entry.expect("fixture entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == extension))
            .collect();
        if name == "toml" {
            sources.extend(
                toml_stems
                    .iter()
                    .map(|stem| root.join(format!("corpora/kernel-toml-probes-v1/{stem}.toml"))),
            );
        }
        sources.sort();
        for path in sources {
            let source = std::fs::read(&path).expect("frozen source");
            let oracle = std::fs::read_to_string(path.with_extension("ts2")).expect("oracle dump");
            for (label, language) in [("compiled", &language), ("loaded", &loaded)] {
                let actual = dump2(&parse(language, &source));
                if actual != oracle {
                    row_mismatches.push(format!(
                        "{} ({label})\nEXPECTED:\n{oracle}ACTUAL:\n{actual}",
                        path.display()
                    ));
                }
            }
        }
        row_mismatches
    });
    let mismatches: Vec<String> = per_row.into_iter().flatten().collect();
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
