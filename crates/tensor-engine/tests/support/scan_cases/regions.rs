use crate::support::scan::{dump, scan, shared_scanner, single, valid};
use tensor_engine::grammar::Sym;
use tensor_engine::scan::{PositionOrigin, ScanState, scan as scan_with};

#[test]
fn invocation_denial_during_counted_content_is_transactional_and_retry_is_complete() {
    use tensor_engine::control::{Invocation, Phase, RefusalKind};
    let (grammar, _, config) = &*shared_scanner("lua");
    let mut source = b"[==[".to_vec();
    source.extend(std::iter::repeat_n(b'a', 8192));
    source.extend_from_slice(b"]==]");
    let mut state = ScanState::default();
    let open = scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_start"]),
        &source,
        0,
    )
    .unwrap();
    let before = state.clone();
    let mut poll = |p: &tensor_engine::control::Progress| p.phase != Phase::Scan || p.byte < 512;
    let stopped = Invocation::unlimited().with_progress(&mut poll);
    let enabled = valid(grammar, &["_block_string_content"]);
    assert!(scan_with(
        config,
        &mut state,
        &enabled,
        &source,
        open.end,
        PositionOrigin::default(),
        Some(&stopped)
    )
    .is_none());
    assert_eq!(state, before);
    let refusal = stopped.failure().unwrap();
    assert_eq!(refusal.kind, RefusalKind::Callback);
    assert!((512..=768).contains(&refusal.byte));
    let fresh = Invocation::unlimited();
    let token = scan_with(
        config,
        &mut state,
        &enabled,
        &source,
        open.end,
        PositionOrigin::default(),
        Some(&fresh),
    )
    .unwrap();
    assert_eq!((token.start, token.end), (4, 8196));
    let close = scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_end"]),
        &source,
        token.end,
    )
    .unwrap();
    assert_eq!(close.end as usize, source.len());
    assert_eq!(state, ScanState::default());
    let zero = Invocation::new(0);
    assert!(scan_with(
        config,
        &mut state,
        &valid(grammar, &["_block_string_start"]),
        &source,
        0,
        PositionOrigin::default(),
        Some(&zero)
    )
    .is_none());
    assert_eq!(state, ScanState::default());
    assert_eq!(zero.failure().unwrap().kind, RefusalKind::Fuel);
}

#[test]
fn counted_delimiter_ignores_shorter_closer() {
    // Mutant: closing the content at the first ]] instead of matching ==.
    assert_eq!(
        dump("lua", b"return [==[ ]] ]==]"),
        "TSDUMP/2\n\
0\tchunk\t0\t19\t0\t0\t0\t19\t-\tn\t-\t-\t-\t-\t1\n\
0.0\treturn_statement\t0\t19\t0\t0\t0\t19\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0\treturn\t0\t6\t0\t0\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\texpression_list\t7\t19\t0\t7\t0\t19\t-\tn\t-\t-\t-\t-\t1\n\
0.0.1.0\tstring\t7\t19\t0\t7\t0\t19\t-\tn\t-\t-\t-\t-\t3\n\
0.0.1.0.0\t[[\t7\t11\t0\t7\t0\t11\tstart\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1\tstring_content\t11\t15\t0\t11\t0\t15\tcontent\tn\t-\t-\t-\t-\t0\n\
0.0.1.0.2\t]]\t15\t19\t0\t15\t0\t19\tend\ta\t-\t-\t-\t-\t0\n"
    );
}

#[test]
fn empty_content_is_one_state_transition() {
    // Oracle new lua: return [[]] includes string_content 9..9, not omission.
    // Mutants: refusing empty content; matching close before required content;
    // changing state on failed scan; using external index as a public id.
    let (grammar, vocab, config) = &*shared_scanner("lua");
    let source = b"[[]]";
    let mut state = ScanState::default();
    let open = scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_start"]),
        source,
        0,
    )
    .unwrap();
    assert_eq!((open.start, open.end), (0, 2));
    let before = state.clone();
    assert!(scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_end"]),
        source,
        2
    )
    .is_none());
    assert_eq!(state, before);
    let content = scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_content"]),
        source,
        2,
    )
    .unwrap();
    let index = grammar
        .externals
        .iter()
        .position(|e| &*e.name == "_block_string_content")
        .unwrap();
    assert_eq!(
        content.symbol,
        vocab.id(Sym::external(u16::try_from(index).unwrap())).unwrap()
    );
    assert_eq!((content.start, content.end), (2, 2));
    assert!(scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_content"]),
        source,
        2
    )
    .is_none());
    let close = scan(
        config,
        &mut state,
        &valid(grammar, &["_block_string_end"]),
        source,
        2,
    )
    .unwrap();
    assert_eq!((close.start, close.end), (2, 4));
    assert_eq!(state, ScanState::default());
}

#[test]
fn multiline_quote_runs_and_eof_ending() {
    // Oracle old toml. Mutants: treating two quotes as an end; no EOF ending;
    // exposing hidden external contents as public children.
    assert_eq!(
        dump("toml", b"x = \"\"\"a\"\"b\"\"\""),
        "TSDUMP/2\n\
0\tdocument\t0\t14\t0\t0\t0\t14\t-\tn\t-\t-\t-\t-\t1\n\
0.0\tpair\t0\t14\t0\t0\t0\t14\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0\tbare_key\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t=\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tstring\t4\t14\t0\t4\t0\t14\t-\tn\t-\t-\t-\t-\t1\n\
0.0.2.0\t\"\"\"\t4\t7\t0\t4\t0\t7\t-\ta\t-\t-\t-\t-\t0\n"
    );
}

#[test]
fn raw_string_requires_matching_count_and_bracket() {
    // Oracle new r. Mutants: stopping at )-" inside a -- delimited string;
    // ignoring open/close aliases or treating raw backslash as an escape.
    assert_eq!(
        dump("r", b"x <- r\"--(a )-\" b)--\"\n"),
        "TSDUMP/2\n\
0\tprogram\t0\t22\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n\
0.0\tbinary_operator\t0\t21\t0\t0\t0\t21\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0\tidentifier\t0\t1\t0\t0\t0\t1\tlhs\tn\t-\t-\t-\t-\t0\n\
0.0.1\t<-\t2\t4\t0\t2\t0\t4\toperator\ta\t-\t-\t-\t-\t0\n\
0.0.2\tstring\t5\t21\t0\t5\t0\t21\trhs\tn\t-\t-\t-\t-\t3\n\
0.0.2.0\tstring_open\t5\t10\t0\t5\t0\t10\topen\tn\t-\t-\t-\t-\t0\n\
0.0.2.1\tstring_content\t10\t17\t0\t10\t0\t17\tcontent\tn\t-\t-\t-\t-\t0\n\
0.0.2.2\tstring_close\t17\t21\t0\t17\t0\t21\tclose\tn\t-\t-\t-\t-\t0\n"
    );
}

#[test]
fn nested_comment_and_prefix_bounded_runs() {
    // Oracle new rust: /*a/*b*/c*/ is one comment 0..11 (outer close 9..11).
    // Mutant: non-nested first-close scanning. Oracle new python: #hi 6..9
    // excludes newline. Mutants: ignoring run prefix; consuming its stopper.
    let config = single(
        r#"{"version":1,"delimiters":[{"prefixes":["/"],"tails":["/"],"pairs":["**"],"nested":true}],"tokens":[{"external":"payload","primitive":"delimiter","phase":"whole"}]}"#,
    );
    let mut state = ScanState::default();
    let token = scan(&config, &mut state, &[true], b"/*a/*b*/c*/", 0).unwrap();
    assert_eq!((token.symbol, token.start, token.end), (41, 0, 11));
    let config = single(
        r##"{"version":1,"tokens":[{"external":"payload","primitive":"until","prefix":"#","stops":["\n","\r"]}]}"##,
    );
    assert!(scan(&config, &mut state, &[true], b"a\n", 0).is_none());
    let token = scan(&config, &mut state, &[true], b"x = 1 #hi\n", 6).unwrap();
    assert_eq!((token.start, token.end), (6, 9));
}

#[test]
fn comment_bodies_skip_spans_and_captured_names_close_exactly() {
    // ta-oracle-old ocaml. Mutants: no skips (string/char/quoted spans), an
    // unbounded char span, uppercase captured names, consuming the peeked tail.
    let groups = r#""delimiters":[
        {"prefixes":["("],"tails":[")"],"pairs":["**"],"nested":true,"eof":true,"skips":[1,2,3]},
        {"prefixes":[""],"tails":[""],"pairs":["\"\""],"escape":"\\","eof":true},
        {"prefixes":[""],"tails":[""],"pairs":["''"],"escape":"\\","max":1},
        {"prefixes":["{"],"tails":["}"],"capture":"[a-z_]","pairs":["||"],"eof":true},
        {"prefixes":[""],"tails":["}"],"capture":"[a-z_]","pairs":["||"],"peek_tail":true}]"#;
    let delimiter_config = |group: u8, phase: &str| {
        single(&format!(
            r#"{{"version":1,{groups},"tokens":[{{"external":"payload","primitive":"delimiter","group":{group},"phase":"{phase}"}}]}}"#
        ))
    };
    let comment = delimiter_config(0, "whole");
    for (src, end) in [
        (&b"(* a \"x *) y\" b *)\nlet a = 1\n"[..], 18),
        (b"(* it's '\"' ok *)\nlet a = 1\n", 17),
        (b"(* {|x *) y|} *)\nlet a = 1\n", 16),
        (b"(* \"unterminated *)\nlet z = 1\n", 30),
        (b"(* {X|x *) y|X} *)\nlet a = 1\n", 10),
    ] {
        let token = scan(&comment, &mut ScanState::default(), &[true], src, 0).unwrap();
        assert_eq!((token.start, token.end), (0, end));
    }
    // `{x|a|}b|x}`: oracle content 11..15 and closer 15..17 at offset 8.
    let src = b"{x|a|}b|x}";
    let mut state = ScanState::default();
    let spans = [(1, "open", 3), (3, "content", 7), (7, "close", 9)];
    for (pos, phase, end) in spans {
        let token = scan(&delimiter_config(4, phase), &mut state, &[true], src, pos).unwrap();
        assert_eq!((token.start, token.end), (pos, end));
    }
    // ta-oracle-new ruby `x = "abc`: a content run reaching EOF fails.
    let region = |phase: &str| {
        single(&format!(
            r#"{{"version":1,"regions":[{{"prefixes":[""],"quotes":"\"","eof_fails":true}}],"tokens":[{{"external":"payload","primitive":"region","phase":"{phase}"}}]}}"#
        ))
    };
    for (src, content) in [(&b"\"abc\""[..], Some(4)), (b"\"abc", None)] {
        let mut state = ScanState::default();
        assert!(scan(&region("open"), &mut state, &[true], src, 0).is_some());
        let token = scan(&region("content"), &mut state, &[true], src, 1);
        assert_eq!(token.map(|t| t.end), content);
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn captured_and_counted_raw_regions_and_nested_comment_interiors() {
    // ta-oracle-new rust/cpp. Mutants: early raw closer, uncounted hashes,
    // first-close comment, losing captured delimiter fields/spans or aliases.
    assert_eq!(
        dump(
            "rust",
            br###"fn main() { let x = r##"a"#b"##; /* x /* y */ z */ }
"###
        ),
        r"TSDUMP/2
0	source_file	0	53	0	0	1	0	-	n	-	-	-	-	1
0.0	function_item	0	52	0	0	0	52	-	n	-	-	-	-	4
0.0.0	fn	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	identifier	3	7	0	3	0	7	name	n	-	-	-	-	0
0.0.2	parameters	7	9	0	7	0	9	parameters	n	-	-	-	-	2
0.0.2.0	(	7	8	0	7	0	8	-	a	-	-	-	-	0
0.0.2.1	)	8	9	0	8	0	9	-	a	-	-	-	-	0
0.0.3	block	10	52	0	10	0	52	body	n	-	-	-	-	4
0.0.3.0	{	10	11	0	10	0	11	-	a	-	-	-	-	0
0.0.3.1	let_declaration	12	32	0	12	0	32	-	n	-	-	-	-	5
0.0.3.1.0	let	12	15	0	12	0	15	-	a	-	-	-	-	0
0.0.3.1.1	identifier	16	17	0	16	0	17	pattern	n	-	-	-	-	0
0.0.3.1.2	=	18	19	0	18	0	19	-	a	-	-	-	-	0
0.0.3.1.3	raw_string_literal	20	31	0	20	0	31	value	n	-	-	-	-	1
0.0.3.1.3.0	string_content	24	28	0	24	0	28	-	n	-	-	-	-	0
0.0.3.1.4	;	31	32	0	31	0	32	-	a	-	-	-	-	0
0.0.3.2	block_comment	33	50	0	33	0	50	-	n	+	-	-	-	2
0.0.3.2.0	/*	33	35	0	33	0	35	-	a	-	-	-	-	0
0.0.3.2.1	*/	48	50	0	48	0	50	-	a	-	-	-	-	0
0.0.3.3	}	51	52	0	51	0	52	-	a	-	-	-	-	0
"
    );
    // Raw content skips leading layout; an integer suffix is not a float; `0.`
    // only floats when no `.` or name follows. Oracle: ta-oracle-new rust.
    assert_eq!(
        dump(
            "rust",
            b"fn f() { let s = r\"\n  a\n\"; let v = (1f32, 0.0..=1.0, 1.0f32.max(2.), 3e2, 1..2); }\n"
        ),
        r"TSDUMP/2
0	source_file	0	83	0	0	3	0	-	n	-	-	-	-	1
0.0	function_item	0	82	0	0	2	58	-	n	-	-	-	-	4
0.0.0	fn	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	identifier	3	4	0	3	0	4	name	n	-	-	-	-	0
0.0.2	parameters	4	6	0	4	0	6	parameters	n	-	-	-	-	2
0.0.2.0	(	4	5	0	4	0	5	-	a	-	-	-	-	0
0.0.2.1	)	5	6	0	5	0	6	-	a	-	-	-	-	0
0.0.3	block	7	82	0	7	2	58	body	n	-	-	-	-	4
0.0.3.0	{	7	8	0	7	0	8	-	a	-	-	-	-	0
0.0.3.1	let_declaration	9	26	0	9	2	2	-	n	-	-	-	-	5
0.0.3.1.0	let	9	12	0	9	0	12	-	a	-	-	-	-	0
0.0.3.1.1	identifier	13	14	0	13	0	14	pattern	n	-	-	-	-	0
0.0.3.1.2	=	15	16	0	15	0	16	-	a	-	-	-	-	0
0.0.3.1.3	raw_string_literal	17	25	0	17	2	1	value	n	-	-	-	-	1
0.0.3.1.3.0	string_content	22	24	1	2	2	0	-	n	-	-	-	-	0
0.0.3.1.4	;	25	26	2	1	2	2	-	a	-	-	-	-	0
0.0.3.2	let_declaration	27	80	2	3	2	56	-	n	-	-	-	-	5
0.0.3.2.0	let	27	30	2	3	2	6	-	a	-	-	-	-	0
0.0.3.2.1	identifier	31	32	2	7	2	8	pattern	n	-	-	-	-	0
0.0.3.2.2	=	33	34	2	9	2	10	-	a	-	-	-	-	0
0.0.3.2.3	tuple_expression	35	79	2	11	2	55	value	n	-	-	-	-	11
0.0.3.2.3.0	(	35	36	2	11	2	12	-	a	-	-	-	-	0
0.0.3.2.3.1	integer_literal	36	40	2	12	2	16	-	n	-	-	-	-	0
0.0.3.2.3.2	,	40	41	2	16	2	17	-	a	-	-	-	-	0
0.0.3.2.3.3	range_expression	42	51	2	18	2	27	-	n	-	-	-	-	3
0.0.3.2.3.3.0	float_literal	42	45	2	18	2	21	-	n	-	-	-	-	0
0.0.3.2.3.3.1	..=	45	48	2	21	2	24	-	a	-	-	-	-	0
0.0.3.2.3.3.2	float_literal	48	51	2	24	2	27	-	n	-	-	-	-	0
0.0.3.2.3.4	,	51	52	2	27	2	28	-	a	-	-	-	-	0
0.0.3.2.3.5	call_expression	53	67	2	29	2	43	-	n	-	-	-	-	2
0.0.3.2.3.5.0	field_expression	53	63	2	29	2	39	function	n	-	-	-	-	3
0.0.3.2.3.5.0.0	float_literal	53	59	2	29	2	35	value	n	-	-	-	-	0
0.0.3.2.3.5.0.1	.	59	60	2	35	2	36	-	a	-	-	-	-	0
0.0.3.2.3.5.0.2	field_identifier	60	63	2	36	2	39	field	n	-	-	-	-	0
0.0.3.2.3.5.1	arguments	63	67	2	39	2	43	arguments	n	-	-	-	-	3
0.0.3.2.3.5.1.0	(	63	64	2	39	2	40	-	a	-	-	-	-	0
0.0.3.2.3.5.1.1	float_literal	64	66	2	40	2	42	-	n	-	-	-	-	0
0.0.3.2.3.5.1.2	)	66	67	2	42	2	43	-	a	-	-	-	-	0
0.0.3.2.3.6	,	67	68	2	43	2	44	-	a	-	-	-	-	0
0.0.3.2.3.7	float_literal	69	72	2	45	2	48	-	n	-	-	-	-	0
0.0.3.2.3.8	,	72	73	2	48	2	49	-	a	-	-	-	-	0
0.0.3.2.3.9	range_expression	74	78	2	50	2	54	-	n	-	-	-	-	3
0.0.3.2.3.9.0	integer_literal	74	75	2	50	2	51	-	n	-	-	-	-	0
0.0.3.2.3.9.1	..	75	77	2	51	2	53	-	a	-	-	-	-	0
0.0.3.2.3.9.2	integer_literal	77	78	2	53	2	54	-	n	-	-	-	-	0
0.0.3.2.3.10	)	78	79	2	54	2	55	-	a	-	-	-	-	0
0.0.3.2.4	;	79	80	2	55	2	56	-	a	-	-	-	-	0
0.0.3.3	}	81	82	2	57	2	58	-	a	-	-	-	-	0
"
    );
    assert_eq!(
        dump(
            "cpp",
            br#"auto s = R"tag(a)bad"b)tag";
"#
        ),
        r#"TSDUMP/2
0	translation_unit	0	29	0	0	1	0	-	n	-	-	-	-	1
0.0	declaration	0	28	0	0	0	28	-	n	-	-	-	-	3
0.0.0	placeholder_type_specifier	0	4	0	0	0	4	type	n	-	-	-	-	1
0.0.0.0	auto	0	4	0	0	0	4	-	n	-	-	-	-	0
0.0.1	init_declarator	5	27	0	5	0	27	declarator	n	-	-	-	-	3
0.0.1.0	identifier	5	6	0	5	0	6	declarator	n	-	-	-	-	0
0.0.1.1	=	7	8	0	7	0	8	-	a	-	-	-	-	0
0.0.1.2	raw_string_literal	9	27	0	9	0	27	value	n	-	-	-	-	7
0.0.1.2.0	R"	9	11	0	9	0	11	-	a	-	-	-	-	0
0.0.1.2.1	raw_string_delimiter	11	14	0	11	0	14	delimiter	n	-	-	-	-	0
0.0.1.2.2	(	14	15	0	14	0	15	-	a	-	-	-	-	0
0.0.1.2.3	raw_string_content	15	22	0	15	0	22	-	n	-	-	-	-	0
0.0.1.2.4	)	22	23	0	22	0	23	-	a	-	-	-	-	0
0.0.1.2.5	raw_string_delimiter	23	26	0	23	0	26	-	n	-	-	-	-	0
0.0.1.2.6	"	26	27	0	26	0	27	-	a	-	-	-	-	0
0.0.2	;	27	28	0	27	0	28	-	a	-	-	-	-	0
"#
    );
}

#[test]
fn balanced_patterns_and_indent_continuations_have_no_fixed_depth_or_line_count() {
    // ta-oracle-new bash and ta-oracle-old yaml. Mutants: first ')' ends a regex;
    // a two-line regular expression stands in for indentation continuation.
    assert_eq!(
        dump("bash", b"[[ x =~ (a(b|c))* ]]\n"),
        r"TSDUMP/2
0	program	0	21	0	0	1	0	-	n	-	-	-	-	1
0.0	test_command	0	20	0	0	0	20	-	n	-	-	-	-	3
0.0.0	[[	0	2	0	0	0	2	-	a	-	-	-	-	0
0.0.1	binary_expression	3	17	0	3	0	17	-	n	-	-	-	-	3
0.0.1.0	word	3	4	0	3	0	4	left	n	-	-	-	-	0
0.0.1.1	=~	5	7	0	5	0	7	operator	a	-	-	-	-	0
0.0.1.2	regex	8	17	0	8	0	17	right	n	-	-	-	-	0
0.0.2	]]	18	20	0	18	0	20	-	a	-	-	-	-	0
"
    );
    assert_eq!(
        dump("yaml", b"a: one\n  two\n  three\nb: 2\n"),
        r"TSDUMP/2
0	stream	0	26	0	0	4	0	-	n	-	-	-	-	1
0.0	document	0	26	0	0	4	0	-	n	-	-	-	-	1
0.0.0	block_node	0	26	0	0	4	0	-	n	-	-	-	-	1
0.0.0.0	block_mapping	0	26	0	0	4	0	-	n	-	-	-	-	2
0.0.0.0.0	block_mapping_pair	0	20	0	0	2	7	-	n	-	-	-	-	3
0.0.0.0.0.0	flow_node	0	1	0	0	0	1	key	n	-	-	-	-	1
0.0.0.0.0.0.0	plain_scalar	0	1	0	0	0	1	-	n	-	-	-	-	1
0.0.0.0.0.0.0.0	string_scalar	0	1	0	0	0	1	-	n	-	-	-	-	0
0.0.0.0.0.1	:	1	2	0	1	0	2	-	a	-	-	-	-	0
0.0.0.0.0.2	flow_node	3	20	0	3	2	7	value	n	-	-	-	-	1
0.0.0.0.0.2.0	plain_scalar	3	20	0	3	2	7	-	n	-	-	-	-	1
0.0.0.0.0.2.0.0	string_scalar	3	20	0	3	2	7	-	n	-	-	-	-	0
0.0.0.0.1	block_mapping_pair	21	25	3	0	3	4	-	n	-	-	-	-	3
0.0.0.0.1.0	flow_node	21	22	3	0	3	1	key	n	-	-	-	-	1
0.0.0.0.1.0.0	plain_scalar	21	22	3	0	3	1	-	n	-	-	-	-	1
0.0.0.0.1.0.0.0	string_scalar	21	22	3	0	3	1	-	n	-	-	-	-	0
0.0.0.0.1.1	:	22	23	3	1	3	2	-	a	-	-	-	-	0
0.0.0.0.1.2	flow_node	24	25	3	3	3	4	value	n	-	-	-	-	1
0.0.0.0.1.2.0	plain_scalar	24	25	3	3	3	4	-	n	-	-	-	-	1
0.0.0.0.1.2.0.0	integer_scalar	24	25	3	3	3	4	-	n	-	-	-	-	0
"
    );
}
