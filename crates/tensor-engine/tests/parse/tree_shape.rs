use super::{Grammar, cached_language, compile_grammar_json, compile_pair};
use tensor_engine::control::Invocation;
use tensor_engine::dump::dump2;
use tensor_engine::parse::{parse, parse_with_control};

pub(super) fn assert_dump(grammar_json: &str, source: &[u8], expected: &str) {
    let (compiled, loaded) = compile_pair(grammar_json, None);
    let tree = parse(&compiled, source);
    assert_eq!(dump2(&tree), expected);
    let invocation = Invocation::unlimited();
    assert_eq!(dump2(&parse_with_control(&loaded, source, &[], None, &invocation).unwrap()), expected);
    assert!(tree.root().parent().is_none());
    for index in 0..tree.root().child_count() {
        let child = tree.root().child(index).expect("frozen child");
        assert_eq!(
            child.parent().map(|parent| parent.index()),
            Some(tree.root().index())
        );
    }
}

#[test]
fn hidden_fields_override_inheritance_and_include_anonymous_children() {
    // Mutants: expose _hidden; inherit only onto named children; overwrite
    // inner with items; assign the hidden child's field to comment extras.
    const G: &str = r##"{
      "name":"e4_shape",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"FIELD","name":"items","content":{"type":"SYMBOL","name":"_hidden"}},{"type":"ALIAS","value":"renamed","named":true,"content":{"type":"SYMBOL","name":"atom"}}]},
        "_hidden":{"type":"SEQ","members":[{"type":"FIELD","name":"inner","content":{"type":"SYMBOL","name":"atom"}},{"type":"STRING","value":","},{"type":"SYMBOL","name":"atom"}]},
        "atom":{"type":"PATTERN","value":"[a-z]+"},
        "comment":{"type":"PATTERN","value":"#[^\\n]*"}
      },
      "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"comment"}]
    }"##;
    assert_dump(
        G,
        b"  #lead\n a,#gap\nb c #tail\n  ",
        "TSDUMP/2\n\
0\troot\t2\t28\t0\t2\t3\t2\t-\tn\t-\t-\t-\t-\t7\n\
0.0\tcomment\t2\t7\t0\t2\t0\t7\t-\tn\t+\t-\t-\t-\t0\n\
0.1\tatom\t9\t10\t1\t1\t1\t2\tinner\tn\t-\t-\t-\t-\t0\n\
0.2\t,\t10\t11\t1\t2\t1\t3\titems\ta\t-\t-\t-\t-\t0\n\
0.3\tcomment\t11\t15\t1\t3\t1\t7\t-\tn\t+\t-\t-\t-\t0\n\
0.4\tatom\t16\t17\t2\t0\t2\t1\titems\tn\t-\t-\t-\t-\t0\n\
0.5\trenamed\t18\t19\t2\t2\t2\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.6\tcomment\t20\t25\t2\t4\t2\t9\t-\tn\t+\t-\t-\t-\t0\n",
    );
}

fn check_syntax(grammar: &str, cases: &[(&str, &str)]) {
    let (compiled, loaded) = compile_pair(grammar, None);
    super::assert_pair_dumps(&compiled, &loaded, cases);
    for language in [&compiled, &loaded] {
        for &(input, _) in cases {
            let source = input.as_bytes();
            let expected = dump2(&parse(language, source));
            super::recovery_gates::assert_fuel_edges(language, source, &expected);
        }
    }
}

#[test]
fn an_inlined_choice_keeps_the_callers_field() {
    let grammar = r#"{
        "name":"probe",
        "rules":{
            "root":{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"FIELD","content":{"type":"SYMBOL","name":"_mark"},"name":"outer"},{"type":"STRING","value":")"}]},
            "_mark":{"type":"CHOICE","members":[{"type":"FIELD","content":{"type":"SYMBOL","name":"id"},"name":"inner"},{"type":"STRING","value":"y"}]},
            "id":{"type":"STRING","value":"x"}
        },
        "inline":["_mark"], "extras":[]
    }"#;
    check_syntax(grammar, &[("(x)", "0050e9ea183b48f85f502d2ad42d9d5a707c5f8c711498699d5851ca8f3b2003")]);
}

#[test]
fn inline_rule_ends_before_an_empty_caller_suffix() {
    let choices = [
        ("PREC_LEFT", [
            ("i;", "fd8e0b5759570dfee2302808c02ddcd10860dcb6b707e5fbdd1bc0b7d275539b"),
            ("i;x;", "10a00e5f2d7cb221317dc772e8d9af5296a4861fe0b6e17d2de3ee57773e1435"),
            ("i?;", "6c0cf1413aaf2fc52d5046be5867c5e30743518cf1d1fb09a54d043eb59daabc"),
        ]),
        ("PREC_RIGHT", [
            ("i;", "7c4b76082f382ed1a7fa4bd679d4bce5c78c97e4418b7f77f4d7da543330f7b3"),
            ("i;x;", "7742e86158f4a67d2b432b1f6d1b6ac28c3792633fd462a2e2d6b44e9b066575"),
            ("i?;", "6c0cf1413aaf2fc52d5046be5867c5e30743518cf1d1fb09a54d043eb59daabc"),
        ]),
    ];
    for (assoc, cases) in choices {
        let mut grammar = serde_json::json!({
            "name":"probe",
            "rules":{
                "root":{"type":"SEQ","members":[
                    {"type":"REPEAT1","content":{"type":"SEQ","members":[
                        {"type":"SYMBOL","name":"_head"},
                        {"type":"CHOICE","members":[{"type":"STRING","value":"?"},{"type":"BLANK"}]}
                    ]}},
                    {"type":"STRING","value":";"}
                ]},
                "_head":{"type":assoc,"value":0,"content":{"type":"CHOICE","members":[
                    {"type":"SYMBOL","name":"id"},{"type":"SYMBOL","name":"path"}
                ]}},
                "path":{"type":"SEQ","members":[
                    {"type":"SYMBOL","name":"id"},{"type":"STRING","value":";"},{"type":"STRING","value":"x"}
                ]},
                "id":{"type":"STRING","value":"i"}
            },
            "inline":["_head"], "extras":[]
        });
        check_syntax(&grammar.to_string(), &cases);
        let mut annotated = grammar.clone();
        let caller = &mut annotated["rules"]["root"]["members"][0]["content"]["members"][0];
        *caller = serde_json::json!({"type":"PREC_RIGHT", "value":0, "content":caller});
        check_syntax(&annotated.to_string(), &cases);
        let head = grammar["rules"].as_object_mut().unwrap().shift_remove("_head").unwrap();
        grammar["inline"] = serde_json::json!([]);
        grammar["rules"]["root"]["members"][0]["content"]["members"][0] = head;
        let Err(error) = compile_grammar_json(&grammar.to_string(), None) else {
            panic!("direct syntax must not retain a closed {assoc} scope");
        };
        assert_eq!(error.stage, "lr");
        assert!(error.detail.contains("undeclared conflict"));
    }
}

#[test]
fn only_annotations_outside_a_token_own_syntax() {
    let grammar = r#"{
      "name":"probe",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"FIELD","name":"part","content":{"type":"ALIAS","named":true,"value":"outside","content":{"type":"SYMBOL","name":"piece"}}},{"type":"STRING","value":"]"}]},
        "piece":{"type":"TOKEN","content":{"type":"SEQ","members":[
          {"type":"FIELD","name":"hidden","content":{"type":"ALIAS","named":false,"value":"first","content":{"type":"IMMEDIATE_TOKEN","content":{"type":"PATTERN","value":"[a-z]+"}}}},
          {"type":"PREC_DYNAMIC","value":3,"content":{"type":"STRING","value":":"}},
          {"type":"REPEAT1","content":{"type":"CHOICE","members":[{"type":"ALIAS","named":true,"value":"inside","content":{"type":"TOKEN","content":{"type":"PREC","value":2,"content":{"type":"PATTERN","value":"[0-9]+"}}}},{"type":"STRING","value":"_"}]}}
        ]}}
      },
      "extras":[{"type":"PATTERN","value":"[ ]+"}]
    }"#;
    let cases = [
        ("[ ab:34_]", "790709247077a31eff461257da2d4dc4a61672a058afa908e9b5fb307e681812"),
        ("[ab:9", "5bef221dc29351e2e259024bb75ac6c005fe02009e999c6685da92fe231f27e6"),
        ("[ab :1]", "bcb3e7eef69d2165112c6bed0c1625c783ac4b3e8681359dd16f559d2854d6a5"),
    ];
    check_syntax(grammar, &cases);
}

#[test]
fn alias_makes_hidden_rule_visible_and_can_make_named_token_anonymous() {
    // Mutants: splice an aliased hidden rule; retain atom's kind/named flag;
    // propagate the visible bundle's group field into its children.
    const G: &str = r#"{
      "name":"e4_alias",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"FIELD","name":"group","content":{"type":"ALIAS","value":"bundle","named":true,"content":{"type":"SYMBOL","name":"_hidden"}}},{"type":"ALIAS","value":"word","named":false,"content":{"type":"SYMBOL","name":"atom"}}]},
        "_hidden":{"type":"SEQ","members":[{"type":"SYMBOL","name":"atom"},{"type":"STRING","value":","},{"type":"SYMBOL","name":"atom"}]},
        "atom":{"type":"PATTERN","value":"[a-z]+"}
      },
      "extras":[{"type":"PATTERN","value":"\\s"}]
    }"#;
    assert_dump(
        G,
        b"a,b c",
        "TSDUMP/2\n\
0\troot\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t2\n\
0.0\tbundle\t0\t3\t0\t0\t0\t3\tgroup\tn\t-\t-\t-\t-\t3\n\
0.0.0\tatom\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t,\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tatom\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tword\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
    );
}

#[test]
fn aliased_repeat_string_content_runs_through_newline() {
    // R's quotes and REPEAT1 content NT are named aliases; Lua's inner pattern
    // is IMMEDIATE. Content must still run through the next line so EOF can
    // insert the missing close. Mutant: wrap at string_open and drop the rest.
    const G: &str = r#"{
      "name":"e4_rstr",
      "extras":[{"type":"PATTERN","value":"\\s"}],
      "word":"identifier",
      "rules":{
        "source":{"type":"SEQ","members":[
          {"type":"SYMBOL","name":"identifier"},
          {"type":"STRING","value":"<-"},
          {"type":"SYMBOL","name":"str"}
        ]},
        "identifier":{"type":"PATTERN","value":"[a-z]+"},
        "str":{"type":"CHOICE","members":[
          {"type":"SEQ","members":[
            {"type":"ALIAS","named":true,"value":"string_open","content":{"type":"STRING","value":"\""}},
            {"type":"CHOICE","members":[{"type":"ALIAS","named":true,"value":"string_content","content":{"type":"SYMBOL","name":"_content"}},{"type":"BLANK"}]},
            {"type":"ALIAS","named":true,"value":"string_close","content":{"type":"STRING","value":"\""}}
          ]},
          {"type":"SEQ","members":[
            {"type":"ALIAS","named":true,"value":"string_open","content":{"type":"STRING","value":"'"}},
            {"type":"CHOICE","members":[{"type":"ALIAS","named":true,"value":"string_content","content":{"type":"SYMBOL","name":"_sq"}}]},
            {"type":"ALIAS","named":true,"value":"string_close","content":{"type":"STRING","value":"'"}}
          ]}
        ]},
        "_sq":{"type":"REPEAT1","content":{"type":"PATTERN","value":"[^'\\\\]+"}},
        "_content":{"type":"REPEAT1","content":{"type":"CHOICE","members":[{"type":"PATTERN","value":"[^\"\\\\]+"},{"type":"SYMBOL","name":"escape_sequence"}]}},
        "escape_sequence":{"type":"IMMEDIATE_TOKEN","content":{"type":"SEQ","members":[{"type":"STRING","value":"\\"},{"type":"PATTERN","value":"."}]}}
      }
    }"#;
    let language = compile_grammar_json(G, None).expect("grammar");
    let terminated = dump2(&parse(&language, b"title <- \"b\""));
    assert!(
        terminated.contains("string_content"),
        "terminated {terminated}"
    );
    let multiline = dump2(&parse(&language, b"title <- \"work\nspace\""));
    assert!(
        multiline.contains("string_content"),
        "multiline {multiline}"
    );
    let eof = dump2(&parse(&language, b"title <- \"workspace"));
    assert!(
        eof.contains("string_content") && eof.contains("string_close"),
        "eof {eof}"
    );
    let got = dump2(&parse(&language, b"title <- \"workspace\nprint"));
    assert!(
        got.contains("string_content") && got.contains("string_close"),
        "unterminated {got}"
    );
}

#[test]
fn extras_at_boundaries_are_siblings_but_interleaved_extras_belong_inside() {
    // Mutants: absorb leading/trailing comments into pair/tail; drop extras;
    // include leading whitespace in root; trim final whitespace from root.
    const G: &str = r##"{
      "name":"e4_boundary",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"SYMBOL","name":"pair"},{"type":"SYMBOL","name":"tail"}]},
        "pair":{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"SYMBOL","name":"atom"},{"type":"STRING","value":")"}]},
        "tail":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"SYMBOL","name":"atom"}]},
        "atom":{"type":"PATTERN","value":"[a-z]+"},
        "comment":{"type":"PATTERN","value":"#[^\\n]*"}
      },
      "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"comment"}]
    }"##;
    assert_dump(
        G,
        b" #lead\n( #inside\nx #close\n) #between\n!y #tail\n  ",
        "TSDUMP/2\n\
0\troot\t1\t48\t0\t1\t5\t2\t-\tn\t-\t-\t-\t-\t5\n\
0.0\tcomment\t1\t6\t0\t1\t0\t6\t-\tn\t+\t-\t-\t-\t0\n\
0.1\tpair\t7\t27\t1\t0\t3\t1\t-\tn\t-\t-\t-\t-\t5\n\
0.1.0\t(\t7\t8\t1\t0\t1\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1.1\tcomment\t9\t16\t1\t2\t1\t9\t-\tn\t+\t-\t-\t-\t0\n\
0.1.2\tatom\t17\t18\t2\t0\t2\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.1.3\tcomment\t19\t25\t2\t2\t2\t8\t-\tn\t+\t-\t-\t-\t0\n\
0.1.4\t)\t26\t27\t3\t0\t3\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.2\tcomment\t28\t36\t3\t2\t3\t10\t-\tn\t+\t-\t-\t-\t0\n\
0.3\ttail\t37\t39\t4\t0\t4\t2\t-\tn\t-\t-\t-\t-\t2\n\
0.3.0\t!\t37\t38\t4\t0\t4\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.3.1\tatom\t38\t39\t4\t1\t4\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.4\tcomment\t40\t45\t4\t3\t4\t8\t-\tn\t+\t-\t-\t-\t0\n",
    );
}

#[test]
fn nonterminal_extra_entry_keeps_first_token_and_marks_only_its_root() {
    // Mutants: consume # on frame entry; leave the driver in the extra's state;
    // mark the extra's ordinary word/punctuation children as extra too.
    const G: &str = r##"{
      "name":"e4_extra",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]},
        "comment":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]},
        "word":{"type":"PATTERN","value":"[a-z]+"}
      },
      "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"comment"}]
    }"##;
    assert_dump(
        G,
        b" #lead; a #mid; b #tail; \n",
        "TSDUMP/2\n\
0\troot\t1\t26\t0\t1\t1\t0\t-\tn\t-\t-\t-\t-\t5\n\
0.0\tcomment\t1\t7\t0\t1\t0\t7\t-\tn\t+\t-\t-\t-\t3\n\
0.0.0\t#\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.1\tword\t2\t6\t0\t2\t0\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.0.2\t;\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n\
0.1\ta\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.2\tcomment\t10\t15\t0\t10\t0\t15\t-\tn\t+\t-\t-\t-\t3\n\
0.2.0\t#\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.2.1\tword\t11\t14\t0\t11\t0\t14\t-\tn\t-\t-\t-\t-\t0\n\
0.2.2\t;\t14\t15\t0\t14\t0\t15\t-\ta\t-\t-\t-\t-\t0\n\
0.3\tb\t16\t17\t0\t16\t0\t17\t-\ta\t-\t-\t-\t-\t0\n\
0.4\tcomment\t18\t24\t0\t18\t0\t24\t-\tn\t+\t-\t-\t-\t3\n\
0.4.0\t#\t18\t19\t0\t18\t0\t19\t-\ta\t-\t-\t-\t-\t0\n\
0.4.1\tword\t19\t23\t0\t19\t0\t23\t-\tn\t-\t-\t-\t-\t0\n\
0.4.2\t;\t23\t24\t0\t23\t0\t24\t-\ta\t-\t-\t-\t-\t0\n",
    );
    // Independent CLI 0.25.10 XML observations: extra-recovery-probe outside
    // the product. A rejected word is not a completed identifier. A closed
    // extra retains its children; an unclosed extra cannot mark its # extra.
    let recovery = r##"{
      "name":"e4_extra_recovery","word":"_word",
      "rules":{
        "root":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"identifier"},{"type":"STRING","value":":"},{"type":"SYMBOL","name":"identifier"},{"type":"STRING","value":"b"}]},
        "identifier":{"type":"SYMBOL","name":"_word"},
        "_word":{"type":"PATTERN","value":"[a-z]+"},
        "comment":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"SYMBOL","name":"_word"},{"type":"STRING","value":";"}]}
      },
      "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"comment"}]
    }"##;
    assert_dump(
        recovery,
        b"a cat dog b\n",
        "TSDUMP/2\n\
0\tERROR\t0\t12\t0\t0\t1\t0\t-\tn\t-\t-\t+\t+\t2\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tb\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_dump(
        recovery,
        b"a cat dog #closed; b\n",
        "TSDUMP/2\n\
0\tERROR\t0\t21\t0\t0\t1\t0\t-\tn\t-\t-\t+\t+\t3\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tcomment\t10\t18\t0\t10\t0\t18\t-\tn\t+\t-\t-\t-\t2\n\
0.1.0\t#\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.1.1\t;\t17\t18\t0\t17\t0\t18\t-\ta\t-\t-\t-\t-\t0\n\
0.2\tb\t19\t20\t0\t19\t0\t20\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_dump(
        recovery,
        b"a cat dog #first second; b\n",
        "TSDUMP/2\n\
0\tERROR\t0\t27\t0\t0\t1\t0\t-\tn\t-\t-\t+\t+\t3\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tcomment\t10\t24\t0\t10\t0\t24\t-\tn\t+\t-\t-\t+\t3\n\
0.1.0\t#\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.1.1\tERROR\t17\t23\t0\t17\t0\t23\t-\tn\t+\t-\t+\t+\t0\n\
0.1.2\t;\t23\t24\t0\t23\t0\t24\t-\ta\t-\t-\t-\t-\t0\n\
0.2\tb\t25\t26\t0\t25\t0\t26\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_dump(
        recovery,
        b"a cat dog #unterminated word\nb\n",
        "TSDUMP/2\n\
0\tERROR\t0\t31\t0\t0\t2\t0\t-\tn\t-\t-\t+\t+\t3\n\
0.0\ta\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n\
0.1\t#\t10\t11\t0\t10\t0\t11\t-\ta\t-\t-\t-\t-\t0\n\
0.2\tb\t29\t30\t1\t0\t1\t1\t-\ta\t-\t-\t-\t-\t0\n",
    );
}

#[test]
fn auxiliary_repeat_splices_and_empty_document_anchors_after_separators() {
    // Mutants: expose repeat helpers; copy/lose the left prefix; anchor the
    // empty root at byte0; count CR as a row or columns as characters.
    const G: &str = r#"{"name":"e4_empty","rules":{"root":{"type":"REPEAT","content":{"type":"SYMBOL","name":"atom"}},"atom":{"type":"PATTERN","value":"[a-zé]+"}},"extras":[{"type":"PATTERN","value":"\\s"}]}"#;
    assert_dump(
        G,
        b" \r\n\t ",
        "TSDUMP/2\n\
0\troot\t5\t5\t1\t2\t1\t2\t-\tn\t-\t-\t-\t-\t0\n",
    );
    assert_dump(
        G,
        b" a b c\n ",
        "TSDUMP/2\n\
0\troot\t1\t8\t0\t1\t1\t1\t-\tn\t-\t-\t-\t-\t3\n\
0.0\tatom\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tatom\t3\t4\t0\t3\t0\t4\t-\tn\t-\t-\t-\t-\t0\n\
0.2\tatom\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n",
    );
    assert_dump(
        G,
        b"\xc3\xa9 a\n ",
        "TSDUMP/2\n\
0\troot\t0\t6\t0\t0\t1\t1\t-\tn\t-\t-\t-\t-\t2\n\
0.0\tatom\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t0\n\
0.1\tatom\t3\t4\t0\t3\t0\t4\t-\tn\t-\t-\t-\t-\t0\n",
    );
}

#[test]
fn frozen_documentation_content_includes_its_physical_line_ending() {
    let language = cached_language(Grammar::Rust);
    assert_eq!(
        dump2(&parse(
            language,
            include_bytes!("../../../../corpora/engine-rust-v1/module_visibility.rs")
        )),
        include_str!("../../../../corpora/engine-rust-v1/module_visibility.ts2")
    );
}

#[test]
fn completed_reductions_preserve_the_next_compound_token() {
    let language = cached_language(Grammar::Cpp);
    let source = include_bytes!("../../../../corpora/engine-perf-v1/cpp/perf_40k.cpp");
    let tree = parse(language, source);
    // Frozen oracle: one anonymous '::' at this boundary, never two ':' leaves.
    let node = tree.root().descendant_for_byte_range(11974, 11976).unwrap();
    assert_eq!(
        (node.kind(), node.start_byte(), node.end_byte()),
        ("::", 11974, 11976)
    );
}

#[test]
fn no_matching_token_returns_a_finite_error_covering_the_input() {
    // Finite fallback only when no single insertion / accepting ancestor exists.
    // Mutants: silently accept a prefix, or retry an unknown byte forever.
    let language = compile_grammar_json(r#"{"name":"bad","rules":{"root":{"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"STRING","value":"b"}]}}}"#, None).expect("grammar");
    {
        let source = vec![b'?'; 4096];
        let tree = parse(&language, &source);
        assert!(tree.root().is_error());
        assert!(tree.root().has_error());
        assert_eq!(
            (tree.root().start_byte(), tree.root().end_byte()),
            (0, u32::try_from(source.len()).unwrap())
        );
    }
}

#[test]
fn hidden_single_token_rules_keep_literal_wrappers() {
    // Oracle: CLI 0.25.10 `generate --abi 14` and the 0.25.10 runtime. A hidden
    // rule that is one literal token (`token`, `token.immediate`, `token(prec)`
    // included) stays a wrapper around the visible anonymous token, also when
    // aliased; hidden pattern and `token(seq)` rules become hidden terminals.
    // Mutants: promote `_sep` or `_end`; publish `_p` or `_tq`; drop `semi`.
    const G: &str = r#"{
      "$schema":"https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json",
      "name":"hidden_tokens",
      "rules":{
        "source":{"type":"REPEAT","content":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"s1"},{"type":"SYMBOL","name":"s2"},{"type":"SYMBOL","name":"s3"},{"type":"SYMBOL","name":"s4"},{"type":"SYMBOL","name":"s5"},{"type":"SYMBOL","name":"s6"}]}},
        "s1":{"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"_sep"}]},
        "s2":{"type":"SEQ","members":[{"type":"SYMBOL","name":"num"},{"type":"STRING","value":"."},{"type":"SYMBOL","name":"num"},{"type":"SYMBOL","name":"_end"}]},
        "s3":{"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"_p"}]},
        "s4":{"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"ALIAS","content":{"type":"SYMBOL","name":"_comma"},"named":false,"value":"semi"},{"type":"ALIAS","content":{"type":"SYMBOL","name":"_comma"},"named":true,"value":"term"}]},
        "s5":{"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"_tk"},{"type":"SYMBOL","name":"_im"}]},
        "s6":{"type":"SEQ","members":[{"type":"SYMBOL","name":"num"},{"type":"SYMBOL","name":"_tq"},{"type":"SYMBOL","name":"_tp"}]},
        "word":{"type":"PATTERN","value":"[a-z]+"},
        "num":{"type":"PATTERN","value":"[0-9]+"},
        "_sep":{"type":"STRING","value":";"},
        "_end":{"type":"STRING","value":"."},
        "_p":{"type":"PATTERN","value":":+"},
        "_comma":{"type":"STRING","value":","},
        "_tk":{"type":"TOKEN","content":{"type":"STRING","value":"++"}},
        "_im":{"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":"!"}},
        "_tq":{"type":"TOKEN","content":{"type":"SEQ","members":[{"type":"STRING","value":"<"},{"type":"PATTERN","value":"[0-9]"}]}},
        "_tp":{"type":"TOKEN","content":{"type":"PREC","value":1,"content":{"type":"STRING","value":"%"}}}
      },
      "extras":[{"type":"PATTERN","value":"\\s"}],
      "reserved":{}
    }"#;
    assert_dump(
        G,
        b"a;;@,b ++!",
        "TSDUMP/2\n\
0\tsource\t0\t10\t0\t0\t0\t10\t-\tn\t-\t-\t-\t+\t4\n\
0.0\ts1\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t-\t2\n\
0.0.0\tword\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t;\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.1\tERROR\t2\t3\t0\t2\t0\t3\t-\tn\t+\t-\t+\t+\t1\n\
0.1.0\t;\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.2\ts4\t3\t5\t0\t3\t0\t5\t-\tn\t-\t-\t-\t+\t3\n\
0.2.0\t@\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n\
0.2.1\tsemi\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t1\n\
0.2.1.0\t,\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n\
0.2.2\tterm\t5\t5\t0\t5\t0\t5\t-\tn\t-\t-\t-\t+\t1\n\
0.2.2.0\t,\t5\t5\t0\t5\t0\t5\t-\ta\t-\t+\t-\t+\t0\n\
0.3\ts5\t5\t10\t0\t5\t0\t10\t-\tn\t-\t-\t-\t-\t3\n\
0.3.0\tword\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.3.1\t++\t7\t9\t0\t7\t0\t9\t-\ta\t-\t-\t-\t-\t0\n\
0.3.2\t!\t9\t10\t0\t9\t0\t10\t-\ta\t-\t-\t-\t-\t0\n",
    );
    assert_dump(
        G,
        b"1.2. b:: 3<4%",
        "TSDUMP/2\n\
0\tsource\t0\t13\t0\t0\t0\t13\t-\tn\t-\t-\t-\t-\t3\n\
0.0\ts2\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t-\t4\n\
0.0.0\tnum\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t-\t-\t0\n\
0.0.1\t.\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tnum\t2\t3\t0\t2\t0\t3\t-\tn\t-\t-\t-\t-\t0\n\
0.0.3\t.\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n\
0.1\ts3\t5\t8\t0\t5\t0\t8\t-\tn\t-\t-\t-\t-\t1\n\
0.1.0\tword\t5\t6\t0\t5\t0\t6\t-\tn\t-\t-\t-\t-\t0\n\
0.2\ts6\t9\t13\t0\t9\t0\t13\t-\tn\t-\t-\t-\t-\t2\n\
0.2.0\tnum\t9\t10\t0\t9\t0\t10\t-\tn\t-\t-\t-\t-\t0\n\
0.2.1\t%\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n",
    );
}

const HIDDEN_LITERAL_EXTRA: &str = r##"{"$schema":"https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json","name":"he","rules":{
  "source":{"type":"REPEAT","content":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"pair"}]}},
  "pair":{"type":"SEQ","members":[{"type":"SYMBOL","name":"num"},{"type":"STRING","value":"%"},{"type":"SYMBOL","name":"num"}]},
  "word":{"type":"PATTERN","value":"[a-z]+"},
  "num":{"type":"PATTERN","value":"[0-9]+"},
  "_cm":{"type":"STRING","value":"#"},
  "_dash":{"type":"PATTERN","value":"-+"},
  "_pc":{"type":"STRING","value":"%"}},
  "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"_cm"},{"type":"SYMBOL","name":"_dash"},{"type":"SYMBOL","name":"_pc"}],"reserved":{}}"##;

const HIDDEN_SEQ_EXTRA: &str = r##"{"$schema":"https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json","name":"hx","rules":{
  "source":{"type":"REPEAT","content":{"type":"SYMBOL","name":"word"}},
  "word":{"type":"PATTERN","value":"[a-z]+"},
  "_blk":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"SYMBOL","name":"word"}]},
  "note":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"SYMBOL","name":"word"}]},
  "_one":{"type":"STRING","value":"@"},
  "_two":{"type":"SEQ","members":[{"type":"STRING","value":"<"},{"type":"STRING","value":">"}]}},
  "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"_blk"},{"type":"SYMBOL","name":"note"},{"type":"SYMBOL","name":"_one"},{"type":"SYMBOL","name":"_two"}],"reserved":{}}"##;

const HIDDEN_FIELD_EXTRA: &str = r##"{"$schema":"https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json","name":"hf","rules":{
  "source":{"type":"REPEAT","content":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"word"},{"type":"SYMBOL","name":"item"}]}},
  "item":{"type":"SEQ","members":[{"type":"FIELD","name":"k","content":{"type":"SYMBOL","name":"word"}},{"type":"STRING","value":"="},{"type":"FIELD","name":"v","content":{"type":"SYMBOL","name":"num"}}]},
  "word":{"type":"PATTERN","value":"[a-z]+"},
  "num":{"type":"PATTERN","value":"[0-9]+"},
  "_blk":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"FIELD","name":"name","content":{"type":"SYMBOL","name":"word"}}]},
  "note":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"FIELD","name":"x","content":{"type":"SYMBOL","name":"word"}},{"type":"FIELD","name":"h","content":{"type":"SYMBOL","name":"_h"}}]},
  "_h":{"type":"SEQ","members":[{"type":"STRING","value":":"},{"type":"SYMBOL","name":"num"}]},
  "_rep":{"type":"SEQ","members":[{"type":"STRING","value":"$"},{"type":"REPEAT1","content":{"type":"FIELD","name":"r","content":{"type":"SYMBOL","name":"num"}}},{"type":"STRING","value":"$"}]},
  "_nest":{"type":"SEQ","members":[{"type":"STRING","value":"<"},{"type":"FIELD","name":"o","content":{"type":"SYMBOL","name":"_inner"}},{"type":"STRING","value":">"}]},
  "_inner":{"type":"SEQ","members":[{"type":"FIELD","name":"in","content":{"type":"SYMBOL","name":"word"}},{"type":"CHOICE","members":[{"type":"SYMBOL","name":"num"},{"type":"BLANK"}]}]}},
  "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"_blk"},{"type":"SYMBOL","name":"note"},{"type":"SYMBOL","name":"_rep"},{"type":"SYMBOL","name":"_nest"}],"reserved":{}}"##;

/// sha256 of the 0.25.10 runtime's TSDUMP/2 for each input.
const HIDDEN_EXTRA_ORACLE: [(&str, &[u8], &str); 18] = [
    (HIDDEN_LITERAL_EXTRA, b"a # b -- c", "df9040e12547e9bff60c836e1e222fabf30481327a43e0cff7b038f20b7a6356"),
    (HIDDEN_LITERAL_EXTRA, b"#a-b", "c50f0a1a21e61a4ba4ff2606578ea5b2efec63b5a5cb90a44474567ce963c12e"),
    (HIDDEN_LITERAL_EXTRA, b"1 % 2 %", "04adc76216d4af1aa15ceed4e85aae6585f0a70800eee519db37407664e5a3f6"),
    (HIDDEN_LITERAL_EXTRA, b"1 # % 2", "6d2e93410804c4858bbd84682562ce7684cbcbc41bb2ea4981688cf8f7a21fbe"),
    (HIDDEN_LITERAL_EXTRA, b"-#-", "f060eedbd0a4a2fb0da09a645dcdc07f097781540fe3eb0e3a4cb5ea0ccb9b6d"),
    (HIDDEN_SEQ_EXTRA, b"a #b c", "1c72f3a7d711ea11b2e4edaebfed5fdc0f63649a02ab6137334fb67ac2e4fa9e"),
    (HIDDEN_SEQ_EXTRA, b"a !b c", "0df27695788bfeaade3fc2bea9972976585ecc9d6d5c3148edb5141d07489eef"),
    (HIDDEN_SEQ_EXTRA, b"a @ c", "b4d3e641d6117db649ed316eb5b60d2638adf5f760e334cb3663b0f42e06bea5"),
    (HIDDEN_SEQ_EXTRA, b"#a !b @ <>", "f04d08c6f3989611ecbe8f6638a947829dd71219699e6025f8658e8ff20d983f"),
    (HIDDEN_FIELD_EXTRA, b"a #b = 1", "59d49a6fb3712b0aef641afeffa22d57472c2a5ea559ddede734b34aa39ad509"),
    (HIDDEN_FIELD_EXTRA, b"a = #b 1 !c:2", "3a09fc56a804a1c252e5c29fcb36e63d5071165ab141c9b059145f7e875eb052"),
    (HIDDEN_FIELD_EXTRA, b"$1 2$ a = 3", "90535ec446872eff1fd9629d032b2b810eb716a24562931eef6bdc750ffa98ce"),
    (HIDDEN_FIELD_EXTRA, b"a <b 2> = 1", "b3114653278b06c8a7246bc8e1628e1b011e4d634b74dbedb7f08854636bee1b"),
    (HIDDEN_FIELD_EXTRA, b"!c:1 a = 2", "a9e5e944d157e8544bee0b294ae89f30733eaf97140442492300970069a97427"),
    (HIDDEN_FIELD_EXTRA, b"a # = 1", "957bf930cd49673e1f3c0eee9ebe7e85214c884aff6a4ae2f2a5daa653c5b072"),
    (HIDDEN_FIELD_EXTRA, b"a <b = 1", "fbd0ae26df40d5355ecb1b0492b726bed3658c9695d82ef5b6e74b7246fa1a21"),
    (HIDDEN_FIELD_EXTRA, b"#b <c> $3$", "250c3239326c1266a3203ca7da44728180cc828fb2d58d59be5120ac6a057626"),
    (HIDDEN_FIELD_EXTRA, b"x = 1 $", "7dc4c662054f1a006affefaf8cb9f656f7d2d4bd90d21f5a8943a8279625da7f"),
];

fn assert_oracle_tree(language: &tensor_engine::Language, source: &[u8], sha: &str) {
    let expected = dump2(&parse(language, source));
    assert_eq!(crate::parse::sha256_hex(&expected), sha, "{}", String::from_utf8_lossy(source));
    let mut refused = false;
    for budget in [0, 1, 2, 5, 10, 25, 100, 1_000, 10_000] {
        match parse_with_control(language, source, &[], None, &Invocation::new(budget)) {
            Ok(tree) => assert_eq!(dump2(&tree), expected),
            Err(refusal) => {
                assert_eq!(refusal.kind, tensor_engine::control::RefusalKind::Fuel);
                refused = true;
            }
        }
    }
    assert!(refused);
    let at = |end: usize| u32::try_from(end).unwrap();
    for k in 0..source.len() {
        let mut shorter = source.to_vec();
        shorter.remove(k);
        for (before, after, grow) in [(&shorter[..], source, true), (source, &shorter[..], false)] {
            let mut old = parse(language, before);
            let (old_end, new_end) = if grow { (k, k + 1) } else { (k + 1, k) };
            old.edit(&tensor_engine::tree::InputEdit {
                start_byte: at(k),
                old_end_byte: at(old_end),
                new_end_byte: at(new_end),
                start_position: (0, at(k)),
                old_end_position: (0, at(old_end)),
                new_end_position: (0, at(new_end)),
            });
            let edited = parse_with_control(language, after, &[], Some(&old), &Invocation::unlimited());
            assert_eq!(dump2(&edited.unwrap()), dump2(&parse(language, after)));
        }
    }
}

#[test]
fn hidden_extra_rules_publish_ordinary_children_with_their_own_fields() {
    // Oracle: CLI 0.25.10 `generate --abi 14` and the 0.25.10 runtime. A
    // non-terminal extra marks only its own root, so the visible children of a
    // hidden one (`_cm`, `_blk`, `_one`, `_rep`, `_nest`) are not extra. The
    // extra's own fields label the cursor; the parent's lookups skip it. Each
    // input also holds under caller fuel and after a one-byte edit.
    // Mutants: inherit the extra bit below a hidden extra; drop its fields;
    // let `item` look up `name`.
    assert_dump(
        HIDDEN_FIELD_EXTRA,
        b"a #b = 1",
        "TSDUMP/2\n\
0\tsource\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t-\t1\n\
0.0\titem\t0\t8\t0\t0\t0\t8\t-\tn\t-\t-\t-\t-\t5\n\
0.0.0\tword\t0\t1\t0\t0\t0\t1\tk\tn\t-\t-\t-\t-\t0\n\
0.0.1\t#\t2\t3\t0\t2\t0\t3\t-\ta\t-\t-\t-\t-\t0\n\
0.0.2\tword\t3\t4\t0\t3\t0\t4\tname\tn\t-\t-\t-\t-\t0\n\
0.0.3\t=\t5\t6\t0\t5\t0\t6\t-\ta\t-\t-\t-\t-\t0\n\
0.0.4\tnum\t7\t8\t0\t7\t0\t8\tv\tn\t-\t-\t-\t-\t0\n",
    );
    for (grammar, source, sha) in HIDDEN_EXTRA_ORACLE {
        let (compiled, loaded) = compile_pair(grammar, None);
        assert_oracle_tree(&compiled, source, sha);
        assert_oracle_tree(&loaded, source, sha);
    }
    let (compiled, _) = compile_pair(HIDDEN_FIELD_EXTRA, None);
    let tree = parse(&compiled, b"a #b = 1");
    let item = tree.root().child(0).unwrap();
    assert_eq!(item.child_by_field_name("k").map(|n| n.start_byte()), Some(0));
    assert!(item.child_by_field_name("name").is_none());
    let named: Vec<_> = item.children_by_field_name("name").map(|n| n.start_byte()).collect();
    assert_eq!(named, [3]);
    assert_eq!(item.field_name_for_child(2), Some("name"));
    // Reference negation calls `ts_node_child_by_field_id`, which skips the extra.
    let negated = tensor_engine::query::Query::new(&compiled, "(item !name) @i").unwrap();
    let matches = tensor_engine::query::QueryCursor::new().matches(&negated, tree.root(), b"a #b = 1");
    assert_eq!(matches.len(), 1);
}
