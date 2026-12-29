use super::assert_caller_recovery;
use tensor_json::json;

#[test]
fn a_hidden_choice_can_supply_the_last_value_but_not_a_second_missing_token() {
    let grammar = r#"{
        "name":"probe",
        "extras":[{"type":"PATTERN","value":"\\s"}],
        "rules":{
            "root":{"type":"REPEAT","content":{"type":"SYMBOL","name":"row"}},
            "row":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"x"},
                    {"type":"STRING","value":"="},
                    {"type":"SYMBOL","name":"_atom"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"q"},
                    {"type":"STRING","value":"="},
                    {"type":"SYMBOL","name":"_atom"},
                    {"type":"STRING","value":";"}
                ]}
            ]},
            "_atom":{"type":"CHOICE","members":[
                {"type":"SYMBOL","name":"number"},
                {"type":"SYMBOL","name":"name"}
            ]},
            "number":{"type":"PATTERN","value":"[0-9]+"},
            "name":{"type":"PATTERN","value":"[a-z]+"}
        }
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "x=",
                "87d64eea9389a526abd48fde2fbf0514cbd6b4b3496ea52e67debe459b0e6b00",
            ),
            (
                "x=  ",
                "cbad5f3224d79f5302720488994dad142459f01d7157ca75aa5507297e484845",
            ),
            (
                "x=4 x=",
                "309908e496605901b70ae23f2116422451e746f1403f85b7fb6cebc83ba5f999",
            ),
            (
                "q=",
                "dd28e29c3e934ef318a7d4224198fcceda44a7d90a82abb02c04c864e267ef96",
            ),
            (
                "q=4",
                "e4f19e1478e81dda24e19818e1606ef2761e6a21c9eb8f579314ea0ed180803e",
            ),
            (
                "q=4;",
                "3692320d7b2b1806189ccb2d1c4afeb2637e1044bbee889a9ed7ca12a7336bab",
            ),
        ],
    );
}

#[test]
fn an_eof_error_publishes_the_equal_cost_unit_reduction_of_its_last_leaf() {
    // Complete dumps from tree-sitter 0.25.10. The leaf state still shifts
    // '.', so the raw leaf and its `name` reduction share the EOF error; at
    // equal cost the reference keeps the later, reduced path.
    let grammar = r#"{
        "name":"hold",
        "word":"identifier",
        "extras":[{"type":"PATTERN","value":"\\s"}],
        "rules":{
            "source":{"type":"SEQ","members":[
                {"type":"STRING","value":"project"},
                {"type":"SYMBOL","name":"name"},
                {"type":"STRING","value":"is"},
                {"type":"STRING","value":"end"}
            ]},
            "name":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"identifier"},
                {"type":"REPEAT","content":{"type":"SEQ","members":[
                    {"type":"STRING","value":"."},
                    {"type":"SYMBOL","name":"identifier"}
                ]}}
            ]},
            "identifier":{"type":"PATTERN","value":"[a-z]+"}
        }
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "project a",
                "801132251bd77ed1d049a1e0f63f495af4d3555896fa4ab870eccdcb8bde2187",
            ),
            (
                "project a ",
                "1caf6455fa4e4c991eb7b49cdf87c678ffc06d042a280aa658c204d7a75f42a3",
            ),
            (
                "project a.",
                "1df1902b51b697b5936625a0b21996be94aa80495c6e932a3aee296acfc2d843",
            ),
            (
                "project a.b",
                "2fad26f8cef1e7c5fad97907a09e54af275dd75b9d75fab8bc70e86b0eaa8870",
            ),
            (
                "project a.b ",
                "2d10317a7874f2cb1f00b987d0a34883607df4c5f559f06353dd8b9dffaa3187",
            ),
            (
                "project",
                "90a285b262ba9017a1379d22827e95262914a08c9c020400a73f436c0b4db60c",
            ),
            (
                "project a is end",
                "2a84ffe179e8588f72b441cb7b68cf0c13a97bf326f516f6c72274618ec53373",
            ),
        ],
    );
}

#[test]
fn a_shared_end_belongs_to_the_repeat_not_its_hidden_spelling() {
    let form = json!({"type":"CHOICE", "members":[
        {"type":"SYMBOL", "name":"letter"},
        {"type":"SYMBOL", "name":"group"}
    ]});
    for hidden in [true, false] {
        let item = if hidden {
            json!({"type":"SYMBOL", "name":"_form"})
        } else {
            form.clone()
        };
        for with_field in [true, false] {
            let inner = if with_field {
                json!({"type":"FIELD", "name":"v", "content":item})
            } else {
                item.clone()
            };
            let mut rules = json!({
                "root":{"type":"REPEAT", "content":item},
                "letter":{"type":"PATTERN", "value":"[a-z]+"}
            });
            if hidden {
                rules["_form"] = form.clone();
            }
            rules["group"] = json!({"type":"SEQ", "members":[
                {"type":"STRING", "value":"["},
                {"type":"REPEAT", "content":inner},
                {"type":"STRING", "value":"]"}
            ]});
            let grammar = json!({"name":"probe", "extras":[], "rules":rules});
            let (single, nested) = if with_field {
                (
                    "8f0dec3990caf074c2c96e64ae76ad3b0561c927fee1a6872e323034bc87c6f4",
                    "988a2b45fd9056694be0a08b652f66a347bfea76d001579b762d71ccd88ed6a7",
                )
            } else {
                (
                    "1d801a5588e56171b800197ecc56b6cb6c0a856dcc8da0f58d7ab1f8ab2d04c5",
                    "6c2c6f3f0a246c81e0adca2a37a4761f5074bd1008b1df87193ea5fd57ba1958",
                )
            };
            assert_caller_recovery(&grammar.to_string(), &[("[x", single), ("[[x", nested)]);
        }
    }
}

#[test]
fn a_terminator_in_an_alternative_is_not_required_by_a_complete_group() {
    let grammar = r#"{
        "name":"probe",
        "extras":[],
        "rules":{
            "root":{"type":"REPEAT","content":{"type":"SYMBOL","name":"group"}},
            "group":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"["},
                    {"type":"CHOICE","members":[
                        {"type":"SYMBOL","name":"item"},
                        {"type":"SYMBOL","name":"full"}
                    ]},
                    {"type":"STRING","value":"]"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"{"},
                    {"type":"SYMBOL","name":"full"},
                    {"type":"STRING","value":"}"}
                ]}
            ]},
            "item":{"type":"PATTERN","value":"[a-z]+"},
            "full":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"item"},
                {"type":"STRING","value":","}
            ]}
        }
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "[x",
                "02122077e984826841eb9b1b4fbb8073b21f5d1c6f1f8417c968bfe6d475ed02",
            ),
            (
                "[x,",
                "11fa4a4484cb3cae6a88579a5c8272233f008728e62e2811bf7d1d88992e84eb",
            ),
            (
                "[x]",
                "950233a2af68b2d7f8d1832766f1f60f1c1df66be2dda7da404cf039b700722b",
            ),
            (
                "{x",
                "82ea8c9c43c29d2df5416edbbefaa11baad15aa058f69e1fca4545ad122bdf95",
            ),
            (
                "{x,",
                "9e9d41ff85812cf033f3f0b55bd846590fb5ae1b555d96e51c49f0c70112cc23",
            ),
            (
                "{x}",
                "0116ada3bba7bb35ab14595bab6137d99d250472b7ed0b86427890771db6057a",
            ),
        ],
    );
}

#[test]
fn a_comment_with_its_own_parse_preserves_the_unfinished_word() {
    for (comment, short, tie) in [
        (
            json!({"type":"SEQ", "members":[
                {"type":"STRING", "value":"//"},
                {"type":"PATTERN", "value":".*"}
            ]}),
            "c450fc33648f2d8cd068d3148d56af8b066f45b84b7e1e658ff9e07aba148e3f",
            "8893e14635d4d5b4de8b310fcea9021743f62b24dbaa5add7c3f147f6f570aa8",
        ),
        (
            json!({"type":"PATTERN", "value":r"//[^\n]*"}),
            "7cb16edd4c804513fd806692e6ff9bbe90e0291bc146e448e241385f757584d3",
            "80c58af6b27096cb9ecb95b8131bb077e9c962da5099c7bc028f32516cae9c0d",
        ),
    ] {
        let grammar = json!({
            "name":"probe",
            "rules":{
                "root":{"type":"REPEAT", "content":{"type":"SYMBOL", "name":"stmt"}},
                "stmt":{"type":"SEQ", "members":[
                    {"type":"STRING", "value":"go"},
                    {"type":"SYMBOL", "name":"name"},
                    {"type":"STRING", "value":";"}
                ]},
                "name":{"type":"SYMBOL", "name":"_word"},
                "_word":{"type":"PATTERN", "value":"[a-z]+"},
                "comment":comment
            },
            "extras":[{"type":"SYMBOL", "name":"comment"}, {"type":"PATTERN", "value":r"\s"}]
        });
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                ("go a", short),
                ("go aaaaaaa", tie),
                (
                    "go aaaaaaaa",
                    "9714a5e147d83c3b520783e8e560da728142a2ae50bba813e709e32126794617",
                ),
                (
                    "go a;",
                    "61219bec13409947a432a513084f9d20e1a64e53dddcabf4fdb23e4f11e3fb42",
                ),
            ],
        );
    }
}

#[test]
fn an_identifier_with_a_continuation_competes_with_an_empty_group() {
    for (call, comment) in [(true, false), (false, true), (false, false)] {
        let mut members = vec![
            json!({"type":"SYMBOL", "name":"id"}),
            json!({"type":"SYMBOL", "name":"group"}),
        ];
        if call {
            members.push(json!({"type":"SYMBOL", "name":"call"}));
        }
        let mut grammar = json!({
            "name":"probe",
            "extras":[{"type":"PATTERN", "value":r"\s"}],
            "rules":{
                "root":{"type":"REPEAT", "content":{"type":"SYMBOL", "name":"pair"}},
                "pair":{"type":"SEQ", "members":[
                    {"type":"SYMBOL", "name":"id"},
                    {"type":"STRING", "value":"="},
                    {"type":"SYMBOL", "name":"_expr"}
                ]},
                "id":{"type":"PATTERN", "value":"[a-z]+"},
                "_expr":{"type":"CHOICE", "members":members},
                "group":{"type":"SEQ", "members":[
                    {"type":"STRING", "value":"["},
                    {"type":"CHOICE", "members":[{"type":"SYMBOL", "name":"_expr"}, {"type":"BLANK"}]},
                    {"type":"STRING", "value":"]"}
                ]}
            }
        });
        if call {
            grammar["rules"]["call"] = json!({"type":"SEQ", "members":[
                {"type":"SYMBOL", "name":"id"},
                {"type":"STRING", "value":"("},
                {"type":"STRING", "value":")"}
            ]});
        }
        if comment {
            grammar["extras"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type":"SYMBOL", "name":"comment"}));
            grammar["rules"]["comment"] = json!({"type":"SEQ", "members":[
                {"type":"STRING", "value":"//"},
                {"type":"PATTERN", "value":".*"}
            ]});
        }
        let empty = if call || comment {
            "64d36eaf30226a1233b4c825009859598f1a4a58072938354e3990e77c5e531e"
        } else {
            "5ca9e3c55fcf41a6c49709a95ea505b2a3f54a5e9ea4485b34721d7eb7b47154"
        };
        for word in [false, true] {
            if word {
                grammar["word"] = json!("id");
            }
            assert_caller_recovery(
                &grammar.to_string(),
                &[
                    ("a=[", empty),
                    (
                        "a=[x",
                        "9177b6031f3ab67d14516715b8d9a248cbda4efa06a1775970b034423e303832",
                    ),
                    (
                        "a=[]",
                        "3285f14d1f4ae4059b3c6dec3a99586cda2747f0946d38325eae52a6912e360e",
                    ),
                ],
            );
        }
    }
}

#[test]
fn an_optional_suffix_cannot_take_the_place_of_the_outer_close() {
    let entry = json!({"type":"CHOICE", "members":[
        {"type":"SYMBOL", "name":"node"}, {"type":"SYMBOL", "name":"group"}
    ]});
    for optional in [true, false] {
        let mut suffix = json!({"type":"SYMBOL", "name":"suffix"});
        if optional {
            suffix = json!({"type":"CHOICE", "members":[suffix, {"type":"BLANK"}]});
        }
        let grammar = json!({
            "name":"probe",
            "rules":{
                "root":{"type":"REPEAT", "content":entry},
                "suffix":{"type":"CHOICE", "members":[
                    {"type":"STRING", "value":"*"}, {"type":"STRING", "value":"?"}
                ]},
                "group":{"type":"SEQ", "members":[
                    {"type":"STRING", "value":"["}, entry, {"type":"STRING", "value":"]"}
                ]},
                "node":{"type":"SEQ", "members":[
                    {"type":"STRING", "value":"("}, {"type":"STRING", "value":")"}, suffix
                ]}
            },
            "extras":[{"type":"PATTERN", "value":r"\s"}]
        });
        let (open, closed) = if optional {
            (
                "74fcff694237ca2bc23ab6210a50a06942ed8ecbf3cdcc648c6253594e4b49b5",
                "44fd5ac261d88a2c3aa1675afd7f22ddafa2232b30358abcbb7cdba91f96ad04",
            )
        } else {
            (
                "a4161e2c58836ed327e051ee407dc613bb92fd08c7113d4896b2a8874e951619",
                "99bad523122e021d92a63e0a71cf89583e5ad66176345afa97825af227db9fe3",
            )
        };
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                ("[()", open),
                ("[()]", closed),
                (
                    "[()*",
                    "1753b5f9af0a20d5daac94199df76a8af8c542360ea9474b3672e7e29b343b45",
                ),
            ],
        );
    }
}

#[test]
fn joining_a_new_member_protects_the_already_started_list() {
    let mut grammar = json!({
        "name":"probe",
        "rules":{
            "root":{"type":"REPEAT", "content":{"type":"SYMBOL", "name":"use"}},
            "use":{"type":"SEQ", "members":[
                {"type":"STRING", "value":"use"}, {"type":"SYMBOL", "name":"path"}
            ]},
            "path":{"type":"SEQ", "members":[
                {"type":"SYMBOL", "name":"id"},
                {"type":"REPEAT", "content":{"type":"SEQ", "members":[
                    {"type":"STRING", "value":"."}, {"type":"SYMBOL", "name":"id"}
                ]}},
                {"type":"CHOICE", "members":[
                    {"type":"SEQ", "members":[{"type":"STRING", "value":"."}, {"type":"STRING", "value":"*"}]},
                    {"type":"BLANK"}
                ]}
            ]},
            "id":{"type":"PATTERN", "value":"[a-z]+"}
        },
        "extras":[{"type":"PATTERN", "value":r"\s"}]
    });
    for word in [false, true] {
        let extended = if word {
            grammar["word"] = json!("id");
            "d5cc9ceb397f07cb100fe6ec615efea54d86f5566bb76833571b7996660ea8d1"
        } else {
            "6f945cc59e059aa95b45a78a2312fe908646e294217ff2efa16fd04cd112b853"
        };
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                (
                    "use a.",
                    "b06e5be9e1c645423daae053299f3e64f14a504e34dfabebd18e53389cc973a0",
                ),
                ("use a.b.", extended),
                (
                    "use a.b",
                    "6d8816a69620348d1b4f51c838520220fdbf8219b573331ac2f831f5c52d30b4",
                ),
            ],
        );
    }
}

#[test]
fn competing_hidden_readings_keep_the_completed_operand() {
    let grammar = r#"{
        "name":"probe",
        "rules":{
            "root":{"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},
            "stmt":{"type":"SEQ","members":[{"type":"SYMBOL","name":"op"},{"type":"STRING","value":";"}]},
            "op":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"n"}, {"type":"SYMBOL","name":"arrow"},
                {"type":"CHOICE","members":[
                    {"type":"SYMBOL","name":"_decl"}, {"type":"SYMBOL","name":"_value"}, {"type":"SYMBOL","name":"call"}
                ]}
            ]},
            "n":{"type":"PATTERN","value":"[0-9]+"},
            "arrow":{"type":"CHOICE","members":[{"type":"STRING","value":"=>"},{"type":"STRING","value":"->"}]},
            "id":{"type":"PATTERN","value":"[a-z]+"},
            "_decl":{"type":"SEQ","members":[{"type":"SYMBOL","name":"_type"},{"type":"SYMBOL","name":"id"}]},
            "_type":{"type":"SYMBOL","name":"id"},
            "_value":{"type":"SYMBOL","name":"id"},
            "call":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"id"}, {"type":"STRING","value":"("}, {"type":"STRING","value":")"}
            ]}
        },
        "extras":[{"type":"PATTERN","value":"\\s"}],
        "word":"id"
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "1=>a",
                "39f9fb1fd41789727c40ed2d713035477660f0aba0dd169babe98b4aad2b71ab",
            ),
            (
                "12345 => s",
                "a349fac8dd9a052fea6f56ed49b43dac61317f511e9223b64e32f2a7001f6c8c",
            ),
            (
                "123456 => s",
                "03a8edbda74d1eb5a49354b6e998a949bd6e06e91387a1e6acd1290fe42f3320",
            ),
            (
                "1=>a;",
                "4dbbd1b0e7d026da551710262f2bda9abaed9870e5ac7eebfb639758b983e716",
            ),
            (
                "1=>a b;",
                "6456c524a27307a0f55328e227c8a4787ecc04a00a1f774c59be23e8354ef512",
            ),
            (
                "1=>a()",
                "8dd804c02228d342f68a98375a2c04515cceb88b03710ed9c7c0fa123121861b",
            ),
        ],
    );
}

fn optional_trailer(body: &tensor_json::Value) -> tensor_json::Value {
    json!({
        "name":"probe",
        "rules":{"root":{"type":"SEQ","members":[
            body,
            {"type":"CHOICE","members":[{"type":"STRING","value":"~"},{"type":"BLANK"}]}
        ]}},
        "extras":[{"type":"PATTERN","value":"[~ ]"}]
    })
}

#[test]
fn a_skipped_token_does_not_reopen_padding_as_optional_syntax() {
    let mut grammar = optional_trailer(&json!({"type":"STRING","value":"a"}));
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "a~",
                "486a69ab7b0c463d89190cae221ea1a41797d41a5e1b25bf9be0fd0326f76819",
            ),
            (
                "a?~",
                "335ecf023a48bde86fd0f7680efe612aa2921da12879d95e1e5a5146e4380e6d",
            ),
            (
                "a? ~",
                "677def08899bf77cf4dca4c7f9dc46c820ea67fdaeb42120c1c1d3542352623a",
            ),
            (
                "a?~~",
                "677def08899bf77cf4dca4c7f9dc46c820ea67fdaeb42120c1c1d3542352623a",
            ),
        ],
    );
    grammar["extras"][0]["value"] = json!("[ ]");
    assert_caller_recovery(
        &grammar.to_string(),
        &[(
            "a?~",
            "7328fb3455bed530ee28229637c898e597331f1904fcfe019e3131114f30cd50",
        )],
    );
    grammar["extras"][0]["value"] = json!("[~ ]");
    grammar["rules"]["root"]["members"][1] = json!({"type":"STRING","value":"~"});
    assert_caller_recovery(
        &grammar.to_string(),
        &[(
            "a?~",
            "bfea91d2ee2d80a0299e59db1de68b2f87558477beb65cc334865c9d88debcfa",
        )],
    );
}

#[test]
fn a_completed_group_can_take_the_trailer_without_owning_the_duplicate() {
    let pair = json!({"type":"SEQ","members":[
        {"type":"STRING","value":"a"},
        {"type":"CHOICE","members":[{"type":"STRING","value":"x"},{"type":"STRING","value":"!"}]}
    ]});
    let mut grammar = optional_trailer(&pair);
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "axx",
                "bda49208ff7ff728a50c59997791df14235c0d8284ec380a3e5fd0d9ecb16151",
            ),
            (
                "axx~",
                "47407f20c56191d9447736875e881630849e5849b36d1863f9e87532a1bfcde8",
            ),
            (
                "ax?~",
                "4c2a12e0012cb142c6fff44a2797b3441e2fec4b770295098b36da0491633d58",
            ),
        ],
    );
    grammar["rules"]["unit"] = pair;
    grammar["rules"]["root"]["members"][0] = json!({"type":"SYMBOL","name":"unit"});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "axx",
                "8ec6ff606b2456a42a6267d49e9b7f212df46faf60c75ffc1b48995ed263c687",
            ),
            (
                "axx~",
                "308bfd58d15da881a9643eda52ac405b7f82439a146733883b922bb680ba9ae2",
            ),
            (
                "ax!~",
                "eccbb7a393177e81ea34dc159c2ffa38b3d5cd07e8aa3a691f8d71769c769b08",
            ),
            (
                "ax~",
                "cd2e032eb102ced401fec51d008dbb7328e94033ed54fe7f7a55e771252cb15c",
            ),
        ],
    );
    grammar["rules"]["root"] = json!({"type":"SYMBOL","name":"unit"});
    assert_caller_recovery(
        &grammar.to_string(),
        &[(
            "axx",
            "4c772ac5a5118e71f48da6bfbe39e47a8f9235abca8be965c6501b8c4d0ae25c",
        )],
    );
}

#[test]
fn an_end_only_rule_does_not_wrap_the_rejected_value() {
    let mut grammar = json!({
        "name":"probe",
        "rules":{
            "root":{"type":"SEQ","members":[{"type":"STRING","value":"p"},{"type":"SYMBOL","name":"unit"}]},
            "unit":{"type":"CHOICE","members":[{"type":"STRING","value":"x"},{"type":"STRING","value":"!"}]}
        },
        "extras":[{"type":"PATTERN","value":"[~ ]"}]
    });
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "pxx",
                "8cb309901afb1b7d05c1eca29965781c582f9de5b749b75b4b7b143036124bd7",
            ),
            (
                "px!",
                "005a73aca346edd1bf624f1931f4a0b7ff61b8b88a9897e1c11f1f315d78f1b1",
            ),
            (
                "pxx~",
                "6793db12b626a71c953bf840b47c5ccc2e71409803af17054025f4fd89da67f9",
            ),
        ],
    );
    grammar["rules"]["root"] = json!({"type":"SEQ","members":[
        grammar["rules"]["root"],
        {"type":"CHOICE","members":[{"type":"STRING","value":"~"},{"type":"BLANK"}]}
    ]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "pxx",
                "68918ad6f92b628db5e927e5b9087b7421f7d9a9a4f76f37e25b4cae88fa58a4",
            ),
            (
                "px!",
                "f77ea882be1d696acc1256fedcd869029e15c4a48bb0f71d5c9abb27c3723659",
            ),
            (
                "pxx~",
                "0ab481256a194a2a18b47efea6a6d1591c69f4b28bc92a2eec4b60940882db0c",
            ),
        ],
    );
}

fn ambiguous_final_value() -> tensor_json::Value {
    json!({
        "name":"probe",
        "rules":{
            "root":{"type":"SYMBOL","name":"row"},
            "row":{"type":"SEQ","members":[
                {"type":"STRING","value":"@"},
                {"type":"CHOICE","members":[
                    {"type":"SYMBOL","name":"item"},
                    {"type":"SYMBOL","name":"red"},
                    {"type":"SYMBOL","name":"blue"}
                ]}
            ]},
            "item":{"type":"SEQ","members":[
                {"type":"STRING","value":"["},{"type":"SYMBOL","name":"word"},
                {"type":"REPEAT","content":{"type":"SEQ","members":[
                    {"type":"STRING","value":","},{"type":"SYMBOL","name":"word"}
                ]}},
                {"type":"STRING","value":"]"}
            ]},
            "_red":{"type":"SYMBOL","name":"item"},
            "red":{"type":"SYMBOL","name":"_red"},
            "_blue":{"type":"SYMBOL","name":"item"},
            "blue":{"type":"SYMBOL","name":"_blue"},
            "word":{"type":"PATTERN","value":"[a-z]+"}
        },
        "extras":[{"type":"PATTERN","value":" +"}],
        "conflicts":[["row","_red","_blue"]]
    })
}

#[test]
fn repaired_final_values_keep_the_last_equal_wrapper_only_at_acceptance() {
    let grammar = ambiguous_final_value();
    let mut terminated = grammar.clone();
    terminated["rules"]["root"] = json!({"type":"SEQ","members":[
        grammar["rules"]["root"],{"type":"STRING","value":";"}
    ]});
    assert_caller_recovery(
        &terminated.to_string(),
        &[
            (
                "@[a];",
                "d272cef5e57e1f66197606b777e74f336a6f1773f4026018589832a5e98a57e0",
            ),
            (
                "@[a b];",
                "3c3aa8bff66ed396025e251b9a557c6be1d0815bdb46bd8123789318f94f40a1",
            ),
            (
                "@[a,,b];",
                "7bab74987154fbae31e696cb270d2cdc8c3d804f2affa617bddc96608a16cb1d",
            ),
        ],
    );
    let mut preferred = grammar.clone();
    preferred["rules"]["_red"] = json!({
        "type":"PREC_DYNAMIC","value":1,"content":grammar["rules"]["_red"]
    });
    assert_caller_recovery(
        &preferred.to_string(),
        &[
            (
                "@[a]",
                "ee8c30cea0f14a3a15407d932a7a4baa3186958611c8d4f23964dc343a9499b2",
            ),
            (
                "@[a b]",
                "82dc3847655840c8ee816a55f6169671c3906ffde50b3dfe2dffdbc5b3d1487b",
            ),
            (
                "@[a",
                "ecf68f473542d653a33272571a6b5410d3f2bd3d4c293bbfd7aa940c5089b7cd",
            ),
        ],
    );
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@[a]",
                "fece38c853f733b71b44ee472a12c6628440fc73ddd52c356f47221367d977ab",
            ),
            (
                "@[a b]",
                "5ca4c8218b698f614d059a0bd7f4d10c2b04eefddf5409ae7acf0ef56b85ea18",
            ),
            (
                "@[a,,b]",
                "4f9e49b579476deaf191a58a18ff9a0ce2ca44e74be9339248dc0f9d9bae6bf2",
            ),
            (
                "@[a,?b]",
                "c89093578749a50307a235951cebbf313ca0656d2acd9edf165dd8b0270fa405",
            ),
            (
                "@[a",
                "93e331fc02ce855b7d9cb4b82534d96ccdcfe15a656a4a202c43c6c45e95546a",
            ),
        ],
    );
}

#[test]
fn the_end_tie_uses_damage_from_earlier_rows_after_normal_parsing_resumes() {
    let mut grammar = ambiguous_final_value();
    grammar["rules"]["root"] = json!({"type":"REPEAT","content":grammar["rules"]["root"]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@[a]@[b]",
                "d941810c120919268117db90518d3d9c8b58c31878522eae15e972b7ba21fa27",
            ),
            (
                "@[a b]@[c]",
                "9926f83b70ceb76f8479eec7fc3265770d5f5b545290397f1cf5abc4b5253c7c",
            ),
            (
                "@[a]@[b c]",
                "f8534adb0e9338dcb7516a03f103921b70cbc0c3101ecfeb6f434a715f782021",
            ),
        ],
    );
}

#[test]
fn merged_returns_use_the_repaired_value_not_the_compiled_slot() {
    let mut grammar = ambiguous_final_value();
    let rules = grammar["rules"].as_object_mut().unwrap();
    for name in ["red", "blue"] {
        let item = rules.remove(&format!("_{name}")).unwrap();
        rules.insert(name.into(), item);
    }
    grammar["conflicts"] = json!([["row", "red", "blue"]]);
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@b[a]",
                "21b3aa7a868a8ea75c2c9978ed4386de7f6f67929d171bae27cd259d6c74028c",
            ),
            (
                "b@[a]",
                "ffc24e79106b2e1b50b0c7a0104f0c102efeab0d05b0339fd2aaac026554072c",
            ),
            (
                "@[a]",
                "fece38c853f733b71b44ee472a12c6628440fc73ddd52c356f47221367d977ab",
            ),
            (
                "@[a b]",
                "5ca4c8218b698f614d059a0bd7f4d10c2b04eefddf5409ae7acf0ef56b85ea18",
            ),
            (
                "@[a",
                "93e331fc02ce855b7d9cb4b82534d96ccdcfe15a656a4a202c43c6c45e95546a",
            ),
        ],
    );
    grammar["rules"]["root"] = json!({"type":"REPEAT","content":grammar["rules"]["root"]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@b[a]",
                "21b3aa7a868a8ea75c2c9978ed4386de7f6f67929d171bae27cd259d6c74028c",
            ),
            (
                "@b[a",
                "21ca06460a133115a191b4ca551ce759a51b523fa1c10a2394f064be579bdc34",
            ),
            (
                "@[a b]@[c]",
                "f12fbc910c80524f572b1b0609c75925d57baf54da1bba75eeff431125f63521",
            ),
            (
                "@[a b]",
                "5ca4c8218b698f614d059a0bd7f4d10c2b04eefddf5409ae7acf0ef56b85ea18",
            ),
            (
                "@[a",
                "ecf68f473542d653a33272571a6b5410d3f2bd3d4c293bbfd7aa940c5089b7cd",
            ),
        ],
    );
}

#[test]
fn inserted_end_with_a_possible_next_row_keeps_the_first_return() {
    let mut grammar = ambiguous_final_value();
    grammar["rules"]["root"] = json!({"type":"REPEAT","content":grammar["rules"]["root"]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@[a b]",
                "5ca4c8218b698f614d059a0bd7f4d10c2b04eefddf5409ae7acf0ef56b85ea18",
            ),
            (
                "@[a",
                "ecf68f473542d653a33272571a6b5410d3f2bd3d4c293bbfd7aa940c5089b7cd",
            ),
            (
                "@[a]@[c",
                "cce7f128d0745b67d21eb5e5b188e424280254110f0e4ac6abaa725caf1ecf7f",
            ),
        ],
    );
}

const NOTE_EXTRA: &str = r#"{
    "name":"vx",
    "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"note"}],
    "rules":{
        "source":{"type":"REPEAT","content":{"type":"SYMBOL","name":"word"}},
        "word":{"type":"PATTERN","value":"[a-z]+"},
        "note":{"type":"SEQ","members":[
            {"type":"STRING","value":"!"},
            {"type":"SYMBOL","name":"word"}
        ]}
    }
}"#;

#[test]
fn a_missing_token_inside_an_extra_keeps_its_error_cost() {
    // Complete dumps from tree-sitter 0.25.10. The missing word that would
    // finish the `note` extra costs 610, so wrapping its '!' in an ERROR
    // (601) wins at EOF.
    assert_caller_recovery(
        NOTE_EXTRA,
        &[
            (
                "a !",
                "cb4ef1633c4816f82b34a72c4b6aa67f5015ff797a110e58be0b477e8bd8c892",
            ),
            (
                "a ! ",
                "da533098c87c0a5cf3b4d41464fb7f10fc90031269fac43236b1f27c76426336",
            ),
            (
                "a ! b c !",
                "1ae148eeb43d0d01305a732e41680060f7022a5fe9d367221fa609db01ded0c9",
            ),
            (
                "a ! b",
                "9574f3382477e3930d17ed4bb7774ad41ee76b0041594559fd567611fd6f34be",
            ),
            (
                "a ! !",
                "b433d59c819469cde063ad0345dce18b93a7472ef539bb4dc551337db2f1eec4",
            ),
            (
                "a !!",
                "7b512d27d454b63a44a03d4091b54fa797e3998e9291d2e2112a8196700e8ae8",
            ),
            (
                "! a b",
                "2b57b8b22ca65611f260c7fc275e9f060084340b0de13e761ebcec175fbf35d9",
            ),
        ],
    );
}

#[test]
fn an_end_inside_an_unfinished_extra_halts_once() {
    // Complete dumps from tree-sitter 0.25.10. The reference halts the
    // paused note once, before its equal-cost return to the root accepts,
    // so the later return wins the tie.
    assert_caller_recovery(
        NOTE_EXTRA,
        &[
            (
                "!",
                "7afd2eb5ec1840a9b92973ea948c2112c9adc38e2104b75f576fe039fd4dfe95",
            ),
            (
                "! a",
                "9d02bd9b55d0bbbb53129dcac9a34883213399338ca21b936be690c48119fb6c",
            ),
        ],
    );
}

#[test]
fn leaving_an_extra_keeps_its_damage_in_the_end_forest() {
    // Full tree-sitter 0.25.10 dumps. An extra with an inserted word
    // still contributes damage after returning to its caller. Compare
    // two unfinished notes with a completed second (or first) note.
    assert_caller_recovery(
        NOTE_EXTRA,
        &[
            (
                "!!",
                "f51f400bab72e5b0f9e5ec56b56441a2dca5999322269bbe11a110969a0d1d4e",
            ),
            (
                "! !",
                "a216a262f6c6ffddf63c1617a897ac3846edf3634b2b5baac677f2a04d6b72c6",
            ),
            (
                "!!a",
                "658f58cf49cec798b2d5a3183632d79ca7908d97c477d578f9c6906ca7694b0e",
            ),
            (
                "!a!",
                "151bfd28c05904d8c599ddfde01e570728ef15f067cca6af91e7cd7cfb6d9fa6",
            ),
        ],
    );
}

#[test]
fn a_comment_beside_a_repaired_final_value_keeps_its_wrapper() {
    let mut grammar = ambiguous_final_value();
    grammar["rules"]["comment"] = json!({"type":"PATTERN","value":"#[a-z]*"});
    grammar["extras"] = json!([
        {"type":"PATTERN","value":" +"},{"type":"SYMBOL","name":"comment"}
    ]);
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@[a b]#c",
                "830964f4961fc1b1bee22d7439213848a91c9f543406c134cbf28f2db0cb7786",
            ),
            (
                "@#c[a b]",
                "eee7c1c02141d419cf733f39a3807462d1613524be91cc80768b86c0a46ab54d",
            ),
        ],
    );
    grammar["rules"]["root"] = json!({"type":"REPEAT","content":grammar["rules"]["root"]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "@[a]@[b c]#c",
                "9c4eea0cdc4bf2e5528881a97c7aab09c283424e090c985456cd8ee9d5505b86",
            ),
            (
                "@[a b]@[c]#c",
                "23a5162fa317f2a571a9be9996c63002d5a36dff0983465f1a877305f6021826",
            ),
        ],
    );
}
