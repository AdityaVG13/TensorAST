//! Embedded and independently supplied language files through the caller path.
#[cfg(feature = "engine-compiler")]
use tensor_syntax::{InputEdit, Parser, Point, Tree};
use tensor_syntax::{
    Language, LanguageArtifact, LanguageBundle, LanguageBundleEntry, LanguageBundleError,
    LanguageDescriptor, LanguageLoadError, LanguageSpec, ParseFailure, Query, QueryCursor,
    QueryPacks, StreamingIterator,
};

use super::{parser::try_parser_for, shipped_files::shipped_file_bytes};

/// A roster-shaped handle with no shipped language file behind it.
static UNCOMPILED: LanguageSpec = LanguageSpec {
    name: "uncompiled-caller-spec",
    grammar: "json",
    extensions: &[],
    filenames: &[],
    interpreters: &[],
    openers: &[],
};

#[test]
fn borrowed_selection_and_artifact_refusal_use_the_public_facade() {
    let bundle = LanguageBundle::builtins().clone();
    let language = bundle.named("json").unwrap().unwrap();
    let mut parser = try_parser_for(&language).expect("load selected language");
    let selected_owner = language.clone();
    drop((bundle, language));
    let source = "[1, 2]";
    let tree = parser.parse(source, None).unwrap();
    assert!(!tree.has_error());
    assert_eq!(tree.language(), selected_owner);
    let query = Query::new(&tree.language(), "(number) @n").unwrap();
    assert_eq!(
        QueryCursor::new()
            .matches(&query, tree.root_node(), source)
            .count(),
        2
    );
    assert!(parser.set_language(&Language::build(&UNCOMPILED)).is_err());
    assert!(matches!(
        Language::build(&UNCOMPILED).try_parse(source),
        Err(ParseFailure::Language(_))
    ));
    assert_eq!(
        Language::JSON
            .try_parse(source)
            .expect("try_parse")
            .root_node()
            .to_sexp(),
        tree.root_node().to_sexp()
    );
    assert_eq!(parser.language().unwrap(), tree.language());
    assert_eq!(
        parser.parse(source, None).unwrap().root_node().to_sexp(),
        tree.root_node().to_sexp()
    );

    let mut descriptor = LanguageDescriptor::new("json");
    descriptor.queries = QueryPacks {
        highlights: "(number) @number".to_owned(),
        ..QueryPacks::default()
    };
    let invalid_bundle = LanguageBundle::new(vec![LanguageBundleEntry::new(
        descriptor,
        LanguageArtifact::Owned(Vec::<u8>::new().into()),
    )])
    .unwrap();
    assert!(
        matches!(
            invalid_bundle.named("json"),
            Err(LanguageBundleError::Load {
                error: LanguageLoadError::Artifact(_),
                ..
            })
        ),
        "a malformed supplied artifact must not select the same-named built-in"
    );
}

#[test]
fn public_names_route_to_shipped_language_files() {
    let mut parser = try_parser_for(&Language::JSON).expect("load JSON");
    let json = parser.parse("[1, 2]", None).expect("json parse");
    assert!(!json.has_error());
    assert_eq!(
        Language::JSON
            .activate()
            .expect("json activate")
            .prepared_identity(),
        Language::from_bytes(&shipped_file_bytes("json", None))
            .expect("json from_bytes")
            .prepared_identity()
    );
    parser
        .set_language(&Language::RUST)
        .expect("rust language file");
    let rust = parser.parse("fn walk() {}", None).expect("rust parse");
    assert_eq!(rust.root_node().kind(), "source_file");
}

#[test]
fn embedded_gzip_artifact_digest_matches_raw_and_owned_loads() {
    let shipped = shipped_file_bytes("json", None);
    let (gz, raw) = if shipped.starts_with(&[0x1f, 0x8b]) {
        let raw = miniz_oxide::inflate::decompress_to_vec(&shipped[10..shipped.len() - 8])
            .expect("inflate shipped json.tlang.gz");
        (shipped, raw)
    } else {
        let deflated = miniz_oxide::deflate::compress_to_vec(&shipped, 6);
        let mut gz = Vec::with_capacity(10 + deflated.len() + 8);
        gz.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
        gz.extend_from_slice(&deflated);
        gz.extend_from_slice(&[0u8; 4]);
        gz.extend_from_slice(&u32::try_from(shipped.len()).unwrap().to_le_bytes());
        (gz, shipped)
    };
    let expected_digest = Some(tensor_engine::sha256::sha256(&raw));
    assert_eq!(Language::JSON.artifact_digest(), expected_digest);
    assert_eq!(
        LanguageBundle::builtins()
            .named("json")
            .unwrap()
            .unwrap()
            .artifact_digest(),
        expected_digest
    );

    let static_gz: &'static [u8] = Box::leak(gz.clone().into_boxed_slice());
    let static_raw: &'static [u8] = Box::leak(raw.clone().into_boxed_slice());

    let bundle_load = |artifact: LanguageArtifact| {
        let bundle = LanguageBundle::new(vec![LanguageBundleEntry::new(
            LanguageDescriptor::new("json-copy"),
            artifact,
        )])
        .unwrap();
        bundle.named("json-copy").unwrap().unwrap()
    };

    let embedded_gz = bundle_load(LanguageArtifact::Embedded(static_gz));
    let embedded_raw = bundle_load(LanguageArtifact::Embedded(static_raw));
    let owned_gz = bundle_load(LanguageArtifact::Owned(gz.clone().into()));
    let owned_raw = bundle_load(LanguageArtifact::Owned(raw.clone().into()));
    let from_gz = Language::from_bytes(&gz).unwrap();
    let from_raw = Language::from_bytes(&raw).unwrap();

    let expected_identity = Language::JSON.prepared_identity();
    for loaded in [
        embedded_gz,
        embedded_raw,
        owned_gz,
        owned_raw,
        from_gz,
        from_raw,
    ] {
        assert_eq!(
            loaded.artifact_digest(),
            expected_digest,
            "artifact_digest must hash the inflated TALANG payload regardless of gzip wrapping"
        );
        assert_eq!(loaded.prepared_identity(), expected_identity);
        assert_eq!(
            loaded.parse("[1, true]").root_node().to_sexp(),
            "(document (array (number) (true)))"
        );
    }

    let corrupt = LanguageBundle::new(vec![LanguageBundleEntry::new(
        LanguageDescriptor::new("corrupt-gz"),
        LanguageArtifact::Embedded(b"\x1f\x8b\x08bad"),
    )])
    .unwrap();
    assert!(matches!(
        corrupt.named("corrupt-gz"),
        Err(LanguageBundleError::Load {
            error: LanguageLoadError::Artifact(_),
            ..
        })
    ));
}

#[test]
fn cpp_consumer_suffixes_select_and_parse_with_the_cpp_grammar() {
    for path in ["include/detail.ipp", "kernel.cu", "kernel.cuh"] {
        let cpp = Language::from_path(path).expect("C++ consumer file mode");
        assert_eq!(cpp.selection_name(), "cpp", "{path}");
        let parsed = cpp.parse("template<class T> T value(T x) { return x; }");
        assert!(!parsed.has_error(), "{path}");
        assert_eq!(parsed.root_node().kind(), "translation_unit", "{path}");
    }
}

#[cfg(feature = "engine-compiler")]
const GRAMMAR: &str = r#"{
      "name": "mini",
      "rules": {
        "source": {"type": "CHOICE", "members": [
          {"type": "SEQ", "members": [
            {"type": "ALIAS", "content": {"type": "SYMBOL", "name": "interpolation_regular_start"}, "named": true, "value": "interpolation_start"},
            {"type": "ALIAS", "content": {"type": "SYMBOL", "name": "interpolation_start_quote"}, "named": false, "value": "\""},
            {"type": "ALIAS", "content": {"type": "SYMBOL", "name": "interpolation_string_content"}, "named": true, "value": "string_content"},
            {"type": "ALIAS", "content": {"type": "SYMBOL", "name": "interpolation_end_quote"}, "named": false, "value": "\""}
          ]},
          {"type": "SYMBOL", "name": "string_literal"}
        ]},
        "string_literal": {"type": "SEQ", "members": [
          {"type": "STRING", "value": "\""},
          {"type": "PATTERN", "value": "[^\"]*"},
          {"type": "STRING", "value": "\""}
        ]}
      },
      "extras": [{"type": "PATTERN", "value": "\\s"}],
      "externals": [
        {"type": "SYMBOL", "name": "interpolation_regular_start"},
        {"type": "SYMBOL", "name": "interpolation_start_quote"},
        {"type": "SYMBOL", "name": "interpolation_end_quote"},
        {"type": "SYMBOL", "name": "interpolation_string_content"}
      ]
    }"#;

#[cfg(feature = "engine-compiler")]
const SCANNER: &str = r#"{
      "version": 1,
      "selection": "first",
      "tokens": [
        {"external": "interpolation_regular_start", "primitive": "pattern", "pattern": "\\$+"},
        {"external": "interpolation_start_quote", "primitive": "pattern", "pattern": "\"+"},
        {"external": "interpolation_end_quote", "primitive": "pattern", "pattern": "\"+"},
        {"external": "interpolation_string_content", "primitive": "until", "stops": ["\"", "{"], "escape": "\\", "empty": true}
      ]
    }"#;

#[cfg(feature = "engine-compiler")]
#[test]
fn supplied_scanner_grammar_and_descriptor_use_the_public_caller_path() {
    let compiled = tensor_engine::compile_grammar_json(GRAMMAR, Some(SCANNER))
        .expect("a supplied grammar with an external scanner compiles");
    let bytes = compiled.to_bytes();
    let language = Language::from_bytes(&bytes).expect("public from_bytes");
    assert_eq!(language.name(), Some("mini"));
    let handles = std::collections::HashSet::from([language.clone(), Language::JSON]);
    assert!(handles.contains(&language));
    assert!(handles.contains(&Language::named("json").unwrap()));
    assert!(!handles.contains(&Language::from_bytes(&bytes).unwrap()));
    assert!(Language::named("mini").is_none(), "not a roster language");

    let mut parser = try_parser_for(&language).expect("load supplied language");
    let source = "$\"hello\"";
    let tree = parser
        .parse(source, None)
        .expect("supplied scanner grammar parses");
    assert!(!tree.has_error(), "{}", tree.root_node().to_sexp());
    let content = tree.nodes_of_kind("string_content");
    assert_eq!(content.len(), 1, "{}", tree.root_node().to_sexp());
    assert_eq!(content[0].utf8_text(source.as_bytes()).unwrap(), "hello");

    let mut descriptor = LanguageDescriptor::new("mini");
    descriptor.queries = QueryPacks {
        highlights: "(string_content) @content".to_owned(),
        ..QueryPacks::default()
    };
    let bundle = LanguageBundle::new(vec![LanguageBundleEntry::new(
        descriptor,
        LanguageArtifact::Owned(bytes.clone().into()),
    )])
    .unwrap();
    let bundled = bundle
        .named("mini")
        .unwrap()
        .expect("supplied entry selected");
    parser.set_language(&bundled).unwrap();
    let bundled_tree = parser
        .parse(source, None)
        .expect("bundled scanner grammar parses");
    assert_eq!(
        bundled_tree.root_node().to_sexp(),
        tree.root_node().to_sexp()
    );
    let query = Query::new(&bundled_tree.language(), "(string_content) @content").unwrap();
    let hits: Vec<_> = QueryCursor::new()
        .matches(&query, bundled_tree.root_node(), source)
        .map(|found| found.captures[0].node.byte_range())
        .cloned()
        .collect();
    assert_eq!(hits, [content[0].byte_range()]);

    let mut unsupported = LanguageDescriptor::new("mini");
    unsupported.queries = QueryPacks {
        highlights: "(not_a_supplied_kind) @x".to_owned(),
        ..QueryPacks::default()
    };
    let unsupported = LanguageBundle::new(vec![LanguageBundleEntry::new(
        unsupported,
        LanguageArtifact::Owned(bytes.clone().into()),
    )])
    .unwrap();
    assert!(
        matches!(
            unsupported.named("mini"),
            Err(LanguageBundleError::Load { .. })
        ),
        "a supplied query pack for an unknown kind refuses"
    );

    let truncated = LanguageBundle::new(vec![LanguageBundleEntry::new(
        LanguageDescriptor::new("mini"),
        LanguageArtifact::Owned(bytes[..bytes.len() / 2].to_vec().into()),
    )])
    .unwrap();
    assert!(
        matches!(
            truncated.named("mini"),
            Err(LanguageBundleError::Load { .. })
        ),
        "a truncated supplied artifact refuses instead of selecting a built-in"
    );
}

#[cfg(feature = "engine-compiler")]
#[test]
fn unpublished_grammar_uses_the_public_from_bytes_caller_path() {
    assert!(Language::named("ledger").is_none());
    assert!(Language::from_path("book.ledger").is_none());
    let compiled = tensor_engine::compile_grammar_json(
        r#"{
          "name": "ledger",
          "extras": [],
          "rules": {
            "source": {"type": "REPEAT", "content": {"type": "SYMBOL", "name": "entry"}},
            "entry": {
              "type": "SEQ",
              "members": [
                {"type": "FIELD", "name": "key", "content": {"type": "SYMBOL", "name": "name"}},
                {"type": "STRING", "value": ":"},
                {"type": "FIELD", "name": "value", "content": {"type": "SYMBOL", "name": "name"}},
                {"type": "STRING", "value": ";"}
              ]
            },
            "name": {"type": "PATTERN", "value": "[A-Za-z]+"}
          }
        }"#,
        None,
    )
    .expect("unpublished grammar compiles");
    let language = Language::from_bytes(&compiled.to_bytes()).expect("public from_bytes");
    assert_eq!(language.name(), Some("ledger"));
    let mut parser = try_parser_for(&language).expect("load supplied language");
    let source = "ab:cd;a:b;";
    let tree = parser.parse(source, None).expect("parse");
    assert!(!tree.has_error());
    assert_eq!(tree.root_node().kind(), "source");
    assert_eq!(tree.root_node().named_child_count(), 2);
    let first = tree.root_node().named_child(0).expect("entry");
    assert_eq!(
        first
            .child_by_field_name("key")
            .expect("key")
            .utf8_text(source.as_bytes())
            .expect("utf8"),
        "ab"
    );
    assert_eq!(
        first
            .child_by_field_name("value")
            .expect("value")
            .utf8_text(source.as_bytes())
            .expect("utf8"),
        "cd"
    );
    let query = Query::new(&tree.language(), "(name) @n").expect("query");
    assert_eq!(
        QueryCursor::new()
            .matches(&query, tree.root_node(), source)
            .count(),
        4
    );
    check_shifted_entry_ids(&mut parser, &tree);
    check_ledger_reparse_and_window(&mut parser, &tree);
}

#[cfg(feature = "engine-compiler")]
fn check_shifted_entry_ids(parser: &mut Parser, tree: &Tree) {
    use std::collections::BTreeSet;
    // A preceding insertion changes arena indexes, not a reused entry's identity.
    let retained = tree.root_node().named_child(1).unwrap();
    let retained_id = retained.id();
    let retained_name_id = retained.child_by_field_name("key").unwrap().id();
    let mut prefixed_old = tree.clone();
    prefixed_old.edit(&InputEdit {
        start_byte: 0,
        old_end_byte: 0,
        new_end_byte: 4,
        start_position: Point::new(0, 0),
        old_end_position: Point::new(0, 0),
        new_end_position: Point::new(0, 4),
    });
    let prefixed = parser.parse("x:y;ab:cd;a:b;", Some(&prefixed_old)).unwrap();
    let moved = prefixed.root_node().named_child(2).unwrap();
    assert_eq!(moved.byte_range(), 10..14);
    assert_eq!(
        moved.id(),
        retained_id,
        "genuinely reused entry keeps its id"
    );
    assert_eq!(
        moved.child_by_field_name("key").unwrap().id(),
        retained_name_id
    );
    assert_eq!(
        prefixed.clone().root_node().named_child(2).unwrap().id(),
        retained_id
    );
    let mut cursor = prefixed.walk();
    let mut ids = BTreeSet::new();
    loop {
        assert!(
            ids.insert(cursor.node().id()),
            "ids are unique within a tree"
        );
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break;
            }
        }
        if cursor.depth() == 0 {
            break;
        }
    }
    assert_eq!(
        ids.len(),
        16,
        "three four-child entries plus their document"
    );
}

#[cfg(feature = "engine-compiler")]
fn check_ledger_reparse_and_window(parser: &mut Parser, tree: &Tree) {
    let edited_src = "ab:zz;a:b;";
    let mut old = tree.clone();
    old.edit(&tensor_syntax::InputEdit {
        start_byte: 3,
        old_end_byte: 5,
        new_end_byte: 5,
        start_position: tensor_syntax::Point { row: 0, column: 3 },
        old_end_position: tensor_syntax::Point { row: 0, column: 5 },
        new_end_position: tensor_syntax::Point { row: 0, column: 5 },
    });
    let reused = parser.parse(edited_src, Some(&old)).expect("reparse");
    let try_reused = old.try_reparse(edited_src).expect("try_reparse");
    assert_eq!(
        reused.root_node().to_sexp(),
        try_reused.root_node().to_sexp()
    );
    assert!(!reused.has_error());
    assert_eq!(
        reused
            .root_node()
            .named_child(0)
            .and_then(|n| n.child_by_field_name("value"))
            .map(|n| n.utf8_text(edited_src.as_bytes()).expect("utf8").to_owned())
            .expect("value"),
        "zz"
    );
    parser
        .set_included_ranges(&[tensor_syntax::Range {
            start_byte: 6,
            end_byte: 10,
            start_point: tensor_syntax::Point { row: 0, column: 6 },
            end_point: tensor_syntax::Point { row: 0, column: 10 },
        }])
        .expect("ranges");
    let window = parser.parse(edited_src, None).expect("ranged");
    assert_eq!(window.root_node().named_child_count(), 1);
    assert_eq!(
        window
            .root_node()
            .named_child(0)
            .and_then(|n| n.child_by_field_name("key"))
            .map(|n| n.utf8_text(edited_src.as_bytes()).expect("utf8").to_owned())
            .expect("key"),
        "a"
    );
}
