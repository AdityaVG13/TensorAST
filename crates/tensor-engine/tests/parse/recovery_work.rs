//! Recovery work stays proportional to the input it repairs.
//! Inputs: `corpora/engine-swift-malformed-v1/sweep_*.swift`, one-token
//! mutations of `corpora/engine-swift-v1/{errors,generics}.swift` from the
//! unseen-input sweep, on which nested repair witnesses once grew
//! exponentially (over 80 s each).

use crate::parse::{Grammar, cached_language};
use tensor_engine::control::Invocation;
use tensor_engine::parse::parse_with_control;

fn work(language: &tensor_engine::Language, source: &[u8]) -> u64 {
    let invocation = Invocation::unlimited();
    parse_with_control(language, source, &[], None, &invocation).expect("unlimited parse");
    invocation.work()
}

#[test]
fn damaged_input_recovery_work_is_bounded_on_scratch_grammar() {
    let grammar = r#"{
        "name": "nested_work",
        "extras": [{"type": "PATTERN", "value": "[ \\t\\n]+"}],
        "rules": {
            "prog": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "item"}},
            "item": {"type": "CHOICE", "members": [
                {"type": "SYMBOL", "name": "block"},
                {"type": "SEQ", "members": [
                    {"type": "SYMBOL", "name": "id"},
                    {"type": "STRING", "value": ";"}
                ]}
            ]},
            "block": {"type": "SEQ", "members": [
                {"type": "STRING", "value": "{"},
                {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "item"}},
                {"type": "STRING", "value": "}"}
            ]},
            "id": {"type": "PATTERN", "value": "[a-z]+"}
        }
    }"#;
    let language = crate::support::lang_cache::compile_grammar_json(grammar, None).expect("compile");
    let clean = b"{ a; { b; { c; } } }";
    let damaged = b"{ a; { b; { c; d; ";
    let clean_work = work(&language, clean);
    let damaged_work = work(&language, damaged);
    let tree = tensor_engine::parse::parse(&language, damaged);
    assert!(tree.root().has_error());
    assert!(
        damaged_work <= 100 * clean_work,
        "damaged work {damaged_work} exceeded 100x clean work {clean_work}"
    );
}

#[test]
#[ignore = "holdout fixture; run via --ignored"]
fn damaged_input_recovery_work_is_bounded_by_its_clean_parse() {
    let language = cached_language(Grammar::Swift);
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../corpora/");
    for (clean, damaged) in [
        (
            "engine-swift-v1/errors.swift",
            "engine-swift-malformed-v1/sweep_errors_duplicate.swift",
        ),
        (
            "engine-swift-v1/generics.swift",
            "engine-swift-malformed-v1/sweep_generics_delete.swift",
        ),
    ] {
        let clean_work = work(language, &std::fs::read(format!("{root}{clean}")).unwrap());
        let damaged_work = work(
            language,
            &std::fs::read(format!("{root}{damaged}")).unwrap(),
        );
        // Exponential nested repair measured 590,000x and 1,140,000x here;
        // shared nested answers bring them to 5,200x and 25,000x.
        assert!(
            damaged_work <= 100_000 * clean_work,
            "{damaged}: {damaged_work} work units vs clean {clean_work}"
        );
    }
}

/// Recovery memoizes lexed tokens and scanner states; a file whose recovery
/// outgrows any fixed memo capacity is still parsed, as the reference parses it.
/// A fixed 8,192-token memo once refused this input at line 2,049.
#[test]
fn long_recovery_runs_never_refuse_for_memo_capacity() {
    let language = cached_language(Grammar::C);
    let source = format!("void f(void) {{\n{}}}\n", "  x y\n".repeat(4500));
    let invocation = Invocation::unlimited();
    let tree = parse_with_control(language, source.as_bytes(), &[], None, &invocation)
        .unwrap_or_else(|refusal| panic!("unlimited parse refused: {refusal:?}"));
    let root = tree.root_node();
    assert_eq!(root.end_byte() as usize, source.len());
    assert!(root.has_error());
}

/// A separator already consumed before the error-lexer re-entry must not make
/// an immediate look adjacent. Pinned bytes: `x = 1 + \` with no newline.
/// Opposite: the same immediate inside a string, and a real line continuation.
#[test]
fn a_skipped_separator_is_not_dropped_before_the_error_lexer() {
    let language = cached_language(Grammar::Python);
    let broken = tensor_engine::dump::dump2(&tensor_engine::parse::parse(
        language,
        b"x = 1 + \\",
    ));
    assert!(broken.contains("ERROR\t8\t9\t"), "{broken}");
    assert!(!broken.contains("\\\t8\t9\t"), "{broken}");
    let string = tensor_engine::dump::dump2(&tensor_engine::parse::parse(language, b"\"\\q\""));
    assert!(string.contains("\\\t1\t2\t"), "{string}");
    let continued = tensor_engine::parse::parse(language, b"x = 1 + \\\n2\n");
    assert!(!continued.root().has_error());
}
