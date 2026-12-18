//! Edit-attribution rows pinned against the external 0.27.1 reference harness.

use super::{edited_clone, language};
use tensor_engine::NodeRef;
use tensor_engine::dump::dump2;
use tensor_engine::parse::{parse, parse_with_old_tree};

pub(super) fn check_reused_prefix_lookahead(
    incremental: &tensor_engine::Tree<'_>,
    fresh: &tensor_engine::Tree<'_>,
) {
    let comma = |tree: &tensor_engine::Tree<'_>| {
        let node = tree.root().child(1).expect("continuation comma");
        assert_eq!(node.kind(), ",");
        (node.parse_state(), node.next_parse_state())
    };
    assert_eq!(comma(incremental), comma(fresh));
}

#[test]
fn edited_windows_follow_the_source_not_the_replacement() {
    use tensor_engine::parse::parse_with_ranges;

    let lang = language("json");
    let source = b"[1,2]";
    let open = |start| super::range(start, u32::MAX, 0, start, u32::MAX, u32::MAX);
    let selected = [super::range(0, 2, 0, 0, 0, 2), open(3)];
    let old = parse_with_ranges(&lang, source, &selected).unwrap();
    let (inserted, _) = edited_clone(&old, source, 0, 0, b" ");
    assert_eq!(
        inserted.included_ranges(),
        [super::range(1, 3, 0, 1, 0, 3), open(4)]
    );
    let (replaced, _) = edited_clone(&old, source, 1, 4, b"00");
    assert_eq!(
        replaced.included_ranges(),
        [super::range(0, 1, 0, 0, 0, 1), open(1)]
    );
    assert_eq!(old.included_ranges(), selected);
}

#[test]
fn reuse_depends_on_the_original_window_even_when_edits_move_its_start() {
    use tensor_engine::parse::{parse_with_old_tree_and_trace, parse_with_ranges};

    let lang = super::reuse_grammar();
    let source = b"aa, bb";
    let full = parse(lang, source);
    let (shifted, changed) = edited_clone(&full, source, 0, 0, b"x");
    let window = super::range(1, u32::MAX, 0, 1, u32::MAX, u32::MAX);
    assert_eq!(shifted.included_ranges(), [window]);
    let (new, trace) = parse_with_old_tree_and_trace(lang, &changed, Some(&shifted));
    assert_eq!(dump2(&new), dump2(&parse(lang, &changed)));
    assert!(!trace.reused.is_empty());

    let ranged = parse_with_ranges(lang, &changed, &[window]).unwrap();
    let (restored, original) = edited_clone(&ranged, &changed, 0, 1, b"");
    assert_eq!(restored.included_ranges(), full.included_ranges());
    let (new, trace) = parse_with_old_tree_and_trace(lang, &original, Some(&restored));
    assert_eq!(dump2(&new), dump2(&full));
    assert!(trace.reused.is_empty());
}

#[test]
fn reuse_relocates_a_scanner_checkpoint_and_rejects_changed_layout() {
    use tensor_engine::parse::parse_with_old_tree_and_trace;

    let python = language("python");
    let source =
        std::fs::read(super::root().join("corpora/kernel-python-heldout-v1/_musllinux.py"))
            .expect("pinned Python source");
    let old = parse(&python, &source);
    let (edited, changed) = edited_clone(&old, &source, 1450, 1455, b"True");
    let (fresh, baseline) = parse_with_old_tree_and_trace(&python, &changed, None);
    let (new, reused) = parse_with_old_tree_and_trace(&python, &changed, Some(&edited));
    assert!(!fresh.root().has_error());
    assert_eq!(dump2(&new), dump2(&fresh));
    assert_eq!(
        edited.changed_ranges(&new).collect::<Vec<_>>(),
        vec![super::range(1450, 1454, 51, 38, 51, 42)]
    );
    assert!(
        reused
            .reused
            .iter()
            .any(|&(start, end)| start < 1534 && end > 1495),
        "the relocated return must contribute reusable syntax"
    );
    assert!(reused.recognized_steps < baseline.recognized_steps);

    let (second_old, restored) = edited_clone(&new, &changed, 1450, 1454, b"False");
    let (second, second_reuse) =
        parse_with_old_tree_and_trace(&python, &restored, Some(&second_old));
    assert_eq!(dump2(&second), dump2(&old));
    assert!(
        second_reuse
            .reused
            .iter()
            .any(|&(start, end)| start < 1535 && end > 1496),
        "reuse must publish the scanner proof needed by the next edit"
    );

    let source = b"if True:\n    if True:\n        value = (1 + 2)\n    return_value = value\n";
    let old = parse(&python, source);
    let reparsed = super::reparse_checked(&python, &old, source, 22, 22, b"      if True:\n");
    assert!(!reparsed.fresh.root().has_error());
    assert_eq!(
        reparsed.edited.changed_ranges(&reparsed.new).collect::<Vec<_>>(),
        vec![super::range(28, 60, 2, 6, 3, 23)]
    );
    assert!(
        reparsed
            .trace
            .reused
            .iter()
            .all(|&(start, end)| end <= 53 || start >= 60),
        "the unchanged expression has a different indentation stack"
    );
}

#[test]
fn reuse_checks_the_live_indent_before_restoring_a_scanner_checkpoint() {
    use super::compile_grammar_json;

    let grammar = r#"{
        "name": "indent_reuse",
        "rules": {
            "document": {"type":"SEQ","members":[
                {"type":"STRING","value":"@"}, {"type":"SYMBOL","name":"block"},
                {"type":"REPEAT","content":{"type":"SYMBOL","name":"outside"}},
                {"type":"STRING","value":"!"}
            ]},
            "block": {"type":"SEQ","members":[
                {"type":"SYMBOL","name":"_indent"}, {"type":"SYMBOL","name":"header"},
                {"type":"SYMBOL","name":"value"},
                {"type":"REPEAT","content":{"type":"SYMBOL","name":"inside"}},
                {"type":"SYMBOL","name":"_dedent"}
            ]},
            "header": {"type":"PATTERN","value":"[xy]"},
            "value": {"type":"SEQ","members":[
                {"type":"STRING","value":"["}, {"type":"STRING","value":"v"},
                {"type":"STRING","value":"]"}
            ]},
            "inside": {"type":"SEQ","members":[
                {"type":"STRING","value":"z"}, {"type":"STRING","value":";"}
            ]},
            "outside": {"type":"SEQ","members":[
                {"type":"STRING","value":"z"}, {"type":"STRING","value":";"}
            ]}
        },
        "externals":[{"type":"SYMBOL","name":"_indent"},{"type":"SYMBOL","name":"_dedent"}],
        "extras":[{"type":"PATTERN","value":"\\s"}]
    }"#;
    let scanner = r#"{"version":1,"tokens":[
        {"external":"_indent","primitive":"layout","action":"indent"},
        {"external":"_dedent","primitive":"layout","action":"dedent"}
    ]}"#;
    let language = compile_grammar_json(grammar, Some(scanner)).expect("layout grammar");
    let source = b"@\n    x\n    [v]\n  z;\n!\n";
    let old = tensor_engine::parse::parse_with_ranges(
        &language,
        source,
        &[super::range(0, u32::MAX, 0, 0, u32::MAX, u32::MAX)],
    )
    .unwrap();
    assert_eq!(
        old.root().to_sexp(),
        "(document (block (header) (value)) (outside))"
    );

    let first = super::reparse_checked(&language, &old, source, 6, 7, b"y");
    assert!(
        first.trace.reused.contains(&(12, 15)),
        "the entire value is reusable"
    );

    // The value is still lexically identical. The later statement now
    // belongs inside the block because the live indent is two, not four.
    let second = super::reparse_checked(&language, &old, source, 2, 7, b"  y");
    assert_eq!(
        second.fresh.root().to_sexp(),
        "(document (block (header) (value) (inside)))"
    );
    assert!(
        second
            .trace
            .reused
            .iter()
            .all(|&(start, end)| end <= 10 || start >= 13),
        "the value's scanner checkpoint belongs to a different block"
    );
}

#[test]
fn reuse_planning_polls_before_recognition_and_preserves_the_old_tree() {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tensor_engine::control::{Phase, RefusalKind};
    use tensor_engine::parse::Parser;

    let language = super::reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let (edited, changed) = edited_clone(&old, source, 4, 6, b"cc");
    let frozen = dump2(&edited);
    let flag = Arc::new(AtomicUsize::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));
    let (cancel, observed) = (Arc::clone(&flag), Arc::clone(&events));
    let mut parser = Parser::new(language);
    parser.set_cancellation_flag(Some(Arc::clone(&flag)));
    parser.set_logger(Some(Arc::new(move |progress| {
        observed.lock().unwrap().push(progress.phase);
        if progress.phase == Phase::Reconcile {
            cancel.store(1, Ordering::Relaxed);
        }
    })));
    let refusal = parser.parse(&changed, Some(&edited)).err().unwrap();
    assert_eq!(
        (refusal.kind, refusal.phase),
        (RefusalKind::Cancelled, Phase::Reconcile)
    );
    assert!(!events.lock().unwrap().contains(&Phase::Recognize));
    assert_eq!(dump2(&edited), frozen);

    flag.store(0, Ordering::Relaxed);
    parser.set_logger(None);
    let (tree, trace) = parser.parse_with_trace(&changed, Some(&edited)).unwrap();
    assert!(!trace.reused.is_empty());
    assert_eq!(dump2(&tree), dump2(&parse(language, &changed)));
}

pub(super) fn check_offset_descendants(root: NodeRef<'_, '_>, expected: NodeRef<'_, '_>) {
    let shifted = root.with_offset(20, (3, 10));
    let byte = shifted.start_byte();
    let point = shifted.start_point();
    assert_eq!(
        shifted.descendant_for_byte_range(byte, byte).unwrap().id(),
        expected.id()
    );
    assert_eq!(
        shifted
            .named_descendant_for_point_range(point, point)
            .unwrap()
            .id(),
        expected.id()
    );
}

#[test]
fn edited_clone_compared_with_original_does_not_resynchronize_inside_a_shifted_token() {
    let rust = language("rust");
    let source = b"fn ab(x: i32) -> i32 { let y = x + 1; y }\n";
    let original = parse(&rust, source);
    let (edited, _) = edited_clone(&original, source, 0, 2, b"foo");
    let ranges: Vec<_> = edited.changed_ranges(&original).collect();
    assert_eq!(ranges.len(), 1);
    assert_eq!((ranges[0].start_byte, ranges[0].end_byte), (2, 43));
    assert_eq!(
        (ranges[0].start_point, ranges[0].end_point),
        ((0, 2), (1, 0))
    );
}

#[test]
fn collapsed_last_child_does_not_escape_a_hidden_parent_at_its_end() {
    let js = language("javascript");
    let src = b"let x = 1;";
    let window = super::range(0, 10, 4, 0, 4, 10);
    for (original, row) in [
        (parse(&js, src), 0),
        (super::parse_with_ranges(&js, src, &[window]).unwrap(), 4),
    ] {
        for (at, expected) in [(6, "="), (8, "variable_declarator")] {
            let mut edited = original.clone();
            edited.edit(&super::InputEdit {
                start_byte: at,
                old_end_byte: at + 1,
                new_end_byte: at,
                start_position: (row, at),
                old_end_position: (row, at + 1),
                new_end_position: (row, at),
            });
            let declaration = edited.root().child(0).unwrap().child(1).unwrap();
            let pos = (row, at);
            assert_eq!(
                declaration
                    .descendant_for_byte_range(at, at)
                    .unwrap()
                    .kind(),
                expected
            );
            assert_eq!(
                declaration
                    .descendant_for_point_range(pos, pos)
                    .unwrap()
                    .kind(),
                expected
            );
            assert_eq!(
                declaration
                    .named_descendant_for_point_range(pos, pos)
                    .unwrap()
                    .kind(),
                "variable_declarator"
            );
        }
    }
}

#[test]
fn edit_leading_insertion_follows_raw_padding_and_spine() {
    // Reference: ta-query-observer (tree-sitter 0.27.1), `--tree-edit`.
    // Mutants: derive the padding start from the previous *visible* sibling
    // (raw column dropped) -> "x <- 1;y <- 2" marks the second statement; use
    // the first *public* child instead of the spine bit -> "x <- 1\ny <- 2"
    // marks the first statement at byte 0; drop the `start > padding` term ->
    // the lua contrast stops marking a statement that starts a token.
    let r = language("r");
    let source = b"x <- 1\ny <- 2\n";
    let old = parse(&r, source);
    assert!(!old.root().has_error(), "{}", old.root().to_sexp());
    // A zero-width `_start` sibling precedes the first hidden statement
    // wrapper, so byte 0 is padding in front of the statement, not its start.
    let (edited, _) = edited_clone(&old, source, 0, 0, b"z");
    let root = edited.root();
    assert!(root.has_changes());
    for index in [0, 1] {
        let statement = root.child(index).expect("top-level statement");
        assert_eq!(statement.kind(), "binary_operator");
        assert!(
            !statement.has_changes(),
            "statement {index} owns no padding at byte 0"
        );
        assert!(!statement.child(0).expect("lhs").has_changes());
    }
    // The `;` separator occupies its byte, so the statement after it starts
    // exactly at the end of the preceding raw sibling.
    let separated = b"x <- 1;y <- 2\n";
    let old = parse(&r, separated);
    assert!(!old.root().has_error(), "{}", old.root().to_sexp());
    let (edited, _) = edited_clone(&old, separated, 7, 7, b"z");
    let root = edited.root();
    assert!(root.has_changes());
    for index in [0, 1] {
        let statement = root.child(index).expect("top-level statement");
        assert!(
            !statement.has_changes(),
            "separator-padded statement {index} stays unchanged"
        );
        assert!(!statement.child(0).expect("lhs").has_changes());
    }
    // Contrast: lua has no separator token, so its newline is padding in front
    // of the next statement and the insertion at that statement's start marks
    // the statement and its first token.
    let lua = language("lua");
    let source = b"local a = 1\nlocal b = 2\n";
    let old = parse(&lua, source);
    assert!(!old.root().has_error(), "{}", old.root().to_sexp());
    let (edited, _) = edited_clone(&old, source, 12, 12, b"z");
    let root = edited.root();
    assert!(root.has_changes());
    let first = root.child(0).expect("first declaration");
    let second = root.child(1).expect("second declaration");
    assert_eq!(second.kind(), "variable_declaration");
    assert!(!first.has_changes());
    assert!(second.has_changes(), "the edit lands on its first token");
    assert!(second.child(0).expect("local").has_changes());

    // A new token that starts before the shifted old token is not a
    // resynchronization: the statement that contains it stays changed through
    // its end. A changed predecessor that ends at the old start already owns
    // the inserted bytes, so json `insert-start` stays `1..2`. An edited spine
    // that owns a leading insertion does not: the suffix stays synchronized.
    let cases = [
        (
            b"x <- 1\ny <- 2\n" as &[u8],
            7,
            7,
            "z",
            "7\t14\t1\t0\t1\t7\n",
        ),
        (b"x <- 1\n\ny <- 2\n", 8, 8, "z", "8\t15\t2\t0\t2\t7\n"),
        (b"x <- 1 \ny <- 2\n", 8, 8, "z", "8\t15\t1\t0\t1\t7\n"),
        (b"x <- 1;y <- 2\n", 7, 7, "z", "7\t14\t0\t7\t0\t14\n"),
        (b"x <- 1\ny <- 2\n", 6, 7, "", ""),
    ];
    for (source, start, end, replacement, ranges) in cases {
        let (edited, changed, new) = edit_and_reparse(&r, source, start, end, replacement.as_bytes());
        let second = edited.root().child(1).expect("second statement");
        if replacement.is_empty() {
            assert!(edited.root().child(0).expect("first").has_changes());
            assert!(!second.has_changes());
        } else if source.contains(&b';') {
            assert!(!edited.root().child(0).expect("first").has_changes());
            assert!(!second.has_changes());
        } else {
            assert!(
                !second.has_changes(),
                "newline padding is not the statement"
            );
        }
        assert_eq!(dump2(&new), dump2(&parse(&r, &changed)));
        assert_eq!(format_changed_ranges(&edited, &new), ranges);
    }
    let lua_source = b"local a = 1\nlocal b = 2\n";
    let (edited, changed, new) = edit_and_reparse(&lua, lua_source, 12, 12, b"z");
    assert_eq!(dump2(&new), dump2(&parse(&lua, &changed)));
    assert_eq!(format_changed_ranges(&edited, &new), "12\t24\t1\t0\t1\t12\n");

    // Insert `z` at byte 0. The edited spine owns it, so the range is `0..1`
    // and the second statement stays unchanged. Mutant: treat that spine's
    // earlier start as a swallowed foreign token and the range runs to EOF.
    for (name, source) in [
        ("python", &b"x = 1\ny = 2\n"[..]),
        ("toml", &b"x = 1\nb = \"c\"\n"[..]),
    ] {
        let lang = language(name);
        let (edited, changed, new) = edit_and_reparse(&lang, source, 0, 0, b"z");
        assert_eq!(dump2(&new), dump2(&parse(&lang, &changed)), "{name}");
        assert!(edited.root().has_changes(), "{name}");
        assert!(
            !edited.root().child(1).expect("suffix").has_changes(),
            "{name}"
        );
        assert_eq!(format_changed_ranges(&edited, &new), "0\t1\t0\t0\t0\t1\n", "{name}");
    }
}

fn edit_and_reparse<'l>(
    language: &'l tensor_engine::Language,
    source: &[u8],
    start: u32,
    end: u32,
    replacement: &[u8],
) -> (tensor_engine::Tree<'l>, Vec<u8>, tensor_engine::Tree<'l>) {
    let (edited, changed) = edited_clone(&parse(language, source), source, start, end, replacement);
    let new = parse_with_old_tree(language, &changed, Some(&edited));
    (edited, changed, new)
}

pub(super) fn format_changed_ranges(
    old: &tensor_engine::Tree<'_>,
    new: &tensor_engine::Tree<'_>,
) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for r in old.changed_ranges(new) {
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}\t{}\t{}",
            r.start_byte,
            r.end_byte,
            r.start_point.0,
            r.start_point.1,
            r.end_point.0,
            r.end_point.1
        );
    }
    out
}

#[test]
fn excluded_line_edit_keeps_node_and_window_together() {
    use tensor_engine::parse::parse_with_ranges;
    let lang = language("json");
    let src = b"\n 1";
    let old = parse_with_ranges(&lang, src, &[super::range(2, 3, 0, 4, 0, 5)]).unwrap();
    let (moved, text) = edited_clone(&old, src, 0, 2, b"");
    let fresh = parse_with_ranges(&lang, &text, moved.included_ranges()).unwrap();
    assert_eq!(moved.included_ranges(), [super::range(0, 1, 0, 3, 0, 4)]);
    assert_eq!(moved.root().named_child(0).unwrap().range(),
               fresh.root().named_child(0).unwrap().range());
}
