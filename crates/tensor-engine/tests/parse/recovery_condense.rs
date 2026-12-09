use super::frontier::{Policy, snapshot_dominates};
use super::machine::{HeadPhase, Machine};
use super::session::run;
use crate::control::{Invocation, RefusalKind};
use crate::parse::input::Input;

#[test]
fn snapshot_dominance_is_acyclic_and_permutation_invariant() {
    // Tuples: (in_error, effective_cost, nodes, contained_unresumed_repair)
    let states = [
        (false, 500u32, 0u32, true),   // unresumed contained repair: ranks ahead, never kills clean peer
        (false, 500, 3, false),        // clean resumed at 500, 3 nodes (cliff at 500 + 451 = 951)
        (false, 950, 1, false),        // diff=450, 450*4=1800 -> NOT dominated
        (false, 951, 1, false),        // diff=451, 451*4=1804 > 1800 -> dominated by (false, 500, 3, false)
        (false, 1200, 6, false),       // dominated by (false, 500, 3, false)
        (true, 600, 0, false),         // error mode -> dominated by clean 500
        (true, 500, 0, false),         // error mode equal cost -> not dominated by clean 500
    ];
    for &a in &states {
        assert!(!snapshot_dominates(a, a), "irreflexive: {a:?}");
        for &b in &states {
            if snapshot_dominates(a, b) {
                assert!(!snapshot_dominates(b, a), "antisymmetric: {a:?} vs {b:?}");
                assert!(a.1 < b.1, "strict cost descent guarantees acyclicity: {a:?} -> {b:?}");
            }
        }
    }
    // Exact 1800 cliff check (Discovery ocaml_interface spectrometry).
    assert!(!snapshot_dominates(states[1], states[2]), "450 * 4 == 1800 must NOT dominate");
    assert!(snapshot_dominates(states[1], states[3]), "451 * 4 == 1804 > 1800 MUST dominate");
    assert!(!snapshot_dominates(states[0], states[4]), "contained_repair must NOT eliminate clean peer");

    // Survivor set must be identical under reversed input order (permutation invariance).
    let survivors = |slice: &[(bool, u32, u32, bool)]| {
        let mut kept: Vec<_> = slice
            .iter()
            .copied()
            .filter(|&b| !slice.iter().any(|&a| a != b && snapshot_dominates(a, b)))
            .collect();
        kept.sort_unstable();
        kept
    };
    let mut rev = states;
    rev.reverse();
    assert_eq!(survivors(&states), survivors(&rev));
}

#[test]
fn condense_fuel_sweep_is_monotone_and_refuses_cleanly() {
    let language = super::tests::fixture();
    let source = b"a b";
    let mut base_input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let (mut base_machine, base_seed) =
        Machine::start(&language, None, base_input.recovery_start(0)).expect("machine");
    let full = run(
        &mut base_machine,
        &mut base_input,
        source,
        base_seed,
        Policy::TransitiveProgress,
    )
        .expect("unrestricted run")
        .expect("winning session");
    let expected_cursor = full.winner.cursor;
    let expected_done = matches!(full.winner.phase, HeadPhase::Finished { .. });

    let mut saw_refusal = false;
    let mut saw_ok = false;
    for budget in [0u64, 1, 2, 5, 10, 25, 100, 1_000, 10_000, 100_000, u64::MAX] {
        let fuel = Invocation::new(budget);
        let Some(mut input) = Input::with_ranges_and_control(&language, source, &[], Some(&fuel))
        else {
            assert!(budget < u64::MAX, "unlimited input must not fail");
            saw_refusal = true;
            continue;
        };
        let Ok((mut machine, seed)) =
            Machine::start(&language, Some(&fuel), input.recovery_start(0))
        else {
            assert!(budget < u64::MAX, "unlimited machine must not fail");
            saw_refusal = true;
            continue;
        };
        match run(
            &mut machine,
            &mut input,
            source,
            seed,
            Policy::TransitiveProgress,
        ) {
            Err(refusal) => {
                assert!(
                    budget < u64::MAX,
                    "unlimited condense must not refuse: {refusal:?}"
                );
                assert_eq!(refusal.kind, RefusalKind::Fuel);
                saw_refusal = true;
            }
            Ok(Some(result)) => {
                assert_eq!(result.winner.cursor, expected_cursor);
                assert_eq!(
                    matches!(result.winner.phase, HeadPhase::Finished { .. }),
                    expected_done
                );
                saw_ok = true;
            }
            Ok(None) => panic!("unexpected None without refusal at budget {budget}"),
        }
    }
    assert!(saw_refusal, "tiny fuel must refuse");
    assert!(saw_ok, "sufficient fuel must match unrestricted result");
}

/// N4.3 mutation-kill guard: `progress_dominates` enforces strict `> 1800` margin and
/// `snapshot_dominates` refuses to prune an uncontained victim by a contained-repair dominator.
#[test]
fn progress_dominance_margin_and_contained_repair_guard_are_exact() {
    use super::frontier::{MAX_COST_DIFFERENCE, progress_dominates, snapshot_dominates};
    assert_eq!(MAX_COST_DIFFERENCE, 1800);
    // Boundary: (600 - 500) * (17 + 1) = 1800 is NOT strictly greater; nodes=18 -> 1900 IS.
    assert!(!progress_dominates(500, 17, 600));
    assert!(progress_dominates(500, 18, 600));
    assert!(!progress_dominates(600, 100, 600));
    // Contained-repair guard: an unresumed contained normal frontier must NOT prune another
    // normal frontier, though a cheaper normal frontier still prunes an error-mode frontier.
    assert!(!snapshot_dominates((false, 500, 20, true), (false, 600, 0, false)));
    assert!(!snapshot_dominates((false, 500, 20, true), (false, 600, 0, true)));
    assert!(snapshot_dominates((false, 500, 20, false), (false, 600, 0, false)));
    assert!(snapshot_dominates((false, 500, 0, true), (true, 600, 0, false)));
}

/// N4.3 mutation-kill guard: `FLAG_EXTRA` nodes carry zero visible weight so trailing ERROR/extra
/// attachments never inflate ancestor pop pricing, and `error_leaf_symbol` keeps `ERROR` when
/// the recovery state accepts the probed visible symbol (preventing HTML `text` mis-labeling).
#[test]
fn extra_weight_is_zero_and_error_leaf_preserves_accepted_symbol() {
    let language = crate::compile_grammar_json(
        r#"{
            "name": "tag_error_leaf",
            "rules": {
                "doc": { "type": "REPEAT", "content": { "type": "CHOICE", "members": [
                    { "type": "SEQ", "members": [
                        { "type": "STRING", "value": "<" },
                        { "type": "SYMBOL", "name": "name" },
                        { "type": "STRING", "value": ">" }
                    ]},
                    { "type": "SYMBOL", "name": "text" }
                ]}},
                "name": { "type": "PATTERN", "value": "[a-z]+" },
                "text": { "type": "PATTERN", "value": "[A-Za-z]+" }
            }
        }"#,
        None,
    )
    .expect("compile");
    // `<>Hello` errors at `>`; `Hello` is accepted as `text` in state 0 so an unrecognized run
    // inside the ERROR island must NOT be rewritten to `text` when state 0 accepts `text`.
    let source = b"<>Hello";
    let mut input = Input::with_ranges_and_control(&language, source, &[], None).expect("input");
    let text_sym = super::tests::symbol_id(&language, "text");
    let start_state = language.table.start();
    assert!(
        !language.table.actions(start_state, text_sym).is_empty(),
        "start state must accept `text`"
    );
    let unit = super::facts::Unit {
        token: crate::lexer::Token {
            symbol: crate::language::ERROR,
            start: 2,
            end: 7,
        },
        extra: false,
        after: input.recovery_start(7),
        origin: language.public_states.origin(start_state),
    };
    let leaf = super::facts::error_leaf_symbol(&language, &mut input, start_state, &unit);
    assert_eq!(
        leaf,
        crate::language::ERROR,
        "error_leaf_symbol must preserve ERROR when state accepts the probed symbol"
    );

    let extra_language = crate::compile_grammar_json(
        r##"{
            "name": "extra_weight_zero",
            "extras": [
                { "type": "PATTERN", "value": "[ ]+" },
                { "type": "SYMBOL", "name": "comment" }
            ],
            "rules": {
                "doc": { "type": "SYMBOL", "name": "word" },
                "comment": { "type": "PATTERN", "value": "#[^\n]*" },
                "word": { "type": "PATTERN", "value": "[a-z]+" }
            }
        }"##,
        None,
    )
    .expect("compile extra grammar");
    let extra_source = b"#hi ok";
    let mut extra_input =
        Input::with_ranges_and_control(&extra_language, extra_source, &[], None).expect("in");
    let (mut machine, head) =
        Machine::start(&extra_language, None, extra_input.recovery_start(0)).expect("machine");
    let super::machine::RecoveryOutcome::Continue(observed) =
        machine.apply(&mut extra_input, head, super::machine::Operator::Observe).expect("observe")
    else {
        panic!("expected observe");
    };
    let super::machine::RecoveryOutcome::Continue(shifted) =
        machine.apply(&mut extra_input, observed, super::machine::Operator::Shift).expect("shift")
    else {
        panic!("expected extra shift");
    };
    let top = machine.arena.stack(shifted.stack).value;
    assert_ne!(top.flags & crate::tree::FLAG_EXTRA, 0, "comment must be shifted as extra");
    assert_eq!(top.visible_weight, 0, "FLAG_EXTRA nodes must carry zero visible weight");
}

#[test]
fn caller_eof_pre_reduce_soundness() {
    let language = crate::compile_grammar_json(
        r#"{
            "name": "abstract_nested_block",
            "extras": [{ "type": "PATTERN", "value": "[ \\n]+" }],
            "rules": {
                "doc": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "fn_def" } },
                "fn_def": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "f" },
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
                        { "type": "SYMBOL", "name": "if_stmt" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "expr" },
                                { "type": "STRING", "value": ";" }
                            ]
                        }
                    ]
                },
                "if_stmt": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "i" },
                        { "type": "SYMBOL", "name": "block" }
                    ]
                },
                "expr": {
                    "type": "CHOICE",
                    "members": [
                        { "type": "STRING", "value": "a" },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "SYMBOL", "name": "expr" },
                                { "type": "STRING", "value": "." },
                                { "type": "STRING", "value": "a" }
                            ]
                        }
                    ]
                }
            }
        }"#,
        None,
    )
    .expect("compile abstract grammar");

    // 1. Nested unclosed block ending at shift-capable `expr` (`f { i { a`): must NOT chain two missing `}`.
    let nested_tail = crate::parse::parse(&language, b"f { i { a");
    let nested_sexp = nested_tail.root().to_sexp();
    assert!(
        nested_sexp.matches("MISSING").count() < 2,
        "shift-capable pre-reduce must not chain two speculative missing closers via Caller: {nested_sexp}"
    );

    // 2. Single unclosed block (`f { a ;`): still closes cleanly via DirectEnd with one missing `}`.
    let single_block = crate::parse::parse(&language, b"f { a ;");
    let single_sexp = single_block.root().to_sexp();
    assert_eq!(
        single_sexp.matches("MISSING").count(),
        1,
        "single unclosed block must close via DirectEnd: {single_sexp}"
    );

    // 3. Zero-pre-reduce nested open blocks (`f { i {`): parses deterministically and preserves Caller path.
    let zero_pre = crate::parse::parse(&language, b"f { i {");
    assert!(zero_pre.root().has_error());
}

#[test]
fn eof_closer_exempts_competing_alternative_closer() {
    // Abstract grammar (<10 tokens):
    //   doc -> decl*
    //   decl -> 'd' atom | 'm' '{' inner '}' | inner
    //   inner -> ('{' | '{|') atom+ ('}' | '|}')
    //   atom -> 'a'
    // Nested inside an outer `{ ... }`, a competing alternative closer `|}` that reduces the
    // exact same inner group handle must not block `}` via `required_terminator`.
    let language = crate::compile_grammar_json(
        r#"{
            "name": "abstract_competing_closer",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "rules": {
                "doc": {
                    "type": "REPEAT",
                    "content": { "type": "SYMBOL", "name": "decl" }
                },
                "decl": {
                    "type": "CHOICE",
                    "members": [
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "d" },
                                { "type": "SYMBOL", "name": "atom" }
                            ]
                        },
                        {
                            "type": "SEQ",
                            "members": [
                                { "type": "STRING", "value": "m" },
                                { "type": "STRING", "value": "{" },
                                { "type": "SYMBOL", "name": "inner" },
                                { "type": "STRING", "value": "}" }
                            ]
                        },
                        { "type": "SYMBOL", "name": "inner" }
                    ]
                },
                "inner": {
                    "type": "SEQ",
                    "members": [
                        {
                            "type": "CHOICE",
                            "members": [
                                { "type": "STRING", "value": "{" },
                                { "type": "STRING", "value": "{|" }
                            ]
                        },
                        {
                            "type": "REPEAT1",
                            "content": { "type": "SYMBOL", "name": "atom" }
                        },
                        {
                            "type": "CHOICE",
                            "members": [
                                { "type": "STRING", "value": "}" },
                                { "type": "STRING", "value": "|}" }
                            ]
                        }
                    ]
                },
                "atom": { "type": "STRING", "value": "a" }
            }
        }"#,
        None,
    )
    .expect("compile competing closer grammar");

    let (tree, trace) = crate::parse::parse_with_recovery_trace(&language, b"d a m { { a a a a a a a a");
    let sexp = tree.root().to_sexp();
    assert_eq!(
        sexp.matches("MISSING").count(),
        2,
        "competing alternative closer must not block inner+outer MISSING closers: {sexp}\ntrace: {trace:?}"
    );
    assert!(
        !sexp.contains("ERROR"),
        "competing alternative closer must not trigger ERROR abort: {sexp}"
    );

    // Negative control: a visible construct requiring a mandatory terminator before `}` must not
    // silently bypass required_terminator.
    let mandatory = crate::compile_grammar_json(
        r#"{
            "name": "abstract_required_terminator",
            "extras": [{ "type": "PATTERN", "value": "[ \n]+" }],
            "rules": {
                "doc": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "m" },
                        { "type": "STRING", "value": "{" },
                        { "type": "SYMBOL", "name": "stmt" },
                        { "type": "STRING", "value": "}" }
                    ]
                },
                "stmt": {
                    "type": "SEQ",
                    "members": [
                        { "type": "STRING", "value": "k" },
                        { "type": "STRING", "value": "a" },
                        { "type": "STRING", "value": ";" }
                    ]
                }
            }
        }"#,
        None,
    )
    .expect("compile required terminator grammar");

    let req_tree = crate::parse::parse(&mandatory, b"m { k a");
    let req_sexp = req_tree.root().to_sexp();
    assert!(
        req_tree.root().has_error(),
        "required terminator grammar must recover deterministically: {req_sexp}"
    );
}

#[test]
fn recovery_run_requires_stop_continuation_byte() {
    let grammar = r#"{
        "name": "abstract_until_recovery",
        "word": "id",
        "extras": [{ "type": "PATTERN", "value": "[ \\n]+" }],
        "externals": [{ "type": "SYMBOL", "name": "_content" }],
        "rules": {
            "doc": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
            "stmt": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": "\"" },
                            { "type": "SYMBOL", "name": "id" },
                            { "type": "STRING", "value": "\"" },
                            { "type": "STRING", "value": "]" }
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": "\"\"\"" },
                            { "type": "SYMBOL", "name": "_content" },
                            { "type": "STRING", "value": "\"\"\"" }
                        ]
                    }
                ]
            },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#;
    let scanner = r#"{
        "version": 1,
        "tokens": [
            {
                "external": "_content",
                "primitive": "until",
                "stops": ["\"\"\"", "$x"],
                "recovery": true
            }
        ]
    }"#;
    let language = crate::compile_grammar_json(grammar, Some(scanner)).expect("compile until grammar");

    // Native lone `"` followed by `]` must NOT falsely match multi-byte
    // `"""` stop prefix and swallow `]` into `_content`.
    let non_stop = crate::parse::parse(&language, b"\"a\"\"]$x");
    let non_stop_dump = crate::dump::dump2(&non_stop);
    assert!(
        !non_stop_dump.contains("_content"),
        "native lone quote before non-stop byte must not be overwritten by Until run:\n{non_stop_dump}"
    );
}

#[test]
fn eof_potential_empty_end_excludes_missing_seed() {
    let grammar = r#"{
        "name": "abstract_eof_missing_empty_suffix",
        "word": "id",
        "extras": [{ "type": "PATTERN", "value": "[ \\n]+" }],
        "rules": {
            "doc": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": "(" },
                            { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "item" } },
                            { "type": "SYMBOL", "name": "_tail" },
                            { "type": "STRING", "value": ")" }
                        ]
                    },
                    { "type": "BLANK" }
                ]
            },
            "item": {
                "type": "SEQ",
                "members": [
                    { "type": "STRING", "value": "k" },
                    { "type": "SYMBOL", "name": "id" }
                ]
            },
            "_tail": {
                "type": "CHOICE",
                "members": [
                    { "type": "SYMBOL", "name": "id" },
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "SYMBOL", "name": "id" },
                            { "type": "STRING", "value": ":" }
                        ]
                    }
                ]
            },
            "id": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#;
    let language = crate::compile_grammar_json(grammar, None).expect("compile grammar");
    let source = b"( k a k b k c k d k e k f k g k h ";
    let tree = crate::parse::parse(&language, source);
    let dump = crate::dump::dump2(&tree);
    assert!(tree.root().has_error(), "unclosed doc must recover:\n{dump}");
    assert!(
        !dump.contains(&format!("\t{}\t{}", source.len(), source.len())),
        "post-MISSING empty_end must not undercut clean halted forest at EOF:\n{dump}"
    );
}

#[test]
fn owned_error_unit_follows_transparent_hidden_projection() {
    let grammar = r#"{
        "name": "abstract_owned_unit_hidden_projection",
        "word": "atom",
        "extras": [{ "type": "PATTERN", "value": "[ \\n]+" }],
        "rules": {
            "doc": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
            "stmt": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": ":" },
                            { "type": "SYMBOL", "name": "_expr" },
                            { "type": "STRING", "value": ";" }
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "STRING", "value": "let" },
                            { "type": "SYMBOL", "name": "_expr" },
                            { "type": "STRING", "value": "=" },
                            { "type": "SYMBOL", "name": "_expr" },
                            { "type": "STRING", "value": ";" }
                        ]
                    }
                ]
            },
            "_expr": {
                "type": "CHOICE",
                "members": [
                    { "type": "SYMBOL", "name": "atom" },
                    { "type": "SYMBOL", "name": "op" },
                    { "type": "SYMBOL", "name": "bin_expr" },
                    { "type": "SYMBOL", "name": "call_expr" }
                ]
            },
            "call_expr": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "op" },
                    { "type": "STRING", "value": "(" },
                    { "type": "SYMBOL", "name": "_expr" },
                    { "type": "STRING", "value": ")" }
                ]
            },
            "bin_expr": {
                "type": "PREC_LEFT",
                "value": 1,
                "content": {
                    "type": "SEQ",
                    "members": [
                        { "type": "SYMBOL", "name": "_expr" },
                        { "type": "SYMBOL", "name": "op" },
                        { "type": "SYMBOL", "name": "_expr" }
                    ]
                }
            },
            "op": { "type": "SYMBOL", "name": "_op_tok" },
            "_op_tok": { "type": "STRING", "value": "*" },
            "atom": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#;
    let language = crate::compile_grammar_json(grammar, None).expect("compile grammar");
    let source = b": a * * = b ;";
    let tree = crate::parse::parse(&language, source);
    let dump = crate::dump::dump2(&tree);
    assert!(tree.root().has_error(), "unexpected '=' must recover:\n{dump}");
    let op_count = dump.lines().filter(|l| l.contains("\top\t")).count();
    assert!(
        dump.contains("\tbin_expr\t") && op_count >= 2,
        "hidden unary leaf should project through _expr to visible op inside bin_expr before error recovery:\n{dump}"
    );
}

#[test]
fn padding_return_ignores_internal_line_break_in_scanner_grammar() {
    let grammar = r#"{
        "name": "abstract_padding_internal_linebreak",
        "word": "atom",
        "externals": [{ "type": "SYMBOL", "name": "ext_mark" }],
        "extras": [{ "type": "PATTERN", "value": "[ \t\r\n]+" }],
        "rules": {
            "doc": { "type": "REPEAT", "content": { "type": "SYMBOL", "name": "stmt" } },
            "stmt": {
                "type": "CHOICE",
                "members": [
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "SYMBOL", "name": "_expr" },
                            { "type": "SYMBOL", "name": "_nl" }
                        ]
                    },
                    {
                        "type": "SEQ",
                        "members": [
                            { "type": "SYMBOL", "name": "ext_mark" },
                            { "type": "SYMBOL", "name": "_nl" }
                        ]
                    }
                ]
            },
            "_expr": {
                "type": "CHOICE",
                "members": [
                    { "type": "SYMBOL", "name": "atom" },
                    { "type": "SYMBOL", "name": "splat" },
                    { "type": "SYMBOL", "name": "assign" }
                ]
            },
            "assign": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "splat" },
                    { "type": "STRING", "value": "=" },
                    { "type": "SYMBOL", "name": "atom" }
                ]
            },
            "splat": {
                "type": "SEQ",
                "members": [
                    { "type": "SYMBOL", "name": "atom" },
                    { "type": "STRING", "value": "..." }
                ]
            },
            "_nl": { "type": "PATTERN", "value": "\\n" },
            "atom": { "type": "PATTERN", "value": "[a-z]+" }
        }
    }"#;
    let scanner = r#"{
        "version": 1,
        "tokens": [
            { "external": "ext_mark", "primitive": "literal", "text": "@@" }
        ]
    }"#;
    let language = crate::compile_grammar_json(grammar, Some(scanner)).expect("compile grammar");
    let source = b"a = b\nc\n";
    let tree = crate::parse::parse(&language, source);
    let dump = crate::dump::dump2(&tree);
    assert!(tree.root().has_error(), "missing '...' must recover:\n{dump}");
    assert!(
        dump.contains("\t...\t"),
        "internal line-break terminator must not admit depth=0 padding return ahead of MISSING:\n{dump}"
    );
}
