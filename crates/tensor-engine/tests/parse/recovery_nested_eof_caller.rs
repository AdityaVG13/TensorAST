//! Synthetic `<15`-token abstract-grammar regression tests for nested EOF `Caller` closer gating.

#[test]
fn self_nested_shiftless_caller_pops_instead_of_chaining_missing_closers() {
    // 9-token grammar: outer `decl` block and inner `branch` block share the same shiftless
    // completion rule (`block`), while `branch` is only permitted inside `stmt` (not top-level `unit`).
    let language = crate::compile_grammar_json(
        r#"{
            "name": "abstract_self_nested_block",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "rules": {
                "unit": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "decl" }
                },
                "decl": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "fn" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": "(" },
                        { "type": "STRING", "value": ")" },
                        { "type": "SYMBOL", "name": "block" }
                    ]
                },
                "block": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "{" },
                        { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "stmt": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "SYMBOL", "name": "branch" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "id" },
                                { "type": "STRING", "value": ";" }
                            ]
                        }
                    ]
                },
                "branch": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "if" },
                        { "type": "STRING", "value": "(" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": ")" },
                        { "type": "SYMBOL", "name": "block" }
                    ]
                },
                "id": { "type": "PATTERN", "value": "[a-z]+" }
            }
        }"#,
        None,
    )
    .expect("compile abstract self-nested block grammar");

    // Positive control 1: empty inner self-nested block must pop to `unit(ERROR)`, not `eof_halt`.
    let empty_nested = crate::parse::parse(&language, b"fn f() { if (a) {");
    let empty_root = empty_nested.root();
    let empty_sexp = empty_root.to_sexp();
    assert_eq!(
        empty_root.kind(),
        "unit",
        "empty self-nested block must pop to document root: {empty_sexp}"
    );
    assert!(empty_root.has_error(), "expected error in {empty_sexp}");
    assert!(
        !empty_sexp.contains("MISSING"),
        "self-nested shiftless closer must not invent MISSING: {empty_sexp}"
    );

    // Positive control 2: longer non-empty inner self-nested block (> 2*610 pop cost) must still
    // pop to `unit(ERROR)` rather than chaining two MISSING closers via Caller.
    let long_nested = crate::parse::parse(
        &language,
        b"fn longname() {\n  aaaa;\n  bbbb;\n  cccc;\n  dddd;\n  if (cond) {\n    eeee;\n    ffff;",
    );
    let long_root = long_nested.root();
    let long_sexp = long_root.to_sexp();
    assert_eq!(
        long_root.kind(),
        "unit",
        "non-empty self-nested block must pop to document root: {long_sexp}"
    );
    assert!(long_root.has_error(), "expected error in {long_sexp}");
    assert!(
        !long_sexp.contains("MISSING"),
        "non-empty self-nested block must not invent MISSING: {long_sexp}"
    );

    // Negative control: single unclosed block closes via DirectEnd with one MISSING `}`.
    let single = crate::parse::parse(&language, b"fn f() { stmt;");
    let single_sexp = single.root().to_sexp();
    assert_eq!(
        single_sexp.matches("MISSING").count(),
        1,
        "single unclosed block must close via DirectEnd: {single_sexp}"
    );
}

#[test]
fn self_nested_shiftless_caller_negative_controls() {
    // 11-token negative control grammar:
    // - `scope` (`{..}`) contains `decl` (`{..}`), distinct nonterminals with same closer;
    // - `arr` (`[..]`) contains `block` (`{..}`), distinct closers;
    // - `ns` (`{ decl* }`) and `decl` (`{ block }`) where both `ns` and `decl` are valid at
    //   top-level `doc`, and inner `block` completes `decl` which admits `END`.
    let distinct_lang = crate::compile_grammar_json(
        r#"{
            "name": "abstract_distinct_nested",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "rules": {
                "doc": {
                    "type": "REPEAT",
                    "content": {
                        "type": "CHOICE",
                        "members": [
                            { "type": "SYMBOL", "name": "scope" },
                            { "type": "SYMBOL", "name": "ns" },
                            { "type": "SYMBOL", "name": "decl" },
                            { "type": "SYMBOL", "name": "arr" }
                        ]
                    }
                },
                "scope": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "cls" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": "{" },
                        { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "decl" } },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "ns": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "ns" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": "{" },
                        { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "decl" } },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "decl": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "fn" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": "(" },
                        { "type": "STRING", "value": ")" },
                        { "type": "SYMBOL", "name": "block" }
                    ]
                },
                "block": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "{" },
                        { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "stmt": {
                    "type": "SEQ",
                    "members": [
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": ";" }
                    ]
                },
                "arr": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "[" },
                        { "type": "SYMBOL", "name": "block" },
                        { "type": "STRING", "value": "]" }
                    ]
                },
                "id": { "type": "PATTERN", "value": "[a-z]+" }
            }
        }"#,
        None,
    )
    .expect("compile abstract distinct nested grammar");

    // Negative control A: distinct enclosing nonterminal (`scope` != `block`) with same closer `}`.
    let distinct_same_closer = crate::parse::parse(
        &distinct_lang,
        b"cls c { fn aaaa() {} fn bbbb() {} fn cccc() {} fn f() { dddd;",
    );
    let same_closer_sexp = distinct_same_closer.root().to_sexp();
    assert_eq!(
        same_closer_sexp.matches("MISSING").count(),
        2,
        "distinct outer nonterminal must still repair both closers: {same_closer_sexp}"
    );

    // Negative control B: distinct enclosing closer (`]` != `}`).
    let distinct_diff_closer = crate::parse::parse(
        &distinct_lang,
        b"[ { aaaa; bbbb; cccc; dddd; eeee;",
    );
    let diff_closer_sexp = distinct_diff_closer.root().to_sexp();
    assert_eq!(
        diff_closer_sexp.matches("MISSING").count(),
        2,
        "distinct outer closer must still repair both closers: {diff_closer_sexp}"
    );

    // Negative control C: self-nested block where an external scanner token `_auto_term` is valid
    // in `FOLLOW(block)` (so the shiftless closer state has `valid_externals` enabled instead of
    // being a scanner-free default-reduce state), so both missing `}` closers must be repaired.
    let ext_scanner_lang = crate::compile_grammar_json(
        r#"{
            "name": "abstract_self_nested_ext",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "externals": [{ "type": "SYMBOL", "name": "_auto_term" }],
            "rules": {
                "doc": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "item" }
                },
                "item": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "SYMBOL", "name": "ns" },
                        { "type": "SYMBOL", "name": "decl" },
                        { "type": "SYMBOL", "name": "stmt" }
                    ]
                },
                "ns": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "ns" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "SYMBOL", "name": "block" },
                        {
                            "type": "CHOICE",
                            "members": [
                                { "type": "SYMBOL", "name": "_auto_term" },
                                { "type": "BLANK" }
                            ]
                        }
                    ]
                },
                "decl": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "fn" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": "(" },
                        { "type": "STRING", "value": ")" },
                        { "type": "SYMBOL", "name": "block" },
                        {
                            "type": "CHOICE",
                            "members": [
                                { "type": "SYMBOL", "name": "_auto_term" },
                                { "type": "BLANK" }
                            ]
                        }
                    ]
                },
                "block": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "{" },
                        { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "stmt": {
                    "type": "SEQ",
                    "members": [
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "STRING", "value": ";" }
                    ]
                },
                "id": { "type": "PATTERN", "value": "[a-z]+" }
            }
        }"#,
        Some(
            r#"{
                "version": 1,
                "tokens": [
                    { "external": "_auto_term", "primitive": "never" }
                ]
            }"#,
        ),
    )
    .expect("compile abstract external-scanner nested grammar");
    let ext_nested = crate::parse::parse(
        &ext_scanner_lang,
        b"ns n { fn aaaa() { x; } fn bbbb() { x; } fn cccc() { x; } fn dddd() { y; z;",
    );
    let ext_sexp = ext_nested.root().to_sexp();
    assert_eq!(
        ext_sexp.matches("MISSING").count(),
        2,
        "external-scanner-enabled closer state must still repair both closers: {ext_sexp}"
    );
}
