//! Reference-compatible types, metadata and query cursor behavior for consumers.
use std::ops::ControlFlow;
use tensor_syntax::{
    InputEdit, Language, LanguageMetadata, Point, Query, QueryCapture, QueryCursor,
    QueryCursorOptions, QueryCursorState, QueryMatch, StreamingIterator, Tree,
};

use crate::parser_for;

#[test]
fn pinned_roster_language_introspection_matches_the_activated_owner() {
    let rust = Language::RUST.activate().unwrap();
    let tree = rust.parse("fn ab() { let x = 1; }");
    let root = tree.root_node();
    assert_eq!(rust.name(), Some("rust"));
    let supertypes = rust.supertypes();
    assert!(
        !supertypes.is_empty(),
        "the pinned grammar declares supertypes"
    );
    for &id in supertypes {
        assert!(
            rust.node_kind_is_supertype(id),
            "supertypes() carries a declared supertype id"
        );
    }

    // A roster handle answers every grammar metadata query without an
    // activation step, exactly as the activated handle does: the reference
    // runtime has no `activate`. This is the G1 drop-in gap.
    let roster = Language::named("rust").unwrap();
    let function_id = rust.id_for_node_kind("function_item", true);
    let name_id = rust.field_id_for_name("name").unwrap();
    let expression = rust.id_for_node_kind("_expression", true);
    let first = root.named_child(0).unwrap();
    assert_eq!(first.kind(), "function_item");
    assert_eq!(roster.node_kind_for_id(function_id), Some("function_item"));
    assert_eq!(
        roster.node_kind_for_id(first.kind_id()),
        rust.node_kind_for_id(first.kind_id())
    );
    assert_ne!(roster.id_for_node_kind("function_item", true), 0);
    assert_eq!(roster.id_for_node_kind("function_item", true), function_id);
    assert_eq!(roster.field_name_for_id(name_id.get()), Some("name"));
    assert_eq!(
        (
            roster.node_kind_count(),
            roster.parse_state_count(),
            roster.field_count()
        ),
        (
            rust.node_kind_count(),
            rust.parse_state_count(),
            rust.field_count()
        )
    );
    assert!(roster.node_kind_is_named(function_id));
    assert!(roster.node_kind_is_visible(function_id));
    assert!(!roster.node_kind_is_supertype(function_id));
    assert_eq!(roster.id_for_node_kind("_expression", true), expression);
    assert!(roster.node_kind_is_supertype(expression));
    assert_eq!(roster.supertypes(), rust.supertypes());
    assert_eq!(
        roster.subtypes_for_supertype(expression),
        rust.subtypes_for_supertype(expression)
    );
    let state = first.parse_state();
    assert_eq!(
        roster.next_state(state, first.kind_id()),
        rust.next_state(state, first.kind_id())
    );
    assert_eq!(roster.prepared_identity(), rust.prepared_identity());
    assert_eq!(roster.artifact_digest(), rust.artifact_digest());
    assert_eq!(roster.grammar_digest(), rust.grammar_digest());
    assert!(roster.lookahead_iterator(state).is_some());
    assert_eq!(roster.name(), rust.name());
    assert_eq!(roster.abi_version(), rust.abi_version());
    assert_eq!(roster.metadata(), rust.metadata());
}

#[test]
fn pinned_rust_subtypes_keep_the_reference_order() {
    let rust = Language::RUST.activate().unwrap();
    // Frozen reference order (`p09/rows/reference.rows`, rust): alias spellings
    // first in grammar-walk order with duplicates kept, then the named kinds by
    // kind name. Expectations are the reference's name lists, never our output.
    let names = |supertype: &str| -> Vec<String> {
        let id = rust.id_for_node_kind(supertype, true);
        rust.subtypes_for_supertype(id)
            .iter()
            .map(|&sub| rust.node_kind_for_id(sub).unwrap_or("<none>").to_owned())
            .collect()
    };
    assert_eq!(
        names("_literal"),
        [
            "boolean_literal",
            "char_literal",
            "float_literal",
            "integer_literal",
            "raw_string_literal",
            "string_literal"
        ]
    );
    assert_eq!(
        names("_literal_pattern"),
        [
            "boolean_literal",
            "char_literal",
            "float_literal",
            "integer_literal",
            "negative_literal",
            "raw_string_literal",
            "string_literal"
        ]
    );
    let expression = names("_expression");
    assert_eq!(expression.len(), 40);
    assert_eq!(expression[0], "_literal");
    assert!(
        !expression.iter().any(|name| name == "primitive_type"),
        "a type alias must not leak into _expression: {expression:?}"
    );
    let mut sorted = expression[1..].to_vec();
    sorted.sort_unstable();
    assert_eq!(
        expression[1..],
        sorted[..],
        "the second half is by kind name"
    );
    let ty = names("_type");
    assert_eq!(ty.len(), 33);
    assert_eq!(ty[0], "type_identifier");
    assert_eq!(ty[1..18], ["primitive_type"; 17]);
    let mut types = ty[18..].to_vec();
    types.sort_unstable();
    assert_eq!(ty[18..], types[..], "the second half is by kind name");
    let pattern = names("_pattern");
    assert_eq!(pattern.len(), 18);
    assert_eq!(pattern[0], "_");
    assert_eq!(pattern[1], "_literal_pattern");
    assert!(
        !pattern.iter().any(|name| name == "primitive_type"),
        "a type alias must not leak into _pattern: {pattern:?}"
    );
}

#[test]
fn pinned_query_rooting_distinguishes_predicates_and_nonlocal_siblings() {
    let rust = Language::RUST.activate().unwrap();
    // A grouped pattern of sibling steps has no single root node: the reference
    // reports `rooted=false nonlocal=true` for it
    // (`p09/rows/reference.rows`, `Q.nonlocal.pattern.0`).
    let siblings = Query::new(&rust, "((function_item) @f (let_declaration) @l)")
        .expect("sibling pattern compiles");
    assert!(siblings.is_pattern_non_local(0));
    assert!(!siblings.is_pattern_rooted(0));

    // A top-level predicate is its own unrooted pattern; the probed shapes are
    // never non-local.
    for (text, rooted) in [
        ("(identifier) @id", &[true][..]),
        ("((identifier) @id)", &[true][..]),
        ("(function_item) @f (identifier) @i", &[true, true][..]),
        ("[(identifier) (integer_literal)] @x", &[true][..]),
        (
            "(identifier) @a (#eq? @a \"x\") (integer_literal) @n",
            &[true, false, true][..],
        ),
    ] {
        let query = Query::new(&rust, text).unwrap();
        assert_eq!(query.pattern_count(), rooted.len(), "{text}");
        for (index, expected) in rooted.iter().enumerate() {
            assert_eq!(query.is_pattern_rooted(index), *expected, "{text} {index}");
            assert!(!query.is_pattern_non_local(index), "{text} {index}");
        }
    }
}

#[test]
fn pinned_parser_language_ranges_and_empty_utf16_inputs() {
    let rust = Language::RUST.activate().unwrap();
    let mut parser = parser_for(&rust);
    assert_eq!(
        parser
            .language()
            .and_then(|language| language.name().map(str::to_owned))
            .as_deref(),
        Some("rust")
    );
    let _: Vec<tensor_syntax::Range> = parser.included_ranges();
    assert!(parser.parse_utf16_le(&[] as &[u16], None).is_some());
    assert!(parser.parse_utf16_be(&[] as &[u16], None).is_some());
}

#[test]
fn pinned_query_settings_distinguish_containing_ranges_and_start_depth() {
    let rust = Language::RUST.activate().unwrap();
    let tree = rust.parse("fn ab() { let x = 1; }");
    let root = tree.root_node();
    let source = tree.source();

    let ids = Query::new(&rust, "(identifier) @id").unwrap();
    let ranges = |cursor: &mut QueryCursor| -> Vec<std::ops::Range<usize>> {
        cursor
            .matches(&ids, root, source)
            .map(|found| found.captures[0].node.byte_range())
            .cloned()
            .collect()
    };
    assert_eq!(ranges(&mut QueryCursor::new()), vec![3..5, 14..15]);
    let mut contained = QueryCursor::new();
    contained.set_containing_byte_range(3..5);
    assert_eq!(ranges(&mut contained), vec![3..5]);
    let mut containing_all = QueryCursor::new();
    containing_all.set_containing_byte_range(0..source.len());
    assert_eq!(ranges(&mut containing_all), vec![3..5, 14..15]);
    let mut empty = QueryCursor::new();
    empty.set_containing_byte_range(3..3);
    assert!(ranges(&mut empty).is_empty());
    let mut unset = QueryCursor::new();
    unset.set_containing_byte_range(0..0);
    assert_eq!(ranges(&mut unset).len(), 2);
    let mut points = QueryCursor::new();
    points.set_containing_point_range(Point::new(0, 4)..Point::new(0, 5));
    assert!(ranges(&mut points).is_empty());
    let mut window = QueryCursor::new();
    window.set_byte_range(3..5);
    assert_eq!(ranges(&mut window), vec![3..5]);

    let whole = Query::new(&rust, "(function_item) @f").unwrap();
    let mut window = QueryCursor::new();
    window.set_byte_range(3..5);
    assert_eq!(window.matches(&whole, root, source).count(), 1);
    let mut contained = QueryCursor::new();
    contained.set_containing_byte_range(3..5);
    assert_eq!(contained.matches(&whole, root, source).count(), 0);

    for (depth, expected) in [
        (None, 2),
        (Some(0), 0),
        (Some(1), 0),
        (Some(2), 1),
        (Some(3), 1),
    ] {
        let mut cursor = QueryCursor::new();
        cursor.set_max_start_depth(depth);
        assert_eq!(
            cursor.matches(&ids, root, source).count(),
            expected,
            "start depth {depth:?}"
        );
    }
}

#[test]
fn pinned_consumer_query_and_coordinate_contract_compiles_and_runs() {
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse("fn ab() { let x = 1; }");
    let root = tree.root_node();
    let offset = tree.root_node_with_offset(7, Point::new(2, 3));
    assert_eq!(offset.start_byte(), root.start_byte() + 7);
    assert_eq!(offset.start_position(), Point::new(2, 3));
    assert_eq!(offset.end_byte(), root.end_byte() + 7);
    assert_eq!(
        offset.child(0).unwrap().start_byte(),
        root.child(0).unwrap().start_byte() + 7
    );

    let query = Query::new(&language, "(identifier) @id").unwrap();
    let mut cursor = QueryCursor::new();
    assert_query_streams(&language, &tree, &query, &mut cursor);
    assert_stream_windows(&language, &tree, &query, &mut cursor);
    assert_query_pattern_flags(&language, &query);
    assert_mut_stream(&mut cursor.matches(&query, root, tree.source()));
    assert_mut_stream(&mut cursor.captures(&query, root, tree.source()));
}

fn assert_query_streams(language: &Language, tree: &Tree, query: &Query, cursor: &mut QueryCursor) {
    fn assert_match_lifetimes<'query, 'tree>(
        matched: &QueryMatch<'query, 'tree>,
    ) -> &'query [QueryCapture<'tree>] {
        matched.captures
    }
    let root = tree.root_node();
    let custom_query = Query::new(language, "((identifier) @id (#eq? @id \"provided\"))").unwrap();
    let mut custom = |_: tensor_syntax::Node<'_>| std::iter::once(&b"provided"[..]);
    assert_eq!(
        QueryCursor::new()
            .matches(&custom_query, root, &mut custom)
            .count(),
        2
    );
    let names: &[&str] = query.capture_names();
    assert_eq!(names, ["id"]);
    let _ = assert_match_lifetimes;
    let mut provider = |node: tensor_syntax::Node<'_>| {
        std::iter::once(&tree.source().as_bytes()[node.byte_range()])
    };
    let mut matches =
        cursor.matches_with_options(query, root, &mut provider, QueryCursorOptions::new());
    let found = matches.next().unwrap();
    assert_eq!(found.id(), 0);
    assert_eq!(found.captures()[0].node.kind(), "identifier");
    assert!(found.satisfies_text_predicates(
        query,
        &mut Vec::new(),
        &mut Vec::new(),
        &mut tree.source().as_bytes(),
    ));
    found.remove();
    assert!(matches.next().is_some());
    drop(matches);
    let mut captures = cursor.captures(query, root, tree.source());
    let (found, _) = captures.next().unwrap();
    found.remove();
    assert_eq!(captures.count(), 1);

    let mut calls = 0;
    let mut cancel = |_: &QueryCursorState| {
        calls += 1;
        ControlFlow::Break(())
    };
    let count = cursor
        .matches_with_options(
            query,
            root,
            tree.source(),
            QueryCursorOptions::new().progress_callback(&mut cancel),
        )
        .count();
    assert_eq!(count, cursor.matches(query, root, tree.source()).count());
    assert_eq!(calls, 0, "a short query does not reach a notification");
}

fn assert_stream_windows(
    language: &Language,
    tree: &Tree,
    query: &Query,
    cursor: &mut QueryCursor,
) {
    let root = tree.root_node();
    let pair = Query::new(
        language,
        "(function_item name: (identifier) @name parameters: (parameters) @parameters)",
    )
    .unwrap();
    let mut clone = pair.deep_clone();
    clone.disable_capture("name");
    let mut cloned = cursor.matches(&clone, root, tree.source());
    assert_eq!(cloned.next().unwrap().captures().len(), 1);
    let mut original = cursor.matches(&pair, root, tree.source());
    assert_eq!(original.next().unwrap().captures().len(), 2);
    let mut ranged = cursor.matches(query, root, tree.source());
    ranged.set_byte_range(3..5);
    assert_eq!(ranged.count(), 1);
    let mut ranged_captures = cursor.captures(query, root, tree.source());
    ranged_captures.set_point_range(Point::new(0, 14)..Point::new(0, 15));
    assert_eq!(ranged_captures.count(), 1);

    // Oracle `--query` windows filter captures independently of the match root.
    let mut inside = cursor.captures(&pair, root, tree.source());
    inside.set_byte_range(3..4);
    let index = inside.next().map(|(_, index)| *index).unwrap();
    assert_eq!(index, 0);
    assert_eq!(
        pair.capture_name(u32::try_from(index).unwrap()),
        Some("name")
    );
    assert_eq!(inside.count(), 0);
    let mut between = cursor.captures(&pair, root, tree.source());
    between.set_byte_range(5..6);
    let index = between.next().map(|(_, index)| *index).unwrap();
    assert_eq!(index, 1);
    assert_eq!(
        pair.capture_name(u32::try_from(index).unwrap()),
        Some("parameters")
    );
    assert_eq!(between.count(), 0);
    let mut clipped = cursor.matches(query, root, tree.source());
    clipped.set_byte_range(4..5);
    assert_eq!(clipped.count(), 1);
    let mut canceled = cursor.captures(query, root, tree.source());
    canceled.next();
    canceled.set_byte_range(14..15);
    assert!(canceled.get().is_none());
    let mut canceled = cursor.captures(&pair, root, tree.source());
    canceled.next();
    canceled.set_point_range(Point::new(0, 14)..Point::new(0, 15));
    assert!(canceled.get().is_none());
    cursor.set_byte_range(4..5);
    assert_eq!(cursor.captures(&pair, root, tree.source()).count(), 1);
    assert_eq!(cursor.matches(query, root, tree.source()).count(), 1);
    cursor.set_byte_range(0..0);
}

fn assert_mut_stream<S: tensor_syntax::StreamingIteratorMut>(stream: &mut S) {
    let _ = stream.get_mut();
}

#[test]
fn pinned_consumer_streaming_iterators_keep_the_reference_surface() {
    use tensor_syntax::StreamingIteratorMut;

    fn assert_send_sync<T: Send + Sync>() {}
    fn capture_total<'q, 't: 'q>(
        stream: impl StreamingIterator<Item = QueryMatch<'q, 't>>,
    ) -> usize {
        stream.fold(0, |total, matched| total + matched.captures.len())
    }
    assert_send_sync::<QueryCursor>();
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse("fn ab() { let x = 1; let y = x; }");
    let root = tree.root_node();
    let source = tree.source();
    let query = Query::new(&language, "(identifier) @id").unwrap();
    let start = |matched: &QueryMatch<'_, '_>| matched.captures[0].node.start_byte();
    let mut cursor = QueryCursor::new();
    let mut other = QueryCursor::new();

    let mut matches = cursor.matches(&query, root, source);
    matches.advance();
    assert!(!matches.is_done());
    let first = matches.get().unwrap().captures;
    let rest: Vec<usize> = matches.by_ref().map_deref(start).collect();
    assert!(matches.is_done() && matches.get().is_none());
    assert_eq!(rest, [14, 25, 29]);
    assert_eq!(first[0].node.byte_range(), 3..5);
    let dynamic: &mut dyn StreamingIterator<Item = QueryMatch<'_, '_>> = &mut matches;
    assert!(dynamic.next().is_none());

    assert_eq!(capture_total(cursor.matches(&query, root, source)), 4);
    macro_rules! run {
        () => {
            cursor.matches(&query, root, source)
        };
    }
    let short = |matched: &QueryMatch<'_, '_>| matched.captures[0].node.byte_range().len() == 1;
    assert_eq!(run!().filter(short).count(), 3);
    assert_eq!(
        run!()
            .skip(1)
            .take(2)
            .fuse()
            .fold(0, |sum, m| sum + start(m)),
        39
    );
    assert_eq!(run!().find(|m| start(m) == 25).map(start), Some(25));
    assert_eq!(run!().position(|m| start(m) == 29), Some(3));
    assert!(run!().any(short) && !run!().all(short));
    assert_eq!(run!().skip_while(|m| start(m) < 20).count(), 2);
    assert_eq!(run!().map(start).take_while(|&byte| byte < 20).count(), 2);
    assert_eq!(
        run!()
            .filter_map_deref(|m| short(m).then(|| start(m)))
            .sum::<usize>(),
        68
    );
    let mut seen = 0;
    run!().inspect(|_| seen += 1).for_each(|_| {});
    assert_eq!(seen, 4);
    assert_eq!(run!().chain(other.matches(&query, root, source)).count(), 8);

    let mut stream = cursor.matches(&query, root, source);
    assert_eq!(stream.next_mut().map(|m| start(m)), Some(3));
    assert_eq!(stream.fold_mut(0, |sum, m| sum + start(m)), 68);
    let mut captures = cursor.captures(&query, root, source);
    let second = captures
        .nth(1)
        .map(|(m, index)| m.captures[*index].node.start_byte());
    assert_eq!(second, Some(14));
}

#[test]
fn pinned_consumer_fused_stream_reports_no_remaining_items() {
    // A valid streaming source may yield new items after None. It knows the
    // exact length of each run.
    struct Pulse(Option<u8>);

    impl StreamingIterator for Pulse {
        type Item = u8;

        fn advance(&mut self) {
            self.0 = self.0.is_none().then_some(7);
        }

        fn get(&self) -> Option<&u8> {
            self.0.as_ref()
        }

        fn size_hint(&self) -> (usize, Option<usize>) {
            let remaining = usize::from(self.0.is_none());
            (remaining, Some(remaining))
        }
    }

    let mut items = Pulse(None).fuse().copied();
    assert_eq!(items.size_hint(), (1, Some(1)));
    assert_eq!(items.next(), Some(7));
    assert_eq!(items.next(), None);
    assert_eq!(items.size_hint(), (0, Some(0)));
    assert_eq!(items.count(), 0);
}

fn assert_query_pattern_flags(language: &Language, query: &Query) {
    let step = QueryCursorState::default();
    assert_eq!(step.current_byte_offset(), 0);
    assert!(!query.is_pattern_guaranteed_at_step(0));
    let impossible = Query::new(language, "(function_item (block) @b)").unwrap();
    assert!(!impossible.is_pattern_guaranteed_at_step(0));
    let guaranteed = Query::new(language, "(function_item (parameters) @p)").unwrap();
    for byte in 15..=31 {
        assert!(
            guaranteed.is_pattern_guaranteed_at_step(byte),
            "byte {byte}"
        );
    }
    assert!(!guaranteed.is_pattern_guaranteed_at_step(14));
    let property = tensor_syntax::QueryProperty::new("role", Some("definition"), Some(0));
    assert_eq!(property.key.as_ref(), "role");
    assert_eq!(property.value.as_deref(), Some("definition"));
    assert_eq!(property.capture_id, Some(0));
    assert!(!query.is_pattern_non_local(0));
    let non_local = Query::new(language, "((function_item) @f (let_declaration) @l)").unwrap();
    assert!(non_local.is_pattern_non_local(0));
    let local_siblings = Query::new(language, "((identifier) @a (parameters) @p)").unwrap();
    assert!(!local_siblings.is_pattern_non_local(0));
}

#[test]
fn pinned_consumer_language_metadata_and_abi() {
    let language = Language::RUST.activate().unwrap();
    assert!(language.is_parseable());
    assert_eq!(language.abi_version(), tensor_syntax::LANGUAGE_VERSION);
    let metadata: Option<LanguageMetadata> = language.metadata();
    assert_eq!(
        metadata,
        Some(LanguageMetadata {
            major_version: 0,
            minor_version: 24,
            patch_version: 1,
        })
    );
    for &supertype in language.supertypes() {
        assert!(!language.subtypes_for_supertype(supertype).is_empty());
    }
}

#[test]
fn pinned_consumer_edit_coordinates_and_node_identity() {
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse("fn ab() { let x = 1; }");
    let root = tree.root_node();
    let edit = InputEdit {
        start_byte: 3,
        old_end_byte: 5,
        new_end_byte: 9,
        start_position: Point::new(0, 3),
        old_end_position: Point::new(0, 5),
        new_end_position: Point::new(1, 2),
    };
    let mut point = Point::new(0, 10);
    let mut byte = 10;
    edit.edit_point(&mut point, &mut byte);
    assert_eq!((point, byte), (Point::new(1, 7), 14));
    let mut range = tensor_syntax::Range {
        start_byte: 3,
        end_byte: 20,
        start_point: Point::new(0, 3),
        end_point: Point::new(0, 20),
    };
    edit.edit_range(&mut range);
    assert_eq!(range.start_byte, 3);
    assert_eq!(range.end_byte, 24);
    assert_eq!(range.end_point, Point::new(1, 17));
    let invalid: Vec<_> = tensor_syntax::LossyUtf8::new(b"a\xffb").collect();
    assert_eq!(invalid, ["a", "\u{fffd}", "b"]);

    assert_eq!(Point::new(2, 3).to_string(), "(2, 3)");
    assert_eq!(root.to_string(), root.to_sexp());
    assert!(format!("{root:#}").contains("\n  "));
    assert_eq!(format!("{root:?}"), "{Node source_file (0, 0) - (0, 22)}");
    assert_eq!(format!("{tree:?}"), format!("{{Tree {root:?}}}"));
    let mut nodes = std::collections::HashSet::new();
    nodes.insert(root);
    nodes.insert(tree.root_node());
    assert_eq!(nodes.len(), 1);
    let mut edited = root;
    edited.edit(&edit);
    assert_eq!(edited, root);
    nodes.insert(edited);
    assert_eq!(nodes.len(), 1);

    // Reference node equality: same node in the same tree, and `Hash` agrees.
    let function = root.named_child(0).expect("function_item");
    assert_ne!(function, root, "distinct nodes are unequal");
    nodes.insert(function);
    assert_eq!(nodes.len(), 2);
    let same: std::collections::HashSet<_> =
        [root, tree.root_node(), function].into_iter().collect();
    assert_eq!(same.len(), 2);
}
