//! Independent 0.27.1 edit identity, navigation, and subtree reference observations.
use std::ops::Range;
use tensor_syntax::{InputEdit, Language, Node, Point};

fn label(node: Option<Node<'_>>) -> Option<(String, Range<usize>)> {
    node.map(|node| (node.kind().to_owned(), node.byte_range()))
}
#[allow(clippy::unnecessary_wraps)]
fn at(kind: &str, span: Range<usize>) -> Option<(String, Range<usize>)> {
    Some((kind.to_owned(), span))
}
fn insertion(byte: usize, end: usize, point: Point) -> InputEdit {
    InputEdit {
        start_byte: byte,
        old_end_byte: byte,
        new_end_byte: end,
        start_position: Point::new(0, byte),
        old_end_position: Point::new(0, byte),
        new_end_position: point,
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn edited_node_handles_keep_identity_and_navigate_the_unmodified_tree() {
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse("  fn ab() {} fn cd() {}", None).unwrap();
    let root = tree.root_node();
    let item = root.named_child(0).unwrap();
    let name = item.child_by_field_name("name").unwrap();
    let original_dump = root.to_sexp();
    let cases = [
        (
            name,
            [
                (
                    at("function_item", 2..12),
                    at("fn", 2..4),
                    at("parameters", 7..9),
                    None,
                ),
                (
                    at("function_item", 2..12),
                    at("fn", 2..4),
                    at("block", 10..12),
                    None,
                ),
                (
                    at("source_file", 2..23),
                    at("function_item", 2..12),
                    at("function_item", 13..23),
                    None,
                ),
                (
                    at("function_item", 13..23),
                    at("fn", 13..15),
                    at("parameters", 18..20),
                    None,
                ),
                (
                    at("function_item", 13..23),
                    at("parameters", 18..20),
                    at("block", 21..23),
                    None,
                ),
            ],
        ),
        (
            item,
            [
                (
                    at("source_file", 2..23),
                    None,
                    at("function_item", 13..23),
                    at("fn", 2..4),
                ),
                (
                    at("source_file", 2..23),
                    None,
                    at("function_item", 13..23),
                    at("fn", 5..7),
                ),
                (
                    at("source_file", 2..23),
                    at("fn", 13..15),
                    at("function_item", 13..23),
                    at("fn", 8..10),
                ),
                (
                    at("function_item", 13..23),
                    at("{", 21..22),
                    None,
                    at("fn", 13..15),
                ),
                (
                    at("source_file", 2..23),
                    at("function_item", 13..23),
                    None,
                    at("fn", 17..19),
                ),
            ],
        ),
    ];
    for (original, observations) in cases {
        for (shift, (parent, prev, next, child)) in [0, 3, 6, 11, 15].into_iter().zip(observations)
        {
            let mut node = original;
            node.edit(&insertion(0, shift, Point::new(0, shift)));
            assert_eq!(
                node.byte_range(),
                original.start_byte() + shift..original.end_byte() + shift
            );
            assert_eq!(
                node.start_position(),
                Point::new(0, original.start_byte() + shift)
            );
            assert_eq!(
                node.end_position(),
                Point::new(0, original.end_byte() + shift)
            );
            assert_eq!(node.id(), original.id());
            assert_eq!(node, original);
            assert!(!node.has_changes());
            assert_eq!(
                label(node.parent()),
                parent,
                "parent {} +{shift}",
                original.kind()
            );
            assert_eq!(
                label(node.prev_sibling()),
                prev,
                "prev {} +{shift}",
                original.kind()
            );
            assert_eq!(
                label(node.next_sibling()),
                next,
                "next {} +{shift}",
                original.kind()
            );
            assert_eq!(
                label(node.child(0)),
                child,
                "child {} +{shift}",
                original.kind()
            );
        }
    }
    let mut relocated = name;
    relocated.edit(&insertion(0, 3, Point::new(1, 1)));
    assert_eq!(relocated.byte_range(), 8..10);
    assert_eq!(relocated.start_position(), Point::new(1, 6));
    assert_eq!(relocated.end_position(), Point::new(1, 8));
    relocated.edit(&insertion(0, 2, Point::new(0, 2)));
    assert_eq!(relocated.byte_range(), 10..12);
    assert_eq!(relocated.start_position(), Point::new(1, 6));
    assert_eq!(relocated.end_position(), Point::new(1, 8));
    for byte in [6, 7] {
        let mut node = name;
        node.edit(&insertion(byte, byte + 3, Point::new(0, byte + 3)));
        assert_eq!(node.byte_range(), 5..7);
    }
    let mut covered = name;
    covered.edit(&InputEdit {
        start_byte: 0,
        old_end_byte: 6,
        new_end_byte: 0,
        start_position: Point::new(0, 0),
        old_end_position: Point::new(0, 6),
        new_end_position: Point::new(0, 0),
    });
    assert_eq!(covered.byte_range(), 0..2);
    assert_eq!(label(covered.parent()), at("source_file", 2..23));
    assert_eq!(label(covered.prev_sibling()), None);
    assert_eq!(label(covered.next_sibling()), at("function_item", 2..12));

    let mut shifted = item;
    shifted.edit(&insertion(0, 3, Point::new(1, 1)));
    let mut cursor = shifted.walk();
    assert!(cursor.goto_first_child());
    assert_eq!(cursor.node().byte_range(), 5..7);
    assert_eq!(cursor.node().start_position(), Point::new(1, 3));
    assert!(cursor.goto_next_sibling());
    assert_eq!(cursor.node().byte_range(), 8..10);
    assert!(cursor.goto_parent());
    assert_eq!(cursor.node().byte_range(), 5..15);
    assert_eq!(cursor.node(), shifted);
    assert!(!cursor.goto_parent());
    assert_eq!(name.byte_range(), 5..7);
    assert_eq!(item.byte_range(), 2..12);
    assert_eq!(root.to_sexp(), original_dump);
}

#[test]
fn nodes_of_kind_traverses_deep_trees_iteratively() {
    let json = Language::named("json").expect("json");
    let depth = 8_000;
    let mut source = String::with_capacity(depth * 2 + 1);
    for _ in 0..depth {
        source.push('[');
    }
    source.push('1');
    for _ in 0..depth {
        source.push(']');
    }
    let tree = json.parse(&source);
    assert!(!tree.has_error());
    let numbers = tree.nodes_of_kind("number");
    assert_eq!(numbers.len(), 1);
    assert_eq!(numbers[0].utf8_text(source.as_bytes()), Ok("1"));
}
