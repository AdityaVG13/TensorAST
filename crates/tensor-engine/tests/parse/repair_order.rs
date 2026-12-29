use super::assert_caller_recovery;
use tensor_json::json;

fn boxed(units: &[&str]) -> tensor_json::Value {
    let mut rules = json!({
        "root":{"type":"SYMBOL","name":"box"},
        "id":{"type":"PATTERN","value":"[ab]"}
    });
    let mut item = json!({"type":"SYMBOL","name":"id"});
    for name in units {
        rules[*name] = item;
        item = json!({"type":"SYMBOL","name":name});
    }
    rules["box"] = json!({"type":"SEQ","members":[
        {"type":"STRING","value":"!"},item,{"type":"STRING","value":";"}
    ]});
    json!({"name":"probe","rules":rules,"extras":[{"type":"PATTERN","value":"[ ]"}]})
}

#[test]
fn transparent_steps_keep_the_original_operand_regardless_of_spelling_or_padding() {
    let cases = [
        (
            "!a;",
            "13d4f0a5577bf6559bcc95a07c8aa6ce8030652fe0e7c4767717a175631cebcb",
        ),
        (
            "!aa;",
            "a956fe37d0fda63d7da7418bbd1b8cca58bb3639e301b6281c2a2d1111f85edd",
        ),
        (
            "!ab;",
            "a956fe37d0fda63d7da7418bbd1b8cca58bb3639e301b6281c2a2d1111f85edd",
        ),
        (
            "!a a;",
            "559a9fd35ae9399b67bb6e302811000cf8d5d8e4b1ff79b52e5e157b57284234",
        ),
        (
            "!a b;",
            "559a9fd35ae9399b67bb6e302811000cf8d5d8e4b1ff79b52e5e157b57284234",
        ),
    ];
    for units in [&[][..], &["_node0"], &["_node0", "_node1"]] {
        assert_caller_recovery(&boxed(units).to_string(), &cases);
    }
}

#[test]
fn a_visible_reduction_before_the_error_changes_the_choice() {
    assert_caller_recovery(
        &boxed(&["node0"]).to_string(),
        &[
            (
                "!a;",
                "050a45b2c06ff65d5e73373516b85140021cda82fe1e4782544648dad3441af5",
            ),
            (
                "!aa;",
                "8284c1eecc19a1ba0c4311458a3393a4d5757680eb9c0750f77343b16aad94ef",
            ),
            (
                "!ab;",
                "8284c1eecc19a1ba0c4311458a3393a4d5757680eb9c0750f77343b16aad94ef",
            ),
            (
                "!a a;",
                "6aeee109e25a89a37c64af3cfe83729a6669b680267468679fbec651f1aa816b",
            ),
            (
                "!a b;",
                "6aeee109e25a89a37c64af3cfe83729a6669b680267468679fbec651f1aa816b",
            ),
        ],
    );
}

#[test]
fn the_first_and_last_slots_belong_to_different_sides_of_the_error() {
    let mut grammar = boxed(&["_node0"]);
    let items = grammar["rules"]["box"]["members"].take();
    let wrapper = grammar["rules"]["root"].take();
    for (outer, inner, hash) in [
        (
            json!([items[0], wrapper]),
            json!([items[1], items[2]]),
            "370e5421001c0949620f2bca116809523925226e6761a492bd52d6231065989c",
        ),
        (
            json!([wrapper, items[2]]),
            json!([items[0], items[1]]),
            "14a7006aff75f85f6c03c283f5c2705f5a24e2f2390aefe7cae85e6a7c3016d5",
        ),
    ] {
        grammar["rules"]["root"] = json!({"type":"SEQ","members":outer});
        grammar["rules"]["box"]["members"] = inner;
        assert_caller_recovery(&grammar.to_string(), &[("!a b;", hash)]);
    }
}

#[test]
fn an_unused_longer_alternative_cannot_pull_a_following_error_into_a_completed_row() {
    let mut grammar = json!({
        "name":"probe", "extras":[{"type":"PATTERN","value":"[ ]"}],
        "rules":{
            "root":{"type":"SEQ","members":[{"type":"SYMBOL","name":"row"},{"type":"STRING","value":";"}]},
            "id":{"type":"PATTERN","value":"[a-z]"},
            "row":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"SYMBOL","name":"id"}]}
        }
    });
    let cases = [
        (
            "!a;",
            "b31f5e646e00d465e08679c3bd04e2470c8677772d7ebfd9dd4cc9f50f4b4367",
        ),
        (
            "!aa;",
            "12fe6d6ac14e583ab735534bd5abd2996325f4df774a5262d8c013908a37ce35",
        ),
        (
            "!ab;",
            "12fe6d6ac14e583ab735534bd5abd2996325f4df774a5262d8c013908a37ce35",
        ),
        (
            "!a a;",
            "50a539fef9e2ffe43a162732d8ea59c13c53831af79298fd559c298a59f96be1",
        ),
        (
            "!a b;",
            "50a539fef9e2ffe43a162732d8ea59c13c53831af79298fd559c298a59f96be1",
        ),
    ];
    assert_caller_recovery(&grammar.to_string(), &cases);
    let short = grammar["rules"]["row"].take();
    let mut long = short.clone();
    long["members"].as_array_mut().unwrap().extend([
        json!({"type":"STRING","value":":"}),
        json!({"type":"SYMBOL","name":"id"}),
    ]);
    grammar["rules"]["row"] = json!({"type":"CHOICE","members":[short,long]});
    assert_caller_recovery(&grammar.to_string(), &cases);
    assert_caller_recovery(
        &grammar.to_string(),
        &[(
            "!a:b;",
            "4d8e4a9505581ed6e2fa0f67faa3cb0adf0ec0a032be189462a0e5b3296c9cd9",
        )],
    );
    grammar["rules"]["root"]["members"][1]["value"] = json!("\n");
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "!a b\n",
                "10e5991afdea18d77d2cb7a6d8c8a6a47455dbf9de1479fffef3daf8b29f3574",
            ),
            (
                "!aa\n",
                "2baa2dcc50a8d37db798f37341d37620ee19f55fbd527eaf668cf58ccd89c8a7",
            ),
            (
                "!a:b\n",
                "65f9c4944b3fe7210630da5c5eab0193588b6145e58ddba262c24e513aec0e69",
            ),
        ],
    );
}

fn check_transparent_slot(
    grammar: &tensor_json::Value,
    name: &str,
    cases: &[(&str, &str)],
) -> tensor_json::Value {
    let wrap = |key: &str| {
        let mut variant = grammar.clone();
        let token = variant["rules"]["root"]["members"][1].take();
        variant["rules"][key] = token;
        variant["rules"]["root"]["members"][1] = json!({"type":"SYMBOL","name":key});
        variant
    };
    assert_caller_recovery(&grammar.to_string(), cases);
    assert_caller_recovery(&wrap("_slot").to_string(), cases);
    wrap(name)
}

#[test]
fn a_second_rejection_reopens_only_the_slot_that_can_take_it() {
    let choice = json!({"type":"CHOICE","members":[
        {"type":"STRING","value":"x"},{"type":"STRING","value":"!"}
    ]});
    let grammar = json!({
        "name":"probe", "extras":[{"type":"PATTERN","value":"[ ]"}],
        "rules":{"root":{"type":"SEQ","members":[
            {"type":"STRING","value":"p"},choice,
            {"type":"CHOICE","members":[{"type":"STRING","value":"~"},{"type":"BLANK"}]}
        ]}}
    });
    let direct = [
        (
            "px!~",
            "e32ab62628c58c9b4ac59dd098c78bfe4ac1d1818d3527968268cf4419fb2609",
        ),
        (
            "p!x~",
            "0a72949465dd386dbe01b90ef69634b660d78c02d39d7ec382d852cb3060c107",
        ),
        (
            "px!~~",
            "7e8b8ca41fa8d9017d73eebe81a3f65d190d5004cc793feae46c6a68dc645b00",
        ),
        (
            "px!~?",
            "6d50b7d00301372b6ff44256d0471401d576562e870d3eda5724b7fb544a01b3",
        ),
        (
            "px!~!",
            "97060f4b24077a8c3ebbbe8137dfdc21ec29757a9fcb935a302104a10be40088",
        ),
    ];
    let mut grammar = check_transparent_slot(&grammar, "unit", &direct);
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "px!~",
                "7d797b3bc18eaf408ce1cfa11848038e41ec71bb346095c84316d3902dcb86c9",
            ),
            (
                "pxx~~",
                "e6a10f543a0706ee7b0228ac51c60ade26e0b3736ac50548883b4eb90825b1f4",
            ),
            (
                "px!~ ~",
                "d5e43b6a88b4632f3eeb297845047393c3e9b8b437786f3cc9a75ab9e0c9634e",
            ),
            (
                "px!~>",
                "378da8c7727ce1dcb28f1b18d2cf385743e25aef98b6a8535d92221d4c6ab7ed",
            ),
            (
                "px!~!",
                "621ad298ec5881de5fc4df94b1e1596d64a1e9e8cddc2a203238e3e140b0e0d9",
            ),
        ],
    );
    grammar["rules"]["root"]["members"][2]["members"][1] = json!({"type":"STRING","value":">"});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "px!~>",
                "4d09c3de37d2f03fbd2f27fafb833d52c8ff5a966f92711440b635271eebe30f",
            ),
            (
                "px!~?",
                "378da8c7727ce1dcb28f1b18d2cf385743e25aef98b6a8535d92221d4c6ab7ed",
            ),
        ],
    );
}

#[test]
fn successive_returns_follow_the_same_public_position() {
    let token = json!({"type":"CHOICE","members":[
        {"type":"STRING","value":"a"},{"type":"STRING","value":"b"}
    ]});
    let grammar = json!({
        "name":"probe", "extras":[{"type":"PATTERN","value":"[ ]"}],
        "rules":{"root":{"type":"SEQ","members":[
            {"type":"STRING","value":":"},token,
            {"type":"CHOICE","members":[{"type":"STRING","value":","},{"type":"STRING","value":";"}]},
            {"type":"STRING","value":"."}
        ]}}
    });
    let direct = [
        (
            ":ab,b,.",
            "6484d7c2ab0e66f494602faa60f9db4099b58cfe140103f7b003f242c31faf46",
        ),
        (
            ":ab,b,a,.",
            "c29d6fe2287a7469ae828e01bd6c87b227737ec2219e043326385d34d4232c8e",
        ),
        (
            ":ab,b,b,,.",
            "ad23ac0c90f69082950d5b4d23741a48c9cb9bd670b2a1fb736c2b215462185d",
        ),
        (
            ":ab,b,a,;.",
            "c1359d58b9d3eda4cdd28f6461eb6033f72c2375fe7ccbb2b72ea33ed0cbf854",
        ),
    ];
    let grammar = check_transparent_slot(&grammar, "atom", &direct);
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                ":ab,b,.",
                "1afafd11089cd8d48d87393a54f7c97956ed4143edda2ac486609531569b1c87",
            ),
            (
                ":ab,b,a,.",
                "b333afe6eb5548edcf2e45d7b4bd7bef0809684abaed516e8c6faf14b593b345",
            ),
            (
                ":ab,b,b,,.",
                "57a6230c5f4d2664ed9a4d296366e110bbff049d24353d646f7d6718c954f53d",
            ),
            (
                ":ab,b,a,;.",
                "d4199450777e091e46777f2a7035d688ab0f46376076e1a199a4792f82360ed2",
            ),
        ],
    );
}

#[test]
fn a_nested_suffix_does_not_reopen_the_outer_choice() {
    let mut grammar = json!({
        "name":"probe", "extras":[{"type":"PATTERN","value":"[ ]"}],
        "rules":{
            "root":{"type":"CHOICE","members":[
                {"type":"SYMBOL","name":"clause"},{"type":"STRING","value":"!"}
            ]},
            "value":{"type":"SEQ","members":[
                {"type":"STRING","value":"b"},{"type":"STRING","value":"."},{"type":"STRING","value":"c"}
            ]},
            "clause":{"type":"SEQ","members":[
                {"type":"STRING","value":"a"},{"type":"STRING","value":"x"},{"type":"SYMBOL","name":"value"}
            ]}
        }
    });
    assert_caller_recovery(
        &grammar.to_string(),
        &[(
            "ax xb!",
            "f5ad438afba92f510f931e59062046783bfe7f177faeb4ea50bb3a367d14c7c7",
        )],
    );
    let longer = grammar["rules"]["value"].take();
    grammar["rules"]["value"] =
        json!({"type":"CHOICE","members":[{"type":"STRING","value":"b"},longer]});
    grammar["rules"]["root"]["members"][0] = json!({"type":"SEQ","members":[
        {"type":"SYMBOL","name":"clause"},{"type":"STRING","value":";"}
    ]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "axxb?",
                "b83819457048f1cee3a2def681c519e10bc420f021b9e49c3ac1289ceaf70987",
            ),
            (
                "ax xb!",
                "ae310e7d6b51d523fb416572ea4136519045b7ba26ba92385ae2691e71698098",
            ),
            (
                "axxbb",
                "e4d121fee829c7e5d9d8eb1ca6d87dbb596a64e7e96a1811620d15ba01121819",
            ),
            (
                "axxb;",
                "736f41cb627515324a9ec6db27012b53d5224cb226ea05e7a24ff5d7d546c854",
            ),
        ],
    );
}

#[test]
fn nested_followers_close_the_single_value_before_repair() {
    let label = json!({"type":"SYMBOL","name":"label"});
    let value = json!({"type":"SYMBOL","name":"_value"});
    let atom = json!({"type":"SYMBOL","name":"_atom"});
    let grammar = json!({"name":"probe","rules":{
        "root":value,
        "_value":atom,
        "_atom":{"type":"CHOICE","members":[
            {"type":"SYMBOL","name":"term"},
            {"type":"SEQ","members":[{"type":"STRING","value":"("},value,{"type":"STRING","value":")"}]},
            {"type":"SEQ","members":[label,{"type":"STRING","value":":"},label]},
            {"type":"SYMBOL","name":"args"},
            {"type":"SYMBOL","name":"pair"}
        ]},
        "term":label,
        "label":{"type":"PATTERN","value":"[a-z]+"},
        "pair":{"type":"SEQ","members":[atom,label]},
        "args":{"type":"SEQ","members":[
            {"type":"STRING","value":"~"},value,{"type":"STRING","value":","},value,{"type":"STRING","value":"!"}
        ]}
    },"extras":[{"type":"PATTERN","value":" +"}]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "a)b",
                "190e71c81c577c9a36c9f74127fee7c9e4f854dada18e71beaf80b10d62fd993",
            ),
            (
                "a,b",
                "0d1c5737ca429bf708f1f5eda9fe4af0e3e9ea611b02747ac8db428f9477c7b7",
            ),
            (
                "a b",
                "f7d693509b05e08f1cd3de19d778b5aa07d465df4cdd03b436ccae2f2c38305d",
            ),
            (
                "(a) b",
                "66d3617f54e8a3d839c771226654e8580570c31842ac70f894cdc3ca526bc40f",
            ),
            (
                "~a,b!",
                "522ff9564de1ae8a0b783c17635a6a5dec036ed5c02d211aa845cb12891ba1e6",
            ),
            (
                "(a,b)",
                "1fa1ce650566a588ee12e8d28cffb40243f1f46b7622f9af7588c1431b96b60c",
            ),
        ],
    );
}

#[test]
fn returning_over_a_pending_error_counts_its_boundary_once() {
    let grammar = |name: &str| {
        json!({"name":"probe","rules":{
        "root":{"type":"SYMBOL","name":"_value"},
        "_value":{"type":"CHOICE","members":[
            {"type":"SYMBOL","name":"item"},
            {"type":"SEQ","members":[
                {"type":"STRING","value":"("},{"type":"SYMBOL","name":"_value"},{"type":"STRING","value":")"}
            ]}
        ]},
        (name):{"type":"PATTERN","value":"[a-z]+"},
        "item":{"type":"SYMBOL","name":name}
    },"extras":[{"type":"PATTERN","value":" +"}]}).to_string()
    };
    assert_caller_recovery(
        &grammar("_name"),
        &[
            (
                "aaaa)b",
                "3357969ac34ab4cc0545bc50718aec11834ef17af1f1becc561a9d7520d11f7a",
            ),
            (
                "aaaa)bb",
                "14282bfe3e304e6ec7d3a117bf009b8ac7052ab3da699667212971ce5a02f4c8",
            ),
            (
                "abc)z",
                "4c3e91fbd1badbec678e5b1b4bac340002d0dce4211ab69398a34fb5638b65a9",
            ),
            (
                "(a))b",
                "31b670ec8b88dbdb7ff167001a3a069093d0e40b54f635e4c0eb15189a29c53d",
            ),
        ],
    );
    assert_caller_recovery(
        &grammar("name"),
        &[
            (
                "aaaa)b",
                "58e7d1921439f022dd054f0b9c6ebcc73567c8e98b9bb4f230fc4557f8260629",
            ),
            (
                "(a))b",
                "36bfe63b2444ed4f4292e693c1e994133682b6cd21e6c2448169c221752f3549",
            ),
        ],
    );
}

#[test]
fn forced_reductions_may_revisit_a_state_above_a_shorter_stack() {
    let grammar = r#"{
        "name":"probe","extras":[],"rules":{
            "root":{"type":"SEQ","members":[
                {"type":"STRING","value":"<"},{"type":"STRING","value":"["},{"type":"SYMBOL","name":"_v"},
                {"type":"STRING","value":"]"},{"type":"STRING","value":">"}
            ]},
            "_v":{"type":"CHOICE","members":[{"type":"SYMBOL","name":"prefix"},{"type":"SYMBOL","name":"digit"}]},
            "prefix":{"type":"SEQ","members":[{"type":"STRING","value":"!"},{"type":"SYMBOL","name":"_v"}]},
            "digit":{"type":"SYMBOL","name":"_n"},
            "_n":{"type":"PATTERN","value":"[0-9]"}
        }
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "<[!!!1",
                "f227904372d15d7bc3446f596784b6078162bc0f5e268107fc47a1052dfa701b",
            ),
            (
                "<[!!!!1",
                "e221d0beb4ed5e31155435a916acc9d09c6a47c9988c7316efaf7f92d1ebc191",
            ),
            (
                "<[!!!!!!!1",
                "14e161e27629eb230d6921ddaeff7cac5392d0e0e0a5f65319b238c6bd99d1c5",
            ),
            (
                "<[!!!!!!!!1",
                "d85c4bf268f4ea020f56e6880ee1b0e78d0804e480c0dd07600351cb9babe9df",
            ),
            (
                "<[!!!!1]>",
                "5e0f49415779ba3c263f87374ad7a173581bc4680807796d8b679e6809d60c20",
            ),
        ],
    );
}

#[test]
fn inlining_a_separator_does_not_change_the_cost_of_the_next_repair() {
    const PAIRS: &str = r#"{
        "name":"pairs",
        "rules":{
            "root":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"SYMBOL","name":"word"}]},
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"part"},
                    {"type":"REPEAT","content":{"type":"SEQ","members":[
                        {"type":"SYMBOL","name":"_gap"},{"type":"SYMBOL","name":"part"}]}}]}]},
            "word":{"type":"PATTERN","value":"[a-z]+"},
            "part":{"type":"SEQ","members":[{"type":"SYMBOL","name":"name"},
                {"type":"STRING","value":":"},{"type":"SYMBOL","name":"count"}]},
            "name":{"type":"PATTERN","value":"[a-z]"},
            "count":{"type":"PATTERN","value":"[0-9]"},
            "_gap":{"type":"CHOICE","members":[{"type":"STRING","value":","},{"type":"STRING","value":"|"}]}
        },
        "extras":[{"type":"PATTERN","value":" +"}]
    }"#;

    let cases = [
        (
            "a:12, b 3, c:4",
            "e60e8022bc87ce56a227af4772c439cdf3a475bec41a32428f8755e4cc617825",
        ),
        (
            "a:1, b 3, c:4",
            "01266847d26e193cb8d2d7eab31ab169a51a122e6a4c66ac39b0278fb181d1a3",
        ),
        (
            "a:12, b 3 c:4",
            "94b8143c064642e08f13897535f1bf219b95fb6c609e06647a6d992e45e28da4",
        ),
        (
            "a:1,b:2,c:3",
            "83747f803e1abf5e3b796c5a05cf9bae6d62338748f2246258889ae3cb8c45dd",
        ),
    ];
    assert_caller_recovery(PAIRS, &cases);
    let inline = PAIRS.replacen('{', r#"{"inline":["_gap"],"#, 1);
    assert_caller_recovery(&inline, &cases);
}

#[test]
fn a_duplicate_closer_keeps_the_earlier_reading_across_the_next_row() {
    let section = json!({"type":"SYMBOL","name":"section"});
    let word = json!({"type":"SYMBOL","name":"word"});
    let row = json!({"type":"SEQ","members":[word,{"type":"STRING","value":"/"},
        {"type":"CHOICE","members":[section,{"type":"SYMBOL","name":"link"}]}]});
    let group = json!({"type":"SEQ","members":[{"type":"STRING","value":"{"},
        word,{"type":"STRING","value":"="},word,{"type":"STRING","value":"}"}]});
    let root = json!({"type":"REPEAT1","content":{"type":"SYMBOL","name":"row"}});
    for (mut rules, one, two) in [
        (
            json!({"root":root,"row":row,"section":group,"link":section}),
            "f9f14bcbc2e276dae156bb265170afc85a4ba3aa6eea4b5d454136babd741c9f",
            "bbdc89969debdf806c088ca0c25e9ac320728d571fcb005d8de10fc7a55e370f",
        ),
        (
            json!({"root":root,"link":section,"row":row,"section":group}),
            "db423ea0fdeccf308d4eda3dbb70590fb7b3a256760dfe1f1dd6613806f4734b",
            "6600bfec786c2021d9a28d3b2b75845c94ee8ca56957ca369729643602c76dda",
        ),
    ] {
        rules["word"] = json!({"type":"PATTERN","value":"[a-z]+"});
        let grammar = json!({"name":"probe","rules":rules,"conflicts":[["row","link"]],
            "extras":[{"type":"PATTERN","value":"[ \t]+"}]});
        assert_caller_recovery(
            &grammar.to_string(),
            &[("a/{x=y}}", one), ("a/{x=y}}a/{x=y}", two)],
        );
    }
}

#[test]
fn an_extendable_list_keeps_its_finished_item_before_a_stray_ending() {
    let row = json!({"type":"SYMBOL","name":"row"});
    let grammar = |root| {
        json!({"name":"probe","rules":{
            "root":root,
            "row":{"type":"SEQ","members":[
                {"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}
            ]},
            "word":{"type":"PATTERN","value":"[a-z]+"}
        },"extras":[{"type":"PATTERN","value":" +"}]})
        .to_string()
    };
    assert_caller_recovery(
        &grammar(json!({"type":"REPEAT1","content":row})),
        &[
            (
                "a;",
                "45a59e88ae12f6a91f9fc7c3ca516d06e18950427ac19306f229bead56769d6c",
            ),
            (
                "a;;",
                "04073283216889078eec035e3f29da037a622a3d9de56c7c9738434177f9a0ce",
            ),
            (
                "a@;;",
                "1ff6a83e46b3b7359636dd2611d17435f8806098fab69189ad3a6d9468d17eb1",
            ),
            (
                "a; ;",
                "dc311e8f4029383b9312945a2f9fbd1ffba20d149c6fbd8839df1c43dc23cb93",
            ),
            (
                "a;;b;",
                "bb0b3cd43b970052c0540159b9dccbaff570de22e001a7b0d03e5c1ea0206094",
            ),
            (
                "a; b;;",
                "17f59cb1369a98fcca56dbfdda21aba14cdcefc9b354fa2a606bed6624797a25",
            ),
        ],
    );
    assert_caller_recovery(
        &grammar(row),
        &[
            (
                "a;",
                "45a59e88ae12f6a91f9fc7c3ca516d06e18950427ac19306f229bead56769d6c",
            ),
            (
                "a;;",
                "577919affef722325a19c15d4f2f13aba760421c694309432bda4375d031d198",
            ),
            (
                "a@;;",
                "54e3217ddf23e09650d87e51d0975462856f66120d509bf26973ef1dd7ffcec1",
            ),
            (
                "a; ;",
                "937608e2e8810ded268623997535f096eb2c5513b4799aea11644101b978ceb4",
            ),
        ],
    );
    assert_caller_recovery(
        r#"{
            "name":"probe","rules":{
                "root":{"type":"REPEAT1","content":{"type":"SEQ","members":[
                    {"type":"SYMBOL","name":"word"},{"type":"STRING","value":"="},
                    {"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}
                ]}},
                "word":{"type":"PATTERN","value":"[a-z]+"}
            },"extras":[{"type":"PATTERN","value":" +"}]
        }"#,
        &[
            (
                "a=b;",
                "1dce5bec4daf17912cb4b850fc154e706ab76c6a719f57097faa3dc32e3a407d",
            ),
            (
                "a=b;=c;",
                "d0e54c3d6dddef084c84c9f369ffbfd74adef96c8c813624818f6063917bab98",
            ),
            (
                "a=b;c=d;",
                "7619656e05812160b2f359dcafc0d2279a66f666797e87f7d216de2ed29b4a35",
            ),
        ],
    );
}

#[test]
fn a_rejected_follower_does_not_invalidate_the_shared_prefix() {
    let mut grammar = json!({"name":"probe","rules":{
        "root":{"type":"REPEAT","content":{"type":"SYMBOL","name":"_entry"}},
        "row":{"type":"SEQ","members":[
            {"type":"SYMBOL","name":"id"},
            {"type":"CHOICE","members":[{"type":"SYMBOL","name":"tag"},{"type":"BLANK"}]}
        ]},
        "id":{"type":"PATTERN","value":"[0-9]+"},
        "tag":{"type":"STRING","value":"x"},
        "_entry":{"type":"CHOICE","members":[
            {"type":"SYMBOL","name":"row"},{"type":"SYMBOL","name":"tag"},
            {"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"STRING","value":")"}]}
        ]}
    },"extras":[{"type":"PATTERN","value":" +"}],"conflicts":[["row"]]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "1x",
                "d136e977ab66f35f1292e860583032e898ad940614244aeefe74ffc83db97158",
            ),
            (
                "1x)",
                "d797bb6dbe26aeb155c5ec84c85e828c8575a1a190b2041e603e0def9c1bbd9c",
            ),
            (
                "1x )",
                "9f8eec719408e0aa5de8e5d325c476795536da773b0b62247f673f66c4db3e2c",
            ),
            (
                "1x)2x",
                "3f142f9f328035b976bf6dbc0d022d5a29d55b1e6f39056dc0beda365dedd1fa",
            ),
            (
                "1x$",
                "53c81d763e3fca75da7a57fb1ecb04a060e75e1d9b803b0571772055e7ee6fe9",
            ),
            (
                "1x()",
                "3c57154d22ce3bd7ce015d690f607d0834ed83f352b330432d5a332fd21e56eb",
            ),
        ],
    );
    grammar["rules"]["tag"] = json!({"type":"SEQ","members":[
        {"type":"STRING","value":"x"},{"type":"STRING","value":";"}
    ]});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "1x;",
                "75ace9d06c8991084d07b536b3d80c567ca3c20185801b3519867d3cabfedb69",
            ),
            (
                "1x;)",
                "92e8fa1fa54c4c3f9eccf97b517c636307384eec9853ee9e5ed5cb1fa4225456",
            ),
            (
                "1x; )",
                "f9fd27ce9a81f9d1bce0793a4fdf9ad283f7b1d746688c8aa4a0692dce5c22e9",
            ),
            (
                "1x;)2x;",
                "ef9a03cc955396597e88b4f684185375df058c2ff5acc5e24ae036cf470271dc",
            ),
            (
                "1x;$",
                "28a1f44e352079f25a496bd64e865b1893cd4eb09195d3cb003ef30792ea5dfb",
            ),
            (
                "1x;()",
                "6a5e7fce326d36bfd91f0e6c9f9e51a2ff7ef064108df35e9e5a7cd593f03052",
            ),
        ],
    );
    grammar["rules"]["letter"] = json!({"type":"STRING","value":"x"});
    grammar["rules"]["tag"] = json!({"type":"SYMBOL","name":"letter"});
    assert_caller_recovery(
        &grammar.to_string(),
        &[
            (
                "1x",
                "1554c7aef903281722bc03261e9bdb7b9a7673bb2c4cda461d90ce135342e326",
            ),
            (
                "1x)",
                "0223f2c4e0235d136750d06908082646a8d0a4b2e918ee2725e6e9312b49c8c5",
            ),
            (
                "1x )",
                "b77daf5e2dcb9d96f2f8607feb580c8ddea179174bfbfaee047d22444d68753d",
            ),
        ],
    );
}
