//! Focused N2.1 unit tests for unified EOF, multi-missing completion, and empty-root detection.

use super::eof::{completes_accepting_document, is_empty_end_return};
use super::frontier::{FrontierSeed, Policy, SessionConfig, SessionResult};
use super::machine::{HeadPhase, Machine};
use super::session::run_seeds;
use super::tests::compile_fixture;
use crate::language::Language;
use crate::parse::input::Input;
use std::sync::OnceLock;

fn block_assign_grammar() -> &'static Language {
    static LANG: OnceLock<Language> = OnceLock::new();
    LANG.get_or_init(|| {
        compile_fixture(
            r#"{
        "name": "eof_block_assign",
        "word": "id",
        "extras": [{ "type": "PATTERN", "value": "[ \t\n]+" }],
        "rules": {
            "program": {
                "type": "REPEAT",
                "content": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "SYMBOL", "name": "block" },
                        { "type": "SYMBOL", "name": "attr" }
                    ]
                }
            },
            "block": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "id" },
                    { "type": "STRING", "value": "{" },
                    { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "attr" } },
                    { "type": "STRING", "value": "}" }
                ]
            },
            "attr": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "id" },
                    { "type": "STRING", "value": "=" },
                    { "type": "SYMBOL", "name": "id" }
                ]
            },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#,
            None,
        )
    })
}

fn run_block_assign(source: &[u8], check_empty_end: bool) -> SessionResult {
    let language = block_assign_grammar();
    let mut input = Input::with_ranges_and_control(language, source, &[], None).expect("input");
    let (mut machine, seed) =
        Machine::start(language, None, input.recovery_start(0)).expect("machine");
    if check_empty_end {
        assert!(
            is_empty_end_return(&machine, language.table.start),
            "nullable repeat program must be recognized as empty-end-return"
        );
    }
    let result = run_seeds(
        &mut machine,
        &mut input,
        source,
        vec![FrontierSeed {
            head: seed,
            owner: 0,
            origin: None,
        }],
        SessionConfig {
            policy: Policy::TransitiveProgress,
            complete: true,
            separate_owners: false,
            linked_return: false,
        },
    )
    .expect("run")
    .expect("winner");
    assert!(
        matches!(result.winner.phase, HeadPhase::Finished { eof_halt: false }),
        "incomplete block at EOF must complete via missing closer, not halt"
    );
    assert!(
        completes_accepting_document(&machine, result.winner.stack).expect("accepting document")
    );
    result
}

#[test]
fn eof_empty_root_detection_and_multi_missing_completion() {
    // Multi-line unclosed block with incomplete assignment at EOF:
    // Finish::Halt costs > 1300 (6+ trees + 5 newlines), so 2-step MISSING (id + }, cost 1220) wins!
    let result = run_block_assign(
        b"locals {\n  first = alpha\n  second = beta\n  third = gamma\n  fourth = ",
        true,
    );
    assert!(
        result.stats.missing_emitted >= 2,
        "expected >= 2 missing tokens (operand + closer), got {}",
        result.stats.missing_emitted
    );
}

#[test]
fn eof_return_with_closer_closes_enclosing_block_in_one_step() {
    // Trailing junk `fourth = =` inside an unclosed block at EOF:
    // popping the malformed tail back to the open `block {` and inserting ONE `}` must accept.
    run_block_assign(
        b"locals {\n  first = alpha\n  second = beta\n  third = gamma\n  fourth = =",
        false,
    );
}

#[test]
fn eof_sibling_caller_arbitrates_nested_unclosed_blocks_with_extra_entry() {
    // Nested brace blocks with a nonterminal extra (comment) so closing an inner block enters
    // an extra-entry receiver while the enclosing outer block remains unclosed at EOF.
    let language = compile_fixture(
        r#"{
        "name": "eof_sibling_blocks",
        "word": "id",
        "extras": [
            { "type": "PATTERN", "value": "[ \t\n]+" },
            { "type": "SYMBOL", "name": "comment" }
        ],
        "rules": {
            "program": {
                "type": "REPEAT",
                "content": { "type": "SYMBOL", "name": "decl" }
            },
            "decl": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "id" },
                    { "type": "SYMBOL", "name": "block" }
                ]
            },
            "stmt": {
                "type": "CHOICE",
                "members": [
                    { "type": "SYMBOL", "name": "block" },
                    { "type": "SEQ", "members": [{ "type": "SYMBOL", "name": "id" }, { "type": "STRING", "value": ";" }] }
                ]
            },
            "block": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "{" },
                    { "type": "REPEAT1", "content": { "type": "SYMBOL", "name": "stmt" } },
                    { "type": "STRING", "value": "}" }
                ]
            },
            "comment": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "//" },
                    { "type": "PATTERN", "value": "[^\n]*" }
                ]
            },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#,
        None,
    );
    // Outer `b { y; { z; }` lacks its outer `}` at EOF: inner `}` finishes `{ z; }` in an
    // LR(1) state whose lookahead excludes `END`, folds into the outer `block_repeat1`, and
    // triggers `sibling_eof_caller` arbitration back to the accepting `a { x; }` caller,
    // including when a leading comment extra precedes the completed sibling.
    for source in [
        b"a { x; } b { y; { z; }".as_slice(),
        b"// before\na { x; } b { y; { z; }".as_slice(),
    ] {
        let end = source.len();
        let (tree, stats) = super::experiment::parse_with_stats(&language, source);
        let dump = crate::dump::dump2(&tree);
        assert!(
            dump.contains(&format!("\tprogram\t0\t{end}\t")),
            "outer unclosed block with valid prefix decl must accept at EOF, got:\n{dump}"
        );
        assert!(
            stats.pops_emitted >= 1,
            "expected return_to_sibling_caller to emit a pop replacing the missing closer, got {stats:?}\ndump:\n{dump}"
        );
    }
}

#[test]
fn eof_sibling_caller_falls_back_to_document_root_for_sole_declaration() {
    let language = compile_fixture(
        r#"{
            "name": "eof_sibling_root",
            "extras": [
                { "type": "PATTERN", "value": "[ \t]+" },
                { "type": "SYMBOL", "name": "comment" }
            ],
            "rules": {
                "program": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "decl" }
                },
                "decl": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "fn" },
                        { "type": "SYMBOL", "name": "id" },
                        { "type": "SYMBOL", "name": "block" }
                    ]
                },
                "block": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "{" },
                        { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "stmt": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "id" },
                                { "type": "STRING", "value": ";" }
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "if" },
                                { "type": "STRING", "value": "(" },
                                { "type": "SYMBOL", "name": "id" },
                                { "type": "STRING", "value": ")" },
                                { "type": "SYMBOL", "name": "block" }
                            ]
                        }
                    ]
                },
                "comment": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "//" },
                        { "type": "PATTERN", "value": "[^\n]*" }
                    ]
                },
                "id": { "type": "PATTERN", "value": "[a-z]+" }
            }
        }"#,
        None,
    );
    // Sole declaration at EOF whose inner block closed a sibling repeat member:
    // short span returns to the document root (program(ERROR)), while long span
    // where progress_dominates holds keeps the halted ERROR root.
    let short = b"fn f { x; if(a) { y; }";
    let short_tree = crate::parse::parse(&language, short);
    let short_dump = crate::dump::dump2(&short_tree);
    assert!(
        short_dump.contains(&format!("\tprogram\t0\t{}\t", short.len()))
            && short_dump.contains("\tERROR\t"),
        "short sole-decl sibling EOF should return program(ERROR), got:\n{short_dump}"
    );
    let long = b"fn f {                                                    x; if(a) { y; }";
    let long_tree = crate::parse::parse(&language, long);
    let long_dump = crate::dump::dump2(&long_tree);
    assert!(
        long_dump.contains(&format!("0\tERROR\t0\t{}\t", long.len())),
        "long sole-decl sibling EOF exceeding progress margin should halt at ERROR, got:\n{long_dump}"
    );
}
