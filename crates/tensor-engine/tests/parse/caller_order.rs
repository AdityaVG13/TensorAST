use super::assert_recovery_dumps;
use crate::parse::{assert_cached_dumps, compile_grammar_json, Grammar};

fn assert_caller_recovery(grammar: &str, cases: &[(&str, &str)]) {
    assert_scanner_recovery(grammar, None, cases);
}

fn assert_scanner_recovery(grammar: &str, scanner: Option<&str>, cases: &[(&str, &str)]) {
    let (compiled, loaded) = crate::parse::compile_pair(grammar, scanner);
    for language in [&compiled, &loaded] {
        for &(source, expected) in cases {
            let bytes = source.as_bytes();
            let dump = tensor_engine::dump::dump2(&tensor_engine::parse::parse(language, bytes));
            assert_eq!(
                crate::parse::sha256_hex(&dump),
                expected,
                "{source:?}\n{dump}"
            );
            crate::parse::recovery_gates::assert_fuel_edges(language, bytes, &dump);
        }
    }
}

#[path = "coincident_error_tokens.rs"]
mod coincident_error_tokens;
#[path = "contained_words.rs"]
mod contained_words;
#[path = "eof_choice.rs"]
mod eof_choice;
#[path = "error_row_extras.rs"]
mod error_row_extras;
#[path = "finished_summary_depth.rs"]
mod finished_summary_depth;
#[path = "quote_tail.rs"]
mod quote_tail;
#[path = "recovery_boundaries.rs"]
mod recovery_boundaries;
#[path = "repair_order.rs"]
mod repair_order;
#[path = "word_overlap.rs"]
mod word_overlap;

#[test]
fn a_direct_literal_outweighs_an_empty_error_only_opener() {
    let grammar = r##"{
        "name":"groups",
        "rules":{
            "document":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"["},
                    {"type":"SYMBOL","name":"key"},
                    {"type":"STRING","value":"="},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"value"},{"type":"SYMBOL","name":"key"}]},
                    {"type":"STRING","value":"]"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"("},
                    {"type":"SYMBOL","name":"key"},
                    {"type":"STRING","value":")"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"@"},
                    {"type":"SYMBOL","name":"tag"},
                    {"type":"STRING","value":";"}
                ]},
                {"type":"SEQ","members":[
                    {"type":"STRING","value":"!"},
                    {"type":"SYMBOL","name":"_text"},
                    {"type":"STRING","value":"#"}
                ]}
            ]},
            "key":{"type":"PATTERN","value":"[a-z]+"}
        },
        "externals":[{"type":"SYMBOL","name":"tag"},{"type":"SYMBOL","name":"_text"},{"type":"SYMBOL","name":"value"}],
        "extras":[{"type":"PATTERN","value":"\\s"}]
    }"##;
    let scanner = r#"{
        "version":1,
        "heredocs":[{"prefixes":[""],"empty_name":true,"name_class":"[A-Z]"}],
        "tokens":[
            {"external":"value","primitive":"literal","text":"~","skip":"space"},
            {"external":"tag","primitive":"heredoc","phase":"open","skip":"space","recovery":true,"context":{"pending_heredoc":false}},
            {"external":"_text","primitive":"pattern","pattern":".","skip":"space","recovery":true,"context":{"pending_heredoc":true}}
        ]
    }"#;
    assert_scanner_recovery(
        grammar,
        Some(scanner),
        &[
            (
                "[p)=v]",
                "2a371d545443e303d21177d3ef9ed21ab2b8a99ccdd575e20221c1f6d4e5d2a3",
            ),
            (
                "[p ) =v]",
                "2d4fbc12fd64c0fc1faf41153e71758fcb4cc1747310df787fa4bb53e84c2023",
            ),
            (
                "(p])",
                "92690fd04f094193acff1e2f23cd83c70bc32ed81ea0cc9dc8dde674895d8252",
            ),
            (
                "(p=)",
                "4580f4c9cb868367f96298ff781814bda6d17616454d6db9aeb53e92410d9f5e",
            ),
            (
                "[p)=~]",
                "75985aa6e5b7e12edf54b12f55b0ff113e88a3f522094c32f6edaa17ad1d988a",
            ),
            (
                "[p ) = ~]",
                "5b76a493f1de382b04f220a600567f723a325ec3b68e74dc7aa9864b706d6e07",
            ),
            (
                "[p) = @]",
                "df60301b6e372117816f8487776d594b4d176401f6557a5621a699d9d0c71036",
            ),
            (
                "[p=~]",
                "aa5b77e5146ac820c7c87ad1098cac08ee164fde76a086c9c0ba0740456fd3f1",
            ),
            (
                "[pZ=v]",
                "23ada14d496cd243e78be9a965d5b6e574ca45f310d1b61e3ed0dd0cce3c3426",
            ),
            (
                "[p=v]",
                "a549c96d17b5128b9f5a5c8bb013b1777f5f047976b0e855727edfced6c3b3f5",
            ),
            (
                "@;",
                "acbbfdfc74c0b493b51d59f8793a2ecf6581089cebca34faa0607833fe2e31f6",
            ),
            (
                "@A;",
                "0e266d72e42312e0814977a173b5bde142fad8e5a3e4f87cfde9ff5c0c572544",
            ),
        ],
    );
}

#[test]
fn midstream_return_preserves_the_right_caller() {
    let grammar = r#"{
        "name":"probe",
        "extras":[{"type":"PATTERN","value":"[ \t\n]+"}],
        "rules":{
            "prog":{"type":"REPEAT","content":{"type":"SYMBOL","name":"item"}},
            "item":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"core"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"b"},{"type":"SYMBOL","name":"core"},{"type":"STRING","value":"."}]}
            ]},
            "core":{"type":"STRING","value":"x"}
        }
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "a x; b x.",
                "77b0abebcdd3d285be1de3a0d5e20fd61ebb630aa20547be3e401a48e48d1018",
            ),
            (
                "a x. b x.",
                "315d01f022d74d302edb3f9e54bf97e85ade1f5b2dddf08a2786f0cee1dc86aa",
            ),
            (
                "a x b x.",
                "e424035a83eb678c1c20980e3415f3278813a6f0d0263ccca364914f74beceaf",
            ),
            (
                "a x;; b x.",
                "53ac866f0195bf86fedea4b1216a5030b7e57c30f176aae48312ad3e7552c4b8",
            ),
        ],
    );
}

#[test]
fn completed_returns_do_not_reorder_a_previously_damaged_group() {
    let grammar = r#"{
        "name":"probe",
        "rules":{
            "root":{"type":"REPEAT","content":{"type":"SYMBOL","name":"stmt"}},
            "stmt":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"expr"},{"type":"STRING","value":";"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"SYMBOL","name":"expr"},{"type":"STRING","value":"}"}]}
            ]},
            "expr":{"type":"CHOICE","members":[
                {"type":"SYMBOL","name":"id"},
                {"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"SYMBOL","name":"expr"},{"type":"STRING","value":")"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"@"},{"type":"SYMBOL","name":"expr"}]}
            ]},
            "id":{"type":"PATTERN","value":"[a-z]+"}
        },
        "extras":[{"type":"PATTERN","value":"\\s+"}]
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "{a@?(b)}}c;",
                "d5b8859e430ba1eebaecd444380028260d4b9a73336f73cb0aac613b8b522079",
            ),
            (
                "{a@;(b)}}c;",
                "30167ed5acda3a2340daaf7b26b99440159358eb9397d5c0e25a6fe2f10adad1",
            ),
        ],
    );
}

#[test]
fn rejected_follower_keeps_the_observed_token_across_a_shared_reduction() {
    let mut grammar = serde_json::json!({
        "name":"probe", "word":"word",
        "rules":{
            "root":{"type":"REPEAT","content":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"c"},{"type":"SYMBOL","name":"group"},{"type":"SYMBOL","name":"other"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"group"},{"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"}"}]}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"b"},{"type":"SYMBOL","name":"group"},{"type":"SYMBOL","name":"word"}]},
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]}
            ]}},
            "group":{"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"SYMBOL","name":"value"},{"type":"STRING","value":")"}]},
            "word":{"type":"PATTERN","value":"[xyz]+"},
            "comment":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"STRING","value":"%"}]},
            "value":{"type":"CHOICE","members":[{"type":"STRING","value":"0"},
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]},
                {"type":"SYMBOL","name":"group"}]},
            "other":{"type":"PATTERN","value":"[wxyz]+"}
        },
        "extras":[{"type":"PATTERN","value":"\\s+"},{"type":"SYMBOL","name":"comment"}]
    });
    for (swap, expected) in [
        (
            false,
            "d54faafc330077376bcffe0e21611a875fcd7a2e619b506e4bf75e4160366d04",
        ),
        (
            true,
            "4d2e31c3e2fff8ebab3067bd1d1760b96df77db2c10f1f44826c996af8737c9a",
        ),
    ] {
        if swap {
            grammar["rules"]["root"]["content"]["members"]
                .as_array_mut()
                .unwrap()
                .swap(0, 2);
        }
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                ("a(0)y;){}", expected),
                (
                    "a(0){}",
                    "0aefe7e6e4a686b5c0ede57fa0e4bade2f281a9be6c50cd9d5a28f416f3ee9ea",
                ),
                (
                    "b(0)y",
                    "56dbdd3b1399c311b0c69167e9e7963cf410c9adf8fa283a730316b5d535879e",
                ),
            ],
        );
    }
}

#[test]
fn rejected_follower_does_not_fold_across_a_recursive_error_boundary() {
    let grammar = r##"{
        "name":"probe",
        "rules":{
            "root":{"type":"SEQ","members":[
                {"type":"STRING","value":"("},{"type":"SYMBOL","name":"expr"},
                {"type":"STRING","value":")"},{"type":"STRING","value":";"}]},
            "expr":{"type":"CHOICE","members":[
                {"type":"SYMBOL","name":"head"},
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"head"},{"type":"SYMBOL","name":"args"}]},
                {"type":"SEQ","members":[{"type":"SYMBOL","name":"head"},{"type":"SYMBOL","name":"expr"}]}]},
            "args":{"type":"SEQ","members":[
                {"type":"STRING","value":"("},{"type":"SYMBOL","name":"expr"},{"type":"STRING","value":")"}]},
            "head":{"type":"SYMBOL","name":"id"},
            "id":{"type":"PATTERN","value":"[a-z]+"},
            "comment":{"type":"SEQ","members":[{"type":"STRING","value":"#"},{"type":"STRING","value":"%"}]}
        },
        "extras":[{"type":"PATTERN","value":"\\s+"},{"type":"SYMBOL","name":"comment"}]
    }"##;
    assert_caller_recovery(
        grammar,
        &[
            (
                "(a b; c(d); e f);",
                "cd2248b16ca02c0058fbf17c8816f9375dcf4cda4ee1d7656757e83f74d523c7",
            ),
            (
                "(a b; c(d) e f);",
                "dcd55953681c79639f3bf6cce682b2c20f571cea797f862f3452847d9a0daac7",
            ),
            (
                "(a b c(d));",
                "8c9190b40cad024fd94141956da8f4d9880a3511c6f2b7e74f599dc0eeff306f",
            ),
            (
                "(a b; c(d));",
                "b67bdc32598145b1b76089afc204cb1a29275dd2eede9e4ca4f03df7d9a51b3a",
            ),
        ],
    );
}

#[test]
fn rejected_follower_preserves_a_distinct_nested_receiver() {
    assert_cached_dumps(
        Grammar::Perl,
        &[
            (
                "if (1) foo();",
                "080e4240c4c2722000b42ffd226e48b906fbab0d701ebf85d99ff7c26a7b7833",
            ),
            (
                "if (1) foo ) {}",
                "6d3e1d5ced6766bb4c346d3b8a4eb5d2a7e7edcb82407da57bcd89fb4d11e30a",
            ),
            (
                "if (a b; c(d); e f",
                "2d35d08074c5d62f9b45779df52ece47edcd0483e0853551a47e967e8ce4ec22",
            ),
            (
                "if (1) {}",
                "948b58c20be7af31663c4b0f67ab24c32dc9560e2e0b1796694f1ed7dcc9c3a0",
            ),
        ],
    );
}

#[test]
fn equivalent_eof_reductions_follow_grammar_precedence() {
    // Full trees from the pinned Haskell oracle. The final word can start
    // a pattern guard or finish a boolean guard. A real delimiter decides
    // normally, and a multi-token expression keeps its completed handle.
    assert_cached_dumps(
        Grammar::Haskell,
        &[
            (
                "f x | y",
                "78e2bd65443206b7ea4a7153f76cd78d7648feb57dbf69e9d2ff6e3bfd25f50a",
            ),
            (
                "f x | y, z",
                "748ac8004ef8b3f95c30fa76cc364400c578d2d64bbf187a89ed4e99eb857723",
            ),
            (
                "f x\n  | k = 1\n  | otherwise ",
                "ec774c115544ae28f76503c53074350a093804444a944ccad85071efdb6c0428",
            ),
            (
                "f x | x = 1",
                "5a542778bf72877abe4a661c46780054c4aa6eb55f01a7b5486230eda1422349",
            ),
            (
                "f x | y > z",
                "e4a36711e15b18825719b1cc98daa1601507117beab3e33ffaee55c15cc41ccc",
            ),
        ],
    );
}

#[test]
fn a_cheaper_word_return_can_share_the_insertion_state() {
    // ta-oracle-new a29d1592. The real operator can continue after the
    // extra word is discarded. A complete infix operand needs no repair.
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            (
                "fun f(){ a z y = x }",
                "3b076f3c83c1a446e721f1421871b816d575f0f836b982efd8432603833fd654",
            ),
            (
                "fun f(){ a z = x }",
                "96369522a0a909617f41d6ddb47b16adb51071c77fee054b91f326ad83ea83a1",
            ),
            (
                "fun f(){ a z == x }",
                "b02178b944a8aa7c46abce13bc0e4ab2a3dbc3dfdc8a03fc3f76138c8c164b39",
            ),
            (
                "fun f(){ a abcdefghi = x }",
                "891b0f11aa2414bfb8d53ddafd47c87fe3273a2e7f9cdb762bd7c1087a3f0bc1",
            ),
            (
                "fun f(){ a /*x*/ z = x }",
                "285edbe2b1500c3b0fcd17f816f4d4f74aa96f55c43e94c2e04a290d8fdfa74a",
            ),
        ],
    );
}

#[test]
fn eof_repairs_keep_an_observed_end_through_padding() {
    let records = compile_grammar_json(
        r#"{
            "name":"record_recovery_probe",
            "extras":[{"type":"PATTERN","value":"\\s"}],
            "rules":{
                "source":{"type":"SEQ","members":[
                    {"type":"REPEAT","content":{"type":"SEQ","members":[
                        {"type":"SYMBOL","name":"record"},{"type":"STRING","value":"\n"}]}},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"record"},{"type":"BLANK"}]}]},
                "record":{"type":"SEQ","members":[
                    {"type":"STRING","value":"record"},{"type":"SYMBOL","name":"label"},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"body"},{"type":"BLANK"}]}]},
                "body":{"type":"SEQ","members":[{"type":"STRING","value":"{"},
                    {"type":"CHOICE","members":[{"type":"SEQ","members":[
                        {"type":"SYMBOL","name":"value"},{"type":"STRING","value":";"}]},
                        {"type":"BLANK"}]},{"type":"STRING","value":"}"}]},
                "value":{"type":"PATTERN","value":"[0-9]+"},
                "label":{"type":"PATTERN","value":"[a-z]+"}
            }
        }"#,
        None,
    )
    .unwrap();
    // CLI 0.25.10 ABI 14, oracle a29d1592. The first repair returns to
    // the record header. The second inserts a closer. Only an observed
    // real closer lets the ordinary separator enter the tree.
    assert_recovery_dumps(
        &records,
        &[
            (
                "record b {}\n ",
                "1361b8ada1a6fc4f5a3f70f677456e19e95937b467f0f9a54fd2b5be34502d31",
            ),
            (
                "record b {\n ",
                "081e1ceb7ba16c9486805c0f338e79b160e6b28b586a774ac09c228efb8f8c99",
            ),
            (
                "record b {7;\n ",
                "18fbc5eb131e04614e4f9353660a5806e0bb371d2e07b374911195c0caac6400",
            ),
        ],
    );
    // ta-oracle-old 065dd3d4. An already shifted statement newline remains
    // syntax. The nested empty block and explicit semicolon leave padding.
    assert_cached_dumps(
        Grammar::GoV0_20_0,
        &[
            (
                "package p\nfunc f() {\n  x\n",
                "6a80dd0aeecb8d5bc95d359c50d1c194f85d973ae47273ff47bd4252a59600f1",
            ),
            (
                "package p\nfunc f() {\n  if a {\n  ",
                "52e4c1797ce9195ae7273ebb32a458eeb76751708e9fb95c83afae3cd1061c4b",
            ),
            (
                "package p\nfunc f() { x;\n  ",
                "99df9cb0cf1eed58cc532ab8fadfee0a49cb2e8623094a5b8e6cd51e241bb1ab",
            ),
        ],
    );
}

#[test]
fn eof_padding_preserves_an_observed_clause_completion() {
    let branches = compile_grammar_json(
        r##"{
            "name":"branch_pad_probe",
            "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"comment"}],
            "rules":{
                "source":{"type":"REPEAT","content":{"type":"SYMBOL","name":"definition"}},
                "definition":{"type":"SEQ","members":[
                    {"type":"STRING","value":"def"},{"type":"SYMBOL","name":"name"},
                    {"type":"CHOICE","members":[{"type":"SYMBOL","name":"group"},{"type":"BLANK"}]}]},
                "group":{"type":"SEQ","members":[{"type":"STRING","value":"{"},
                    {"type":"STRING","value":"section"},{"type":"STRING","value":"{"},
                    {"type":"REPEAT","content":{"type":"SYMBOL","name":"branch"}},
                    {"type":"STRING","value":"}"},{"type":"STRING","value":"}"}]},
                "branch":{"type":"SEQ","members":[{"type":"STRING","value":"arm"},
                    {"type":"SYMBOL","name":"name"},{"type":"STRING","value":":"},
                    {"type":"CHOICE","members":[{"type":"SEQ","members":[
                        {"type":"STRING","value":"emit"},{"type":"SYMBOL","name":"name"},
                        {"type":"STRING","value":";"}]},{"type":"BLANK"}]}]},
                "name":{"type":"PATTERN","value":"[a-z]+"},
                "comment":{"type":"PATTERN","value":"#[^\\r\\n]*"}
            }
        }"##,
        None,
    )
    .unwrap();
    // CLI 0.25.10 ABI 14, oracle a29d1592. The arm is a complete node
    // even when the enclosing section cannot close.
    assert_recovery_dumps(
        &branches,
        &[
            (
                "def f{ section{ arm x:\n }}",
                "786b9c3fb055af3942cb0eaa32bff6e6b87aba85e3004f86369d506351565541",
            ),
            (
                "def f{ section{ arm x:",
                "b443e2b7e7b51eeeb67a8eff811ecee69e92c0eae75a55f92de34a350704fde6",
            ),
            (
                "def f{ section{ arm x:\n ",
                "57281ecfea4dda69fde913a4f1fed737ca159ed10f0585db9f5d8da42b321ad4",
            ),
            (
                "def f{ section{ arm x:\n arm y:\n ",
                "a223daea4f965272b43b1401969c52f97e031b9ed81c31cf8c79b7b1cd8f58d8",
            ),
            (
                "def f{ section{ arm x\n# no colon",
                "7cddb63ba4fc4a50d31c5e88ae28f2ba965281138c0e8d306f9efa1cf468b74c",
            ),
            (
                "def f{ section{ arm x:\n# trailing",
                "061f35df0270298ba1635a56e37d7db13ff6e1a0753ae1ecbcd482589d8a6fbe",
            ),
            (
                "def f{ section{ arm x:\n# first\n# second\n ",
                "567d580112213ebc8f1c2af56251936b38576281984ce5e4019f9293652ab9c9",
            ),
        ],
    );
}

#[test]
fn a_skipped_closer_leaves_line_padding_to_recovery() {
    // ta-oracle-new a29d1592. A newline can be trivia after a skipped
    // closer. An explicit separator still ends the malformed statement.
    assert_cached_dumps(
        Grammar::Elixir,
        &[
            (
                "f g(1) * 2); y(2)",
                "4e829c01af8b4acc694434f926ff25cb7d9d35748b62553a09d9c08e2203e35f",
            ),
            (
                "f g(1) * 2)",
                "79dc54b48515dbb05f586cceca8dbc5d8a990b838624dff4db38ea9a0f067503",
            ),
            (
                "f g(1) * 2)\n@y 2",
                "f10e1654a3877f76cbe1d1345cfb7e0c0976573ad04bc8397750916dc012c52d",
            ),
            (
                "defmodule A do\nf(1))\n@y 2\nend",
                "608f46238168612582918e5076cfe083595d57ec1e39ec0265508e134c233723",
            ),
            (
                "defmodule A do\n  @x {1}}\n  @y 2\nend",
                "e1b693f8dd08efc5580bc6e395de219ac365e764cc2bdb80310a48fca2e82ac5",
            ),
            (
                "f g(1) * 2 )\n@y 2",
                "3f486d0a9946dbaf651ce8dacd085a8420bfc2f896fe62e54c6b4823b1c67eaa",
            ),
        ],
    );
    assert_cached_dumps(
        Grammar::Julia,
        &[(
            "struct V\n x::Int}\n y::Int\nend",
            "ed99281a2eabdf9901ba4700d6c9bbca7fd338a69c6c0f3e72050846b1226efc",
        )],
    );
}

#[test]
fn named_scopes_unwind_on_a_closer_in_the_same_name_class() {
    // Frozen HTML pin. The same closer unwinds a custom ancestor through a
    // named child. A known closer and a matching custom name keep their roles.
    assert_cached_dumps(
        Grammar::Html,
        &[
            (
                "<foo></bar>",
                "00554df57aa667120e4c6d9de28aa298e42bc154adc389548ebbb20048b090f8",
            ),
            (
                "<Foo><div></bar></foo>",
                "2f485fd0541782acbdb3f09b06d75ae820c1b46cba84cd18c3f5b02405f66f43",
            ),
            (
                "<div><foo><p></bar></div>",
                "88f1f9124a194d19c341a80d5b638d7d1d6aa03a4302026d43ba00e7d54e6b16",
            ),
            (
                "<foo></div>",
                "1cc8daafea88bbc2cfc1a6b3da53761a8fff4b399f0963eefb6ba4297b1c755f",
            ),
            (
                "<foo><bar></FoO>",
                "272749357f380717060ee15623fd3d808e33977cdaa310791aac3a479d8eefaa",
            ),
            (
                "<br></custom-tag>",
                "9affdc4860f3c492c93d51e892d5075f24786d415eaa6ed30254a2e203be66e7",
            ),
            // An opener still owns its padding. A name after a stray
            // closer belongs to a later observation.
            (
                "<>Hello</span>",
                "4beb46db63bec601d05c6aa06d8de1cafb85dcb9501e96e4d92bba0a1b5049a4",
            ),
            (
                "< >x</span><b>ok</b>",
                "67642f9079cb8c97d43b6170babb74d18e5a93357522ac1d202e119f89ed1983",
            ),
            (
                "<\n>x</span><b>ok</b>",
                "465b2420ef9e42d6279e6419d0d65d17f67eeb8d0ba4a7135ff08858c4640464",
            ),
            (
                "<>x</span><b>ok</b>",
                "369bc2ce00bfc0fd54a15aaabb38e9ea2dbfbf0d2578d01257056a00029ad007",
            ),
            (
                "<form><input type=submit value",
                "c37f042d7651a3c58de2d1cef059b7b66c9c93ec09b904b416058ba2f8359564",
            ),
            (
                "<form><input value",
                "c30dc04be3324cca8f7ca2ab38bb4467f92ad8402ab5bac5342d25cf45e6f9fc",
            ),
            (
                "<form><input a b",
                "f6d842553a68f23c799db042f72982aebd400e12178dba58563facb876491f63",
            ),
            (
                "<a><>x</a>",
                "1fe10d6adb8647f44428a363a842f120d5c9eb22752b910688ba45f7882b2f3d",
            ),
            (
                "<\nfoo></foo>",
                "2ef866e6b3ffbf2df68bfe4a0d63d3fee60cc30e7277daf0b518297417c10552",
            ),
            (
                "< script>x</script>",
                "7a0c809f561b6c1e334c62b86c544d0ec86f3fb5bf0452d54baf6c34c0f351a3",
            ),
        ],
    );
}

#[test]
fn repeated_entry_terminal_retains_its_lexical_boundary() {
    // Pinned PHP oracle. The document-entry token keeps its full span
    // after another entry token, including at the end of an extra. A
    // standalone rejected prefix still has its ordinary short extent.
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                "<?php<?php echo 1;",
                "4d049f113fa048f50160a5412c5b0b3cbbb514722703804a8da8b04772ffc3bf",
            ),
            (
                "<?php echo 1; ?>text<?=<?= 2;",
                "653e9152e7f766a082777db17ba99ca7e6fe6219b4fc7e2af20ba43a1b299cc1",
            ),
            (
                "<?php\n<?= echo 1;",
                "a2a2ddb8b35bb213d2923d3b55397fca334a9f1dfd96fd03360d5a011027eb32",
            ),
            (
                "<?php< echo 1;",
                "ec135a9888a4ca775ad7c543cb7940139e68df267de9944de807ca0813bc733a",
            ),
            (
                "<?php echo 1; ?>text<?= 2;",
                "891007042f5c0d344b6e4beaefe1e726c48b33ebf843eaca72fd56a14dbf04ea",
            ),
        ],
    );
}

#[test]
fn rejected_hidden_word_spelling_keeps_the_public_word_in_error() {
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                "<?php function ready() bool { return true; }\n",
                "c02307d27411b5648eb4465e8e35a1f8004e5eb5efa6d7acd94240a4bb1d0012",
            ),
            (
                "<?php function ready(): bool { return true; }\n",
                "0d79b48a33b163d94d2d88f28ba6c031b2183479b4dcb4bd0ee9fed8d496bfd4",
            ),
        ],
    );
}

#[test]
fn padded_eof_recovery_uses_the_failed_caller() {
    // Pinned Scala oracle. The short header's recovery outdent reaches EOF,
    // while an unfinished expression still ends its ERROR before the padding.
    assert_cached_dumps(
        Grammar::Scala,
        &[
            (
                "trait ",
                "7e26549fe3cbb80f67b3f4296c77c73706514909d726c73046ef641cba606861",
            ),
            (
                "trait",
                "680f1f8e7235fcec29e8dc50158389930c76e1aee1baec7d1ce974a6dfc2d25f",
            ),
            (
                "val a ",
                "db410fbc0efbf90292b81d66de981053ec550b1d0a170f5bdf10d2df89ab0891",
            ),
            (
                "val a = ",
                "cb4616bdf1ed6a99f7378b39df4fb4c946f47cef23056530e1c59187e954670f",
            ),
            (
                "val a = ( ",
                "6b4d6e1c817ef68e3d87f78e51303393d50f5613ef50270a64d057bd3e24e0b9",
            ),
            (
                "trait A ",
                "15b3c313f35177bb226dc63845a57d551f05b57dd6a44e87fbe023f0bf5b4872",
            ),
            // A rejected outdent leaves recovery at the original caller.
            // The completed declaration still permits the layout close.
            (
                "class A {\n val z = 0\n def f:",
                "3f57d5c36d2626e8568a5932b14e5c1132f460204cf9cee1feab8036e156f1e9",
            ),
            (
                "class A {\n val z = 0\n def f: ",
                "65371cc36673fd27ce4dafe5f2a8337429a2a351d687183e8cc3dbc666608ae1",
            ),
            (
                "class A {\n val z = 0\n def f[T](x:",
                "5f959c8e871af0e96178d89f2e6122f31fe4686a79b002ddb5506673ee36d766",
            ),
            (
                "class A {\n val z = 0\n def f",
                "1c72c848045fae9a6b7aaa6e630484d64b6fe32124674a0ba8d3098b25651097",
            ),
            (
                "object A {\n def f = a * b *",
                "479bd0e592fd9f39421895aa696f72f5dfe2f158946e0bc9af240a6b69296bb6",
            ),
            (
                "val a = f(xs*",
                "b67a0f5d556ef62b6d4a8145d8c9e14ab307989359ffdc40a56b02a10b648f76",
            ),
            (
                "def f = a * b * c",
                "e0f265f98e991bbc72cc70ef6cd33c59401997fd379bad7c0e9087cf859a79c5",
            ),
        ],
    );
}

// A repair keeps the enclosing expression and the original operand. One test
// per grammar, so a failure names the language whose enclosure was lost.
#[test]
fn a_repair_keeps_the_enclosing_typescript_function() {
    assert_cached_dumps(
        Grammar::Typescript,
        &[(
            "let v=a?function(){x():void\n}:b",
            "a83e3ba3ea9a73021253e4fd32431fc3f793acd692ba0615a3f2aef12ec04a93",
        )],
    );
}

#[test]
fn a_repair_keeps_the_enclosing_scala_parameter_list() {
    assert_cached_dumps(
        Grammar::Scala,
        &[(
            "object A { def f(x: Int)  x + 1 }\n",
            "97b67d92508da67f759749c558b265e1f375ab8144443f44792a44744de3c4f3",
        )],
    );
}

#[test]
fn a_repair_keeps_the_enclosing_perl_list() {
    assert_cached_dumps(
        Grammar::Perl,
        &[(
            "sub f { my ($x) = @_@; return $x+1; }\n",
            "fa3d877940ce1a0074388ea0a55681b8ff1319e1bd15ff5eb28ac2db227f0612",
        )],
    );
}

#[test]
fn nested_immediate_declarations_reuse_only_an_earlier_inner_token() {
    use serde_json::json;

    let direct = json!({"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":"x"}});
    let wrapped = json!({"type":"TOKEN","content":direct});
    for (left, right, adjacent, repaired) in [
        (
            &direct,
            &wrapped,
            "ca715271e9d84ae280ae32e4121af81ffb24688fecf898de4d6a72d66cf1757c",
            "5cc63d765b969dd96c0b5a3cf381e291fe2c9666278724d39537c6f5e9b6b4d4",
        ),
        (
            &wrapped,
            &direct,
            "c36575a49383deabbf7e66a97de08cad02a2f68b3b712e9bc967d71c5e84ead4",
            "9a9027a77cbc8848ede9d4a9b56544b4bccf7a6290670f87cd3ca9de0c9c7243",
        ),
    ] {
        let grammar = json!({"name":"probe","rules":{
            "root":{"type":"CHOICE","members":[
                {"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"SYMBOL","name":"left"}]},
                {"type":"SEQ","members":[{"type":"STRING","value":"b"},{"type":"SYMBOL","name":"right"}]}
            ]},"left":left,"right":right},"extras":[{"type":"PATTERN","value":" +"}]});
        assert_caller_recovery(
            &grammar.to_string(),
            &[
                ("ax", adjacent),
                ("b@x", repaired),
                (
                    "b x",
                    "8c806f2d99243077ad6384d3c1b002dc9f07a2a68b1f8e9dad860031998ca1f1",
                ),
            ],
        );
    }
}

#[test]
fn restarting_after_padding_cannot_make_an_immediate_literal_adjacent() {
    let grammar = r#"{
        "name":"probe",
        "rules":{"root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"STRING","value":"a"},{"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":"x"}}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"b"},{"type":"IMMEDIATE_TOKEN","content":{"type":"STRING","value":"x"}}]}
        ]}},
        "extras":[{"type":"PATTERN","value":" +"}]
    }"#;
    assert_caller_recovery(
        grammar,
        &[
            (
                "ax",
                "e786d851fa3f433c23ed686161ba2de5fae329485af10029e6bf8f3a6fc05ff4",
            ),
            (
                "a x",
                "1b87f2b5d76ac6fd5f078d45aa5208b4ae236d5e427a8cf872a30226547362f6",
            ),
            (
                "b  x",
                "8ceffb59109efbb51fc84f24418b292591913b5b6a8a1e877534801fcd930cd9",
            ),
            (
                "a@ x",
                "b8ac5cff8643fcf11013fa62ef604ea8c96f62aa7245dcd31cbce3ad13e3fea2",
            ),
            (
                "a @x",
                "0afde75302943bc0dc720d94905ff864f3467dd83108d2e36bf1f0dae1b3826a",
            ),
        ],
    );
}

#[test]
fn accepted_immediate_content_keeps_its_separator_bytes() {
    // Pinned OCaml observer 46f3822e. Inside a string the leading space or LF
    // belongs to the content. Outside the string the attribute remains syntax.
    assert_cached_dumps(
        Grammar::OcamlInterface,
        &[
            (
                "external x : int = \" [@b]\"\nval y : int\n",
                "d641e76e26aefe8cd6e61832ae63a3d9192f725ea97d7beea836584bbe16a59a",
            ),
            (
                "external x : int = \"\n[@b]\"\nval y : int\n",
                "98c01da51ac1f36a8db4f4073ae92ae153c55a466b157536d37b20c478107233",
            ),
            (
                "val k : int\nexternal x : int = v\" \"w\" [@@a] \"",
                "17e82eb0d5d69003213912e09fe3a09a1efb82fa2b8218e2db1be2c440b336c2",
            ),
            (
                "val x : (int [@q])\n",
                "76338c5ea2caa9529f60b6142275492a312ee0946527d58645b23464e6135f1c",
            ),
        ],
    );
}

#[test]
fn discarded_hidden_terminals_keep_their_error_extent() {
    // Oracle dumps. The colon token includes its following space.
    assert_cached_dumps(
        Grammar::Elixir,
        &[
            (
                "f: :ok)\n",
                "b3c061f4b6839e6ed763c4daa3cd4455b3b6191b08f9d227adabcd223a5f167d",
            ),
            (
                "f :ok\n",
                "5e430b4017c6eea0ffd8d8ede328c81642cb7f20d7ccf9e39c744bc310d99f53",
            ),
        ],
    );
    assert_cached_dumps(
        Grammar::R,
        &[
            (
                "if (i 2 == 0) f()\n",
                "8c18cff9720c57bec36a47f36f0aeb36dd3bbff9a4f8911b83c52c6653efeac3",
            ),
            (
                "if (i == 0) f()\n",
                "ffb6b6ed59492c3cde6cbec6b9e8b548d99446903d0bcb293d44d7be9a190697",
            ),
        ],
    );
}

#[test]
fn merged_callers_keep_their_order_when_lexing_reaches_eof() {
    // Full dumps from ta-oracle-new a29d1592. The two call histories
    // converge at the interpolation marker. A bare opener leaves their
    // parser states distinct. An accepting outer caller also keeps its
    // earlier history even when the local histories merge.
    let list_argument =
        &include_str!("../../../../corpora/engine-dart-v1/generics_mixins.dart")[..1573];
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "void main() async {\n  await for(final n in stream()) {\n    print('text $",
                "c518021de7d7dd182f43349be309e972d6c1299cc39314e4ded27243201756d3",
            ),
            (
                "final a = f<int, int>((n) {\n  print('text $",
                "05b827ffd8bd2312bfb3e7fd8d79d93dc8a35c5da634cf67f0f59e51fcd8ec15",
            ),
            (
                "void main() async {\n  await for(final n in stream()) {\n    print('",
                "73ea7cc6808cac6cfc4b8b5afb7689aa91733bb30ac17b74a7590455ffe93877",
            ),
            (
                "void main() async {\n  await for(final n in stream()) {\n    print('text",
                "de77cde58eac64b588d3e9e31911ac50f284339bfd734a432adf16964b1c3053",
            ),
            (
                "void main() {\n  print('text $",
                "aaa92f9b19079d392880a7cce068c6bcd1f43321e7ce77c83542fc2f68ff9bee",
            ),
            (
                list_argument,
                "96cdfe83fc47e9085ae6eda7ebab1a8936aea0e68499c38c873245b5318fc13f",
            ),
        ],
    );
}

#[test]
fn an_offside_line_closes_the_damaged_scope_at_its_caller() {
    // Full dumps from ta-oracle-new a29d1592. The malformed binding stays
    // inside the closed scope and the enclosing expression resumes at `in`.
    assert_cached_dumps(
        Grammar::Haskell,
        &[
            (
                "f x = S $ \\s ->\n  let (a, b) == g s\n  in (f a, b)\n\nx = 1\n",
                "aecf2ec5723ae149fad053e882fabff5fd1adc4979b372ba4375c96ac42b4b2b",
            ),
            (
                "f = let a == g s\n  in a\n\nx = 1\n",
                "299b9c45fab42499396db5156fd2960d8d302cdd351c7864dc53afcef4d9a2b1",
            ),
            (
                "f x = S $ \\s ->\n  let (a, b) == g s\n  in (f a, b)\n  where g x = x\n\nx = 1\n",
                "665562693fefcd09c950bc7556b647a8d1ab3f3682efe297362333c831d304bc",
            ),
            (
                "f x = S $ \\s ->\n  let (a, b) = g s\n  in (f a, b)\n\nx = 1\n",
                "9ec07b0a49b02dbd7f425e15b89c9bf370212e3f69c7c705c3ee96ff1172d08c",
            ),
        ],
    );
}

#[test]
fn a_closed_scanner_frame_keeps_the_next_aligned_item_separate() {
    // Full dumps from ta-oracle-new a29d1592. A surplus closer can change
    // which grammar reading survives. The next aligned line has its own caller.
    assert_cached_dumps(
        Grammar::Haskell,
        &[
            (
                "f :: [Int] ]-> [Int]\nf xs = xs\n",
                "3e71234c96d67a3de11abd1f216497892f4db214353747f071f6439c3f8fb559",
            ),
            (
                "f :: (a -> b)) -> a -> b\nf x = x\n",
                "3ad023abc7768180f0395f5e90eda4b2487ee19997134e7227f3f87f3caefb3b",
            ),
            (
                "f :: [Int])\nf x = x\n",
                "cebbd340cdcba801ec38c6aae21726381bc41c0cdb62556e79c6c705fa1652cf",
            ),
            (
                "f :: [Int] -> a\nf x = x\n",
                "482cf88a151f9a4d946fad5348d27fa97a06e02d2df4e5077a3fd69b26e7dbba",
            ),
        ],
    );
}

#[test]
fn a_rejected_list_separator_returns_to_the_observed_block() {
    // Full dumps from ta-oracle-new a29d1592. A real following statement
    // reopens the block. With only its closer ahead, the earlier statements
    // stay separate. A stray closer alone also keeps that earlier boundary.
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "test \"t\" {\n  f(a)\n  x, 2)\n  f(1)\n}\n",
                "8db1a57c211dae99db09bb5640f540712da291a0e3ad76a854dc96e23df0c27c",
            ),
            (
                "test \"t\" {\n  let a = 1\n  f(a)\n  x, 2)\n  f(1)\n}\n",
                "87c498ba58f340687b17242fb8c92cf1805a62b1d9aaec8152bd23427c17e31d",
            ),
            (
                "test \"t\" {\n  f(a)\n  x, 2)\n  \n}\n",
                "e77bd34bf3fdbb953c0304f65ebfc5a2c18c6260150a688b1f3a6379a088b965",
            ),
            (
                "test \"t\" {\n  let a = 1\n  x[0].field)\n  f(1)\n}\n",
                "4bf3ed28056e91927b869fed6fe00647e0b8edddf3cc4674ec76160950e6fde3",
            ),
        ],
    );
}

#[test]
fn an_inserted_closer_preserves_the_callers_layout_boundary() {
    // Full trees from ta-oracle-old 065dd3d4. The damaged pattern can still
    // open its body after a missing closer. A missing colon is the control.
    let source = include_str!("../../../../corpora/engine-python_v0_20_4-v1/heldout_04.py")
        .replacen("case {\"sleep\":", "case {{\"sleep\":", 1);
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                &source,
                "262a984452a2d93d3ead6f2383d0a9a22907f8c593cf0dd89e1264b0464793f9",
            ),
            (
                include_str!(
                    "../../../../corpora/engine-python_v0_20_4-malformed-v1/missing_colon.py"
                ),
                "de663779d520490aa09a63b75edc0a2d68181f87f9002c0fad53670a38eb9585",
            ),
        ],
    );
}

#[test]
fn observed_layout_is_not_padding_for_a_recovery_return() {
    // Full trees from ta-oracle-new a29d1592. The duplicate closer leaves
    // the first statement in the error region and preserves the following loop.
    let clean = include_str!("../../../../corpora/engine-scala-v1/scala3_indent.scala");
    let source = clean.replacen("def loop():", "def loop()):", 1);
    assert_cached_dumps(
        Grammar::Scala,
        &[
            (
                &source,
                "2438693fde07e9d4ee964d227861f5be9ba0ac0e0f9cf6e853c87ea57eb9d14e",
            ),
            (
                clean,
                "cd3f6681707d55cc6f79a5a6353558406edd20308aaf5ca691f37027359ec7e8",
            ),
        ],
    );
}

#[test]
fn a_recovered_caller_keeps_the_public_keyword_observation() {
    // ta-oracle-new a29d1592. The malformed call keeps recovery active while
    // reading the following return and the rejected block keyword.
    assert_cached_dumps(
        Grammar::Lua,
        &[
            (
                "a b() return 1 end\n",
                "73f175261b4db066b9d3142aac1d7cf699ea5f6710ed0fafaab39c5bf10db728",
            ),
            (
                "a b() return 1; end\n",
                "248ef07023a65ba9c8db3fbf7ff63be8bc8dcb041a1453e97efbc1c338f7dcb0",
            ),
            (
                "a b() return 1 endx\n",
                "68b89bd47ce063117c883efc23e7479d7c628b0890020d7e81e68f342f81e227",
            ),
            (
                "function f(x) return x end\n",
                "31ae81e8eb51e2bbdbaa74b0f82a750e02a2feca71721f7e64d6490d7d20607f",
            ),
        ],
    );
}

#[test]
fn empty_scanner_open_keeps_an_unfinished_terminal_head() {
    // Full trees from ta-oracle-new with HCL 1.1.0. The empty opener
    // takes the rejected suffix after an identifier or call head.
    assert_cached_dumps(
        Grammar::Hcl,
        &[
            (
                "a =} f(\"x\")\n",
                "c15c914b09627cf295f60b1177d6ffe1ed63a4623abbf4233af657eed007490f",
            ),
            (
                "a=\"\" b.c\n",
                "12ad8cf0eb50b22cd245c78698d4d3695b70c372a3aaeafbeae70c71e3c68976",
            ),
            (
                "a =] ]\n",
                "14a060726d085cd63c3586c40b7520f03ae0f1c21fde73409603c786a6be1b45",
            ),
            (
                "a =] b\n  c = 0\n}\n",
                "130028f78e7ae6734b88de4637f36cb601de33eb46c096a8d914bac3621feab8",
            ),
        ],
    );
}

#[test]
fn rejected_closer_precedes_an_empty_scanner_open() {
    // HCL 1.1.0 oracle. The first stray closer has a real observation.
    // The next byte can open an empty scanner frame during error recovery.
    let missing_interpolation_end =
        include_str!("../../../../corpora/engine-hcl-v1/providers_and_data.hcl")
            .replace("${path.module}/", "${path.module/");
    assert_cached_dumps(
        Grammar::Hcl,
        &[
            (
                "a {} }",
                "66afea20e5e41ff159145fad3f42eefaf82799e844eab66dd4102cd5f4c41db1",
            ),
            (
                "a {} }}",
                "18e2da7ce9a55ea297393ed33a417ad1e35556b1a44460309a2bf08769303730",
            ),
            (
                "a {x=1}\n}",
                "d210dea616aba8168e74b53f15e03be12a1cbdf32b6f3b2b091e729dad1470c2",
            ),
            (
                "a {x=1}\n} y=0\n",
                "5a6c3e6e324820c93066018ee473abbf6df8f8daf4798440405d66a63932f909",
            ),
            (
                "a == \"x\"\n",
                "0156c983f01bcbd965c0a46e45825d7d6c5bf621fa5f6024297e7244fbc37175",
            ),
            (
                &missing_interpolation_end,
                "dd93fa0e2752846f77dc7f02e3f5a1ff60facffbc13591f1aadbefbb2bf3faf5",
            ),
        ],
    );
}

#[test]
fn an_eof_insertion_can_close_a_scanner_scope_before_its_caller() {
    // HCL 1.1.0 oracle. A containing block can recover after the
    // heredoc label is inserted, or leave the unfinished stack under ERROR.
    assert_cached_dumps(
        Grammar::Hcl,
        &[
            (
                "a {x = <<E\n${v}\nx y\n",
                "709c06fdd039931e32b4b58698ee3ae42b1bda8726a414ee2ecb4a9cadbc0436",
            ),
            (
                "a {x = <<E\nx y\n",
                "0e5b0bb2b279b0fe7a8e05e715c172a665d825bba3b553822178aec5a7939d3f",
            ),
            (
                "a {x = <<E\n${v}\nx y\nE\n",
                "2f8fb59a4500cf6d96701d9a82dcd5bc585daa32d86e5621b98b41491b5667e4",
            ),
            (
                "a {x = <<E\n${v}\nx y\nE\n}",
                "cbb5b9c9228d9b5bc47159fbee1355d10b38b25b05a26cae8b35568ab7f09ab7",
            ),
        ],
    );
}

#[test]
fn skipped_padding_cannot_displace_an_observed_operand_return() {
    // ta-oracle-new a29d1592 keeps the numeral as the condition in both grammars.
    for grammar in [Grammar::C, Grammar::Cpp] {
        assert_cached_dumps(
            grammar,
            &[
                (
                    "#if A  1\n#endif\n",
                    "4b1340bd6b97574d0b6a9dc44a42f7c221a33e491e19bf4f40e546de158281b8",
                ),
                (
                    "#if A /*gap*/ 1\nint a;\n#endif\n",
                    "4224cca3fc9ea294be8d7ceec6826bc340eac09aad3096ea700fcd0ced10424f",
                ),
                (
                    "#if A + 1\n#endif\n",
                    "5269900d8fdab0899b8537718d082704ecf54c3fd0a227f0badd24856d84860c",
                ),
            ],
        );
    }
}

#[test]
fn a_rejected_closer_keeps_a_completed_repeated_prefix_node() {
    // Complete dumps from ta-oracle-new a29d1592.
    assert_cached_dumps(
        Grammar::Python,
        &[
            (
                "def f(*args, ****kwds):\n    pass\n",
                "f796fe98de1df8b0013fc6a7a2e4151a117a63c41a1400feab517feb4e5c2439",
            ),
            (
                "def f(*args, ***kwds):\n    pass\n",
                "e347f3bf2be808b2b5ca693fb30f2b7fb329bf4217fdadd98e24472b8c59866d",
            ),
            (
                "def f(*args, ****kwds, z=0):\n    pass\n",
                "a7f73c8bc7f58db15939bd4f0ce17c95329b7f20d74e8a2e81a4eb17f25ec374",
            ),
        ],
    );
}

#[test]
fn an_observed_surplus_closer_can_complete_its_prefix() {
    // Full dumps from ta-oracle-new a29d1592. A following declaration can
    // restart a completed list after its closer. At EOF the same list accepts.
    assert_cached_dumps(
        Grammar::Zig,
        &[
            (
                "const a=1;}fn b() void {}",
                "a82dc59a74292d32567c7dcf749e47d15deac67a36bd8b2e5d9c3cbe3f4459ed",
            ),
            (
                "fn a() void {}}fn b() void {}",
                "4530e9eca0a102e2032bcc326d9530964bfa5a6b2426b7f96ec46a31fc8cee29",
            ),
            (
                "const a=1;}\nconst b=2;",
                "ad75d29c8243b069e727221aec8fb5d2b2ac52e9e7c58ef96180022249d9618c",
            ),
            (
                "const a=1;const b=2;}fn c() void {}",
                "e497c5b515c3db3a2f54ec5341b7323218a75b7c1f2aa629336bfc1681172316",
            ),
            (
                "const S=struct{a:u8,}b:u8,};fn f()void{}",
                "3f8cdddde5515fa03113801385ecdb5b89e308afb988fa8a5b19af06b35fd53f",
            ),
            (
                "const a=1;// gap\n}\nconst c=3;",
                "59da4f1c61860a11903536d113268e9aa3f480b55fa9e6668fc1c7895a346461",
            ),
            (
                "const a=1;}",
                "da2295231c80024c47ee037e26b3b1fd976b255e5ee689ab85e8c5c5e8edbff4",
            ),
            (
                "const a=1;]fn b() void {}",
                "525c376ccdd799912ccec82e95a0b8955f9ba69edcffe62be60ac461e42d6984",
            ),
        ],
    );
    assert_cached_dumps(
        Grammar::Lua,
        &[
            (
                "f())",
                "9890eed37f97e9524083ecb8f8d7a38aaf37ebcfe9b3c38a90ae6d2f163a6ccc",
            ),
            (
                "f()",
                "e59b467cad0fd7692fef7374de66a0399f32e8d6f507fc3caa39b1baa6957293",
            ),
        ],
    );
}

#[test]
fn eof_after_a_closed_sibling_respects_the_unfinished_caller() {
    let closures = include_str!("../../../../corpora/engine-dart-v1/functions_closures.dart");
    // Full trees from ta-oracle-new a29d1592. A completed method can
    // still leave a class body that accepts an inserted outer closer.
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "int g() => 0;\nvoid f(){i++;if(a){g();}",
                "90a9a58fe633b531bc6de4013d4cad2bb2121cd594a01ecfaa72c16441c54a38",
            ),
            (
                "int g() => 0;\nvoid f(){i++;while(a){g();}",
                "b865b81b11754896b2808476807db29149b168ff6487905e07e6ba83b0907480",
            ),
            (
                "int g() => 0;\nvoid f(){i++     ;if(a){g();}",
                "0cf69de7a4ff84ef20228b99e5ea71c646684bc8ac50675ab2ff45bf7eb067e7",
            ),
            (
                "int g() => 0;\nvoid f(){int i = 0;if(a){g();}",
                "adfd61ca7ad29e24f6ac3a421baaead5d842d924e13b8d9e4bc4695da5478ba1",
            ),
            (
                "int g() => 0;\nvoid f(){i++      ;if(a){g();}",
                "b80e981aae6c66e9e79e1527bcdbc610bc081e2526ac5f23e7ee799c3d1cd7c1",
            ),
            (
                &closures[..560],
                "85fb6ab551cea41fb4b31d7ef7c112527ea8a0c43d6788174d9e39e64e72ebfd",
            ),
            (
                "int g() => 0;\nclass C {int x=0;void f(){}",
                "ab926c6063e68cc32ee30001f20f3bc1a3f3f65aeb09d89347d72cbb1c8623dc",
            ),
            (
                "void f(){if(a){g();}}",
                "65137f59f12ab211ff885bec886593a71bda8c4affbdddfc8eb7360c3501bf66",
            ),
        ],
    );
}

#[test]
fn tied_reductions_preserve_the_order_of_distinct_callers() {
    // Full dumps from ta-oracle-new a29d1592. The repair paths share a
    // reduction after '=', but resume from different enclosing expressions.
    let specimen = include_str!("../../../../corpora/engine-c-v1/linked_list.c")
        .replacen("(Node){", "(Node{", 1);
    assert_cached_dumps(
        Grammar::C,
        &[
            (
                "int f(){*x=(a,d);return z;}",
                "8e9fcd1e28bdc32046b6d197c10a63505b110b52d09faa2872d5c9324a3cf469",
            ),
            (
                "int f(){*x=(T{.a=b,.c=d};return z;}",
                "8818dcdc8d14d756579c9410deae2dcb586d9f6879b9a3009c649e074b9e9268",
            ),
            (
                &specimen,
                "a8a2ff888c8a9f8aaf41ae22129cc07bd8b8ce819e4ba9606365ca130802d70a",
            ),
        ],
    );
}

#[test]
fn caller_order_can_survive_a_second_rejection_after_the_reduction() {
    assert_cached_dumps(
        Grammar::Rust,
        &[(
            "fn f(){x=(a,.c=d};return z;}",
            "0dbf05564e5b997e86937ff24c76d9045dadeefa8d62ed5d1be29e533a315c04",
        )],
    );
}

#[test]
fn duplicate_recovery_compares_the_completed_terminal_at_a_shared_cursor() {
    // Full dumps from ta-oracle-new a29d1592. In the applied lambda the
    // ERROR contains the first arrow. At the document boundary the simpler
    // lambda has a different continuation. A single arrow stays clean.
    assert_cached_dumps(
        Grammar::Haskell,
        &[
            (
                "byDept d = filter (\\e ->-> empDept e == d)\n",
                "4cdb6480e5965bf233b63b15f5e6663b95bba28107c62c0d72e3a7252385a650",
            ),
            (
                "f = \\e ->-> e\n",
                "43c2f4bf8457fd196e393c02ca0d141a42797674ca49f0da75fedfa806c1a429",
            ),
            (
                "f = \\e ->-> empDept e == d\n",
                "b5f8d39b6284459984f5df035f09077007aa75fa6eb576d94e769d57748c929e",
            ),
            (
                "byDept d = filter (\\e -> empDept e == d)\n",
                "d6ce75beac59b1a978609093dc566475db005ce7d54c1f6b784ca6c00efa1aa3",
            ),
        ],
    );
}

#[test]
fn a_duplicate_closer_keeps_its_completed_group_in_the_same_caller() {
    // ta-oracle-new a29d1592. The return continues the function that owns
    // the first closer. Without a body neither closer completes the function.
    assert_cached_dumps(
        Grammar::Lua,
        &[
            (
                "function f()) return 1",
                "a955b0a1a3eebcae9007052a96d21640b2c747df16ba32bf87be16c0ddc1a45f",
            ),
            (
                "function f() )return 1",
                "b0f56d3e296d534c3776f6db3124020969d779436f46369ded4c165d346bb404",
            ),
            (
                "function f())",
                "2f885f81da1f64cfbbb00c3075de415b39d5590db9dbf173cf7117ca32c4361c",
            ),
        ],
    );

    // The next Julia statement follows a shifted separator and belongs to
    // a different caller. It cannot decide which copy closed the earlier group.
    assert_cached_dumps(
        Grammar::Julia,
        &[(
            include_str!("../../../../corpora/engine-julia-malformed-v1/stray_token.jl"),
            "2448e22441ceaa60eb180e5489ccad9faffd1f8db7a414763391f321d54d354a",
        )],
    );
}

#[test]
fn eof_lexical_nomination_follows_the_projected_caller() {
    let matrix = include_str!("../../../../corpora/engine-moonbit-v1/matrix.mbt");
    // ta-oracle-new a29d1592. The first and last truncations halt with the
    // observed body. The middle case has a real inner closer.
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "fn f() -> Int {\n if a {\n abort",
                "2c83c293def6745ff17c8ca86c04d22f3c2b2eebeb7c6d791ed655e3417cd75b",
            ),
            (
                "fn f() -> Int {\n if a {\n abort() }",
                "a1fa5c8e876606bf34fe27a678150f5225f1afc6ca361f1f144516cfd47e12db",
            ),
            (
                &matrix[..680],
                "693a2fa4c33211b12e4a30d121c3ab9032c438069e596b6fa2d8c22fed053b1f",
            ),
        ],
    );
}

#[test]
fn eof_rewind_keeps_its_observed_inner_body() {
    // ta-oracle-new a29d1592 sees a complete statement only in the first case.
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "void f(){if(a){g();",
                "ae5f424038b1d460781332d4ec0212f942724c669b36828c1d12890fe3b0345e",
            ),
            (
                "void f(){if(a){",
                "b3e5e3d91eca751448f0fc8fb444a4802d59e2a41e9fd41d2ec6d0a3d3703677",
            ),
        ],
    );
}

#[test]
fn eof_repeated_closers_keep_the_observed_body() {
    let widget = include_str!("../../../../corpora/engine-dart-v1/flutter_widget.dart");
    // ta-oracle-new a29d1592. The empty method can own both missing closers.
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "class C {int x=0;void f(){g();",
                "d1f22717f72f24d6b5ac3dda6b4f986671bdbecafdc2d6ce1cdd710f4ba149e2",
            ),
            (
                "class C extends A {int x=0;void f(){",
                "a87c710c85ae1499534e956e7e1be58aeb1bbd9f5391d9adbae47826421b087d",
            ),
            (
                &widget[..908],
                "a918c22b846bf69f6153600cee600b0b65b4164f5ecf3ab8b216b105db430575",
            ),
        ],
    );
}

#[test]
fn completed_operand_repair_survives_shared_later_discard() {
    let (compiled, loaded) = crate::parse::compile_pair(
        r##"{
            "name": "twin_discard_probe",
            "rules": {
                "unit": {
                    "type": "REPEAT",
                    "content": {
                        "type": "CHOICE",
                        "members": [
                            {"type": "SYMBOL", "name": "clause"},
                            {"type": "SYMBOL", "name": "directive"}
                        ]
                    }
                },
                "directive": {
                    "type": "SEQ",
                    "members": [
                        {"type": "STRING", "value": "@"},
                        {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "tag"}}
                    ]
                },
                "clause": {
                    "type": "SEQ",
                    "members": [
                        {"type": "STRING", "value": "#"},
                        {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "tag"}},
                        {"type": "CHOICE", "members": [
                            {"type": "STRING", "value": "!"},
                            {"type": "BLANK"}
                        ]},
                        {"type": "STRING", "value": "["},
                        {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "item"}},
                        {"type": "STRING", "value": "]"}
                    ]
                },
                "tag": {
                    "type": "SEQ",
                    "members": [
                        {"type": "STRING", "value": "~"},
                        {"type": "SYMBOL", "name": "ident"}
                    ]
                },
                "item": {
                    "type": "SEQ",
                    "members": [
                        {"type": "SYMBOL", "name": "ident"},
                        {"type": "STRING", "value": "!"}
                    ]
                },
                "ident": {"type": "PATTERN", "value": "[a-z]+"}
            },
            "extras": [{"type": "PATTERN", "value": "\\s"}],
            "word": "ident"
        }"##,
        None,
    );
    for language in [&compiled, &loaded] {
        for (source, expected, tag_range) in [
            (
                "@ ~~ x!",
                "(unit (directive (ERROR) (tag (ident))) (ERROR))",
                3..6,
            ),
            (
                "@ ~  ~ x!",
                "(unit (directive (ERROR) (tag (ident))) (ERROR))",
                5..8,
            ),
            ("# ~~ x!", "(unit (ERROR (tag (ERROR) (ident))))", 2..6),
            ("@ ~ x\n", "(unit (directive (tag (ident))))", 2..5),
        ] {
            let tree = tensor_engine::parse::parse(language, source.as_bytes());
            let root = tree.root();
            assert_eq!(root.to_sexp(), expected, "{source:?}");
            let first = root.child(0).unwrap();
            let tag = (0..first.child_count())
                .filter_map(|i| first.child(i))
                .find(|node| node.kind() == "tag")
                .unwrap();
            assert_eq!(tag.byte_range(), tag_range, "{source:?}");
        }
    }
}
