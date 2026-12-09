//! Synthetic `<15`-token controls for Invention 1 (`EndBorrowClass` / `MaterializedEndCell`).

use crate::table::EndBorrowClass;

#[test]
fn control_1a_self_nested_call_with_valid_external_cannot_borrow_end() {
    // 6-token grammar with external scanner token `_ext`:
    // `prog -> call*`, `call -> "f" "(" args ")" _ext?`, `args -> arg | args "," arg`, `arg -> "x" | call`.
    let language = crate::compile_grammar_json(
        r#"{
            "name": "abstract_control_1a",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "externals": [{ "type": "SYMBOL", "name": "_ext" }],
            "rules": {
                "prog": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "call" }
                },
                "call": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "f" },
                        { "type": "STRING", "value": "(" },
                        { "type": "SYMBOL", "name": "args" },
                        { "type": "STRING", "value": ")" },
                        {
                            "type": "CHOICE",
                            "members": [
                                { "type": "SYMBOL", "name": "_ext" },
                                { "type": "BLANK" }
                            ]
                        }
                    ]
                },
                "args": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "SYMBOL", "name": "arg" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "args" },
                                { "type": "STRING", "value": "," },
                                { "type": "SYMBOL", "name": "arg" }
                            ]
                        }
                    ]
                },
                "arg": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "STRING", "value": "x" },
                        { "type": "SYMBOL", "name": "call" }
                    ]
                }
            }
        }"#,
        Some(
            r#"{
                "version": 1,
                "tokens": [
                    { "external": "_ext", "primitive": "never" }
                ]
            }"#,
        ),
    )
    .expect("compile control 1a grammar");

    assert!(language.table.has_v11_end_policy());

    let tree = crate::parse::parse(&language, b"f ( x , f ( x");
    let root = tree.root();
    let sexp = root.to_sexp();
    assert_eq!(root.kind(), "prog", "expected prog root in {sexp}");
    assert!(root.has_error(), "expected error in {sexp}");
    assert!(
        !sexp.contains("MISSING"),
        "inner self-nested call with valid external must not borrow END: {sexp}"
    );

    let long_tree = crate::parse::parse(
        &language,
        b"f ( x ) f ( x ) f ( x ) f ( x ) f ( x ) f ( x , f ( x",
    );
    let long_root = long_tree.root();
    let long_sexp = long_root.to_sexp();
    assert_eq!(long_root.kind(), "prog", "expected prog root in {long_sexp}");
    assert!(long_root.has_error(), "expected error in {long_sexp}");
    assert!(
        !long_sexp.contains("MISSING"),
        "long self-nested call with valid external must not borrow END: {long_sexp}"
    );
}

#[test]
fn control_1b_materialized_cell_extra_interleaving_vs_unclosed_paren() {
    // <12-token grammar where `stmt -> "k" expr ";"` does NOT have a direct END reduction
    // after `expr`, sharing `PublicState` with optional-terminated `opt -> "m" expr ";"?`
    // and `paren -> "(" expr ")"`, plus comment extra between `"k"` and `id`.
    let language = crate::compile_grammar_json(
        r#"{
            "name": "abstract_control_1b",
            "extras": [
                { "type": "PATTERN", "value": "[ \n]+" },
                { "type": "PATTERN", "value": "/\\*[^*]*\\*/" }
            ],
            "rules": {
                "prog": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "stmt" }
                },
                "stmt": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "k" },
                                { "type": "SYMBOL", "name": "expr" },
                                { "type": "STRING", "value": ";" }
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "m" },
                                { "type": "SYMBOL", "name": "expr" },
                                {
                                    "type": "CHOICE",
                                    "members": [
                                        { "type": "STRING", "value": ";" },
                                        { "type": "BLANK" }
                                    ]
                                }
                            ]
                        },
                        { "type": "SYMBOL", "name": "paren" }
                    ]
                },
                "paren": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "(" },
                        { "type": "SYMBOL", "name": "expr" },
                        { "type": "STRING", "value": ")" }
                    ]
                },
                "expr": {
                    "type": "SYMBOL",
                    "name": "id"
                },
                "id": {
                    "type": "PATTERN",
                    "value": "[a-z]+"
                }
            }
        }"#,
        None,
    )
    .expect("compile control 1b grammar");

    assert!(language.table.has_v11_end_policy());

    // Valid completion with extra comment between `"k"` and `id`: 0 errors, 0 MISSING.
    let valid_tree = crate::parse::parse(&language, b"k /*e*/ x ;");
    let valid_root = valid_tree.root();
    assert!(
        !valid_root.has_error(),
        "valid extra-interleaved stmt must parse cleanly: {}",
        valid_root.to_sexp()
    );

    // Extra-interleaved EOF recovery (`b"k /*e*/ "`): `stmt -> "k" expr ";"` has NO direct END
    // reduction after `expr`, so closing `expr` via `MISSING id` requires `MaterializedCell`
    // (`resolve_materialized_end_cell` -> `EofMissingProbe { slot: "caller", verdict: "accept" }`).
    let (rec_tree, rec_trace) =
        super::trace::capture(|| crate::parse::parse(&language, b"k /*e*/ "));
    let rec_root = rec_tree.root();
    let rec_sexp = rec_root.to_sexp();
    assert_eq!(rec_root.kind(), "prog", "expected prog root: {rec_sexp}");
    assert!(rec_root.has_error(), "expected MISSING error in {rec_sexp}");
    assert!(
        rec_trace.events.iter().any(|ev| matches!(
            ev,
            super::trace::RecoveryEvent::EofMissingProbe {
                slot: "caller",
                verdict: "accept",
                ..
            }
        )),
        "expected resolve_materialized_end_cell (`slot: caller, verdict: accept`) on `k /*e*/ `: {:?}\nsexp={rec_sexp}",
        rec_trace.events
    );

    // Every compile-time state must carry a valid v11 policy classification,
    // and at least one state must materialize an EndBorrowClass::MaterializedCell.
    let mut materialized_count = 0usize;
    let mut forbidden_count = 0usize;
    for state in 0..language.table.state_count() {
        let sid = u32::try_from(state).unwrap_or(u32::MAX);
        match language.table.end_borrow_class(sid) {
            EndBorrowClass::MaterializedCell(cid) => {
                materialized_count += 1;
                assert!(
                    language.table.end_cell(cid).is_some(),
                    "materialized cell {cid} must exist"
                );
            }
            EndBorrowClass::Forbidden => forbidden_count += 1,
            EndBorrowClass::Direct => {}
        }
    }
    assert!(
        materialized_count > 0 && forbidden_count > 0,
        "control_1b must exercise non-vacuous MaterializedCell & Forbidden states (mat={materialized_count}, forb={forbidden_count})"
    );

    // Unclosed `(` enclosing `k x` (`"( k x"`) must not close via unchecked `k` END borrow.
    let nested_tree = crate::parse::parse(&language, b"( k x");
    let nested_root = nested_tree.root();
    let nested_sexp = nested_root.to_sexp();
    assert_eq!(nested_root.kind(), "prog", "expected prog root: {nested_sexp}");
    assert!(nested_root.has_error(), "expected error in {nested_sexp}");
    assert!(
        !nested_sexp.contains("MISSING"),
        "unclosed `( k x` must not synthesize MISSING closer via unchecked END borrow: {nested_sexp}"
    );
}

#[test]
fn control_1c_end_policy_preserves_midstream_equivalences_and_rejects_unclosed_delim() {
    // <12-token abstract grammar where `core` appears both under optional-terminated `stmt`
    // and mandatory-delimited `block`, exercising mid-stream recovery (`at_end = false`)
    // alongside EOF donor cohorts.
    let language = crate::compile_grammar_json(
        r#"{
            "name": "abstract_control_1c",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "rules": {
                "prog": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "item" }
                },
                "item": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "SYMBOL", "name": "stmt" },
                        { "type": "SYMBOL", "name": "block" }
                    ]
                },
                "stmt": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "a" },
                        { "type": "SYMBOL", "name": "core" },
                        {
                            "type": "CHOICE",
                            "members": [
                                { "type": "STRING", "value": ";" },
                                { "type": "BLANK" }
                            ]
                        }
                    ]
                },
                "block": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "(" },
                        { "type": "SYMBOL", "name": "core" },
                        { "type": "STRING", "value": ")" }
                    ]
                },
                "core": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "x" },
                        {
                            "type": "CHOICE",
                            "members": [
                                {
                                    "type": "SEQ",
                                    "members": [
                                        { "type": "STRING", "value": "," },
                                        { "type": "STRING", "value": "y" }
                                    ]
                                },
                                { "type": "BLANK" }
                            ]
                        }
                    ]
                }
            }
        }"#,
        None,
    )
    .expect("compile control 1c grammar");

    assert!(language.table.has_v11_end_policy());

    // Positive controls: optional-terminated statements complete cleanly at EOF and mid-stream.
    for valid_src in [b"a x".as_slice(), b"a x , y".as_slice(), b"a x ( x ) a x , y".as_slice()] {
        let tree = crate::parse::parse(&language, valid_src);
        let root = tree.root();
        assert!(
            !root.has_error(),
            "valid control 1c source must parse cleanly: {}",
            root.to_sexp()
        );
    }

    // Negative controls: unclosed block (`"( x"`) and mid-stream error (`"( x , ) a x"`)
    // must report errors cleanly without premature END borrowing or corrupted mid-stream states.
    let t_unclosed = crate::parse::parse(&language, b"( x");
    let r_unclosed = t_unclosed.root();
    let s_unclosed = r_unclosed.to_sexp();
    assert_eq!(r_unclosed.kind(), "prog", "expected prog root in {s_unclosed}");
    assert!(r_unclosed.has_error(), "expected error in {s_unclosed}");

    let t_mid = crate::parse::parse(&language, b"( x , ) a x");
    let r_mid = t_mid.root();
    let s_mid = r_mid.to_sexp();
    assert_eq!(r_mid.kind(), "prog", "expected prog root in {s_mid}");
    assert!(r_mid.has_error(), "expected error in {s_mid}");
    assert!(
        !s_mid.contains("MISSING"),
        "mid-stream error `( x , ) a x` must not synthesize MISSING: {s_mid}"
    );
    assert!(
        s_mid.contains("(item (stmt (core)))"),
        "trailing `a x` must recover cleanly after mid-stream `( x , )`: {s_mid}"
    );

    // Every minimized state with identical `(lex_mode, external_mode, end_borrow_class)` must stay valid.
    let mut materialized_count = 0usize;
    let mut forbidden_count = 0usize;
    for state in 0..language.table.state_count() {
        let sid = u32::try_from(state).unwrap_or(u32::MAX);
        match language.table.end_borrow_class(sid) {
            EndBorrowClass::MaterializedCell(cid) => {
                materialized_count += 1;
                assert!(language.table.end_cell(cid).is_some());
            }
            EndBorrowClass::Forbidden => forbidden_count += 1,
            EndBorrowClass::Direct => {}
        }
    }
    assert!(
        materialized_count > 0 && forbidden_count > 0,
        "control_1c must exercise non-vacuous MaterializedCell & Forbidden states (mat={materialized_count}, forb={forbidden_count})"
    );
}

#[test]
fn unified_direct_respects_mode_separators_false_for_word_mode() {
    use crate::lexer::{next_token_unified_direct, next_token_with_word_boundary};

    let word_grammar = r#"{
        "name": "probe_word_sep",
        "word": "id",
        "extras": [{ "type": "PATTERN", "value": "[ \\t]+" }],
        "rules": {
            "prog": { "type": "SEQ", "members": [{ "type": "STRING", "value": "k" }, { "type": "SYMBOL", "name": "id" }] },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#;
    let word_lang = crate::compile_grammar_json(word_grammar, None).expect("compile word_lang");
    let word_reloaded =
        crate::Language::from_bytes(&word_lang.to_bytes()).expect("reload word_lang");
    for (label, lang) in [("compiled", &word_lang), ("reloaded", &word_reloaded)] {
        for mode_u in 0..lang.lexer.modes.len() {
            let mode_id = u16::try_from(mode_u).unwrap();
            for sample in [&b""[..], b"  ", b"abc", b"  abc", b"k", b"  k", b"\0", b"  \0"] {
                let mut wb_fast = None;
                let mut wb_uni = None;
                let fast = next_token_with_word_boundary(
                    &lang.lexer,
                    mode_id,
                    sample,
                    0,
                    None,
                    Some(&mut wb_fast),
                );
                let uni = next_token_unified_direct(
                    &lang.lexer,
                    mode_id,
                    sample,
                    0,
                    None,
                    Some(&mut wb_uni),
                );
                assert_eq!(
                    (fast, wb_fast),
                    (uni, wb_uni),
                    "[{label}] mode {mode_id} (sep={}, word_mode={:?}) mismatch on {sample:?}",
                    lang.lexer.modes[mode_u].separators,
                    lang.lexer.word_mode
                );
            }
        }
    }
}
