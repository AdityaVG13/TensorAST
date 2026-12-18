use super::recovery_gates::assert_fuel_edges;
use super::{Grammar, assert_cached_dumps, cached_pair, dump2, parse, sha256_hex};

#[test]
fn a_block_opener_finishes_the_repeated_expression_but_a_keyword_does_not() {
    assert_cached_dumps(
        Grammar::Moonbit,
        &[
            (
                "test{x;1{}}",
                "284c2f1c1b1339a70b1e1ddc5509b269ce0962e6b8a910e91cf95a80387a9e0b",
            ),
            (
                "test{x;1 if b{}}",
                "65723ff6b3469095a547f885d8ea6c4e36973add7399b623cd2f494a188445db",
            ),
        ],
    );
}

#[test]
fn the_repeated_expression_owns_the_earlier_error_without_merging_it() {
    let source = b"fn f(){x;k \"a\" {}}";
    let (compiled, loaded) = cached_pair(Grammar::Moonbit);
    for language in [compiled, loaded] {
        let dump = dump2(&parse(language, source));
        assert_eq!(
            sha256_hex(&dump),
            "5b86ad13faac21e4fc6e83e4dab99a5500a79b7f8d9918918c000d27a0008df3",
            "{dump}"
        );
        assert_fuel_edges(language, source, &dump);
    }
}
