use super::*;

pub(super) use super::lang_cache::{
    assert_pair_dump_digests as expect_dump_digests, cached_pair as cached_language_pair,
    cached_repo_pair,
};

fn expect_tree(language: &Language, source: &str, expected: &str) {
    let loaded = Language::from_bytes(&language.to_bytes()).unwrap();
    expect_dump_digests(&[language, &loaded], &[(source, expected)], "compounds");
}

#[test]
fn a_shared_scanner_checkpoint_keeps_the_compound_recovery_token() {
    let haskell = cached_repo_pair("haskell");
    expect_dump_digests(
        &[&haskell.0, &haskell.1],
        &[
            (
                "f [Int] -> [Int]\nf xs = xs\n",
                "bd96044b1384c066320d58812673fa8c44b0075d0c03a96c052b3de9d2bfcba0",
            ),
            (
                "module M where\n\na = 1\n\nf [Int]-> [Int]\nf xs = xs\n",
                "1f90fad33541300611050a17fb807ab9129819878db4f0e4ddaf182edbc0fdb1",
            ),
            (
                "f [Int]- [Int]\nf xs = xs\n",
                "08d008f945a340b1dbb6f28cfda569ebe20b3f54493c95aa0a11f426497e7488",
            ),
            (
                "f [Int] => [Int]\nf xs = xs\n",
                "e6d975e5807770f2451703689677a3605487049e626f6503aa9f5fe940610be7",
            ),
        ],
        "haskell",
    );
}

#[test]
fn a_guarded_compound_stays_in_its_declared_lexical_context() {
    let haskell = cached_repo_pair("haskell");
    expect_dump_digests(
        &[&haskell.0, &haskell.1],
        &[
            (
                "class (Eq a => C a where\n  f :: a -> a\n",
                "3540b1dd730d7198887961ec5ddd40573452f18b844c29f41d82ef4d5a247efb",
            ),
            (
                "class (Eq a=> C a where\n  f :: a -> a\n",
                "ff240577aeb9241f9708d39a61910846281de2af4a93a20dcb02cea23e022c23",
            ),
            (
                "class Eq a => C a where\n  f :: a -> a\n",
                "c689c7ddb38ed8c6a0232dc93730266817b6732e018e79ac415b9e96d532939d",
            ),
            (
                "class (Eq a) => C a where\n  f :: a -> a\n",
                "5967aaf450448a4e43e313ba3ee8256924c649c2f9f9b102e18751d3dbe6815d",
            ),
            (
                "f :: (Ord a) => [a] -> [a]\nf xs = xs\n",
                "e271108facc9c923c956d62f69a576cbc86e08ef0ad7dda546f7164c7db53cf1",
            ),
        ],
        "haskell",
    );
}

#[test]
fn a_public_reduction_preserves_the_longer_literal() {
    // Full dumps from ta-oracle-new. The same spelling in a value already
    // has an execution action. A range token is absent from the using row.
    let moonbit = cached_repo_pair("moonbit");
    expect_dump_digests(
        &[&moonbit.0, &moonbit.1],
        &[
            (
                "fn f() { let d == x << 2 }",
                "dab7d856332734cd56641d021fa045e44685061aee5c2d289e1056915a7e192b",
            ),
            (
                "fn f() {\n  let d == x << 2\n  let e = x >> 1\n  d + e\n}\n",
                "be1edadb86aa76a0c6334bebea6b2f7d85ae2efeee5a36ef96224e9164087f0b",
            ),
            (
                "fn f() {\n  let d = x == 2\n  d\n}\n",
                "5c5912050bc4aa5d4a04f270c82452100f3dc5df32a9d43f211d0b78925941e9",
            ),
        ],
        "moonbit",
    );
    let csharp = cached_repo_pair("c_sharp");
    expect_dump_digests(
        &[&csharp.0, &csharp.1],
        &[(
            "using A..B;\npublic class C {}\n",
            "e32435c46f3a898a5eebcda4eb3734ed232d09267f45a2919637f86a5a3e9cd6",
        )],
        "c_sharp",
    );
}

#[test]
fn scanner_eof_return_preserves_a_word_at_the_stop_boundary() {
    let kotlin = cached_repo_pair("kotlin");
    // Complete dumps from the pinned black-box oracle. The controls cover a
    // word the receiver can lex itself and one without the scanner marker.
    expect_dump_digests(
        &[&kotlin.0, &kotlin.1],
        &[
            (
                concat!(
                    "class D(age:: Int) {\nval q = \"$who\"\n}\n\n",
                    "class Box<T : Comparable<T>>(var value: T) {\n",
                    "    fun replace(other: T): T {\n",
                    "        val old = value\n        value = other\n",
                    "        return old\n    }\n}\n\ninner class Broken\n",
                ),
                "0fcd16204c71c4c93ca5d8ac3efaa94f600f366e5660e6d42295f8ee3f4892bb",
            ),
            (
                "val a = 1 ]\nval p = \"$who\"\n}\n",
                "eb354b80df010c668462609836da817e5282c62b7d091c1d3b5bf13e35b4595a",
            ),
            (
                "val a = 1 ]\nval p = \"who\"\n}\n",
                "8c86b1731cf617bce70eec5f1c1fa4267181b178913c2dda200c808b18c8947a",
            ),
        ],
        "kotlin",
    );
}

#[test]
fn doubled_literal_in_a_single_punctuation_receiver() {
    // CLI 0.25.10, observed as complete trees. The same spelling splits when
    // the grammar has a real adjacent use, and stays whole when admitted.
    for (adjacent, expected) in [
        (
            false,
            "c27f4c2b05aa37928957571fc2d13942a5d2fa9056081b0695a03d146ce522b5",
        ),
        (
            true,
            "7b1c8ff67bc7ce24297d8b59e24cd4b0061b88a0c2fd2650b057a11559352c82",
        ),
    ] {
        let language = compile(
            vec![
                (
                    "source",
                    choice(vec![symbol("decl"), symbol("selection"), symbol("other")]),
                ),
                (
                    "decl",
                    seq(vec![
                        string("name"),
                        symbol("word"),
                        string("~"),
                        symbol("word"),
                    ]),
                ),
                (
                    "selection",
                    seq(vec![
                        string("scope"),
                        symbol("word"),
                        choice(vec![string("~"), string("~~")]),
                        symbol("word"),
                    ]),
                ),
                (
                    "other",
                    seq(vec![
                        string("inner"),
                        string("~"),
                        string(if adjacent { "~~" } else { "|" }),
                        symbol("word"),
                    ]),
                ),
                ("word", pattern("[a-z]+")),
            ],
            None,
            vec![pattern(r"\s")],
        );
        expect_tree(&language, "name x ~~ y", expected);
        expect_tree(
            &language,
            "scope x ~~ y",
            "5790c019f210a0f410e292bf7a50b3df9d7670bb7a684a919ab4ac7882caa86f",
        );
        if adjacent {
            expect_tree(
                &language,
                "inner ~~~ y",
                "1c2015b53c54e239e59956f45de0db34cb8c982ebe4da5ac6083d1622db4714e",
            );
        }
    }

    let kotlin = cached_repo_pair("kotlin");
    expect_dump_digests(
        &[&kotlin.0, &kotlin.1],
        &[(
            "fun f(x:: Int) {}",
            "dc6e5d269bb3a93227154f3adf8bbc17d0c2a0a9f93a1d941adaa0a76ac8f122",
        )],
        "kotlin",
    );

    // ta-oracle-old, TypeScript 0.20.3. Co-admission in a different scanner
    // mask does not let equality cross the type alias's assignment boundary.
    let typescript = cached_repo_pair("typescript/v0.20.3");
    expect_dump_digests(
        &[&typescript.0, &typescript.1],
        &[
            (
                "type Answer<X> == X;",
                "9f7770f06d51dc5e71b897bb1ae3ef803a4f84c4d73a32714457c3e42de8d07c",
            ),
            (
                "type Answer == X;",
                "0689ea72c06a6926257f4b454667aa3c0713b46623a359a9846ac76b3a4356fc",
            ),
        ],
        "typescript/v0.20.3",
    );
}

#[test]
fn non_observing_reduction_does_not_make_conflicting_compound_portable() {
    // Merged LR reduction `[unit -> "[" ident "]" ., {"...", ".."}]` holds both
    // `...` and `..` in one non-observing lookahead set without co-admitting
    // them in any observing state. `...` can swallow `..` + `.` (from `frac`),
    // so an uninvited path receiver (`fn a...)`) must split `..` + `.` while an
    // invited slot (`k1 [x] ...`) keeps `spread`.
    let custom_grammar = r##"{
        "name": "non_observing_compound",
        "word": "ident",
        "extras": [
            {"type": "PATTERN", "value": "\\s+"},
            {"type": "SYMBOL", "name": "comment"}
        ],
        "rules": {
            "start": {"type": "CHOICE", "members": [
                {"type": "SEQ", "members": [
                    {"type": "STRING", "value": "fn"},
                    {"type": "SYMBOL", "name": "path"},
                    {"type": "STRING", "value": "("},
                    {"type": "CHOICE", "members": [
                        {"type": "SYMBOL", "name": "spread"},
                        {"type": "BLANK"}
                    ]},
                    {"type": "STRING", "value": ")"}
                ]},
                {"type": "SEQ", "members": [
                    {"type": "STRING", "value": "k2"},
                    {"type": "SYMBOL", "name": "ident"},
                    {"type": "STRING", "value": ".."},
                    {"type": "SYMBOL", "name": "atom"}
                ]}
            ]},
            "path": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "REPEAT", "content": {"type": "SEQ", "members": [
                    {"type": "STRING", "value": "."},
                    {"type": "SYMBOL", "name": "ident"}
                ]}}
            ]},
            "atom": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "spread"},
                {"type": "SEQ", "members": [
                    {"type": "STRING", "value": "."},
                    {"type": "SYMBOL", "name": "ident"}
                ]},
                {"type": "SYMBOL", "name": "frac"},
                {"type": "SYMBOL", "name": "ident"}
            ]},
            "comment": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "#"},
                {"type": "PATTERN", "value": "[^\\n]*"}
            ]},
            "spread": {"type": "STRING", "value": "..."},
            "frac": {"type": "PATTERN", "value": "\\.[0-9]+"},
            "ident": {"type": "PATTERN", "value": "[a-z][a-z0-9]*"}
        }
    }"##;
    let custom_language = compile_grammar_json(custom_grammar, None).unwrap();
    let uninvited =
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(&custom_language, b"fn a...)"));
    assert!(
        !uninvited.contains("\tspread\t"),
        "uninvited path receiver must not borrow error-excluded spread:\n{uninvited}"
    );
    let invited =
        tensor_engine::dump::dump2(&tensor_engine::parse::parse(&custom_language, b"fn a(...)"));
    assert!(
        invited.contains("\tspread\t5\t8\t") && !invited.contains("ERROR"),
        "invited parameter slot must retain spread:\n{invited}"
    );

    let lua = cached_repo_pair("lua");
    expect_dump_digests(
        &[&lua.0, &lua.1],
        &[
            (
                "function f...) return ... end\n",
                "7c6da275ca5ace01e5e9b02a06ae406b8e6234ca46be88305e6ae94b1b86eec7",
            ),
            (
                "function f(...) return ... end\n",
                "6f13aa337d30d803ca1370e0586ba92f001bec490ed15c7e0dadcd36f333bffd",
            ),
        ],
        "lua",
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn operator_receiver_with_patterns_and_externals_widens_borrowed_keywords() {
    let custom_grammar = r#"{
        "name": "operator_receiver_widening",
        "extras": [{"type": "PATTERN", "value": "\\s+"}],
        "externals": [
            {"type": "SYMBOL", "name": "_ext_op"},
            {"type": "SYMBOL", "name": "_ext_guard"}
        ],
        "rules": {
            "start": {"type": "REPEAT1", "content": {"type": "SEQ", "members": [
                {"type": "CHOICE", "members": [
                    {"type": "SYMBOL", "name": "op_decl"},
                    {"type": "SYMBOL", "name": "guard_decl"},
                    {"type": "SYMBOL", "name": "fn_decl"},
                    {"type": "SYMBOL", "name": "ident_stmt"}
                ]},
                {"type": "SYMBOL", "name": "_semi"}
            ]}},
            "_semi": {"type": "STRING", "value": ";"},
            "op_decl": {"type": "SEQ", "members": [
                {"type": "CHOICE", "members": [
                    {"type": "SEQ", "members": [
                        {"type": "STRING", "value": "mod"},
                        {"type": "STRING", "value": "lead"}
                    ]},
                    {"type": "STRING", "value": "post"}
                ]},
                {"type": "STRING", "value": "op"},
                {"type": "SYMBOL", "name": "custom_op"}
            ]},
            "fn_decl": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "fn"},
                {"type": "CHOICE", "members": [
                    {"type": "SYMBOL", "name": "ident"},
                    {"type": "SYMBOL", "name": "custom_op"}
                ]}
            ]},
            "ident_stmt": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": ":"}
            ]},
            "custom_op": {"type": "CHOICE", "members": [
                {"type": "STRING", "value": "!"},
                {"type": "SYMBOL", "name": "_slash_star"},
                {"type": "SYMBOL", "name": "_ext_op"}
            ]},
            "guard_decl": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "chk"},
                {"type": "CHOICE", "members": [
                    {"type": "STRING", "value": "!"},
                    {"type": "SYMBOL", "name": "_ext_guard"}
                ]},
                {"type": "STRING", "value": "!"}
            ]},
            "ident": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "_ident"},
                {"type": "STRING", "value": "soft"}
            ]},
            "_slash_star": {"type": "TOKEN", "content": {"type": "PATTERN", "value": "/+\\*+"}},
            "_ident": {"type": "PATTERN", "value": "[a-z_]+"}
        }
    }"#;
    let custom_scanner = r#"{
        "version": 1,
        "tokens": [
            {"external": "_ext_op", "primitive": "pattern", "recovery": true, "skip": "space", "pattern": "![!=]+"},
            {"external": "_ext_guard", "primitive": "literal", "recovery": true, "skip": "space", "text": "guard", "word": true}
        ]
    }"#;
    let custom_language = compile_grammar_json(custom_grammar, Some(custom_scanner)).unwrap();
    let widened = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
        &custom_language,
        b"mod lead op \npost op !!;\n",
    ));
    assert!(
        !widened.contains("\tpost\t") && widened.contains("\top\t18\t20\t"),
        "operator receiver with pattern + punctuation external must widen borrowed keyword:\n{widened}"
    );
    let shared_cont = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
        &custom_language,
        b"mod lead op \nsoft op !!;\n",
    ));
    assert!(
        shared_cont.contains("\tsoft\t13\t17\t"),
        "contextual keyword sharing reduction with _ident must stay visible:\n{shared_cont}"
    );
    let mixed_ext = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
        &custom_language,
        b"chk post !;\n",
    ));
    assert!(
        mixed_ext.contains("\tpost\t4\t8\t"),
        "receiver admitting word-starting external must stay mixed and not widen:\n{mixed_ext}"
    );

    let swift = cached_repo_pair("swift");
    expect_dump_digests(
        &[&swift.0, &swift.1],
        &[
            (
                "prefix operator \npostfix operator !!\n",
                "8a55d5b952b1f303f496230998e9100cb8ebf4cbea82969f09d479b076ee3eb3",
            ),
            (
                "prefix operator \nlazy operator !!\n",
                "f3ebe5c44a2b9309894dfbdd613060e4b4db261eb2d3e2a5e75e87b1fe6b9cee",
            ),
        ],
        "swift",
    );
}
