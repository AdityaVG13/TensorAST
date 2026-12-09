//! Custom decoders preserve byte coordinates and traversal permissions.
use std::ops::{ControlFlow, Range};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tensor_syntax::{
    Decode, Language, ParseOptions, ParseState, Parser, Point, Query, QueryCursor,
    StreamingIterator,
};

use super::parser_for;

pub(super) struct Latin1;

impl Decode for Latin1 {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        bytes.first().map_or((-1, 0), |&byte| (i32::from(byte), 1))
    }
}

struct Pairs;
impl Decode for Pairs {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        if bytes.len() >= 2 {
            (i32::from(bytes[0]), 2)
        } else {
            (-1, 0)
        }
    }
}
struct InvalidByte;
impl Decode for InvalidByte {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        bytes.first().map_or((-1, 0), |&byte| {
            (
                match byte {
                    0xfe => -1,
                    0xfd => 0xfffd,
                    _ => i32::from(byte),
                },
                1,
            )
        })
    }
}

fn check_decoded_source<D: Decode>(
    source: &[u8],
    canonical: &str,
    chunks: &[usize],
    line_starts: &[usize],
    expected_name: &(&str, Range<usize>),
    expected_number: &(Range<usize>, Point, usize),
) {
    let flag = Arc::new(AtomicUsize::new(0));
    let mut parser = Parser::new();
    parser.set_language(&Language::RUST).unwrap();
    parser.set_cancellation_flag(Some(Arc::clone(&flag)));
    for &chunk in chunks {
        let mut reads = Vec::new();
        let mut read = |offset: usize, point: Point| {
            let row = line_starts.partition_point(|&start| start <= offset) - 1;
            assert_eq!(point, Point::new(row, offset - line_starts[row]));
            reads.push(offset);
            &source[offset..offset.saturating_add(chunk).min(source.len())]
        };
        let mut progress = |state: &ParseState| {
            assert!(state.current_byte_offset() <= source.len());
            ControlFlow::Continue(())
        };
        let tree = parser
            .parse_custom_encoding::<D, _, _>(
                &mut read,
                None,
                Some(ParseOptions::new().progress_callback(&mut progress)),
            )
            .unwrap();
        assert!(!tree.has_error());
        assert_eq!(tree.source(), canonical);
        assert_eq!(tree.root_node().byte_range(), 0..source.len());
        assert_eq!(tree.root_node().end_position(), Point::new(3, 0));
        assert_eq!(reads.first(), Some(&0));
        assert_eq!(reads.last(), Some(&source.len()));
        let item = tree.root_node().named_child(0).unwrap();
        assert_eq!(
            item.child_by_field_name("name").unwrap().byte_range(),
            expected_name.1
        );
        let number = tree.nodes_of_kind("integer_literal")[0];
        assert_eq!(number.byte_range(), expected_number.0);
        assert_eq!(number.start_position(), expected_number.1);
        let query = Query::new(
            &tree.language(),
            &format!("((identifier) @id (#eq? @id {:?}))", expected_name.0),
        )
        .unwrap();
        assert_eq!(
            QueryCursor::new()
                .matches(&query, tree.root_node(), tree.source())
                .count(),
            1
        );
        let number_query =
            Query::new(&tree.language(), "((integer_literal) @n (#eq? @n \"7\"))").unwrap();
        let mut cursor = QueryCursor::new();
        assert_eq!(
            cursor
                .matches(&number_query, tree.root_node(), tree.source())
                .count(),
            1
        );
        assert_eq!(
            cursor
                .matches(&number_query, tree.root_node(), source)
                .count(),
            expected_number.2
        );
        assert_cancelled_decoder::<D>(&mut parser, source, chunk, &tree, &flag);
    }
}

fn assert_cancelled_decoder<D: Decode>(
    parser: &mut Parser,
    source: &[u8],
    chunk: usize,
    tree: &tensor_syntax::Tree,
    flag: &AtomicUsize,
) {
    let before = tree.root_node().to_sexp();
    let mut cancel_at_eof = |offset: usize, _: Point| {
        if offset == source.len() {
            flag.store(1, Ordering::Relaxed);
        }
        &source[offset..offset.saturating_add(chunk).min(source.len())]
    };
    assert!(parser
        .parse_custom_encoding::<D, _, _>(&mut cancel_at_eof, Some(tree), None)
        .is_none());
    assert_eq!(tree.root_node().to_sexp(), before);
    let mut forbidden_host = |_: usize, _: Point| -> &[u8] {
        panic!("already-cancelled custom input must not call the host")
    };
    assert!(parser
        .parse_custom_encoding::<D, _, _>(&mut forbidden_host, Some(tree), None)
        .is_none());
    flag.store(0, Ordering::Relaxed);
}

#[test]
fn latin1_decoding_retains_original_coordinates_and_permission() {
    check_decoded_source::<Latin1>(
        b"fn caf\xe9() {\n  7;\n}\n",
        "fn café() {\n  7;\n}\n",
        &[1, 7, usize::MAX],
        &[0, 12, 17, 19],
        &("café", 3..7),
        &(14..15, Point::new(1, 2), 1),
    );
}

#[test]
fn multibyte_decoding_retains_original_coordinates_and_permission() {
    let paired: Vec<_> = b"fn ab() {\n  7;\n}\n"
        .iter()
        .flat_map(|&byte| [byte, 0x99])
        .collect();
    check_decoded_source::<Pairs>(
        &paired,
        "fn ab() {\n  7;\n}\n",
        &[2, 3, 4, usize::MAX],
        &[0, 20, 30, 34],
        &("ab", 6..10),
        &(24..26, Point::new(1, 4), 0),
    );
}

#[test]
fn undecodable_bytes_can_remain_inside_string_content() {
    let mut parser = parser_for(&Language::RUST);
    for (source, content) in [
        (&b"fn ab() { \"hi\xfe!\"; }\n"[..], 11..15),
        (&b"fn ab() { r\"hi\xfe!\"; }\n"[..], 12..16),
    ] {
        for chunk in [1, usize::MAX] {
            let mut read = |offset: usize, _: Point| {
                &source[offset..offset.saturating_add(chunk).min(source.len())]
            };
            let tree = parser
                .parse_custom_encoding::<InvalidByte, _, _>(&mut read, None, None)
                .expect("an undecodable scalar is input data, not invocation refusal");
            assert!(!tree.has_error());
            assert_eq!(tree.root_node().byte_range(), 0..source.len());
            assert_eq!(tree.root_node().end_position(), Point::new(1, 0));
            assert_eq!(
                tree.nodes_of_kind("string_content")[0].byte_range(),
                content
            );
        }
    }
}

#[test]
fn undecodable_and_replacement_atoms_remain_distinct_error_nodes() {
    let mut parser = parser_for(&Language::RUST);
    for (byte, expected) in [
        (0xfe, "(source_file (ERROR (UNEXPECTED INVALID)))"),
        (0xfd, "(source_file (ERROR (UNEXPECTED 65533)))"),
    ] {
        let source = [byte; 34];
        let mut read = |offset: usize, _: Point| &source[offset..];
        let tree = parser
            .parse_custom_encoding::<InvalidByte, _, _>(&mut read, None, None)
            .expect("invalid input still publishes a complete error tree");
        assert_eq!(tree.source(), "�".repeat(34));
        let root = tree.root_node();
        assert_eq!(root.to_sexp(), expected);
        assert_eq!(root.byte_range(), 0..34);
        assert_eq!(root.end_position(), Point::new(0, 34));
        assert!(root.has_error());
        assert!(!root.is_error());
        let error = root.named_child(0).unwrap();
        assert!(error.is_error() && error.is_extra() && error.has_error());
        let unexpected = error.named_child(0).unwrap();
        assert_eq!(unexpected.byte_range(), 0..34);
        assert!(unexpected.is_error() && unexpected.is_named());
        assert!(!unexpected.has_error());
        assert!(!unexpected.is_extra());
    }
}
