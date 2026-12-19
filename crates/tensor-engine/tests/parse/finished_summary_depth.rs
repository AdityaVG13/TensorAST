use super::assert_caller_recovery;
use tensor_json::json;

fn blocks() -> String {
    let ident = json!({"type":"SYMBOL","name":"ident"});
    let expr = json!({"type":"SYMBOL","name":"expr"});
    json!({
        "name":"probe",
        "rules":{
            "doc":{"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},
            "stmt":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[ident, {"type":"STRING","value":"="}, expr, {"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"{"},
                    {"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},
                    {"type":"STRING","value":"}"}
                ]},
                {"type":"SEQ","members":[
                    ident,
                    {"type":"STRING","value":"("},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"args"},{"type":"BLANK"}]},
                    {"type":"STRING","value":")"},
                    {"type":"STRING","value":";"}
                ]}
            ]},
            "args":{"type":"SEQ","members":[
                expr,
                {"type":"REPEAT","content":{"type":"SEQ","members":[{"type":"STRING","value":","}, expr]}}
            ]},
            "expr":{"type":"CHOICE","members":[
                ident,
                {"type":"SEQ","members":[{"type":"STRING","value":"("}, expr, {"type":"STRING","value":")"}]},
                {"type":"PREC_LEFT","value":1,"content":{"type":"SEQ","members":[
                    expr, {"type":"STRING","value":"+"}, expr
                ]}}
            ]},
            "ident":{"type":"PATTERN","value":"[a-z]+"}
        },
        "extras":[{"type":"PATTERN","value":"\\s"}]
    })
    .to_string()
}

#[test]
fn an_eof_return_counts_the_error_marker_against_the_finished_tree() {
    assert_caller_recovery(
        &blocks(),
        &[
            (
                ")a,;}b==b()",
                "e42058931e6c50bb5b685a49317328ff5266b9348f1ed41d4e00bd02fde6ceb5",
            ),
            (
                ")a,;}b==b();",
                "f07948a021456bccb6f2b67ed50fbb0f92fd4fd2c913ebbf3b252c8ebcb4c4ae",
            ),
            (
                "a,;}b==b()",
                "6e83c65ddfa9f4beebef44510f039caebd35bb8991b47254c25c5a0dd2eb219f",
            ),
            (
                "{a=(b+c);{f(d,e);}}",
                "c696ecab2460fb0813769bb8bfda8e4c22d75ed1b306cd0e05c9d59e9277921a",
            ),
        ],
    );
}
