//! N4.2 hard verification gates for the permanent USRM recovery engine:
//! 1. Fuel-sweep monotonicity (`0..N`): every budget either refuses cleanly (`None`)
//!    or produces byte-identical `TSDUMP/2` to the unrestricted parse.
//! 2. 4-path matrix (`{compiled, loaded .tlang} × {uncontrolled, controlled}`).
//! 3. Incremental edit (`clean->damaged`, `damaged->clean`, `damaged->damaged`)
//!    and multi-window included-range parity against fresh parses.

use super::dump2;
use crate::parse::{Grammar, RefusalKind, cached_language, compile_grammar_json};
use std::sync::OnceLock;
use tensor_engine::Language;
use tensor_engine::control::Invocation;
use tensor_engine::parse::{parse, parse_with_control, parse_with_old_tree, parse_with_ranges};
use tensor_engine::tree::{InputEdit, Point, Range};

fn structured_block_language() -> &'static Language {
    static LANG: OnceLock<Language> = OnceLock::new();
    LANG.get_or_init(|| {
        compile_grammar_json(
            r#"{
            "name": "n42_block_extra",
            "extras": [
                { "type": "PATTERN", "value": "[ \t\r\n]+" },
                { "type": "SYMBOL", "name": "note" }
            ],
            "rules": {
                "program": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
                "stmt": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "let" },
                                { "type": "SYMBOL", "name": "ident" },
                                { "type": "STRING", "value": "=" },
                                { "type": "SYMBOL", "name": "expr" },
                                { "type": "STRING", "value": ";" }
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "{" },
                                { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
                                { "type": "STRING", "value": "}" }
                            ]
                        }
                    ]
                },
                "expr": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "SYMBOL", "name": "ident" },
                        { "type": "SYMBOL", "name": "num" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "(" },
                                { "type": "SYMBOL", "name": "expr" },
                                { "type": "STRING", "value": ")" }
                            ]
                        }
                    ]
                },
                "note": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "/*" },
                        { "type": "REPEAT1", "content": { "type": "SYMBOL", "name": "ident" } },
                        { "type": "STRING", "value": "*/" }
                    ]
                },
                "ident": { "type": "PATTERN", "value": "[a-z_][a-z0-9_]*" },
                "num": { "type": "PATTERN", "value": "[0-9]+" }
            }
        }"#,
            None,
        )
        .expect("compile block+extra grammar")
    })
}

fn external_quote_language() -> &'static Language {
    static LANG: OnceLock<Language> = OnceLock::new();
    LANG.get_or_init(|| {
        let grammar_json = r#"{
        "name": "n42_ext_quote",
        "externals": [
            { "type": "SYMBOL", "name": "q_open" },
            { "type": "SYMBOL", "name": "q_close" }
        ],
        "extras": [
            { "type": "PATTERN", "value": "[ \t\r\n]+" }
        ],
        "rules": {
            "doc": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
            "item": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "q_open" },
                    { "type": "SYMBOL", "name": "q_close" },
                    { "type": "STRING", "value": ";" }
                ]
            }
        }
    }"#;
        let scanner_json = r#"{
        "version": 1,
        "quotes": { "prefixes": [""], "quotes": "\"", "escape": "\\", "braces": "{}" },
        "tokens": [
            { "external": "q_open",  "primitive": "quoted", "phase": "open" },
            { "external": "q_close", "primitive": "quoted", "phase": "close" }
        ]
    }"#;
        compile_grammar_json(grammar_json, Some(scanner_json)).expect("compile scanner grammar")
    })
}

fn point_at(src: &[u8], offset: usize) -> Point {
    let mut row = 0u32;
    let mut col = 0u32;
    for &b in &src[..offset] {
        if b == b'\n' {
            row += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    (row, col)
}

fn source_edit(
    old_src: &[u8],
    new_src: &[u8],
    start: usize,
    old_end: usize,
    new_end: usize,
) -> InputEdit {
    InputEdit {
        start_byte: u32::try_from(start).expect("start fits u32"),
        old_end_byte: u32::try_from(old_end).expect("old_end fits u32"),
        new_end_byte: u32::try_from(new_end).expect("new_end fits u32"),
        start_position: point_at(old_src, start),
        old_end_position: point_at(old_src, old_end),
        new_end_position: point_at(new_src, new_end),
    }
}

#[test]
fn single_insertions_keep_their_tree_across_edit_and_undo() {
    let pins: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../corpora/engine-recovery-v1/real-pins.json"
    ))
    .unwrap();
    let mut seen = std::collections::HashSet::new();
    for row in pins["single_insertions"].as_array().unwrap() {
        let name = row["language"].as_str().unwrap();
        let path = row["source"].as_str().unwrap();
        let clean = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path),
        )
        .unwrap();
        let at = usize::try_from(row["byte"].as_u64().unwrap()).unwrap();
        let insert = row["insert"].as_str().unwrap();
        assert_eq!(insert.len(), 1, "{row}");
        let mut changed = clean.clone();
        changed.insert_str(at, insert);
        assert!(
            seen.insert((name, super::sha256_hex(&changed))),
            "duplicate input: {row}"
        );
        let pair = crate::support::lang_cache::cached_repo_pair(name);
        let original = clean.as_bytes();
        let edited = changed.as_bytes();
        for lang in [&pair.0, &pair.1] {
            let fresh = dump2(&parse(lang, edited));
            assert_eq!(
                super::sha256_hex(&fresh),
                row["dump_sha256"].as_str().unwrap(),
                "{row}"
            );
            assert_fuel_edges(lang, edited, &fresh);
            let mut tree = parse(lang, original);
            let initial = dump2(&tree);
            tree.edit(&source_edit(original, edited, at, at, at + 1));
            let mut actual = parse_with_old_tree(lang, edited, Some(&tree));
            assert_eq!(dump2(&actual), fresh, "edit {row}");
            actual.edit(&source_edit(edited, original, at, at + 1, at));
            assert_eq!(
                dump2(&parse_with_old_tree(lang, original, Some(&actual))),
                initial,
                "undo {row}"
            );
        }
    }
    assert_eq!(seen.len(), 4);
}

pub(super) fn assert_fuel_edges(lang: &Language, source: &[u8], expected: &str) {
    let run = |control: &Invocation<'_>| parse_with_control(lang, source, &[], None, control);
    let probe = Invocation::unlimited();
    assert_eq!(dump2(&run(&probe).unwrap()), expected);
    let work = probe.work();
    assert!(work > 0);
    assert_eq!(dump2(&run(&Invocation::new(work)).unwrap()), expected);
    assert_eq!(
        run(&Invocation::new(work - 1)).unwrap_err().kind,
        RefusalKind::Fuel
    );
}

fn assert_fuel_monotone(lang: &Language, source: &[u8], label: &str) {
    let baseline = dump2(&parse(lang, source));
    let probe = Invocation::new(u64::MAX);
    let unlimited =
        parse_with_control(lang, source, &[], None, &probe).expect("unlimited must succeed");
    assert_eq!(
        dump2(&unlimited),
        baseline,
        "{label}: unlimited control mismatch"
    );
    let needed = probe.work();
    assert!(needed > 0, "{label}: expected non-zero work");

    // Dense sweep near 0, around the exact transition, and geometric steps across 0..=needed.
    let mut budgets: Vec<u64> = (0..=40).collect();
    let mut step = 1u64;
    while step < needed {
        budgets.push(step);
        step = step.saturating_mul(2);
    }
    for delta in 0..=24 {
        if let Some(b) = needed.checked_sub(delta) {
            budgets.push(b);
        }
    }
    budgets.push(needed);
    budgets.push(needed.saturating_add(16));
    budgets.sort_unstable();
    budgets.dedup();

    let mut saw_refusal = false;
    let mut first_ok: Option<u64> = None;
    for budget in budgets {
        let fuel = Invocation::new(budget);
        match parse_with_control(lang, source, &[], None, &fuel) {
            Err(_) => {
                assert!(
                    first_ok.is_none(),
                    "{label}: non-monotone refusal at budget {budget} after succeeding at {first_ok:?}"
                );
                saw_refusal = true;
            }
            Ok(tree) => {
                assert_eq!(
                    dump2(&tree),
                    baseline,
                    "{label}: fuel={budget} produced non-identical tree"
                );
                first_ok.get_or_insert(budget);
            }
        }
    }
    assert!(saw_refusal, "{label}: zero/tiny fuel must refuse");
    assert!(first_ok.is_some(), "{label}: sufficient fuel must succeed");
}

#[test]
fn fuel_sweep_monotonicity_across_one_error_multi_error_and_scanner() {
    let json = cached_language(Grammar::Json);
    assert_fuel_monotone(json, br#"{"a": [1, 2, "b": 3}"#, "json_one_error");

    let block = structured_block_language();
    assert_fuel_monotone(
        block,
        b"{ /* note 123 */ let x = (1; let y = ; /* unclosed",
        "block_multi_error_and_extra",
    );

    let ext = external_quote_language();
    assert_fuel_monotone(ext, b"\"\"; \"", "scanner_unclosed_quote");
}

#[test]
fn four_path_matrix_compiled_vs_loaded_tlang_x_control() {
    let cases: [(&str, &Language, &[&[u8]]); 3] = [
        (
            "json",
            cached_language(Grammar::Json),
            &[br#"{"k": [1, 2]}"#, br#"{"k": [1, 2"#],
        ),
        (
            "block_extra",
            structured_block_language(),
            &[
                b"{ /* ok */ let a = (1); }",
                b"{ /* bad 9 */ let a = (1; let b = ;",
            ],
        ),
        (
            "ext_quote",
            external_quote_language(),
            &[b"\"\";", b"\"\" \""],
        ),
    ];

    for (name, compiled, inputs) in cases {
        let bytes = compiled.to_bytes();
        let loaded_owned = Language::from_owned_bytes(bytes.clone()).expect("load owned .tlang");
        let loaded_borrowed = Language::from_bytes(&bytes).expect("load borrowed .tlang");

        for (i, src) in inputs.iter().enumerate() {
            let compiled_dump = dump2(&parse(compiled, src));
            let paths = [
                (
                    "compiled controlled",
                    dump2(
                        &parse_with_control(compiled, src, &[], None, &Invocation::unlimited())
                            .expect("compiled controlled"),
                    ),
                ),
                ("loaded owned .tlang", dump2(&parse(&loaded_owned, src))),
                (
                    "loaded owned controlled",
                    dump2(
                        &parse_with_control(
                            &loaded_owned,
                            src,
                            &[],
                            None,
                            &Invocation::unlimited(),
                        )
                        .expect("loaded owned controlled"),
                    ),
                ),
                (
                    "loaded borrowed .tlang",
                    dump2(&parse(&loaded_borrowed, src)),
                ),
            ];
            for (path, actual) in paths {
                assert_eq!(compiled_dump, actual, "{name}[{i}]: compiled != {path}");
            }
        }
    }
}

#[test]
fn incremental_edit_and_included_ranges_match_fresh_parse() {
    type EditCase<'a> = (&'a [u8], &'a [u8], usize, usize, usize);
    let language = structured_block_language();

    // Chain: clean -> damaged -> damaged -> clean.
    let initial_clean = b"let a = 1;\n{ let b = (2); }\nlet c = 3;\n";
    let missing_closer = b"let a = 1;\n{ let b = (2; }\nlet c = 3;\n";
    let double_error = b"let a = 1;\n{ let b = (2; let d = }\nlet c = 3;\n";
    let repaired = b"let a = 1;\n{ let b = (2); let d = 4; }\nlet c = 3;\n";

    let mut tree = parse(language, initial_clean);
    let transitions: &[EditCase<'_>] = &[
        (initial_clean, missing_closer, 23, 24, 23), // delete `)` (clean -> damaged)
        (missing_closer, double_error, 24, 24, 32),  // insert ` let d =` (damaged -> damaged)
        (double_error, repaired, 23, 33, 37),        // repair `); let d = 4; ` (damaged -> clean)
    ];
    for (step, &(old_src, new_src, start, old_end, new_end)) in transitions.iter().enumerate() {
        assert_eq!(&old_src[..start], &new_src[..start], "step {step} prefix");
        assert_eq!(
            &old_src[old_end..],
            &new_src[new_end..],
            "step {step} suffix"
        );
        tree.edit(&source_edit(old_src, new_src, start, old_end, new_end));
        let inc = parse_with_old_tree(language, new_src, Some(&tree));
        let tail = inc.root().child(2).unwrap();
        assert_eq!(tail.kind(), "stmt");
        assert_eq!(tail.range(), tree.root().child(2).unwrap().range());
        let closer = [1, 1, 3, 2]
            .into_iter()
            .fold(inc.root(), |node, i| node.child(i).unwrap());
        let end = if new_src == repaired { 24 } else { 23 };
        assert_eq!(
            (closer.kind(), closer.byte_range(), closer.is_missing()),
            (")", 23..end, end == 23)
        );
        let fresh = parse(language, new_src);
        assert_eq!(
            dump2(&inc),
            dump2(&fresh),
            "incremental edit step {step} diverged from fresh parse"
        );
        tree = inc;
    }

    // Multi-window included ranges across damaged fragments must match between compiled and loaded .tlang.
    let host = b"HEADER let x = (1; FOOTER let y = 2; TAIL";
    let first_window = Range {
        start_byte: 7,
        end_byte: 18,
        start_point: point_at(host, 7),
        end_point: point_at(host, 18),
    };
    let second_window = Range {
        start_byte: 26,
        end_byte: 36,
        start_point: point_at(host, 26),
        end_point: point_at(host, 36),
    };
    let compiled_ranged =
        parse_with_ranges(language, host, &[first_window, second_window]).expect("compiled ranged");
    let loaded = Language::from_owned_bytes(language.to_bytes()).expect("load .tlang");
    let loaded_ranged =
        parse_with_ranges(&loaded, host, &[first_window, second_window]).expect("loaded ranged");
    assert_eq!(
        dump2(&compiled_ranged),
        dump2(&loaded_ranged),
        "ranged damaged parse diverged between compiled and loaded .tlang"
    );
    assert!(compiled_ranged.root().has_error());
    assert_eq!(compiled_ranged.root().start_byte(), 7);
    assert_eq!(compiled_ranged.root().end_byte(), 36);
}

fn compile_potential_fork_fixture(
    broad_name: &str,
    narrow_name: &str,
    fielded_narrow: bool,
    deferred_conflict: bool,
    both_hidden: bool,
) -> Language {
    let narrow_rhs = if fielded_narrow {
        r#"{ "type": "FIELD", "name": "tag", "content": { "type": "SYMBOL", "name": "atom" } }"#
    } else {
        r#"{ "type": "SYMBOL", "name": "atom" }"#
    };
    let tail_member = if both_hidden {
        r#"{ "type": "SEQ", "members": [{ "type": "SYMBOL", "name": "narrow_mark" }, { "type": "STRING", "value": "@" }, { "type": "SYMBOL", "name": "leaf" }] }"#.to_string()
    } else {
        format!(
            r#"{{ "type": "SEQ", "members": [{{ "type": "SYMBOL", "name": "{narrow_name}" }}, {{ "type": "STRING", "value": "@" }}, {{ "type": "SYMBOL", "name": "leaf" }}] }}"#
        )
    };
    let conflict_member = if deferred_conflict {
        format!(
            r#", {{ "type": "SEQ", "members": [{{ "type": "SYMBOL", "name": "{broad_name}" }}, {{ "type": "STRING", "value": "!" }}] }},
                {{ "type": "SEQ", "members": [{{ "type": "SYMBOL", "name": "{narrow_name}" }}, {{ "type": "STRING", "value": "!" }}] }}"#
        )
    } else {
        String::new()
    };
    let conflicts_block = if deferred_conflict {
        format!(r#""conflicts": [["{broad_name}", "{narrow_name}"]],"#)
    } else {
        String::new()
    };
    let extra_mark_rule = if both_hidden {
        format!(r#""narrow_mark": {{ "type": "SYMBOL", "name": "{narrow_name}" }},"#)
    } else {
        String::new()
    };
    let grammar_json = format!(
        r#"{{
            "name": "n42_potential_slot",
            "extras": [{{ "type": "PATTERN", "value": "[ \t\r\n]+" }}],
            {conflicts_block}
            "rules": {{
                "doc": {{ "type": "REPEAT1", "content": {{ "type": "SYMBOL", "name": "item" }} }},
                "item": {{
                    "type": "CHOICE",
                    "members": [
                        {{ "type": "SYMBOL", "name": "holder" }},
                        {{
                            "type": "SEQ",
                            "members": [
                                {{ "type": "STRING", "value": "%" }},
                                {{ "type": "SYMBOL", "name": "leaf" }}
                            ]
                        }}
                    ]
                }},
                "holder": {{
                    "type": "SEQ",
                    "members": [
                        {{ "type": "STRING", "value": "[" }},
                        {{
                            "type": "REPEAT",
                            "content": {{ "type": "SYMBOL", "name": "body" }}
                        }},
                        {{ "type": "STRING", "value": "]" }}
                    ]
                }},
                "body": {{
                    "type": "CHOICE",
                    "members": [
                        {{ "type": "SEQ", "members": [{{ "type": "SYMBOL", "name": "{broad_name}" }}, {{ "type": "STRING", "value": "," }}] }},
                        {{ "type": "SEQ", "members": [{{ "type": "SYMBOL", "name": "{broad_name}" }}, {{ "type": "STRING", "value": ";" }}] }},
                        {tail_member}
                        {conflict_member}
                    ]
                }},
                "{broad_name}": {{ "type": "SYMBOL", "name": "atom" }},
                "{narrow_name}": {narrow_rhs},
                {extra_mark_rule}
                "atom": {{ "type": "SYMBOL", "name": "leaf" }},
                "leaf": {{ "type": "PATTERN", "value": "[a-z]+" }}
            }}
        }}"#
    );
    compile_grammar_json(&grammar_json, None).expect("compile potential fork grammar")
}

fn assert_compiled_and_loaded_dump(lang: &Language, src: &[u8]) -> String {
    let compiled_dump = dump2(&parse(lang, src));
    let loaded = Language::from_owned_bytes(lang.to_bytes()).expect("load .tlang");
    let loaded_dump = dump2(&parse(&loaded, src));
    assert_eq!(
        compiled_dump, loaded_dump,
        "compiled vs loaded .tlang diverged on potential fork fixture"
    );
    compiled_dump
}

#[test]
fn potential_prefers_the_broad_unit_for_hidden_and_visible_first() {
    let visible_broad = compile_potential_fork_fixture("broad", "narrow", false, false, false);
    let visible_dump = assert_compiled_and_loaded_dump(&visible_broad, b"[ a % ]");
    assert!(visible_dump.contains("\tbroad\t"));
    assert!(!visible_dump.contains("\tnarrow\t"));

    let hidden_broad = compile_potential_fork_fixture("_broad", "narrow", false, false, false);
    let hidden_dump = assert_compiled_and_loaded_dump(&hidden_broad, b"[ a % ]");
    assert!(hidden_dump.contains("\tatom\t"));
    assert!(!hidden_dump.contains("\tnarrow\t"));
}

#[test]
fn potential_keeps_the_last_unit_when_both_are_hidden() {
    let lang = compile_potential_fork_fixture("_broad", "_narrow", false, false, true);
    let dump = assert_compiled_and_loaded_dump(&lang, b"[ a % ]");
    assert!(dump.contains("\tnarrow_mark\t"));
}

#[test]
fn potential_does_not_override_a_real_singleton_lookahead() {
    let lang = compile_potential_fork_fixture("broad", "narrow", false, false, false);
    let dump = assert_compiled_and_loaded_dump(&lang, b"[ a @ b ]");
    assert!(!dump.contains("\tERROR\t"));
    assert!(dump.contains("\tnarrow\t"));
    assert!(!dump.contains("\tbroad\t"));
}

#[test]
fn potential_keeps_a_fielded_singleton() {
    let lang = compile_potential_fork_fixture("broad", "narrow", true, false, false);
    let dump = assert_compiled_and_loaded_dump(&lang, b"[ a % ]");
    assert!(dump.contains("\tnarrow\t"));
    assert!(!dump.contains("\tbroad\t"));
}

#[test]
fn potential_keeps_a_singleton_with_deferred_support() {
    let lang = compile_potential_fork_fixture("broad", "narrow", false, true, false);
    let dump = assert_compiled_and_loaded_dump(&lang, b"[ a % ]");
    assert!(dump.contains("\tnarrow\t"));
    assert!(!dump.contains("\tbroad\t"));
}

#[test]
fn potential_support_walk_refuses_cleanly_under_fuel() {
    let lang = compile_potential_fork_fixture("broad", "narrow", false, false, false);
    let src = b"[ a % ]";
    let baseline = dump2(&parse(&lang, src));
    let mut first_ok: Option<u64> = None;
    let mut saw_refusal = false;
    for budget in (0..=800).step_by(4) {
        let fuel = Invocation::new(budget);
        match parse_with_control(&lang, src, &[], None, &fuel) {
            Err(err) => {
                assert_eq!(err.kind, RefusalKind::Fuel);
                assert!(first_ok.is_none());
                saw_refusal = true;
            }
            Ok(tree) => {
                assert_eq!(dump2(&tree), baseline);
                first_ok.get_or_insert(budget);
                if budget > first_ok.unwrap_or(0) + 32 {
                    break;
                }
            }
        }
    }
    assert!(saw_refusal);
    assert!(first_ok.is_some());
}
