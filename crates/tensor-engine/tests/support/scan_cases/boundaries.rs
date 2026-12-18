use crate::support::scan::{self as support, dump, scan, shared_scanner, single, valid};
use std::path::PathBuf;
use tensor_engine::compile::control::Budget;
use tensor_engine::grammar::{External, PreparedGrammar, Sym, Visibility};
use tensor_engine::scan::{configure, ScanState};
use tensor_engine::vocab::Vocab;

#[test]
fn implicit_tag_close_does_not_consume_next_opener() {
    // Oracle old html. Mutants: requiring explicit </li>; consuming '<' on an
    // implicit close; failing to match an ancestor's end tag.
    assert_eq!(
        dump("html", b"<ul><li>a<li>b</ul>"),
        "TSDUMP/2\n\
0\tdocument\t0\t19\t0\t0\t0\t19\t-\tn\t-\t-\t-\t-\t1\n\
0.0\telement\t0\t19\t0\t0\t0\t19\t-\tn\t-\t-\t-\t-\t4\n\
0.0.0\tstart_tag\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t3\n\
0.0.0.0\t<\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.0.0.1\ttag_name\t1\t3\t0\t1\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.2\t>\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\telement\t4\t9\t0\t4\t0\t9\t-\tn\t-\t-\t-\t-\t2\n\
0.0.1.0\tstart_tag\t4\t8\t0\t4\t0\t8\t-\tn\t-\t-\t-\t-\t3\n\
0.0.1.0.0\t<\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.0.1\ttag_name\t5\t7\t0\t5\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1.0.2\t>\t7\t8\t0\t7\t0\t8\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.1\ttext\t8\t9\t0\t8\t0\t9\t-\tn\t-\t-\t-\t-\t0\n\
0.0.2\telement\t9\t14\t0\t9\t0\t14\t-\tn\t-\t-\t-\t-\t2\n\
0.0.2.0\tstart_tag\t9\t13\t0\t9\t0\t13\t-\tn\t-\t-\t-\t-\t3\n\
0.0.2.0.0\t<\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2.0.1\ttag_name\t10\t12\t0\t10\t0\t12\t-\tn\t-\t-\t-\t-\t0\n\
0.0.2.0.2\t>\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2.1\ttext\t13\t14\t0\t13\t0\t14\t-\tn\t-\t-\t-\t-\t0\n\
0.0.3\tend_tag\t14\t19\t0\t14\t0\t19\t-\tn\t-\t-\t-\t-\t3\n\
0.0.3.0\t</\t14\t16\t0\t14\t0\t16\t-\ta\t-\t-\t-\t-\t0\n\
0.0.3.1\ttag_name\t16\t18\t0\t16\t0\t18\t-\tn\t-\t-\t-\t-\t0\n\
0.0.3.2\t>\t18\t19\t0\t18\t0\t19\t-\ta\t-\t-\t-\t-\t0\n"
    );
}

#[test]
fn whitespace_boundary_is_not_a_visible_operator() {
    // Oracle old css. Mutant: discarding selector whitespace as an extra
    // before trying externals, or making descendant_operator visible.
    assert_eq!(
        dump("css", b"a b{}"),
        "TSDUMP/2\n\
0\tstylesheet\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t1\n\
0.0\trule_set\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0\tselectors\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t1\n\
0.0.0.0\tdescendant_selector\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0.0.0\ttag_name\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.0.0.1\ttag_name\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\tblock\t3\t5\t0\t3\t0\t5\t-\tn\t-\t-\t-\t-\t2\n\
0.0.1.0\t{\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1.1\t}\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n"
    );
}

#[test]
fn markup_raw_runs_and_comment_stops() {
    // Oracle old html, <script>x < y; </SCRIPT><br>x and <!--a--b-->.
    // Mutants: case-sensitive name match; stopping raw text at any '<';
    // closing comments on '--' rather than '-->'; retaining popped names.
    let (grammar, _, config) = &*shared_scanner("html");
    let source = b"<script>x < y; </SCRIPT><br>x";
    let mut state = ScanState::default();
    for (name, start, end) in [
        ("_script_start_tag_name", 1, 7),
        ("raw_text", 8, 15),
        ("_end_tag_name", 17, 23),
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
    let comment = scan(
        config,
        &mut state,
        &valid(grammar, &["comment"]),
        b"<!--a--b--> <input/>",
        0,
    )
    .unwrap();
    assert_eq!((comment.start, comment.end), (0, 11));
}

#[test]
fn automatic_boundary_rejects_a_continuation() {
    // Oracle new javascript: a\nb is two statements; a\n+b is one binary
    // expression. Mutant: inserting a terminator at every physical newline.
    let config = single(
        r#"{"version":1,"tokens":[{"external":"payload","primitive":"terminator","closers":"}","continuation":"+"}]}"#,
    );
    let mut state = ScanState::default();
    let token = scan(&config, &mut state, &[true], b"a\nb", 1).unwrap();
    assert_eq!((token.symbol, token.start, token.end), (41, 1, 1));
    assert!(scan(&config, &mut state, &[true], b"a\n+b", 1).is_none());
    // A consumed prefix is not skipped trivia: even an empty boundary or
    // pattern must advance past it, rather than publishing the old cursor.
    for scanner_json in [
        r#"{"version":1,"tokens":[{"external":"payload","primitive":"terminator","lead":"\\n","continuation":"+"}]}"#,
        r#"{"version":1,"tokens":[{"external":"payload","primitive":"pattern","lead":"\\n","pattern":" *"}]}"#,
    ] {
        let config = single(scanner_json);
        let token = scan(&config, &mut state, &[true], b"a\nb", 1).unwrap();
        assert_eq!((token.start, token.end), (2, 2));
    }
}

#[test]
fn contextual_literals_refuse_without_consuming_or_mutating() {
    // Oracle old css: :: is internal; ':' selects a pseudo only when the first
    // raw terminator is '{'. Mutants: greedy ':'; quote/comment-aware lookahead;
    // treating declaration whitespace or a namespace '|' as a descendant.
    let (grammar, _, config) = &*shared_scanner("css");
    let mut state = ScanState::default();
    let before = state.clone();
    let colon = valid(grammar, &["_pseudo_class_selector_colon"]);
    for (source, pos, expected) in [
        (&b"::slotted(button) {}"[..], 0, None),
        (&b"a:hover {}"[..], 1, Some((1, 2))),
        (&b"a { color: red }"[..], 9, None),
        (&b"a { b:hover {} }"[..], 5, Some((5, 6))),
        (&b"a:b(\";\"){}"[..], 1, None),
        (&b"a:b/*{*/;}"[..], 1, Some((1, 2))),
        (&b"a:b"[..], 1, None),
    ] {
        let actual =
            scan(config, &mut state, &colon, source, pos).map(|token| (token.start, token.end));
        assert_eq!(actual, expected, "{}", String::from_utf8_lossy(source));
        assert_eq!(state, before);
    }
    let selectors = valid(
        grammar,
        &["_descendant_operator", "_pseudo_class_selector_colon"],
    );
    for (source, expected) in [
        (&b"a b{}"[..], Some((2, 2))),
        (&b"a :b{}"[..], Some((2, 2))),
        (&b"a :b; c{}"[..], None),
        (&b"a : b{}"[..], None),
        (&b"a |b{}"[..], None),
        (&b"a _b{}"[..], None),
        (&b"a 1{}"[..], Some((2, 2))),
        (&b"a -1{}"[..], Some((2, 2))),
        (&b"a 9x{}"[..], Some((2, 2))),
    ] {
        assert_eq!(
            scan(config, &mut state, &selectors, source, 1).map(|token| (token.start, token.end)),
            expected
        );
        assert_eq!(state, before);
    }
}

#[test]
fn clean_selector_and_optional_tag_fixtures_match_the_oracle() {
    // Frozen oracle-old CSS/HTML, not engine-generated expected trees. Mutants:
    // plain ':' literal; missing rb/tr/colgroup relations; closing <input>
    // implicitly before its explicit matching closer; consuming a lookahead.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (name, extension, stems) in [
        (
            "css",
            "css",
            &[
                "up_selectors_008",
                "up_selectors_010",
                "up_selectors_012",
                "up_declarations_001",
                "up_declarations_004",
                "up_declarations_014",
            ][..],
        ),
        (
            "html",
            "html",
            &["up_main_002", "up_main_014", "up_main_015", "up_main_016"][..],
        ),
    ] {
        let pair = support::language_pair(name);
        let corpus = root.join(format!("corpora/engine-{name}-v1"));
        for stem in stems {
            let source = std::fs::read(corpus.join(format!("{stem}.{extension}"))).unwrap();
            let expected = std::fs::read_to_string(corpus.join(format!("{stem}.ts2"))).unwrap();
            let actual =
                tensor_engine::dump::dump2(&tensor_engine::parse::parse(&pair.0, &source));
            assert_eq!(actual, expected, "{name}/{stem}");
        }
    }
}

#[test]
fn terminators_distinguish_continuations_after_a_closer() {
    for (pins, expression) in [
        (
            ["typescript", "tsx"],
            "bfe2fd4e855f86db34894b6b17d26ff20453ba53cc430eae02d115aaa753c482",
        ),
        (
            ["typescript/v0.20.3", "tsx/v0.20.3"],
            "da9006c5902fcd64d02c22b67e8de898ba32e1750fbeb28dd3bf52f4a420f35f",
        ),
    ] {
        let cases = [
            (
                "class Packet{port}:X}",
                "458577796bd3855c8bba6b93e6388aeec5ecbf494984661dedc67af292e9c4eb",
            ),
            (
                "class Port{read()}:",
                "eaa692726d3beb8abf65fbbe7912fb5e98dbc9cfb08927b8391f124cb0694b24",
            ),
            (
                "class Packet{port \t}\r\n:",
                "68c8bd6e5e61e8117fe6591ac6af1f29f3b7f770a817de0fa3ff900467ed6a4d",
            ),
            (
                "class Packet{port\n}:",
                "5b9762e7a1b40f5869b955e1aa0bc2c9d17151a0f3bd3dbcd213aba0124b8505",
            ),
            (
                "class Packet{port}/*n*/:",
                "8ddbb239ef3e2807aa7f78e4f1fadb7a83c7dc17d6a31bcc41cb78284fe136d0",
            ),
            (
                "function f({p}:Opts) {}",
                "01b7551d06d9added0d4b7f7f4ad1ae183e8ac0cb79e107e9712b8bf71ef224b",
            ),
            ("const P = x ? () => { return y } : z;", expression),
        ];
        for pin in pins {
            let pair = support::language_pair(pin);
            support::assert_pair_dump_digests(&[&pair.0, &pair.1], &cases, pin);
        }
    }
}

#[test]
fn template_question_markup_and_statement_boundaries() {
    // Oracle-new JavaScript 0.25.0 / TypeScript 0.23.2. Mutants: template
    // whitespace skipped; '?' eats optional chaining/nullish coalescing; a
    // following ':' is treated as ternary (optional_parameter is `?` then
    // type_annotation); JSX whitespace-only lines become text; every newline
    // inserts; comments hide a following continuation.
    let (grammar, _, config) = &*shared_scanner("javascript");
    let mut state = ScanState::default();
    let template = valid(grammar, &["_template_chars"]);
    let token = scan(config, &mut state, &template, b"` hi ${x} tail `", 1).unwrap();
    assert_eq!((token.start, token.end), (1, 5));
    assert!(scan(config, &mut state, &template, b"${x}", 0).is_none());
    let question = valid(grammar, &["_ternary_qmark"]);
    for (source, expected) in [
        (&b"a?.b"[..], None),
        (&b"a??b"[..], None),
        (&b"a?.3:4"[..], Some((1, 2))),
        (&b"a? .1:2"[..], Some((1, 2))),
    ] {
        assert_eq!(
            scan(config, &mut state, &question, source, 1).map(|token| (token.start, token.end)),
            expected
        );
    }
    let (ts_grammar, _, ts_config) = &*shared_scanner("typescript");
    let ts_question = valid(ts_grammar, &["_ternary_qmark"]);
    assert!(
        scan(ts_config, &mut state, &ts_question, b"a?:b", 1).is_none(),
        "optional-parameter '?' is not _ternary_qmark"
    );
    assert_eq!(
        scan(ts_config, &mut state, &ts_question, b"a?b:c", 1)
            .map(|token| (token.start, token.end)),
        Some((1, 2))
    );
    let markup = valid(grammar, &["html_comment"]);
    let token = scan(config, &mut state, &markup, b"  <!--x\ny", 0).unwrap();
    assert_eq!((token.start, token.end), (2, 7));
    let expression = valid(grammar, &["html_comment", "||"]);
    assert!(scan(config, &mut state, &expression, b"<!--x\ny", 0).is_none());
    let text = valid(grammar, &["jsx_text"]);
    let token = scan(config, &mut state, &text, b"<A> hi &amp;</A>", 3).unwrap();
    assert_eq!((token.start, token.end), (3, 7));
    assert!(scan(config, &mut state, &text, b"<A>\n  </A>", 3).is_none());
    let boundary = valid(grammar, &["_automatic_semicolon"]);
    for (source, inserts) in [
        (&b"a\nb"[..], true),
        (&b"a\n+b"[..], false),
        (&b"a\n++b"[..], true),
        (&b"a\n!b"[..], true),
        (&b"a\n!=b"[..], false),
        (&b"a\ninstanceof b"[..], false),
        (&b"a\ninside"[..], true),
        (&b"a\n/*x*/b"[..], true),
        (&b"a\n/*x*/+b"[..], false),
        (&b"a\n`b`"[..], false),
    ] {
        let token = scan(config, &mut state, &boundary, source, 1);
        assert_eq!(
            token.is_some(),
            inserts,
            "{}",
            String::from_utf8_lossy(source)
        );
        if let Some(token) = token {
            assert_eq!((token.start, token.end), (1, 1));
        }
    }
    // The v0.20.x pins predate the template continuation: their reference
    // breaks at a newline before a backtick, so the same bytes insert.
    for name in ["javascript/v0.20.1", "typescript/v0.20.3", "tsx/v0.20.3"] {
        let (old_grammar, _, old_config) = &*shared_scanner(name);
        let old_boundary = valid(old_grammar, &["_automatic_semicolon"]);
        let mut old_state = ScanState::default();
        let token = scan(old_config, &mut old_state, &old_boundary, b"a\n`b`", 1);
        assert_eq!(
            token.map(|token| (token.start, token.end)),
            Some((1, 1)),
            "{name}"
        );
    }
    assert_eq!(state, ScanState::default());
    let bad_scanner = r#"{"version":1,"tokens":[{"external":"payload","primitive":"internal"}]}"#;
    let grammar = PreparedGrammar {
        externals: vec![External {
            name: "payload".into(),
            visibility: Visibility::Named,
            internal: None,
        }],
        ..PreparedGrammar::default()
    };
    let mut vocab = Vocab::default();
    vocab.ids.insert(Sym::external(0), 41);
    assert!(configure(&grammar, &vocab, Some(bad_scanner), &Budget::default())
        .unwrap_err()
        .detail
        .contains("internal fallback"));
}

#[test]
fn template_layout_and_typed_flow_tokens_match_full_oracles() {
    // ta-oracle-new typescript + ta-oracle-old yaml. Mutants: omitting the
    // signature terminator; template trivia skipping; block scalars eat siblings;
    // treating typed flow values as strings or requiring their trailing comma.
    assert_eq!(
        dump(
            "typescript",
            b"declare function f(): void\nlet x = `a${b}`\n"
        ),
        r"TSDUMP/2
0	program	0	43	0	0	2	0	-	n	-	-	-	-	2
0.0	ambient_declaration	0	26	0	0	0	26	-	n	-	-	-	-	2
0.0.0	declare	0	7	0	0	0	7	-	a	-	-	-	-	0
0.0.1	function_signature	8	26	0	8	0	26	-	n	-	-	-	-	4
0.0.1.0	function	8	16	0	8	0	16	-	a	-	-	-	-	0
0.0.1.1	identifier	17	18	0	17	0	18	name	n	-	-	-	-	0
0.0.1.2	formal_parameters	18	20	0	18	0	20	parameters	n	-	-	-	-	2
0.0.1.2.0	(	18	19	0	18	0	19	-	a	-	-	-	-	0
0.0.1.2.1	)	19	20	0	19	0	20	-	a	-	-	-	-	0
0.0.1.3	type_annotation	20	26	0	20	0	26	return_type	n	-	-	-	-	2
0.0.1.3.0	:	20	21	0	20	0	21	-	a	-	-	-	-	0
0.0.1.3.1	predefined_type	22	26	0	22	0	26	-	n	-	-	-	-	1
0.0.1.3.1.0	void	22	26	0	22	0	26	-	a	-	-	-	-	0
0.1	lexical_declaration	27	42	1	0	1	15	-	n	-	-	-	-	2
0.1.0	let	27	30	1	0	1	3	kind	a	-	-	-	-	0
0.1.1	variable_declarator	31	42	1	4	1	15	-	n	-	-	-	-	3
0.1.1.0	identifier	31	32	1	4	1	5	name	n	-	-	-	-	0
0.1.1.1	=	33	34	1	6	1	7	-	a	-	-	-	-	0
0.1.1.2	template_string	35	42	1	8	1	15	value	n	-	-	-	-	4
0.1.1.2.0	`	35	36	1	8	1	9	-	a	-	-	-	-	0
0.1.1.2.1	string_fragment	36	37	1	9	1	10	-	n	-	-	-	-	0
0.1.1.2.2	template_substitution	37	41	1	10	1	14	-	n	-	-	-	-	3
0.1.1.2.2.0	${	37	39	1	10	1	12	-	a	-	-	-	-	0
0.1.1.2.2.1	identifier	39	40	1	12	1	13	-	n	-	-	-	-	0
0.1.1.2.2.2	}	40	41	1	13	1	14	-	a	-	-	-	-	0
0.1.1.2.3	`	41	42	1	14	1	15	-	a	-	-	-	-	0
"
    );
    assert_eq!(
        dump("yaml", b"a: |\n  x\nb: [1, true]\n"),
        r"TSDUMP/2
0	stream	0	22	0	0	3	0	-	n	-	-	-	-	1
0.0	document	0	22	0	0	3	0	-	n	-	-	-	-	1
0.0.0	block_node	0	22	0	0	3	0	-	n	-	-	-	-	1
0.0.0.0	block_mapping	0	22	0	0	3	0	-	n	-	-	-	-	2
0.0.0.0.0	block_mapping_pair	0	8	0	0	1	3	-	n	-	-	-	-	3
0.0.0.0.0.0	flow_node	0	1	0	0	0	1	key	n	-	-	-	-	1
0.0.0.0.0.0.0	plain_scalar	0	1	0	0	0	1	-	n	-	-	-	-	1
0.0.0.0.0.0.0.0	string_scalar	0	1	0	0	0	1	-	n	-	-	-	-	0
0.0.0.0.0.1	:	1	2	0	1	0	2	-	a	-	-	-	-	0
0.0.0.0.0.2	block_node	3	8	0	3	1	3	value	n	-	-	-	-	1
0.0.0.0.0.2.0	block_scalar	3	8	0	3	1	3	-	n	-	-	-	-	1
0.0.0.0.0.2.0.0	|	3	4	0	3	0	4	-	a	-	-	-	-	0
0.0.0.0.1	block_mapping_pair	9	21	2	0	2	12	-	n	-	-	-	-	3
0.0.0.0.1.0	flow_node	9	10	2	0	2	1	key	n	-	-	-	-	1
0.0.0.0.1.0.0	plain_scalar	9	10	2	0	2	1	-	n	-	-	-	-	1
0.0.0.0.1.0.0.0	string_scalar	9	10	2	0	2	1	-	n	-	-	-	-	0
0.0.0.0.1.1	:	10	11	2	1	2	2	-	a	-	-	-	-	0
0.0.0.0.1.2	flow_node	12	21	2	3	2	12	value	n	-	-	-	-	1
0.0.0.0.1.2.0	flow_sequence	12	21	2	3	2	12	-	n	-	-	-	-	5
0.0.0.0.1.2.0.0	[	12	13	2	3	2	4	-	a	-	-	-	-	0
0.0.0.0.1.2.0.1	flow_node	13	14	2	4	2	5	-	n	-	-	-	-	1
0.0.0.0.1.2.0.1.0	plain_scalar	13	14	2	4	2	5	-	n	-	-	-	-	1
0.0.0.0.1.2.0.1.0.0	integer_scalar	13	14	2	4	2	5	-	n	-	-	-	-	0
0.0.0.0.1.2.0.2	,	14	15	2	5	2	6	-	a	-	-	-	-	0
0.0.0.0.1.2.0.3	flow_node	16	20	2	7	2	11	-	n	-	-	-	-	1
0.0.0.0.1.2.0.3.0	plain_scalar	16	20	2	7	2	11	-	n	-	-	-	-	1
0.0.0.0.1.2.0.3.0.0	boolean_scalar	16	20	2	7	2	11	-	n	-	-	-	-	0
0.0.0.0.1.2.0.4	]	20	21	2	11	2	12	-	a	-	-	-	-	0
"
    );
}

#[test]
fn jsx_content_and_interpolated_document_strings_preserve_leaf_spans() {
    // ta-oracle-new tsx/php. Mutants: JSX content starts after whitespace;
    // a heredoc treats '$name' as text or includes closing-line indentation.
    assert_eq!(
        dump("tsx", b"const x = <A> hi {y}</A>\n"),
        r"TSDUMP/2
0	program	0	25	0	0	1	0	-	n	-	-	-	-	1
0.0	lexical_declaration	0	24	0	0	0	24	-	n	-	-	-	-	2
0.0.0	const	0	5	0	0	0	5	kind	a	-	-	-	-	0
0.0.1	variable_declarator	6	24	0	6	0	24	-	n	-	-	-	-	3
0.0.1.0	identifier	6	7	0	6	0	7	name	n	-	-	-	-	0
0.0.1.1	=	8	9	0	8	0	9	-	a	-	-	-	-	0
0.0.1.2	jsx_element	10	24	0	10	0	24	value	n	-	-	-	-	4
0.0.1.2.0	jsx_opening_element	10	13	0	10	0	13	open_tag	n	-	-	-	-	3
0.0.1.2.0.0	<	10	11	0	10	0	11	-	a	-	-	-	-	0
0.0.1.2.0.1	identifier	11	12	0	11	0	12	name	n	-	-	-	-	0
0.0.1.2.0.2	>	12	13	0	12	0	13	-	a	-	-	-	-	0
0.0.1.2.1	jsx_text	13	17	0	13	0	17	-	n	-	-	-	-	0
0.0.1.2.2	jsx_expression	17	20	0	17	0	20	-	n	-	-	-	-	3
0.0.1.2.2.0	{	17	18	0	17	0	18	-	a	-	-	-	-	0
0.0.1.2.2.1	identifier	18	19	0	18	0	19	-	n	-	-	-	-	0
0.0.1.2.2.2	}	19	20	0	19	0	20	-	a	-	-	-	-	0
0.0.1.2.3	jsx_closing_element	20	24	0	20	0	24	close_tag	n	-	-	-	-	3
0.0.1.2.3.0	</	20	22	0	20	0	22	-	a	-	-	-	-	0
0.0.1.2.3.1	identifier	22	23	0	22	0	23	name	n	-	-	-	-	0
0.0.1.2.3.2	>	23	24	0	23	0	24	-	a	-	-	-	-	0
"
    );
    assert_eq!(
        dump("php", b"<?php $s = <<<END\nhi $name\n  END;\n"),
        r"TSDUMP/2
0	program	0	34	0	0	3	0	-	n	-	-	-	-	2
0.0	php_tag	0	5	0	0	0	5	-	n	-	-	-	-	0
0.1	expression_statement	6	33	0	6	2	6	-	n	-	-	-	-	2
0.1.0	assignment_expression	6	32	0	6	2	5	-	n	-	-	-	-	3
0.1.0.0	variable_name	6	8	0	6	0	8	left	n	-	-	-	-	2
0.1.0.0.0	$	6	7	0	6	0	7	-	a	-	-	-	-	0
0.1.0.0.1	name	7	8	0	7	0	8	-	n	-	-	-	-	0
0.1.0.1	=	9	10	0	9	0	10	-	a	-	-	-	-	0
0.1.0.2	heredoc	11	32	0	11	2	5	right	n	-	-	-	-	4
0.1.0.2.0	<<<	11	14	0	11	0	14	-	a	-	-	-	-	0
0.1.0.2.1	heredoc_start	14	17	0	14	0	17	identifier	n	-	-	-	-	0
0.1.0.2.2	heredoc_body	17	26	0	17	1	8	value	n	-	-	-	-	2
0.1.0.2.2.0	string_content	18	21	1	0	1	3	-	n	-	-	-	-	0
0.1.0.2.2.1	variable_name	21	26	1	3	1	8	-	n	-	-	-	-	2
0.1.0.2.2.1.0	$	21	22	1	3	1	4	-	a	-	-	-	-	0
0.1.0.2.2.1.1	name	22	26	1	4	1	8	-	n	-	-	-	-	0
0.1.0.2.3	heredoc_end	29	32	2	2	2	5	end_tag	n	-	-	-	-	0
0.1.1	;	32	33	2	5	2	6	-	a	-	-	-	-	0
"
    );
}
