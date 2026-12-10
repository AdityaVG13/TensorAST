//! Native `Language` and `Tree` smoke paths (feature-gated for default and `lang-rust` builds).
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[cfg(not(feature = "lang-rust"))]
use tensor_syntax::ParseFailure;
use tensor_syntax::Language;

#[cfg(not(feature = "lang-rust"))]
#[test]
fn no_default_features_refuses_unembedded_rust() {
    assert!(Language::RUST.activate().is_err());
    assert!(matches!(
        Language::RUST.try_parse("fn a() {}"),
        Err(ParseFailure::Language(err)) if err.not_embedded == Some("rust")
    ));
}

#[cfg(feature = "lang-rust")]
#[test]
fn native_parse_query_reparse() {
    let old = "fn a() {\n    db.save(&user);\n}\n";
    let new = "fn a() {\n    edited_line();\n}\n";
    let mut tree = Language::RUST.try_parse(old).expect("try_parse");
    assert_eq!(
        tree.query("(function_item name: (identifier) @name)")
            .expect("query")[0]
            .get("name")
            .expect("cap")
            .utf8_text(old.as_bytes())
            .expect("utf8"),
        "a"
    );
    let start = old.find("    db.save(&user);").expect("line");
    tree.edit(&tensor_syntax::InputEdit {
        start_byte: start,
        old_end_byte: start + "    db.save(&user);".len(),
        new_end_byte: start + "    edited_line();".len(),
        ..Default::default()
    });
    let tree = tree.try_reparse(new).expect("try_reparse");
    let calls: Vec<_> = tree
        .nodes_of_kind("call_expression")
        .iter()
        .map(|c| c.utf8_text(new.as_bytes()).expect("utf8"))
        .collect();
    assert_eq!(calls, vec!["edited_line()"]);
    assert_eq!(
        tree.nodes_of_kind("call_expression")[0].start_byte(),
        new.find("edited_line()").expect("call")
    );
}

#[cfg(feature = "lang-rust")]
#[test]
fn native_defs_calls_without_query() {
    let src = "fn walk() { db.save(&user); }";
    let tree = Language::RUST.parse(src);
    assert_eq!(tree.defs()[0].kind, "function_item");
    assert_eq!(tree.defs()[0].name(src), "walk");
    assert_eq!(tree.calls()[0].name(src), "save");
    let expected = Language::RUST.artifact_digest();
    assert!(expected.is_some());
    assert_eq!(
        Language::RUST.activate().expect("activate").artifact_digest(),
        expected
    );
    assert_eq!(
        tensor_syntax::LanguageBundle::builtins()
            .named("rust")
            .expect("bundle")
            .expect("rust")
            .artifact_digest(),
        expected
    );
}
