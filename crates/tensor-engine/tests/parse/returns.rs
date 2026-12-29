use crate::parse::{Grammar, assert_cached_dumps, cached_pair, compile_grammar_json};
use tensor_engine::{parse::parse, Language};

#[path = "caller_order.rs"]
mod caller_order;
#[path = "eof_cohort.rs"]
mod eof_cohort;

#[test]
fn a_recovery_word_can_fill_the_previous_operand_slot() {
    // Pinned Bash oracle a29d1592. The second operand is parsed in the
    // caller of the first, including when the error scanner sees an empty
    // placeholder. A separator can instead finish the pending group, while
    // bare arithmetic statements and actual empty assignments keep their trees.
    assert_cached_dumps(
        Grammar::Bash,
        &[
            (
                "((x += i  2))",
                "92371e54c1ed8fed1a534c81c88d9d395bfa1842369ff6245616485d05522087",
            ),
            (
                "((x += i  x))",
                "2611ba95c568d9705baec019b3d9ee039ef86235c2e873773e78bc324ed21719",
            ),
            (
                "((x += i  +2))",
                "8e63099c655eed2e6301108a2cf971b652246a878c754bfda9c3fa24c52acffb",
            ),
            (
                "((i ; 2))",
                "065a0aba5e0b4675716d723a1455dba764694e652d42a9ec5035546c3d84bac0",
            ),
            (
                "x=$((i 2))",
                "8b022d50d3e440b1c3beded4afc63c315d6d30df306963e8a056802ee0e37c72",
            ),
            (
                "x=$(($z 4))",
                "bfce9cbf3962860c0165833748b47915e2f72237d57778f6b0c4e4916691f710",
            ),
            (
                "echo $((i ; 2))",
                "bcaae5c5506d497bfdc2dd198bb52916b3f20a5b837b6635c52212d839850fd7",
            ),
            (
                "x=$((i ; 2))",
                "a59c49d5b5a6ca5123b4a2db1ba11a1ad4ddfd21f55383a3c6c979687a25f375",
            ),
            (
                "declare -A ports=([",
                "5ae58bd192c7643447732dedbb502facacfaabd09874557c6a947dfb42b24a40",
            ),
            (
                "x=",
                "ee6f8c5aaa6d9f110567218bb98cc1df2fdca3d1bf889d2e2496553d80491eb5",
            ),
            (
                "x=\necho \"$x\"",
                "9befdea2055f65f3cc01fee1837a6cc9ad9c00dbec2fa576ad874e56efe04816",
            ),
        ],
    );
}

fn alias_literal(part: &mut tensor_json::Value, literal: &str, alias: &str) {
    match part {
        tensor_json::Value::Object(fields) => {
            if fields.get("type").and_then(tensor_json::Value::as_str) == Some("STRING")
                && fields.get("value").and_then(tensor_json::Value::as_str) == Some(literal)
            {
                *part = tensor_json::json!({
                    "type": "ALIAS",
                    "value": alias,
                    "named": false,
                    "content": part.take()
                });
                return;
            }
            for child in fields.values_mut() {
                alias_literal(child, literal, alias);
            }
        }
        tensor_json::Value::Array(parts) => {
            for child in parts {
                alias_literal(child, literal, alias);
            }
        }
        _ => {}
    }
}

fn assert_aliased_dumps(compiled: &Language, literal: &str, alias: &str, cases: &[(&str, &str)]) {
    let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
    let displayed = format!("\t{alias}\t");
    let original = format!("\t{literal}\t");
    crate::parse::assert_pair_dumps_mapped(compiled, &loaded, cases, |source, dump| {
        assert!(dump.contains(&displayed), "{source:?}\n{dump}");
        dump.replace(&displayed, &original)
    });
}

fn assert_aliased_grammar(
    grammar_json: &str,
    scanner_json: Option<&str>,
    literal: &str,
    alias: &str,
    cases: &[(&str, &str)],
) {
    let mut grammar: tensor_json::Value = tensor_json::from_str(grammar_json).unwrap();
    alias_literal(&mut grammar["rules"], literal, alias);
    let compiled = compile_grammar_json(&grammar.to_string(), scanner_json).unwrap();
    assert_aliased_dumps(&compiled, literal, alias, cases);
}

#[test]
fn recovery_uses_the_opener_spelling_when_the_tree_displays_an_alias() {
    // Pinned Scala oracle. Only the rendered name of the lexical opener changes.
    let cases = [
        (
            "object A { f(x",
            "aa5cf00c20255265cb42569497680e455b6a06c9db35fb0f5c45d6ee2fc8bd88",
        ),
        (
            "object A { f(x) }",
            "23db1be271343ce80252efc6cacc951596da98518e5367583a5c4da20b8d0a84",
        ),
    ];
    assert_aliased_grammar(
        include_str!("../../../../grammars/scala/grammar.json"),
        Some(include_str!("../../../../grammars/scala/scanner.json")),
        "{",
        "body_open",
        &cases,
    );
}

#[test]
fn an_aliased_quote_preserves_the_unfinished_object_error() {
    // Complete ta-oracle-old (065dd3d4) dumps with the public alias restored.
    let cases = [
        (
            "{\"x\":\"y\"}",
            "6e55c85db1aa4243b2a1c54bf1fb3a17c0fea5910915020412d856a06ce86993",
        ),
        (
            "{\n\"x\":\"y\n",
            "7af7b76113a68fc2d798269b8fa4c6bbce21c595444d7512bd575fb46a465bf2",
        ),
        (
            "[]\n{\"x\":\"y\n",
            "c386a1b98808149559ecd2f8a2fc20b49abee86029bc8cc448a217e5ed26f841",
        ),
    ];
    assert_aliased_grammar(
        include_str!("../../../../grammars/json/grammar.json"),
        None,
        "\"",
        "quote_token",
        &cases,
    );
}

#[test]
fn aliased_braces_preserve_the_completed_caller_at_eof() {
    let source = include_str!("../../../../corpora/engine-hcl-v1/expressions.hcl");
    // Complete source and the 93-byte retained HCL 2097 truncation.
    let cases = [
        (
            source,
            "7b7966c303f4e970cdbda0da5fc5fe261d0cbc94b3cddc9d66cb7b9ed1338566",
        ),
        (
            &source[..93],
            "2bd7118989a6a35f896b911943e19f3a778403818ca60faa2e00c2c971a987d7",
        ),
    ];
    for (literal, alias) in [("{", "block_opener"), ("}", "block_closer")] {
        assert_aliased_grammar(
            include_str!("../../../../grammars/hcl/grammar.json"),
            Some(include_str!("../../../../grammars/hcl/scanner.json")),
            literal,
            alias,
            &cases,
        );
    }
}

#[test]
fn eof_return_preserves_a_header_with_an_unfinished_body() {
    // Pinned ta-oracle-new a29d1592, scala --dump2.
    assert_cached_dumps(
        Grammar::Scala,
        &[
            ("object A { f(x", "aa5cf00c20255265cb42569497680e455b6a06c9db35fb0f5c45d6ee2fc8bd88"),
            ("class A { x =", "e1ccae6099ea6c742070b67e99aed27d0d610a554d8a94480453c605197271df"),
            ("trait A { val x =", "65da20453ecbb966e0ff6cccddbbfde8c7f6661f977b5044afebd46dd8937b48"),
            ("object A {x;", "e0b7efb89bc1278762abbe0132b0d18b4e30eeb08bf1a9b481ba801a22aec060"),
            ("object A { f(x) }", "23db1be271343ce80252efc6cacc951596da98518e5367583a5c4da20b8d0a84"),
        ],
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn eof_closer_checks_which_caller_owns_the_completed_body() {
    // Pinned ta-oracle-new a29d1592, and ta-oracle-old 065dd3d4 for Go.
    let r = [
        (
            "f(value, digits = 2",
            "e0a74b629748051c3a78ae7df5b250cdc78afc63940ca1d1957cc43c2676b304",
        ),
        (
            "f(x, g(y)",
            "1c5a552f2373dde1ffae3c58c1c0a1f5d00bb993f941c9e9f9e50fa4ba7d332a",
        ),
        (
            "f(x, y: z",
            "943aaa8f4def7bdbf041cf5770069844b4c46a8ec7008d341cff9e3a2ecab9f8",
        ),
        (
            "x[y$",
            "a942591e0bffb05fb20a675e5a1143d686f642ef041dc9b06d8c5e23ac73ffc5",
        ),
        (
            "x[y$ ",
            "77310e3242239294114a32807b2ffedb76bb5f08a9338b39444fc0509b440168",
        ),
        (
            "x[y$\n",
            "bd124c23bf137ff91637a78bfb4c5cc3216c0f975d5b874e4c7f7e8d00c12c38",
        ),
        (
            "x[y$ #c",
            "fc8160ccec7b3a8fbb31a7549b381416f0c2b413207dc6e2264126440a73de3f",
        ),
        (
            "x[y::",
            "087477bd44dad66ce2ddd327dff4a22b9af42a572487d38379f24a37d23e4952",
        ),
        (
            "x[[y$",
            "0f06fd4130e4e30cdd9abb52639ce0ca487adf54ad798b86b35d1b2e6d36dc05",
        ),
        (
            "x[y +",
            "4a23fc2a8a476f242959be62eb1d6c233554770b00801c96278f57fe3318d12d",
        ),
        (
            "f(g(y$",
            "37131254a77ae02391afad2eaad5af0c2bcbf5f8934483eecbcdb746d614239c",
        ),
    ];
    let ruby = [
        (
            "f(a,b",
            "2feb6f73c5e7f41752491c1a0201f5961334d1c1896deea13fa59753d41b36ff",
        ),
        (
            "f(x + 1",
            "e9cb85ca49311edc700143b32827fd4f468e2bcb1eb709e682204a516bf9e23b",
        ),
        (
            "f(x #c",
            "204046c584db66db30ce5aad13f177aec068bd5a36278ac96e49949e0bbdfd29",
        ),
        (
            "f(x+1 #c",
            "151e66b5891e3b6755cfd793f39a6453b52aca908439dae4d661cd67ec6ea9cf",
        ),
        (
            "f(a, puts obj\n",
            "68399d11c6455d35b50581d25a3e0e902bcdafad19722fa4d1cbe72f80bc31f6",
        ),
        (
            "f(a, 1r + 2i",
            "e8a6d064f8b6d86d7bba02947ef883b5ec0bca909d5cbb64a22ddc3672f827f8",
        ),
        (
            "f(a, v => w\n",
            "3bfa3ddb15c7409fdbda8b9b09797855a1cd12599991b5900e74c1d8aa289b18",
        ),
        (
            "value = [1, 2].map(\nputs value\n",
            "a2b8fa62ce8abac15d7f5e6d2e1c6c247c6f79b51b7c1f05544e5e75fde21e27",
        ),
    ];
    let julia = [(
        "f(x, y...",
        "9e271ebd440f16c8eda23749e1e4deb60e0323047bc313ad5ac4f9c71591c020",
    )];
    let go = [
        (
            "package p\nfunc f(){x();\nn",
            "871108f2bbf658d310496e2701e79c489e0e0c4b8d90dfb6c063801dc440a213",
        ),
        (
            "package p\nfunc f(){x() //c",
            "8496f8301a3ca69bd7ad6899339e8c68300988eac12426820af1c6727c415f93",
        ),
        (
            "package p\nfunc f(){x() /*c*/",
            "7a6d9f5b7f46af1eb4dbbf53126de13641b790796ec7a799d03d4839438f78d6",
        ),
        (
            "package p\nfunc f(){x()\n<-(chan int(c)) //c",
            "7bea8604a68c6010d06e179a8bca4948a58fd2b4f8aa166e34234b2aa3fca952",
        ),
        (
            "package p\nfunc f(){x()",
            "be598cc6d2539c29397658ef5e398bc5ef00148b1c5500ad08e4832727150446",
        ),
    ];
    for (grammar, cases) in [
        (Grammar::R, r.as_slice()),
        (Grammar::Ruby, ruby.as_slice()),
        (Grammar::Julia, julia.as_slice()),
        (Grammar::GoV0_20_0, go.as_slice()),
    ] {
        assert_cached_dumps(grammar, cases);
    }
}

#[test]
fn eof_insertion_reserves_its_intermediate_receiver() {
    // ta-oracle-new a29d1592 --dump2. The Ruby assignment's rewind reaches
    // a distinct receiver and still competes. A completed value needs no repair.
    let r = [
        ("n <-", "0ec0e5b8e8987457d324bdc08a4e72a249b86366a3123bf724a291e44d8b4760"),
        ("n +\n", "f2bef95f4c8e970d490d35d6010e683023825f27062684d1f8c62e0bb10e8926"),
        ("x <- 1\nn <-", "76814436a52a39f7493f30e4952c0fd8741937b52ffc378f25dcb2cc6dadd32b"),
        ("n <- 1", "e4386dbf35de2049f1eb5975c0a469904bdadf5cdff27928bc47bb37eccd7f9d"),
    ];
    let ruby = [
        ("n +", "6197b14bac34249b985e393edf9c8d0a144922fca4060721d6faec6362a7e241"),
        ("n =", "f8444f0d7742db1dc16390edd996cad67647af2c23d82fdd75380bfd422a3684"),
    ];
    let lua = [
        ("n = x +", "b01ef9b1d90ec739bea67576984f9f8b54469d108a1a9bf70b387233b35119f5"),
        ("n =", "a400c44870fdcc1a14e4882d548b81ab276d30ded5ec29af63dfc45d24c5f424"),
    ];
    for (grammar, cases) in [
        (Grammar::R, r.as_slice()),
        (Grammar::Ruby, ruby.as_slice()),
        (Grammar::Lua, lua.as_slice()),
    ] {
        assert_cached_dumps(grammar, cases);
    }
}

#[test]
fn eof_missing_literal_can_finish_its_visible_owner_through_a_hidden_unit() {
    // ta-oracle-new a29d1592 php --dump2. The literal semicolon closes the
    // foreach statement at EOF. A close tag supplies the scanner alternative.
    assert_cached_dumps(
        Grammar::Php,
        &[
            ("<?php foreach ($a as $b)", "aafebfc6bb1a970cf122296d6324f19c91de0d5131f5e050477a2e7ad2673d77"),
            ("<?php foreach ($a as $b) ?>", "75ac52f76219609628475e9f984fe2f1f67203afafa5f676b2020fe6ec3e15e7"),
            ("<?php foreach ($a as $b);", "0854e125951d120b24747b8f5749f7217dcd2f100b7d3404d32aa101e0492e6f"),
            ("<?php f()", "96c361e3c3dec5c81480970a73f787cd60ff85d1e4c093b0d2eb70236fbbebcb"),
        ],
    );

    let (compiled, loaded) = crate::parse::compile_pair(
        r#"{
            "name": "notices",
            "extras": [{"type": "PATTERN", "value": "[ \\t\\n]+"}],
            "rules": {
                "document": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "message"}},
                "message": {"type": "SEQ", "members": [
                    {"type": "STRING", "value": "note"},
                    {"type": "SYMBOL", "name": "value"},
                    {"type": "SYMBOL", "name": "_boundary"}
                ]},
                "value": {"type": "PATTERN", "value": "[a-z]+"},
                "_boundary": {"type": "CHOICE", "members": [
                    {"type": "STRING", "value": "!"},
                    {"type": "STRING", "value": "."}
                ]}
            }
        }"#,
        None,
    );
    for language in [&compiled, &loaded] {
        let dump = tensor_engine::dump::dump2(&parse(language, b"note item"));
        assert_eq!(
            dump,
            concat!(
                "TSDUMP/2\n",
                "0\tdocument\t0\t9\t0\t0\t0\t9\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\tmessage\t0\t9\t0\t0\t0\t9\t-\tn\t-\t-\t-\t+\t3\n",
                "0.0.0\tnote\t0\t4\t0\t0\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\tvalue\t5\t9\t0\t5\t0\t9\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.2\t!\t9\t9\t0\t9\t0\t9\t-\ta\t-\t+\t-\t+\t0\n",
            )
        );
    }
}

#[test]
fn a_pattern_token_cannot_close_a_recovery_group() {
    // Pinned OCaml observer 46f3822e. The second pattern leaf reaches the
    // real closer after recovery. The complete declaration is a control.
    assert_cached_dumps(
        Grammar::Ocaml,
        &[
            ("let f ( = (h ^ \":\" ^ a b)", "41e8c92ae4eadace76ee3f4fc423c438d14530c3cd968dd11b853cfb06eb742c"),
            ("let f ( = M.(h ^ \":\" ^ a b)", "4a525b12bef385d53fa3b4dc028cd56b2a059506c8a93000de3a10d4e2a80f6d"),
            ("let f x = (h ^ \":\" ^ a b)", "0f98ee3410efb67cc02742a107307d9f506a8176f6c2dae5891c5d8b8a273fdf"),
        ],
    );
}

#[test]
fn an_eof_rewind_competes_on_the_suffix_it_actually_discards() {
    // Complete dumps from ta-oracle-new (a29d1592). A scalar in a statement
    // still needing a terminator belongs to the unfinished body. With a real
    // terminator the same return can complete before the error.
    assert_cached_dumps(
        Grammar::Php,
        &[
            ("<?php\nfunction f() { return $x", "748e8a90f75b9a61e8ad2f687a9e88e3b99d7eae6baff2138dfb3bee4539b6ef"),
            ("<?php\nfunction f() { return $x;", "64fe70ad1db74354202c5ea4e2261c492c3e645b0936edca074f064e8c9ea990"),
        ],
    );
    assert_cached_dumps(
        Grammar::Dart,
        &[
            ("void keep() {}\nclass C { int member", "1238a589307d7f752374a0693d05fb1ce2eebbbdbce6e5a175c7e484c51ce2cb"),
            ("import \"a\";\nvoid keep() {}\nvoid f(int a, {int b = 0}", "6a3ef20f2a10978bb58f7ced25598485d47ff73da5b97f180797ebcf1765ef57"),
            ("import \"a\";\nvoid keep() {}\nvoid f({int b = 0}", "b1099018df33c0e0d772ea5244204abd5f0953c2e8e74ae180a362fe44655126"),
        ],
    );
}

fn assert_recovery_dumps(compiled: &Language, cases: &[(&str, &str)]) {
    let loaded = Language::from_bytes(&compiled.to_bytes()).unwrap();
    crate::parse::assert_pair_dumps(compiled, &loaded, cases);
}

#[test]
fn eof_can_close_an_empty_body_without_preempting_a_cheaper_return() {
    // Complete dumps from ta-oracle-new (a29d1592). A closed header can
    // accept EOF with one missing closer. The shorter bare introducer also
    // admits a cheaper return to the document.
    let pattern = include_str!("../../../../corpora/engine-ruby-v1/case_pattern.rb");
    assert_cached_dumps(
        Grammar::Ruby,
        &[
            (&pattern[..19], "cae707bc1b64a2322d466fd93317491587c0791b0a667841701320e13f5ff8ad"),
            ("def f\n  ", "1c9ed3e1bb288ad84b87e97ebb65a27a3c116bb5ac6f241e7509355a3ea1c77c"),
            ("if a\n", "582d399b0015ce19d076d4554ef544aaec2efbd1c139b19e6baac8710733041e"),
            ("begin\n", "a42e0bb6446ec398f2433315a988ace4853671c3639fe597695cb6eb8980c990"),
            ("module A\nclass B\nend\n", "c1685479e1baa1debe551660f1cd3ed94537747d4479b927f264f59d6c953fd5"),
        ],
    );
}

#[test]
fn eof_keeps_an_unfinished_group_in_its_active_caller() {
    // Complete dumps from ta-oracle-new (a29d1592). The call's caller is
    // unfinished, while the required parameter and enum groups can return
    // to the empty document. The last LF still belongs to the halted root.
    let report = include_str!("../../../../corpora/engine-ruby-v1/legacy_report.rb");
    assert_cached_dumps(
        Grammar::Ruby,
        &[
            (&report[..545], "1161b9ad044f8f57c33480334bc35dc24ea84e95511eab023e386069d168d7fc"),
            ("def f\n  y(", "f6a66eea53995f106da175302ead40982a32ba96f739a62eba9239888719dc2e"),
            ("def f\n  y(\n", "4eef3c711b48b4f5889d69990d2b93f24d591d8e5624739745a88620dd3da33f"),
            ("def f\n  x = y(:w)\n", "8596d185c9c898d8c1dc7e7d1c1fc1d867ed38e6d66c3ba775f9096a51b89837"),
        ],
    );
    assert_cached_dumps(
        Grammar::Dart,
        &[
            ("void f(", "3077ed5a1ee7357f951b9b54af585ae38d7503d116c1e03598e6d49d753b5f2e"),
            ("enum E { a(", "f8fbf1287a6f7ed503dfd1da7145bcb8736a15c8e37c485ca370952e784b0d48"),
        ],
    );
}

#[test]
fn eof_can_return_to_the_caller_of_an_observed_layout_body() {
    let imports = include_str!("../../../../corpora/engine-haskell-v1/01_module_imports.hs");
    let monads = include_str!("../../../../corpora/engine-haskell-v1/11_monads.hs");
    // ta-oracle-new a29d1592 --dump2. The incomplete record leaves the
    // completed module header outside ERROR, including before EOF padding.
    // The other truncation and the complete module keep their caller choices.
    assert_cached_dumps(
        Grammar::Haskell,
        &[
            (&imports[..652], "a0a9a56bafc2d2bb490ad9b297aca05c4519b0b3fb3ee489c63e94589613b427"),
            (&imports[..667], "5ed3ec0576cc34da809758e36d0b3da5a4ff42826456a0b6e347633c2c9fde61"),
            (&monads[..294], "f1c6cbcf7619fa42ccff2e09e2506947e3ede66274a28208143080601b768127"),
            (imports, "18e300eef2858e90bf2d9d1362e63448123c5bbbfd1d682f697db406a6f335d5"),
        ],
    );
}

#[test]
fn eof_preserves_the_order_of_readings_after_shared_punctuation() {
    // Complete dumps from ta-oracle-new (a29d1592).
    assert_cached_dumps(
        Grammar::Cpp,
        &[
            ("void f(X<A::B,", "a80d23a78634371b72f6261acd5e8667063a7e1768be96a22382a080c9744d80"),
            ("void f(X<A::B,int> x);", "4f6aabf1812fc77373dc3efd8340bed299ea0e5701bff1dd008d35e656c3cfe9"),
        ],
    );
    let shapes = include_str!("../../../../corpora/engine-moonbit-v1/shapes.mbt");
    let (before_arm, _) = shapes.split_once("Triangle(a, b, c) => a + b + c").unwrap();
    let incomplete = format!("{before_arm}Triangle(a, b, c) => a + b +");
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (&incomplete, "41cbac6bf5b8f69a10a412ed76fa88451dbfb830e892df775657bb9993bd49b9"),
            (shapes, "7185ce76584a7989d549e780b6c3ca039f291aad53984568b88ecef404e40c13"),
        ],
    );
}

#[test]
fn eof_separators_keep_the_first_joined_reading_for_recovery() {
    // Complete dumps from ta-oracle-new (a29d1592).
    assert_cached_dumps(
        Grammar::C,
        &[
            ("void f(unsigned a, ", "26fef47c681358e94cfdeb3da1a88b3b09f98b2ef67859982c11fc3cb8e7238d"),
            ("void f(unsigned a, int x);", "e1091c666327eb6c7017b39d7ba510a9899a03e61ae34a43152baebaead30872"),
        ],
    );
}

#[test]
fn eof_prices_a_nested_quote_with_its_observed_content() {
    // Complete dumps from ta-oracle-old (065dd3d4), including the final LF.
    let frozen =
        include_str!("../../../../corpora/engine-json-malformed-v1/unterminated_string.json");
    assert_cached_dumps(
        Grammar::Json,
        &[
            ("{\n\"x\":\"y\n", "7af7b76113a68fc2d798269b8fa4c6bbce21c595444d7512bd575fb46a465bf2"),
            ("[]\n{\"x\":\"y\n", "c386a1b98808149559ecd2f8a2fc20b49abee86029bc8cc448a217e5ed26f841"),
            ("[\"y\n", "0ab4da64849b61196bc4ce015679bf486f77dc86bc43167ae796509c2d5820b2"),
            ("{\"x\":\"\n", "88f69cc3a7cb8737585250fdc83332f9290eeacc544b39c55e4283a568a86901"),
            (frozen, "42db39cf46fc83b9491424aa3a6717344e18f1b01087b5939e9db55bc52cdbe2"),
        ],
    );
}

#[test]
fn eof_return_keeps_the_discarded_qualifier_as_observed() {
    // Complete dumps from ta-oracle-new (a29d1592) and
    // target-old/ta-query-observer (46f3822e). The unfinished qualifier
    // stays raw in the returned ERROR. An observed name still owns its type.
    for (grammar, partial, qualified) in [
        (
            Grammar::Go,
            "098f2a932c0faf75e7834509a51844189eebee5c7ec14faa6ff28254dcf14463",
            "0278d6ae10f99350a146154631184fcd9c48338f902a5235bb874ad452135c92",
        ),
        (
            Grammar::GoV0_20_0,
            "255d35613c73dc60740fe721da576caf907a1c5309d2ea262a8c10d043736b3f",
            "cb6e5d6e01f22f1e54c39715729bd10a68f7bf7a56d3d5d657cc46ab8494f2ce",
        ),
    ] {
        assert_cached_dumps(
            grammar,
            &[
                ("package p\nfunc f() {\n x:=1\n if !x.y() || !x.", partial),
                ("package p\nfunc f() {var y pkg.Word", qualified),
            ],
        );
    }
}

#[test]
fn eof_does_not_extend_an_observed_group_with_two_insertions() {
    // Complete dumps from ta-oracle-new (a29d1592). Removing the
    // return type leaves a real block. Adding an explicit postfix
    // and terminator lets that block serve as an expression.
    let original = include_str!("../../../../corpora/engine-zig-v1/for_capture.zig");
    let missing_type = original.replacen(") i64 {", ")  {", 1);
    let explicit_postfix = format!("{}.*;\n", missing_type.trim_end());
    let with_prefix = include_str!("../../../../corpora/engine-zig-v1/catch_defer.zig")
        .replacen(") void {", ")  {", 1);
    assert_cached_dumps(
        Grammar::Zig,
        &[
            (&missing_type, "0999648e1b671c0e64816e9fa5642aa8467b1b2b75ed3e1fc0a9c1bca39138a9"),
            (&with_prefix, "590ffc7fbaa0b16a98890a3942f1a869735e7099fe3e52aea508b878d3a42850"),
            (&explicit_postfix, "a7202a9055e8118f986f66f3291309a1e18e8cfcfe1565bf96005906f10d892a"),
            (original, "967da1c775b02cdfe801ea2c0d2239d4ef2e041f9191c8dcdfd83b2d55573c2d"),
            (include_str!("../../../../corpora/engine-zig-malformed-v1/missing_brace.zig"), "4334c6ed173b1d1cd9de1f844c257ac70532ebe6553b5e4911f7cb1917d5171f"),
        ],
    );
}

#[test]
fn eof_insertion_competes_only_on_the_unfinished_suffix() {
    // Complete dumps from ta-oracle-new (a29d1592). An invented value and
    // closer compete with a halted suffix after an already complete item.
    let point = include_str!("../../../../corpora/engine-moonbit-v1/point.mbt");
    let (body, _) = point.split_once(" [Point::new(0.0, 0.0)").unwrap();
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            ("fn previous() { 0 }\ntest \"t\" { let x =", "fcf63b67965e610d5ee78365e9355a81856221a1ed00afee58fda33b4bd23d1f"),
            ("fn previous() { 0 }\ntest \"t\" { let x = \n", "bbbb391e38df17d31e88d67cf340f16cf6ce2de499e9028706c6d9cf4da8b89d"),
            ("fn previous() { 0 }\ntest \"t\" { let x = 0 }", "57bc47014311418040bfbb2b8bcb0323773b56f9cf53fda89cb56e893ad96ed2"),
            (body, "fb5b249a976517e45fb7b4a2a8c21ad2e63d02fc62b0a4731ad102dd08625d41"),
        ],
    );
}

#[test]
fn eof_prices_the_same_completed_tail_in_a_rewind_and_a_halt() {
    // Complete dumps from ta-oracle-new (a29d1592).
    assert_cached_dumps(
        Grammar::Perl,
        &[
            (
                "use strict;\nmy @x = sort { $a <=> $b keys %h;\nprint \"x\"\n__DATA__\nx\n",
                "3b431608cc674ebc9664d3cae3c3a8641a456adf18a6366e7fa290d23a64cd74",
            ),
            (
                "use strict;\nmy @x = sort { $a <=> $b keys %h;\nprint \"x\"\n}\n__DATA__\nx\n",
                "70d744748e7563d1e58895e5ddc0c5f1d13caae4682fb6c64245ff76241f5f08",
            ),
        ],
    );
}

#[test]
fn eof_counts_an_operand_proved_by_the_required_root_closer() {
    // Complete dumps from target-old/ta-query-observer (46f3822e).
    assert_cached_dumps(
        Grammar::OcamlType,
        &[
            ("(int", "60ea48a60d4766920f62b5c61d89d5c1548d4b33eae132ba25f68eec9286b529"),
            ("(int)", "5c0c1111be7c504a26bbd987f0b9a6957f7a3efd7ff0c5e368d4d97d52bea92c"),
            ("(", "5eab593f070ca84b0bfca5d512e88083aeaca06ef681f5c0879367cefe3ca87c"),
            ("(module Map.S with type key ", "01134bacef48a0fb4bf7d89982d6f20f3f0cf1f95bcf2c993ab3c83f780d3c21"),
            ("(module S with type key\n", "73bf7c2977c6d2385cb2cea3726d226901bdfa7c3c05682b455085c68ba97af1"),
            ("(module S with type key = int)", "4c897c644b6fafb07b3ade95ae64ed23c4300d93f0145682c71cf66ddeea2aca"),
            // A rejected separator must not reopen the preceding closed group.
            ("[ `A ]| `B ]\n", "54d95a45b573c689fb38b8e9d41de4447295faad35902bca61dfc5e41dde32e8"),
            ("[ `Red ]| `Green | `Rgb of int * int * int ]\n", "d63b0d2b0604fe102ba9991c55ea6fe4babb33c4810c1157d0067dc248452150"),
            ("[ `A | `B ]\n", "fb7e31011b06299d044fd8703620be7c7e33d4e8a5d89cba3660c4964260c42e"),
        ],
    );
}

#[test]
fn rewinding_a_committed_operand_preserves_the_later_argument() {
    let mut cookie =
        include_str!("../../../../corpora/kernel-js-heldout-v1/cookie-signature.js").to_owned();
    assert_eq!(&cookie[330..337], "\"Cookie");
    cookie.insert(330, '"');
    // ta-oracle-new a29d1592 javascript --dump2. The extra byte in `bb`
    // ends the first recovery session before the final argument is read.
    assert_cached_dumps(
        Grammar::Javascript,
        &[
            ("f(\"\"a bb s.\");", "bc4d0e8aa587dcc4e3625beffc1ab3d383b48bd50b2b38da5d569fba603523c3"),
            ("f(\"\"a b s.\");", "24ae7a180455ebf31dd0463941f2aa5d60c1fbafffb6a4c7b6831aa17fc6d53d"),
            ("f(\"\"a bb s .\");", "c51dab319cb458c62bd497ea0691dda7765a890a9cfd1cef4caeb2238205ec4f"),
            ("f(\"\"a bb s?.\");", "4234dcc4a4742c22ae73d9648e8f98e3ae83d537254498a5e1b2d9a2a6abfae3"),
            (cookie.as_str(), "1abf557a1fb1716b1bf17622e7f2ec9df6cbfecf411383a334ad9bb6a3c2f313"),
        ],
    );
}

#[test]
fn a_return_can_shift_a_scanned_alias_of_the_failed_token() {
    let mut options = include_str!("../../../../corpora/engine-ruby-v1/hash_options.rb").to_owned();
    assert_eq!(&options[116..118], "(&");
    options.insert(117, '(');
    // ta-oracle-new a29d1592 ruby --dump2. Returning past the extra opener
    // lets the argument scanner observe `&` and leaves the next call separate.
    assert_cached_dumps(
        Grammar::Ruby,
        &[
            ("f((&:s)\ng()", "4dc14a958d2c77da7ebfb6aecc03262b8aede89133237852c7e731d9efd1fbb3"),
            (options.as_str(), "1b5b69adf953c50c3b0922e852dcd3f9561242f6bca0df8754c61388990fbc88"),
            ("f((x &:s))", "e43ac56ad4b46d7cecdc758c6599b274b7982a0b0826e67e63345e3a49a8d0d5"),
            ("f(&:s)\ng()", "db3337e3ed12e687d97d8e4525fc0b5c6f2d47dd274aba4a45d3c2b281591dad"),
        ],
    );
}

#[test]
fn equal_shift_returns_keep_a_completed_group_intact() {
    let (compiled, loaded) = cached_pair(Grammar::JavascriptV0_20_1);
    for language in [compiled, loaded] {
        // ta-oracle-old 065dd3d4 javascript --dump2.
        let tree = parse(language, b"{f:1,a(,b){a;},x(){}}");
        let statement = tree.root().child(0).unwrap();
        assert_eq!(statement.kind(), "expression_statement");
        let object = statement.child(0).unwrap();
        assert_eq!((object.kind(), object.byte_range()), ("object", 0..21));
        let error = object.child(1).unwrap();
        assert_eq!((error.kind(), error.byte_range()), ("ERROR", 1..14));
        let block = error.child(1).unwrap();
        assert_eq!(
            (block.kind(), block.byte_range()),
            ("statement_block", 10..14)
        );
        let method = object.child(3).unwrap();
        assert_eq!(
            (method.kind(), method.byte_range()),
            ("method_definition", 15..20)
        );
        assert_eq!(object.child(4).unwrap().byte_range(), 20..21);

        let block = parse(language, b"{a(,b){}};");
        assert_eq!(block.root().child(0).unwrap().kind(), "statement_block");
        let clean = parse(language, b"{f:1,a(b){a;},x(){}}");
        assert!(!clean.root().has_error());
    }
}

#[test]
fn equal_shift_returns_keep_comments_outside_the_completed_group() {
    let (compiled, loaded) = cached_pair(Grammar::JavascriptV0_20_1);
    for language in [compiled, loaded] {
        // ta-oracle-old 065dd3d4 javascript --dump2.
        for (source, comment_end) in [
            (b"{f:1,a(,b){a;}/*c*/,x(){}}\n".as_slice(), 19),
            (b"{f:1,a(,b){a;}//c\n,x(){}}\n".as_slice(), 17),
        ] {
            let tree = parse(language, source);
            let statement = tree.root().child(0).unwrap();
            assert_eq!(statement.kind(), "expression_statement");
            let object = statement.child(0).unwrap();
            assert_eq!(object.kind(), "object");
            let error = object.child(1).unwrap();
            assert_eq!((error.kind(), error.byte_range()), ("ERROR", 1..14));
            let comment = object.child(2).unwrap();
            assert_eq!(
                (comment.kind(), comment.byte_range()),
                ("comment", 14..comment_end)
            );
            assert!(comment.is_extra());
            assert_eq!(object.child(4).unwrap().kind(), "method_definition");
        }
    }
}

#[test]
fn equal_shift_returns_keep_the_observed_operand_after_padding() {
    let (compiled, loaded) = cached_pair(Grammar::JavascriptV0_20_1);
    for language in [compiled, loaded] {
        // ta-oracle-old 065dd3d4 javascript --dump2.
        for (source, start, has_comment) in [
            (b"f(x y = z);\n".as_slice(), 4, false),
            (b"f(x /*c*/ y = z);\n".as_slice(), 10, true),
        ] {
            let tree = parse(language, source);
            let call = tree.root().child(0).unwrap().child(0).unwrap();
            let arguments = call.child(1).unwrap();
            let error = arguments.child(1).unwrap();
            assert_eq!((error.kind(), error.byte_range()), ("ERROR", 2..3));
            if has_comment {
                let comment = arguments.child(2).unwrap();
                assert_eq!((comment.kind(), comment.byte_range()), ("comment", 4..9));
            }
            let assignment = arguments.child(2 + u32::from(has_comment)).unwrap();
            assert_eq!(
                (assignment.kind(), assignment.byte_range()),
                ("assignment_expression", start..start + 5)
            );
            let left = assignment.child_by_field_name("left").unwrap();
            assert_eq!(
                (left.kind(), left.byte_range()),
                ("identifier", start..start + 1)
            );
        }
        let clean = parse(language, b"f(x, y = z);\n");
        assert!(!clean.root().has_error());

        let separate_argument = parse(language, b"f(x y, z);\n");
        let call = separate_argument.root().child(0).unwrap().child(0).unwrap();
        let arguments = call.child(1).unwrap();
        let first = arguments.child(1).unwrap();
        assert_eq!((first.kind(), first.byte_range()), ("identifier", 2..3));
        let skipped = arguments.child(2).unwrap();
        assert_eq!((skipped.kind(), skipped.byte_range()), ("ERROR", 4..5));
    }
}

#[test]
fn a_missing_terminator_can_finish_the_earlier_observed_operator() {
    let (compiled, loaded) = cached_pair(Grammar::JavascriptV0_20_1);
    for language in [compiled, loaded] {
        // ta-oracle-old 065dd3d4 javascript --dump2.
        let tree = parse(language, b"a, *b() {yield x;}, c(){} };\n");
        let statement = tree.root().child(0).unwrap();
        let sequence = statement.child(0).unwrap();
        assert_eq!(
            (sequence.kind(), sequence.byte_range()),
            ("sequence_expression", 0..7)
        );
        let comma = sequence.child(1).unwrap();
        assert_eq!((comma.kind(), comma.byte_range()), (",", 1..2));
        let error = sequence.child(2).unwrap();
        assert_eq!((error.kind(), error.byte_range()), ("ERROR", 3..4));
        assert_eq!(error.child(0).unwrap().kind(), "*");
        let terminator = statement.child(1).unwrap();
        assert_eq!((terminator.kind(), terminator.byte_range()), (";", 7..7));
        assert!(terminator.is_missing());
        assert_eq!(
            tree.root().child(1).unwrap().child(0).unwrap().kind(),
            "object"
        );

        let continued = parse(language, b"{a:1},\n *b() {}, c(){} };\n");
        let sequence = continued.root().child(0).unwrap().child(0).unwrap();
        let binary = sequence.child(0).unwrap();
        assert_eq!(
            (binary.kind(), binary.byte_range()),
            ("binary_expression", 0..15)
        );
    }
}

#[test]
fn an_inadmissible_return_cannot_hide_a_later_caller() {
    // ta-oracle-old 065dd3d4 javascript --dump2. Retained witness 3002.
    let source = b"\n{\n  foo: true,\n\n  add(a, b) {\n    return a + b;\n  },\n\n  get bar() { return c; },\n\n  set bar(a) { c = a; }},\n\n  *barGenerator() { yield c; },\n\n  get() { return 1; }\n};\n\n";
    let (compiled, loaded) = cached_pair(Grammar::JavascriptV0_20_1);
    for language in [compiled, loaded] {
        let tree = parse(language, source);
        let root = tree.root();
        assert_eq!(root.child_count(), 2);
        let trailing = root.child(1).unwrap().child(0).unwrap();
        assert_eq!(
            (trailing.kind(), trailing.byte_range()),
            ("object", 128..166)
        );
        let error = trailing.child(1).unwrap();
        assert_eq!((error.kind(), error.byte_range()), ("ERROR", 130..140));
        let comma = trailing.child(2).unwrap();
        assert_eq!((comma.kind(), comma.byte_range()), (",", 140..141));
        let method = trailing.child(3).unwrap();
        assert_eq!(
            (method.kind(), method.byte_range()),
            ("method_definition", 145..164)
        );
        let dump = tensor_engine::dump::dump2(&tree);
        let digest = crate::parse::sha256_hex(&dump);
        assert_eq!(
            digest, "fdbded34807a0ec423751f003bc5733b7013b5009daa4f8a04d0132175584b2e",
            "{dump}"
        );
    }
}

#[test]
fn a_hidden_reduction_can_reserve_a_sibling_shift_after_recovery() {
    let mut linked_list =
        include_str!("../../../../corpora/engine-moonbit-v1/linked_list.mbt").to_owned();
    assert_eq!(&linked_list[290..291], "{");
    linked_list.insert(291, '}');
    // ta-oracle-new a29d1592 moonbit --dump2. The last case is retained specimen 1294.
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            ("fn f() {\n  f(a) => 1 + 2\n}\n", "9d55711483aaf82371d2e49f863dd31c4a8b5942d71c04d85e45818af0d5e181"),
            ("fn f() {\n  f(a) + 1 + 2\n}\n", "db8029da49da3a4694a5056b4f4129755c5ecece3959503b275588c90b36ad9e"),
            ("fn f() {\n  f(a) => 1\n}\n", "e8f9b0c6f0c7f964bc99fb3db63692e108cf0b7f3c4c8eefa3994df79ab7dfa9"),
            (linked_list.as_str(), "f63349cb26782e019b31695567821b8e24ae00272e90af4608090a5b6d439200"),
        ],
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn a_return_keeps_the_completed_syntax_it_discards_into_error() {
    use tensor_engine::query::{Query, QueryCursor};

    let (compiled, loaded) = cached_pair(Grammar::CSharp);
    let mut enum_methods =
        include_str!("../../../../corpora/engine-csharp-v1/enum_methods.cs").to_owned();
    assert_eq!(&enum_methods[131..137], "return");
    enum_methods.insert(131, '}');
    let mut nested_class =
        include_str!("../../../../corpora/engine-csharp-v1/nested_class.cs").to_owned();
    assert_eq!(&nested_class[14..19], "class");
    nested_class.replace_range(14..19, "");
    let mut repository =
        include_str!("../../../../corpora/engine-csharp-v1/generic_repository.cs").to_owned();
    assert_eq!(&repository[301..302], ";");
    repository.replace_range(301..302, "");
    let mut array_loops =
        include_str!("../../../../corpora/engine-csharp-v1/arrays_loops.cs").to_owned();
    assert_eq!(&array_loops[100..107], "foreach");
    array_loops.replace_range(100..107, "");
    let mut lambda_linq =
        include_str!("../../../../corpora/engine-csharp-v1/lambda_linq.cs").to_owned();
    assert_eq!(&lambda_linq[60..66], "static");
    lambda_linq.insert_str(66, "static");
    // ta-oracle-new a29d1592 c_sharp --dump2. The brace cases exercise a
    // rejected held token after further unary reductions. The bracket and
    // parenthesis cases consume the observation before entering recovery.
    assert_cached_dumps(
        Grammar::CSharp,
        &[
            (
                "public x y z{}",
                "dc3e1b4a3837317b7f82bc4845d1fddc0880a100e3fb36d5b5c0a8c2e751a786",
            ),
            (
                lambda_linq.as_str(),
                "326f501abd535a3321ea25f8932a7d212ac60a791300ebee86d6cc6fab74b7ca",
            ),
            (
                "public x y{}",
                "b5e111fd9ce823647dffdf45d9e8e87990b108ffbde9cbde83de5b407951bee5",
            ),
            (
                "public x y z(){}",
                "652890b7938a8f027bcf6fc8631f57b8f32284cf1982c106cb052c489214ab71",
            ),
            (
                "()",
                "a5c0ac73ce2d56f1f37940ebd9c4f012f238fc7c62b528d40b9ef17fc2a98401",
            ),
            (
                "(){}",
                "50d0ce567b7ae1141d6db5d72eb039e973d7b144bbb921ffa7879ad054abf5cc",
            ),
            (
                array_loops.as_str(),
                "68833ac88cf47796aaceb84c18361ede8c736f8172d13eba5ac4feae4adcf658",
            ),
            (
                "var f=()=>{};",
                "927fee07495c941783d520fe65197a1e31cae3a81b352397851ebd737656d016",
            ),
            (
                "class A{",
                "2632eef8d053c3350d6566614ad6b773ed1b98c25fd94f275df92e80c15b1b1e",
            ),
            (
                "void M(){a=b}",
                "0940009e55a1d9c11f151f821215e6467a46dfc75f8551bdea69db1896bdf0f4",
            ),
            (
                repository.as_str(),
                "5497955f3f8513b0b73f19e3e80c3eb1eb81eda5b9f4603e54f9c5e18d4ba14f",
            ),
            (
                "void M(){a=b;}",
                "462999203f847a896a34b7361500e855df03d368d044b0021068add5379e653d",
            ),
            (
                "void M(){a=b+1}",
                "da52d6bbdb4d117ea49fa85224372d53368952edafcdc25bd1b4e46d17140209",
            ),
            (
                "void M(){a = b ?? c}",
                "a83b060471fd58551c3b4c74c5ba18051335f2b3f8479911a15076f84eb1f083",
            ),
            (
                "{a=b}",
                "b781e0791808d3fae367e1290b6632ac99401bb32cd5407250bc35fb33525c2b",
            ),
            (
                "public A{}",
                "91d6f74baa0e1b4172743e250774d480ecab722d322fcf16ac35b216691f4525",
            ),
            (
                "public A/* c */{}",
                "4a5b7d9f2246ecaf702609b2e5925cda5ee29d4392c7cf22ed79abf4ea3b1548",
            ),
            (
                "public A[]{}",
                "9380a0bdf2a1bcab8b34c1f875ed45587708ae686fa56ab2330bd9c476ea1d15",
            ),
            (
                "public A(){}",
                "92f5508110b57c5004dc3a61bce663fbb895db73338a88c5f1b5fe0c6c50ab2f",
            ),
            (
                "public A+b;",
                "8ce709890845cc0db781fd2c6449271c0c90f7714f76934f2170842c98ece193",
            ),
            (
                nested_class.as_str(),
                "8391f720c95e19dbe24e8fa6857be56414e634d7193d2636def8906754e38748",
            ),
            (
                "class X { string f() {}return status switch { a.b =>\"ok\" }; }\n",
                "6e1b9e76d826c6d0902b600dcc0e24f199afc507abed3a88141dc24dedc40751",
            ),
            (
                "class X { string f() {}return status switch { a . b =>\"ok\" }; }\n",
                "21a27dd0b3fa0bd7a2341e0c82a27e6ce8ab07dba8b1029832e47d92a1b62c9d",
            ),
            (
                "class X { string f() {}return status switch { a/*x*/.b =>\"ok\" }; }\n",
                "eedf172f72aa7fee61917fa781994c70fb90160f34e50c289f502c0aa1a1146a",
            ),
            (
                "class X { string f() {}return status switch { 1.b =>\"ok\" }; }\n",
                "93e1e8a1972f42e8a6ebbfe95f0846af760d42149760973f193938aa2f1ca607",
            ),
            (
                "class X { string f() {return status switch { a.b =>\"ok\" }; } }\n",
                "9e5f9ad558e9a2445ccbf154ebb4674f1fd7a29e612b0b3a105da639da48b4ab",
            ),
            (
                enum_methods.as_str(),
                "4f929be2ef9a9e1971ba87374fe6346c9ce6552634acb68a32676df1d40786ea",
            ),
        ],
    );
    let type_query = Query::new(compiled, "(ERROR (type) @type)").unwrap();
    let lambda_query = Query::new(
        compiled,
        "(ERROR parameters: (parameter_list) @params)\n\
         (lambda_expression parameters: (parameter_list) @params)",
    )
    .unwrap();
    for language in [compiled, loaded] {
        let tree = parse(language, b"public A{}");
        let matches = QueryCursor::new().matches(&type_query, tree.root(), b"public A{}");
        assert_eq!(matches.len(), 1);
        let node = matches[0].captures[0].node;
        assert_eq!((node.kind(), node.byte_range()), ("identifier", 7..8));

        let empty_tuple = parse(language, b"(){}");
        assert!(
            QueryCursor::new()
                .matches(&lambda_query, empty_tuple.root(), b"(){}")
                .is_empty()
        );
        let lambda = parse(language, b"var f=()=>{};");
        let matches = QueryCursor::new().matches(&lambda_query, lambda.root(), b"var f=()=>{};");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].pattern_index, 1);
        assert_eq!(matches[0].captures[0].node.byte_range(), 6..8);
    }
}
