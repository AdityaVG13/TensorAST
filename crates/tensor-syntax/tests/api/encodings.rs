//! UTF-8 and UTF-16 parsing, original coordinates, and reparse.
use tensor_syntax::{
    InputEdit, Language, Parser, Point, Query, QueryCursor, StreamingIterator, Tree,
};

use super::parser_for;

#[derive(Clone, Copy)]
enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    fn encode(self, source: &str) -> Vec<u16> {
        source
            .encode_utf16()
            .map(|unit| match self {
                Self::Little => unit.to_le(),
                Self::Big => unit.to_be(),
            })
            .collect()
    }

    fn parse(self, parser: &mut Parser, units: &[u16], old: &Tree) -> Tree {
        match self {
            Self::Little => parser.parse_utf16_le(units, Some(old)),
            Self::Big => parser.parse_utf16_be(units, Some(old)),
        }
        .expect("UTF-16 parse")
    }

    fn parse_chunks(self, parser: &mut Parser, units: &[u16], old: &Tree) -> Tree {
        let mut read = |offset: usize, point: Point| {
            let at = offset / 2;
            let prefix = &units[..at];
            let newline = match self {
                Self::Little => 10_u16.to_le(),
                Self::Big => 10_u16.to_be(),
            };
            let row = prefix.iter().filter(|&&unit| unit == newline).count();
            let column = (at
                - prefix
                    .iter()
                    .rposition(|&unit| unit == newline)
                    .map_or(0, |i| i + 1))
                * 2;
            assert_eq!(
                point,
                Point::new(row, column),
                "byte-order-aware callback point"
            );
            &units[at..(at + 1).min(units.len())]
        };
        match self {
            Self::Little => parser.parse_utf16_le_with_options(&mut read, Some(old), None),
            Self::Big => parser.parse_utf16_be_with_options(&mut read, Some(old), None),
        }
        .expect("chunked UTF-16 parse")
    }
}

#[test]
fn ill_formed_utf8_is_input_and_the_parser_can_then_decode_utf16() {
    let source = "fn walk() {}";
    let mut parser = parser_for(&Language::RUST);
    // Ill-formed UTF-8 is input, as in the reference: one damaged byte parses.
    let damaged = parser
        .parse(&[0xffu8][..], None)
        .expect("ill-formed bytes parse");
    assert!(damaged.root_node().has_error());
    assert_eq!(damaged.root_node().byte_range(), 0..1);
    let utf16: Vec<u16> = source.encode_utf16().collect();
    let utf16_tree = parser.parse_utf16_le(&utf16, None).expect("utf16");
    assert_eq!(
        utf16_tree.root_node().to_sexp(),
        Language::RUST.parse(source).root_node().to_sexp()
    );
}

#[test]
fn public_utf16_retains_original_coordinates_across_chunks_and_reparse() {
    let source = "[\r\n  \"μ🙂\", 7,\r\n  true\r\n]";
    let mut parser = parser_for(&Language::JSON);
    let canonical = parser.parse(source, None).unwrap();
    assert!(!canonical.has_error());
    for order in [ByteOrder::Little, ByteOrder::Big] {
        let units = order.encode(source);
        let chunked = order.parse_chunks(&mut parser, &units, &canonical);
        let direct = order.parse(&mut parser, &units, &chunked);
        assert_utf16_tree(&direct, &canonical, source, &units);
        assert_utf16_queries(&direct, &units);
        drop(units);
        assert_utf16_reparse(&mut parser, order, source, &direct);
    }
}

fn assert_utf16_tree(direct: &Tree, canonical: &Tree, source: &str, units: &[u16]) {
    assert_eq!(
        direct.root_node().to_sexp(),
        canonical.root_node().to_sexp()
    );
    assert_eq!(direct.source(), source);
    assert_eq!(direct.root_node().end_byte(), units.len() * 2);
    let string = direct.nodes_of_kind("string")[0];
    assert_eq!(string.byte_range(), 10..20);
    assert_eq!(string.start_position(), Point::new(1, 4));
    assert_eq!(string.end_position(), Point::new(1, 14));
    assert_eq!(string.utf16_text(units), &units[5..10]);
}

fn assert_utf16_queries(direct: &Tree, units: &[u16]) {
    let found = direct.query("((number) @n (#eq? @n \"7\"))").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].captures[0].node.byte_range(), 24..26);
    let query = Query::new(&direct.language(), "((number) @n (#eq? @n \"7\"))").unwrap();
    let raw: Vec<_> = units.iter().flat_map(|unit| unit.to_ne_bytes()).collect();
    let provided_query = Query::new(&direct.language(), "((number) @n (#eq? @n \"99\"))").unwrap();
    let mut provided = vec![b' '; raw.len()];
    provided[24..26].copy_from_slice(b"99");
    for limit in [u32::MAX, 32] {
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(limit);
        assert_eq!(
            cursor
                .matches(&query, direct.root_node(), raw.as_slice())
                .count(),
            0,
            "an external provider uses original byte ranges"
        );
        assert_eq!(
            cursor
                .matches(&provided_query, direct.root_node(), provided.as_slice())
                .count(),
            1,
            "predicates must observe the supplied text"
        );
        assert_eq!(
            cursor
                .captures(&provided_query, direct.root_node(), provided.as_slice())
                .count(),
            1
        );
        assert_eq!(
            cursor
                .matches(&query, direct.root_node(), direct.source())
                .count(),
            1,
            "a reused cursor must restore the native canonical text view"
        );
        assert_eq!(
            cursor
                .captures(&query, direct.root_node(), raw.as_slice())
                .count(),
            0,
            "a reused cursor must restore the external text view"
        );
    }
}

fn assert_utf16_reparse(parser: &mut Parser, order: ByteOrder, source: &str, direct: &Tree) {
    assert_eq!(direct.clone().query("(true) @t").unwrap().len(), 1);
    let back = parser.parse(source, Some(direct)).unwrap();
    assert_eq!(back.root_node().end_byte(), source.len());
    let mut edited = direct.clone();
    edited.edit(&InputEdit {
        start_byte: 24,
        old_end_byte: 26,
        new_end_byte: 34,
        start_position: Point::new(1, 18),
        old_end_position: Point::new(1, 20),
        new_end_position: Point::new(1, 28),
    });
    let replacement = source.replace('7', "false");
    let units = order.encode(&replacement);
    let reparsed = order.parse(parser, &units, &edited);
    assert_eq!(reparsed.nodes_of_kind("false")[0].byte_range(), 24..34);
    assert!(edited
        .changed_ranges(&reparsed)
        .any(|range| range.start_byte <= 24 && range.end_byte >= 34));
}

#[test]
fn native_rust_text_jobs_use_canonical_coordinates_after_utf16_parse() {
    // Native text jobs stay in the canonical string domain, unlike public nodes.
    let rust = "// μ🙂\r\nfn walk() { run(); }\r\n";
    let mut parser = parser_for(&Language::RUST);
    let canonical = parser.parse(rust, None).unwrap();
    let units: Vec<_> = rust.encode_utf16().map(u16::to_be).collect();
    let encoded = parser.parse_utf16_be(&units, None).unwrap();
    assert_eq!(encoded.defs(), canonical.defs());
    assert_eq!(encoded.calls(), canonical.calls());
    assert_eq!(encoded.tags(), canonical.tags());
    assert_eq!(encoded.defs()[0].name(encoded.source()), "walk");
    assert_eq!(
        encoded.construct_at_line(2).unwrap().kind(),
        "function_item"
    );
}

#[test]
fn utf16_queries_keep_original_coordinates() {
    let text = "fn ab() { let s = \"μ🙂\"; }";
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut parser = parser_for(&Language::RUST);
    let tree = parser.parse_utf16_le(&units, None).expect("utf16 parse");
    let root = tree.root_node();
    assert_eq!(root.byte_range(), 0..52);
    let literal = tree.nodes_of_kind("string_literal")[0];
    assert_eq!(literal.byte_range(), 36..46);

    let captures = Query::new(&tree.language(), "(string_literal) @s").unwrap();
    let spans = |cursor: &mut QueryCursor, source: &[u8]| -> Vec<_> {
        cursor
            .matches(&captures, root, source)
            .map(|found| found.captures[0].node.byte_range())
            .cloned()
            .collect()
    };
    assert_eq!(
        spans(&mut QueryCursor::new(), tree.source().as_bytes()),
        [36..46]
    );
    assert_eq!(spans(&mut QueryCursor::new(), text.as_bytes()), [36..46]);
    let utf16_bytes: Vec<u8> = units.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    assert_eq!(spans(&mut QueryCursor::new(), &utf16_bytes), [36..46]);

    let same = Query::new(&tree.language(), "((string_content) @c (#eq? @c \"μ🙂\"))").unwrap();
    let count =
        |source: &[u8]| -> usize { QueryCursor::new().matches(&same, root, source).count() };
    assert_eq!(
        count(tree.source().as_bytes()),
        1,
        "retained canonical text"
    );
    assert_eq!(
        count(text.as_bytes()),
        0,
        "external UTF-8 bytes cannot panic"
    );
    assert_eq!(
        count(&utf16_bytes),
        0,
        "original UTF-16 bytes are not UTF-8"
    );

    let window = |range: std::ops::Range<usize>| -> Vec<_> {
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(range);
        spans(&mut cursor, tree.source().as_bytes())
    };
    assert_eq!(window(36..46), [36..46]);
    assert_eq!(window(38..46), [36..46]);
    let contained = |range: std::ops::Range<usize>| -> Vec<_> {
        let mut cursor = QueryCursor::new();
        cursor.set_containing_byte_range(range);
        spans(&mut cursor, tree.source().as_bytes())
    };
    assert_eq!(contained(36..46), [36..46]);
    assert!(contained(38..46).is_empty());
    for (depth, expected) in [(None, 1), (Some(2), 0), (Some(3), 0), (Some(4), 1)] {
        let mut cursor = QueryCursor::new();
        cursor.set_max_start_depth(depth);
        assert_eq!(
            spans(&mut cursor, tree.source().as_bytes()).len(),
            expected,
            "{depth:?}"
        );
    }
}
