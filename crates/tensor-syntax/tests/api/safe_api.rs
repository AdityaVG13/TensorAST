//! Tree-sitter 0.27.1 safe methods observed through the public facade.
use std::collections::BTreeSet;
use std::ops::ControlFlow;
use tensor_syntax::{
    CaptureQuantifier, InputEdit, Language, ParseOptions, ParseState, Point, Query, QueryCursor,
    Range, StreamingIterator, Tree,
};

use super::parser_for;

const SOURCE: &str = "fn walk(a: u8) {\n    run(a);\n}\nstruct S { n: u8 }\n";
const QUERY: &str = "(function_item name: (identifier) @name (#set! role def))\n\
                     ((identifier) @id (#eq? @id \"a\") (#is-not? local))\n\
                     (call_expression function: (identifier) @callee (#my-pred? @callee))";

fn rust_tree() -> (Language, Tree) {
    let language = Language::RUST.activate().expect("rust language file");
    let mut parser = parser_for(&language);
    let tree = parser.parse(SOURCE, None).expect("parse");
    (language, tree)
}

#[test]
fn pinned_safe_api_utf8_text_is_borrowed_from_the_input() {
    fn borrowed_name(source: &[u8]) -> &str {
        let text = std::str::from_utf8(source).unwrap();
        let tree = Language::RUST.parse(text);
        tree.root_node()
            .named_child(0)
            .unwrap()
            .child_by_field_name("name")
            .unwrap()
            .utf8_text(source)
            .unwrap()
    }
    assert_eq!(borrowed_name(b"fn kept() {}"), "kept");
}

#[test]
fn pinned_safe_api_node_shape_and_language_owner() {
    let language = Language::RUST.activate().expect("rust language file");
    let mut parser = parser_for(&language);
    let tree = parser.parse(SOURCE, None).expect("parse");
    let root = tree.root_node();
    let item = root.named_child(0).expect("function_item");
    assert_eq!(item.kind(), "function_item");
    let index: u32 = 0;
    let children: u32 = item.child_count();
    assert_eq!(children, 4);
    assert_eq!(item.child(index).unwrap().kind(), "fn");
    assert_eq!(item.named_child(index).unwrap().kind(), "identifier");
    assert!(item.child(u32::MAX).is_none());
    assert!(item.named_child(u32::MAX).is_none());
    assert_eq!(
        [item]
            .iter()
            .map(tensor_syntax::Node::kind)
            .collect::<Vec<_>>(),
        ["function_item"]
    );

    // Point, Range, identity and grammar ids.
    assert_eq!(Point::new(1, 4), Point { row: 1, column: 4 });
    let range = item.range();
    assert_eq!(range.start_byte..range.end_byte, item.byte_range());
    assert_eq!(
        (range.start_point, range.end_point),
        (item.start_position(), item.end_position())
    );
    assert_ne!(item.id(), root.id());
    assert_eq!(item.id(), root.named_child(0).expect("same node").id());
    assert_eq!(item.grammar_name(), "function_item");
    assert_eq!(
        language.node_kind_for_id(item.grammar_id()),
        Some("function_item")
    );
    // Borrowed language views preserve the activated owner, not just its name.
    let tree_language: tensor_syntax::LanguageRef<'_> = tree.language();
    let node_language: tensor_syntax::LanguageRef<'_> = item.language();
    let parser_language: Option<tensor_syntax::LanguageRef<'_>> = parser.language();
    assert_eq!(*tree_language, language);
    assert_eq!(*node_language, language);
    assert_eq!(*parser_language.unwrap(), language);
    assert_eq!(*item.child(0).unwrap().language(), language);
}

#[test]
fn pinned_safe_api_language_metadata_and_field_ids() {
    let (language, tree) = rust_tree();
    let root = tree.root_node();
    let item = root.named_child(0).expect("function_item");
    // Language metadata.
    assert!(language.node_kind_count() > usize::from(item.kind_id()));
    assert!(language.parse_state_count() > 0);
    let function_id = language.id_for_node_kind("function_item", true);
    assert_eq!(function_id, item.kind_id());
    assert_eq!(language.id_for_node_kind("no_such_kind", true), 0);
    assert!(language.node_kind_is_named(function_id));
    assert!(language.node_kind_is_visible(function_id));
    assert!(!language.node_kind_is_supertype(function_id));
    assert!(language.node_kind_is_supertype(language.id_for_node_kind("_expression", true)));
    let name_field = language.field_id_for_name("name").expect("name field");
    assert_eq!(language.field_name_for_id(name_field.get()), Some("name"));
    assert!(language.field_count() >= usize::from(name_field.get()));
    assert!(language.field_id_for_name("no_such_field").is_none());
    // A roster handle answers every grammar metadata query without an
    // activation step; `reference_surface` pins the full parity matrix.
    let roster = Language::named("rust").expect("rust roster handle");
    assert_eq!(roster.node_kind_for_id(function_id), Some("function_item"));
    assert_ne!(roster.id_for_node_kind("function_item", true), 0);
}

#[test]
fn pinned_safe_api_lookahead_names_and_state_resets() {
    fn require_fused<I: std::iter::FusedIterator>(_: &I) {}
    let (language, tree) = rust_tree();
    let root = tree.root_node();
    let item = root.named_child(0).expect("function_item");
    let fn_keyword = item.child(0).expect("fn keyword");
    assert_eq!(fn_keyword.kind(), "fn");
    let state = fn_keyword.parse_state();
    assert!(usize::from(fn_keyword.next_parse_state()) < language.parse_state_count());
    assert_ne!(language.next_state(state, fn_keyword.kind_id()), 0);
    let mut lookahead = language.lookahead_iterator(state).expect("valid state");
    let lookahead_language: tensor_syntax::LanguageRef<'_> = lookahead.language();
    assert_eq!(*lookahead_language, language);
    assert_eq!(lookahead.language(), language);
    assert_eq!(lookahead.current_symbol(), None);
    assert!(lookahead.any(|symbol| symbol == fn_keyword.kind_id()));
    assert_eq!(lookahead.current_symbol(), Some(fn_keyword.kind_id()));
    assert_eq!(lookahead.current_symbol_name(), Some("fn"));
    assert!(lookahead.reset_state(state));
    assert_eq!(lookahead.current_symbol(), None);
    let mut names = lookahead.iter_names();
    require_fused(&names);
    assert!(names.any(|name| name == "fn"));
    drop(names);
    assert!(lookahead.reset(&language, state));
    if let Ok(invalid) = u16::try_from(language.parse_state_count()) {
        assert!(language.lookahead_iterator(invalid).is_none());
        assert!(!lookahead.reset_state(invalid));
    }
}

#[test]
fn pinned_safe_api_child_iterators_and_descendants() {
    let (language, tree) = rust_tree();
    let root = tree.root_node();
    let item = root.named_child(0).expect("function_item");
    let source = SOURCE;
    let name_field = language.field_id_for_name("name").expect("name field");
    assert_eq!(
        item.child_by_field_id(name_field.get()),
        item.child_by_field_name("name")
    );
    assert_eq!(item.field_name_for_named_child(0), Some("name"));
    assert_eq!(item.field_name_for_named_child(1), Some("parameters"));
    let mut cursor = tree.walk();
    assert_eq!(
        item.children(&mut cursor).len(),
        item.child_count() as usize
    );
    let kinds: Vec<_> = item.children(&mut cursor).map(|n| n.kind()).collect();
    assert_eq!(kinds, ["fn", "identifier", "parameters", "block"]);
    assert_eq!(
        cursor.node().kind(),
        "block",
        "exhaustion leaves the last child"
    );
    drop(item.children(&mut cursor));
    assert_eq!(
        cursor.node().kind(),
        "fn",
        "construction positions the first child"
    );
    {
        let mut children = root.children(&mut cursor);
        assert_eq!(children.len(), 2);
        assert_eq!(children.next(), Some(item));
        assert_eq!(children.len(), 1);
    }
    assert_eq!(
        cursor.node().kind(),
        "struct_item",
        "yield advances before drop"
    );
    {
        let mut children = item.named_children(&mut cursor);
        assert_eq!(children.len(), 3);
        assert_eq!(children.next().unwrap().kind(), "identifier");
        assert_eq!(children.len(), 2);
    }
    assert_eq!(cursor.node().kind(), "parameters");
    {
        let mut children = item.children_by_field_name("name", &mut cursor);
        assert_eq!(children.next().unwrap().kind(), "identifier");
    }
    assert_eq!(cursor.node().kind(), "parameters");
    {
        let mut children = item.children_by_field_name("name", &mut cursor);
        assert_eq!(children.next().unwrap().kind(), "identifier");
        assert!(children.next().is_none());
        assert!(children.next().is_none());
    }
    assert_eq!(cursor.node().kind(), "block");
    {
        let mut children = item.children_by_field_name("unknown_field", &mut cursor);
        assert!(children.next().is_none());
    }
    assert_eq!(
        cursor.node(),
        item,
        "unknown field resets without descending"
    );
    let child_kinds: Vec<_> = item.named_children(&mut cursor).map(|n| n.kind()).collect();
    assert_eq!(child_kinds, ["identifier", "parameters", "block"]);
    let bodies: Vec<_> = item.children_by_field_name("body", &mut cursor).collect();
    assert_eq!(bodies, [item.child_by_field_name("body").expect("body")]);
    let names: Vec<_> = item
        .children_by_field_id(name_field, &mut cursor)
        .map(|n| n.utf8_text(source.as_bytes()).expect("utf8"))
        .collect();
    assert_eq!(names, ["walk"]);
    let call = tree.nodes_of_kind("call_expression")[0];
    assert_eq!(root.child_with_descendant(call), Some(item));
    assert_eq!(item.child_with_descendant(item), None);
    let name = item.child_by_field_name("name").expect("name");
    assert_eq!(item.child_with_descendant(name), Some(name));
    assert_eq!(item.first_child_for_byte(item.start_byte() + 3), Some(name));
    assert_eq!(item.first_named_child_for_byte(0), Some(name));
    let run = source.find("run").expect("run");
    let callee = root
        .descendant_for_point_range(Point::new(1, 4), Point::new(1, 7))
        .expect("callee");
    assert_eq!(callee.utf8_text(source.as_bytes()).expect("utf8"), "run");
    assert_eq!(root.descendant_for_byte_range(run, run + 3), Some(callee));
    assert_eq!(
        root.named_descendant_for_point_range(Point::new(1, 4), Point::new(1, 7)),
        Some(callee)
    );
}

#[test]
fn pinned_safe_api_tree_cursor_navigation_and_resets() {
    let (language, tree) = rust_tree();
    let root = tree.root_node();
    let item = root.named_child(0).expect("function_item");
    let body_field = language.field_id_for_name(b"body").expect("body field");
    let name = item.child_by_field_name("name").expect("name");
    let mut cursor = item.walk();
    assert_eq!(cursor.field_id(), None);
    assert!(!cursor.goto_previous_sibling());
    assert!(cursor.goto_last_child());
    assert_eq!(cursor.node().kind(), "block");
    assert_eq!(cursor.field_id(), Some(body_field));
    let block_index = cursor.descendant_index();
    assert!(cursor.goto_previous_sibling());
    assert_eq!(cursor.node().kind(), "parameters");
    let mut copy = item.walk();
    copy.reset_to(&cursor);
    assert_eq!(
        (copy.node(), copy.descendant_index()),
        (cursor.node(), cursor.descendant_index())
    );
    cursor.goto_descendant(block_index);
    assert_eq!(cursor.node().kind(), "block");
    cursor.reset(item);
    assert_eq!((cursor.depth(), cursor.descendant_index()), (0, 0));
    assert_eq!(
        cursor.goto_first_child_for_byte(item.start_byte() + 3),
        Some(1)
    );
    assert_eq!(cursor.node(), name);
    assert!(cursor.goto_parent());
    assert_eq!(cursor.goto_first_child_for_point(Point::new(0, 8)), Some(2));
    assert_eq!(cursor.node().kind(), "parameters");

    let foreign = Language::JSON.parse("{}");
    cursor.reset(foreign.root_node());
    assert_eq!(*cursor.node().language(), *foreign.language());
    cursor.reset_to(&tree.walk());
    assert_eq!(*cursor.node().language(), language);
    let cloned = cursor.clone();
    assert_eq!(*cloned.node().language(), language);
}

#[test]
fn pinned_safe_api_tree_changed_and_included_ranges() {
    let language = Language::RUST.activate().expect("rust language file");
    let mut parser = parser_for(&language);
    let tree = parser.parse(SOURCE, None).expect("parse");
    let source = SOURCE;
    assert_eq!(
        tree.changed_ranges(&parser.parse(source, None).expect("same"))
            .len(),
        0
    );
    let edited = source.replace("run(a)", "run(a, a)");
    let at = source.find("a)").expect("arg") + 1;
    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: at,
        old_end_byte: at,
        new_end_byte: at + 3,
        start_position: Point::new(1, 9),
        old_end_position: Point::new(1, 9),
        new_end_position: Point::new(1, 12),
    });
    let new = parser.parse(&edited, Some(&old)).expect("reparse");
    let changed: Vec<_> = old.changed_ranges(&new).collect();
    assert!(!changed.is_empty());
    assert!(changed
        .iter()
        .all(|r| r.start_byte <= r.end_byte && r.end_byte <= edited.len()));
    let mut ranged = parser_for(&language);
    let window = Range {
        start_byte: 0,
        end_byte: 16,
        start_point: Point::new(0, 0),
        end_point: Point::new(0, 16),
    };
    ranged.set_included_ranges(&[window]).expect("ranges");
    let ranged_tree = ranged.parse(source, None).expect("ranged");
    assert_eq!(ranged_tree.included_ranges(), vec![window]);
}

#[test]
fn pinned_safe_api_query_metadata_tracks_source_and_predicates() {
    let language = Language::RUST.activate().expect("rust language file");
    let query = Query::new(&language, QUERY).expect("query");
    assert_eq!(query.start_byte_for_pattern(0), 0);
    assert_eq!(
        query.end_byte_for_pattern(0),
        query.start_byte_for_pattern(1)
    );
    assert_eq!(query.capture_quantifiers(0)[0], CaptureQuantifier::One);
    let setting = &query.property_settings(0)[0];
    assert_eq!(
        (&*setting.key, setting.value.as_deref()),
        ("role", Some("def"))
    );
    let (property, positive) = &query.property_predicates(1)[0];
    assert_eq!((&*property.key, *positive), ("local", false));
    assert_eq!(&*query.general_predicates(2)[0].operator, "my-pred?");
}

#[test]
fn pinned_safe_api_query_cursor_streams_matches_and_captures() {
    let (language, tree) = rust_tree();
    let root = tree.root_node();
    let source = SOURCE;
    let query = Query::new(&language, QUERY).expect("query");
    let id_ix = query.capture_index_for_name("id").expect("id");
    let mut cursor = QueryCursor::new();
    let matches: Vec<_> = cursor.matches(&query, root, source).cloned().collect();
    assert!(matches
        .iter()
        .flat_map(|m| m.captures)
        .all(|capture| *capture.node.language() == language));
    drop(matches);
    assert!(!cursor.did_exceed_match_limit());
    let matches: Vec<_> = cursor.matches(&query, root, source).cloned().collect();
    let ids: usize = matches
        .iter()
        .map(|m| m.nodes_for_capture_index(id_ix).count())
        .sum();
    assert_eq!(ids, 2, "both `a` identifiers satisfy #eq?");
    assert!(matches
        .iter()
        .all(|m| m.captures().len() == m.captures.len()));
    let texts: BTreeSet<_> = cursor
        .captures(&query, root, source)
        .cloned()
        .map(|(m, i)| {
            m.captures[i]
                .node
                .utf8_text(source.as_bytes())
                .expect("utf8")
        })
        .collect();
    assert_eq!(texts, BTreeSet::from(["a", "run", "walk"]));
    let mut narrowed = query.clone();
    narrowed.disable_pattern(0);
    narrowed.disable_capture("id");
    let narrow: Vec<_> = cursor
        .matches(&narrowed, root, source)
        .cloned()
        .map(|m| (m.pattern_index, m.captures))
        .collect();
    assert!(narrow.iter().all(|(pattern, _)| *pattern != 0));
    assert!(narrow
        .iter()
        .all(|(_, captures)| captures.iter().all(|c| c.index != id_ix)));
    assert!(QueryCursor::new()
        .matches(&query, root, source)
        .any(|m| m.pattern_index == 0));
    let mut cursor = QueryCursor::new();
    cursor.set_point_range(Point::new(3, 0)..Point::new(4, 0));
    assert_eq!(cursor.matches(&query, root, source).count(), 0);
    cursor
        .set_byte_range(0..source.len())
        .set_point_range(Point::new(1, 0)..Point::new(2, 0));
    assert!(cursor.matches(&query, root, source).count() > 0);
}

#[test]
fn pinned_safe_api_chunked_callbacks_and_parse_options() {
    let language = Language::RUST.activate().expect("rust language file");
    let mut parser = parser_for(&language);
    let tree = parser.parse(SOURCE, None).expect("parse");
    let root = tree.root_node();
    let source = SOURCE;
    let bytes = source.as_bytes();
    let mut chunks = |offset: usize, point: Point| {
        let prefix = &source[..offset.min(source.len())];
        let row = prefix.matches('\n').count();
        let column = prefix.len() - prefix.rfind('\n').map_or(0, |i| i + 1);
        assert_eq!(point, Point::new(row, column));
        &bytes[offset.min(bytes.len())..(offset + 5).min(bytes.len())]
    };
    let mut progress = |_: &ParseState| ControlFlow::Continue(());
    let mut options = ParseOptions::new().progress_callback(&mut progress);
    let chunked = parser
        .parse_with_options(&mut chunks, None, Some(options.reborrow()))
        .expect("chunked");
    assert_eq!(chunked.root_node().to_sexp(), root.to_sexp());
    assert_eq!(
        (
            ParseState::default().current_byte_offset(),
            ParseState::default().has_error()
        ),
        (0, false)
    );
    let le: Vec<u16> = source.encode_utf16().map(u16::to_le).collect();
    let be: Vec<u16> = source.encode_utf16().map(u16::to_be).collect();
    let slice = |units: &[u16], offset: usize| -> Vec<u16> {
        units[(offset / 2).min(units.len())..(offset / 2 + 3).min(units.len())].to_vec()
    };
    let little_tree = parser
        .parse_utf16_le_with_options(&mut |offset, _| slice(&le[..], offset), None, None)
        .expect("utf16 le");
    let big_tree = parser
        .parse_utf16_be_with_options(&mut |offset, _| slice(&be[..], offset), None, None)
        .expect("utf16 be");
    assert_eq!(little_tree.root_node().to_sexp(), root.to_sexp());
    assert_eq!(big_tree.root_node().to_sexp(), root.to_sexp());
}

#[cfg(any(unix, windows))]
#[test]
fn pinned_safe_api_prints_tree_and_parser_dot_graphs() {
    struct FdOnly<'a>(&'a std::fs::File);
    #[cfg(unix)]
    impl std::os::fd::AsFd for FdOnly<'_> {
        fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
            std::os::fd::AsFd::as_fd(self.0)
        }
    }
    #[cfg(windows)]
    impl std::os::windows::io::AsHandle for FdOnly<'_> {
        fn as_handle(&self) -> std::os::windows::io::BorrowedHandle<'_> {
            std::os::windows::io::AsHandle::as_handle(self.0)
        }
    }
    let language = Language::RUST.activate().expect("rust language file");
    let mut parser = parser_for(&language);
    let tree = parser.parse(SOURCE, None).expect("parse");
    let path = std::env::temp_dir().join(format!("tensor-syntax-{}.dot", std::process::id()));
    let file = std::fs::File::create(&path).expect("DOT output");
    tree.print_dot_graph(&FdOnly(&file));
    parser.print_dot_graphs(&FdOnly(&file));
    parser
        .parse("fn graphed() {}", None)
        .expect("graphed parse");
    parser.stop_printing_dot_graphs();
    parser
        .parse("fn ungraphed() {}", None)
        .expect("parse after stop");
    drop(file);
    let dot = std::fs::read_to_string(&path).expect("read DOT output");
    assert_eq!(dot.matches("digraph tree {").count(), 2);
    assert!(dot.contains("function_item"));
    assert!(dot.contains("tree_0 -> tree_"));
    assert!(dot.contains("range: 0 - 15"));
    let _ = std::fs::remove_file(&path);
}

#[cfg(any(unix, windows))]
fn dot_output_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("tensor-syntax-{}-{name}.dot", std::process::id()))
}

#[cfg(any(unix, windows))]
#[test]
fn pinned_safe_api_dot_graphs_skip_a_read_only_descriptor() {
    let (language, tree) = rust_tree();
    let mut parser = parser_for(&language);
    let path = dot_output_path("read-only");
    std::fs::write(&path, "kept\n").expect("seed DOT output");
    let readonly = std::fs::File::open(&path).expect("open DOT output read-only");
    tree.print_dot_graph(&readonly);
    parser.print_dot_graphs(&readonly);
    let parsed = parser.parse("fn read_only() {}", None);
    let text = std::fs::read_to_string(&path).expect("read DOT output");
    let _ = std::fs::remove_file(&path);
    assert!(parsed.is_some());
    assert_eq!(text, "kept\n");
}

#[cfg(any(unix, windows))]
#[test]
fn pinned_safe_api_dot_graphs_append_like_the_reference() {
    let (language, tree) = rust_tree();
    let mut parser = parser_for(&language);
    let path = dot_output_path("append");
    std::fs::write(&path, "kept\n").expect("seed DOT output");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open DOT output at offset 0");
    tree.print_dot_graph(&file);
    parser.print_dot_graphs(&file);
    parser
        .parse("fn appended() {}", None)
        .expect("appended parse");
    parser.stop_printing_dot_graphs();
    let text = std::fs::read_to_string(&path).expect("read DOT output");
    let _ = std::fs::remove_file(&path);
    assert!(text.starts_with("kept\ndigraph tree {"));
    assert_eq!(text.matches("digraph tree {").count(), 2);
}

/// The parser, not a preceding Tree write, must seek to EOF. A final refusal
/// must not move the shared cursor, even by seeking to the append position.
#[cfg(any(unix, windows))]
#[test]
fn parser_dot_publication_preserves_seed_and_cursor_on_cancellation() {
    use std::io::Seek;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mut parser = parser_for(&Language::JSON);
    let cancelled = Arc::new(AtomicUsize::new(0));
    parser.set_cancellation_flag(Some(Arc::clone(&cancelled)));
    let polls = Arc::new(AtomicUsize::new(0));
    let stop_at = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&polls);
    let target = Arc::clone(&stop_at);
    let flag = Arc::clone(&cancelled);
    parser.set_logger(Some(Box::new(move |_, message| {
        if message.starts_with("Publish ")
            && seen.fetch_add(1, Ordering::Relaxed) + 1 == target.load(Ordering::Relaxed)
        {
            flag.store(1, Ordering::Relaxed);
        }
    })));
    parser.parse("[7]", None).expect("count publication checks");
    let last = polls.swap(0, Ordering::Relaxed);
    assert!(last > 0);
    stop_at.store(last, Ordering::Relaxed);

    let path = dot_output_path("parser-publication");
    std::fs::write(&path, "kept\n").expect("seed output");
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("open at offset zero, not in append mode");
    parser.print_dot_graphs(&file);
    assert_eq!(file.stream_position().unwrap(), 0);
    assert!(parser.parse("[7]", None).is_none());
    assert_eq!(polls.load(Ordering::Relaxed), last);
    assert_eq!(cancelled.swap(0, Ordering::Relaxed), 1);
    assert_eq!(file.stream_position().unwrap(), 0);
    assert_eq!(std::fs::read(&path).unwrap(), b"kept\n");

    stop_at.store(0, Ordering::Relaxed);
    parser.parse("[7]", None).expect("accepted retry");
    parser.stop_printing_dot_graphs();
    drop(file);
    let output = std::fs::read_to_string(&path).expect("read output");
    std::fs::remove_file(&path).expect("remove output");
    assert!(output.starts_with("kept\ndigraph tree {"));
    assert!(output.ends_with("}\n"));
    assert_eq!(output.matches("digraph tree {").count(), 1);
}
