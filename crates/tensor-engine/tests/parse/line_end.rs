use crate::parse::{Grammar, assert_cached_dumps, assert_pair_dumps, cached_language, cached_pair};
use tensor_engine::dump::dump2;
use tensor_engine::parse::parse;

#[test]
fn an_eof_extra_completion_can_price_out_a_document_return() {
    let (compiled, loaded) = cached_pair(Grammar::Dart);
    // Pinned TSDUMP/2. Both sides reach the same rejected state. A byte or
    // a line beyond the price limit leaves the syntax under an ERROR root.
    for (separator, count, expected) in [
        (' ', 85, "8dfef16499b7db14b9f3c7af328aa9d4a3852b1742e519b0e4dd264e5571d1f8"),
        (' ', 86, "ca89036edbd73a49bd3790a7012aed750db7c91a000f83042a5d715ca0ee9114"),
        ('\n', 2, "97a8d1eca8a2ac72682a6b5cce155b1cdd8ba8c244880c181a7047429a988af8"),
        ('\n', 3, "0c0242ccc54b39b5b29a62e96715e3d660b283dd7436ba89418990ff2f9457bb"),
    ] {
        let padding = separator.to_string().repeat(count);
        let source = format!("void f() {{ var x = {padding}a ? b.");
        assert_pair_dumps(compiled, loaded, &[(&source, expected)]);
    }
}

#[test]
fn a_zero_width_terminator_keeps_finished_tree_order_at_eof() {
    // ta-oracle-new a29d1592. All four cases have the same conflict at `::`.
    // A real token lets the two versions converge before document acceptance.
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            ("val ref = A::class;", "3a74c6f6a3b1ca7e42454a664b12adfe7bac5103cab740fadc79822c7ee54efd"),
            ("val ref = A::class\nval x = 1\n", "9273210b8787cb3194c36ff2e346419eacdbe72cc9de4fde8fe8475638d4c7cf"),
            ("val ref = A::class\n", "5187c3eb5f91799a0d8f0fde1e7011598c69cc9c8ca42a846bbf1c33e59ba4ea"),
            ("val ref = A::class // c\n", "8450d62b7ae62a23ba4e72cdc81bea17d8ab36759d579a76ba5e8618b8f1229e"),
        ],
    );
}

#[test]
fn zero_width_terminator_advances_past_a_rejected_end() {
    let cases = [
        (
            "package p\nfunc f(){ x := a.b",
            [
                "f28a5bd5dd97c0a80706e14756d3a3e1312e5513052f8fb83c939698eeeb7948",
                "fb023b3e9e33ab49e794bb38af0281bfffda600dc31bb0544feed6f9be187726",
            ],
        ),
        (
            "package p\nfunc f(){ x := a.",
            [
                "4663b69062a9f7f2757b3d0c1276d929037cad59d5b54f463ef688d0f4188afb",
                "34843f3714c5c470976c19af22b48e8c590af9083740d6c82b94bf94df737af3",
            ],
        ),
        (
            "package p\nfunc f(){ x := a.b ",
            [
                "a5e9bd3b32c5e0d16d4c328a5c3f091ed86965fef4247d9e55533c924e33dc1d",
                "7159470c179c301b20f20d44b1daa45ef54c61b47a84930ddca7bd2b00cb274e",
            ],
        ),
        (
            "package p\nfunc f(){ x := a.b}",
            [
                "8da841c6c6065dadadd9b416fd730756be13dc17bd53b661e2ae842321912f00",
                "e1a914250f7ba6e6df93dd6f44204124fa018ce82614cce2bb011a457a841650",
            ],
        ),
    ];
    // TSDUMP/2 from the modern and historical Go oracles. The complete selector
    // shifts a zero-width terminator and keeps the block with a missing closer.
    for (pin, grammar) in [Grammar::Go, Grammar::GoV0_20_0].into_iter().enumerate() {
        let (compiled, loaded) = cached_pair(grammar);
        for language in [compiled, loaded] {
            for (source, expected) in cases {
                let dump = dump2(&parse(language, source.as_bytes()));
                let digest = crate::parse::sha256_hex(&dump);
                assert_eq!(digest, expected[pin], "pin {pin}, {source:?}\n{dump}");
            }
        }
    }
}

#[test]
fn a_document_return_keeps_the_same_completed_eof_forest() {
    // Pinned Go TSDUMP/2. A return that preserves the completed field or
    // method keeps the document root. The closed group still parses cleanly.
    assert_cached_dumps(
        Grammar::Go,
        &[
            ("struct{f abc", "b08eccf44b7c885ad7999518fd63c82fd4ceb5f423cc57dcf7a18236299bae2e"),
            ("interface{m()abc", "ac1f0701549e2ffc64e76071b905122a4d650d0e08250d497211aa4528018818"),
            ("var a = struct{f abc", "7f205b034789f0881ce775572b239ed69c6973a9614be5683995c12d53a7c931"),
            ("struct{f abc}", "0d9edf0cc2bbec810112c7cb2dacf4d7455b851bd9a53bec0ae52cf52956fa44"),
        ],
    );
}

#[test]
fn an_eof_insertion_cannot_repeat_the_failed_frontier() {
    // Pinned historical TypeScript TSDUMP/2. The invented identifier and
    // another semicolon leave the same failed stack as the first semicolon.
    assert_cached_dumps(
        Grammar::TypescriptV0_20_3,
        &[
            (
                "type Result<T> = { ok: true; value: T  | { ok: false; error: Error };\nexport function unwrap() {}\n",
                "aca1cedcc4c5bf2242734a183edd0783cc60d9d3d2871bda1ec0318e4a9e9915",
            ),
            (
                "type Result<T> = { ok: true; value: T  | { ok: false; error: Error };\nexport function unwrap() {}",
                "37d86c9a260432e3769e5af101d6f57b5827fc0cf6b393ffc4f6a244c55dc29d",
            ),
            (
                "type T = {x: string\n",
                "7aec4de80543a2913ca92010d0d39203c64b6bc6946c35940b081649400bbcea",
            ),
            (
                "type T = {x: string}; export function f() {}\n",
                "4b849c63fbeff6186d3760fad2d155235cf18f3bf55da7fffa5d8120cb65593e",
            ),
        ],
    );
}

#[test]
fn eof_closer_owns_the_observed_header_and_body() {
    // ta-oracle-new a29d1592 with libhcl110 2cbcb69e, TSDUMP/2.
    // The caller keeps its body, and ERROR owns the unfinished tail.
    // The tuple control has a list before the closer but has no header.
    let expressions = include_str!("../../../../corpora/engine-hcl-v1/expressions.hcl");
    let missing_arrow = expressions.replace("k => v if", "k  v if");
    let rejected_closer = expressions.replace("attr    = ", "attr    =} ");
    let nested = include_str!("../../../../corpora/engine-hcl-v1/terraform_block.hcl")
        .replace("\"prod/terraform.tfstate", "prod/terraform.tfstate");
    assert_cached_dumps(
        Grammar::Hcl,
        &[
            (&expressions[..93], "2bd7118989a6a35f896b911943e19f3a778403818ca60faa2e00c2c971a987d7"),
            ("component \"r\" { port = 80\n route = value ?", "612d3fe2152ebe8dc07cedaf9d85d1d1bdcbdc8db100d5f925fd2f8d0891d0f4"),
            (&include_str!("../../../../corpora/engine-hcl-v1/resource_block.hcl")[..161], "a70c45010b0037d3fe8ceb49d3acefa87a347bc3692ec70df6ac79a45674c8c3"),
            (&missing_arrow, "ddac9f6cca7abdbedf8ab269a1b31edfd984806370a9e12330aeaf93ad76a641"),
            (&rejected_closer, "c21dff99ceaa13b8156fec6263d2a7c3aa974f9d119ab906ec09e38219abe70a"),
            (&nested, "ad34b0ef44606a3f89d36c2393dbbe13ee50ea79e4e2f7b69a88464ecb2123fc"),
            (include_str!("../../../../corpora/engine-hcl-malformed-v1/unclosed_bracket.hcl"), "1cdf008257bccc644bb856a98206a66c09dd868c2cc3139f403e1ef540d42110"),
        ],
    );
}

#[test]
fn eof_return_recovers_declared_group_boundaries_with_other_spellings() {
    let grammar = include_str!("../../../../grammars/hcl/grammar.json")
        .replace("\"value\": \"{\"", "\"value\": \"@\"")
        .replace("\"value\": \"}\"", "\"value\": \"~\"");
    let pair = crate::support::lang_cache::cached_pair(
        "hcl respelled group delimiters",
        &grammar,
        Some(include_str!("../../../../grammars/hcl/scanner.json")),
    );
    let (compiled, loaded) = (&pair.0, &pair.1);
    // Equal-width delimiter substitutions preserve the byte and point
    // coordinates of the HCL 1.1.0 oracle trees.
    crate::parse::assert_pair_dumps_mapped(
        compiled,
        loaded,
        &[
            (
                "component \"r\" @ port = 80 ~",
                "6b668e6e63865df916436ba56a75ff8e57f257fdc85ac68220577f69a9779a15",
            ),
            (
                "component \"r\" @ port = 80\n route = value ?",
                "612d3fe2152ebe8dc07cedaf9d85d1d1bdcbdc8db100d5f925fd2f8d0891d0f4",
            ),
        ],
        |_, dump| dump.replace("\t@\t", "\t{\t").replace("\t~\t", "\t}\t"),
    );
}

#[test]
fn eof_insertion_can_use_its_public_receivers_reduction() {
    // The identifier can reduce to a value even when a suffix can
    // extend it. A bare assignment still cannot complete at EOF.
    // The enclosing block can close after a completed template.
    // Its unfinished first item still falls back to an ERROR tree.
    assert_cached_dumps(
        Grammar::Hcl,
        &[
            ("locals { a = 1 ? 1 :", "74c0129038f1d6e07d3496aca10e6f63945a0ec7bddf806adb30f5b3bbd238e3"),
            ("locals { a = 1 ? \"x\" : ", "e11b97ef8873791ca0b0c4301764069a59115b6dbc45d2189c983907ba90e68b"),
            ("locals { b = ", "2a9ef88c56f4531f974f531224a151e94c85311222e49b082d7a33b029469f8a"),
            ("locals { a = 1\n b = \"${x}", "517cfd4d6f03104677aece20f64fe04661a6385881663ddbc44cdee96740e11f"),
            ("locals { a = \"${x}", "f60fc1d5e828c7eb211d311f7665bedb0169893df34143d0ab35aeeaef07167e"),
            ("locals { a = \"${x}\"", "57e98c9576ba61178049efdccf8b817e236a63e7d2e2a9491f99d7c737140c7d"),
        ],
    );
}

#[test]
fn eof_uses_the_closer_that_rejects_an_invented_word() {
    // The rejected word cannot start a new item in the open group. The
    // observed Zig statement is already complete when its word is tried.
    for (grammar, source, expected) in [
        (
            Grammar::Typescript,
            "export interface I { x: T;",
            "07023f531c27a3c347ef4978ce25d3d9c311858ec7dccf86a5bb3b5780ff88bc",
        ),
        (
            Grammar::Ocaml,
            &include_str!("../../../../corpora/engine-ocaml-v1/records.ml")[..186],
            "3a6265c1588db938499fc3e177cdf9f16b134f5466402dfab5a10f3ffbd4e07b",
        ),
        (
            Grammar::Zig,
            include_str!("../../../../corpora/engine-zig-malformed-v1/missing_brace.zig"),
            "4334c6ed173b1d1cd9de1f844c257ac70532ebe6553b5e4911f7cb1917d5171f",
        ),
    ] {
        assert_cached_dumps(grammar, &[(source, expected)]);
    }
}

#[test]
fn eof_keeps_completed_handles_in_unfinished_regions() {
    // Pinned oracle TSDUMP/2. C carries a field through a hidden production.
    // Bash completes a subscript inside a still-open expansion. The OCaml
    // control retains the observed type while its enclosing group is open.
    for (grammar, source, expected) in [
        (Grammar::C, "static const char", "ab4ad362f2a62d2a245091c9f2b865b1cec2f6a909a20172333d000b5459ba63"),
        (Grammar::Bash, r#"for file in "${files[@]"#, "d2dda12a9862eeb5e038db9b8b79255f795bbbbf755cb876c13d1bf3b0f634aa"),
        (
            Grammar::OcamlInterface,
            &include_str!("../../../../corpora/engine-ocaml_interface-v1/exceptions.mli")[..162],
            "a25cb6e2e316bd1e866a5ff0d4c27201db9ae07237a39e1abb86bdfec1c55b29",
        ),
    ] {
        assert_cached_dumps(grammar, &[(source, expected)]);
    }
}

#[test]
fn halted_eof_keeps_a_grammar_alias_without_relabeling_document_returns() {
    let (compiled, loaded) = cached_pair(Grammar::Tsx);
    for (depth, expected) in [
        (12, "387bf20a60a0affe518c429ed66fc0cc8ed38a208a271bf434debcf62a685b03"),
        (14, "ca26071f06bf25f4a6704e238fb63dac8c1fd72e3af22494234238359da9dba3"),
    ] {
        let source = format!("{}{{ property", "(".repeat(depth));
        assert_pair_dumps(compiled, loaded, &[(&source, expected)]);
    }
}

#[test]
fn unobserved_eof_leaves_completion_to_recovery() {
    // Pinned oracle TSDUMP/2. A raw binding keeps its name. A
    // completed annotation keeps its type and the enclosing document.
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                &include_str!("../../../../corpora/engine-moonbit-v1/pipeline.mbt")[..757],
                "896b8ab157d6150afdcd5e18f537ecf7b017829a2aff1603eb40c27a08e1c4b8",
            ),
            (
                "fn g() {\n  let sb : Int",
                "eb71b51b9c9a5a6afc264ef74a847cc488ee629f6470cf7126feec4a1183f5a8",
            ),
        ],
    );
}

#[test]
fn eof_returns_an_unfinished_member_to_its_document_caller() {
    // ta-oracle-new a29d1592 c_sharp --dump2. The unfinished member sits
    // inside ERROR and the document retains any completed declaration.
    assert_cached_dumps(
        Grammar::CSharp,
        &[
            (
                &include_str!("../../../../corpora/engine-csharp-v1/arrays_loops.cs")[..129],
                "1501c988ed7e66c0f8798a136db748b9e9a3f23455da0909903e3e449293618b",
            ),
            ("class C{~C(){", "4b7fdd385f63421df46e9eb428ae88418c57beb860e0fa54c5ac0bfeee7933a3"),
            ("using A;class C{void M(){", "f1f50354aad638015a3b3c2fcb46f6577a61f6202b9c743a6cbc37e6d22feafa"),
            ("class C{C(){", "d53f80248e0fe7d1e3dc5b005a3b9a8b6a2d6a962201540860636357d5bb40db"),
        ],
    );
}

#[test]
fn only_an_independent_eof_action_can_follow_a_rejected_shared_reduction() {
    // The pinned Elixir oracle halts without inserting a value for
    // the keyword pair. The OCaml oracle inserts the observed loop's
    // required `done` and accepts the repaired document.
    for (grammar, source, expected) in [
        (
            Grammar::Elixir,
            &include_str!("../../../../corpora/engine-elixir-v1/ecto_schema.ex")[..369],
            "c25c35e5edbbed580e9f4b6e94b8cd59bb5083ddabe56da8b8e4fe14cc02ed2c",
        ),
        (
            Grammar::Ocaml,
            &include_str!("../../../../corpora/engine-ocaml-v1/imperative.ml")[..360],
            "b8ef6dd4ef10496dd2c991f402a67e6f995abb8109ec953875ba0d3aee88d0f2",
        ),
    ] {
        assert_cached_dumps(grammar, &[(source, expected)]);
    }
}

#[test]
fn eof_terminator_completes_the_observed_handle_after_an_inserted_closer() {
    // ta-oracle-new a29d1592 javascript --dump2. A real closer keeps the
    // declaration even after an earlier repair inside the body.
    assert_cached_dumps(
        Grammar::Javascript,
        &[
            ("function f(){", "57a29722aa87a6bf3975a9cdea828ce22769ec8d984891c965ac71e64802c74d"),
            ("function f(){x; ", "444a68166abd82b6ae0b7a5dfc0000ea049dfb48e2657067446a9dab63ec1d3d"),
            ("export function f(){x; ", "01d107f743a509742fbab79f4ce27d808def0e5e0b9ce2d4fbfbfeac53b2d012"),
            ("function f(){x y;}", "a54157771622c739170dd715937e48e308c26688ba8ec0b8d455607593d7479a"),
            ("if(1){", "bd0619574457f9c87ea6075c7149940ddb11824786c2d85293cd350d8c1d1c9b"),
            ("if(1){x;", "4c597f8d2803e9a6cb2a2e157ec0dff78966472053076ed6499891ad71cfdc0b"),
            ("if(1){}", "2de03408cd22a44e17b47c30a29cae159436e499d67b7af18f651fda3af3f331"),
            ("function f(){x; if(a){", "26588fce4ec884c5ef52b6115e781642befec957d6fa49b839e1e8aeeaddd922"),
            ("function f(){x; if(a){}", "5b79e5253c8276936a86bc3fc50348440dbc6fbe0423a83c9e144aca98a8a713"),
            ("if(a){ if(b){", "c5705beefb0ca01a362d793b9285e2f058ef809e756c63e66b45ea8a3faf5319"),
        ],
    );
}

#[test]
fn eof_return_prices_the_error_marker_and_the_halted_forest_extent() {
    let (compiled, loaded) = cached_pair(Grammar::Javascript);
    // ta-oracle-new a29d1592 javascript --dump2. One byte before the opener
    // changes pop admission. Eight spaces after it bring the halted forest
    // up to the price of the two insertions.
    let prefix = ";\n\nsor.hide = (writableStream = process.stderr) => {";
    for (source, expected) in [
        (format!("{prefix}\n"), "00038a7688a3d2a27105a05341de954cb89b3feba0305903e52fdf5d65cc2e15"),
        (";\n\nso.hide = (writableStream = process.stderr) => {\n".into(), "f6348fd68bb1a668595de99fe62be1605ef2cdac2c46dd214c73017847fd753d"),
        (format!("{prefix}{}", " ".repeat(7)), "f4e1a09ea50a4e694e31a08093e2868dc7922dabe46aaa666b14b1c2cdf50c2a"),
        (format!("{prefix}{}", " ".repeat(8)), "e0951ce5c8d35a0c5d1b67ebf3cb709e105701e991713d520bd93b16021b716c"),
    ] {
        assert_pair_dumps(compiled, loaded, &[(&source, expected)]);
    }
}

#[test]
fn eof_insertion_completes_a_required_body_through_its_caller() {
    // ta-oracle-new a29d1592 javascript --dump2. An inserted empty statement
    // can finish the conditional, then a separate insertion closes the block.
    assert_cached_dumps(
        Grammar::Javascript,
        &[
            (";\n\nx=()=>{if(y)\n", "dee889e2576d9a1997cf34fda7e5778a890a102e799fb81a497d5184ca2ecb3d"),
            ("x=()=>{if(y) f(", "f0d8040932357e893d6b359d6d0e5adb0ab20fa47cc13e12b239589620077a85"),
            ("x=()=>{if(y);", "766637dbc0708a53662dc35b8768c08fa82fa2ba2ba23c4f5047d6c526e40625"),
        ],
    );
}

// TOML and legacy Python with ta-oracle-old (065dd3d4), modern Python,
// Swift and Lua with ta-oracle-new (a29d1592), pinned --dump2 observations.
#[test]
fn rejected_eof_preserves_a_scanner_boundary_after_horizontal_padding() {
    let (compiled, loaded) = cached_pair(Grammar::Toml);
    for language in [compiled, loaded] {
        for (source, kind, offset) in [
            (b"edit = ".as_slice(), "integer", 6),
            (b"pkg =\t", "integer", 5),
            (b"nums = [1,  ", "]", 10),
        ] {
            let repaired = parse(language, source);
            let root = repaired.root();
            let pair = root.child(0).expect("repaired pair");
            assert_eq!(root.child_count(), 1);
            assert_eq!(pair.kind(), "pair", "{source:?}");
            assert_eq!(pair.end_byte() as usize, source.len());
            let value = pair.child(2).expect("pair value");
            let terminal = if kind == "]" {
                assert_eq!(value.kind(), "array");
                assert_eq!(value.end_byte(), offset);
                let closer = value.child(3).expect("inserted closer");
                assert!(closer.is_missing());
                closer
            } else {
                assert!(value.has_error());
                value
            };
            assert_eq!(terminal.kind(), kind);
            assert_eq!(terminal.start_byte(), offset);
            assert_eq!(terminal.end_byte(), offset);
        }

        for source in [b"edit =".as_slice(), b"edit = \n", b"nums = [1,"] {
            let parsed = parse(language, source);
            let error = parsed.root().child(0).expect("unterminated syntax");
            assert_eq!(error.kind(), "ERROR", "{source:?}");
        }
    }
}

#[test]
fn quote_recovery_retains_the_mapping_with_a_renamed_separator() {
    let grammar = include_str!("../../../../grammars/yaml/grammar.json");
    let scanner = include_str!("../../../../grammars/yaml/scanner.json");
    let source =
        include_bytes!("../../../../corpora/engine-yaml-malformed-v1/unterminated_string.yaml");
    let expected =
        include_str!("../../../../corpora/engine-yaml-malformed-v1/unterminated_string.ts2");

    // Only the separator's public kind changes. Its bytes, scanner rows,
    // and required key and optional value stay the same.
    let renamed = grammar.replace(r#""value": ":""#, r#""value": "binding-marker""#);
    let expected = expected.replace("\t:\t", "\tbinding-marker\t");
    let pair =
        crate::support::lang_cache::cached_pair("yaml renamed separator", &renamed, Some(scanner));
    for language in [&pair.0, &pair.1] {
        assert_eq!(dump2(&parse(language, source)), expected);

        // An explicit key attaches its field through a hidden production.
        let explicit = dump2(&parse(language, b"? title\n: \"workspace\nversion: 1\n"));
        let digest = crate::parse::sha256_hex(&explicit);
        assert_eq!(
            digest, "b04e87cc666679876ae9886d6add3cf1b2a3e4bf9b5ca18e2af7ce792d8e659f",
            "{explicit}"
        );
    }
}

#[test]
fn eof_only_returns_through_observed_layout_or_an_exhausted_quote() {
    let python = cached_language(Grammar::Python);
    let unfinished_method = parse(python, b"class C:\n    def f(self");
    assert_eq!(
        unfinished_method.root().to_sexp(),
        "(ERROR (identifier) (identifier) (identifier))"
    );
    let observed_dedent = parse(python, b"class C:\n    f(");
    assert_eq!(
        observed_dedent.root().to_sexp(),
        "(module (class_definition name: (identifier) (ERROR (identifier)) body: (block)))"
    );

    let legacy = cached_language(Grammar::PythonV0_20_4);
    let open_quote = parse(legacy, b"\nmatch command.split():\n    case [\"quit");
    assert_eq!(
        open_quote.root().to_sexp(),
        "(module (match_statement subject: (call function: (attribute object: (identifier) attribute: (identifier)) arguments: (argument_list)) body: (block (ERROR (string_start) (identifier)))))"
    );
}

#[test]
fn eof_reductions_do_not_displace_a_cheaper_return() {
    let (compiled, loaded) = cached_pair(Grammar::Swift);
    let expected = concat!(
        "TSDUMP/2\n",
        "0\tsource_file\t0\t7\t0\t0\t0\t7\t-\tn\t-\t-\t-\t+\t2\n",
        "0.0\tproperty_declaration\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t-\t2\n",
        "0.0.0\tvalue_binding_pattern\t0\t3\t0\t0\t0\t3\t-\tn\t-\t-\t-\t-\t1\n",
        "0.0.0.0\tlet\t0\t3\t0\t0\t0\t3\tmutability\ta\t-\t-\t-\t-\t0\n",
        "0.0.1\tpattern\t4\t5\t0\t4\t0\t5\tname\tn\t-\t-\t-\t-\t1\n",
        "0.0.1.0\tsimple_identifier\t4\t5\t0\t4\t0\t5\tbound_identifier\tn\t-\t-\t-\t-\t0\n",
        "0.1\tERROR\t6\t7\t0\t6\t0\t7\t-\tn\t+\t-\t+\t+\t1\n",
        "0.1.0\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
    );
    for language in [compiled, loaded] {
        assert_eq!(dump2(&parse(language, b"let x =")), expected);
        // ta-oracle-new a29d1592 swift --dump2 keeps the incomplete return
        // and its operator in the same ERROR, with no invented block closer.
        let unfinished = parse(language, b"func f(){return b *");
        let root = unfinished.root();
        let error = if root.is_error() {
            root
        } else {
            root.child(0).expect("unterminated function")
        };
        assert!(error.is_error(), "{}", dump2(&unfinished));
        let operator = error.children().next_back().expect("discarded operator");
        assert_eq!((operator.kind(), operator.byte_range()), ("*", 18..19));

        let complete = parse(language, b"let x = !");
        let root = complete.root();
        assert!(!root.has_error());
        let value = root
            .child(0)
            .and_then(|node| node.child_by_field_name("value"));
        assert_eq!(
            value.map(|node| (node.kind(), node.byte_range())),
            Some(("bang", 8..9))
        );
    }

    let (compiled, loaded) = cached_pair(Grammar::Lua);
    for language in [compiled, loaded] {
        let spacious = parse(language, b"local c = { r =");
        let root = spacious.root();
        assert_eq!(root.kind(), "chunk");
        assert_eq!(root.child(1).map(|node| node.byte_range()), Some(8..15));
        let crowded = parse(language, b"local c = { r = 1, s =");
        let root = crowded.root();
        assert_eq!((root.kind(), root.byte_range()), ("ERROR", 0..22));
    }
}

#[test]
fn eof_closer_preserves_a_completed_unterminated_declaration() {
    // ta-oracle-old css --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Css);
    for language in [compiled, loaded] {
        for (source, declaration_end, missing) in [
            ("a { color: red", 14, true),
            ("a { color: red\n", 14, true),
            ("a { x: f(2)", 11, true),
            ("a { color: red;", 15, true),
            ("a { color: red}", 14, false),
        ] {
            let parsed = parse(language, source.as_bytes());
            let rule = parsed.root().child(0).expect("rule");
            assert_eq!(rule.kind(), "rule_set", "{source}");
            let block = rule.child(1).expect("block");
            let declaration = block.child(1).expect("last declaration");
            assert_eq!(
                (declaration.kind(), declaration.byte_range()),
                ("declaration", 4..declaration_end),
                "{source}"
            );
            let closer = block.child(2).expect("block closer");
            assert_eq!(closer.kind(), "}", "{source}");
            assert_eq!(closer.is_missing(), missing, "{source}");
            let closer_end = if missing {
                declaration_end
            } else {
                u32::try_from(source.len()).unwrap()
            };
            assert_eq!(closer.byte_range(), declaration_end..closer_end, "{source}");
        }
    }
}

#[test]
fn eof_keeps_a_complete_selector_before_optional_arguments() {
    // ta-oracle-old css --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Css);
    for language in [compiled, loaded] {
        for source in [".x::before", "::before", ".x::before "] {
            let parsed = parse(language, source.as_bytes());
            let error = parsed.root().child(0).expect("unfinished rule");
            assert!(error.is_error(), "{source}");
            assert_eq!(error.child_count(), 1, "{source}");
            let selector = error.child(0).expect("completed selector");
            assert_eq!(
                (selector.kind(), selector.byte_range()),
                (
                    "pseudo_element_selector",
                    0..u32::try_from(source.trim_end().len()).unwrap()
                ),
                "{source}"
            );
        }

        for source in [".x:hover", ".x::before("] {
            let parsed = parse(language, source.as_bytes());
            let error = parsed.root().child(0).expect("unfinished rule");
            assert!(error.is_error(), "{source}");
            assert_eq!(
                error.child(0).map(|node| node.kind()),
                Some("class_selector")
            );
        }
    }
}

#[test]
fn eof_document_tie_keeps_the_unfinished_repeat() {
    // ta-oracle-old css --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Css);
    for language in [compiled, loaded] {
        for source in [
            "div {\n a: f(1 2",
            "div {\n a: f(1%2",
            "div {\n a: f(1 /*z*/ 2",
        ] {
            let parsed = parse(language, source.as_bytes());
            let root = parsed.root();
            assert!(root.is_error(), "{source}");
            assert_eq!(
                root.byte_range(),
                0..u32::try_from(source.len()).unwrap(),
                "{source}"
            );
        }
        for source in ["div {\n a: f(1", "div {\n a: f(1 2px"] {
            let parsed = parse(language, source.as_bytes());
            assert_eq!(parsed.root().kind(), "stylesheet", "{source}");
            assert!(parsed.root().child(0).expect("recovered region").is_error());
        }
    }
}

#[test]
fn eof_insertion_uses_the_observed_boundary_of_its_caller() {
    // ta-oracle-new a29d1592 --dump2, pinned Ruby, Julia, Zig and MoonBit grammars.
    for (grammar, controls) in [
        (
            Grammar::Ruby,
            &[
                ("class C\n  def f(x) = ", "2e133ee0189aca34a080a7e67bbc138e67f7788f5d4d3d4fdb3521bb3be703f4"),
                ("class C\n  def f(x) = x + 1\nend\n", "6f65c5de98fa8967903b27dfd93a0abd6ead60ccb738adc18d68e8606929f7a8"),
            ][..],
        ),
        (
            Grammar::Julia,
            &[
                (r#"d = Dict("a" => 1, "b" => 2"#, "fc375451d4f5b9ea043f0f210ad60993b01b412d2ea6b38374ae1c3e01cf55a3"),
                ("grid = [f(x) for x in -", "f314a8a9291d40a27214894a6ca02c5ba82c95dbe829db5174d7a866d80f6b02"),
            ][..],
        ),
        (
            Grammar::Zig,
            &[
                ("pub fn f(a: []const u8) void { for (a, 0..) |v, ", "0681e756e47d22834d8c67adbc67b18f3af96f48af4dcaee4bcbe0af3bc9c566"),
                ("pub fn f() void { for (a,b) |v0,v1,", "d1df84a6a18ed431c6576c0a083a9cbf8b8003eff4092f9d6deda0a2cbd6672d"),
                ("pub fn f(a: []const u8) void { for (a, 0..) |v, i| g(v, i); }", "03470898c0cedc3dd347a53ac840d7e164bc635e985a369e0eb08ab908b5478c"),
            ][..],
        ),
        (
            Grammar::Moonbit,
            &[("fn f() { let x : ", "5581d9d85ced321394a4eb19407152ef1bf0420effd75873e225fa997b62600d")][..],
        ),
    ] {
        assert_cached_dumps(grammar, controls);
    }
}

#[test]
fn eof_return_does_not_discard_an_owned_frontier_completion() {
    // ta-oracle-new a29d1592, TSDUMP/2. The truncated parameter and
    // argument label finish inside still-open groups. A bare opener,
    // a completed statement before a missing brace, and a bare block
    // introducer followed by an incomplete return keep the document caller.
    for (grammar, controls) in [
        (
            Grammar::Zig,
            &[
                (&include_str!("../../../../corpora/engine-zig-v1/catch_defer.zig")[..43], "4ff7f558c6826f4093c9145acb8803e92b88d693f92dd00643e2aefece5cbcd4"),
                (&include_str!("../../../../corpora/engine-zig-v1/catch_defer.zig")[..47], "6385e0e2b1fab1545e0d6b12dde71ec31efffef70fcc4842b9bcaf48d6f4e5d4"),
                ("pub fn logFile(path", "3f9dc2a26f2d1a609b2eb71029039b8fcda25a91ef0ce317805e5623dab19202"),
                ("pub fn logFile(p: i32) void { return;", "6b644e76546dde826b437eda4249d09969ae7eed2862ea87395492d2a33faa33"),
            ][..],
        ),
        (
            Grammar::Dart,
            &[
                (&include_str!("../../../../corpora/engine-dart-v1/control_flow.dart")[..822], "02413969613ae44713086c0541c58a801925346a8f47e593b18dadf0356e86f4"),
                (&include_str!("../../../../corpora/engine-dart-v1/control_flow.dart")[..821], "6bfd6d277d554de917e2e2087d00b72d6a66fd76fcf586aea11ff5dd356aa6ef"),
                ("enum C { a(x: 1), b(", "2c61e99f3d54056663a9bc74d649bfbb98a81d88df95ff02680c425a06f5f874"),
                ("enum C { a(x: 1), b(x: ", "98784e2064367514a09ba8e0eb42c62850a48874a540bd6fa7f67053e2c40f92"),
            ][..],
        ),
        (
            Grammar::Lua,
            &[
                ("function f() return ", "fd2d5fc3f163c735e076fd0eecbe9bc3ff6f71ff38a4c12cddc0f7a4a467308a"),
                ("function f() return 2", "274cf1fde857410a5732cd26bbfed6e539d3e90fff4e0383eabdd5d6054ff854"),
                ("do return", "01e843d836933d198593f64273f1ab52bb0adf6a96cafa2dca806b7e0716b114"),
            ][..],
        ),
    ] {
        assert_cached_dumps(grammar, controls);
    }
}

#[test]
fn halted_eof_preserves_the_lone_statement_without_a_body_wrapper() {
    // ta-oracle-new a29d1592 ruby --dump2. The two-statement control
    // owns a body wrapper even when both enclosing closers are missing.
    assert_cached_dumps(
        Grammar::Ruby,
        &[
            ("module Observable\n  def subscribe(&block)\n    (@listeners ||= []) << block\n  ", "9560d412b7786e7516cc4986599594f3586e05000e0e5b7408194e993e084da4"),
            ("module M\n def f\n a+b\n c+d\n ", "9b66811a3eb2e131f3d943d846504b499685732f277b4b5b2c09fa3bcbc22b80"),
            ("def f\n a+b\n ", "8c9ac2c2bc1aa352afc6c06491acedbe8bde2e81b4ec5519f47938b840e8ffd5"),
            ("module M\n def f\n a+b\n end\nend\n", "1be42d229ebcc9e2034e87f424ce374d08f2653bd20036109aece7aec7c45afa"),
        ],
    );
}

#[test]
fn java_eof_preserves_observed_handles_through_recovery() {
    // ta-oracle-new java --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Java);
    for language in [compiled, loaded] {
        let tree = parse(
            language,
            b"class C{ public int f(int p){ return switch(p){ case 0 -> \"x\"; default -> { yield x+y",
        );
        let error = tree.root();
        assert!(error.is_error());
        let expression = error.child(error.child_count() - 1).expect("expression");
        assert_eq!(
            (expression.kind(), expression.byte_range()),
            ("binary_expression", 82..85)
        );
        let operand = expression.child_by_field_name("right").expect("operand");
        assert_eq!(
            (operand.kind(), operand.byte_range()),
            ("identifier", 84..85)
        );

        let call = parse(
            language,
            b"class C{ public int f(int p){ return switch(p){ case 0 -> \"x\"; default -> { yield x+y(",
        );
        let error = call.root();
        assert!(error.is_error());
        let opener = error.child(error.child_count() - 1).expect("unclosed call");
        assert_eq!((opener.kind(), opener.byte_range()), ("(", 85..86));
        let leaf = error
            .child(error.child_count() - 2)
            .expect("unreduced callee");
        assert_eq!((leaf.kind(), leaf.byte_range()), ("identifier", 84..85));

        let source = include_bytes!("../../../../corpora/engine-java-v1/switch_expression.java");
        let parsed = parse(language, &source[..208]);
        let document = parsed.root();
        assert_eq!(document.kind(), "program");
        let class = document.child(0).expect("class");
        let body = class.child_by_field_name("body").expect("class body");
        let method = body.child(1).expect("method");
        let block = method.child_by_field_name("body").expect("method body");
        let statement = block.child(1).expect("return statement");
        assert_eq!(statement.kind(), "return_statement");
        let terminator = statement.child(2).expect("return terminator");
        assert_eq!(
            (terminator.kind(), terminator.byte_range()),
            (";", 208..208)
        );
        assert!(terminator.is_missing());
    }
}

#[test]
fn counted_delimiter_bodies_follow_the_group_eof_policy() {
    // ta-oracle-new lua/cpp --dump2, recipe pins.
    let (compiled, loaded) = cached_pair(Grammar::Lua);
    for language in [compiled, loaded] {
        let parsed = parse(language, b"s = [[");
        let island = parsed.root().child(0).expect("open bracket string");
        assert!(island.is_error());
        assert_eq!(island.child_count(), 3);
        let opener = island.child(2).expect("retained opener");
        assert_eq!((opener.kind(), opener.byte_range()), ("[[", 4..6));

        let closed = parse(language, b"s = [[]]");
        assert!(!closed.root().has_error());
        assert!(dump2(&closed).contains("\tstring_content\t6\t6\t"));
    }

    let (compiled, loaded) = cached_pair(Grammar::Cpp);
    for language in [compiled, loaded] {
        for (source, span) in [
            (b"auto x = R\"(abc".as_slice(), 12..15),
            (b"auto x = R\"d(abc".as_slice(), 13..16),
        ] {
            let parsed = parse(language, source);
            let island = parsed.root().child(0).expect("open raw string");
            assert!(island.is_error());
            let content = island
                .child(island.child_count() - 1)
                .expect("content at physical EOF");
            assert_eq!(
                (content.kind(), content.byte_range()),
                ("raw_string_content", span)
            );
        }
    }
}

#[test]
fn raw_tag_body_keeps_empty_and_partial_closer_boundaries() {
    // ta-oracle-old html --dump2, recipe pin. The matching closer and the
    // physical EOF both emit an ordinary zero-width raw_text.
    let (compiled, loaded) = cached_pair(Grammar::Html);
    for language in [compiled, loaded] {
        for (source, element, span, children) in [
            ("<script></SCRIPT>", "script_element", 8..8, 3),
            ("<style></style>", "style_element", 7..7, 3),
            ("<script> </script>", "script_element", 8..9, 3),
            ("<script>", "ERROR", 8..8, 2),
            ("<script>ab<", "ERROR", 8..10, 3),
            ("<script>ab</", "ERROR", 8..10, 3),
            ("<script>ab</s", "ERROR", 8..10, 4),
            ("<script></style>", "ERROR", 8..16, 2),
            ("<script>ab</s>", "ERROR", 8..14, 2),
        ] {
            let parsed = parse(language, source.as_bytes());
            let head = parsed.root().child(0).expect("tag");
            assert_eq!(
                (head.kind(), head.child_count()),
                (element, children),
                "{source}"
            );
            let body = head.child(1).expect("raw tag body");
            assert_eq!(
                (body.kind(), body.byte_range()),
                ("raw_text", span),
                "{source}"
            );
            assert!(!body.is_missing(), "{source}");
        }
    }
}

#[test]
fn recovery_keeps_mismatched_tag_names_after_a_closing_delimiter() {
    // ta-oracle-old html --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Html);
    for language in [compiled, loaded] {
        for (source, name_span) in [("<script></scriptx>", 10..17), ("<style></stylex>", 9..15)] {
            let parsed = parse(language, source.as_bytes());
            let island = parsed.root().child(0).expect("mismatched element");
            assert!(island.is_error(), "{source}");
            let name = island.child(3).expect("name after closing delimiter");
            assert_eq!(
                (name.kind(), name.byte_range()),
                ("erroneous_end_tag_name", name_span),
                "{source}"
            );
        }

        let parsed = parse(language, b"<div>>hello</div>");
        let element = parsed.root().child(0).expect("element");
        let island = element.child(1).expect("stray angle bracket");
        let body = island.child(1).expect("unrecognized text");
        assert_eq!((body.kind(), body.byte_range()), ("ERROR", 6..11));
        assert_eq!(element.child(2).map(|node| node.kind()), Some("end_tag"));

        let parsed = parse(language, b"<div></ wrong>");
        let name = parsed
            .root()
            .child(0)
            .and_then(|node| node.child(1))
            .and_then(|node| node.child(1))
            .expect("mismatched name after padding");
        assert_eq!(
            (name.kind(), name.byte_range()),
            ("erroneous_end_tag_name", 8..13)
        );
    }
}

#[test]
fn recovery_uses_observed_scanner_closers_at_the_owned_boundary() {
    // TSDUMP/2 from ta-oracle-old 065dd3d4 and ta-oracle-new a29d1592 (HTML pin).
    // The void tag's implicit close can witness an insertion or resume a
    // parent with the incomplete tag inside its ERROR. The Python controls
    // keep the observed newline and layout policies for incomplete syntax.
    for (grammar, cases) in [
        (
            Grammar::Html,
            &[
                ("<form><input>Go</button></form>", "ffc322602c9b0419afe79f6aa6ec777e6c1a4d61f6908a3a9f5cd70569004fa8"),
                ("<input></>\n", "c2449c55af837805d7813a677e70d6ed415ac7daf45f1f69bcab4d85c1d13059"),
                ("<form><input></form>", "4a31be08f7cb68a3c5af2c78435b48e83129bffcb65c1063ba0596b0fe472b8e"),
                ("<div><input><button>Go</button></div>", "c75935f09a1e24141938b67b50bcdbefded82e67b3099e3d51910a81612d43e8"),
                ("<input value", "31bd428be032eaf33ab917053c57aefae1b2e2f400ec38d45c44e542169b4e4a"),
                ("<img src=\"something.png\"", "bdfa5d685ce3706b7912c83da228f73fea699c5a092fbf1c5bf09c32df1d0919"),
                ("<div value", "f10a1fb6d35e596e9cb6da6105e367fa5b4b4234b80d0a72a34ec3029d2c1be5"),
                ("<input value=", "9e47f0a651ad1cfa9df0953be41aee4df436cb335ffae072cdb86094a562fe7e"),
                ("<input value/>", "f109445d6b74662f69b594e83c18212b02e025d23ec9f22aa254ed86e835f72e"),
                ("<main><input x", "6de6a3efd57d642749022dc3e919da8035e51af943a11172b985c0689ac1461a"),
                ("<main><input x=\"y\" ", "ebb9e90eb62b5fac5e9a4e4b2cd58c994dbab2a82a0a28c98b155fd51a0c2d92"),
                ("<main><input x=", "661ca8c81c234512ff5c91b60f9053305ac982404036784fc6f708bd83dda829"),
                ("<main><div x", "3e51b48887134b7d3c0122463926b835d6d0b769e14a6be8e254df89fe068a07"),
            ][..],
        ),
        (
            Grammar::PythonV0_20_4,
            &[("type A = A[T", "719fe0dcbd86cc6ddd9d970c27184a2631c58fcbaa3c4f8c0b4618b73db7c010")][..],
        ),
        (
            Grammar::Python,
            &[
                ("class C:\n    def m(self", "10bf31e703bdd0365b18f1aca79b36a3995c1620a241c26d143a1f96d16454ae"),
                ("def f()::\n    pass\n", "85f755e61f7201090eab43540b551898250cb57b5937b39fc93a1409311c1024"),
            ][..],
        ),
    ] {
        assert_cached_dumps(grammar, cases);
    }
}

#[test]
fn unterminated_markup_comment_leaves_the_following_element() {
    // ta-oracle-old html --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Html);
    for language in [compiled, loaded] {
        let parsed = parse(language, b"<!--abc<div>x</div>");
        let root = parsed.root();
        assert_eq!(root.child_count(), 2);
        let error = root.child(0).expect("unterminated comment");
        assert!(error.is_error());
        assert_eq!(error.byte_range(), 0..7);
        let element = root.child(1).expect("following element");
        assert_eq!((element.kind(), element.byte_range()), ("element", 7..19));

        let parsed = parse(language, b"<!--a-->");
        let root = parsed.root();
        assert!(!root.has_error());
        let comment = root.child(0).expect("closed comment");
        assert_eq!((comment.kind(), comment.byte_range()), ("comment", 0..8));
    }
}

#[test]
fn control_tail_gate_keeps_keyword_prefixes_in_identifiers() {
    // ta-oracle-new scala --dump2, recipe pin.
    let (compiled, loaded) = cached_pair(Grammar::Scala);
    let header = "object O {\n  def f =\n    try run()";
    for language in [compiled, loaded] {
        for (tail, try_end, separate_call) in [
            ("\n    catchcatch { case _ => () }", 34, true),
            ("\n    catch$ { case _ => () }", 34, true),
            ("\n    catch { case _ => () }", 61, false),
            (
                " catch { case _ => () }\n    finallyfinally { run() }",
                57,
                true,
            ),
            (" catch { case _ => () }\n    finally { run() }", 79, false),
        ] {
            let source = format!("{header}{tail}\n}}\n");
            let parsed = parse(language, source.as_bytes());
            let root = parsed.root();
            assert!(!root.has_error(), "{source}");
            let block = root
                .child(0)
                .and_then(|node| node.child_by_field_name("body"))
                .and_then(|node| node.named_child(0))
                .and_then(|node| node.child_by_field_name("body"))
                .expect("function body");
            let control = block.named_child(0).expect("try expression");
            assert_eq!(
                (control.kind(), control.byte_range()),
                ("try_expression", 25..try_end),
                "{source}"
            );
            assert_eq!(
                block.named_child(1).map(|node| node.kind()),
                separate_call.then_some("call_expression"),
                "{source}"
            );
        }
    }
}

fn abstract_layout_pair(dedent_action: &str) -> (tensor_engine::Language, tensor_engine::Language) {
    // 9-token (<15) abstract layout grammar with _eol, _rise, _fall:
    // tokens: "B", "A", ":", "(", ")", ident, _rise, _fall, _eol (+ extras whitespace).
    let grammar = r#"{
        "name": "abstract_layout_missing_and_stall",
        "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
        "externals": [
            {"type": "SYMBOL", "name": "_rise"},
            {"type": "SYMBOL", "name": "_fall"},
            {"type": "SYMBOL", "name": "_eol"}
        ],
        "rules": {
            "doc": {"type": "REPEAT", "content": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "block_stmt"},
                {"type": "SYMBOL", "name": "parens_stmt"},
                {"type": "SYMBOL", "name": "leaf_stmt"}
            ]}},
            "block_stmt": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "B"},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": ":"},
                {"type": "SYMBOL", "name": "suite"}
            ]},
            "suite": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "_rise"},
                {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "arm_clause"}},
                {"type": "SYMBOL", "name": "_fall"}
            ]},
            "arm_clause": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "A"},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": ":"},
                {"type": "SYMBOL", "name": "inner_suite"}
            ]},
            "inner_suite": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "_rise"},
                {"type": "REPEAT1", "content": {"type": "CHOICE", "members": [
                    {"type": "SYMBOL", "name": "parens_stmt"},
                    {"type": "SYMBOL", "name": "leaf_stmt"}
                ]}},
                {"type": "SYMBOL", "name": "_fall"}
            ]},
            "parens_stmt": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "parens"},
                {"type": "SYMBOL", "name": "_eol"}
            ]},
            "parens": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "("},
                {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "ident"}},
                {"type": "STRING", "value": ")"}
            ]},
            "leaf_stmt": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "SYMBOL", "name": "_eol"}
            ]},
            "ident": {"type": "PATTERN", "value": "[a-z][a-z]+"}
        }
    }"#;
    let scanner = format!(
        r#"{{
            "version": 1,
            "selection": "first",
            "tab": 8,
            "tokens": [
                {{"external": "_eol", "primitive": "layout", "action": "newline"}},
                {{"external": "_rise", "primitive": "layout", "action": "indent", "recovery": true}},
                {{"external": "_fall", "primitive": "layout", "action": "{dedent_action}", "recovery": true}},
                {{"external": "_fall", "primitive": "layout", "action": "{dedent_action}", "context": {{"unconditional": true}}, "skip": "space", "peek": true, "guard": {{"not_valid": ["_eol"]}}}}
            ]
        }}"#
    );
    crate::parse::compile_pair(grammar, Some(&scanner))
}

#[test]
fn missing_implicit_dedent_keeps_indent_stack_and_layout_skips_do_not_stall() {
    use tensor_engine::scan::{PositionOrigin, ScanState, missing, scan as scan_at};

    let (compiled_dedent, loaded_dedent) = abstract_layout_pair("dedent");
    let (compiled_eof, loaded_eof) = abstract_layout_pair("dedent_eof");

    // 1. Positive + negative controls for scan::missing indent retention on implicit dedent.
    let sample = b"B aa:\n    bb\ncc\n";
    for (language, keeps_stack) in [
        (&compiled_dedent, true),
        (&loaded_dedent, true),
        (&compiled_eof, false),
        (&loaded_eof, false),
    ] {
        let fall_id = u16::try_from(
            language
                .symbols
                .iter()
                .position(|sym| sym.name.as_ref() == "_fall")
                .expect("_fall symbol"),
        )
        .expect("symbol fits u16");
        let mut state = ScanState::default();
        let opened = scan_at(
            &language.scanner,
            &mut state,
            &[true, false, false],
            sample,
            5,
            PositionOrigin::default(),
            None,
        );
        assert!(opened.is_some(), "indent must open at indented line");
        let indented = state.clone();
        assert_ne!(indented, ScanState::default());
        assert!(missing(&language.scanner, &mut state, fall_id, None));
        if keeps_stack {
            assert_eq!(state, indented, "implicit dedent missing preserves stack");
            let closed = scan_at(
                &language.scanner,
                &mut state,
                &[false, true, false],
                sample,
                12,
                PositionOrigin::default(),
                None,
            );
            assert!(closed.is_some(), "real dedent still closes kept frame");
            assert_eq!(state, ScanState::default());
        } else {
            assert_eq!(state, ScanState::default(), "eof dedent still pops stack");
        }
    }

    // 2. End-to-end positive + negative controls on compiled & loaded dedent Language.
    for language in [&compiled_dedent, &loaded_dedent] {
        let missing_tree = parse(language, b"B aa:\n    A pp:\n        bb\n    (cc)\n");
        let missing_sexp = missing_tree.root().to_sexp();
        assert!(missing_tree.root().has_error(), "{missing_sexp}");
        assert!(missing_sexp.contains("(block_stmt"), "{missing_sexp}");
        assert!(missing_sexp.contains("(parens_stmt"), "{missing_sexp}");

        let physical_tree = parse(language, b"B aa:\n    A pp:\n        bb\n(cc)\n");
        let physical_root = physical_tree.root();
        let physical_sexp = physical_root.to_sexp();
        assert!(!physical_root.has_error(), "{physical_sexp}");
        assert_eq!(physical_root.child_count(), 2, "{physical_sexp}");
        assert_eq!(physical_root.child(0).map(|n| n.kind()), Some("block_stmt"), "{physical_sexp}");
        assert_eq!(physical_root.child(1).map(|n| n.kind()), Some("parens_stmt"), "{physical_sexp}");

        let multi_skip_tree = parse(language, b"B aa:\n    A pp:\n        (bb\n  (cc)\ndd\n");
        let multi_sexp = multi_skip_tree.root().to_sexp();
        assert!(multi_skip_tree.root().has_error(), "{multi_sexp}");
        assert!(multi_sexp.contains("(leaf_stmt"), "{multi_sexp}");
    }
}

fn zero_skip_cost_layout_pair() -> (tensor_engine::Language, tensor_engine::Language) {
    // 11-token (<15) abstract layout grammar: B, C, {, }, :, (, ), ident, _rise, _fall, _eol.
    let grammar = r#"{
        "name": "abstract_layout_zero_skip_cost",
        "extras": [{"type": "PATTERN", "value": "[ \\t\\r\\n]+"}],
        "externals": [
            {"type": "SYMBOL", "name": "_rise"},
            {"type": "SYMBOL", "name": "_fall"},
            {"type": "SYMBOL", "name": "_eol"}
        ],
        "rules": {
            "doc": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "block_stmt"}},
            "block_stmt": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "B"},
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": ":"},
                {"type": "SYMBOL", "name": "suite"}
            ]},
            "suite": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "_rise"},
                {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "clause"}},
                {"type": "SYMBOL", "name": "_fall"}
            ]},
            "clause": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "C"},
                {"type": "SYMBOL", "name": "pat"},
                {"type": "STRING", "value": ":"},
                {"type": "SYMBOL", "name": "inner_suite"}
            ]},
            "pat": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "SYMBOL", "name": "call"},
                {"type": "SYMBOL", "name": "dict"}
            ]},
            "dict": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "{"},
                {"type": "SYMBOL", "name": "pat"},
                {"type": "STRING", "value": ":"},
                {"type": "SYMBOL", "name": "pat"},
                {"type": "STRING", "value": "}"}
            ]},
            "call": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "ident"},
                {"type": "STRING", "value": "("},
                {"type": "STRING", "value": ")"}
            ]},
            "inner_suite": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "_rise"},
                {"type": "REPEAT1", "content": {"type": "SYMBOL", "name": "item_stmt"}},
                {"type": "SYMBOL", "name": "_fall"}
            ]},
            "item_stmt": {"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "call"},
                {"type": "SYMBOL", "name": "_eol"}
            ]},
            "ident": {"type": "PATTERN", "value": "[a-z][a-z]+"}
        }
    }"#;
    let scanner = r#"{
        "version": 1,
        "selection": "first",
        "tab": 8,
        "tokens": [
            {"external": "_rise", "primitive": "layout", "action": "indent", "recovery": true},
            {"external": "_fall", "primitive": "layout", "action": "dedent", "recovery": true},
            {"external": "_eol", "primitive": "layout", "action": "newline"}
        ]
    }"#;
    crate::parse::compile_pair(grammar, Some(scanner))
}

fn first_inner_error_span(node: tensor_engine::tree::NodeRef<'_, '_>) -> Option<(u32, u32)> {
    if node.is_error() && node.start_byte() > 0 {
        return Some((node.start_byte(), node.end_byte()));
    }
    for i in 0..node.child_count() {
        if let Some(child) = node.child(i)
            && let Some(span) = first_inner_error_span(child)
        {
            return Some(span);
        }
    }
    None
}

#[test]
fn skipped_invisible_layout_boundary_charges_zero_tree_cost() {
    use tensor_engine::control::{Invocation, RefusalKind};
    use tensor_engine::parse::parse_with_control;

    let (compiled, loaded) = zero_skip_cost_layout_pair();

    let short_src = "B xx:\n    C {{aa:bb}:\n        ff()\n    uu yy:\n        gg()\n";
    let first_colon = u32::try_from(short_src.find("}:\n").expect("colon") + 1).expect("colon offset");
    let padded_src = format!(
        "B xx:\n    C {{{{aa:bb}}:\n        ff()\n    uu yy{}:\n        gg()\n",
        " ".repeat(45)
    );

    for lang in [&compiled, &loaded] {
        // Positive: skipping invisible `_rise` does not add `+TREE`, so the
        // shorter-span island after `first_colon` wins cleanly.
        let short_tree = parse(lang, short_src.as_bytes());
        let short_err = first_inner_error_span(short_tree.root()).expect("short inner error");
        assert!(
            short_err.0 > first_colon,
            "expected error after first colon ({first_colon}), got {short_err:?}\n{}",
            dump2(&short_tree)
        );

        // Negative: inflating the trailing padding past the earlier span+line
        // margin flips the winner without changing visible tree counts.
        let padded_tree = parse(lang, padded_src.as_bytes());
        let padded_err = first_inner_error_span(padded_tree.root()).expect("padded inner error");
        assert_eq!(
            padded_err.0, first_colon,
            "expected padded error starting at first colon ({first_colon}), got {padded_err:?}\n{}",
            dump2(&padded_tree)
        );
    }

    let low_fuel = Invocation::new(4);
    let err = parse_with_control(&loaded, short_src.as_bytes(), &[], None, &low_fuel)
        .expect_err("tight fuel must refuse cleanly");
    assert_eq!(err.kind, RefusalKind::Fuel);
    assert_eq!(low_fuel.failure().map(|f| f.kind), Some(RefusalKind::Fuel));
}

#[test]
fn scanner_only_delimiters_do_not_split_an_unknown_run() {
    assert_cached_dumps(
        Grammar::R,
        &[
            (
                "a[b}]",
                "490e3cce9bcec6156481f23aa94543f8027952ab16098dce713faca44ee21882",
            ),
            (
                "a(b])",
                "8178814aae033dfc85e43a9e486dc7cfd2438cf83d3514853d5ea690c7fc315c",
            ),
            (
                "a[b } ]",
                "d6887cd0eda505ea9a16689cd64193aa14faad610b2aafcf089c6100e0802930",
            ),
            (
                "a[b}=]",
                "6910b2e014213885c493c73a1fb9153c0fe02652aba308696f76275d9250bedc",
            ),
            (
                "a[b]",
                "063f1b2013fa60e35bf873f3ba8446301e543bdd1ad9ff8982c059ba7ccf13a7",
            ),
        ],
    );
}

#[test]
fn inserted_closer_cannot_turn_an_unknown_run_into_an_outer_delimiter() {
    assert_cached_dumps(
        Grammar::R,
        &[
            (
                "{a[b}",
                "7662fee1642b53c451605f43664faeb23cdbcfaeaa34839b8be528066ece3a9f",
            ),
            (
                "f(a[b)",
                "ca2333d366f2be0152e1bb2305170373705f9a8862cc155cc0708d92ad8df68d",
            ),
            (
                "{a[b ]}",
                "afa9cede4794dc32ea4050b96889380222724c0ff409edb23fe143146f2d5333",
            ),
            (
                "a[-x} b",
                "df10404c1f30a7c25d3d78f344c84a018152897d7cb2e7d417a2a684e9e7c59c",
            ),
            (
                "a[b}]<-1",
                "074dc65d95eb46c82c017a875e0fab1af73d8695c73d83083fa9de990f0c7471",
            ),
        ],
    );
}

#[test]
fn finishing_a_nested_value_stops_at_a_real_choice() {
    assert_cached_dumps(
        Grammar::R,
        &[
            (
                "{a[-while(b)d<-c+1",
                "6628f39376fbb17026f0b14df85ecb7f079b927750e088c77e30ad5279eccf40",
            ),
            (
                "{a[-----x",
                "c71044430c8f08b9433a5530e2e207a4cd82d4478deb3a1026dccfc8f3ebdc5a",
            ),
            (
                "{a[-while(b)d<-c+z",
                "f7034b7021cd1607d128146f77922a329ccd0dba755237ff0ca1b0434bfc108a",
            ),
        ],
    );
}
