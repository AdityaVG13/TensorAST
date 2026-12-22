use super::assert_caller_recovery;
use tensor_json::json;

fn line(open: &str, close: &str, nonterminal: bool) -> String {
    let newline = json!({"type":"PATTERN","value":"\n"});
    let mut grammar = json!({
        "name":"probe",
        "rules":{
            "doc":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"SEQ","members":[
                {"type":"STRING","value":open},
                {"type":"PATTERN","value":"[a-z]+"},
                {"type":"STRING","value":close},
                newline
            ]}
        },
        "extras":[newline,{"type":"PATTERN","value":"[ ]"}]
    });
    if nonterminal {
        grammar["rules"]["_blank"] = json!({"type":"FIELD","name":"blank","content":newline});
        grammar["extras"][0] = json!({"type":"SYMBOL","name":"_blank"});
    }
    grammar.to_string()
}

#[test]
fn a_nonterminal_extra_in_error_mode_enters_even_where_the_stacked_state_shifts_it() {
    assert_caller_recovery(
        &line("[", "]", true),
        &[
            (
                "[a]]\n",
                "0d572efb0c99c242cb9697a3d88305e0e1992d033451e99f228ff88fa1d3f86b",
            ),
            (
                "[a]]\n[b]\n",
                "61ea23960792f859e44c7a10dafa6a9c42edc79cbb40a9d773ebe0c97b059ca6",
            ),
            (
                "[a]] \n",
                "0cdc692215d512cf4d96783f51162901891ce946cc2383aa93b38cc0b0601aff",
            ),
        ],
    );
}

#[test]
fn a_terminal_extra_in_error_mode_is_shifted_even_where_the_stacked_state_shifts_it() {
    assert_caller_recovery(
        &line("(", ")", false),
        &[
            (
                "(a))\n",
                "a385329e52895e31efd27395bfa360ce57a37a11a20466b42c366295fdc5240f",
            ),
            (
                "(a))\n(b)\n",
                "43ee8b60a9607208c6a05f9025a8ac535321e630dd2e1894c279334fe9e6d914",
            ),
            (
                "(a)) \n",
                "bee51553ae5a886283a5506e95fade202ec172b832bf150ff264bebca5fb354e",
            ),
        ],
    );
}

// Tree-sitter 0.25.10 runs the ordinary shift first, then the nonterminal
// extra entry, and only then a terminal extra's in-place shift. Both extras
// here start with '!', which also terminates an ordinary item.
#[test]
fn nonterminal_extra_entry_precedes_a_terminal_extra_on_the_same_token() {
    let grammar = r#"{
     "name":"duplex",
     "rules":{
       "doc":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
       "item":{"type":"SEQ","members":[
           {"type":"STRING","value":"["},{"type":"PATTERN","value":"[a-z]+"},
           {"type":"STRING","value":"]"},{"type":"SYMBOL","name":"mark"}
       ]},
       "mark":{"type":"STRING","value":"!"},
       "note":{"type":"SEQ","members":[
          {"type":"SYMBOL","name":"mark"},{"type":"STRING","value":";"}
       ]}
     },
     "extras":[{"type":"SYMBOL","name":"mark"},{"type":"SYMBOL","name":"note"}]
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "[a]!",
                "8d0636e754370de5d129c9d2c3728e29e323d94fd85c23f425da0bd057eb1ec5",
            ),
            (
                "!;[a]!",
                "9774cd7c6014e81f46604f8ac11f7974b05937fc1afbd7b400287929e376a0b1",
            ),
            (
                "[a]]!;",
                "59dc51de86b9bfa48837999a6f0ab11d49274f77f79efc5ebf928ac7a74be5a9",
            ),
            (
                "[a]]!;[b]!",
                "75caa74229b27668f165c7c7bcab384b7c7bba126ad6b50caa1d7c8a6dd74b12",
            ),
        ],
    );
}
