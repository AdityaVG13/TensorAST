//! Where a zero-width external token sits, and how often it may answer.
//!
//! Oracle commands (`~/Downloads/ts-oracles`), source on stdin:
//! `ta-oracle-new php --dump2`, `ta-oracle-new perl --dump2`. The dumps below
//! are frozen observations of the pinned grammars, never generated from this
//! engine. Position is a row datum (`scanner.json` `peek`), so flipping it on
//! either row must change the corresponding dump.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use crate::support::scan as support;

use support::{compile_grammar_json, dump, named, scan, valid};
use tensor_engine::scan::ScanState;

const PEEK_EOF_GRAMMAR: &str = r#"{
  "name": "peek_eof",
  "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
  "externals": [{"type": "SYMBOL", "name": "_eof"}],
  "rules": {
    "doc": {"type": "SEQ", "members": [
      {"type": "STRING", "value": "a"},
      {"type": "SYMBOL", "name": "tail"}
    ]},
    "tail": {"type": "SEQ", "members": [
      {"type": "STRING", "value": "b"},
      {"type": "SYMBOL", "name": "_eof"}
    ]}
  }
}"#;
const PEEK_EOF_SCANNER: &str = r#"{"version": 1, "tokens": [{"external": "_eof", "primitive": "eof", "skip": "space", "peek": true}]}"#;
const DEFAULT_EOF_SCANNER: &str = r#"{"version": 1, "tokens": [{"external": "_eof", "primitive": "eof", "skip": "space"}]}"#;

#[test]
fn a_peek_row_reports_the_unskipped_cursor() {
    let with_peek = compile_grammar_json(PEEK_EOF_GRAMMAR, Some(PEEK_EOF_SCANNER)).unwrap();
    let with_peek_loaded =
        tensor_engine::Language::from_bytes(&with_peek.to_bytes()).expect("load peek");
    let source = b"a b\n";
    let expected = tensor_engine::dump::dump2(&tensor_engine::parse::parse(&with_peek, source));
    assert!(expected.contains("\ttail\t2\t3\t"), "{expected}");
    assert_eq!(
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(&with_peek_loaded, source)),
        expected,
        "the peek datum survives the language file"
    );

    let without_peek =
        compile_grammar_json(PEEK_EOF_GRAMMAR, Some(DEFAULT_EOF_SCANNER)).unwrap();
    let without_peek_loaded =
        tensor_engine::Language::from_bytes(&without_peek.to_bytes()).expect("load non-peek");
    assert_ne!(
        without_peek_loaded.prepared_identity(),
        with_peek_loaded.prepared_identity(),
        "the peek datum participates in prepared identity"
    );
}

#[test]
fn a_default_row_keeps_the_skipped_end() {
    let without_peek =
        compile_grammar_json(PEEK_EOF_GRAMMAR, Some(DEFAULT_EOF_SCANNER)).unwrap();
    let without_peek_loaded =
        tensor_engine::Language::from_bytes(&without_peek.to_bytes()).expect("load non-peek");
    let source = b"a b\n";
    let expected = tensor_engine::dump::dump2(&tensor_engine::parse::parse(&without_peek, source));
    assert!(expected.contains("\ttail\t2\t4\t"), "{expected}");
    assert_eq!(
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(&without_peek_loaded, source)),
        expected
    );
}

#[test]
fn a_borrowed_zero_width_token_answers_once_per_cursor() {
    let config = named(PEEK_EOF_SCANNER, &["_eof"]);
    let enabled = [true];
    let source = b"a\n";
    let mut state = ScanState::default();
    let first = scan(&config, &mut state, &enabled, source, 1).unwrap();
    assert_eq!((first.start, first.end), (1, 1));
    assert!(
        scan(&config, &mut state, &enabled, source, 1).is_none(),
        "the same row must not answer twice at one cursor"
    );
    let next = scan(&config, &mut state, &enabled, source, 2).unwrap();
    assert_eq!((next.start, next.end), (2, 2));
}

#[test]
#[ignore = "full-grammar frozen dump; run via --ignored"]
fn frozen_php_peek_row_matches_oracle() {
    // Frozen `ta-oracle-new php --dump2`: `?>` 14..16 and `text_interpolation`
    // ends at the closing tag, not past the trailing LF (16, not 17). PHP's
    // `_eof` is an `eof` row that declares `peek`; without it the token sits
    // after the skipped LF and the interpolation ends at 17.
    assert_eq!(
        dump("php", b"<?php echo 1; ?>\n"),
        r"TSDUMP/2
0	program	0	17	0	0	1	0	-	n	-	-	-	-	3
0.0	php_tag	0	5	0	0	0	5	-	n	-	-	-	-	0
0.1	echo_statement	6	13	0	6	0	13	-	n	-	-	-	-	3
0.1.0	echo	6	10	0	6	0	10	-	a	-	-	-	-	0
0.1.1	integer	11	12	0	11	0	12	-	n	-	-	-	-	0
0.1.2	;	12	13	0	12	0	13	-	a	-	-	-	-	0
0.2	text_interpolation	14	16	0	14	0	16	-	n	+	-	-	-	1
0.2.0	php_end_tag	14	16	0	14	0	16	-	n	-	-	-	-	0
"
    );
    let (grammar_json, scanner_json) = support::fixtures("php");
    let php = support::language_pair("php");
    assert_eq!(
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(&php.1, b"<?php echo 1; ?>\n")),
        dump("php", b"<?php echo 1; ?>\n"),
        "the peek datum survives the language file"
    );
    let without_peek = scanner_json.replace(r#""skip": "space", "peek": true}"#, r#""skip": "space"}"#);
    assert_ne!(without_peek, scanner_json, "php `_eof` declares peek");
    let without_peek_lang = compile_grammar_json(&grammar_json, Some(&without_peek)).unwrap();
    let without_peek_lang =
        tensor_engine::Language::from_bytes(&without_peek_lang.to_bytes()).expect("load");
    assert_ne!(
        without_peek_lang.prepared_identity(),
        php.1.prepared_identity(),
        "the peek datum participates in prepared identity"
    );
}

#[test]
#[ignore = "full-grammar frozen dump; run via --ignored"]
fn frozen_perl_default_row_matches_oracle() {
    // Frozen `ta-oracle-new perl --dump2` for
    // `corpora/engine-recovery-v1/clean-error-forest.pl` (32 bytes, ends `}\n`):
    // `block 28..32` owns the trailing break although `}` ends at 31.
    assert_eq!(
        dump("perl", b"for ($i=0,$j=0; $j<4; $j++) { }\n"),
        r"TSDUMP/2
0	source_file	0	32	0	0	1	0	-	n	-	-	-	+	1
0.0	for_statement_1	0	32	0	0	1	0	-	n	-	-	-	+	10
0.0.0	for	0	3	0	0	0	3	-	a	-	-	-	-	0
0.0.1	(	4	5	0	4	0	5	-	a	-	-	-	-	0
0.0.2	binary_expression	5	9	0	5	0	9	initializer	n	-	-	-	-	3
0.0.2.0	scalar_variable	5	7	0	5	0	7	variable	n	-	-	-	-	1
0.0.2.0.0	$	5	6	0	5	0	6	-	a	-	-	-	-	0
0.0.2.1	=	7	8	0	7	0	8	operator	a	-	-	-	-	0
0.0.2.2	integer	8	9	0	8	0	9	variable	n	-	-	-	-	0
0.0.3	ERROR	9	14	0	9	0	14	-	n	+	-	+	+	4
0.0.3.0	normal_comma	9	10	0	9	0	10	-	n	-	-	-	-	1
0.0.3.0.0	,	9	10	0	9	0	10	-	a	-	-	-	-	0
0.0.3.1	scalar_variable	10	12	0	10	0	12	variable	n	-	-	-	-	1
0.0.3.1.0	$	10	11	0	10	0	11	-	a	-	-	-	-	0
0.0.3.2	=	12	13	0	12	0	13	operator	a	-	-	-	-	0
0.0.3.3	integer	13	14	0	13	0	14	variable	n	-	-	-	-	0
0.0.4	;	14	15	0	14	0	15	-	a	-	-	-	-	0
0.0.5	binary_expression	16	20	0	16	0	20	condition	n	-	-	-	-	3
0.0.5.0	scalar_variable	16	18	0	16	0	18	variable	n	-	-	-	-	1
0.0.5.0.0	$	16	17	0	16	0	17	-	a	-	-	-	-	0
0.0.5.1	<	18	19	0	18	0	19	-	a	-	-	-	-	0
0.0.5.2	integer	19	20	0	19	0	20	-	n	-	-	-	-	0
0.0.6	;	20	21	0	20	0	21	-	a	-	-	-	-	0
0.0.7	unary_expression	22	26	0	22	0	26	incrementor	n	-	-	-	-	2
0.0.7.0	scalar_variable	22	24	0	22	0	24	variable	n	-	-	-	-	1
0.0.7.0.0	$	22	23	0	22	0	23	-	a	-	-	-	-	0
0.0.7.1	++	24	26	0	24	0	26	operator	a	-	-	-	-	0
0.0.8	)	26	27	0	26	0	27	-	a	-	-	-	-	0
0.0.9	block	28	32	0	28	1	0	body	n	-	-	-	-	2
0.0.9.0	{	28	29	0	28	0	29	-	a	-	-	-	-	0
0.0.9.1	}	30	31	0	30	0	31	-	a	-	-	-	-	0
"
    );
}

#[test]
fn two_keyed_empty_rows_at_one_cursor_do_not_alternate() {
    // Two `peek` rows of different externals answer zero-width at one cursor. Refusal
    // is per (cursor, row): the second row still answers, and the first must
    // not come back afterwards. A one-slot record forgets the first answer when
    // the second commits, so the two could alternate forever.
    let config = named(
        r#"{"version": 1, "tokens": [
            {"external": "left", "primitive": "pattern", "pattern": "", "skip": "space", "peek": true},
            {"external": "right", "primitive": "pattern", "pattern": "", "skip": "space", "peek": true}
        ]}"#,
        &["left", "right"],
    );
    let source = b"a  b";
    let mut state = ScanState::default();
    let first = scan(&config, &mut state, &[true, false], source, 1).unwrap();
    assert_eq!((first.start, first.end), (1, 1));
    let second = scan(&config, &mut state, &[false, true], source, 1).unwrap();
    assert_eq!((second.start, second.end), (1, 1));
    assert!(
        scan(&config, &mut state, &[true, false], source, 1).is_none(),
        "the first row already answered at this cursor"
    );
    // A later cursor is a fresh observation.
    let next = scan(&config, &mut state, &[true, false], source, 4).unwrap();
    assert_eq!((next.start, next.end), (4, 4));
}

#[test]
#[allow(clippy::too_many_lines)]
fn explicit_layout_delimiters_share_the_indent_stack_without_language_rules() {
    const GRAMMAR: &str = r#"{
      "name": "delimited_layout",
      "word": "word",
      "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
      "externals": [
        {"type": "SYMBOL", "name": "_implicit_open"},
        {"type": "SYMBOL", "name": "_explicit_open"},
        {"type": "SYMBOL", "name": "_semi"},
        {"type": "SYMBOL", "name": "_implicit_close"},
        {"type": "SYMBOL", "name": "_explicit_close"},
        {"type": "SYMBOL", "name": "_grp_open"},
        {"type": "SYMBOL", "name": "_grp_close"}
      ],
      "rules": {
        "document": {"type": "SYMBOL", "name": "block"},
        "block": {"type": "SEQ", "members": [
          {"type": "CHOICE", "members": [
            {"type": "SYMBOL", "name": "_implicit_open"},
            {"type": "ALIAS", "named": false, "value": "<", "content": {"type": "SYMBOL", "name": "_explicit_open"}}
          ]},
          {"type": "SYMBOL", "name": "items"},
          {"type": "CHOICE", "members": [
            {"type": "SYMBOL", "name": "_implicit_close"},
            {"type": "ALIAS", "named": false, "value": ">", "content": {"type": "SYMBOL", "name": "_explicit_close"}}
          ]}
        ]},
        "items": {"type": "SEQ", "members": [
          {"type": "SYMBOL", "name": "item"},
          {"type": "REPEAT", "content": {"type": "SEQ", "members": [
            {"type": "CHOICE", "members": [
              {"type": "STRING", "value": ";"},
              {"type": "SYMBOL", "name": "_semi"}
            ]},
            {"type": "SYMBOL", "name": "item"}
          ]}}
        ]},
        "item": {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "atom"}},
        "atom": {"type": "CHOICE", "members": [
          {"type": "SYMBOL", "name": "word"},
          {"type": "SEQ", "members": [
            {"type": "STRING", "value": "blk"},
            {"type": "SYMBOL", "name": "block"}
          ]},
          {"type": "SEQ", "members": [
            {"type": "STRING", "value": "let"},
            {"type": "SYMBOL", "name": "block"},
            {"type": "STRING", "value": "in"},
            {"type": "SYMBOL", "name": "word"}
          ]},
          {"type": "SEQ", "members": [
            {"type": "STRING", "value": "("},
            {"type": "SYMBOL", "name": "_grp_open"},
            {"type": "SYMBOL", "name": "item"},
            {"type": "SYMBOL", "name": "_grp_close"},
            {"type": "STRING", "value": ")"}
          ]},
          {"type": "SEQ", "members": [
            {"type": "STRING", "value": "["},
            {"type": "STRING", "value": ">"},
            {"type": "STRING", "value": "]"}
          ]}
        ]},
        "word": {"type": "PATTERN", "value": "[a-z]+"}
      }
    }"#;
    const SCANNER: &str = r#"{
      "version": 1,
      "selection": "first",
      "tab": 8,
      "tokens": [
        {"external": "_grp_open", "primitive": "layout", "action": "frame"},
        {"external": "_grp_close", "primitive": "layout", "action": "unframe"},
        {"external": "_implicit_close", "primitive": "layout", "action": "offside"},
        {"external": "_explicit_open", "primitive": "literal", "text": "<", "stack": "layout_push", "skip": "space"},
        {"external": "_explicit_close", "primitive": "literal", "text": ">", "stack": "layout_pop", "skip": "space"},
        {"external": "_implicit_close", "primitive": "layout", "action": "close_framed", "skip": "space", "guard": {"followed_by": [")", ">"]}},
        {"external": "_implicit_close", "primitive": "layout", "action": "close", "skip": "space", "guard": {"followed_by": ["in ", "in\n", ""]}},
        {"external": "_semi", "primitive": "layout", "action": "align"},
        {"external": "_implicit_open", "primitive": "layout", "action": "open", "skip": "space", "guard": {"not_followed_by": ["<", ">"]}}
      ]
    }"#;

    let bad_ctx = SCANNER.replace(
        r#""stack": "layout_push""#,
        r#""context": {"stack": "layout_push"}"#,
    );
    assert!(
        tensor_engine::compile_grammar_json(GRAMMAR, Some(&bad_ctx)).is_err(),
        "layout_push belongs on literal stack, not YAML position context"
    );

    let (compiled, loaded) = support::compile_pair(GRAMMAR, Some(SCANNER));
    let stateless_scanner = SCANNER
        .replace(r#""stack": "layout_push""#, r#""stack": "none""#)
        .replace(r#""stack": "layout_pop""#, r#""stack": "none""#);
    let stateless_lang = support::compile_grammar_json(GRAMMAR, Some(&stateless_scanner)).unwrap();
    assert_ne!(
        stateless_lang.prepared_identity(),
        loaded.prepared_identity(),
        "literal layout stack mode participates in prepared identity"
    );

    // Direct scanner transitions: top-level `<` declines before outer layout opens,
    // missing `_explicit_open` pushes EXPLICIT, and `_explicit_close` pops only EXPLICIT.
    let (prep, vocab, cfg) = support::scanner_from_str(GRAMMAR, SCANNER);
    let mut state = ScanState::default();
    assert!(
        scan(&cfg, &mut state, &valid(&prep, &["_explicit_open"]), b"<a >", 0).is_none(),
        "explicit layout opener requires an already-open outer layout context"
    );
    let open_id = vocab.id(tensor_engine::grammar::Sym::external(1)).unwrap();
    assert!(tensor_engine::scan::missing(&cfg, &mut state, open_id, None));
    scan(&cfg, &mut state, &valid(&prep, &["_grp_open"]), b"<a >", 1).unwrap();
    assert!(
        scan(&cfg, &mut state, &valid(&prep, &["_explicit_close"]), b"<a >", 2).is_none(),
        "an unclosed bracket frame blocks explicit_close"
    );
    scan(&cfg, &mut state, &valid(&prep, &["_grp_close"]), b"<a >", 2).unwrap();
    assert_eq!(
        scan(&cfg, &mut state, &valid(&prep, &["_explicit_close"]), b"<a >", 2)
            .unwrap()
            .end,
        4
    );
    assert_eq!(state, ScanState::default());

    for lang in [&compiled, &loaded] {
        // 1. Stray explicit closer `>` inside an implicit block declines instead of closing it:
        //    both aligned items remain siblings of the root `items`.
        let stray = tensor_engine::parse::parse(lang, b"a > b\nc\n");
        let stray_dump = tensor_engine::dump::dump2(&stray);
        assert!(
            stray_dump.contains("0.0.0\titems\t0\t7") && stray_dump.contains("0.0.0.1\titem\t6\t7"),
            "stray explicit closer must not close implicit block:\n{stray_dump}"
        );

        // 2. Matched explicit `< ... >` suppresses `align` and `offside` across column-0 breaks.
        let explicit = tensor_engine::parse::parse(lang, b"blk <\n  a\nb\n>\n");
        assert!(!explicit.root().has_error(), "{}", tensor_engine::dump::dump2(&explicit));
        let explicit_dump = tensor_engine::dump::dump2(&explicit);
        assert!(
            explicit_dump.contains("\titem\t8\t11\t"),
            "column-0 continuation inside explicit layout stays one item:\n{explicit_dump}"
        );

        // 3. `close` (`in`) closes an unclosed explicit `< ...` cleanly without error,
        //    and `close_framed` (`>`) closes an inner implicit block nested inside `< ... >`.
        let kw_close = tensor_engine::parse::parse(lang, b"let < a in b\n");
        assert!(!kw_close.root().has_error(), "{}", tensor_engine::dump::dump2(&kw_close));
        let nested = tensor_engine::parse::parse(lang, b"blk < blk\n  a\n  b >\n");
        assert!(!nested.root().has_error(), "{}", tensor_engine::dump::dump2(&nested));

        // 4. An unclosed bracket frame `(` inside `< ... >` blocks `explicit_close` at `>`.
        let framed = tensor_engine::parse::parse(lang, b"blk < ( a > ; b >\n");
        let framed_dump = tensor_engine::dump::dump2(&framed);
        assert!(
            framed_dump.contains("\t>\t16\t17\t"),
            "unclosed bracket frame must block inner `>` so outer `>` closes the explicit block:\n{framed_dump}"
        );
    }
}

#[test]
#[ignore = "holdout fixture; run via --ignored"]
#[allow(clippy::too_many_lines)]
fn haskell_explicit_layout_and_qualified_dots_match_the_oracle() {
    // Frozen `ta-oracle-new haskell --dump2` observations.
    let haskell = support::language_pair("haskell");

    let cases: &[(&[u8], &str)] = &[
        (
            b"instance C} T where\n  f = 1\n",
            "TSDUMP/2\n\
0\thaskell\t0\t28\t0\t0\t2\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tdeclarations\t0\t28\t0\t0\t2\t0\tdeclarations\tn\t-\t-\t-\t+\t1\n\
0.0.0\tinstance\t0\t27\t0\t0\t1\t7\t-\tn\t-\t-\t-\t+\t6\n\
0.0.0.0\tinstance\t0\t8\t0\t0\t0\t8\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1\tname\t9\t10\t0\t9\t0\t10\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.2\tERROR\t10\t11\t0\t10\t0\t11\t-\tn\t+\t-\t+\t+\t1\n\
0.0.0.2.0\t}\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.3\ttype_patterns\t12\t13\t0\t12\t0\t13\tpatterns\tn\t-\t-\t-\t-\t1\n\
0.0.0.3.0\tname\t12\t13\t0\t12\t0\t13\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.4\twhere\t14\t19\t0\t14\t0\t19\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.5\tinstance_declarations\t22\t27\t1\t2\t1\t7\tdeclarations\tn\t-\t-\t-\t-\t1\n\
0.0.0.5.0\tbind\t22\t27\t1\t2\t1\t7\tdeclaration\tn\t-\t-\t-\t-\t2\n\
0.0.0.5.0.0\tvariable\t22\t23\t1\t2\t1\t3\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.5.0.1\tmatch\t24\t27\t1\t4\t1\t7\tmatch\tn\t-\t-\t-\t-\t2\n\
0.0.0.5.0.1.0\t=\t24\t25\t1\t4\t1\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.5.0.1.1\tliteral\t26\t27\t1\t6\t1\t7\texpression\tn\t-\t-\t-\t-\t1\n\
0.0.0.5.0.1.1.0\tinteger\t26\t27\t1\t6\t1\t7\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"f = do {\n  a\nb\n}\n",
            "TSDUMP/2\n\
0\thaskell\t0\t17\t0\t0\t4\t0\t-\tn\t-\t-\t-\t-\t1\n\
0.0\tdeclarations\t0\t17\t0\t0\t4\t0\tdeclarations\tn\t-\t-\t-\t-\t1\n\
0.0.0\tbind\t0\t16\t0\t0\t3\t1\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0.0\tvariable\t0\t1\t0\t0\t0\t1\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tmatch\t2\t16\t0\t2\t3\t1\tmatch\tn\t-\t-\t-\t-\t2\n\
0.0.0.1.0\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tdo\t4\t16\t0\t4\t3\t1\texpression\tn\t-\t-\t-\t-\t4\n\
0.0.0.1.1.0\tdo\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1\t{\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2\texp\t11\t14\t1\t2\t2\t1\tstatement\tn\t-\t-\t-\t-\t1\n\
0.0.0.1.1.2.0\tapply\t11\t14\t1\t2\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0.1.1.2.0.0\tvariable\t11\t12\t1\t2\t1\t3\tfunction\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2.0.1\tvariable\t13\t14\t2\t0\t2\t1\targument\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.3\t}\t15\t16\t3\t0\t3\t1\t-\ta\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = M..y\n",
            "TSDUMP/2\n\
0\thaskell\t0\t9\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tdeclarations\t0\t9\t0\t0\t1\t0\tdeclarations\tn\t-\t-\t-\t+\t1\n\
0.0.0\tbind\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t+\t2\n\
0.0.0.0\tvariable\t0\t1\t0\t0\t0\t1\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tmatch\t2\t8\t0\t2\t0\t8\tmatch\tn\t-\t-\t-\t+\t2\n\
0.0.0.1.0\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tqualified\t4\t8\t0\t4\t0\t8\texpression\tn\t-\t-\t-\t+\t3\n\
0.0.0.1.1.0\tmodule\t4\t6\t0\t4\t0\t6\tmodule\tn\t-\t-\t-\t-\t2\n\
0.0.0.1.1.0.0\tmodule_id\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.0.1\t.\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1\tERROR\t6\t7\t0\t6\t0\t7\t-\tn\t+\t-\t+\t+\t1\n\
0.0.0.1.1.1.0\t.\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2\tvariable\t7\t8\t0\t7\t0\t8\tid\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = [M..y]\n",
            "TSDUMP/2\n\
0\thaskell\t0\t11\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n\
0.0\tdeclarations\t0\t11\t0\t0\t1\t0\tdeclarations\tn\t-\t-\t-\t-\t1\n\
0.0.0\tbind\t0\t10\t0\t0\t0\t10\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0.0\tvariable\t0\t1\t0\t0\t0\t1\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tmatch\t2\t10\t0\t2\t0\t10\tmatch\tn\t-\t-\t-\t-\t2\n\
0.0.0.1.0\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tarithmetic_sequence\t4\t10\t0\t4\t0\t10\texpression\tn\t-\t-\t-\t-\t5\n\
0.0.0.1.1.0\t[\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1\tconstructor\t5\t6\t0\t5\t0\t6\tfrom\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2\t..\t6\t8\t0\t6\t0\t8\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.3\tvariable\t8\t9\t0\t8\t0\t9\tto\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.4\t]\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = [M..+]\n",
            "TSDUMP/2\n\
0\thaskell\t0\t11\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tdeclarations\t0\t11\t0\t0\t1\t0\tdeclarations\tn\t-\t-\t-\t+\t1\n\
0.0.0\tbind\t0\t10\t0\t0\t0\t10\t-\tn\t-\t-\t-\t+\t2\n\
0.0.0.0\tvariable\t0\t1\t0\t0\t0\t1\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tmatch\t2\t10\t0\t2\t0\t10\tmatch\tn\t-\t-\t-\t+\t2\n\
0.0.0.1.0\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tlist\t4\t10\t0\t4\t0\t10\texpression\tn\t-\t-\t-\t+\t3\n\
0.0.0.1.1.0\t[\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1\tERROR\t5\t9\t0\t5\t0\t9\t-\tn\t+\t-\t+\t+\t4\n\
0.0.0.1.1.1.0\tmodule_id\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1.1\t.\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1.2\t.\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1.3\tERROR\t8\t9\t0\t8\t0\t9\t-\tn\t-\t-\t+\t-\t0\n\
0.0.0.1.1.2\t]\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = M.(+)\n",
            "TSDUMP/2\n\
0\thaskell\t0\t10\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n\
0.0\tdeclarations\t0\t10\t0\t0\t1\t0\tdeclarations\tn\t-\t-\t-\t-\t1\n\
0.0.0\tbind\t0\t9\t0\t0\t0\t9\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0.0\tvariable\t0\t1\t0\t0\t0\t1\tname\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tmatch\t2\t9\t0\t2\t0\t9\tmatch\tn\t-\t-\t-\t-\t2\n\
0.0.0.1.0\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tinfix\t4\t9\t0\t4\t0\t9\texpression\tn\t-\t-\t-\t-\t3\n\
0.0.0.1.1.0\tconstructor\t4\t5\t0\t4\t0\t5\tleft_operand\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1\toperator\t5\t6\t0\t5\t0\t6\toperator\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2\tprefix_id\t6\t9\t0\t6\t0\t9\tright_operand\tn\t-\t-\t-\t-\t3\n\
0.0.0.1.1.2.0\t(\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2.1\toperator\t7\t8\t0\t7\t0\t8\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2.2\t)\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n",
        ),
    ];

    support::assert_pair_dumps("haskell", &haskell, cases);
}

#[test]
#[allow(clippy::too_many_lines)]
fn quoted_content_and_layout_follow_the_shared_stack_without_language_rules() {
    const GRAMMAR: &str = r#"{
      "name": "indented_quotes",
      "word": "ident",
      "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
      "externals": [
        {"type": "SYMBOL", "name": "_enter"},
        {"type": "SYMBOL", "name": "_leave"},
        {"type": "SYMBOL", "name": "_eol"},
        {"type": "SYMBOL", "name": "q_open"},
        {"type": "SYMBOL", "name": "_q_body"},
        {"type": "SYMBOL", "name": "q_esc_brace"},
        {"type": "SYMBOL", "name": "q_close"},
        {"type": "STRING", "value": "}"}
      ],
      "rules": {
        "doc": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "stmt"}},
        "stmt": {"type": "CHOICE", "members": [
          {"type": "SEQ", "members": [
            {"type": "STRING", "value": "do"},
            {"type": "STRING", "value": ":"},
            {"type": "SYMBOL", "name": "suite"}
          ]},
          {"type": "SEQ", "members": [
            {"type": "SYMBOL", "name": "expr"},
            {"type": "SYMBOL", "name": "_eol"}
          ]}
        ]},
        "suite": {"type": "SEQ", "members": [
          {"type": "SYMBOL", "name": "_enter"},
          {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "stmt"}},
          {"type": "SYMBOL", "name": "_leave"}
        ]},
        "expr": {"type": "SEQ", "members": [
          {"type": "SYMBOL", "name": "atom"},
          {"type": "REPEAT", "content": {"type": "SEQ", "members": [
            {"type": "STRING", "value": "+"},
            {"type": "SYMBOL", "name": "atom"}
          ]}}
        ]},
        "atom": {"type": "CHOICE", "members": [
          {"type": "SYMBOL", "name": "ident"},
          {"type": "SYMBOL", "name": "quoted"}
        ]},
        "quoted": {"type": "SEQ", "members": [
          {"type": "SYMBOL", "name": "q_open"},
          {"type": "REPEAT", "content": {"type": "CHOICE", "members": [
            {"type": "ALIAS", "named": true, "value": "q_text", "content": {"type": "SYMBOL", "name": "_q_body"}},
            {"type": "SYMBOL", "name": "q_esc_brace"},
            {"type": "SYMBOL", "name": "splice"}
          ]}},
          {"type": "SYMBOL", "name": "q_close"}
        ]},
        "splice": {"type": "SEQ", "members": [
          {"type": "STRING", "value": "{"},
          {"type": "SYMBOL", "name": "expr"},
          {"type": "STRING", "value": "}"}
        ]},
        "ident": {"type": "PATTERN", "value": "[a-z0-9_]+"}
      }
    }"#;
    const SCANNER: &str = r#"{
      "version": 1,
      "selection": "first",
      "tab": 8,
      "quotes": {
        "prefixes": ["", "i"],
        "interpolate": "i",
        "quotes": "\"'",
        "triple": "\"",
        "escape": "\\",
        "braces": "{}"
      },
      "tokens": [
        {"external": "_enter", "primitive": "layout", "action": "indent", "recovery": true},
        {"external": "_leave", "primitive": "layout", "action": "dedent", "recovery": true},
        {"external": "_leave", "primitive": "layout", "action": "dedent", "context": {"unconditional": true}, "skip": "space", "peek": true, "guard": {"not_valid": ["_eol", "}", "q_open"]}},
        {"external": "_leave", "primitive": "layout", "action": "dedent", "context": {"unconditional": true}, "skip": "space", "peek": true, "guard": {"not_valid": ["_eol", "}"], "if_valid": ["q_open"], "not_followed_by": ["\"", "'"]}},
        {"external": "_eol", "primitive": "layout", "action": "newline"},
        {"external": "q_open", "primitive": "quoted", "phase": "open", "skip": "space", "recovery": true},
        {"external": "_q_body", "primitive": "quoted", "phase": "content"},
        {"external": "q_esc_brace", "primitive": "quoted", "phase": "escape"},
        {"external": "q_close", "primitive": "quoted", "phase": "close"},
        {"external": "}", "primitive": "never"}
      ]
    }"#;

    let (prep, _vocab, cfg) = support::scanner_from_str(GRAMMAR, SCANNER);

    // Direct scanner transitions: unclosed single-line content hitting LF declines
    // without emitting a zero-width token or popping the open QuoteFrame.
    let mut state = ScanState::default();
    scan(&cfg, &mut state, &valid(&prep, &["q_open"]), b"\"a\nb", 0).unwrap();
    let open_snapshot = state.clone();
    assert!(
        scan(&cfg, &mut state, &valid(&prep, &["_q_body"]), b"\"a\nb", 1).is_none(),
        "LF after content in a single-line quote must decline rather than emit zero-width content"
    );
    assert_eq!(
        state, open_snapshot,
        "declining content scan must preserve the open QuoteFrame on state.strings"
    );

    let mut state = ScanState::default();
    scan(&cfg, &mut state, &valid(&prep, &["q_open"]), b"\"\nxyz\"", 0).unwrap();
    let lead_nl = scan(&cfg, &mut state, &valid(&prep, &["_q_body"]), b"\"\nxyz\"", 1).unwrap();
    assert_eq!((lead_nl.start, lead_nl.end), (1, 5));
    let close = scan(&cfg, &mut state, &valid(&prep, &["q_close"]), b"\"\nxyz\"", 5).unwrap();
    assert_eq!((close.start, close.end), (5, 6));
    assert_eq!(state, ScanState::default());

    let mut state = ScanState::default();
    scan(&cfg, &mut state, &valid(&prep, &["q_open"]), b"\"a\rxyz\"", 0).unwrap();
    let cr_body = scan(&cfg, &mut state, &valid(&prep, &["_q_body"]), b"\"a\rxyz\"", 1).unwrap();
    assert_eq!((cr_body.start, cr_body.end), (1, 6));

    let (compiled, loaded) = support::compile_pair(GRAMMAR, Some(SCANNER));
    for lang in [&compiled, &loaded] {
        // 1. Leading LF (at open or right after splice) and CR are valid single-line content.
        let valid_quotes = tensor_engine::parse::parse(lang, b"\"\nxyz\"\n\"a\rxyz\"\ni\"{v}\nxyz\"\n");
        let valid_dump = tensor_engine::dump::dump2(&valid_quotes);
        assert!(!valid_quotes.root().has_error(), "{valid_dump}");
        assert!(
            valid_dump.contains("\tq_text\t1\t5\t")
                && valid_dump.contains("\tq_text\t8\t13\t")
                && valid_dump.contains("\tq_text\t20\t24\t"),
            "{valid_dump}"
        );

        // 2. Opposite controls: LF after content (including after whitespace, CR, or a leading LF)
        //    declines with zero spurious `q_text` leaves and no separator-skip retry inside the quote.
        for bad in [
            &b"\"a\nxyz\"\n"[..],
            b"\" \nxyz\"\n",
            b"\"\r\nxyz\"\n",
            b"\"\n\nxyz\"\n",
        ] {
            let tree = tensor_engine::parse::parse(lang, bad);
            let dump = tensor_engine::dump::dump2(&tree);
            assert!(tree.root().has_error(), "{dump}");
            assert!(!dump.contains("\tq_text\t"), "unexpected q_text leaf:\n{dump}");
        }

        // 3. Preserved QuoteFrame across unclosed inner quote in a splice: `"` closes the top
        //    frame while opposite control `'` declines `q_close`.
        let match_top = tensor_engine::parse::parse(lang, b"i'{\n\"a\n}\"\n");
        let match_dump = tensor_engine::dump::dump2(&match_top);
        assert!(match_dump.contains("\tq_close\t8\t9\t"), "{match_dump}");
        let mismatch_top = tensor_engine::parse::parse(lang, b"i'{\n\"a\n}'\n");
        let mismatch_dump = tensor_engine::dump::dump2(&mismatch_top);
        assert!(mismatch_dump.contains("\tq_open\t8\t9\t"), "{mismatch_dump}");

        // 4. Layout vs open quotes: an abandoned plain triple quote releases both `_eol` and `_leave`,
        //    a valid multiline splice suppresses column-0 `_leave`, and an abandoned interpolating
        //    quote still emits `_eol` while keeping `_leave` suppressed until EOF.
        let plain_triple = tensor_engine::parse::parse(lang, b"do:\n  \"\"\"abc\n  y\nz\n");
        let plain_dump = tensor_engine::dump::dump2(&plain_triple);
        assert!(
            plain_dump.contains("\n0.0\tstmt\t0\t16\t") && plain_dump.contains("\n0.1\tstmt\t17\t18\t"),
            "abandoned plain triple quote must not block newline or dedent:\n{plain_dump}"
        );

        let multiline_splice =
            tensor_engine::parse::parse(lang, b"do:\n  i\"\"\"{\na +\nb\n}\"\"\"\nz\n");
        let splice_dump = tensor_engine::dump::dump2(&multiline_splice);
        assert!(!multiline_splice.root().has_error(), "{splice_dump}");

        let interp_unclosed = tensor_engine::parse::parse(lang, b"do:\n  y\n  i\"abc\n  w\nz\n");
        let interp_dump = tensor_engine::dump::dump2(&interp_unclosed);
        assert!(
            interp_dump.contains("\n0.0\tstmt\t0\t21\t")
                && interp_dump.contains("\tstmt\t18\t19\t")
                && interp_dump.contains("\tstmt\t20\t21\t")
                && !interp_dump.contains("\n0.1\t"),
            "abandoned interpolating quote must emit `_eol` between statements while suppressing `_leave` until EOF:\n{interp_dump}"
        );

        let cleared =
            tensor_engine::parse::parse(lang, b"i\"abc\n\"ok\"\ndo:\n  y\nz\n");
        let cleared_dump = tensor_engine::dump::dump2(&cleared);
        assert!(
            cleared_dump.contains("\n0.3\tstmt\t11\t18\t")
                && cleared_dump.contains("\n0.4\tstmt\t19\t20\t"),
            "subsequent plain quote and close must clear interpolated dedent suppression while keeping `_enter` active:\n{cleared_dump}"
        );
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn python_quoted_and_layout_edge_cases_match_the_oracle() {
    // Frozen `ta-oracle-new python --dump2` and `ta-oracle-old python --dump2`
    // observations (identical across both pinned Python grammars).
    let cases: &[(&[u8], &str)] = &[
        (
            b"\"a\rxyz\"\nf\"{a}\nxyz\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t19\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t2\n\
0.0\texpression_statement\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t1\n\
0.0.0\tstring\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0.0\tstring_start\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tstring_content\t1\t6\t0\t1\t0\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.2\tstring_end\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
0.1\texpression_statement\t8\t18\t1\t0\t2\t4\t-\tn\t-\t-\t-\t-\t1\n\
0.1.0\tstring\t8\t18\t1\t0\t2\t4\t-\tn\t-\t-\t-\t-\t4\n\
0.1.0.0\tstring_start\t8\t10\t1\t0\t1\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.1\tinterpolation\t10\t13\t1\t2\t1\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.1.0.1.0\t{\t10\t11\t1\t2\t1\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.1.0.1.1\tidentifier\t11\t12\t1\t3\t1\t4\texpression\tn\t-\t-\t-\t-\t0\n\
0.1.0.1.2\t}\t12\t13\t1\t4\t1\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.1.0.2\tstring_content\t13\t17\t1\t5\t2\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.3\tstring_end\t17\t18\t2\t3\t2\t4\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"g(f\"x}\")\n",
            "TSDUMP/2\n\
0\tmodule\t0\t9\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\texpression_statement\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t+\t1\n\
0.0.0\tcall\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t+\t2\n\
0.0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\tfunction\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\targument_list\t1\t8\t0\t1\t0\t8\targuments\tn\t-\t-\t-\t+\t3\n\
0.0.0.1.0\t(\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tERROR\t2\t7\t0\t2\t0\t7\t-\tn\t+\t-\t+\t+\t3\n\
0.0.0.1.1.0\tstring_start\t2\t4\t0\t2\t0\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.1.1\t}\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1.2\tstring_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.2\t)\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n",
        ),
        (
            b"f\"a}\"\nf\"\"\"x\"{y}z\"\"\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t20\t0\t0\t2\t0\t-\tn\t-\t-\t-\t+\t2\n\
0.0\tERROR\t0\t4\t0\t0\t0\t4\t-\tn\t+\t-\t+\t+\t2\n\
0.0.0\tstring_start\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t}\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n\
0.1\texpression_statement\t4\t19\t0\t4\t1\t13\t-\tn\t-\t-\t-\t+\t1\n\
0.1.0\tconcatenated_string\t4\t19\t0\t4\t1\t13\t-\tn\t-\t-\t-\t+\t5\n\
0.1.0.0\tstring\t4\t8\t0\t4\t1\t2\t-\tn\t-\t-\t-\t-\t3\n\
0.1.0.0.0\tstring_start\t4\t5\t0\t4\t0\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.0.1\tstring_content\t5\t7\t0\t5\t1\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.0.2\tstring_end\t7\t8\t1\t1\t1\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.1\tstring\t8\t10\t1\t2\t1\t4\t-\tn\t-\t-\t-\t-\t2\n\
0.1.0.1.0\tstring_start\t8\t9\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.1.1\tstring_end\t9\t10\t1\t3\t1\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.2\tERROR\t10\t11\t1\t4\t1\t5\t-\tn\t+\t-\t+\t+\t1\n\
0.1.0.2.0\tidentifier\t10\t11\t1\t4\t1\t5\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.3\tstring\t11\t17\t1\t5\t1\t11\t-\tn\t-\t-\t-\t-\t3\n\
0.1.0.3.0\tstring_start\t11\t12\t1\t5\t1\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.3.1\tstring_content\t12\t16\t1\t6\t1\t10\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.3.2\tstring_end\t16\t17\t1\t10\t1\t11\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.4\tstring\t17\t19\t1\t11\t1\t13\t-\tn\t-\t-\t-\t-\t2\n\
0.1.0.4.0\tstring_start\t17\t18\t1\t11\t1\t12\t-\tn\t-\t-\t-\t-\t0\n\
0.1.0.4.1\tstring_end\t18\t19\t1\t12\t1\t13\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"f'{\n\"a\n}\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t10\t0\t0\t3\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\texpression_statement\t0\t9\t0\t0\t2\t2\t-\tn\t-\t-\t-\t+\t1\n\
0.0.0\tstring\t0\t9\t0\t0\t2\t2\t-\tn\t-\t-\t-\t+\t3\n\
0.0.0.0\tstring_start\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tinterpolation\t2\t8\t0\t2\t2\t1\t-\tn\t-\t-\t-\t+\t4\n\
0.0.0.1.0\t{\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tERROR\t4\t5\t1\t0\t1\t1\t-\tn\t+\t-\t+\t+\t1\n\
0.0.0.1.1.0\tstring_start\t4\t5\t1\t0\t1\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.2\tidentifier\t5\t6\t1\t1\t1\t2\texpression\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.3\t}\t7\t8\t2\t0\t2\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.2\tstring_end\t8\t9\t2\t1\t2\t2\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"f'{\n\"a\n}'\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t11\t0\t0\t3\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\texpression_statement\t0\t10\t0\t0\t2\t3\t-\tn\t-\t-\t-\t+\t1\n\
0.0.0\tstring\t0\t10\t0\t0\t2\t3\t-\tn\t-\t-\t-\t+\t4\n\
0.0.0.0\tstring_start\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\tinterpolation\t2\t8\t0\t2\t2\t1\t-\tn\t-\t-\t-\t+\t4\n\
0.0.0.1.0\t{\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1.1\tERROR\t4\t5\t1\t0\t1\t1\t-\tn\t+\t-\t+\t+\t1\n\
0.0.0.1.1.0\tstring_start\t4\t5\t1\t0\t1\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.2\tidentifier\t5\t6\t1\t1\t1\t2\texpression\tn\t-\t-\t-\t-\t0\n\
0.0.0.1.3\t}\t7\t8\t2\t0\t2\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.2\tstring_content\t8\t9\t2\t1\t2\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.3\tstring_end\t9\t10\t2\t2\t2\t3\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"if x:\n    \"\"\"abc\n    y = 1\nz = 2\n",
            "TSDUMP/2\n\
0\tmodule\t0\t33\t0\t0\t4\t0\t-\tn\t-\t-\t-\t+\t2\n\
0.0\tif_statement\t0\t26\t0\t0\t2\t9\t-\tn\t-\t-\t-\t+\t5\n\
0.0.0\tif\t0\t2\t0\t0\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\tidentifier\t3\t4\t0\t3\t0\t4\tcondition\tn\t-\t-\t-\t-\t0\n\
0.0.2\t:\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3\tERROR\t10\t13\t1\t4\t1\t7\t-\tn\t+\t-\t+\t+\t1\n\
0.0.3.0\tstring_start\t10\t13\t1\t4\t1\t7\t-\tn\t-\t-\t-\t-\t0\n\
0.0.4\tblock\t13\t26\t1\t7\t2\t9\tconsequence\tn\t-\t-\t-\t-\t2\n\
0.0.4.0\texpression_statement\t13\t16\t1\t7\t1\t10\t-\tn\t-\t-\t-\t-\t1\n\
0.0.4.0.0\tidentifier\t13\t16\t1\t7\t1\t10\t-\tn\t-\t-\t-\t-\t0\n\
0.0.4.1\texpression_statement\t21\t26\t2\t4\t2\t9\t-\tn\t-\t-\t-\t-\t1\n\
0.0.4.1.0\tassignment\t21\t26\t2\t4\t2\t9\t-\tn\t-\t-\t-\t-\t3\n\
0.0.4.1.0.0\tidentifier\t21\t22\t2\t4\t2\t5\tleft\tn\t-\t-\t-\t-\t0\n\
0.0.4.1.0.1\t=\t23\t24\t2\t6\t2\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.0.4.1.0.2\tinteger\t25\t26\t2\t8\t2\t9\tright\tn\t-\t-\t-\t-\t0\n\
0.1\texpression_statement\t27\t32\t3\t0\t3\t5\t-\tn\t-\t-\t-\t-\t1\n\
0.1.0\tassignment\t27\t32\t3\t0\t3\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.1.0.0\tidentifier\t27\t28\t3\t0\t3\t1\tleft\tn\t-\t-\t-\t-\t0\n\
0.1.0.1\t=\t29\t30\t3\t2\t3\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.1.0.2\tinteger\t31\t32\t3\t4\t3\t5\tright\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"if x:\n    y = 1\n    f\"abc\n    w = 3\nz = 2\n",
            "TSDUMP/2\n\
0\tmodule\t0\t42\t0\t0\t5\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tif_statement\t0\t41\t0\t0\t4\t5\t-\tn\t-\t-\t-\t+\t4\n\
0.0.0\tif\t0\t2\t0\t0\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\tidentifier\t3\t4\t0\t3\t0\t4\tcondition\tn\t-\t-\t-\t-\t0\n\
0.0.2\t:\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3\tblock\t10\t41\t1\t4\t4\t5\tconsequence\tn\t-\t-\t-\t+\t4\n\
0.0.3.0\texpression_statement\t10\t15\t1\t4\t1\t9\t-\tn\t-\t-\t-\t-\t1\n\
0.0.3.0.0\tassignment\t10\t15\t1\t4\t1\t9\t-\tn\t-\t-\t-\t-\t3\n\
0.0.3.0.0.0\tidentifier\t10\t11\t1\t4\t1\t5\tleft\tn\t-\t-\t-\t-\t0\n\
0.0.3.0.0.1\t=\t12\t13\t1\t6\t1\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3.0.0.2\tinteger\t14\t15\t1\t8\t1\t9\tright\tn\t-\t-\t-\t-\t0\n\
0.0.3.1\tERROR\t20\t25\t2\t4\t2\t9\t-\tn\t+\t-\t+\t+\t2\n\
0.0.3.1.0\tstring_start\t20\t22\t2\t4\t2\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.0.3.1.1\tidentifier\t22\t25\t2\t6\t2\t9\t-\tn\t-\t-\t-\t-\t0\n\
0.0.3.2\texpression_statement\t30\t35\t3\t4\t3\t9\t-\tn\t-\t-\t-\t-\t1\n\
0.0.3.2.0\tassignment\t30\t35\t3\t4\t3\t9\t-\tn\t-\t-\t-\t-\t3\n\
0.0.3.2.0.0\tidentifier\t30\t31\t3\t4\t3\t5\tleft\tn\t-\t-\t-\t-\t0\n\
0.0.3.2.0.1\t=\t32\t33\t3\t6\t3\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3.2.0.2\tinteger\t34\t35\t3\t8\t3\t9\tright\tn\t-\t-\t-\t-\t0\n\
0.0.3.3\texpression_statement\t36\t41\t4\t0\t4\t5\t-\tn\t-\t-\t-\t-\t1\n\
0.0.3.3.0\tassignment\t36\t41\t4\t0\t4\t5\t-\tn\t-\t-\t-\t-\t3\n\
0.0.3.3.0.0\tidentifier\t36\t37\t4\t0\t4\t1\tleft\tn\t-\t-\t-\t-\t0\n\
0.0.3.3.0.1\t=\t38\t39\t4\t2\t4\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3.3.0.2\tinteger\t40\t41\t4\t4\t4\t5\tright\tn\t-\t-\t-\t-\t0\n",
        ),
    ];

    for pin in ["python", "python/v0.20.4"] {
        let pair = support::language_pair(pin);
        support::assert_pair_dumps(pin, &pair, cases);
    }
}

#[test]
fn python_triple_quoted_content_ends_after_a_lone_quote() {
    // Frozen tree-sitter 0.27.1 observations with tree-sitter-python 0.25.0.
    // The reference scanner ends a content token after one or two quotes that
    // do not close a triple-quoted string.
    let cases: &[(&[u8], &str)] = &[
        (
            b"x = \"\"\"a\"",
            "TSDUMP/2\n\
0\tmodule\t0\t9\t0\t0\t0\t9\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tERROR\t0\t9\t0\t0\t0\t9\t-\tn\t+\t-\t+\t+\t3\n\
0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tstring_start\t4\t7\t0\t4\t0\t7\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = \"\"\"a\\\"\"\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t13\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tERROR\t0\t12\t0\t0\t0\t12\t-\tn\t+\t-\t+\t+\t4\n\
0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tstring_start\t4\t7\t0\t4\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
0.0.3\tescape_sequence\t8\t10\t0\t8\t0\t10\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = \"\"\"\"\"",
            "TSDUMP/2\n\
0\tmodule\t0\t9\t0\t0\t0\t9\t-\tn\t-\t-\t-\t+\t1\n\
0.0\tERROR\t0\t9\t0\t0\t0\t9\t-\tn\t+\t-\t+\t+\t3\n\
0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tstring_start\t4\t7\t0\t4\t0\t7\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = r\"\"\"a\"\\\"\"\"\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t16\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n\
0.0\texpression_statement\t0\t15\t0\t0\t0\t15\t-\tn\t-\t-\t-\t-\t1\n\
0.0.0\tassignment\t0\t15\t0\t0\t0\t15\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\tleft\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.2\tstring\t4\t15\t0\t4\t0\t15\tright\tn\t-\t-\t-\t-\t3\n\
0.0.0.2.0\tstring_start\t4\t8\t0\t4\t0\t8\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.2.1\tstring_content\t8\t10\t0\t8\t0\t10\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.2.2\tstring_end\t10\t15\t0\t10\t0\t15\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"x = r\"\"\"a\"\\\n\"\"\"\n",
            "TSDUMP/2\n\
0\tmodule\t0\t16\t0\t0\t2\t0\t-\tn\t-\t-\t-\t-\t1\n\
0.0\texpression_statement\t0\t15\t0\t0\t1\t3\t-\tn\t-\t-\t-\t-\t1\n\
0.0.0\tassignment\t0\t15\t0\t0\t1\t3\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\tleft\tn\t-\t-\t-\t-\t0\n\
0.0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.2\tstring\t4\t15\t0\t4\t1\t3\tright\tn\t-\t-\t-\t-\t3\n\
0.0.0.2.0\tstring_start\t4\t8\t0\t4\t0\t8\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.2.1\tstring_content\t8\t10\t0\t8\t0\t10\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.2.2\tstring_end\t10\t15\t0\t10\t1\t3\t-\tn\t-\t-\t-\t-\t0\n",
        ),
    ];
    let pair = support::language_pair("python");
    support::assert_pair_dumps("python", &pair, cases);
}

#[test]
#[allow(clippy::too_many_lines)]
fn horizontal_padding_requires_receiver_action_and_recovery_openers() {
    type PinnedCase<'a> = (&'a [u8], &'a str);
    let custom_grammar = r#"{
        "name": "chunk_markup",
        "word": "ident",
        "extras": [{"type": "PATTERN", "value": "[ \n]+"}],
        "externals": [{"type": "SYMBOL", "name": "chunk"}],
        "rules": {
            "doc": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "stmt"}},
            "stmt": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "expr"},
                {"type": "CHOICE", "members": [{"type": "STRING", "value": ";"}, {"type": "BLANK"}]}
            ]},
            "expr": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "SYMBOL", "name": "elem"},
                {"type": "PREC_LEFT", "value": 1, "content": {"type": "SEQ", "members": [
                    {"type": "SYMBOL", "name": "expr"},
                    {"type": "STRING", "value": "@"},
                    {"type": "SYMBOL", "name": "expr"}
                ]}}
            ]},
            "elem": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "open_tag"},
                {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "_item"}},
                {"type": "SYMBOL", "name": "close_tag"}
            ]},
            "open_tag": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "["},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": "="},
                {"type": "STRING", "value": "\""},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": "\""},
                {"type": "STRING", "value": "]"}
            ]},
            "close_tag": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "[/"},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": "]"}
            ]},
            "_item": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "chunk"},
                {"type": "SYMBOL", "name": "entity"},
                {"type": "SYMBOL", "name": "hole"}
            ]},
            "entity": {"type": "TOKEN", "content": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "@"},
                {"type": "PATTERN", "value": "[a-z]+"},
                {"type": "STRING", "value": ";"}
            ]}},
            "hole": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "("},
                {"type": "SYMBOL", "name": "expr"},
                {"type": "STRING", "value": ")"}
            ]},
            "ident": {"type": "PATTERN", "value": "[a-zA-Z_]+"}
        }
    }"#;
    let custom_scanner = r#"{
        "version": 1,
        "tokens": [
            {"external": "chunk", "primitive": "until", "stops": ["[", "]", "(", ")", "@"], "newline_requires_content": true}
        ]
    }"#;
    let (custom_compiled, custom_loaded) =
        support::compile_pair(custom_grammar, Some(custom_scanner));
    for (label, lang) in [("compiled", &custom_compiled), ("loaded", &custom_loaded)] {
        let accepted = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
            lang,
            b"[t href=\"x\"]]Home (x)[/t]\n",
        ));
        assert!(
            accepted.contains("\tchunk\t17\t18\t") && accepted.contains("\thole\t18\t21\t"),
            "independent control {label}:\n{accepted}"
        );
        let rejected = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
            lang,
            b"[t href=\"x\"]]Home @ent; Help[/t]\n",
        ));
        assert!(
            !rejected.contains("\tentity\t") && !rejected.contains("\tchunk\t"),
            "independent horizontal padding must not nominate deaf receiver ({label}):\n{rejected}"
        );
    }

    let pinned: &[(&str, &[PinnedCase<'_>])] = &[
        (
            "tsx",
            &[
                (
                    b"<a href=\"/\">>Home &amp; Help</a>\n",
                    "TSDUMP/2\n0\tprogram\t0\t33\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t3\n0.0\tERROR\t0\t13\t0\t0\t0\t13\t-\tn\t+\t-\t+\t+\t2\n0.0.0\tjsx_opening_element\t0\t12\t0\t0\t0\t12\t-\tn\t-\t-\t-\t-\t4\n0.0.0.0\t<\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n0.0.0.1\tidentifier\t1\t2\t0\t1\t0\t2\tname\tn\t-\t-\t-\t-\t0\n0.0.0.2\tjsx_attribute\t3\t11\t0\t3\t0\t11\tattribute\tn\t-\t-\t-\t-\t3\n0.0.0.2.0\tproperty_identifier\t3\t7\t0\t3\t0\t7\t-\tn\t-\t-\t-\t-\t0\n0.0.0.2.1\t=\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n0.0.0.2.2\tstring\t8\t11\t0\t8\t0\t11\t-\tn\t-\t-\t-\t-\t3\n0.0.0.2.2.0\t\"\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n0.0.0.2.2.1\tstring_fragment\t9\t10\t0\t9\t0\t10\t-\tn\t-\t-\t-\t-\t0\n0.0.0.2.2.2\t\"\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n0.0.0.3\t>\t11\t12\t0\t11\t0\t12\t-\ta\t-\t-\t-\t-\t0\n0.0.1\t>\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n0.1\texpression_statement\t13\t23\t0\t13\t0\t23\t-\tn\t-\t-\t-\t-\t2\n0.1.0\tbinary_expression\t13\t22\t0\t13\t0\t22\t-\tn\t-\t-\t-\t-\t3\n0.1.0.0\tidentifier\t13\t17\t0\t13\t0\t17\tleft\tn\t-\t-\t-\t-\t0\n0.1.0.1\t&\t18\t19\t0\t18\t0\t19\toperator\ta\t-\t-\t-\t-\t0\n0.1.0.2\tidentifier\t19\t22\t0\t19\t0\t22\tright\tn\t-\t-\t-\t-\t0\n0.1.1\t;\t22\t23\t0\t22\t0\t23\t-\ta\t-\t-\t-\t-\t0\n0.2\tERROR\t24\t32\t0\t24\t0\t32\t-\tn\t+\t-\t+\t+\t4\n0.2.0\tidentifier\t24\t28\t0\t24\t0\t28\t-\tn\t-\t-\t-\t-\t0\n0.2.1\t<\t28\t29\t0\t28\t0\t29\t-\ta\t-\t-\t-\t-\t0\n0.2.2\t/\t29\t30\t0\t29\t0\t30\t-\ta\t-\t-\t-\t-\t0\n0.2.3\tregex_pattern\t30\t32\t0\t30\t0\t32\t-\tn\t-\t-\t-\t-\t0\n",
                ),
                (
                    b"<a href=\"/\">>Home {x}</a>\n",
                    "TSDUMP/2\n0\tprogram\t0\t26\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n0.0\texpression_statement\t0\t25\t0\t0\t0\t25\t-\tn\t-\t-\t-\t+\t1\n0.0.0\tjsx_element\t0\t25\t0\t0\t0\t25\t-\tn\t-\t-\t-\t+\t5\n0.0.0.0\tjsx_opening_element\t0\t12\t0\t0\t0\t12\topen_tag\tn\t-\t-\t-\t-\t4\n0.0.0.0.0\t<\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.1\tidentifier\t1\t2\t0\t1\t0\t2\tname\tn\t-\t-\t-\t-\t0\n0.0.0.0.2\tjsx_attribute\t3\t11\t0\t3\t0\t11\tattribute\tn\t-\t-\t-\t-\t3\n0.0.0.0.2.0\tproperty_identifier\t3\t7\t0\t3\t0\t7\t-\tn\t-\t-\t-\t-\t0\n0.0.0.0.2.1\t=\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.2.2\tstring\t8\t11\t0\t8\t0\t11\t-\tn\t-\t-\t-\t-\t3\n0.0.0.0.2.2.0\t\"\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.2.2.1\tstring_fragment\t9\t10\t0\t9\t0\t10\t-\tn\t-\t-\t-\t-\t0\n0.0.0.0.2.2.2\t\"\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.3\t>\t11\t12\t0\t11\t0\t12\t-\ta\t-\t-\t-\t-\t0\n0.0.0.1\tERROR\t12\t17\t0\t12\t0\t17\t-\tn\t+\t-\t+\t+\t2\n0.0.0.1.0\t>\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n0.0.0.1.1\tidentifier\t13\t17\t0\t13\t0\t17\t-\tn\t-\t-\t-\t-\t0\n0.0.0.2\tjsx_text\t17\t18\t0\t17\t0\t18\t-\tn\t-\t-\t-\t-\t0\n0.0.0.3\tjsx_expression\t18\t21\t0\t18\t0\t21\t-\tn\t-\t-\t-\t-\t3\n0.0.0.3.0\t{\t18\t19\t0\t18\t0\t19\t-\ta\t-\t-\t-\t-\t0\n0.0.0.3.1\tidentifier\t19\t20\t0\t19\t0\t20\t-\tn\t-\t-\t-\t-\t0\n0.0.0.3.2\t}\t20\t21\t0\t20\t0\t21\t-\ta\t-\t-\t-\t-\t0\n0.0.0.4\tjsx_closing_element\t21\t25\t0\t21\t0\t25\tclose_tag\tn\t-\t-\t-\t-\t3\n0.0.0.4.0\t</\t21\t23\t0\t21\t0\t23\t-\ta\t-\t-\t-\t-\t0\n0.0.0.4.1\tidentifier\t23\t24\t0\t23\t0\t24\tname\tn\t-\t-\t-\t-\t0\n0.0.0.4.2\t>\t24\t25\t0\t24\t0\t25\t-\ta\t-\t-\t-\t-\t0\n",
                ),
                (
                    b"<a href=\"/\">>Home </a>\n",
                    "TSDUMP/2\n0\tprogram\t0\t23\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n0.0\texpression_statement\t0\t22\t0\t0\t0\t22\t-\tn\t-\t-\t-\t+\t1\n0.0.0\tjsx_element\t0\t22\t0\t0\t0\t22\t-\tn\t-\t-\t-\t+\t4\n0.0.0.0\tjsx_opening_element\t0\t12\t0\t0\t0\t12\topen_tag\tn\t-\t-\t-\t-\t4\n0.0.0.0.0\t<\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.1\tidentifier\t1\t2\t0\t1\t0\t2\tname\tn\t-\t-\t-\t-\t0\n0.0.0.0.2\tjsx_attribute\t3\t11\t0\t3\t0\t11\tattribute\tn\t-\t-\t-\t-\t3\n0.0.0.0.2.0\tproperty_identifier\t3\t7\t0\t3\t0\t7\t-\tn\t-\t-\t-\t-\t0\n0.0.0.0.2.1\t=\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.2.2\tstring\t8\t11\t0\t8\t0\t11\t-\tn\t-\t-\t-\t-\t3\n0.0.0.0.2.2.0\t\"\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.2.2.1\tstring_fragment\t9\t10\t0\t9\t0\t10\t-\tn\t-\t-\t-\t-\t0\n0.0.0.0.2.2.2\t\"\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n0.0.0.0.3\t>\t11\t12\t0\t11\t0\t12\t-\ta\t-\t-\t-\t-\t0\n0.0.0.1\tERROR\t12\t17\t0\t12\t0\t17\t-\tn\t+\t-\t+\t+\t2\n0.0.0.1.0\t>\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n0.0.0.1.1\tidentifier\t13\t17\t0\t13\t0\t17\t-\tn\t-\t-\t-\t-\t0\n0.0.0.2\tjsx_text\t17\t18\t0\t17\t0\t18\t-\tn\t-\t-\t-\t-\t0\n0.0.0.3\tjsx_closing_element\t18\t22\t0\t18\t0\t22\tclose_tag\tn\t-\t-\t-\t-\t3\n0.0.0.3.0\t</\t18\t20\t0\t18\t0\t20\t-\ta\t-\t-\t-\t-\t0\n0.0.0.3.1\tidentifier\t20\t21\t0\t20\t0\t21\tname\tn\t-\t-\t-\t-\t0\n0.0.0.3.2\t>\t21\t22\t0\t21\t0\t22\t-\ta\t-\t-\t-\t-\t0\n",
                ),
            ],
        ),
        (
            "ruby",
            &[
                (
                    b"foo(&}:to_s)\n",
                    "TSDUMP/2\n0\tprogram\t0\t13\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n0.0\tcall\t0\t12\t0\t0\t0\t12\t-\tn\t-\t-\t-\t+\t2\n0.0.0\tidentifier\t0\t3\t0\t0\t0\t3\tmethod\tn\t-\t-\t-\t-\t0\n0.0.1\targument_list\t3\t12\t0\t3\t0\t12\targuments\tn\t-\t-\t-\t+\t3\n0.0.1.0\t(\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1\tblock_argument\t4\t11\t0\t4\t0\t11\t-\tn\t-\t-\t-\t+\t3\n0.0.1.1.0\t&\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1.1\tERROR\t5\t6\t0\t5\t0\t6\t-\tn\t+\t-\t+\t+\t1\n0.0.1.1.1.0\t}\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1.2\tsimple_symbol\t6\t11\t0\t6\t0\t11\t-\tn\t-\t-\t-\t-\t0\n0.0.1.2\t)\t11\t12\t0\t11\t0\t12\t-\ta\t-\t-\t-\t-\t0\n",
                ),
                (
                    b"foo(:to_s)\n",
                    "TSDUMP/2\n0\tprogram\t0\t11\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n0.0\tcall\t0\t10\t0\t0\t0\t10\t-\tn\t-\t-\t-\t-\t2\n0.0.0\tidentifier\t0\t3\t0\t0\t0\t3\tmethod\tn\t-\t-\t-\t-\t0\n0.0.1\targument_list\t3\t10\t0\t3\t0\t10\targuments\tn\t-\t-\t-\t-\t3\n0.0.1.0\t(\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1\tsimple_symbol\t4\t9\t0\t4\t0\t9\t-\tn\t-\t-\t-\t-\t0\n0.0.1.2\t)\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n",
                ),
            ],
        ),
        (
            "bash",
            &[
                (
                    b"echo \"${${!ports[@]}\"\n",
                    "TSDUMP/2\n0\tprogram\t0\t22\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n0.0\tcommand\t0\t21\t0\t0\t0\t21\t-\tn\t-\t-\t-\t+\t2\n0.0.0\tcommand_name\t0\t4\t0\t0\t0\t4\tname\tn\t-\t-\t-\t-\t1\n0.0.0.0\tword\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t0\n0.0.1\tstring\t5\t21\t0\t5\t0\t21\targument\tn\t-\t-\t-\t+\t3\n0.0.1.0\t\"\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1\tERROR\t6\t20\t0\t6\t0\t20\t-\tn\t+\t-\t+\t+\t4\n0.0.1.1.0\t${\t6\t8\t0\t6\t0\t8\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1.1\t$\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1.2\tword\t9\t19\t0\t9\t0\t19\t-\tn\t-\t-\t-\t-\t0\n0.0.1.1.3\t}\t19\t20\t0\t19\t0\t20\t-\ta\t-\t-\t-\t-\t0\n0.0.1.2\t\"\t20\t21\t0\t20\t0\t21\t-\ta\t-\t-\t-\t-\t0\n",
                ),
                (
                    b"echo ${a:-{abc\n",
                    "TSDUMP/2\n0\tprogram\t0\t15\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n0.0\tERROR\t0\t15\t0\t0\t1\t0\t-\tn\t+\t-\t+\t+\t6\n0.0.0\tcommand_name\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t1\n0.0.0.0\tword\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t0\n0.0.1\t${\t5\t7\t0\t5\t0\t7\t-\ta\t-\t-\t-\t-\t0\n0.0.2\tvariable_name\t7\t8\t0\t7\t0\t8\t-\tn\t-\t-\t-\t-\t0\n0.0.3\t:-\t8\t10\t0\t8\t0\t10\toperator\ta\t-\t-\t-\t-\t0\n0.0.4\t{\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n0.0.5\tcommand\t11\t14\t0\t11\t0\t14\t-\tn\t-\t-\t-\t-\t1\n0.0.5.0\tcommand_name\t11\t14\t0\t11\t0\t14\tname\tn\t-\t-\t-\t-\t1\n0.0.5.0.0\tword\t11\t14\t0\t11\t0\t14\t-\tn\t-\t-\t-\t-\t0\n",
                ),
                (
                    b"echo ${a:-{abc}}\n",
                    "TSDUMP/2\n0\tprogram\t0\t17\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n0.0\tcommand\t0\t16\t0\t0\t0\t16\t-\tn\t-\t-\t-\t-\t2\n0.0.0\tcommand_name\t0\t4\t0\t0\t0\t4\tname\tn\t-\t-\t-\t-\t1\n0.0.0.0\tword\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t0\n0.0.1\tconcatenation\t5\t16\t0\t5\t0\t16\targument\tn\t-\t-\t-\t-\t2\n0.0.1.0\texpansion\t5\t15\t0\t5\t0\t15\t-\tn\t-\t-\t-\t-\t5\n0.0.1.0.0\t${\t5\t7\t0\t5\t0\t7\t-\ta\t-\t-\t-\t-\t0\n0.0.1.0.1\tvariable_name\t7\t8\t0\t7\t0\t8\t-\tn\t-\t-\t-\t-\t0\n0.0.1.0.2\t:-\t8\t10\t0\t8\t0\t10\toperator\ta\t-\t-\t-\t-\t0\n0.0.1.0.3\tword\t10\t14\t0\t10\t0\t14\t-\tn\t-\t-\t-\t-\t0\n0.0.1.0.4\t}\t14\t15\t0\t14\t0\t15\t-\ta\t-\t-\t-\t-\t0\n0.0.1.1\tword\t15\t16\t0\t15\t0\t16\t-\tn\t-\t-\t-\t-\t0\n",
                ),
            ],
        ),
    ];

    for (pin, cases) in pinned {
        let pair = support::language_pair(pin);
        support::assert_pair_dumps(pin, &pair, cases);
    }
}

#[test]
fn discarded_hidden_nonterminal_retains_its_error_span() {
    let custom_grammar = r#"{
        "name": "hidden_nonterminal_rewind",
        "word": "ident",
        "extras": [{"type": "PATTERN", "value": "\\s+"}],
        "rules": {
            "start": {"type": "SYMBOL", "name": "call"},
            "call": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": "("},
                {"type": "CHOICE", "members": [
                    {"type": "SYMBOL", "name": "suffixed"},
                    {"type": "SYMBOL", "name": "ident"}
                ]},
                {"type": "STRING", "value": ")"}
            ]},
            "suffixed": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "_num_stem"},
                {"type": "STRING", "value": "K"}
            ]},
            "_num_stem": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "_dec"},
                {"type": "SYMBOL", "name": "_hex"}
            ]},
            "_dec": {"type": "PATTERN", "value": "[0-9]+"},
            "_hex": {"type": "PATTERN", "value": "0x[0-9a-f]+"},
            "ident": {"type": "PATTERN", "value": "[A-Za-z_]+"}
        }
    }"#;
    let (custom_compiled, custom_loaded) = support::compile_pair(custom_grammar, None);
    for (label, lang) in [("compiled", &custom_compiled), ("loaded", &custom_loaded)] {
        let bad = tensor_engine::parse::parse(lang, b"f(3KK)");
        let bad_dump = tensor_engine::dump::dump2(&bad);
        assert!(
            bad.root_node().has_error() && bad_dump.contains("\tERROR\t2\t3\t"),
            "discarded hidden _num_stem must retain ERROR 2..3 ({label}):\n{bad_dump}"
        );
        let good = tensor_engine::parse::parse(lang, b"f(3K)");
        let good_dump = tensor_engine::dump::dump2(&good);
        assert!(
            !good.root_node().has_error() && good_dump.contains("\tsuffixed\t2\t4\t"),
            "valid suffixed control must parse cleanly ({label}):\n{good_dump}"
        );
    }

    let r_pair = support::language_pair("r");
    for (label, lang) in [("compiled", &r_pair.0), ("loaded", &r_pair.1)] {
        let tree = tensor_engine::parse::parse(
            lang,
            b"double <- \\(x) x * 2L\ntimes <- \\(x, n = 1L) x * n\ntimes(double(3LL), n = 4L)\n",
        );
        let dump = tensor_engine::dump::dump2(&tree);
        assert!(
            tree.root_node().has_error()
                && dump.contains("0.2.1.1.0.1.1\tERROR\t63\t64\t2\t13\t2\t14\t-\tn\t+\t-\t+\t+\t0"),
            "R double(3LL) must retain ERROR 63..64 ({label}):\n{dump}"
        );
        let clean = tensor_engine::parse::parse(lang, b"double(3L)\n");
        assert!(!clean.root_node().has_error(), "R double(3L) control ({label})");
    }
}
