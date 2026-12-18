use crate::parse::{assert_cached_dumps, Grammar};

#[test]
fn partial_closing_runs_finish_content_but_not_the_string() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                "if x:\n \"\"\"a\"b\"c",
                "561f9024eb8b1db1ba9ae8b1502c0b1767b57cf031a7bf092f8005e3d85f5914",
            ),
            (
                "if x:\n \"\"\"a\"\"",
                "cc5687864630d8bf76dbb4278652cb7b1d324c568c1b76a9e36a63dd780283f3",
            ),
            (
                "if x:\n \"\"\"a\"b\"c\"\"\"",
                "221bdaaef3c29b1cb4e6db0022fe199a49b54f33158e28f35d0c168f340ea362",
            ),
            (
                "if x:\n \"\"\"a",
                "765237763e150d17cf07d2123dd743658382786c2c509105836b95fc351ae62b",
            ),
            (
                "if x:\n \"\"\"a'b'c",
                "1e6c88e76629ca54aedd717ef2a8c20944b5eafe80724aa25abcbabc3c4643ab",
            ),
            (
                "if x:\n \"\"\"a\\\"b",
                "ad314be74b3cb74cde75d78bca926bc82b02d31d62884794cfbd6e0e63ad8c7e",
            ),
        ],
    );
    assert_cached_dumps(
        Grammar::Python,
        &[
            (
                "if x:\n \"\"\"\"",
                "533a845f8eb16a76ff309ee177fc6db779e2de8de7e139f57b4f41c3aca6ee96",
            ),
            (
                "if x:\n \"\"\"\"\"",
                "635e5a704a32055acbbecae8c6579c6c403d9cef5f80a0875f1f2d47710b69da",
            ),
            (
                "'''a'b'c",
                "43483c384bfc7bd3880b1e7719604a8f4785af89c35ee03ca28583e2d2f5abf1",
            ),
            (
                "'''a'b'c'''",
                "70cb97cb6f318e127c657590cb3b7df2e4058fbd4402ba7d5f1908dbee1ab8c1",
            ),
        ],
    );
}

#[test]
fn a_neutral_extra_does_not_erase_the_enclosing_choice() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "x=1\n//\nfn f(){a+b.c(\"\"\")+\"\"}",
                "b043eb162b5d7be173cab7c45a259fe7dd265f261ab7b972254d0a199b7f174c",
            ),
            (
                "x=1\nfn f(){a+b.c(\"\"\")+\"\"}",
                "9f5e27fb6bed37511b7ae4d6ab7e712fb4566791152e32234ea74b3e22acae9a",
            ),
            (
                "//\nfn f(){a+b.c(\"\"\")+\"\"}",
                "b50fe334132bf4ef15e32875f49f55ca849337010aa45ff263f5ef09f2a42c00",
            ),
            (
                "x=1\n//\nfn f(){a+b.c(\"\")+\"\"}",
                "d549b02d545190f8db91333216aa7af172dc82e2ea0087c91d63d001e6dfd1c0",
            ),
            (
                "x=1\n//\nfn f(){let a=b/1.0\n(b*(a-}a)*c)}",
                "d0b79961ead895b82d09548d0d1ec3b51e9a108007bf9e9bc5b2e6e53940ed60",
            ),
            (
                "x=1\nfn f(){let a=b/1.0\n(b*(a-}a)*c)}",
                "e9082dfaf9ff4ecb35eefc9b82873f86163e8b066e855408a6d39f689ffb93dc",
            ),
            (
                "x=1\n//\nfn f(){let a=b/1.0\n(b*(a-a)*c)}",
                "2e1dab161d2982abfe76a44ffd22c831b2c2b02f9c4425904d05d8c45b5c527b",
            ),
        ],
    );
}

#[test]
fn a_projected_field_does_not_move_the_rejected_operand() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                "with x.\"\"y:",
                "c7872955d93d57c7d0d360c43358f32cbe491d8e92f61bd47595391b6cc49115",
            ),
            (
                "with x.\"\"y",
                "ae14b07b428bb3d390d4a290bc7cf84491e1ee13e5ac8691585c88884e7f6aa5",
            ),
            (
                "with [x]x \"\",",
                "3addb0764356f50c10deb1a6fbd929e6a998f1e7d1e3aa835aa40c480cab4c1d",
            ),
            (
                "with f(x) as y: pass",
                "c8ee37bdaf2adaf763034b9aa4668e4baa39af9ce53727e63633c86d2e40a9c8",
            ),
        ],
    );
}

#[test]
fn an_unrelated_extra_does_not_keep_a_hidden_operator_raw() {
    assert_cached_dumps(
        Grammar::Julia,
        &[
            (
                "a+>22",
                "68325d188c93f5978ab1911ae9077aaa89948cce3bd9be83923a609d1faa7acb",
            ),
            (
                "(a+>22)",
                "62336ffabd9dbe2870cbccb1bdcb651d0d502a2eaa2858a87a40497f73d7b583",
            ),
            (
                "[a+>22]",
                "0040efe00ad6577026fd37a722928daba2e66aae1b3057d271c6cbe2b2880c9d",
            ),
            (
                "(a+>xx)",
                "c1fed160ec6e319c6a5a394671dd8819f18ea9563d5cad7306e36cae6aba14fc",
            ),
            (
                "(a+2x)",
                "8c7f4d352feb1af70242d7b40f81d8e7273c90d7e3f2771529ac12c0db3d1ad1",
            ),
        ],
    );
}

#[test]
fn a_complete_inner_value_survives_an_outer_return() {
    assert_cached_dumps(
        Grammar::TypescriptV0_20_3,
        &[
            (
                "export const x:T={x}:1};",
                "d437c288fcb7290867ddb71ef1075504f6a3597e906238551e5c328f6dfa4fbd",
            ),
            (
                "export const x:T={x} :1};",
                "4f64ebfeb0a96e94a3b99daf79acc6c5e7913a1107271ad7de39cfab2c23378f",
            ),
            (
                "export const x:T={x} :1;",
                "f619be53c84057e3477d1d4ed92224edcf83eef7d78482172a66080efa9ac85f",
            ),
            (
                "export const x={x}:1};",
                "81ee4452ce77545b295dac7507aa1fb4351e05a47fcca52701a567025330c71e",
            ),
            (
                "export const x:T=[x]:1};",
                "f23ab9e36984306ea090d6e3e10ce0f75a804fe9d76a4c5b46da750352d1dade",
            ),
            (
                "export const x:T=[x] :1};",
                "4e32e6fcfcf294ef6522d085452fb22d140f21517a0922a099dd3f2808065fa4",
            ),
            (
                "export const x=[x]:1};",
                "2fbabb649b057d604068c04ce951da9e4e2cf208bb8c631b144ee7047f336dfd",
            ),
        ],
    );
}

#[test]
fn a_shared_shift_does_not_confirm_a_return_to_a_different_caller() {
    assert_cached_dumps(
        Grammar::R,
        &[
            (
                "x*\\(}b/c d",
                "b71bebc0088b189fb6657c67bddb1476f8c452d26ca1e654c2be410f6b452774",
            ),
            (
                "x*\\(}b/c)d",
                "e7e47f043cbac2975f7f0510c6e5cf10ccf850423a7f5e6662b81e6e73011d22",
            ),
            (
                "x*\\(}b/c if(d)e",
                "a19729b79b035285d1e993d0d351b30a14d7e3bfc232e2a39e2a5e8884a82d27",
            ),
        ],
    );
}

#[test]
fn a_scanner_body_can_confirm_the_uninterrupted_path() {
    assert_cached_dumps(
        Grammar::Perl,
        &[
            (
                "<<A;;\na\nA\n",
                "2495edf9830356c13938eaeac15903e271b490085bb032877a5f3ce233f8b488",
            ),
            (
                "a;;\na\n",
                "6add1d30740eea161d6eb3293cb84c31794a7159fe35de67459c7622508661f4",
            ),
            (
                "<<A;;a;\na\nA\n",
                "b8a5167e105feaa9d21f613c5fe8baee2b28591eaf171aa071948837e584d7ca",
            ),
            (
                "<<A;\nb\nA\n",
                "51fb73501c0af95310891992957e499e662dd18fe3aed59fd0955f0f8524e758",
            ),
        ],
    );
}

#[test]
fn a_comment_can_fall_before_between_or_after_layout_closes() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                ":\n :\n  b\n  #",
                "ee2ff2146b5cc62979348326efe60ea050b555d87615c66f0532d6931b1d542a",
            ),
            (
                ":\n :\n  b\n #",
                "33c64a4bda4416cad793805b8a00c99bf508c433f78cefa2387207cd2e17c87e",
            ),
            (
                ":\n :\n  b\n#",
                "54d4dafbcd82544af6f6ea37fee9490374f882678c1b09025241930bc44ed457",
            ),
        ],
    );
}

#[test]
fn a_rejoined_shift_preserves_the_order_of_the_two_return_paths() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "f()=>g(a.b,",
                "3f3c4e568313cd2d2043ec787f21f8efd5e4d1a6969d8a08391cec256cd0f7b4",
            ),
            (
                "f()=>g(x:a.b,",
                "e4b23d2a01c7bb521f068ee1dca10b330e1cc2da725852e9f0c9b2365d485b1a",
            ),
            (
                "f()=>g(a.b",
                "ed0aaf773e9e5aa4fa4d98f92d82d9efd7a216928fe25fbad8476f0099e3de67",
            ),
            (
                "f()=>g(a.b);",
                "31ddad1048522826f137099f9a835cdcdef3429ca952ae53b5238109a5750382",
            ),
            (
                "f(){if(x case g(y:a.b,",
                "cded8fbd9fedf4ab6d1d77587634a6e45b0050fcc5c037e6707eca7f5f54f0bb",
            ),
        ],
    );
}

#[test]
fn a_pause_has_a_comparison_price_not_a_committed_charge() {
    assert_cached_dumps(
        Grammar::GoV0_20_0,
        &[
            (
                "func f(){?l,:(s)tt:g()}",
                "35c29c15732042f7ed7044436217dc8b181d87ae7b20752ef7fcfdbe44f01c0e",
            ),
            (
                "func f(){?l,:(s)ttt:g()}",
                "af1314bed88c5d0f721f6fab7f8dacb905d1a2635f354588a2b0d1a29e28c25f",
            ),
        ],
    );
}

#[test]
fn a_completed_word_reduction_does_not_steal_a_real_case_label() {
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                "<?php 'x'; case C= 'y';",
                "53d491cab208d70b84304824a45ab24829ce4307393eb81ec64bddd629f9e753",
            ),
            (
                "<?php ; 'x'; case C= 'y';",
                "803614c795db22e748da03734329b40696583456d94981e5e913356d79d797c7",
            ),
            (
                "<?php 'x'; switch(x){case y: ;}",
                "eb5c5004930df2cbe95d79dbcd551b52b89f549fcfc874d346a4d99769e3726d",
            ),
            (
                "<?php enum A:string case B= 'x'; case C='y';",
                "34ce8dec93d9db6db3351ca750d7b3170cfaf104046f9fc1d0f5fc8e5d8086ef",
            ),
            (
                "<?php enum A:string case B='x'; case C='y';",
                "6b3541087249d297a50d53f4fff63d4096d81c008da98cce01f6ae3ff42b220a",
            ),
        ],
    );
}

#[test]
fn a_completed_row_cannot_turn_a_still_reserved_keyword_into_an_identifier() {
    for (grammar, source, expected) in [
        (
            Grammar::Javascript,
            ";in",
            "bb1b628de492983e096182cbcaaf9ac3b098e6be86d66892476b6bce56b862d0",
        ),
        (
            Grammar::Go,
            "func f() if",
            "4695a8d0022d6dfa0d165236128070c9b40f284004d2e385958680d342356efe",
        ),
        (
            Grammar::Python,
            "pass\nis",
            "ce571000c61a0da7ab33ef33d6c63863c9bd111df8ab54feee3a70994e323c6f",
        ),
        (
            Grammar::Ocaml,
            ";;then",
            "9b6e698f5bc4e9e70f64b5ed31f11244c2ce23b84061e136babea3bc56896972",
        ),
    ] {
        assert_cached_dumps(grammar, &[(source, expected)]);
    }
}

#[test]
fn a_paired_repeat_may_complete_across_a_final_separator() {
    assert_cached_dumps(
        Grammar::Julia,
        &[
            (
                "p\nc=try\na\ncatch\nx\ny\n",
                "4b10ff2f3c47262847b0cacc474ffa633a983025aaa8c48df5ace84b0e3924da",
            ),
            (
                "p\nc=try\na\ncatch\nx\ny",
                "d7822c1fc40dd82f7f588718d9b65ee424d69fa236878a666de64c94682224f5",
            ),
        ],
    );
}

#[test]
fn an_unfinished_prefix_keeps_its_hidden_word_alternative() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "fn f(){let x=try? ",
                "b5604baf4543bd5f391ed135c06e5ce26962ac70e231eca24190a833f65aaf78",
            ),
            (
                "fn f(){x try?",
                "86087ead74b761275214fd03465086ea2eb66251ffb14ae89cf49ade378e1d32",
            ),
            (
                "fn f(){x try? ",
                "0ee73d16d57f48483c1f5ab59331f567e0313ade62658377548e0d6d461006f2",
            ),
            (
                "fn f(){x try?\n",
                "f6bb6dc1c81656693be7dc0e29ae711b369693718840040a7e77ca658598b658",
            ),
            (
                "fn f(){x try?\n\n",
                "a0309558e0724b3f35ee7a130a06d540d27569c046e91cb205657cbfbc0d6603",
            ),
            (
                "fn f(){x=try? ",
                "70d3dcaa7b65ebd378a0aa4b4b264cb96eb134b7574cc3110843e36b42fb066d",
            ),
            (
                "fn f(){a b;let x=try? ",
                "07217fe98676193e805576276e9fed6895b2ac045c7a84a095c2d69c44cf5d70",
            ),
            (
                "fn f(){let x= ",
                "793db230c0d2b79df2829af177df3b50e9c11262f5c8e68e8972cfd609165859",
            ),
        ],
    );
}

#[test]
fn an_unseen_operator_does_not_prevent_reopening_a_sequence() {
    assert_cached_dumps(
        Grammar::Ocaml,
        &[
            (
                "class a=b c + 1; n",
                "8ee66edb29a1b4443736fbc5a980e19f4493591193ad8ff60e36aa599f837709",
            ),
            (
                "class a=b c + 1",
                "eba3547b5e509cc71be6cc761d4f0d910222ec2a71eb97b0969b7e6911e5b977",
            ),
            (
                "class a=b c + x;f",
                "5e51d04c673a0ffda71119adb940c8b7d2b29c5dec298c3215e7a830275947ea",
            ),
        ],
    );
}

#[test]
fn a_local_numeric_suffix_is_not_a_new_operand() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "fn f(){x(x=a 1\"\")}",
                "0c718c891c5a973e7ae2ca16b7295f0788e578f9688b4538540af88f7428ed5b",
            ),
            (
                "fn f(){x(x=a b c d 1\"\")}",
                "aabbd0ceaa8509dcc81587105c0923556f6039772349df895590d18eb98ecfec",
            ),
            (
                "fn f(){x(x=a.1)}",
                "4fcd562c92efd049786394b98df878eaa6e189131d5e8dda76b94b5b9dc11975",
            ),
        ],
    );
}

#[test]
fn a_common_body_still_confirms_the_activation_after_another_shift() {
    assert_cached_dumps(
        Grammar::Perl,
        &[
            (
                "<<A;;\n $z\nA\n",
                "a66a63b245ae2a858d550ac16563f9ec5bde227b0097a9113673864c45fd907f",
            ),
            (
                "<<A;;\nz$z\nA\n",
                "a66a63b245ae2a858d550ac16563f9ec5bde227b0097a9113673864c45fd907f",
            ),
        ],
    );
}

#[test]
fn matching_braces_do_not_confirm_the_returned_caller() {
    assert_cached_dumps(
        Grammar::GoV0_20_0,
        &[
            (
                "func f(){func f[A~C ~int|~string]()\nfunc 2() int{}\n",
                "cec93186ae6141ebcd3af5e26c84b6498c3289e18508562cacf5fa2d8aabc60e",
            ),
            (
                "func f(){func f[A~C ~int|~string]()\nfunc 2() xx{}\n",
                "82548ce6cf40b1e0be67a430f5a7277d5e414e2e4a6272f1db967e9e52669b60",
            ),
        ],
    );
}

#[test]
fn a_local_pattern_keeps_its_own_competing_literals() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "const x",
                "775e86ab7cf328f4742d60d711a42e44787155c8d6d3641221d2a336e4a23d41",
            ),
            (
                "const x-y",
                "ae413d5749f39a56761fd94ba0286c2ef1a82a1ffc9379d897b38d5115fbec3d",
            ),
            (
                "const aβ",
                "399546487865902dfe700a3922b4d2d751c0afc563c1061593dd58bb2fa8ed87",
            ),
            (
                "const let",
                "acc0c6dcd4ce469d25625f2a5a7be7002b266e98ede1802acec80c2683146107",
            ),
            (
                "const letβ",
                "59677b38d9cbce6e897248b270f0d29397261c19022c646aeb968d77e0ab7db0",
            ),
            (
                "const if",
                "f28f2fe2dd0375c60b0e434f56e41145d419379cb3e5b1b1a595aa0d9c27e0bc",
            ),
            (
                "enum X{x-y}",
                "6805309f3ee53b9b970dc866c21637e36465bb5ea48df29341948f53109022bb",
            ),
            (
                "enum X{aβ}",
                "a25bbfb4e467787a56ba0ebfa5263c294c3d1a960067fd8982edb2609baa3497",
            ),
            (
                "enum X{let}",
                "e01e3eaa2b268d1f706dd2f7fc7614ed31021e7880886f0ae2c9d23f567db1fb",
            ),
        ],
    );
}

#[test]
fn overlapping_numeric_spellings_stay_with_their_actual_caller() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "fn f(){x(x=a.b 1)}",
                "67a1cc75ca704054041ab4d4d270e79491b2618148740a3c6f4f0e54f6c1921c",
            ),
            (
                "fn f(){x(x=a.1 1)}",
                "1ca1bd34cb516c923afa9c7b639f644f168c30d3ec471c74309290bd5516eb50",
            ),
            (
                "package 0x11",
                "f20ba48cf076af041ccc50637a9b953eb963a36a3f38de9ea309715e7897300f",
            ),
            (
                "fn f(){x(x=a 0x1)}",
                "b627341e5c8b5c8a1b05a2ccd8f1972305d18ab392911cad715cdd94c992d791",
            ),
            (
                "fn f(){x(x=a 99123\"\")}",
                "160ad0ba9fb98b3f5d99139ed33e1279d4607a2f0cde9d62e2c68d7eb97f92ea",
            ),
        ],
    );
}

#[test]
fn keyword_boundaries_keep_ordinary_suffixes() {
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            (
                "class A() this@x",
                "9ba034bf66145785a160b8cf7da8a9db4392e1606a08ab0a90939a1a7a5ef3ec",
            ),
            (
                "class A() super@ T {}",
                "4f3357fce1949ee3b866b3c592e033e36989bb0a3337ddeffde9e012ae0df02c",
            ),
        ],
    );
}

#[test]
fn a_hidden_join_keeps_the_last_observed_expression() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "f([a=g();z()]);",
                "7351d55998314f232145af4be5506b7229f68d146f615057cf96eeef3a578a13",
            ),
            (
                "f([a=g(),z()]);",
                "d0ab6a309045fb82017d3f03dd69e90c6ab517c4ecee6f2984cb1eec328108fb",
            ),
            (
                "f(){x={for(final x in 1,};x=y;}",
                "d2dd6c61bd502c317df1378a8c0e927cb64d0a001660b834c844f97b1f7b29d7",
            ),
            (
                "f(){x={for(k in a.b) k:c,};x=y;}",
                "b6841661f352738c22c739f4ac596826207a47b84e09fcc489e8290a246d84e6",
            ),
        ],
    );
}

#[test]
fn an_identifying_unit_can_finish_before_an_unexpected_delimiter() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "f([a:b]);",
                "6fa3a3921dda0d8eb5a1894830961f45c1d7ef4dce38134f382144bd4ef65afb",
            ),
            (
                "f([a a:b]);",
                "0ac575f2b5301ac66fd2c61be6fcb2a106449727c37ad685f237719832ed4dcd",
            ),
            (
                "f([set:b]);",
                "b92b61851d9ab3cc33acdfe1b5f2c71eda9b9968608daf71e4461603241e67a5",
            ),
        ],
    );
}

#[test]
fn a_discarded_close_keeps_the_operand_before_the_list_fold() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "fn f(){f(1,2",
                "5a20ebb8de282c7981f2568a489f728b3e01dabacc3f842ca61954e5369c8af5",
            ),
            (
                "fn f(){f(1,2+3",
                "e7af0ef8e69135a3c4ad2d54fbfeb7a8b4b4de00f35ca76ba24f9651d973cfa9",
            ),
        ],
    );
}

#[test]
fn a_complete_quote_competes_with_a_bare_reopening() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaa\\n\"\"\"",
                "88b261ee34def17f8c4e9a450756503b114c401cc128ea3f39412ea9d8dd6646",
            ),
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"",
                "527fb75cb6d7b1c00f444c2d64260d9247ca9166abfa119512796602ed0febbd",
            ),
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaaa\\nf\"\"\"",
                "a0f531338fa9a422fd66cc4c579b467d457b81899777372025513fc3b98755e4",
            ),
            (
                "with x.'''\n\n\n\n\n\n\n\naaaaaaaa\\n\"\"\"\nprint(1)",
                "3f7a3d05c2a072f5896e4944ebe7b18f6db047c5cf3f93f4736afd8425c3fc98",
            ),
        ],
    );
}

#[test]
fn a_projection_must_reach_the_actual_enclosing_delimiter() {
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                "<?php f(a+g();",
                "fad3df1ce16e841df80d674a74c62e1be674cd2e16f22d221392d4f63043c965",
            ),
            (
                "<?php for (a+g();;);",
                "57ba305e8002d5280ceed6735012d8fd732da9b2f7859223f2c8498366a82fa4",
            ),
            (
                "<?php f(g();",
                "09ec9cd96475bbf70f658ec3930a517697359ec00b538225c2acabbed0ad8e14",
            ),
            (
                "<?php f(fn()=>g();",
                "0c1224dd57e2a432340f0a74942db940b346a6f3c2b9c7c0ddc9ecd0ab38e378",
            ),
            (
                "<?php for (fn()=>g();;);",
                "6c7531f0f01d05dc1a7ec3ef7abcff016047ddf60fcf7c640a236a6d9eefb920",
            ),
            (
                "<?php f(a+g());",
                "4e5e4bd4ae7a2fb9e83b5c814332956eba520d34364fc481b71c8debbb487a0d",
            ),
        ],
    );
}

#[test]
fn a_rejected_projection_keeps_the_completed_enclosing_function() {
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                "<?php f(a,fn()=>$a!==g(););",
                "f2dfb78850807668b1a4638978f6658380c634839e4a6de5a5a12ddfcacca815",
            ),
            (
                "<?php f(fn()=>$a!==g());",
                "32e0beb31afc2e538f11b963773de6a2bf1b4cbbbf71fc68f01c96d0a81c7329",
            ),
            (
                "<?php fn()=>$a!==g();",
                "b5d08ec02c179f0b9bcf4d6af3e8e72c15a7ede103b77c15fe2bed180b030d1d",
            ),
            (
                "<?php f((!!g();",
                "dc2832c59445ffc480f45c0e3b71b68d96032ca80a4ed1f05fae70ed4c3dca73",
            ),
            (
                "<?php f(a+g(){",
                "ba06c8dc06267d7f51176825bcf051c8070a648bd63c2c430c5f590d6a9497b1",
            ),
        ],
    );
}

#[test]
fn a_resumed_name_can_finish_before_a_rejected_literal() {
    assert_cached_dumps(
        Grammar::Ocaml,
        &[
            (
                "type _=a)b",
                "d63fee432d0a59c0d7aaf524fb94e4c5bbc946220e8b40a36628d216a39aae6d",
            ),
            (
                "type _=a*b",
                "a97f1199a7559b324f5cd8c988139589acbc211cdda35e15bd9fa21ccfbc4311",
            ),
            (
                "class a=b=c",
                "da400774fb2f246a2d83dd32e3804ea4dd681fed2c3f7f7b07c213c3059f25a0",
            ),
            (
                "class a=b c <- d",
                "f1641c94e9dfe1299a6be38881a3904b83987f4ebea3096f27337ba16e129d78",
            ),
            (
                "type ('a,'b) = ('a * 'b) list",
                "65da52a240871fbd2be4055cf075a1caac3976601542cec27f54f48242827cb8",
            ),
        ],
    );
}

#[test]
fn a_rejected_projection_uses_the_operand_below_trailing_extras() {
    assert_cached_dumps(
        Grammar::Php,
        &[
            (
                "<?php f(fn()=>$a!==g() /*x*/;);",
                "e08687f8033de39bbb88aa31a22318b182818d468f2f3883a73d3ddc45613a30",
            ),
            (
                "<?php for (fn()=>g() /*x*/;;);",
                "19f743e9927970f154d4565b6426a68b0350cedc093e560af5e5184b81648b31",
            ),
        ],
    );
}

#[test]
fn shared_pattern_successors_must_come_from_one_caller() {
    assert_cached_dumps(
        Grammar::Ocaml,
        &[
            (
                "A.<",
                "14f916879e178e6b092446c7f87afbcbb8c64c775168318926568ee57488b5c8",
            ),
            (
                "a.<",
                "8c72916dfbba699273ecd7a2bb91906605c62a6b0a84017b4ac00ae258adcc60",
            ),
            (
                "A.<x",
                "8cfdca3feddf59ca4b68cb1132814de21108ad0920c10c124fca08cf1c2096ad",
            ),
            (
                "! <-",
                "a0d0758bf77bbd7146338bb809a926351a9214bef12b4be52b677a8bb65aa623",
            ),
        ],
    );
}

#[test]
fn a_shared_return_stays_in_order_after_another_argument() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "f()=>g(a.b,c,",
                "7888ab34f26a4a35ce7875a21f667391de6f855c22690b50e50597aa5607cf67",
            ),
            (
                "f()=>g(a.b,c.d,",
                "7656dc6be1051b01e03f4d557ce0123c722f0f6cad26799592504a82ceb0ba35",
            ),
            (
                "f()=>g(a.b,c.d,e.f,",
                "01b306f9f8ccb70ba9ebe5d2594de7eb06f323d57354b6b2b97f59e9b2fe4a17",
            ),
        ],
    );
}

#[test]
fn an_error_only_read_cannot_commit_an_operator() {
    assert_cached_dumps(
        Grammar::Julia,
        &[
            (
                "f(a + > .55)",
                "7070b6512cd7a63409fa3929abe4983d922790e6e884233c3ce3308e89fce32b",
            ),
            (
                "begin\nv 6\nend",
                "fdd02a4a1207af35bc6f3a6e2b8c01e8366f5b10a5c267febaa77ce88846c53f",
            ),
            (
                "struct S\n a::X 22\n b::T=0\nend",
                "1a83552bd29554ab75d70158c2fb194bac3ff6d93daa78cd2bdeeddba9642eab",
            ),
            (
                "f(a + > 22)",
                "843eb9bd90de8d621ab99311aaabc1b3dc46c7528094b536361934d00c5fae4d",
            ),
        ],
    );
}

#[test]
fn layout_close_uses_the_less_costly_fold_of_the_same_caller() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[
            (
                ":\n z\n x:a bbbbbbbbb()",
                "25a8945f55717343fee00c105ff7eda28868c3d47dd0f8bae565c88daadfe5fb",
            ),
            (
                ":\n z\n x:a bbbbbbbbbb()",
                "4fcfae1ba2d833929c91c1c41a88ab58510fe677605a3807e8f7be3deef9eeaa",
            ),
            (
                ":\n z\n x:a bbbbbbbbbbb()",
                "0e2c960963b610948b32cdcb680e8a455bd06c80ad422a8d8f53598f03256fbd",
            ),
            (
                ":\n z\n x:a bbbbbbbbbb()\nq",
                "5c4b365858c4ecc776034461142ec605a89d87c032c34abc57148a29ef245dd0",
            ),
            (
                ":\n x:a bbbbbbbbb()",
                "ba90ef4caf1bf87c8fb3f7f362892204114cddb0ec8430ecfa8a983b6c84ab20",
            ),
            (
                ":\n x:a bbbbbbbbbb()",
                "52e37fecb3d58fec2cfa6364fba1a39f6c1ed826fd9814fd48fc794158260078",
            ),
            (
                ":\n x:a bbbbbbbbbbb()",
                "ea2e0771592c75cca144f9c9b7c55ae16a8e4a7147d3d35fdda105c43c19d716",
            ),
        ],
    );
}

#[test]
fn a_foreign_suffix_requires_the_same_lexical_context_after_the_word() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "let a=(!b 1)",
                "3d2f36cbebe594ff4c5564aee9cea4fbb7ea4bdd30d34d3617362455d7a0693a",
            ),
            (
                "let a=(b 1)",
                "e2ff0beff109dc7fcc3e0b1237da4065287a1b760197a9b3424974ff90fba989",
            ),
            (
                "fn f(){x(x=A 0x11)}",
                "da67449fb373bbe0eca71586c5d844a2c01c466f35aea8ec628d2da0b04b80f1",
            ),
            (
                "let x=a is b 0x1",
                "4780e7a1ba77c1e416713799454d504fce1f2c343e3902ebec98852b24ee8541",
            ),
            (
                "let a=(!b /* gap */ 23)",
                "7657bda8285d6d89f4c85caadb81f14102a973e108fd9c3e0aa91e946903a365",
            ),
            (
                "let a=(!b 0x11)",
                "9bd2e97fdb1205965a4330644d860de8e988748407da325b77a28357fa7b3767",
            ),
            (
                "let a=(not b /* gap */ 23)",
                "5e3c37daa07a5e1626469ca90c782af5e19cb7a61df08cfc4352a6ffdec52aaa",
            ),
            (
                "let a=(-(b 1))",
                "f2961ff295497452f85ebb6e59a22c0eef1479c03cfe85d0884284643691e791",
            ),
        ],
    );
}

#[test]
fn the_next_completed_item_can_be_a_terminal_of_a_repetition() {
    assert_cached_dumps(
        Grammar::Tsx,
        &[
            (
                "{return <a><b c\"/><d/></a>;\n}",
                "da9d5f9aa2b9deaf7bf7682ee34a820798b67ef5777401c1d738e51be8e4bcc5",
            ),
            (
                "{return <a><b c\"/><d/></a>;}",
                "83fb4cd0b944d035fedecdf500bad63a26e652f28034035445f18c55e09327c1",
            ),
            (
                "{return <a><b c/><d/></a>;\n}",
                "b22338cf19c967c0599e4dd3f8861194f4715b3b557ef560929a37ba3d8b7970",
            ),
            (
                "<a><b c\"/><d/></a>;",
                "553e36f31a676fb78288c5742499e980cdd9051e93f17d059e631682b1a1cd3f",
            ),
            (
                "<a><b c\"/><d/></a>",
                "3ad1a0dc5a919ef5c4f1a62b04341a97bcf7a26ce67950d0e727c2c83b9b8359",
            ),
        ],
    );
}

#[test]
fn a_fresh_shift_after_an_error_keeps_the_caller_across_comments() {
    assert_cached_dumps(
        Grammar::Go,
        &[
            (
                "{a[T X]\n//\nfunc f[T Y](v...",
                "101b34ccc1f869824bb9d7e630d72e8218096516657fad4274d51aaac6a9e944",
            ),
            (
                "{a[T X]\nfunc f[T Y](v...",
                "723956a2805d2be0b7343ccafb66e49971b9fc1f1507c9226d0cbb29e01f1691",
            ),
            (
                "{x[T Key]\n// Gap\nfunc h[U Val](ys ...U) U {}",
                "d2866da7969df48097646981722fea44a286993b4982a59bc0867be873b22b6e",
            ),
        ],
    );
}

#[test]
fn parked_reductions_and_active_callers_share_one_limit() {
    assert_cached_dumps(
        Grammar::Go,
        &[
            (
                "func f(){a:=`\n\n\n\n\n``//\nb,c:=e(a.n)\nfor f.I{f.P(s.h.e)}\n}",
                "b0460f905ab233df8ee0100169d606418c69ebf6c6cfa53b64c07c11387f5e4c",
            ),
            (
                "func f(){a:=`\n\n\n\n\n``//\nb,c:=a\nfor f.I{f.P(s.h.e)}\n}",
                "51e6326df28c06cb1163699f712f97dfb072f6f9c0d1d1d68dcec24a5e456d68",
            ),
        ],
    );
}

#[test]
fn a_second_word_needs_an_unclaimed_field() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "b()=>(final T k v);",
                "1b9b597cae982f35458092ce450f404f2d68e98c4d6f8f26045c9cd2582d0e92",
            ),
            (
                "b()=>(final T k) => 0;",
                "ec376bcc75fab3a7815b061592d03b11466007dcea90de905daa36d8188eb32f",
            ),
            (
                "b()=>(final T k\nv);",
                "c84209556241233d9c17a2ced1b6b8433545e214b79cb42ddcbdae74cacfb550",
            ),
            (
                "b()=>(final x in y);",
                "85b1e357f9621b7120845b0ee06a633b4a750ffead83ede44086daf55dc6973a",
            ),
        ],
    );
}

#[test]
fn a_new_fold_does_not_charge_a_separator_it_already_contains() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "b()=>{for(k in a();q();;z();g();h();",
                "22b806a56da883b58804a30a4eeaf26a835f3d5ae4c6b80107bfbc6510113220",
            ),
            (
                "b([!p=t();x(1);y(1);final v=m()]);",
                "df9ae68e303d12f272a5f2e9d863a0cbe4ae7d33e53eb7a1e1c6a2ecb8f70ea3",
            ),
            (
                "b([!p=t();\n\n\n\n\n\n\n\nx(1);y(1);final v=m()]);",
                "dbfc8b94d92da5c14cebd93b075bc6425469a044cb631780cc6defd2a841fb44",
            ),
        ],
    );
}

#[test]
fn a_later_error_stays_after_an_independent_popped_body() {
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            (
                "fun f(){val x=a&&b(1b=1}\n",
                "eb6d392ffedcd1d0f316155336417342f175cbf3e84009ad77f59cfe0c0ab702",
            ),
            (
                "fun f(){val x=a(a b=x}",
                "a2acde49c3025ffaed25064ba3bc6b20019b54b63ed2a9e44ce4413438712cb7",
            ),
            (
                "fun f(){val x=a(a b=x}\n",
                "136c7ed754ecfcbdb2cdd43564c6f2781905c8cd89f86425ccefeef5b9679f27",
            ),
            (
                "fun f(){val x=a(a b=1}",
                "4552761a767306037da9a7cbe9d171bae61e124a38c37b51c5831e057c49e0bb",
            ),
            (
                "fun f(){val x=a(a b=1}\n",
                "98d0d219a7b024b42124adb53adaff33b0cf28ba28775e8eb866ec04aac4ae96",
            ),
            (
                "fun f(){val x=a(a, b=1)}",
                "441d4ec600b3cd1db6fac8c0b9efb357e813aaea8f144123f457503a4dc482d3",
            ),
        ],
    );
}

#[test]
fn a_nested_word_keeps_its_field_if_the_enclosing_call_continues() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "b() => f((final T x y) z()){ g(); }",
                "f0d27c7c095a59bef0e24b0d93fd62a854362106cc02ac05cc529a87a40299a1",
            ),
            (
                "b()=>f(final T k v);",
                "9d55b678ff7e62b501fce790b5c6d8014c80ea983bec4bd011a08b5290d40344",
            ),
        ],
    );
}

#[test]
fn a_clean_final_item_preserves_the_earlier_layout_repair() {
    assert_cached_dumps(
        Grammar::PythonV0_20_4,
        &[(
            ":\n z\n x:a bbbbbbbbbb()\n q\n",
            "aafcd2304eca01dfcbcff75d5247d6cea596466e39e0183487cfe1696216fb23",
        )],
    );
}

#[test]
fn an_empty_pair_must_return_to_the_real_caller() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "g()=>f((final K i j) ; z();}",
                "3c1c10c3bcad1d268fc61a3cf4214315506a8564471d74f4b8a101e3f8528496",
            ),
            (
                "g(x){if(x case (final K i j) .z()){f();}",
                "4af09f9b9b0cbceb5c9f9a8b4480b70c2a2d307a8730580fe40f36ebfc01c696",
            ),
        ],
    );
}

#[test]
fn a_shared_shift_after_a_fold_does_not_confirm_the_skipped_tokens() {
    assert_cached_dumps(
        Grammar::Elixir,
        &[
            (
                "f(0,k: 0\n\n\n\n\n1b(cc,d)",
                "9aa919fa683575889c4c1a8db043f11537171ae20d9e4b58ce8f679453c05649",
            ),
            (
                "(0],k: 0\n\n\n\n\n\n\n\na b(cc,d",
                "27296110a09f9978598685aa24ba43487c9c5f3e806e38cba9f0378928465b84",
            ),
            (
                "[0),k: 0\n\n\n\n\n\n\n\na b(cc,d",
                "d2b589f649ff0795eb423722ac3abf32af72bcb273af5f5aa40823c62f466fdf",
            ),
            (
                "(0,k: 0\n\n\n\n\n\n\n\na b(cc,d",
                "bc184b554e97a261e281efec719628de1ead8093715195f6267d6d0c51909d16",
            ),
            (
                "[0),k: 0\n\n\n\n\n\n\na b(cc,d",
                "48634570ea01430423ccffde30a54e278e3d88800443c366c8781b25b752291a",
            ),
        ],
    );
}

#[test]
fn a_wrapper_does_not_erase_an_independent_exit() {
    assert_cached_dumps(
        Grammar::Dart,
        &[
            (
                "f()=>g((final A i j).x()){}",
                "8407f486d8aa83047e1e8dc01a6ba5b25e0b3222f04b2780eda97a13b48b0105",
            ),
            (
                "f(){x=(final A i j);",
                "3fbe12a56c9a20d374f85a90bb175b8a4902b5fc98bd7584efdd02f0e49e60c4",
            ),
            (
                "f()=>((final A i j)+x){}",
                "a5c24276583351343bd293e6df3fc7b8bfb36d379b89e40e4c2a5a0c80647b3e",
            ),
        ],
    );
}
