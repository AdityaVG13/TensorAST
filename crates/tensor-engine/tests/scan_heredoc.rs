//! Heredoc and percent-region scanner rows against frozen oracle dumps.
//! Oracle commands: ta-oracle-{new,old} LANG --dump2 < INPUT.
#![cfg(feature = "compiler")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::assert_is_empty
)]

use std::fmt::Write as _;

use crate::support::scan as support;

use support::{dump, scan, scanner, valid};
use tensor_engine::Language;
use tensor_engine::scan::ScanState;

fn kind_spans(dump: &str, kind: &str) -> Vec<(u32, u32, bool)> {
    let mut found = Vec::new();
    for line in dump.lines() {
        let mut cols = line.split('\t');
        if cols.next().is_none() || cols.next() != Some(kind) {
            continue;
        }
        let (Some(start), Some(end)) = (cols.next(), cols.next()) else {
            continue;
        };
        let (Ok(start), Ok(end)) = (start.parse(), end.parse()) else {
            continue;
        };
        found.push((start, end, cols.nth(7) == Some("+")));
    }
    found
}

fn first_span(dump: &str, kind: &str) -> Option<(u32, u32)> {
    kind_spans(dump, kind).first().map(|&(s, e, _)| (s, e))
}

fn spans(dump: &str, kind: &str) -> Vec<(u32, u32)> {
    kind_spans(dump, kind)
        .into_iter()
        .map(|(s, e, _)| (s, e))
        .collect()
}

#[test]
fn heredoc_label_and_follower_are_independent_boundaries() {
    // ta-oracle-new. The first Bash case closes before a word suffix. The
    // second skips a mid-line label and an incomplete label. PHP, Ruby and
    // Perl keep a longer word in the body and close on the next full label.
    for (pin, source, expected) in [
        (
            "bash",
            "cat <<'END'\ninside\nENDING\necho done\n",
            "b974950d634ddc7758bc0fdabac55b854eacce98c7a050ee9964b2fa47cd222e",
        ),
        (
            "bash",
            "cat <<END\nx ENDjunk\nEN\nEND; echo done\n",
            "f9dce07460f40b0faa13b5f561ff8803d028e5f8782bf4cd948cb77fe4637a46",
        ),
        (
            "bash",
            "cat <<E\nx $n\nEX\n",
            "8ef806b025b61502e18fcbc05ca86b07409c85a4e1a899f0b06b277dc0a0c4b3",
        ),
        (
            "php",
            "<?php $x = <<<'E'\nEE\nE;\n",
            "dd8aee2abb8ef208f773b972fdf48d09cc7f790c274a1d94ec65da480ea30f37",
        ),
        (
            "ruby",
            "x = <<E\nEX\nE\n",
            "6268ed9e82d14a047b5c7318a9da7a776bc7a34e20b4c6bc5d8638c1ed06be12",
        ),
        (
            "perl",
            "my $x = <<'E';\nEX\nE\n",
            "9c6931bfe6ef2afc755ee5dc8e96e75cfc9c8cf9e642a05f66b3a04667fbfd7d",
        ),
        (
            "perl",
            "print <<'A', <<\"A\";\n$x\nA\n$y\nA\n$d;\n",
            "5ef8128e6ab3beec0ea326847fa65662a2582a48f6cde9f93cb0fa1e0ff7e78c",
        ),
    ] {
        let pair = support::language_pair(pin);
        support::assert_pair_dump_digests(&[&pair.0, &pair.1], &[(source, expected)], pin);
    }
}

#[test]
fn percent_regions_and_fifo_pending_heredocs_match_frozen_oracles() {
    // ta-oracle-new ruby. Mutants: non-nested percent pairs, interpolation in
    // raw content, merging word-array elements, treating pending delimiters LIFO.
    let ruby = support::language_pair("ruby");
    let parse_dump =
        |source: &[u8]| tensor_engine::dump::dump2(&tensor_engine::parse::parse(&ruby.0, source));
    assert_eq!(
        parse_dump(b"x = %Q{a{b}#{c}}\ny = %w(one two)\n"),
        r#"TSDUMP/2
0	program	0	33	0	0	2	0	-	n	-	-	-	-	2
0.0	assignment	0	16	0	0	0	16	-	n	-	-	-	-	3
0.0.0	identifier	0	1	0	0	0	1	left	n	-	-	-	-	0
0.0.1	=	2	3	0	2	0	3	-	a	-	-	-	-	0
0.0.2	string	4	16	0	4	0	16	right	n	-	-	-	-	4
0.0.2.0	"	4	7	0	4	0	7	-	a	-	-	-	-	0
0.0.2.1	string_content	7	11	0	7	0	11	-	n	-	-	-	-	0
0.0.2.2	interpolation	11	15	0	11	0	15	-	n	-	-	-	-	3
0.0.2.2.0	#{	11	13	0	11	0	13	-	a	-	-	-	-	0
0.0.2.2.1	identifier	13	14	0	13	0	14	-	n	-	-	-	-	0
0.0.2.2.2	}	14	15	0	14	0	15	-	a	-	-	-	-	0
0.0.2.3	"	15	16	0	15	0	16	-	a	-	-	-	-	0
0.1	assignment	17	32	1	0	1	15	-	n	-	-	-	-	3
0.1.0	identifier	17	18	1	0	1	1	left	n	-	-	-	-	0
0.1.1	=	19	20	1	2	1	3	-	a	-	-	-	-	0
0.1.2	string_array	21	32	1	4	1	15	right	n	-	-	-	-	4
0.1.2.0	%w(	21	24	1	4	1	7	-	a	-	-	-	-	0
0.1.2.1	bare_string	24	27	1	7	1	10	-	n	-	-	-	-	1
0.1.2.1.0	string_content	24	27	1	7	1	10	-	n	-	-	-	-	0
0.1.2.2	bare_string	28	31	1	11	1	14	-	n	-	-	-	-	1
0.1.2.2.0	string_content	28	31	1	11	1	14	-	n	-	-	-	-	0
0.1.2.3	)	31	32	1	14	1	15	-	a	-	-	-	-	0
"#
    );
    assert_eq!(
        parse_dump(b"s = <<A, <<B\none\nA\ntwo\nB\n"),
        r"TSDUMP/2
0	program	0	25	0	0	5	0	-	n	-	-	-	-	3
0.0	assignment	0	12	0	0	0	12	-	n	-	-	-	-	3
0.0.0	identifier	0	1	0	0	0	1	left	n	-	-	-	-	0
0.0.1	=	2	3	0	2	0	3	-	a	-	-	-	-	0
0.0.2	right_assignment_list	4	12	0	4	0	12	right	n	-	-	-	-	3
0.0.2.0	heredoc_beginning	4	7	0	4	0	7	-	n	-	-	-	-	0
0.0.2.1	,	7	8	0	7	0	8	-	a	-	-	-	-	0
0.0.2.2	heredoc_beginning	9	12	0	9	0	12	-	n	-	-	-	-	0
0.1	heredoc_body	12	18	0	12	2	1	-	n	+	-	-	-	2
0.1.0	heredoc_content	12	17	0	12	2	0	-	n	-	-	-	-	0
0.1.1	heredoc_end	17	18	2	0	2	1	-	n	-	-	-	-	0
0.2	heredoc_body	18	24	2	1	4	1	-	n	+	-	-	-	2
0.2.0	heredoc_content	18	23	2	1	4	0	-	n	-	-	-	-	0
0.2.1	heredoc_end	23	24	4	0	4	1	-	n	-	-	-	-	0
"
    );
    assert_eq!(
        parse_dump(b"x = <<~\"EOF\"\n  hi #{name}\n  EOF\n"),
        r"TSDUMP/2
0	program	0	32	0	0	3	0	-	n	-	-	-	-	2
0.0	assignment	0	12	0	0	0	12	-	n	-	-	-	-	3
0.0.0	identifier	0	1	0	0	0	1	left	n	-	-	-	-	0
0.0.1	=	2	3	0	2	0	3	-	a	-	-	-	-	0
0.0.2	heredoc_beginning	4	12	0	4	0	12	right	n	-	-	-	-	0
0.1	heredoc_body	12	31	0	12	2	5	-	n	+	-	-	-	4
0.1.0	heredoc_content	12	18	0	12	1	5	-	n	-	-	-	-	0
0.1.1	interpolation	18	25	1	5	1	12	-	n	-	-	-	-	3
0.1.1.0	#{	18	20	1	5	1	7	-	a	-	-	-	-	0
0.1.1.1	identifier	20	24	1	7	1	11	-	n	-	-	-	-	0
0.1.1.2	}	24	25	1	11	1	12	-	a	-	-	-	-	0
0.1.2	heredoc_content	25	28	1	12	2	2	-	n	-	-	-	-	0
0.1.3	heredoc_end	28	31	2	2	2	5	-	n	-	-	-	-	0
"
    );
}

#[test]
fn quoted_shell_and_document_heredocs_keep_boundary_spans() {
    // ta-oracle-new bash/php. Mutants: interpolating quoted terminators,
    // discarding first hidden content run, consuming final LF/indent in PHP,
    // ending a region on a delimiter prefix rather than the complete name.
    assert_eq!(
        dump("bash", b"cat <<-\"EOF\"\nhi $name\nEOF\n"),
        r"TSDUMP/2
0	program	0	26	0	0	3	0	-	n	-	-	-	-	1
0.0	redirected_statement	0	25	0	0	2	3	-	n	-	-	-	-	2
0.0.0	command	0	3	0	0	0	3	body	n	-	-	-	-	1
0.0.0.0	command_name	0	3	0	0	0	3	name	n	-	-	-	-	1
0.0.0.0.0	word	0	3	0	0	0	3	-	n	-	-	-	-	0
0.0.1	heredoc_redirect	4	25	0	4	2	3	redirect	n	-	-	-	-	4
0.0.1.0	<<-	4	7	0	4	0	7	-	a	-	-	-	-	0
0.0.1.1	heredoc_start	7	12	0	7	0	12	-	n	-	-	-	-	0
0.0.1.2	heredoc_body	13	22	1	0	2	0	-	n	-	-	-	-	0
0.0.1.3	heredoc_end	22	25	2	0	2	3	-	n	-	-	-	-	0
"
    );
    assert_eq!(
        dump("bash", b"cat <<A\none $x two\nA\n"),
        r"TSDUMP/2
0	program	0	21	0	0	3	0	-	n	-	-	-	-	1
0.0	redirected_statement	0	20	0	0	2	1	-	n	-	-	-	-	2
0.0.0	command	0	3	0	0	0	3	body	n	-	-	-	-	1
0.0.0.0	command_name	0	3	0	0	0	3	name	n	-	-	-	-	1
0.0.0.0.0	word	0	3	0	0	0	3	-	n	-	-	-	-	0
0.0.1	heredoc_redirect	4	20	0	4	2	1	redirect	n	-	-	-	-	4
0.0.1.0	<<	4	6	0	4	0	6	-	a	-	-	-	-	0
0.0.1.1	heredoc_start	6	7	0	6	0	7	-	n	-	-	-	-	0
0.0.1.2	heredoc_body	8	19	1	0	2	0	-	n	-	-	-	-	2
0.0.1.2.0	simple_expansion	12	14	1	4	1	6	-	n	-	-	-	-	2
0.0.1.2.0.0	$	12	13	1	4	1	5	-	a	-	-	-	-	0
0.0.1.2.0.1	variable_name	13	14	1	5	1	6	-	n	-	-	-	-	0
0.0.1.2.1	heredoc_content	14	19	1	6	2	0	-	n	-	-	-	-	0
0.0.1.3	heredoc_end	19	20	2	0	2	1	-	n	-	-	-	-	0
"
    );
    assert_eq!(
        dump("php", b"<?php $s = <<<'END'\nx $y\n END;\n"),
        r"TSDUMP/2
0	program	0	31	0	0	3	0	-	n	-	-	-	-	2
0.0	php_tag	0	5	0	0	0	5	-	n	-	-	-	-	0
0.1	expression_statement	6	30	0	6	2	5	-	n	-	-	-	-	2
0.1.0	assignment_expression	6	29	0	6	2	4	-	n	-	-	-	-	3
0.1.0.0	variable_name	6	8	0	6	0	8	left	n	-	-	-	-	2
0.1.0.0.0	$	6	7	0	6	0	7	-	a	-	-	-	-	0
0.1.0.0.1	name	7	8	0	7	0	8	-	n	-	-	-	-	0
0.1.0.1	=	9	10	0	9	0	10	-	a	-	-	-	-	0
0.1.0.2	nowdoc	11	29	0	11	2	4	right	n	-	-	-	-	6
0.1.0.2.0	<<<	11	14	0	11	0	14	-	a	-	-	-	-	0
0.1.0.2.1	'	14	15	0	14	0	15	-	a	-	-	-	-	0
0.1.0.2.2	heredoc_start	15	18	0	15	0	18	identifier	n	-	-	-	-	0
0.1.0.2.3	'	18	19	0	18	0	19	-	a	-	-	-	-	0
0.1.0.2.4	nowdoc_body	19	24	0	19	1	4	value	n	-	-	-	-	1
0.1.0.2.4.0	nowdoc_string	20	24	1	0	1	4	-	n	-	-	-	-	0
0.1.0.2.5	heredoc_end	26	29	2	1	2	4	end_tag	n	-	-	-	-	0
0.1.1	;	29	30	2	4	2	5	-	a	-	-	-	-	0
"
    );
}

#[test]
fn heredoc_activation_composes_with_grammar_owned_line_breaks() {
    // Independently authored syntax: no shell words, redirects, or kind names.
    // Both ownership choices must reach the same public parse/scanner path.
    for newline in ["\n", "\r\n"] {
        for consumes in [false, true] {
            let mut members = vec![serde_json::json!({"type":"SYMBOL","name":"marker"})];
            if consumes {
                members.push(serde_json::json!({"type":"ALIAS","named":true,"value":"separator","content":{"type":"STRING","value":newline}}));
            }
            members.extend(
                ["payload", "finish"].map(|name| serde_json::json!({"type":"SYMBOL","name":name})),
            );
            let externals = ["marker", "payload", "finish"]
                .map(|name| serde_json::json!({"type":"SYMBOL","name":name}));
            let grammar = serde_json::json!({
                "name":"queued_records", "rules":{"document":{"type":"SEQ","members":members}},
                "externals":externals, "extras":[]
            });
            let scanner_json = r#"{"version":1,"heredocs":[{"prefixes":["<<"],"skip_break":true}],"tokens":[{"external":"marker","primitive":"heredoc","phase":"open"},{"external":"payload","primitive":"heredoc","phase":"whole"},{"external":"finish","primitive":"heredoc","phase":"close"}]}"#;
            let language =
                support::compile_grammar_json(&grammar.to_string(), Some(scanner_json)).unwrap();
            let source = format!("<<A{newline}{newline}é{newline}A");
            let tree = tensor_engine::parse::parse(&language, source.as_bytes());
            let actual = tensor_engine::dump::dump2(&tree);
            // The body skips its leading blank line (bash oracle:
            // `cat <<A\n\né\nA` body 9..12 at row 2), so payload starts at `é`.
            let body_start = 3 + 2 * newline.len();
            let end_start = body_start + "é".len() + newline.len();
            let end = source.len();
            let body_index = if consumes { 2 } else { 1 };
            let mut expected = format!(
                "TSDUMP/2\n0\tdocument\t0\t{end}\t0\t0\t3\t1\t-\tn\t-\t-\t-\t-\t{}\n0.0\tmarker\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n",
                body_index + 2
            );
            if consumes {
                let _ = writeln!(
                    expected,
                    "0.1\tseparator\t3\t{}\t0\t3\t1\t0\t-\tn\t-\t-\t-\t-\t0",
                    3 + newline.len()
                );
            }
            let _ = writeln!(
                expected,
                "0.{body_index}\tpayload\t{body_start}\t{end_start}\t2\t0\t3\t0\t-\tn\t-\t-\t-\t-\t0\n0.{}\tfinish\t{end_start}\t{end}\t3\t0\t3\t1\t-\tn\t-\t-\t-\t-\t0",
                body_index + 1
            );
            assert_eq!(actual, expected, "grammar consumes line break: {consumes}");
        }
    }

    // The body/end spans are the unchanged Bash oracle observations above.
    // Its grammar consumes the line break before asking the scanner for body.
    let (bash_grammar, _, bash_config) = scanner("bash");
    for (source, tokens) in [
        (
            &b"cat <<-\"EOF\"\nhi $name\nEOF\n"[..],
            &[
                ("heredoc_start", 7, 12),
                ("simple_heredoc_body", 13, 22),
                ("heredoc_end", 22, 25),
            ][..],
        ),
        (
            &b"cat <<A\none $x two\nA\n"[..],
            &[
                ("heredoc_start", 6, 7),
                ("_heredoc_body_beginning", 8, 12),
                ("heredoc_content", 14, 19),
                ("heredoc_end", 19, 20),
            ][..],
        ),
    ] {
        let mut state = ScanState::default();
        for &(name, start, end) in tokens {
            let token = scan(
                &bash_config,
                &mut state,
                &valid(&bash_grammar, &[name]),
                source,
                start,
            )
            .expect(name);
            assert_eq!((token.start, token.end), (start, end));
        }
        assert_eq!(state, ScanState::default());
    }
}

#[test]
fn heredoc_body_owns_the_gap_before_its_first_content_byte() {
    // Frozen ta-oracle-new bash --dump2. A body begins at its first non-indent
    // byte: the gap after the opening break and any leading blank lines belong
    // to the scanner that owns that break, while later lines keep their
    // indentation. An indented terminator closes for both `<<` and `<<-`.
    // Mutants: including the first line's indentation in the body, refusing a
    // blank-line gap, and requiring column-zero terminators.
    let cases: [(&[u8], &str); 3] = [
        (
            b"cat <<-END\n\tindented\n\tEND\n",
            "TSDUMP/2\n0\tprogram\t0\t26\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t25\t0\t0\t2\t4\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t25\t0\t4\t2\t4\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<-\t4\t7\t0\t4\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t7\t10\t0\t7\t0\t10\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t12\t22\t1\t1\t2\t1\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t22\t25\t2\t1\t2\t4\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"cat <<E\n\n  x\nE\n",
            "TSDUMP/2\n0\tprogram\t0\t15\t0\t0\t4\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t14\t0\t0\t3\t1\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t14\t0\t4\t3\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t11\t13\t2\t2\t3\t0\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t13\t14\t3\t0\t3\t1\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"cat <<E\n  E\n",
            "TSDUMP/2\n0\tprogram\t0\t12\t0\t0\t2\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t11\t0\t0\t1\t3\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t11\t0\t4\t1\t3\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t10\t10\t1\t2\t1\t2\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t10\t11\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t0\n",
        ),
    ];
    let bash = support::language_pair("bash");
    support::assert_pair_dumps("bash", &bash, &cases);
}

#[test]
fn a_body_that_never_establishes_its_terminator_is_not_an_accepting_token() {
    // Independent scanner contract, data-gated by `end_eof`. The oracle rejects
    // `cat <<E\nno end here` outright (ERROR, no `heredoc_end`) instead of
    // letting the body own that unfinished line. A label at EOF stays the one
    // legal EOF terminator. A completed line at EOF is published instead and
    // is not this refusal. Mutant: dropping the
    // refusal makes every row here return the run to end of input.
    let (bash_grammar, _, bash_config) = scanner("bash");
    let terminated = &b"cat <<E\nx\nE\n"[..];
    let unterminated = &b"cat <<E\nno end here"[..];
    // Control: the same row accepts the same prefix once a terminator exists.
    // After the label only the body row is valid: a label row at byte 8 would
    // accept `no` as a second heredoc label and hide the refusal.
    let mut state = ScanState::default();
    let whole = valid(&bash_grammar, &["heredoc_start", "simple_heredoc_body"]);
    scan(&bash_config, &mut state, &whole, terminated, 6).expect("heredoc_start");
    let body = valid(&bash_grammar, &["simple_heredoc_body"]);
    assert!(
        scan(&bash_config, &mut state, &body, terminated, 8).is_some(),
        "a terminated body is accepted"
    );
    for external in [
        "simple_heredoc_body",
        "_heredoc_body_beginning",
        "heredoc_content",
    ] {
        let mut state = ScanState::default();
        let open_valid = valid(&bash_grammar, &["heredoc_start", external]);
        scan(&bash_config, &mut state, &open_valid, unterminated, 6).expect("heredoc_start");
        let body = valid(&bash_grammar, &[external]);
        assert!(
            scan(&bash_config, &mut state, &body, unterminated, 8).is_none(),
            "{external} must refuse an unterminated body"
        );
    }
}

#[test]
fn indented_line_leading_heredoc_stop_is_body_text() {
    // ta-oracle-new bash --dump2. An indented line-leading `$` is text
    // (`  ${v} y` is one body). Column 0, a `$` after a content byte, and the
    // same spelling in a string still split. Mutants: every `$` stops, or none do.
    let cases: [(&[u8], &str); 4] = [
        (
            b"cat <<E\n  ${v} y\nE\n",
            "TSDUMP/2\n0\tprogram\t0\t19\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t18\t0\t0\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t18\t0\t4\t2\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t10\t17\t1\t2\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t17\t18\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"cat <<E\n${v} y\nE\n",
            "TSDUMP/2\n0\tprogram\t0\t17\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t16\t0\t0\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t16\t0\t4\t2\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t8\t15\t1\t0\t2\t0\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.1.2.0\texpansion\t8\t12\t1\t0\t1\t4\t-\tn\t-\t-\t-\t-\t3\n\
             0.0.1.2.0.0\t${\t8\t10\t1\t0\t1\t2\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2.0.1\tvariable_name\t10\t11\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2.0.2\t}\t11\t12\t1\t3\t1\t4\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2.1\theredoc_content\t12\t15\t1\t4\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t15\t16\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"cat <<E\n  x ${v} y\nE\n",
            "TSDUMP/2\n0\tprogram\t0\t21\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t20\t0\t0\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t20\t0\t4\t2\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t10\t19\t1\t2\t2\t0\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.1.2.0\texpansion\t12\t16\t1\t4\t1\t8\t-\tn\t-\t-\t-\t-\t3\n\
             0.0.1.2.0.0\t${\t12\t14\t1\t4\t1\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2.0.1\tvariable_name\t14\t15\t1\t6\t1\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2.0.2\t}\t15\t16\t1\t7\t1\t8\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2.1\theredoc_content\t16\t19\t1\t8\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t19\t20\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"echo \"  ${v} y\"\n",
            "TSDUMP/2\n0\tprogram\t0\t16\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tcommand\t0\t15\t0\t0\t0\t15\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand_name\t0\t4\t0\t0\t0\t4\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tword\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\tstring\t5\t15\t0\t5\t0\t15\targument\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t\"\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\texpansion\t6\t12\t0\t6\t0\t12\t-\tn\t-\t-\t-\t-\t3\n\
             0.0.1.1.0\t${\t6\t10\t0\t6\t0\t10\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1.1\tvariable_name\t10\t11\t0\t10\t0\t11\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.1.2\t}\t11\t12\t0\t11\t0\t12\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2\tstring_content\t12\t14\t0\t12\t0\t14\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\t\"\t14\t15\t0\t14\t0\t15\t-\ta\t-\t-\t-\t-\t0\n",
        ),
    ];
    let bash = support::language_pair("bash");
    support::assert_pair_dumps("bash", &bash, &cases);
}

#[test]
fn column_zero_heredoc_backtick_is_body_text() {
    // ta-oracle-new bash --dump2, exact `cat <<E\n`c`\nE\n`. A column-0
    // backtick is one heredoc body, not a command_substitution. The same
    // position's `$(c)` still is. Mutant: the retained ship tree, which wraps
    // `` `c` `` in command_substitution, or a leaf that also swallows `$(c)`.
    let cases: [(&[u8], &str); 2] = [
        (
            b"cat <<E\n`c`\nE\n",
            "TSDUMP/2\n0\tprogram\t0\t14\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t13\t0\t0\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t13\t0\t4\t2\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t8\t12\t1\t0\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t12\t13\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n",
        ),
        (
            b"cat <<E\n$(c)\nE\n",
            "TSDUMP/2\n0\tprogram\t0\t15\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
             0.0\tredirected_statement\t0\t14\t0\t0\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1\theredoc_redirect\t4\t14\t0\t4\t2\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
             0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2\theredoc_body\t8\t13\t1\t0\t2\t0\t-\tn\t-\t-\t-\t-\t2\n\
             0.0.1.2.0\tcommand_substitution\t8\t12\t1\t0\t1\t4\t-\tn\t-\t-\t-\t-\t3\n\
             0.0.1.2.0.0\t$(\t8\t10\t1\t0\t1\t2\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2.0.1\tcommand\t10\t11\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t1\n\
             0.0.1.2.0.1.0\tcommand_name\t10\t11\t1\t2\t1\t3\tname\tn\t-\t-\t-\t-\t1\n\
             0.0.1.2.0.1.0.0\tword\t10\t11\t1\t2\t1\t3\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.2.0.2\t)\t11\t12\t1\t3\t1\t4\t-\ta\t-\t-\t-\t-\t0\n\
             0.0.1.2.1\theredoc_content\t13\t13\t2\t0\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
             0.0.1.3\theredoc_end\t13\t14\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n",
        ),
    ];
    let bash = support::language_pair("bash");
    support::assert_pair_dumps("bash", &bash, &cases);
}

#[test]
#[allow(clippy::too_many_lines)]
fn posix_space_no_lf_is_a_heredoc_indent_class() {
    // Independent grammar, not a language hook. ta-oracle-new: Bash `<<`/`<<-`
    // and PHP `<<<` close after VT/FF/lone CR the same way they close after a
    // space; Perl `<<~` owns that lone CR (`heredoc_end_identifier` 12-14 on
    // `print <<~E;\n\rE\n`). Ruby `<<~` stays policy 2: VT does not close.
    // LF is a break, and the CR of CRLF is not indent. A lone CR before `$`
    // is body text, like VT/FF; `$` after CRLF still splits. PHP `trim_break`
    // drops the break after terminator-line VT/FF/CR and keeps a content-line VT.
    fn probe(scanner_json: &str, grammar_prefix: bool, source: &[u8]) -> String {
        run(scanner_json, grammar_prefix, source, None)
    }
    /// `tail` replaces `close` with a grammar string. A column-zero stop is not
    /// observed here: whole phase declines that row instead of emitting a body.
    fn run(scanner_json: &str, grammar_prefix: bool, source: &[u8], tail: Option<&str>) -> String {
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex, OnceLock};
        type ProbeKey = (String, bool, Option<String>);
        type LangPair = Arc<(Language, Language)>;
        static CACHE: OnceLock<Mutex<HashMap<ProbeKey, LangPair>>> = OnceLock::new();
        let key = (
            scanner_json.to_owned(),
            grammar_prefix,
            tail.map(str::to_owned),
        );
        let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
        let pair = if let Some(cached) = map
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .cloned()
        {
            cached
        } else {
            let mut members = Vec::new();
            if grammar_prefix {
                members.push(serde_json::json!({"type": "STRING", "value": "<<-"}));
            }
            members.extend([
                serde_json::json!({"type": "SYMBOL", "name": "open"}),
                serde_json::json!({"type": "SYMBOL", "name": "body"}),
            ]);
            if let Some(tail) = tail {
                members.push(serde_json::json!({"type": "STRING", "value": tail}));
            } else {
                members.push(serde_json::json!({"type": "SYMBOL", "name": "close"}));
            }
            let externals = ["open", "body", "close"]
                .map(|name| serde_json::json!({"type": "SYMBOL", "name": name}));
            let grammar = serde_json::json!({
                "name": "indent_probe",
                "rules": {"document": {"type": "SEQ", "members": members}},
                "externals": externals,
                "extras": []
            });
            let pair = Arc::new(support::compile_pair(
                &grammar.to_string(),
                Some(scanner_json),
            ));
            let mut guard = map
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(guard.entry(key).or_insert(pair))
        };
        support::dump_pair(&pair, source)
    }
    fn marked_scanner(indent: &str, extra: &str) -> String {
        format!(
            r#"{{"version":1,"heredocs":[{{"prefixes":["<<"],"indent":"{indent}","skip_break":true{extra}}}],"tokens":[{{"external":"open","primitive":"heredoc","phase":"open"}},{{"external":"body","primitive":"heredoc","phase":"whole"}},{{"external":"close","primitive":"heredoc","phase":"close"}}]}}"#
        )
    }
    fn indent_scanner(prefix: &str, indent: &str, modifiers: &str, owns: bool) -> String {
        format!(
            r#"{{"version":1,"heredocs":[{{"prefixes":["{prefix}"],"indent":"{indent}","modifiers":"{modifiers}","skip_break":true,"end_owns_indent":{owns}}}],"tokens":[{{"external":"open","primitive":"heredoc","phase":"open"}},{{"external":"body","primitive":"heredoc","phase":"whole"}},{{"external":"close","primitive":"heredoc","phase":"close"}}]}}"#
        )
    }

    let wide = indent_scanner("<<", "posix_space_no_lf", "", false);
    let old = indent_scanner("<<", "space", "", false);
    let vt = b"<<E\n\x0bE";
    let ff = b"<<E\n\x0cE";
    let wide_vt = probe(&wide, false, vt);
    assert_eq!(first_span(&wide_vt, "body"), Some((5, 5)));
    assert_eq!(first_span(&wide_vt, "close"), Some((5, 6)));
    assert_eq!(first_span(&probe(&wide, false, ff), "close"), Some((5, 6)));
    assert_eq!(first_span(&probe(&old, false, vt), "close"), None);

    let space = b"<<E\n E";
    assert_eq!(
        first_span(&probe(&wide, false, space), "close"),
        Some((5, 6))
    );
    assert_eq!(
        first_span(&probe(&old, false, space), "close"),
        Some((5, 6))
    );

    let owned = indent_scanner("<<", "posix_space_no_lf", "", true);
    let owned_old = indent_scanner("<<", "space", "", true);
    let cr = b"<<E\n\rE";
    assert_eq!(first_span(&probe(&owned, false, cr), "close"), Some((4, 6)));
    assert_eq!(first_span(&probe(&owned_old, false, cr), "close"), None);

    let crlf = b"<<E\r\nE";
    assert_eq!(
        first_span(&probe(&wide, false, crlf), "close"),
        Some((5, 6))
    );

    let tabs = indent_scanner("<<", "tabs", "", false);
    assert_eq!(
        first_span(&probe(&tabs, false, b"<<E\n x\nE"), "body"),
        Some((5, 7))
    );

    let forward = indent_scanner("<<", "none", "~3", false);
    assert_eq!(
        first_span(&probe(&forward, false, b"<<~E\n\x0bE"), "close"),
        Some((6, 7))
    );
    let backward = indent_scanner("", "none", "-3", false);
    assert_eq!(
        first_span(&probe(&backward, true, b"<<-E\n\x0bE"), "close"),
        Some((6, 7))
    );

    // `<<E\n\r$x\nE`: lone CR is indent, so `$` is body text (5..8). VT and FF
    // match. A column-zero `$` is not an empty whole-body span; the real bash
    // rows and the pinned CRLF expansion dump carry that split.
    let stops = r#","stops":["$"],"literal_indent_stops":true"#;
    let wide_stop = marked_scanner("posix_space_no_lf", stops);
    let cr_dollar = b"<<E\n\r$x\nE";
    let vt_dollar = b"<<E\n\x0b$x\nE";
    let ff_dollar = b"<<E\n\x0c$x\nE";
    for source in [cr_dollar, vt_dollar, ff_dollar] {
        let output = probe(&wide_stop, false, source);
        assert_eq!(first_span(&output, "body"), Some((5, 8)), "{source:?}");
        assert_eq!(first_span(&output, "close"), Some((8, 9)), "{source:?}");
    }

    // `<<E\nxx\n\vE`: terminator-line VT/FF/CR trim with the break (body 4..6).
    // Content-line VT stays (4..7). CRLF's CR is the break, not content.
    // Policy 2 still trims a terminator space and does not close on VT.
    let trim = r#","trim_break":true"#;
    let wide_trim = marked_scanner("posix_space_no_lf", trim);
    let old_trim = marked_scanner("space", trim);
    for source in [
        b"<<E\nxx\n\x0bE".as_slice(),
        b"<<E\nxx\n\x0cE".as_slice(),
        b"<<E\nxx\n\rE".as_slice(),
        b"<<E\nxx\n E".as_slice(),
    ] {
        let output = probe(&wide_trim, false, source);
        assert_eq!(first_span(&output, "body"), Some((4, 6)), "{source:?}");
        assert_eq!(first_span(&output, "close"), Some((8, 9)), "{source:?}");
    }
    assert_eq!(
        first_span(&probe(&old_trim, false, b"<<E\nxx\n E"), "body"),
        Some((4, 6))
    );
    assert_eq!(
        first_span(&probe(&wide_trim, false, b"<<E\nxx\x0b\nE"), "body"),
        Some((4, 7))
    );
    assert_eq!(
        first_span(&probe(&wide_trim, false, b"<<E\nxx\r\nE"), "body"),
        Some((4, 6))
    );
    assert_eq!(
        first_span(&probe(&old_trim, false, b"<<E\nxx\n\x0bE"), "body"),
        None
    );
}

fn resume_heredoc_break(skip_break: bool, source: &[u8]) -> String {
    use std::sync::OnceLock;
    static TRUE_PAIR: OnceLock<(Language, Language)> = OnceLock::new();
    static FALSE_PAIR: OnceLock<(Language, Language)> = OnceLock::new();
    let slot = if skip_break { &TRUE_PAIR } else { &FALSE_PAIR };
    let pair = slot.get_or_init(|| {
        let externals: Vec<_> = ["open", "text", "close"]
            .into_iter()
            .map(|name| serde_json::json!({"type": "SYMBOL", "name": name}))
            .collect();
        let grammar = serde_json::json!({
            "name": "resume_break",
            "rules": {
                "document": {"type": "SEQ", "members": [
                    {"type": "SYMBOL", "name": "open"},
                    {"type": "REPEAT", "content": {"type": "CHOICE", "members": [
                        {"type": "SYMBOL", "name": "text"},
                        {"type": "SYMBOL", "name": "mark"}
                    ]}},
                    {"type": "SYMBOL", "name": "close"}
                ]},
                "mark": {"type": "SEQ", "members": [
                    {"type": "STRING", "value": "$"},
                    {"type": "PATTERN", "value": "[A-Za-z]+"}
                ]}
            },
            "externals": externals,
            "extras": []
        });
        let scanner_json = format!(
            r#"{{"version":1,"heredocs":[{{"prefixes":["<<"],"skip_break":{skip_break},"stops":["$"]}}],"tokens":[{{"external":"open","primitive":"heredoc","phase":"open"}},{{"external":"text","primitive":"heredoc","phase":"content"}},{{"external":"close","primitive":"heredoc","phase":"close"}}]}}"#
        );
        support::compile_pair(&grammar.to_string(), Some(&scanner_json))
    });
    support::dump_pair(pair, source)
}

#[test]
fn resumed_heredoc_content_owns_crlf_and_still_skips_lf() {
    // Retained ta-oracle dump `bash-crlf-dollar` (`7e67008c…6cb928`): after
    // `$x`, content is the CRLF 11..13, not the empty token at the terminator
    // that both runtimes published. LF still skips (`$(c)\nE` is 13..13).
    // Nonempty LF content and an unopened CRLF body stay on their retained
    // spans. Mutant: skipping every resumed break, or skipping the opening
    // CRLF of an inactive body.
    assert_eq!(
        dump("bash", b"cat <<E\r\n$x\r\nE\r\n"),
        "TSDUMP/2\n\
         0\tprogram\t0\t16\t0\t0\t3\t0\t-\tn\t-\t-\t-\t-\t1\n\
         0.0\tredirected_statement\t0\t14\t0\t0\t2\t1\t-\tn\t-\t-\t-\t-\t2\n\
         0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
         0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
         0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1\theredoc_redirect\t4\t14\t0\t4\t2\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
         0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
         0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.2\theredoc_body\t9\t13\t1\t0\t2\t0\t-\tn\t-\t-\t-\t-\t2\n\
         0.0.1.2.0\tsimple_expansion\t9\t11\t1\t0\t1\t2\t-\tn\t-\t-\t-\t-\t2\n\
         0.0.1.2.0.0\t$\t9\t10\t1\t0\t1\t1\t-\ta\t-\t-\t-\t-\t0\n\
         0.0.1.2.0.1\tvariable_name\t10\t11\t1\t1\t1\t2\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.2.1\theredoc_content\t11\t13\t1\t2\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.3\theredoc_end\t13\t14\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n"
    );
    assert_eq!(
        spans(&dump("bash", b"cat <<E\n$(c)\nE\n"), "heredoc_content"),
        vec![(13, 13)]
    );
    assert_eq!(
        spans(&dump("bash", b"cat <<E\n${v} y\nE\n"), "heredoc_content"),
        vec![(12, 15)]
    );
    assert_eq!(
        spans(&dump("bash", b"cat <<E\r\nE\r\n"), "heredoc_body"),
        vec![(9, 9)]
    );

    // Same policy, no shell grammar. Opening CRLF stays skipped; a resumed
    // CRLF is content; a resumed LF is not. `skip_break: false` owns the
    // opening CRLF in the first text token.
    assert_eq!(
        spans(&resume_heredoc_break(true, b"<<A\r\nZ$x\r\nA"), "text"),
        vec![(5, 6), (8, 10)]
    );
    assert_eq!(
        spans(
            &resume_heredoc_break(true, b"<<A\r\nZ$x\r\nfoo\r\nA"),
            "text"
        ),
        vec![(5, 6), (8, 15)]
    );
    assert_eq!(
        spans(&resume_heredoc_break(true, b"<<A\nZ$x\nfoo\nA"), "text"),
        vec![(4, 5), (8, 12)]
    );
    assert_eq!(
        spans(&resume_heredoc_break(false, b"<<A\r\nZ$x\r\nA"), "text"),
        vec![(3, 6), (8, 10)]
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn completed_heredoc_line_at_eof_keeps_its_body_and_missing_end() {
    // Frozen `bash-so`: `cat <<E\n\x0eE\n`. The `E` is not a terminator
    // because SO leads the line. The atomic whole body owns 8..11 and the
    // absent end is MISSING at 11, not a generic ERROR over the redirect.
    // Content and plain keep the original EOF refusal. A real label at EOF,
    // with or without a final LF, still closes. Mid-line EOF stays refused.
    // Ruby's explicit eof row is the opposite and stays a real zero-width
    // end (`unterminated_heredoc`).
    assert_eq!(
        dump("bash", b"cat <<E\n\x0eE\n"),
        "TSDUMP/2\n\
         0\tprogram\t0\t11\t0\t0\t2\t0\t-\tn\t-\t-\t-\t+\t1\n\
         0.0\tredirected_statement\t0\t11\t0\t0\t2\t0\t-\tn\t-\t-\t-\t+\t2\n\
         0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
         0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
         0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1\theredoc_redirect\t4\t11\t0\t4\t2\t0\tredirect\tn\t-\t-\t-\t+\t4\n\
         0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
         0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.2\theredoc_body\t8\t11\t1\t0\t2\t0\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.3\theredoc_end\t11\t11\t2\t0\t2\t0\t-\tn\t-\t+\t-\t+\t0\n"
    );
    assert_eq!(
        dump("bash", b"cat <<E\nE\n"),
        "TSDUMP/2\n\
         0\tprogram\t0\t10\t0\t0\t2\t0\t-\tn\t-\t-\t-\t-\t1\n\
         0.0\tredirected_statement\t0\t9\t0\t0\t1\t1\t-\tn\t-\t-\t-\t-\t2\n\
         0.0.0\tcommand\t0\t3\t0\t0\t0\t3\tbody\tn\t-\t-\t-\t-\t1\n\
         0.0.0.0\tcommand_name\t0\t3\t0\t0\t0\t3\tname\tn\t-\t-\t-\t-\t1\n\
         0.0.0.0.0\tword\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1\theredoc_redirect\t4\t9\t0\t4\t1\t1\tredirect\tn\t-\t-\t-\t-\t4\n\
         0.0.1.0\t<<\t4\t6\t0\t4\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
         0.0.1.1\theredoc_start\t6\t7\t0\t6\t0\t7\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.2\theredoc_body\t8\t8\t1\t0\t1\t0\t-\tn\t-\t-\t-\t-\t0\n\
         0.0.1.3\theredoc_end\t8\t9\t1\t0\t1\t1\t-\tn\t-\t-\t-\t-\t0\n"
    );
    let (grammar, _, config) = scanner("bash");
    let mut state = ScanState::default();
    let open = valid(&grammar, &["heredoc_start", "simple_heredoc_body"]);
    scan(&config, &mut state, &open, b"cat <<E\nE", 6).expect("label");
    let body = valid(&grammar, &["simple_heredoc_body"]);
    let owned = scan(&config, &mut state, &body, b"cat <<E\nE", 8).expect("label at eof");
    assert_eq!((owned.start, owned.end), (8, 8));
    let end = valid(&grammar, &["heredoc_end"]);
    let closed = scan(&config, &mut state, &end, b"cat <<E\nE", 8).expect("close at eof");
    assert_eq!((closed.start, closed.end), (8, 9));
    let mut unfinished = ScanState::default();
    scan(&config, &mut unfinished, &open, b"cat <<E\nhello\n", 6).expect("label");
    let published =
        scan(&config, &mut unfinished, &body, b"cat <<E\nhello\n", 8).expect("completed line");
    assert_eq!((published.start, published.end), (8, 14));
    let mut mid_line = ScanState::default();
    scan(&config, &mut mid_line, &open, b"cat <<E\nno end here", 6).expect("label");
    assert!(
        scan(&config, &mut mid_line, &body, b"cat <<E\nno end here", 8,).is_none(),
        "mid-line eof is not a body"
    );
    let end_row = |source: &[u8]| -> (u32, u32, bool) {
        let output = dump("bash", source);
        assert!(
            !output
                .lines()
                .any(|line| line.split('\t').nth(1) == Some("ERROR"))
        );
        *kind_spans(&output, "heredoc_end")
            .first()
            .expect("heredoc_end")
    };
    assert_eq!(end_row(b"cat <<E\nhello\n"), (14, 14, true));
    assert_eq!(end_row(b"cat <<E\nE"), (8, 9, false));
    let mut streaming = ScanState::default();
    let content_open = valid(&grammar, &["heredoc_start", "heredoc_content"]);
    scan(
        &config,
        &mut streaming,
        &content_open,
        b"cat <<E\nhello\n",
        6,
    )
    .expect("label");
    assert!(
        scan(
            &config,
            &mut streaming,
            &valid(&grammar, &["heredoc_content"]),
            b"cat <<E\nhello\n",
            8,
        )
        .is_none(),
        "content does not own a completed line at eof"
    );
    // Same spec, no shell names. Whole publishes the completed line; content
    // and plain keep the original EOF refusal.
    let contract_config = support::named(
        r#"{"version":1,"heredocs":[{"prefixes":["<<"],"end_eof":true}],"tokens":[{"external":"open","primitive":"heredoc","phase":"open"},{"external":"body","primitive":"heredoc","phase":"whole"},{"external":"text","primitive":"heredoc","phase":"content"},{"external":"raw","primitive":"heredoc","phase":"plain"}]}"#,
        &["open", "body", "text", "raw"],
    );
    let source = b"<<A\nZ\n";
    let mut opened = ScanState::default();
    scan(
        &contract_config,
        &mut opened,
        &[true, false, false, false],
        source,
        0,
    )
    .expect("open");
    let whole = scan(
        &contract_config,
        &mut opened.clone(),
        &[false, true, false, false],
        source,
        3,
    )
    .expect("whole line");
    assert_eq!((whole.start, whole.end), (3, 6));
    assert!(
        scan(
            &contract_config,
            &mut opened.clone(),
            &[false, false, true, false],
            source,
            3,
        )
        .is_none()
    );
    assert!(
        scan(
            &contract_config,
            &mut opened,
            &[false, false, false, true],
            source,
            3,
        )
        .is_none()
    );
}

fn tail_run_heredoc_scanner(content_at_eof: bool) -> String {
    format!(
        r#"{{"version":1,"heredocs":[{{"prefixes":["<<"],"end_eof":true,"content_at_eof":{content_at_eof}}}],"tokens":[{{"external":"open","primitive":"heredoc","phase":"open"}},{{"external":"text","primitive":"heredoc","phase":"content"}},{{"external":"close","primitive":"heredoc","phase":"close"}},{{"external":"raw","primitive":"heredoc","phase":"plain"}},{{"external":"lead","primitive":"heredoc","phase":"begin"}},{{"external":"body","primitive":"heredoc","phase":"whole"}}]}}"#
    )
}

fn tail_run_grammar() -> serde_json::Value {
    let externals: Vec<_> = ["open", "text", "close", "raw", "lead", "body"]
        .into_iter()
        .map(|name| serde_json::json!({"type": "SYMBOL", "name": name}))
        .collect();
    serde_json::json!({
        "name": "tail_run",
        "rules": {"document": {"type": "SEQ", "members": [
            {"type": "SYMBOL", "name": "open"},
            {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "text"}},
            {"type": "SYMBOL", "name": "close"}
        ]}},
        "externals": externals,
        "extras": []
    })
}

fn parse_tail_run(content_at_eof: bool, source: &[u8]) -> String {
    use std::sync::OnceLock;
    static TRUE_PAIR: OnceLock<(Language, Language)> = OnceLock::new();
    static FALSE_PAIR: OnceLock<(Language, Language)> = OnceLock::new();
    let slot = if content_at_eof {
        &TRUE_PAIR
    } else {
        &FALSE_PAIR
    };
    let pair = slot.get_or_init(|| {
        support::compile_pair(
            &tail_run_grammar().to_string(),
            Some(&tail_run_heredoc_scanner(content_at_eof)),
        )
    });
    support::dump_pair(pair, source)
}

#[test]
fn content_at_eof_owns_a_nonterminated_tail_only_when_enabled() {
    // Independently authored. No language name and no token visibility. A
    // nonempty content row that reaches EOF without a terminator owns that
    // tail, with or without a final LF, only when `content_at_eof` is set.
    // Omitted, the row refuses. A matching label at EOF still closes through
    // `end_eof`. Begin and plain do not gain the publication; whole keeps its
    // own LF-only exception.
    let with_lf = parse_tail_run(true, b"<<Q\nZ\n");
    assert_eq!(kind_spans(&with_lf, "text"), vec![(3, 6, false)]);
    assert_eq!(kind_spans(&with_lf, "close"), vec![(6, 6, true)]);
    let no_lf = parse_tail_run(true, b"<<Q\nZ");
    assert_eq!(kind_spans(&no_lf, "text"), vec![(3, 5, false)]);
    assert_eq!(kind_spans(&no_lf, "close"), vec![(5, 5, true)]);
    let omitted = parse_tail_run(false, b"<<Q\nZ\n");
    assert!(
        !kind_spans(&omitted, "text").contains(&(3, 6, false)),
        "omitted policy must not publish the tail"
    );
    let closed = parse_tail_run(true, b"<<Q\nQ");
    assert_eq!(kind_spans(&closed, "close"), vec![(4, 5, false)]);
    let enabled_config = support::named(
        &tail_run_heredoc_scanner(true),
        &["open", "text", "close", "raw", "lead", "body"],
    );
    let source = b"<<Q\nZ\n";
    let mut state = ScanState::default();
    scan(
        &enabled_config,
        &mut state,
        &[true, false, false, false, false, false],
        source,
        0,
    )
    .expect("open");
    assert!(
        scan(
            &enabled_config,
            &mut state.clone(),
            &[false, false, false, true, false, false],
            source,
            3,
        )
        .is_none(),
        "plain does not gain the eof publication"
    );
    let begun = scan(
        &enabled_config,
        &mut state.clone(),
        &[false, false, false, false, true, false],
        source,
        3,
    )
    .expect("begin");
    assert_eq!((begun.start, begun.end), (3, 3));
    assert!(
        scan(
            &enabled_config,
            &mut state.clone(),
            &[false, false, false, false, false, true],
            b"<<Q\nZ",
            3,
        )
        .is_none(),
        "whole still refuses a mid-line eof"
    );
    let legacy_config = support::named(
        r#"{"version":1,"heredocs":[{"prefixes":["<<"],"end_eof":true}],"tokens":[{"external":"open","primitive":"heredoc","phase":"open"},{"external":"text","primitive":"heredoc","phase":"content"}]}"#,
        &["open", "text"],
    );
    let mut legacy_state = ScanState::default();
    scan(&legacy_config, &mut legacy_state, &[true, false], source, 0).expect("open");
    assert!(
        scan(&legacy_config, &mut legacy_state, &[false, true], source, 3).is_none(),
        "a scanner that omits the key keeps the refusal"
    );
}
