use super::assert_caller_recovery;
use serde_json::json;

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
