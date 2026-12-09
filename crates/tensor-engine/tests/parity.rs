//! Full-tree parity scorecard and monotonic per-corpus floor.
//!
//! Pins: complete frozen TSDUMP/2 bytes (ordered anonymous/named nodes, fields,
//! spans, points, and flags). Mutants: normalizing dumps, omitting secondary
//! suffixes, deleting fixtures, aborting the scorecard at a compile refusal, or
//! allowing a matching count below a checked-in floor. Initial zero floors are
//! explicitly non-gating for parity; they are not claims of language support.

#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use crate::support::{lang_cache, ts2};

use lang_cache::compile_grammar_json;
use std::fs;
use std::path::Path;
use tensor_engine::{dump::dump2, parse::parse};

fn run_eof_recovery_fixtures(root: &Path, specs: &[(&str, &[&str])]) {
    for &(grammar_rel, fixtures) in specs {
        let path = root.join(grammar_rel);
        let scanner = fs::read_to_string(path.with_file_name("scanner.json")).ok();
        let grammar = fs::read_to_string(&path).unwrap();
        let compiled = compile_grammar_json(&grammar, scanner.as_deref()).unwrap();
        let loaded = tensor_engine::Language::from_owned_bytes(compiled.to_bytes()).unwrap();
        for fixture in fixtures {
            let fixture_path = root.join(fixture);
            let source = fs::read(&fixture_path).unwrap();
            let expected = fs::read_to_string(fixture_path.with_extension("ts2")).unwrap();
            lang_cache::assert_pair_dumps_and_controlled(
                &[&compiled, &loaded],
                &[(&source, &expected)],
                fixture,
            );
        }
    }
}

#[test]
fn eof_recovery_does_not_create_unobserved_context() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    run_eof_recovery_fixtures(
        &root,
        &[
            (
                "corpora/engine-recovery-v1/eof-twin.json",
                &[
                    "corpora/engine-recovery-v1/eof-twin-finished.txt",
                    "corpora/engine-recovery-v1/eof-twin-body.txt",
                    "corpora/engine-recovery-v1/eof-twin-unfinished.txt",
                    "corpora/engine-recovery-v1/eof-twin-open-body.txt",
                    "corpora/engine-recovery-v1/eof-twin-finished-semicolon.txt",
                    "corpora/engine-recovery-v1/eof-twin-semicolon.txt",
                ][..],
            ),
            (
                "corpora/engine-recovery-v1/eof-completion.json",
                &["corpora/engine-recovery-v1/eof-completion.txt"][..],
            ),
        ],
    );
}

#[test]
#[ignore = "full-grammar and holdout frozen pins; run via --ignored"]
fn frozen_eof_recovery_pins_do_not_create_unobserved_context() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (haskell_grammar, haskell_scanner) = lang_cache::load_repo_grammar("haskell");
    let haskell = compile_grammar_json(&haskell_grammar, haskell_scanner.as_deref())
        .expect("Haskell grammar compiles");
    let hs_src = fs::read(root.join("corpora/engine-haskell-malformed-v1/half_call.hs")).unwrap();
    let hs_oracle =
        fs::read_to_string(root.join("corpora/engine-haskell-malformed-v1/half_call.ts2"))
            .unwrap();
    assert_eq!(dump2(&parse(&haskell, &hs_src)), hs_oracle);
    run_eof_recovery_fixtures(
        &root,
        &[
            (
                "grammars/dart/grammar.json",
                &[
                    "corpora/engine-recovery-v1/type-prefix.dart",
                    "corpora/engine-recovery-v1/type-prefix-comment.dart",
                    "corpora/engine-recovery-v1/hidden-word.dart",
                    "corpora/engine-recovery-v1/hidden-word-newline.dart",
                    "corpora/engine-dart-v1/strings.dart",
                    "corpora/engine-recovery-v1/discarded-unit.dart",
                    "corpora/engine-recovery-v1/resumed-unit.dart",
                    "corpora/engine-recovery-v1/complete-unit.dart",
                ][..],
            ),
            (
                "grammars/perl/grammar.json",
                &[
                    "corpora/engine-recovery-v1/nonempty-region.pl",
                    "corpora/engine-recovery-v1/empty-region.pl",
                    "corpora/engine-recovery-v1/empty-region-caller.pl",
                    "corpora/engine-recovery-v1/attribute-eof.pl",
                    "corpora/engine-recovery-v1/sub-owner-partial.pl",
                    "corpora/engine-recovery-v1/sub-owner-partial-region.pl",
                    "corpora/engine-recovery-v1/sub-owner-partial-lf.pl",
                    "corpora/engine-recovery-v1/sub-owner-keyword.pl",
                    "corpora/engine-recovery-v1/sub-owner-forward.pl",
                    "corpora/engine-recovery-v1/sub-owner-forward-third.pl",
                    "corpora/engine-recovery-v1/clean-error-forest.pl",
                    "corpora/engine-recovery-v1/sub-owner-four.pl",
                    "corpora/engine-recovery-v1/sub-owner-calls.pl",
                    "corpora/engine-recovery-v1/sub-owner-nested.pl",
                    "corpora/engine-recovery-v1/sub-owner-repeated.pl",
                    "corpora/engine-recovery-v1/sub-owner-body.pl",
                    "corpora/engine-recovery-v1/sub-owner-single.pl",
                    "corpora/engine-perl-malformed-v1/unterminated_string.pl",
                    "corpora/engine-recovery-v1/eof-arrow.pl",
                    "corpora/engine-perl-malformed-v1/half_call.pl",
                ][..],
            ),
            (
                "grammars/moonbit/grammar.json",
                &[
                    "corpora/engine-moonbit-malformed-v1/half_assignment.mbt",
                    "corpora/engine-moonbit-malformed-v1/half_call.mbt",
                    "corpora/engine-moonbit-malformed-v1/missing_brace.mbt",
                    "corpora/engine-moonbit-malformed-v1/stray_token.mbt",
                    "corpora/engine-recovery-v1/terminator-word.mbt",
                ][..],
            ),
            (
                "grammars/ocaml/ocaml-interface/grammar.json",
                &[
                    "corpora/engine-ocaml_interface-malformed-v1/missing_end.mli",
                    // A deep unfinished type: the reference inserts the `)` that
                    // closes the parenthesized_type at the error point and re-anchors
                    // on the following `val`, instead of absorbing the rest of the
                    // file into the open codomain.
                    "corpora/engine-ocaml_interface-malformed-v1/missing_paren.mli",
                ][..],
            ),
            (
                "grammars/ocaml/ocaml/grammar.json",
                &[
                    "corpora/engine-ocaml-malformed-v1/half_call.ml",
                    "corpora/engine-ocaml-malformed-v1/missing_paren.ml",
                    "corpora/engine-ocaml-malformed-v1/missing_end.ml",
                    "corpora/engine-ocaml-malformed-v1/half_assignment.ml",
                ][..],
            ),
            (
                "grammars/scala/grammar.json",
                &[
                    "corpora/engine-scala-malformed-v1/stray_token.scala",
                    "corpora/engine-scala-malformed-v1/missing_paren.scala",
                    "corpora/engine-scala-malformed-v1/half_call.scala",
                    "corpora/engine-recovery-v1/layout-boundary.scala",
                ][..],
            ),
        ],
    );
}

/// Pins large-oracle scoring without an external file; mutants require the full
/// dump, ignore length, or compare only a prefix instead of all oracle bytes.
#[test]
fn external_oracle_digest_scores_the_complete_dump() {
    let expected = b"TSDUMP/2\ncomplete frozen oracle bytes\n";
    let digest = tensor_engine::sha256::hex(&tensor_engine::sha256::sha256(expected));
    let fixture = ts2::Fixture {
        source: "fixture.ext".into(),
        expected: Vec::new(),
        expected_digest: Some((digest, expected.len())),
        malformed: false,
    };
    assert!(fixture.matches(expected));
    assert!(!fixture.matches(&expected[..expected.len() - 1]));
    let mut changed = expected.to_vec();
    changed[10] ^= 1;
    assert!(!fixture.matches(&changed));
}
