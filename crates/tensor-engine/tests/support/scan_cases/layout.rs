use crate::support::scan::{self as support, dump, scan, shared_scanner, valid};
use tensor_engine::scan::{PositionOrigin, ScanState, scan as scan_with};

#[test]
fn offside_indent_and_dedent() {
    // Oracle new python. Mutants: treating all whitespace as separators;
    // consuming the next identifier with dedent; failing to flush EOF newline.
    assert_eq!(
        dump("python", b"if x:\n    y\nz\n"),
        "TSDUMP/2\n\
0\tmodule\t0\t14\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t2\n\
0.0\tif_statement\t0\t11\t0\t0\t1\t5\t-\tn\t-\t-\t-\t-\t4\n\
0.0.0\tif\t0\t2\t0\t0\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\tidentifier\t3\t4\t0\t3\t0\t4\tcondition\tn\t-\t-\t-\t-\t0\n\
0.0.2\t:\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3\tblock\t10\t11\t1\t4\t1\t5\tconsequence\tn\t-\t-\t-\t-\t1\n\
0.0.3.0\texpression_statement\t10\t11\t1\t4\t1\t5\t-\tn\t-\t-\t-\t-\t1\n\
0.0.3.0.0\tidentifier\t10\t11\t1\t4\t1\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.1\texpression_statement\t12\t13\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t1\n\
0.1.0\tidentifier\t12\t13\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn offside_and_quoted_state_are_bounded_snapshots() {
    // An abandoned quote remains in the scanner checkpoint after a pop.
    // The resumed identifier state still reports its zero-width EOF newline.
    let (input_grammar, _, scanner_config) = &*shared_scanner("python");
    let mut checkpoint = ScanState::default();
    let bytes = b"\"abc";
    scan(
        scanner_config,
        &mut checkpoint,
        &valid(input_grammar, &["string_start"]),
        bytes,
        0,
    )
    .unwrap();
    let end = scan(
        scanner_config,
        &mut checkpoint,
        &valid(input_grammar, &["_newline"]),
        bytes,
        4,
    )
    .unwrap();
    assert_eq!((end.start, end.end), (4, 4));
    // Same real Python probes as above plus f"{{x}} {a}" and its 3.14 template
    // twin T"{{x}} {a}" (oracle: t/T in any prefix mix interpolates). Mutants:
    // consuming hidden layout bytes; repeated zero-width newline; not treating
    // doubled braces as escape_interpolation; stripping a raw backslash;
    // dropping the template prefix letter.
    let (grammar, _, config) = &*shared_scanner("python");
    let mut state = ScanState::default();
    let source = b"if x:\n    y\nz\n";
    let indent = scan(
        config,
        &mut state,
        &valid(grammar, &["_indent"]),
        source,
        5,
    )
    .unwrap();
    assert_eq!((indent.start, indent.end), (5, 5));
    let newline = scan(
        config,
        &mut state,
        &valid(grammar, &["_newline"]),
        source,
        11,
    )
    .unwrap();
    assert_eq!((newline.start, newline.end), (11, 11));
    assert!(scan(
        config,
        &mut state,
        &valid(grammar, &["_newline"]),
        source,
        11
    )
    .is_none());
    let before = state.clone();
    let dedent = scan(
        config,
        &mut state,
        &valid(grammar, &["_dedent"]),
        source,
        11,
    )
    .unwrap();
    assert_eq!((dedent.start, dedent.end), (11, 11));
    assert_ne!(state, before);
    assert!(scan(
        config,
        &mut state,
        &valid(grammar, &["_dedent"]),
        source,
        11
    )
    .is_none());

    let mut state = ScanState::default();
    for source in [b"f\"{{x}} {a}\"", b"T\"{{x}} {a}\""] {
        for (name, start, end) in [
            ("string_start", 0, 2),
            ("escape_interpolation", 2, 4),
            ("_string_content", 4, 5),
            ("escape_interpolation", 5, 7),
            ("_string_content", 7, 8),
            ("string_end", 11, 12),
        ] {
            let token = scan(
                config,
                &mut state,
                &valid(grammar, &[name]),
                source,
                start,
            )
            .unwrap();
            assert_eq!((token.start, token.end), (start, end));
        }
        assert_eq!(state, ScanState::default());
    }
    let source = b"r\"a\\b\"";
    scan(
        config,
        &mut state,
        &valid(grammar, &["string_start"]),
        source,
        0,
    )
    .unwrap();
    let token = scan(
        config,
        &mut state,
        &valid(grammar, &["_string_content"]),
        source,
        2,
    )
    .unwrap();
    assert_eq!((token.start, token.end), (2, 5));
}

#[test]
fn line_boundary_lookahead_preserves_pair_spans() {
    // Oracle old toml, x=1\ny=2\n. Mutant: line_end consuming the newline
    // (pair ends then incorrectly become 4 and 8 rather than 3 and 7).
    assert_eq!(
        dump("toml", b"x=1\ny=2\n"),
        "TSDUMP/2\n\
0\tdocument\t0\t8\t0\t0\t2\t0\t-\tn\t-\t-\t-\t-\t2\n\
0.0\tpair\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0\tbare_key\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t=\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tinteger\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tpair\t4\t7\t1\t0\t1\t3\t-\tn\t-\t-\t-\t-\t3\n\
0.1.0\tbare_key\t4\t5\t1\t0\t1\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.1.1\t=\t5\t6\t1\t1\t1\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.1.2\tinteger\t6\t7\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t0\n"
    );
}

#[test]
fn included_range_origin_seeds_columns_but_lf_counts_projected_indentation() {
    // /private/tmp/ta-tree-oracle-new/debug/ta-oracle python --tree-ranges
    // 0 {5|6} 0 0 {0 5|1 0} 10 14 1 4 3 0. Mutants: origin discarded;
    // reapplying the next origin after LF instead of counting included spaces.
    let source = b"if x:\n    y\nz\n";
    let pair = support::language_pair("python");
    let language = &pair.0;
    let range = |start, end, start_point, end_point| tensor_engine::tree::Range {
        start_byte: start,
        end_byte: end,
        start_point,
        end_point,
    };
    let suite = tensor_engine::parse::parse_with_ranges(
        language,
        source,
        &[range(0, 5, (0, 0), (0, 5)), range(10, 14, (1, 4), (3, 0))],
    )
    .unwrap();
    assert_eq!(
        tensor_engine::dump::dump2(&suite),
        r"TSDUMP/2
0	module	0	14	0	0	3	0	-	n	-	-	-	-	2
0.0	if_statement	0	11	0	0	1	5	-	n	-	-	-	-	4
0.0.0	if	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	identifier	3	4	0	3	0	4	condition	n	-	-	-	-	0
0.0.2	:	4	5	0	4	0	5	-	a	-	-	-	-	0
0.0.3	block	10	11	1	4	1	5	consequence	n	-	-	-	-	1
0.0.3.0	expression_statement	10	11	1	4	1	5	-	n	-	-	-	-	1
0.0.3.0.0	identifier	10	11	1	4	1	5	-	n	-	-	-	-	0
0.1	expression_statement	12	13	2	0	2	1	-	n	-	-	-	-	1
0.1.0	identifier	12	13	2	0	2	1	-	n	-	-	-	-	0
"
    );
    let flat = tensor_engine::parse::parse_with_ranges(
        language,
        source,
        &[range(0, 6, (0, 0), (1, 0)), range(10, 14, (1, 4), (3, 0))],
    )
    .unwrap();
    assert_eq!(
        tensor_engine::dump::dump2(&flat),
        r"TSDUMP/2
0	module	0	14	0	0	3	0	-	n	-	-	-	-	3
0.0	if_statement	0	5	0	0	0	5	-	n	-	-	-	-	4
0.0.0	if	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	identifier	3	4	0	3	0	4	condition	n	-	-	-	-	0
0.0.2	:	4	5	0	4	0	5	-	a	-	-	-	-	0
0.0.3	block	5	5	0	5	0	5	consequence	n	-	-	-	-	0
0.1	expression_statement	10	11	1	4	1	5	-	n	-	-	-	-	1
0.1.0	identifier	10	11	1	4	1	5	-	n	-	-	-	-	0
0.2	expression_statement	12	13	2	0	2	1	-	n	-	-	-	-	1
0.2.0	identifier	12	13	2	0	2	1	-	n	-	-	-	-	0
"
    );
    // Also pin the scan surface independently of the full grammar admission gate.
    let (python_grammar, _, python_config) = &*shared_scanner("python");
    let mut state = ScanState::default();
    let indent_valid = valid(python_grammar, &["_indent"]);
    assert!(scan_with(
        python_config,
        &mut state,
        &indent_valid,
        b"if x:y",
        5,
        PositionOrigin {
            byte: 5,
            row: 1,
            column: 4
        },
        None
    )
    .is_some());
    assert!(scan(python_config, &mut ScanState::default(), &indent_valid, b"if x:y", 5).is_none());
}

#[test]
fn unanchored_layout_push_keeps_indented_sibling_column() {
    // An unanchored opener carries no column of its own: commit must store
    // the enclosing line's leading indent (2 here), not the opener's token
    // column and not 0. Mutant: line_indent returns 0 at the first
    // non-whitespace header byte, so the aligned sibling no longer matches.
    const GRAMMAR: &str = r#"{"name":"indented_push","rules":{"document":{"type":"SEQ","members":[{"type":"SYMBOL","name":"header"},{"type":"SYMBOL","name":"opener"},{"type":"SYMBOL","name":"value"},{"type":"SYMBOL","name":"sibling"}]},"header":{"type":"STRING","value":"h"},"value":{"type":"STRING","value":"v"}},"externals":[{"type":"SYMBOL","name":"opener"},{"type":"SYMBOL","name":"sibling"}],"extras":[{"type":"PATTERN","value":"\\s"}]}"#;
    const SCANNER: &str = r#"{"version":1,"tokens":[{"external":"opener","primitive":"literal","text":":","skip":"space","context":{"position":"any","stack":"push"}},{"external":"sibling","primitive":"literal","text":"w","skip":"space","context":{"position":"aligned"}}]}"#;
    const SOURCE: &[u8] = b"  h : v\n  w";
    const EXPECTED: &str = "TSDUMP/2\n0	document	2	11	0	2	1	3	-	n	-	-	-	-	4\n0.0	header	2	3	0	2	0	3	-	n	-	-	-	-	0\n0.1	opener	4	5	0	4	0	5	-	n	-	-	-	-	0\n0.2	value	6	7	0	6	0	7	-	n	-	-	-	-	0\n0.3	sibling	10	11	1	2	1	3	-	n	-	-	-	-	0\n";
    let language = support::compile_grammar_json(GRAMMAR, Some(SCANNER)).unwrap();
    let tree = tensor_engine::parse::parse(&language, SOURCE);
    assert_eq!(tensor_engine::dump::dump2(&tree), EXPECTED);
    let bytes = language.to_bytes();
    let reloaded = tensor_engine::Language::from_bytes(&bytes).unwrap();
    assert_eq!(
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(&reloaded, SOURCE)),
        EXPECTED
    );
}

#[test]
fn dedent_trailing_separator_extent_is_selected_by_data() {
    // Closing a region before its separator and closing it at physical EOF
    // are distinct observable spans, including after a language-file roundtrip.
    const GRAMMAR: &str = r#"{"name":"closing_extent","rules":{"document":{"type":"SEQ","members":[{"type":"SYMBOL","name":"opener"},{"type":"SYMBOL","name":"value"},{"type":"SYMBOL","name":"closer"}]},"value":{"type":"STRING","value":"x"}},"externals":[{"type":"SYMBOL","name":"opener"},{"type":"SYMBOL","name":"closer"}],"extras":[{"type":"PATTERN","value":"\\s"}]}"#;
    const SCANNER: &str = r#"{"version":1,"tokens":[{"external":"opener","primitive":"literal","text":"+","context":{"position":"any","stack":"push"}},{"external":"closer","primitive":"layout","action":"ACTION"}]}"#;
    for (action, byte, row, column) in [("dedent", 2, 0, 2), ("dedent_eof", 3, 1, 0)] {
        let scanner = SCANNER.replace("ACTION", action);
        let language = support::compile_grammar_json(GRAMMAR, Some(&scanner)).unwrap();
        let expected = format!(
            "TSDUMP/2\n0\tdocument\t0\t3\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t3\n\
             0.0\topener\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
             0.1\tvalue\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n\
             0.2\tcloser\t{byte}\t{byte}\t{row}\t{column}\t{row}\t{column}\t-\tn\t-\t-\t-\t-\t0\n"
        );
        let tree = tensor_engine::parse::parse(&language, b"+x\n");
        assert_eq!(tensor_engine::dump::dump2(&tree), expected, "{action}");
        let bytes = language.to_bytes();
        let reloaded = tensor_engine::Language::from_bytes(&bytes).unwrap();
        assert_eq!(
            tensor_engine::dump::dump2(&tensor_engine::parse::parse(&reloaded, b"+x\n")),
            expected,
            "{action} language file"
        );
    }
}

#[test]
fn multiline_reset_does_not_consume_a_statement_boundary() {
    // Frozen ta-query-observer moonbit --dump2. A new string after a pipe
    // expression needs a semicolon; a continuation fragment must not add one.
    assert_eq!(
        dump("moonbit", b"fn init {\n#| a\n|> f\n#| b\n}\n"),
        r"TSDUMP/2
0	structure	0	27	0	0	5	0	-	n	-	-	-	-	1
0.0	function_definition	0	26	0	0	4	1	-	n	-	-	-	-	3
0.0.0	fn	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	function_identifier	3	7	0	3	0	7	-	n	-	-	-	-	1
0.0.1.0	lowercase_identifier	3	7	0	3	0	7	-	n	-	-	-	-	0
0.0.2	block_expression	8	26	0	8	4	1	-	n	-	-	-	-	4
0.0.2.0	{	8	9	0	8	0	9	-	a	-	-	-	-	0
0.0.2.1	binary_expression	10	19	1	0	2	4	-	n	-	-	-	-	3
0.0.2.1.0	atomic_expression	10	14	1	0	1	4	-	n	-	-	-	-	1
0.0.2.1.0.0	literal	10	14	1	0	1	4	-	n	-	-	-	-	1
0.0.2.1.0.0.0	multiline_string_literal	10	14	1	0	1	4	-	n	-	-	-	-	1
0.0.2.1.0.0.0.0	multiline_string_fragment	10	14	1	0	1	4	-	n	-	-	-	-	2
0.0.2.1.0.0.0.0.0	#|	10	12	1	0	1	2	-	a	-	-	-	-	0
0.0.2.1.0.0.0.0.1	multiline_string_content	12	14	1	2	1	4	-	n	-	-	-	-	0
0.0.2.1.1	|>	15	17	2	0	2	2	-	a	-	-	-	-	0
0.0.2.1.2	qualified_identifier	18	19	2	3	2	4	-	n	-	-	-	-	1
0.0.2.1.2.0	lowercase_identifier	18	19	2	3	2	4	-	n	-	-	-	-	0
0.0.2.2	atomic_expression	20	24	3	0	3	4	-	n	-	-	-	-	1
0.0.2.2.0	literal	20	24	3	0	3	4	-	n	-	-	-	-	1
0.0.2.2.0.0	multiline_string_literal	20	24	3	0	3	4	-	n	-	-	-	-	1
0.0.2.2.0.0.0	multiline_string_fragment	20	24	3	0	3	4	-	n	-	-	-	-	2
0.0.2.2.0.0.0.0	#|	20	22	3	0	3	2	-	a	-	-	-	-	0
0.0.2.2.0.0.0.1	multiline_string_content	22	24	3	2	3	4	-	n	-	-	-	-	0
0.0.2.3	}	25	26	4	0	4	1	-	a	-	-	-	-	0
"
    );
}

#[test]
fn guarded_lookahead_crosses_only_indented_continuation_lines() {
    let haskell = support::language_pair("haskell");
    let source = b"class C\n => D\n";
    let expected = r"TSDUMP/2
0	haskell	0	14	0	0	2	0	-	n	-	-	-	-	1
0.0	declarations	0	14	0	0	2	0	declarations	n	-	-	-	-	1
0.0.0	class	0	13	0	0	1	5	-	n	-	-	-	-	3
0.0.0.0	class	0	5	0	0	0	5	-	a	-	-	-	-	0
0.0.0.1	context	5	11	0	5	1	3	context	n	-	-	-	-	2
0.0.0.1.0	name	6	7	0	6	0	7	context	n	-	-	-	-	0
0.0.0.1.1	=>	9	11	1	1	1	3	arrow	a	-	-	-	-	0
0.0.0.2	name	12	13	1	4	1	5	name	n	-	-	-	-	0
";
    // Complete external oracle dump, including context/arrow fields and spans.
    support::assert_pair_dumps_and_controlled(
        &[&haskell.0, &haskell.1],
        &[(source, expected)],
        "guarded_lookahead",
    );
    for language in [&haskell.0, &haskell.1] {
        assert!(tensor_engine::parse::parse(language, b"class C\n=> D\n")
            .root()
            .has_error());
        assert!(
            !tensor_engine::parse::parse(language, b"class C a where\n f :: Eq a => a\n")
                .root()
                .has_error()
        );
    }
}

#[test]
fn clear_hold_resets_armed_hold_and_roundtrips_langfile() {
    const GRAMMAR: &str = r#"{
        "name": "clear_hold_test",
        "rules": {
            "document": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "holder" },
                    { "type": "SYMBOL", "name": "comment" },
                    {
                        "type": "CHOICE",
                        "members": [
                            {
                                "type": "SEQ",
                                "members": [
                                    { "type": "SYMBOL", "name": "semi" },
                                    { "type": "SYMBOL", "name": "word" }
                                ]
                            },
                            { "type": "SYMBOL", "name": "word" }
                        ]
                    }
                ]
            },
            "word": { "type": "STRING", "value": "y" }
        },
        "externals": [
            { "type": "SYMBOL", "name": "holder" },
            { "type": "SYMBOL", "name": "comment" },
            { "type": "SYMBOL", "name": "semi" }
        ],
        "extras": [{ "type": "PATTERN", "value": "[ \\t\\n]+" }]
    }"#;
    const SRC: &[u8] = b"h // x\ny";
    let scanner_json = |comment_clear: bool| {
        format!(
            r#"{{
                "version": 1,
                "tokens": [
                    {{ "external": "holder", "primitive": "literal", "text": "h", "skip": "space", "hold": true }},
                    {{ "external": "comment", "primitive": "pattern", "pattern": "//[^\\n]*", "skip": "horizontal", "clear_hold": {comment_clear} }},
                    {{ "external": "semi", "primitive": "terminator", "hold_comments": [["//", "\n"]] }}
                ]
            }}"#
        )
    };

    let keep_lang = support::compile_grammar_json(GRAMMAR, Some(&scanner_json(false))).unwrap();
    let keep_tree = tensor_engine::parse::parse(&keep_lang, SRC);
    let keep_dump = tensor_engine::dump::dump2(&keep_tree);
    assert!(
        !keep_tree.root().has_error() && !keep_dump.contains("\tsemi\t"),
        "armed hold across hold_comment should suppress semi:\n{keep_dump}"
    );

    let clear_lang = support::compile_grammar_json(GRAMMAR, Some(&scanner_json(true))).unwrap();
    let bytes = clear_lang.to_bytes();
    let reloaded = tensor_engine::Language::from_owned_bytes(bytes).unwrap();
    for lang in [&clear_lang, &reloaded] {
        let tree = tensor_engine::parse::parse(lang, SRC);
        let d = tensor_engine::dump::dump2(&tree);
        assert!(
            !tree.root().has_error() && d.contains("\tsemi\t6\t6\t"),
            "clear_hold should clear armed hold so terminator emits semi:\n{d}"
        );
    }

    let conflicting = r#"{
        "version": 1,
        "tokens": [
            { "external": "holder", "primitive": "literal", "text": "h", "hold": true, "clear_hold": true }
        ]
    }"#;
    let err = support::compile_grammar_json(GRAMMAR, Some(conflicting))
        .expect_err("hold + clear_hold on one entry must be rejected");
    assert!(
        err.to_string().contains("clear_hold"),
        "unexpected error message: {err}"
    );
}
