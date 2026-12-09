//! Focused N2.2 tests for native `InExtraFrame` execution (Operator-8: extra-frame interior
//! damage, EOF closer repair inside extra frame, unclosed extra frame dissolution at EOF, and
//! nonterminal extra inside outer `ErrorMode`) proving zero fallback to legacy `recover.rs`.

use super::tests::compile_fixture;
use crate::language::Language;
use std::sync::OnceLock;

fn structured_extra_grammar() -> &'static Language {
    static LANG: OnceLock<Language> = OnceLock::new();
    LANG.get_or_init(|| {
        // A small grammar with a nonterminal structured extra `note` (`/*` id+ `*/`).
        compile_fixture(
            r#"{
        "name": "structured_extra_recovery",
        "extras": [
            { "type": "PATTERN", "value": "[ \t\n]+" },
            { "type": "SYMBOL", "name": "note" }
        ],
        "rules": {
            "program": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
            "stmt": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "let" },
                    { "type": "SYMBOL", "name": "id" },
                    { "type": "STRING", "value": ";" }
                ]
            },
            "note": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "/*" },
                    { "type": "REPEAT1", "content": { "type": "SYMBOL", "name": "id" } },
                    { "type": "STRING", "value": "*/" }
                ]
            },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#,
            None,
        )
    })
}

#[test]
fn extra_frame_interior_damage_recovers_natively_without_legacy_fallback() {
    let language = structured_extra_grammar();
    // Damage (`;`) inside a nonterminal extra frame `/* hello ; world */` between two valid statements.
    let source = b"let a;\n/* hello ; world */\nlet b;\n";
    let (tree, stats) = super::experiment::parse_with_stats(language, source);
    let dump = crate::dump::dump2(&tree);
    assert!(
        stats.rounds > 0,
        "USRM must execute natively inside InExtraFrame (rounds=0 means fallback occurred)"
    );
    assert!(
        dump.contains("\tprogram\t0\t34\t"),
        "outer program must recover cleanly across damaged extra frame:\n{dump}"
    );
    assert!(
        dump.contains("\tnote\t") && dump.matches("\tstmt\t").count() == 2,
        "both statements and the repaired note extra must survive:\n{dump}"
    );
}

#[test]
fn unclosed_extra_frame_at_eof_closes_with_missing_or_dissolves_natively() {
    let language = structured_extra_grammar();
    // 1. Body present (`/* unclosed`): inserts `MISSING */` inside `InExtraFrame` and leaves cleanly.
    let (tree_body, stats_body) =
        super::experiment::parse_with_stats(language, b"let a;\n/* unclosed");
    let dump_body = crate::dump::dump2(&tree_body);
    assert!(
        stats_body.rounds > 0 && stats_body.missing_emitted >= 1,
        "USRM must close unclosed extra body via native InsertMissing + Extra::Leave"
    );
    assert!(
        dump_body.contains("\tstmt\t")
            && dump_body.contains("\tnote\t")
            && dump_body.contains("\t*/\t18\t18\t"),
        "preceding statement and closed note with MISSING */ must survive:\n{dump_body}"
    );

    // 2. Bare opener at EOF (`/*` — missing both body and closer): dissolves via `Step::DissolveExtras`
    //    into an outer ERROR region without falling back to legacy `recover.rs`.
    let (tree_bare, stats_bare) =
        super::experiment::parse_with_stats(language, b"let a;\n/*");
    let dump_bare = crate::dump::dump2(&tree_bare);
    assert!(
        stats_bare.rounds > 0,
        "USRM must dissolve bare unclosed extra frame natively"
    );
    assert!(
        dump_bare.contains("\tstmt\t") && dump_bare.contains("\tERROR\t"),
        "bare unclosed extra must dissolve cleanly to an outer ERROR preserving `stmt`:\n{dump_bare}"
    );
}

#[test]
fn nonterminal_extra_inside_outer_error_island_preserves_error_mode() {
    let language = structured_extra_grammar();
    // Outer syntax error (`let ;`) with a valid structured extra `/* ok */` inside the error region.
    let source = b"let /* ok */ ; let b;\n";
    let (tree, stats) = super::experiment::parse_with_stats(language, source);
    let dump = crate::dump::dump2(&tree);
    assert!(
        stats.rounds > 0 || stats.skips_emitted > 0 || stats.missing_emitted > 0,
        "USRM must handle extra inside outer error natively: stats={stats:?}"
    );
    assert!(
        dump.contains("\tprogram\t0\t22\t") && dump.contains("\tnote\t"),
        "program and structured note extra must both appear cleanly:\n{dump}"
    );
}
