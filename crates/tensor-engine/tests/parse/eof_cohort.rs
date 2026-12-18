use super::{assert_aliased_dumps, assert_recovery_dumps};
use crate::parse::{
    Grammar, assert_cached_dumps, assert_pair_dumps, assert_pair_dumps_mapped, cached_language,
    cached_pair, compile_grammar_json,
};
use crate::support::lang_cache;

const YAML_GRAMMAR: &str = include_str!("../../../../grammars/yaml/grammar.json");
const YAML_SCANNER: &str = include_str!("../../../../grammars/yaml/scanner.json");
const JS_GRAMMAR: &str = include_str!("../../../../grammars/javascript/grammar.json");
const JS_SCANNER: &str = include_str!("../../../../grammars/javascript/scanner.json");

#[test]
fn a_missing_closer_preserves_a_pair_with_an_optional_value() {
    assert_cached_dumps(
        Grammar::Ruby,
        &[
            (
                "{a:",
                "32fc50578c0ea8e9a8cc804dde174238a7001a54d34a48370431dd06fb023757",
            ),
            (
                "{a: 1, b: ",
                "7958596601be2bc64b8b3049b744c4c83a1446b0d5a883ce2427b7d2098f803c",
            ),
            (
                "{a:}",
                "c8ac9a8e774a45359d7e9fc399322822b66fd277c21d512e00d31f133125667d",
            ),
            (
                "{a: 1}",
                "1ae3786b48209330573ae3fbf4e60cc4d0b821bead3fb1062462daf621f9bf79",
            ),
            (
                "def f\n  f(a: 1, b:",
                "71b2d7a0a59ef6e924e609dfe367ef914bc647dc5cd82b3484095b7dcaacd3aa",
            ),
            (
                "def f\n  f(a: 1, b:)\nend",
                "07a61835aff43104355c10a993ec1c5a7d89074bfa6afaa366f8b9066d54bfd2",
            ),
        ],
    );
}

#[test]
fn a_scanner_end_keeps_the_completed_handle_and_proves_a_restart() {
    // The first input halts with a completed pair. The next two can start at
    // the same cursor and accept the remainder. A valid multiline repair stays
    // in its caller, and an admitted separator never reaches scanner failure.
    assert_cached_dumps(Grammar::Yaml, &[
        (
            "{a: b: }",
            "22b78c0cf1950670f0b208b00880a88f7271ea85b829ab34aee53e0616a1daa0",
        ),
        (
            "{a: b : c}",
            "70e83db2d8669d9808fdd43a69f3a7bdf707d614ffea911b244a2a90c579e144",
        ),
        (
            "{a: {b: }3, z: 1}",
            "3e0021632d58179bcce5f00145fd21a78580f69c617e339cb8547232a2c76eb9",
        ),
        (
            "? {a: {b: }\nz: 1}\n: k",
            "b0fa2b5e8cac17a084185c8e0159391794ff3e34d9d8fc8df91465d3ce73373c",
        ),
        (
            "{a: {b: }, z: 1}",
            "3f6f43869a1307b513aedb126d1a960a1e47dc03bb2babe7a15007c610568592",
        ),
    ]);
}

#[test]
fn a_scanner_introducer_requires_the_start_of_its_name() {
    let bare = "24df4127ffbe202e56fb05cbcfbe36ae34277daa4b09acd9cdaa80aa8022d1ba";
    let cases = [
        ("a: *", bare),
        ("a: &", bare),
        ("a: *\nb: c\n", bare),
        (
            "[a, *]",
            "c0d7617e019ce30a454332c10ffe2871ddc492149851889979f58493d79bdb08",
        ),
        (
            "a: *é",
            "71bc2e9233f2df29f4ea980db0e7b16d2382d0115ee95c005e1bc4ef6be2d7fd",
        ),
    ];
    for (compiled, loaded) in [cached_pair(Grammar::YamlV0_5_0), cached_pair(Grammar::Yaml)] {
        assert_pair_dumps(compiled, loaded, &cases);
        for (source, _) in cases {
            let controlled = tensor_engine::parse::parse_with_control(
                loaded,
                source.as_bytes(),
                &[],
                None,
                &tensor_engine::control::Invocation::unlimited(),
            )
            .unwrap();
            let ordinary = tensor_engine::parse::parse(loaded, source.as_bytes());
            assert_eq!(
                tensor_engine::dump::dump2(&controlled),
                tensor_engine::dump::dump2(&ordinary),
                "{source:?}"
            );
        }
    }
}

#[test]
fn scanner_exhaustion_can_complete_a_document_at_the_failed_byte() {
    // Pinned oracle trees. Both malformed cases keep the completed scalar
    // document, and the second also keeps the earlier explicit document.
    assert_cached_dumps(Grammar::YamlV0_5_0, &[
        (
            "a\nb: c\n",
            "7b2e653126d3813106ec7b77f7e5e8be8809f414d6e5d83e80ef237d9bcbd761",
        ),
        (
            "---\nk: v\n...\na\nb: c\n",
            "8f2de2947f45b83673c8d7140ffa4475554788593f697622bbd6418e642d2ca8",
        ),
        (
            "a\nb",
            "e03d9cc5ea75748efbbe743134657c80d1d6b1f5b1032d03f0be48554f76448c",
        ),
    ]);
    assert_cached_dumps(Grammar::Yaml, &[(
        "a\nb: c\n",
        "1fd3727b4a3c7ead4aea8a3ee764e5a43da3d11e184a799c6a68d19f01045ff4",
    )]);
}

#[test]
fn an_exhausted_line_after_a_closed_layout_keeps_the_completed_pair() {
    // Full trees from both pinned YAML oracles. A deeper content line
    // cannot follow a bare implicit key. A colon or physical EOF can.
    let cases = [
        (
            "a: |\n  x\nb\n  c: d\n",
            "acbe1bd700f5d81cddf951457aa03c250e7f0e26028341f775db7a1b9de03d80",
        ),
        (
            "a:\n  - x\nb\n  c: d\n",
            "f74d915681ee16e979e085f602c67672aa00ea3fd81130a1bba45e8c74f63a12",
        ),
        (
            "a: |\n  x\nb",
            "d79e9438d53238d71a1ee5a406fb236533d6a0ad8a730dd966d070a67bc15b74",
        ),
        (
            "a: |\n  x\nb:\n  c: d\n",
            "8c5727c3f9dd8032db35b493475d5dab689dbd393e65d8a40267b87a10f2027b",
        ),
    ];
    assert_cached_dumps(Grammar::Yaml, &cases);
    assert_cached_dumps(Grammar::YamlV0_5_0, &cases);
    let aligned = "root:\n  a: |\n    x\n  b\n  c: d\n";
    assert_cached_dumps(Grammar::Yaml, &[(
        aligned,
        "fd3842d3017f7ec94e1784f289baa6be92d89d7558d88597008b1cba31e137fb",
    )]);
    assert_cached_dumps(Grammar::YamlV0_5_0, &[
        (
            aligned,
            "8d0278e736f8e3ed3feba4aef3525322b7bb68a7018cbd41453d0668ed73247a",
        ),
        (
            "a: |\n  x\nb\n  # c\nc: d\n",
            "5f2e0c2b525a6ff3f6823b831b98228c100e11fc8dd9b8dc8aedf6cec5ce13f5",
        ),
    ]);
    let renamed = YAML_GRAMMAR
        .replace("\"name\": \"yaml\"", "\"name\": \"offside_pair\"")
        .replace("\"block_mapping_pair\"", "\"mapping_entry\"");
    let language = compile_grammar_json(&renamed, Some(YAML_SCANNER)).unwrap();
    assert_aliased_dumps(&language, "block_mapping_pair", "mapping_entry", &cases);
}

#[test]
fn exhausted_scanners_preserve_the_cursor_before_horizontal_padding() {
    // The pinned YAML oracles halt before the padding when neither scanner
    // reading recognizes the header. Valid values keep the same caller.
    let cases = [
        (
            "a: !p ||\n  body\nb: c\n",
            "d1bd203a992506a6716f1ca3c6de5f818595804bb6a6ad394b33734c6ef7f6ab",
        ),
        (
            "a: !p \t||\n  body\nb: c\n",
            "d1bd203a992506a6716f1ca3c6de5f818595804bb6a6ad394b33734c6ef7f6ab",
        ),
        (
            "p: q\na: !p >>",
            "697421fe8a6d3655cabaf2251f9adafc29c3c4d2eb9a47921313daf09ccfd698",
        ),
        (
            "a: !p |\n  body\nb: c\n",
            "78111910c17528f2d890f022972be8bdab441fc6ab15e4532fbf012bb0ae394e",
        ),
        (
            "a: !p x\n  body\nb: c\n",
            "f7d8c9ac6eccaae0993ae3c1a7488167796fb1337023ee3ae0ce83279004369b",
        ),
    ];
    assert_cached_dumps(Grammar::Yaml, &cases);
    assert_cached_dumps(Grammar::YamlV0_5_0, &cases);
    assert_cached_dumps(Grammar::YamlV0_5_0, &[(
        "a: [{x:} 1}]",
        "097715e28222788d461f3e942c11084e5cd56f4f3987024e7cc25c9990badcfb",
    )]);
    let renamed = YAML_GRAMMAR
        .replace("\"name\": \"yaml\"", "\"name\": \"header_boundary\"")
        .replace("\"block_mapping_pair\"", "\"mapping_entry\"");
    let language = compile_grammar_json(&renamed, Some(YAML_SCANNER)).unwrap();
    assert_aliased_dumps(
        &language,
        "block_mapping_pair",
        "mapping_entry",
        &cases[2..],
    );
}

#[test]
fn eof_keeps_the_alias_of_a_complete_optional_value() {
    let cases = [
        (
            "{b:",
            "915293e71ec45d7fbae31a204d5fa8dbee2de82116f660d87bdbe0b73599ec63",
        ),
        (
            "{a: x, b:",
            "f8425cea3d44894dc3a0de382fd880a8b7a293cd4b4ae4b926124fb91a75cce2",
        ),
        (
            "{b:}",
            "5795f7e7a28b135044c978bb2c422eb4161ba406edee5b269fea6c48e912c43b",
        ),
        (
            "{b: value}",
            "29424fb89e8271e5b2e4b7d30b698c13b64f2a4bd427df88bee91bdfe07dfefc",
        ),
    ];
    assert_cached_dumps(Grammar::Yaml, &cases);
    assert_cached_dumps(Grammar::YamlV0_5_0, &cases);
    let renamed = YAML_GRAMMAR
        .replace("\"name\": \"yaml\"", "\"name\": \"optional_member\"")
        .replace("\"flow_pair\"", "\"complete_member\"");
    let language = compile_grammar_json(&renamed, Some(YAML_SCANNER)).unwrap();
    assert_aliased_dumps(&language, "flow_pair", "complete_member", &cases);

    assert_cached_dumps(
        Grammar::Json,
        &[(
            "{\"b\":",
            "1db594efc3cac6e6d0e5cb75ac2a69fa7e7aac2791f6ee02b29efc76e27f6c4f",
        )],
    );
}

#[test]
fn rejected_scanner_line_break_finishes_a_complete_optional_value() {
    assert_cached_dumps(Grammar::YamlV0_5_0, &[
        (
            "a: {b: #c\nnext: a\n",
            "5e471fd9226d40c3d4d17c5d0548cbb13ed2182aad182ae1d74175c139fce458",
        ),
        (
            "a: {b: #c\r\nnext: a\r\n",
            "5e471fd9226d40c3d4d17c5d0548cbb13ed2182aad182ae1d74175c139fce458",
        ),
        (
            "{b:\n  value}",
            "f3410c17fb57b0b03d7663329a9d2a92a2f52dc516fe150485cf348e8cd9c670",
        ),
    ]);
    assert_cached_dumps(Grammar::Yaml, &[(
        "a: \"x #c\nnext: a\n",
        "d0186bded86eac6b27d95cfb68b1b4507ba6518380c1fe737b44fa0f89c61d03",
    )]);
}

#[test]
fn scanner_owned_delimiters_stop_recovery_at_the_observed_end() {
    // Full trees from the pinned 0.7.2 and 0.5.0 oracles.
    let cases = [
        (
            "a: [}x]\nb: 1\n",
            "931483e08875be96d78e44b1aa27ecbb0289e5b6c186710fcc0c8951be5b272b",
        ),
        (
            "unicode: \"café λ\"\"\n",
            "55b676b31e9e935cf7f1dc53fa54b43e3e80470976c6166c6f6d7c8e097dce1a",
        ),
        (
            "a: [x,]\nb: 1\n",
            "8e6a5bc90f539748ee00867176d8e6b0b216683cc076cd66da99099a28b9424c",
        ),
        (
            "a: [{x: y}]\nb: 1\n",
            "dc561a38ec094601a6fcdef0e81f8dff4b57130060bf1e54242d6fb8d8fa326c",
        ),
        (
            "a: [x,\n",
            "594ed4ce325d0bcfb4369b3afb7b29c8bbd17e13ab80210b871ba719afd736bd",
        ),
    ];
    assert_cached_dumps(Grammar::Yaml, &cases);
    assert_cached_dumps(Grammar::Yaml, &[(
        "a: {background: '#111}\nb: [x, y]\n",
        "5674ad9bce415d9df581175eef7c9aa37ff6d40a85461b159f1a16e9ea23a3ef",
    )]);
    assert_cached_dumps(Grammar::YamlV0_5_0, &cases);
    assert_cached_dumps(Grammar::YamlV0_5_0, &[(
        "a: {background: '#111}\nb: [x, y]\n",
        "1f00b9e2cf895c7cdfb2622f9d58f53d977ebb6ceea7248af2f92f7eb0af224c",
    )]);
    let renamed = compile_grammar_json(
        &YAML_GRAMMAR.replace("flw_map_end", "visible_map_edge"),
        Some(&YAML_SCANNER.replace("flw_map_end", "visible_map_edge")),
    )
    .unwrap();
    assert_recovery_dumps(&renamed, &cases);
}

#[test]
fn scanner_tag_handles_leave_an_adjacent_tag_outside_the_tree() {
    // Full TSDUMP/2 trees from the pinned YAML 0.7.2 and 0.5.0 oracles.
    let controls = [
        (
            "a: !name!local 1\nb: !<tag:example.org,2026:app/!part> x\nc: !foo%21bar y\nd: ! z\n",
            "35b943b66bb2c2bf73a742e3b7de2e10e64eacf599aa81eab9665b617b31f99b",
        ),
        (
            "a: !foo! x\nb: ok\n",
            "24df4127ffbe202e56fb05cbcfbe36ae34277daa4b09acd9cdaa80aa8022d1ba",
        ),
    ];
    let current_damaged = include_str!("../../../../corpora/engine-yaml-v1/schema_tags.yaml")
        .replacen("!!int", "!!int!!int", 1);
    assert_cached_dumps(Grammar::Yaml, &[
        (
            &current_damaged,
            "2eb2485060ea4665869372fcb1a3f2f394e1344f00f0393d1e9dd47735e9f449",
        ),
        controls[0],
        controls[1],
    ]);
    let historical_damaged =
        include_str!("../../../../corpora/engine-yaml_v0_5_0-v1/schema_tags.yaml")
            .replacen("!!str", "!!str!!str", 1);
    assert_cached_dumps(Grammar::YamlV0_5_0, &[
        (
            &historical_damaged,
            "67a8f35b30bbf822aad4450d42ab6f24b62152722fa786ddd8e0c70e7fc53f39",
        ),
        controls[0],
        controls[1],
    ]);
}

#[test]
fn scanner_exhaustion_preserves_the_caller_with_a_different_quote_spelling() {
    let grammar = YAML_GRAMMAR.replace(r#""value": "\"""#, r#""value": "@""#);
    let scanner = YAML_SCANNER.replace(r#""\"""#, r#""@""#);
    let pair = lang_cache::cached_pair("yaml quote spelled @", &grammar, Some(&scanner));
    // YAML 0.7.2 oracle tree with the same byte and point coordinates.
    assert_pair_dumps_mapped(
        &pair.0,
        &pair.1,
        &[(
            "a: @\nb: @x@\n",
            "97754c642a2e12043a63dc06551ff56e35e6ca9d7d8a5d59b314640b6624cf06",
        )],
        |_, dump| dump.replace("\t@\t", "\t\"\t"),
    );
}

#[test]
fn eof_group_ownership_survives_a_delimiter_spelling_change() {
    let javascript = [
        (
            "function f(){",
            "57a29722aa87a6bf3975a9cdea828ce22769ec8d984891c965ac71e64802c74d",
        ),
        (
            "if(1){",
            "bd0619574457f9c87ea6075c7149940ddb11824786c2d85293cd350d8c1d1c9b",
        ),
        (
            "function f(){x;}",
            "0c6b04d09264b5a0a24f974317c01b2c0cb0b3e176c7cb8398e17689a17c00c6",
        ),
    ];
    let json = [
        (
            "[0,{\"a\":0",
            "c16ac45f009c2dfaee7ae53165a050092f33c91082c227189af155d8aee25227",
        ),
        (
            &include_str!("../../../../corpora/engine-json-v1/up_main_001.json")[..75],
            "1884ba8faa8e5285a96a2a97fbd65903da9e16133e548e2b638ab06918f4d48c",
        ),
    ];
    // Equal-width substitutions preserve the pinned oracle's coordinates.
    for (key, grammar, scanner, cases) in [
        (
            "javascript braces spelled U+001E U+001F",
            JS_GRAMMAR,
            Some(JS_SCANNER),
            javascript.as_slice(),
        ),
        (
            "json braces spelled U+001E U+001F",
            include_str!("../../../../grammars/json/grammar.json"),
            None,
            json.as_slice(),
        ),
    ] {
        let grammar = grammar
            .replace(r#""value": "{""#, r#""value": "\u001e""#)
            .replace(r#""value": "}""#, r#""value": "\u001f""#);
        let pair = lang_cache::cached_pair(key, &grammar, scanner);
        let renamed: Vec<(String, &str)> = cases
            .iter()
            .map(|&(source, expected)| {
                (
                    source.replace('{', "\u{001e}").replace('}', "\u{001f}"),
                    expected,
                )
            })
            .collect();
        let renamed_refs: Vec<_> = renamed.iter().map(|(s, e)| (s.as_str(), *e)).collect();
        assert_pair_dumps_mapped(&pair.0, &pair.1, &renamed_refs, |_, dump| {
            dump.replace("\t\u{001e}\t", "\t{\t")
                .replace("\t\u{001f}\t", "\t}\t")
        });
    }
}

#[test]
fn recovery_keeps_repeated_literal_boundaries_in_their_callers() {
    let mut renamed_moonbit = cached_language(Grammar::Moonbit).clone();
    renamed_moonbit.name = "compound_receiver".into();
    for symbol in &mut renamed_moonbit.symbols {
        if symbol.name.as_ref() == ">>" {
            symbol.name = "repeated_terminal".into();
        }
    }
    let mut numbers = include_str!("../../../../corpora/engine-moonbit-v1/numbers.mbt").to_owned();
    assert_eq!(&numbers[901..903], ">>");
    numbers.insert_str(903, ">>");
    assert_aliased_dumps(
        &renamed_moonbit,
        ">>",
        "repeated_terminal",
        &[
            (
                "let e = x >>>> 1\ntest \"a\" {}\n",
                "17d3523034842e14d2c40ab35a47d79cbb2544e6446a8042d2f4702df3b509f8",
            ),
            (
                "let e = x >> 1\ntest \"a\" {}\n",
                "e71762428cc5965a05c655f99b471041122651ecbbce28923c9cf4a94fe20064",
            ),
            (
                &numbers,
                "60accaf91fe9befb8a25dbe9508dbd7e547a21f56429f1d1c1402efcf608fe99",
            ),
        ],
    );

    let mut mixin = include_str!("../../../../corpora/engine-ruby-v1/mixin_module.rb").to_owned();
    assert_eq!(&mixin[58..61], "||=");
    mixin.insert_str(61, "||=");
    // The failed receiver observes `|`. An earlier caller accepts the
    // later `||=`, leaving the first assignment operator in ERROR.
    assert_cached_dumps(
        Grammar::Ruby,
        &[(
            &mixin,
            "46d708bffe76526c602932dedd48f6f428909d408d4c0b94bb33fac399617c93",
        )],
    );
    assert_cached_dumps(
        Grammar::Rust,
        &[(
            "fn f() { let e = x >>>> 1; let z = 2; }\n",
            "c733ada2dc214bf9865944a2a50410832fc8cf53ff3d289d91279da64af4df24",
        )],
    );
    assert_cached_dumps(
        Grammar::Go,
        &[(
            "package p\nfunc f() { e := x <<<< 1; _ = e }\n",
            "61423c118a277c68a8ec611dc0b9c3c6fcd3675f99159e99694be95fe565e4d4",
        )],
    );
}

#[test]
fn recovery_line_ending_needs_a_receiver_for_the_next_token() {
    // ta-oracle-new a29d1592. An unfinished header can shift the newline
    // but the document caller can also take the assignment after it.
    assert_cached_dumps(
        Grammar::R,
        &[
            (
                "x <- C:\\t\\v)\"\ny <- 1\nz <- 2\n",
                "f9d543d15585d8ba871028bfd5a1f5f868f188962c06af44b09dbe17362622aa",
            ),
            (
                "x=\"\ny <- 1\n",
                "36dfb73ef2132e3e2439c436ffd3ff4553d336ba0049f6061a91c55bf9182ee8",
            ),
        ],
    );
}

#[test]
fn template_content_needs_a_scanned_boundary() {
    // Both oracle eras leave the same ordinary tokens at unterminated EOF.
    // The modern pin keeps punctuation in a contiguous run before a stop.
    for (grammar, opaque) in [
        (
            Grammar::Javascript,
            "b5eb54b937d360b604402f6913e35bc389f555402bca210075e737dc2fea30c7",
        ),
        (
            Grammar::TypescriptV0_20_3,
            "1c175fc41e9650fb07684a0dea9d6bd53d586332976a8ee187f3c68b04014172",
        ),
    ] {
        assert_cached_dumps(
            grammar,
            &[
                (
                    "const x = `abc",
                    "e49f51222fc631dd3482b3d07ab29bd2df18c3ac7d56d812fc11baf821dc601d",
                ),
                ("const x = `abc}</pre>\n`;", opaque),
            ],
        );
    }
}

#[test]
fn tied_repaired_documents_compare_their_completed_roots() {
    let comments = include_str!("../../../../corpora/engine-dart-v1/comments.dart");
    let mut stray = comments.to_owned();
    assert_eq!(&stray[303..308], "value");
    stray.insert(303, '}');
    // ta-oracle-new a29d1592. Retained 1204 ends at the repair. Retained
    // 1210 repairs the stray closer, then reads more nonterminal extras.
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                &comments[..752],
                "5d7501f907a306ecce25953b962c7e46413d3efffd072622c7732b20d1378bc9",
            ),
            (
                &stray,
                "13554ce02dc2131839063e61d41d74e218e801a4ca9d9db537210bd29500302c",
            ),
            (
                "library a;\n/// d\nvoid f() {",
                "16ac18970ff28eb4df7168ec68bbd69fe14b9f64b797c4c78947452b2e54e3e4",
            ),
            (
                "library a;\nvoid f() {",
                "1f0bbc1b3ccf7b3aa516634a06cab94fda16b3ba1cea8fd0bab2962b5bbb7310",
            ),
            (
                "library a;\nvoid f() {}",
                "0be4e9d2318d45b58bc0f6836ae252ff79007d6a3f279be29d36f1424724929a",
            ),
            (
                "library a;",
                "c6d3003f70444f65f5b5ce8b9b3e80ebc8fd38656c857de6589d915c7321ee0e",
            ),
        ],
    );
}

#[test]
fn an_observed_terminator_can_finish_a_header_before_an_unfinished_body() {
    // Complete dumps from ta-oracle-new a29d1592. The padded literals
    // expose a terminator at the caller. A complete body still owns its opener.
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            (
                "class A {\n",
                "06afbce6190d3e976103d0e33ab60ec49349eaafdd9fd46fcaf0103d0c906146",
            ),
            (
                "class A {\n fun f(x: ",
                "516d5cbc0e2f6dd432b0e5c97476c1101e106e512096dd415621f5a457f6a203",
            ),
            (
                "class A {",
                "972e56455c2e74d69220ddecb85a0700b0238e3955c80d0c22fb18d16aee28a2",
            ),
            (
                "class A {\n}",
                "06d8f4e3828b33d9dcc16883046b576da517541cfc667b84c546a5f48b7eb252",
            ),
            (
                "fun f() {\n",
                "624ab38a3621c7a232588931c6cb15dbf9a9caf06b276022786cf23795c48fd8",
            ),
            (
                "class A {\n a\n",
                "e3eab01843a0a8d065dd5c5da4213f99c22e4a646212221d472d7f31ef8b5c19",
            ),
        ],
    );
}

#[test]
fn eof_insertion_progress_limits_an_empty_document_return() {
    let source = include_str!("../../../../corpora/engine-ruby-v1/class_config.rb").replacen(
        "    end\n    def ready?",
        "    \n    def ready?",
        1,
    );
    // Pinned ta-oracle-new a29d1592. The two padded declarations have the
    // same failed head. One byte beyond the price limit suppresses its pop.
    let padded = |count| format!("class M\nclass C{}\ndef f\nend\nend\n", "x".repeat(count));
    assert_cached_dumps(
        Grammar::Ruby,
        &[
            (
                &padded(61),
                "fc1371b96d559a0fae1b9841dd1dd7750153f851b3655a628e6623109eca1186",
            ),
            (
                &padded(62),
                "912e19b7dbf7014972c6e83700545ca1b6f009b4ea9be9ec8ee7b416a5604bdc",
            ),
            (
                "class M\nclass C\nx\ndef f\nx\nend\nend\n",
                "6283a22c472df182f92116ed764096422033458a5c1aec4c58584bfe46d18b8f",
            ),
            (
                &source,
                "9c7016e8bc874561710088832ed9704cee6e9116e09a5f19bc02151ab1951732",
            ),
        ],
    );
}

#[test]
fn eof_finishes_the_accepting_header_before_the_unfinished_body() {
    let cmp = include_str!("../../../../corpora/kernel-go-heldout-v1/gh_cmp_cmp.go");
    let iter = include_str!("../../../../corpora/kernel-go-heldout-v1/gh_maps_iter.go");
    // ta-oracle-new a29d1592 go --dump2. A real inner close allows the one
    // remaining closer. With two missing closers, EOF keeps the header and
    // the observed line ending completes the inner statement list.
    assert_cached_dumps(
        Grammar::Go,
        &[
            (
                "package p\nfunc f(){\nfor _, x := range a {\nif x != z {\nreturn x\n}\n}\n",
                "7caefa8a5c66926b562ee19b0163144fe0d47ac3440072e128e71f24998890c6",
            ),
            (
                "package p\nfunc f(){\nvar z T\nfor _, x := range a {\n\t",
                "41eb99eec2e542dc495be510a171f3c340c0621877bdc9b581d987503684a14d",
            ),
            (
                "package p\nfunc f(){\nfor _, x := range a {\nif x != z {\nreturn x\n}\n\n",
                "42c629256a9a88d66bf3dcf95f59324ba1d05d664307c795059079a570ba99c5",
            ),
            (
                &cmp[..2046],
                "1c97395ff299642ced822df5da9deb336e6555eb8df9bd43f493e564d46b3799",
            ),
            (
                &iter[..1161],
                "8340ddc297fb5ac1661e3922ee4d6b1006c14c343227a02ee00aa8047bd9d642",
            ),
        ],
    );
}

#[test]
fn an_unfinished_body_keeps_its_own_eof_caller() {
    let linked_list = include_str!("../../../../corpora/engine-moonbit-v1/linked_list.mbt");
    assert_cached_dumps(
        Grammar::Moonbit,
        &[(
            &linked_list[..878],
            "d2456c6cab0493e833058faf1d99ac6cddbbe0ec0781be1f58a50df1d3d10090",
        )],
    );

    // In this grammar the header needs a body. The inserted inner closer
    // can lead to a second repair and complete the visible function.
    assert_cached_dumps(
        Grammar::Javascript,
        &[(
            "function f() {\nwhile (x) {\nif (x) {\nf();\n}\n",
            "bffc8aa35feaa95ec3d4fa59209b2a932cc6bb6bfd290a8a24309ea261a6a1af",
        )],
    );
}

#[test]
fn leading_extras_keep_empty_root_returns_and_exclude_accepting_roots_from_errors() {
    let punycode = include_str!("../../../../corpora/kernel-python-heldout-v1/_punycode.py")
        .replacen(
            "esult = \"\"\n    if len(parts) > 1",
            "esult = \"\"\n     len(parts) > 1",
            1,
        );
    let heldout = include_str!("../../../../corpora/engine-heldout-v1/python/heldout_07.py")
        .replacen(
            "\"string2\"} \"\"\"\n\ndef test(self):",
            "\"string2\"} \"\"\"\n\n test(self):",
            1,
        );
    let heldout = if heldout.contains("def test(self):") {
        include_str!("../../../../corpora/engine-heldout-v1/python/heldout_07.py").replacen(
            "\"string2\"}\"\"\"\n\ndef test(self):",
            "\"string2\"}\"\"\"\n\n test(self):",
            1,
        )
    } else {
        heldout
    };
    assert_cached_dumps(
        Grammar::Python,
        &[
            (
                &punycode,
                "fa628bf158210d5d3195bf02f9e1b1d286f70f834a85ca3bbc2042fcbd6edb8d",
            ),
            (
                &heldout,
                "c2b2a735f9945e7ad32ae87e416d96040dffdb36455f43d4104e55108305f9c3",
            ),
        ],
    );

    let packages = include_str!("../../../../corpora/engine-moonbit-v1/packages.mbt").replacen(
        "  a + b + x + y",
        "  a }+ b + x + y",
        1,
    );
    let numbers = include_str!("../../../../corpora/engine-moonbit-v1/numbers.mbt").replacen(
        " mut s = 0.0\n  for x in xs {\n ",
        " mut s = 0.0\n  }for x in xs {\n ",
        1,
    );
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                &packages,
                "7f7ad9e4a0e69750114e51249b2a149c1ad45305d06888225f80980913d86b87",
            ),
            (
                &numbers,
                "ab568380a50b6fe907e7b1f06cc973c78c08dbec7968c871b95ccdd7b3e07088",
            ),
        ],
    );
}

#[test]
fn eof_handle_completion_selects_applicable_reductions_and_preserves_first_slice_ties() {
    let control_flow = include_str!("../../../../corpora/engine-dart-v1/control_flow.dart");
    let classes = include_str!("../../../../corpora/engine-dart-v1/classes.dart");
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                &classes[..379],
                "fe5f023d666fbf1387179479300606128386ddf36671527111900303a6bd2066",
            ),
            (
                &control_flow[..535],
                "7346064bb5e17181887e62de020328204e5f72a9bdeb439b67cc1abc378c360a",
            ),
        ],
    );

    let bindings = include_str!("../../../../corpora/engine-cpp-v1/structured_bindings.cpp");
    assert_cached_dumps(
        Grammar::Cpp,
        &[(
            &bindings[..164],
            "de1e6e08b95b5449f023df4b002d5443590c895440fdcc2e0b0d27b5213cc737",
        )],
    );

    let config = include_str!("../../../../corpora/engine-ruby-v1/class_config.rb");
    assert_cached_dumps(
        Grammar::Ruby,
        &[(
            &config[..170],
            "8a0c60ffca46f20f9fac492ccb14d77429618ff7b2009904a88b4d17dcd971aa",
        )],
    );

    let closure = include_str!("../../../../corpora/engine-php-v1/closure_capture.php");
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                &closure[..147],
                "b0fa62181eb8529069705ef917770925a212973f9553a395c9faf26fc419c53e",
            ),
            (
                "<?php\nfunction f() {\n  $a += 2",
                "df9fc35efa2d97036438eec0c29afb84f82e1772c23a7ad94ccd4eec01dd3e89",
            ),
        ],
    );

    let functor = include_str!("../../../../corpora/engine-ocaml-v1/functor.ml").replacen(
        "f \"%s=%d\\n\" k v) m\n",
        "f \"%s=%d\\n\" k v m\n",
        1,
    );
    let exceptions = include_str!("../../../../corpora/engine-ocaml-v1/exceptions.ml");
    assert_cached_dumps(
        Grammar::Ocaml,
        &[
            (
                &exceptions[..560],
                "558dc32cd38270ca56e23d55e3bd2d4f78c00e042b3250cb665f7520245b3d35",
            ),
            (
                &functor,
                "907352ddbe239224aa4fc11f19f02f24e29c6652ff1e451caa20c53330163a87",
            ),
            (
                &include_str!("../../../../corpora/engine-ocaml-v1/functor.ml")[..374],
                "73ab06855374236c3110da1d4494c8f57359f6ac42ba6ce1a7039ce3775b75be",
            ),
            (
                "let x = a % v\\n\" tail\n",
                "e16e409946f9f9203d6aba30bc1276743bab7f6143448c968bc778171085a91d",
            ),
            (
                "let x = a % v\\n\" tail\"\n",
                "a5a65f5881d648f3564b68fdd465508ccd98cba4a81290c704e883a2def37f4e",
            ),
            (
                "let x = a % v\n\" tail\n",
                "926f58efc7f0069d4cfad9df76f546e4baa8ba4a8fddf437c5986825cc9ee30e",
            ),
        ],
    );

    let heldout = include_str!("../../../../corpora/engine-heldout-v1/python/heldout_07.py");
    assert_cached_dumps(
        Grammar::Python,
        &[(
            &heldout[..84],
            "771b7b9dcb2f6f396a6ac5c410ced35597ff5186f03fe333f673650eda0c48dc",
        )],
    );
}
