//! Go recovery keeps the context of the token and its enclosing expression.
use tensor_syntax::Parser;

use super::recovery_parser;

#[test]
fn shipped_recovery_preserves_go_contexts() {
    let mut parser = recovery_parser("go");
    check_array_tokens(&mut parser);
    check_recovered_types_and_calls(&mut parser);
    check_literals_inside_indexes(&mut parser);
    check_missing_elements_and_scanned_strings(&mut parser);
}

fn check_array_tokens(parser: &mut Parser) {
    for (source, start, expected) in [
        (r#"[]""t{}"#, 2, "ERROR"),
        (r#"[] ""t{}"#, 3, "interpreted_string_literal"),
    ] {
        let tree = parser.parse(source, None).unwrap();
        let quotes = tree
            .root_node()
            .named_descendant_for_byte_range(start, start + 2)
            .unwrap();
        assert_eq!(
            (quotes.kind(), quotes.byte_range()),
            (expected, start..start + 2),
            "{source}"
        );
    }
    for (source, kind) in [("[]t", "slice_type"), ("[3]t", "array_type")] {
        let tree = parser.parse(source, None).unwrap();
        let error = tree.root_node().named_child(0).unwrap();
        let value = error.named_child(0).unwrap();
        assert_eq!(
            (value.kind(), value.byte_range()),
            (kind, 0..source.len()),
            "{source}"
        );
    }
    let tree = parser.parse(r#"[c"".c[d]e","#, None).unwrap();
    let comma = tree.root_node().descendant_for_byte_range(11, 12).unwrap();
    assert_eq!((comma.kind(), comma.byte_range()), (",", 11..12));
    for (source, discarded) in [
        (r#"[[d]]e""#, 4..5),
        (r#".c[[d]]e""#, 5..6),
        (".c[[d]]e{}", 5..6),
        (".c[[d]]e,", 5..6),
        ("@c[[d]]e", 6..7),
        (r#".p.q[[t]]v""#, 8..9),
        ("a.c[[d]]e{}", 7..8),
        (r#"a.c[[d]]e""#, 7..8),
        (r#"a[[|[]d""a.c[[d]]e"""#, 16..17),
        (r#"{,c[[d]]e"""#, 6..7),
    ] {
        let tree = parser.parse(source, None).unwrap();
        let token = tree
            .root_node()
            .descendant_for_byte_range(discarded.start, discarded.end)
            .unwrap();
        let owner = token.parent().unwrap();
        assert_eq!(
            (owner.kind(), owner.byte_range()),
            ("ERROR", discarded),
            "{source}"
        );
    }
    for source in ["a[b[}\t{", "a[b[}\n{"] {
        let tree = parser.parse(source, None).unwrap();
        let bracket = tree.root_node().descendant_for_byte_range(3, 4).unwrap();
        assert_eq!(bracket.parent().unwrap().byte_range(), 0..7, "{source}");
    }
}

fn check_recovered_types_and_calls(parser: &mut Parser) {
    let tree = parser.parse("c[[d]]e", None).unwrap();
    let error = tree.root_node().named_child(0).unwrap();
    let prefix = error.named_child(0).unwrap();
    let array = error.named_child(1).unwrap();
    let element = array.child_by_field_name("element").unwrap();
    assert_eq!((prefix.kind(), prefix.byte_range()), ("identifier", 0..1));
    assert_eq!(
        (element.kind(), element.byte_range()),
        ("type_identifier", 6..7)
    );
    for (source, span) in [("c[[d]]e(x)", 5..7), (".p.q[[t]]v(x)", 8..10)] {
        let tree = parser.parse(source, None).unwrap();
        let discarded = tree
            .root_node()
            .descendant_for_byte_range(span.start, span.end)
            .unwrap();
        assert_eq!(
            (discarded.kind(), discarded.byte_range()),
            ("ERROR", span),
            "{source}"
        );
    }
    let tree = parser.parse("p.q[[t]]v", None).unwrap();
    let receiver = tree
        .root_node()
        .named_descendant_for_byte_range(0, 3)
        .unwrap();
    assert_eq!(
        (receiver.kind(), receiver.byte_range()),
        ("qualified_type", 0..3)
    );
}

fn check_literals_inside_indexes(parser: &mut Parser) {
    for (damaged, start, end, operand_end) in [
        ("a[b[[[].c{}\n{\"[b],", 5, 17, 11),
        ("a[b[[[].c[[d]]e\", \"a[b[[[].c[[d]]e|al back\n\t\t{\"a[[b].c[[d]]e\", \"a[[b].c[[d]\"}\t{a[[b]", 5, 84, 77),
        ("[.a[b[[[].c[[d \"a. iginal back\n\t\t{\"e\", \"a||||\"}\n\t\t{\"a[[b]", 7, 57, 47),
    ] {
        let tree = parser.parse(damaged, None).unwrap();
        let index = tree.root_node().named_descendant_for_byte_range(start, end).unwrap();
        assert_eq!((index.kind(), index.byte_range()), ("index_expression", start..end), "{damaged:?}");
        let operand = index.child_by_field_name("operand").unwrap();
        assert_eq!((operand.kind(), operand.byte_range()), ("composite_literal", start..operand_end));
    }
    for (source, span) in [("a[b[[[].c[[d]]e{}", 5..17), ("f(c[[d]]e{}", 2..11)] {
        let tree = parser.parse(source, None).unwrap();
        let literal = tree
            .root_node()
            .named_descendant_for_byte_range(span.start, span.end)
            .unwrap();
        assert_eq!(
            (literal.kind(), literal.byte_range()),
            ("composite_literal", span),
            "{source}"
        );
    }
    let tree = parser.parse(r#".c[[d]]e"""#, None).unwrap();
    let string = tree
        .root_node()
        .named_descendant_for_byte_range(8, 10)
        .unwrap();
    assert_eq!(
        (string.kind(), string.byte_range()),
        ("interpreted_string_literal", 8..10)
    );
    for source in ["a[b[]e{}", r#"a[b[[[]{""}s]t{}"#, "a[b[[]t\tc(e){}"] {
        let end = source.len();
        let tree = parser.parse(source, None).unwrap();
        let body = tree
            .root_node()
            .named_descendant_for_byte_range(2, end)
            .unwrap();
        assert_eq!(
            (body.kind(), body.byte_range()),
            ("composite_literal", 2..end),
            "{source}"
        );
    }
    for source in [
        "a[b[[[].c[[d]]e\",\n{\"\"}=]t{}",
        "a[b[[[].c[[d]]e\",\n{\"a|e\"}=[]struct{}{//\n}",
    ] {
        let tree = parser.parse(source, None).unwrap();
        let literal = tree
            .root_node()
            .named_descendant_for_byte_range(2, source.len())
            .unwrap();
        assert_eq!(
            (literal.kind(), literal.byte_range()),
            ("composite_literal", 2..source.len())
        );
        let discarded = literal.named_descendant_for_byte_range(13, 14).unwrap();
        assert_eq!(
            (discarded.kind(), discarded.byte_range()),
            ("ERROR", 13..14)
        );
    }
    let tree = parser.parse("a[b[[[].c[[d],a{}=]s{}]", None).unwrap();
    let index = tree
        .root_node()
        .named_descendant_for_byte_range(2, 22)
        .unwrap();
    assert_eq!(
        (index.kind(), index.byte_range()),
        ("composite_literal", 2..22)
    );
    assert_eq!(
        index.parent().unwrap().child_by_field_name("index"),
        Some(index)
    );
}

fn check_missing_elements_and_scanned_strings(parser: &mut Parser) {
    let tree = parser.parse("a[[b]].e", None).unwrap();
    let selector = tree
        .root_node()
        .named_descendant_for_byte_range(0, 6)
        .unwrap();
    assert_eq!(
        (selector.kind(), selector.byte_range()),
        ("type_instantiation_expression", 0..6)
    );
    let array = selector.named_child(1).unwrap();
    let missing = array.child_by_field_name("element").unwrap();
    assert!(missing.is_missing());
    assert_eq!(
        (missing.kind(), missing.byte_range()),
        ("type_identifier", 5..5)
    );
    let tree = parser.parse(r#"func((buf[{"a[[b]]c",]""#, None).unwrap();
    let string = tree
        .root_node()
        .named_descendant_for_byte_range(19, 23)
        .unwrap();
    assert_eq!(
        (string.kind(), string.byte_range()),
        ("interpreted_string_literal", 19..23)
    );
    let tree = parser.parse(r#"[|""a[[]b]c","#, None).unwrap();
    let string = tree
        .root_node()
        .named_descendant_for_byte_range(2, 4)
        .unwrap();
    assert_eq!(string.kind(), "interpreted_string_literal");
    assert!(string.parent().unwrap().is_error());
}
