use super::assert_caller_recovery;
use tensor_json::json;

#[test]
fn rejected_widened_patterns_yield_only_when_contained_in_the_word() {
    for (key, rejected, extended) in [
        (
            "[ab][xy]",
            "aa139b4a7f75b2009461b5bb65b2d6dc0658232f5e0aa3e6005129ce0a9ba5cb",
            "a3c9aa8b7b7bb10bb2209de4e94d04444f267df340bf6f4fde96542279554033",
        ),
        (
            "[ab][xy]+",
            "aa139b4a7f75b2009461b5bb65b2d6dc0658232f5e0aa3e6005129ce0a9ba5cb",
            "a3c9aa8b7b7bb10bb2209de4e94d04444f267df340bf6f4fde96542279554033",
        ),
        (
            "[a-z][a-z-]*",
            "7572771ff721d9a3598f154b0ea1d4a53e38473e465c9e29b8d93294f4029303",
            "1824db94198a36ef8050981ec3b2e31e8f7c4af57865fc304f6dd7426cd68df2",
        ),
    ] {
        let grammar = json!({
            "$schema":"https://tree-sitter.github.io/tree-sitter/assets/schemas/grammar.schema.json",
            "name":"probe", "word":"id", "extras":[{"type":"PATTERN","value":" +"}],
            "rules":{
                "root":{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[{"type":"STRING","value":"!"},
                        {"type":"SYMBOL","name":"key"},{"type":"STRING","value":":"}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"@"},
                        {"type":"SYMBOL","name":"id"},{"type":"STRING","value":"-"}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"?"},
                        {"type":"SYMBOL","name":"guard"},{"type":"SYMBOL","name":"tail"}]}]},
                "key":{"type":"PATTERN","value":key},
                "guard":{"type":"PATTERN","value":"b"},
                "tail":{"type":"PATTERN","value":"x"},
                "id":{"type":"PATTERN","value":"[a-z]+[0-9]*"}
            }
        });
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                ("!bx ax:", rejected),
                ("!bx ax-y:", extended),
                (
                    "!bx:",
                    "1301d5c31f76d7dadb9675a843d049af0fadf681338cdd33669d58e271484168",
                ),
                (
                    "!bx ax3:",
                    "e2cda142cc1c523c9229cb25a1eaba8ab0f121ed1afc8342e8e99ff3f0eda20f",
                ),
            ],
        );
    }
}
