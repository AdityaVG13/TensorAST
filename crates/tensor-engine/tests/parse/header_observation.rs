use crate::parse::{Grammar, assert_cached_dumps};

#[test]
fn keyword_boundaries_share_closers_but_not_expression_starters() {
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            (
                "class A())",
                "e89c0c8c71f068331de5ab5f8c94ba87a433c110ee55d9d090cb4f0789231d6a",
            ),
            (
                "class A() )",
                "310b823d78fc505391988ab62c8e6c10c77e3fffe78b6109c4eb2e0cf6a9291c",
            ),
            (
                "class A() \"",
                "8150aab518a39f5e03ec148b23a5a84ba5e10bedeab5f592ac8630fcdf94f74e",
            ),
            (
                "class A() +",
                "8150aab518a39f5e03ec148b23a5a84ba5e10bedeab5f592ac8630fcdf94f74e",
            ),
            (
                "fun f() )",
                "3d956e06bf519d1dbf85132d4b60cd4bf170fe940e3b4479f9b53bd5cd12cfb4",
            ),
            (
                "fun f() \"",
                "e89156e971cb6320bceac35589ab13b2dcd55a73fbae2c8530b469a754e2a0ff",
            ),
            (
                "fun f(){} \"",
                "0492f14b73a27eb733d145b665934af7eb3cca153002ed9a0d52c319a2f0b314",
            ),
            (
                "fun f() = \"x\"",
                "7854d39c02710468f4976bb1471d9de7fff5807f2a40b672aaef6f751b56e397",
            ),
            (
                "class A<T>() where T:B {}",
                "5636d54879cf0e15aac93cd8bae915e2f0de1bd843d132dfc9bde1f937ecd802",
            ),
        ],
    );
}

#[test]
fn a_substituted_tail_still_pays_for_the_lines_it_would_skip() {
    let prefix = "a\nfun f(}j:T){}";
    let tail = format!("{prefix}{}", "\n".repeat(49));
    assert_cached_dumps(
        Grammar::Kotlin,
        &[
            (
                prefix,
                "760dc536d14b3c64af86368871cd46c5234138489c5e2a3bab57e8eb46c2e2bd",
            ),
            (
                &tail,
                "07fa7b987d074c2d2a023b4732836a6f9b5d3d91dde529012d4795ab75e109ec",
            ),
        ],
    );
}
