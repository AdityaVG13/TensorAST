use super::assert_caller_recovery;
use serde_json::json;

const REJECT_ID: &str = "714aacd81fe31a364214a25a426a938cde83d3c33c945db45fac95d35be5a711";
const KEEP_FIRST_KEY: &str = "4d936ad9cca37c29da679c56fa91a3137946e118ebb521438aba765681a4ab09";
const ASSIGN_LONG_KEY: &str = "5fd88664028f16d1f3b01f089a3f98c59508d8b27ec2e1eabf9a796c7f509ce6";

fn assignment() -> serde_json::Value {
    json!({"type":"SEQ","members":[
        {"type":"SYMBOL","name":"key"},{"type":"STRING","value":"="},{"type":"SYMBOL","name":"id"}
    ]})
}

fn grammar(root: &serde_json::Value, key_first: bool, marked: bool) -> String {
    let id = json!({"type":"PATTERN","value":"[a-z]+[0-9]*"});
    let key = json!({"type":"PATTERN","value":"[a-z][a-z-]*"});
    let rules = if key_first {
        json!({"root":root,"key":key,"id":id})
    } else {
        json!({"root":root,"id":id,"key":key})
    };
    let mut grammar =
        json!({"name":"probe","rules":rules,"extras":[{"type":"PATTERN","value":"[ ~]+"}]});
    if marked {
        grammar["word"] = json!("id");
    }
    grammar.to_string()
}

#[test]
fn without_a_keyword_declaration_order_breaks_rejected_pattern_ties() {
    for (key_first, rejected, resumed) in [
        (false, REJECT_ID, KEEP_FIRST_KEY),
        (
            true,
            "ccd2f2af9983e8c65cf9a4e08c1554d5da4cf7052daf6792b7c11fbc26a65c62",
            "7b279f963988919596e5a2811ef449707eeb349825d96cc5a3f382692dfd4668",
        ),
    ] {
        for marked in [false, true] {
            assert_caller_recovery(
                &grammar(&assignment(), key_first, marked),
                &[
                    ("f x", rejected),
                    ("f~x", rejected),
                    ("f x=x", resumed),
                    (
                        "f x-y",
                        "b926abdf36602b1d610b3665eecb20a62e42328a12aa7d90a888b5f75f0010f8",
                    ),
                    ("x-y=x", ASSIGN_LONG_KEY),
                ],
            );
        }
    }
}

#[test]
fn a_witnessed_pattern_can_be_shifted_but_not_lent_to_every_rejecting_receiver() {
    let mut probe = json!({
        "name":"g","word":"w","extras":[{"type":"PATTERN","value":" +"}],
        "rules":{
            "s":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[{"type":"SYMBOL","name":"p"},{"type":"STRING","value":":"}]},
                    {"type":"SYMBOL","name":"u"}
                ]}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"?"},{"type":"SYMBOL","name":"u"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"SYMBOL","name":"w"},
                    {"type":"STRING","value":"-"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"~"},{"type":"STRING","value":"%"}]}
            ]},
            "w":{"type":"PATTERN","value":"[a-z]+[0-9]*"},
            "u":{"type":"PATTERN","value":"[A-Z]+"},
            "p":{"type":"PATTERN","value":"[a-z][a-z-]*"}
        }
    });
    assert_caller_recovery(
        &probe.to_string(),
        &[
            (
                "!f x",
                "25b7da4f9cffc4f71b579a33f2f910317dd520cfc263f40a1fcda38103b35278",
            ),
            (
                "!f x-y",
                "d324bcf2e4252cc9dc08909db019e3fa4ebb4247646973bd077dabfc43020265",
            ),
            (
                "?x",
                "264e6143f6cfbde5a4aa3c9abd6812c5d73a6db58faf7de7ea93414d50ee3331",
            ),
            (
                "? x",
                "99656d55537c61741f9930d62c247c31868a2b3cef8310160b7cd59f04fb46ae",
            ),
            (
                "!x-y:",
                "67deff0e68fbb4ab63eb82a9a310c6d6e410a9ab8705ff792905dde8e2a4ea2d",
            ),
            (
                "?X",
                "f14f6ca4f88db1288521f3b4d66c8dbdadd94846377bbc5a751002df194a620c",
            ),
            (
                "~x-y",
                "7cb0b9aac8a2b8e518967116fe6b6d27daf3852cb3758dbd055ee614df9194f7",
            ),
            (
                "@x-",
                "0bf157ea93f2414c397a1403e8fa8ba545f5f1ae3d23626c730e93d7969a54cd",
            ),
        ],
    );
    let rules = probe["rules"].as_object_mut().unwrap();
    let word = rules.shift_remove("w").unwrap();
    rules.insert("w".to_owned(), word);
    assert_caller_recovery(
        &probe.to_string(),
        &[
            (
                "!f x",
                "3f1e600cc6393f314dbb9bb06ce2ecc2b77bc0152234d77c35ee303d6d9fb1cf",
            ),
            (
                "~x",
                "252b48dcbe226ca9e63932dd96cd82de47c1de18f6d9e981e74aef0c62554c5a",
            ),
            (
                "!f x-y",
                "d8995698a05ae41dd4ce62d89083ff65df9d52410dff2980c3be546fea0e6c77",
            ),
            (
                "?x",
                "8fab400ffbd07e8bde3b7c84579a5e87c8e646c51a05a761c7c433b00f816104",
            ),
        ],
    );
}

#[test]
fn a_rejected_key_does_not_replace_a_word_or_own_its_continuation() {
    let root = json!({"type":"CHOICE","members":[
        assignment(),
        {"type":"SEQ","members":[
            {"type":"STRING","value":"@"},{"type":"SYMBOL","name":"id"},
            {"type":"STRING","value":"-"},{"type":"SYMBOL","name":"id"}
        ]},
        {"type":"SEQ","members":[
            {"type":"STRING","value":"@"},{"type":"STRING","value":"let"},{"type":"SYMBOL","name":"id"}
        ]}
    ]});
    for (marked, rejected_let) in [
        (
            true,
            "93b56f8da4d7a38b8430979dd5e7163869060a2342fba0bd4252f189768259c7",
        ),
        (
            false,
            "11343cea3f9c80a8436ad8680216684c267dd92d0ac93f5af5afcc4f9f19e377",
        ),
    ] {
        for key_first in [false, true] {
            assert_caller_recovery(
                &grammar(&root, key_first, marked),
                &[
                    ("f x", REJECT_ID),
                    ("f~x", REJECT_ID),
                    ("f let", rejected_let),
                    ("f x=x", KEEP_FIRST_KEY),
                    (
                        "f x-y",
                        "106573f94edb89b31759e4ac2ba49261a35f4df7e4c39bca559f641e1f4fa97f",
                    ),
                    (
                        "f~~x-y",
                        "c1e46151ae0079271029a4bdc743516e110107d57b20956837d610feccea5afc",
                    ),
                    (
                        "f x1",
                        "a50085b962b6fadb828f70e4221b88fa9dd1c6e8cf143ef36085f3e968e737e9",
                    ),
                    ("x-y=x", ASSIGN_LONG_KEY),
                    ("let=x", ASSIGN_LONG_KEY),
                    (
                        "f=let",
                        "109e526bc53526c731db69cf4a36f48a2515638c2a7f21fdeadc1c5479a7c710",
                    ),
                    (
                        "@let x",
                        "c589793502864e877d66d31828715467699bd903d9e6254af6012aa5ab7d319f",
                    ),
                    (
                        "@x-y",
                        "e5dd3a9b89ed323f53f599603e6d74f3a2961a05086dbd01a1a2ba9e4213f8b9",
                    ),
                ],
            );
        }
    }
}

#[test]
fn a_word_continuation_separates_two_otherwise_compatible_patterns() {
    for (stop, short, extended) in [
        (
            "?",
            "5f482ab04fa3975cc55e59b55a7b0d7b1aa31066b45a6a7393a03492b4e8dbee",
            "f74528d0a24bf71789705ecb1010d313d1451665a01d2a95d0c111fbb859bbed",
        ),
        (
            "/",
            "4683fa40da3bb73aadc8d9cb083cd0ca500f88ab957544b0a5ea429d59e51068",
            "830cc5c61d0dacc9dba8a60c797c249a39e1adc587a15780b6d0cc1144745a5f",
        ),
    ] {
        let grammar = json!({
            "name":"probe", "word":"id", "extras":[{"type":"PATTERN","value":" +"}],
            "rules":{
                "root":{"type":"CHOICE","members":[
                    {"type":"SEQ","members":[{"type":"STRING","value":"@"},
                        {"type":"CHOICE","members":[
                            {"type":"STRING","value":"if"},{"type":"STRING","value":"let?"},
                            {"type":"STRING","value":"+"},{"type":"STRING","value":"~"},
                            {"type":"STRING","value":">"},{"type":"STRING","value":"*"},
                            {"type":"SYMBOL","name":"tail"}]}]},
                    {"type":"SEQ","members":[{"type":"STRING","value":"!"},
                        {"type":"CHOICE","members":[
                            {"type":"SYMBOL","name":"number"},{"type":"SYMBOL","name":"id"}]},
                        {"type":"STRING","value":stop}]}]},
                "id":{"type":"PATTERN","value":"[a-z]+"},
                "number":{"type":"PATTERN","value":"[0-9][0-9a-z]*"},
                "tail":{"type":"SEQ","members":[{"type":"STRING","value":"."},
                    {"type":"PATTERN","value":"[0-9]+"}]}
            }
        });
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                ("@1", short),
                ("@12x", extended),
                (
                    "@.2",
                    "fe8e9d852cb6cff53d7cbd2268faa8f7afb76b3e369daa33ef509bc84a2bf993",
                ),
                (
                    "@if",
                    "c13877f8ccfd319ff1cc15e56a796b345ec88daf9bb17a98f1c513d007d47930",
                ),
            ],
        );
    }
}

#[test]
fn a_sibling_literal_can_fill_a_gap_in_a_longer_pattern() {
    let grammar = json!({
        "name":"holes", "word":"w", "extras":[{"type":"PATTERN","value":" +"}],
        "rules":{
            "s":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"#"},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"w"},
                        {"type":"SYMBOL","name":"p"},{"type":"STRING","value":"!:"}]}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"$"},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"w"},{"type":"SYMBOL","name":"p"}]}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"@"},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"w"},
                        {"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"STRING","value":"%"}]}]}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"?"},{"type":"SYMBOL","name":"w"}]}]},
            "w":{"type":"PATTERN","value":"[a-z]+"},
            "p":{"type":"PATTERN","value":"!|!%|!:%"}
        }
    });
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "$!:",
                "ad173bcebf02437aec776cb6a3cfa64c238773704ad09e34e777559358222f03",
            ),
            (
                "$!",
                "3edb5bab80bea838b63cdc49fe1893f35e0bcdd42fac691bc9283c3ceabcff0d",
            ),
            (
                "$!:%",
                "acb1a5253622a5701194393c24587469ce45647c6f7b5faa3f33386d5c1b81d9",
            ),
            (
                "#!:",
                "6d18ed71ad8ae153b4ad8ba7fdb54ecf045eef278ae7d008c8ca0d7c29c43def",
            ),
            (
                "@!%",
                "19084817a448e21fb6f9605f6050b2fc03bc346b1389db894f2c25b2f8a52fb2",
            ),
        ],
    );
}
