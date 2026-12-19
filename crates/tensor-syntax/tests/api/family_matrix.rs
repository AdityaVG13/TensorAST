//! Data-driven family qualification: every shipped image goes through the same
//! observable battery. No language-specific engine path is involved; this is
//! the shared public contract applied to each family's grammar data.
use tensor_syntax::{InputEdit, Language, Node, Point, QueryCursor, StreamingIterator};

use super::preorder::preorder_nodes;

type Row = (&'static str, &'static str);

/// One representative clean source per shipped image. Variants are separate
/// images (older schemas, TSX, `OCaml` interface/type, `MoonBit`).
const ROWS: &[Row] = &[
    ("bash", "x=1\n"),
    ("c", "int x;\n"),
    ("cpp", "int x;\n"),
    ("csharp", "class A {}\n"),
    ("css", "a { color: red; }\n"),
    ("dart", "void main() {}\n"),
    ("diff", "--- a/file\n+++ b/file\n@@ -1 +1 @@\n-old\n+new\n"),
    ("elixir", "defmodule F do\nend\n"),
    ("glsl", "#version 330 core\nvoid main() {}\n"),
    ("go", "package main\n"),
    ("go_v0_20_0", "package main\n"),
    ("graphql", "type User { id: ID! }\n"),
    ("haskell", "x = 1\n"),
    ("hcl", "locals { answer = 42 }\n"),
    ("html", "<div></div>\n"),
    ("java", "class A {}\n"),
    ("javascript", "const x = 1;\n"),
    ("javascript_v0_20_1", "var x = 1;\n"),
    ("json", "{\"a\":1}\n"),
    ("julia", "x = 1\n"),
    ("kotlin", "fun main() {}\n"),
    ("lua", "local x = 1\n"),
    ("make", "all:\n\techo ok\n"),
    ("moonbit", "fn main {\n}\n"),
    ("nix", "{ pkgs, ... }: let x = \"hello ${pkgs.name}\"; p = ./foo/bar; in ''\n  indented\n''\n"),
    ("ocaml", "let x = 1\n"),
    ("ocaml_interface", "val x : int\n"),
    ("ocaml_type", "int -> string\n"),
    ("perl", "my $x = 1;\n"),
    ("php", "<?php\n$x = 1;\n"),
    ("protobuf", "syntax = \"proto3\";\nmessage A { int32 x = 1; }\n"),
    ("python", "x = 1\n"),
    ("python_v0_20_4", "x = 1\n"),
    ("r", "x <- 1\n"),
    ("regex", "^[a-z]+\\d{1,3}$"),
    ("ruby", "x = 1\n"),
    ("rust", "fn main() {}\n"),
    ("scala", "object A {\n}\n"),
    ("solidity", "pragma solidity ^0.8.0;\ncontract A {}\n"),
    ("swift", "let x = 1\n"),
    ("toml", "a = 1\n"),
    ("tsx", "const x = <div />;\n"),
    ("tsx_v0_20_3", "const x = <div />;\n"),
    ("typescript", "const x: number = 1;\n"),
    ("typescript_v0_20_3", "const x: number = 1;\n"),
    ("yaml", "a: 1\n"),
    ("yaml_v0_5_0", "items:\n  - one\n  - two\n"),
    ("zig", "pub fn main() void {}\n"),
];

fn check_tree(node: Node<'_>, source: &str) {
    assert!(
        node.start_byte() <= node.end_byte(),
        "{} range",
        node.kind()
    );
    if let Some(parent) = node.parent() {
        assert!(
            parent.start_byte() <= node.start_byte() && node.end_byte() <= parent.end_byte(),
            "{} inside {}",
            node.kind(),
            parent.kind()
        );
    }
    assert_eq!(
        node.start_position(),
        super::point_at(source, node.start_byte())
    );
    assert_eq!(
        node.end_position(),
        super::point_at(source, node.end_byte())
    );
    let mut previous = None;
    for index in 0..node.child_count() {
        let child = node.child(index).expect("indexed child");
        assert_eq!(child.parent(), Some(node), "{} parent", child.kind());
        if let Some(start) = previous {
            assert!(child.start_byte() >= start, "{} child order", node.kind());
        }
        previous = Some(child.start_byte());
        check_tree(child, source);
    }
}

fn selected_specimens() -> Vec<Row> {
    let mut seen = std::collections::BTreeSet::new();
    for &(name, _) in ROWS {
        assert!(seen.insert(name), "duplicate specimen for {name}");
        assert!(
            Language::named(name).is_some(),
            "specimen {name} has no catalog.tsv entry"
        );
    }
    let mut embedded = std::collections::BTreeSet::new();
    for language in Language::all() {
        match language.activate() {
            Ok(_) => {
                embedded.insert(language.selection_name());
            }
            Err(error) if error.not_embedded.is_some() => {}
            Err(error) => panic!(
                "{}: embedded language failed to activate: {error}",
                language.selection_name()
            ),
        }
    }
    assert!(!embedded.is_empty(), "expected at least one embedded language");
    let missing: Vec<&str> = embedded
        .iter()
        .copied()
        .filter(|name| !seen.contains(name))
        .collect();
    assert!(
        missing.is_empty(),
        "embedded language(s) missing family_matrix specimens: {missing:?}"
    );
    ROWS.iter()
        .copied()
        .filter(|&(name, _)| embedded.contains(name))
        .collect()
}

#[test]
fn every_shipped_image_meets_the_shared_contract() {
    let selected = selected_specimens();
    let (_, failures) = super::lanes::run(
        &selected,
        |&(name, _)| name.to_owned(),
        |&(name, source)| {
            let language = Language::named(name).expect("roster entry");
            let mut parser = super::parser_for(&language);
            let tree = parser
                .parse(source, None)
                .unwrap_or_else(|| panic!("{name}: parse"));
            assert!(!tree.has_error(), "{name}: {}", tree.root_node().to_sexp());
            assert!(!tree.root_node().kind().is_empty(), "{name}: root kind");
            check_tree(tree.root_node(), source);

            let expected: Vec<_> = preorder_nodes(tree.root_node()).collect();
            let mut walk = tree.walk();
            let count = tree.root_node().descendant_count();
            assert_eq!(count, expected.len(), "{name}: descendant count");
            for (index, expected) in expected.into_iter().enumerate() {
                walk.goto_descendant(index);
                let node = walk.node();
                assert_eq!(
                    (node.kind(), node.start_byte(), node.end_byte()),
                    (expected.kind(), expected.start_byte(), expected.end_byte()),
                    "{name}: cursor preorder {index}"
                );
            }

            for pack in language.query_pack_names() {
                // The prepared pack never compiles text; this pins that the
                // shipped source also compiles in the build under test.
                let text = language
                    .query_pack_text(&pack)
                    .unwrap_or_else(|| panic!("{name}: {pack} text missing"))
                    .unwrap_or_else(|error| panic!("{name}: {pack} text: {error}"));
                if let Err(error) = tensor_syntax::Query::new(&language, text) {
                    panic!("{name}: {pack} source compile: {error:?}");
                }
                let query = language
                    .query_pack(&pack)
                    .unwrap_or_else(|| panic!("{name}: {pack} pack missing"))
                    .unwrap_or_else(|error| panic!("{name}: {pack} compile: {error}"));
                let _ = QueryCursor::new()
                    .matches(&query, tree.root_node(), source)
                    .count();
            }
            if language.query_pack("tags").is_some() {
                // A pack using a capture outside the tags contract is a recorded
                // limit (upstream c_sharp `@module`), not a parse failure.
                match tree.tags() {
                    Ok(_)
                    | Err(tensor_syntax::TagsError::Refused(
                        tensor_syntax::tags::Error::InvalidCapture(_),
                    )) => {}
                    Err(error) => panic!("{name}: tags: {error:?}"),
                }
            }

            let at = tree.root_node().end_byte();
            let point = super::point_at(source, at);
            let mut old = tree.clone();
            old.edit(&InputEdit {
                start_byte: at,
                old_end_byte: at,
                new_end_byte: at + 1,
                start_position: point,
                old_end_position: point,
                new_end_position: Point::new(point.row + 1, 0),
            });
            let edited = format!("{source}\n");
            let reused = old.reparse(&edited);
            let fresh = parser.parse(&edited, None).unwrap();
            assert!(!fresh.has_error(), "{name}: edited fresh");
            assert_eq!(
                reused.root_node().to_sexp(),
                fresh.root_node().to_sexp(),
                "{name}: edit reuse"
            );

            let units: Vec<u16> = source.encode_utf16().collect();
            let wide = parser
                .parse_utf16_le(&units, None)
                .unwrap_or_else(|| panic!("{name}: utf16"));
            assert_eq!(
                wide.root_node().to_sexp(),
                tree.root_node().to_sexp(),
                "{name}: utf16 parity"
            );
            assert_eq!(
                wide.root_node().end_byte(),
                units.len() * 2,
                "{name}: utf16 bytes"
            );
            super::lanes::Lane::default()
        },
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
