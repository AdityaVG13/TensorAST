//! Tree lookup, edits, spans, and ownership through the public facade.
use std::collections::BTreeSet;
use tensor_syntax::{
    compile_span, InputEdit, Language, Point, Query, QueryCursor, Range, StreamingIterator,
};

use super::parser_for;

const SOURCE: &str = "fn walk() {}";
const WINDOW: &str = "xxfn walk() {}yy";

#[test]
fn function_name_is_visible_to_nodes_and_queries() {
    let source = SOURCE;
    let mut parser = parser_for(&Language::RUST);
    let tree = parser.parse(source, None).expect("parse");
    assert_eq!(tree.root_node().kind(), "source_file");
    assert!(!tree.has_error());
    let item = tree.root_node().named_child(0).expect("fn");
    assert_eq!(item.kind(), "function_item");
    assert_eq!(
        item.child_by_field_name("name").expect("name").kind(),
        "identifier"
    );
    assert_eq!(
        item.child_by_field_name("name")
            .expect("name")
            .utf8_text(source.as_bytes())
            .expect("utf8"),
        "walk"
    );

    let name_query = Query::new(&tree.language(), "(function_item name: (identifier) @name)")
        .expect("name query");
    let names: BTreeSet<_> = QueryCursor::new()
        .matches(&name_query, tree.root_node(), source)
        .cloned()
        .flat_map(|m| {
            m.captures
                .iter()
                .map(|c| {
                    c.node
                        .utf8_text(source.as_bytes())
                        .expect("utf8")
                        .to_owned()
                })
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(names, BTreeSet::from(["walk".into()]));
}

#[test]
fn nodes_of_kind_finds_attributes_and_struct_names() {
    let attrs = "#[derive(Clone)]\nstruct Config { n: u8 }\n";
    let attr_tree = Language::RUST.parse(attrs);
    assert!(!attr_tree.has_error());
    assert_eq!(attr_tree.nodes_of_kind("attribute_item").len(), 1);
    let struct_item = attr_tree.nodes_of_kind("struct_item");
    assert_eq!(struct_item.len(), 1);
    assert_eq!(
        struct_item[0]
            .child_by_field_name("name")
            .expect("name")
            .utf8_text(attrs.as_bytes())
            .expect("utf8"),
        "Config"
    );
}

#[test]
fn edited_tree_and_parser_reparse_match_a_fresh_parse() {
    let source = SOURCE;
    let mut parser = parser_for(&Language::RUST);
    let tree = parser.parse(source, None).expect("parse");
    let edited_src = "fn kept() {}";
    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: 3,
        old_end_byte: 7,
        new_end_byte: 7,
        start_position: Point { row: 0, column: 3 },
        old_end_position: Point { row: 0, column: 7 },
        new_end_position: Point { row: 0, column: 7 },
    });
    let reused = parser.parse(edited_src, Some(&old)).expect("reparse");
    let try_reused = old.try_reparse(edited_src).expect("try_reparse");
    assert_eq!(
        reused.root_node().to_sexp(),
        try_reused.root_node().to_sexp()
    );
    let fresh = Language::RUST.parse(edited_src);
    assert_eq!(reused.root_node().to_sexp(), fresh.root_node().to_sexp());
    assert_eq!(
        reused
            .root_node()
            .named_child(0)
            .and_then(|n| n.child_by_field_name("name"))
            .map(|n| n.utf8_text(edited_src.as_bytes()).expect("utf8"))
            .expect("name"),
        "kept"
    );
}

#[test]
fn compile_span_uses_original_coordinates_and_refuses_a_reversed_window() {
    let window = WINDOW;
    let start = window.find("fn").expect("fn");
    let end = start + SOURCE.len();
    let spanned = compile_span(Language::RUST, window, start, end).expect("span");
    assert_eq!(spanned.root_node().start_byte(), start);
    assert_eq!(spanned.root_node().end_byte(), end);
    assert_eq!(
        spanned.root_node().named_child(0).expect("fn").kind(),
        "function_item"
    );
    assert!(compile_span(Language::RUST, window, 4, 2).is_err());
}

#[test]
fn included_ranges_and_timeout_are_observable() {
    let window = WINDOW;
    let start = window.find("fn").expect("fn");
    let end = start + SOURCE.len();
    let mut ranged = parser_for(&Language::RUST);
    ranged
        .set_included_ranges(&[Range {
            start_byte: start,
            end_byte: end,
            start_point: Point::new(0, start),
            end_point: Point::new(0, end),
        }])
        .expect("ranges");
    assert_eq!(ranged.included_ranges()[0].start_byte, start);
    ranged.set_timeout_micros(0);
    assert_eq!(ranged.timeout_micros(), 0);
}

#[test]
fn cloned_tree_keeps_its_language_after_the_original_is_dropped() {
    let source = SOURCE;
    let cloned = {
        let live = Language::RUST.parse(source);
        live.clone()
    };
    assert_eq!(cloned.root_node().kind(), "source_file");
    assert_eq!(cloned.language().name(), Some("rust"));
    assert_eq!(
        Language::from_path("lib.rs").expect("sniff").name(),
        Some("rust")
    );
}
