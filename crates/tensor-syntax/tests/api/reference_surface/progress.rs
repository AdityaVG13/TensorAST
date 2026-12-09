//! Parser and query progress callbacks at pinned recognition and recovery boundaries.
use std::ops::ControlFlow;
use tensor_syntax::{
    Language, ParseOptions, ParseState, Parser, Point, Query, QueryCursor, StreamingIterator, Tree,
};

use crate::parser_for;

fn parse_progress(
    parser: &mut Parser,
    bytes: &[u8],
    cancel: bool,
) -> (Option<tensor_syntax::Tree>, Vec<(usize, bool)>) {
    let mut calls = Vec::new();
    let mut progress = |state: &ParseState| {
        calls.push((state.current_byte_offset(), state.has_error()));
        if cancel {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let mut read = |offset: usize, _: Point| &bytes[offset..];
    let tree = parser.parse_with_options(
        &mut read,
        None,
        Some(ParseOptions::new().progress_callback(&mut progress)),
    );
    (tree, calls)
}

fn assert_progress_contract(
    parser: &mut Parser,
    bytes: &[u8],
    expected_root_kind: Option<&str>,
    expect_is_error: Option<bool>,
) -> (tensor_syntax::Tree, Vec<(usize, bool)>) {
    let (tree, calls) = parse_progress(parser, bytes, false);
    let tree = tree.expect("un-cancelled parse must publish a tree");
    let root = tree.root_node();
    assert!(root.has_error());
    assert_eq!(root.byte_range(), 0..bytes.len());
    if let Some(kind) = expected_root_kind {
        assert_eq!(root.kind(), kind);
    }
    if let Some(is_error) = expect_is_error {
        assert_eq!(root.is_error(), is_error);
    }
    let fresh = parser.parse(bytes, None).expect("fresh parse must succeed");
    assert_eq!(root.to_sexp(), fresh.root_node().to_sexp());
    assert!(!calls.is_empty(), "expected at least one progress callback");
    assert!(
        calls.iter().all(|&(byte, _)| byte <= bytes.len()),
        "progress byte offset out of range: {calls:?} (len={})",
        bytes.len()
    );
    assert!(
        calls.windows(2).all(|w| w[0].0 <= w[1].0),
        "progress byte offsets must be monotonic: {calls:?}"
    );
    parser.reset();
    let (canceled, cancel_calls) = parse_progress(parser, bytes, true);
    assert!(canceled.is_none());
    assert_eq!(cancel_calls, [calls[0]]);
    parser.reset();
    (tree, calls)
}

#[test]
fn check_progress_and_refusal() {
    let mut parser = parser_for(&Language::JSON);
    let short = b"[7]";
    let source = format!("[{}]", ["7"; 200].join(","));
    let padded = format!("[7]{}", " ".repeat(source.len() - short.len()));
    let old = parser.parse(short, None).unwrap();
    for bytes in [short.as_slice(), padded.as_bytes()] {
        let (tree, calls) = parse_progress(&mut parser, bytes, true);
        assert!(calls.is_empty(), "no notification is due: {calls:?}");
        assert!(!tree.unwrap().has_error());
    }
    // Pinned JSON reference, same bytes: the first two recognition notifications.
    let (canceled, calls) = parse_progress(&mut parser, source.as_bytes(), true);
    assert!(canceled.is_none());
    assert_eq!(calls, [(42, false)]);
    let (continued, calls) = parse_progress(&mut parser, source.as_bytes(), false);
    assert_eq!(calls[..2], [(42, false), (82, false)]);
    let fresh = parser.parse(&source, None).unwrap();
    assert_eq!(
        continued.unwrap().root_node().to_sexp(),
        fresh.root_node().to_sexp()
    );
    assert_eq!(old.root_node().end_byte(), short.len());
    check_utf16_progress(&mut parser, &source, calls[0].0);
    let mut recovering = parser_for(&Language::RUST);
    check_recovery_progress(&mut recovering);
    check_query_progress(&fresh, &source, &mut recovering);
}

fn check_utf16_progress(parser: &mut Parser, source: &str, first_byte: usize) {
    for little_endian in [true, false] {
        let units = source
            .encode_utf16()
            .map(|unit| {
                if little_endian {
                    unit.to_le()
                } else {
                    unit.to_be()
                }
            })
            .collect::<Vec<_>>();
        let mut read = |offset: usize, _: Point| &units[offset / size_of::<u16>()..];
        let mut offsets = Vec::new();
        let mut abort = |state: &ParseState| {
            offsets.push(state.current_byte_offset());
            ControlFlow::Break(())
        };
        let options = Some(ParseOptions::new().progress_callback(&mut abort));
        let canceled = if little_endian {
            parser.parse_utf16_le_with_options(&mut read, None, options)
        } else {
            parser.parse_utf16_be_with_options(&mut read, None, options)
        };
        assert!(canceled.is_none());
        assert_eq!(offsets, [first_byte * size_of::<u16>()]);
    }
}

fn check_recovery_progress(recovering: &mut Parser) {
    let damaged = [
        b"/* p */\n".repeat(22),
        b"fn a() { let b = ".to_vec(),
        b"\xff x; ".repeat(40),
        b" }".to_vec(),
    ]
    .concat();
    let (canceled, calls) = parse_progress(recovering, &damaged, true);
    assert!(canceled.is_none());
    assert_eq!(calls, [(194, true)]);
    recovering.reset();

    let damaged = format!("fn a() {{ {} }}", "let = ; ".repeat(25));
    assert_progress_contract(recovering, damaged.as_bytes(), None, None);

    // A balancing pass checks once even if its rotation batch crosses the boundary.
    for (functions, line_comments, block_comments, expected_calls) in
        [(258, 34, 0, 48), (261, 18, 2, 47)]
    {
        let source = format!(
            "{}{}{}",
            "// p\n".repeat(line_comments),
            "/* p */\n".repeat(block_comments),
            "fn a() {}\n".repeat(functions),
        );
        let (tree, calls) = parse_progress(recovering, source.as_bytes(), false);
        assert!(!tree.unwrap().has_error());
        assert_eq!(calls.len(), expected_calls);
    }
}

fn check_query_progress(fresh: &Tree, source: &str, recovering: &mut Parser) {
    let query = Query::new(&Language::JSON, "(number) @n").unwrap();
    let mut cursor = QueryCursor::new();
    let mut positions = Vec::new();
    let mut abort = |state: &tensor_syntax::QueryCursorState| {
        positions.push(state.current_byte_offset());
        ControlFlow::Break(())
    };
    let mut matches = cursor.matches_with_options(
        &query,
        fresh.root_node(),
        source.as_bytes(),
        tensor_syntax::QueryCursorOptions::new().progress_callback(&mut abort),
    );
    // Earlier streamed rows remain delivered. This pull publishes no partial row.
    assert_eq!(matches.by_ref().count(), 142);
    assert!(matches.next().is_none());
    drop(matches);
    assert_eq!(positions, [284]);
    assert_eq!(
        cursor
            .matches(&query, fresh.root_node(), source.as_bytes())
            .count(),
        200
    );

    let damaged = format!("fn a() {{ {} }}", "let = ; ".repeat(150));
    let tree = recovering.parse(&damaged, None).unwrap();
    let query = Query::new(&Language::RUST, "(identifier) @id").unwrap();
    let mut positions = Vec::new();
    let mut observe = |state: &tensor_syntax::QueryCursorState| {
        positions.push(state.current_byte_offset());
        ControlFlow::Continue(())
    };
    assert_eq!(
        cursor
            .matches_with_options(
                &query,
                tree.root_node(),
                damaged.as_bytes(),
                tensor_syntax::QueryCursorOptions::new().progress_callback(&mut observe),
            )
            .count(),
        1
    );
    assert_eq!(positions, [567, 1143]);

    let fatal = "? = !  ; : ".repeat(120);
    let (tree, _) = assert_progress_contract(recovering, fatal.as_bytes(), None, None);
    let mut positions = Vec::new();
    let mut observe = |state: &tensor_syntax::QueryCursorState| {
        positions.push(state.current_byte_offset());
        ControlFlow::Continue(())
    };
    assert_eq!(
        cursor
            .matches_with_options(
                &query,
                tree.root_node(),
                fatal.as_bytes(),
                tensor_syntax::QueryCursorOptions::new().progress_callback(&mut observe),
            )
            .count(),
        1
    );
    assert_eq!(positions, [574, 1153]);
}

#[test]
fn progress_follows_distinct_returns_of_a_merged_recovery_head() {
    let mut parser = parser_for(&Language::RUST);
    let short = "? = ! ; : ".repeat(6);
    let tree = parser.parse(&short, None).unwrap();
    let root = tree.root_node();
    assert_eq!(root.kind(), "source_file");
    assert_eq!(root.byte_range(), 0..short.len());
    assert!(root.has_error());
    for repeats in [40, 80, 120] {
        let source = "? = ! ; : ".repeat(repeats);
        assert_progress_contract(&mut parser, source.as_bytes(), None, None);
    }
}

#[test]
fn progress_uses_actual_returns_through_mixed_and_nested_recovery() {
    let mut parser = parser_for(&Language::RUST);
    let alternating = "? = ! ; : ? = !  ; : ";
    for (source, root_kind) in [
        (": ".repeat(40), "source_file"),
        (alternating.repeat(3), "source_file"),
        (alternating.repeat(5), "source_file"),
    ] {
        let tree = parser.parse(&source, None).unwrap();
        let root = tree.root_node();
        assert_eq!(root.kind(), root_kind);
        assert_eq!(root.byte_range(), 0..source.len());
        assert!(root.has_error());
    }
    for (source, root_kind) in [
        (": ".repeat(100), None),
        (alternating.repeat(22), Some("ERROR")),
        ("fn f() { ? = ! ; : }\n".repeat(12), Some("source_file")),
        (
            "fn f() { ? = ! ; : ? = !  ; : }\n".repeat(10),
            Some("source_file"),
        ),
    ] {
        assert_progress_contract(&mut parser, source.as_bytes(), root_kind, None);
    }
}

#[test]
fn progress_tracks_deep_shrinking_missing_reductions() {
    let mut parser = parser_for(&Language::RUST);
    let source = "? = !  ; : ".repeat(48);
    let (_, calls) = assert_progress_contract(&mut parser, source.as_bytes(), None, Some(true));
    assert!(calls.len() >= 4);
}

#[test]
fn nullable_document_accepts_a_retained_error_region() {
    let mut parser = parser_for(&Language::RUST);
    for repeats in [1, 5, 6, 7, 8, 12] {
        let fatal = "? = !  ; : ".repeat(repeats);
        let tree = parser.parse(&fatal, None).unwrap();
        let root = tree.root_node();
        assert_eq!(root.kind(), "source_file", "{repeats} groups");
        assert!(root.child(0).unwrap().is_error());
        assert_eq!(root.byte_range(), 0..fatal.len());
    }
}

#[test]
fn progress_can_refuse_unfinished_string_finalization() {
    let mut parser = parser_for(&Language::RUST);
    let short = [b"fn a() { let b = \"".as_slice(), &b"\xff x".repeat(15)].concat();
    assert!(parser.parse(&short, None).unwrap().root_node().is_error());
    let unfinished = [b"fn a() { let b = \"".as_slice(), &b"\xff x".repeat(60)].concat();
    assert_progress_contract(&mut parser, &unfinished, None, Some(true));
}

#[test]
fn unfinished_string_relexes_its_tail_instead_of_committing_content() {
    let mut parser = parser_for(&Language::RUST);
    let damaged = b"fn a(){ let x = \"a\xffb";
    let tree = parser.parse(damaged, None).unwrap();
    let error = tree.root_node().child(0).unwrap();
    assert!(error.is_error());
    let tail: Vec<_> = (error.child_count() - 3..error.child_count())
        .map(|index| {
            let node = error.child(index).unwrap();
            (node.kind(), node.byte_range())
        })
        .collect();
    assert_eq!(
        tail,
        [
            ("identifier", 17..18),
            ("ERROR", 18..19),
            ("identifier", 19..20)
        ]
    );

    let query = Query::new(&Language::RUST, "(identifier) @id").unwrap();
    let mut cursor = QueryCursor::new();
    for atom in *b"\xff\0" {
        let prefix = b"fn a() { let b = \"";
        let one = [prefix.as_slice(), &[atom, b' ', b'x']].concat();
        assert!(parser.parse(&one, None).unwrap().root_node().is_error());
        let source = [prefix.as_slice(), &[atom, b' ', b'x'].repeat(500)].concat();
        let tree = parser.parse(&source, None).unwrap();
        let root = tree.root_node();
        assert!(root.is_error());
        assert_eq!(root.byte_range(), 0..source.len());
        let mut callbacks = Vec::new();
        let mut observe = |state: &tensor_syntax::QueryCursorState| {
            callbacks.push(state.current_byte_offset());
            std::ops::ControlFlow::Continue(())
        };
        assert_eq!(
            cursor
                .matches_with_options(
                    &query,
                    root,
                    source.as_slice(),
                    tensor_syntax::QueryCursorOptions::new().progress_callback(&mut observe),
                )
                .count(),
            502,
        );
        assert_eq!(callbacks, [504, 1002, 1505]);
    }

    let closed = b"fn a(){ let x = \"a\xffb\"; }";
    let tree = parser.parse(closed, None).unwrap();
    assert!(!tree.has_error());
    let content = tree.root_node().descendant_for_byte_range(17, 20).unwrap();
    assert_eq!(
        (content.kind(), content.byte_range()),
        ("string_content", 17..20)
    );
}
