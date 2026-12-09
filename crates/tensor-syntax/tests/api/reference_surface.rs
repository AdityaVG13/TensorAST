//! Pinned runtime 0.27.1 safe-surface matrix.
//! Independent query surface observations (runtime 0.27.1).
use tensor_syntax::{Language, Point, Query, QueryCursor, StreamingIterator};

#[path = "reference_surface/consumer.rs"]
mod consumer;
#[path = "reference_surface/progress.rs"]
mod progress;

#[test]
fn dropping_a_query_after_one_result_does_not_read_later_predicate_text() {
    let language = Language::named("json").unwrap().activate().unwrap();
    let source = r#"{"a":[1],"b":[2],"c":[3],"d":[4]}"#;
    let tree = language.parse(source);
    for pattern in [
        "((number) @n (#eq? @n \"1\"))",
        "((array (number) @n) (#eq? @n \"1\"))",
    ] {
        let query = Query::new(&language, pattern).unwrap();
        for (captures, limit) in [(false, u32::MAX), (true, u32::MAX), (false, 2), (true, 2)] {
            let reads = std::cell::RefCell::new(Vec::new());
            let provider = |node: tensor_syntax::Node<'_>| {
                reads.borrow_mut().push(node.byte_range());
                std::iter::once(&source.as_bytes()[node.byte_range()])
            };
            let mut cursor = QueryCursor::new();
            cursor.set_match_limit(limit);
            if captures {
                let mut rows = cursor.captures(&query, tree.root_node(), provider);
                assert!(reads.borrow().is_empty(), "construction read text");
                let (matched, index) = rows.next().unwrap();
                assert_eq!(matched.captures[*index].node.byte_range(), 6..7);
            } else {
                let mut rows = cursor.matches(&query, tree.root_node(), provider);
                assert!(reads.borrow().is_empty(), "construction read text");
                assert_eq!(rows.next().unwrap().captures[0].node.byte_range(), 6..7);
            }
            assert_eq!(
                *reads.borrow(),
                [6..7],
                "{pattern}, captures={captures}, limit={limit}"
            );
        }
    }
}

#[test]
fn subtype_queries_use_the_source_abi_relation_not_transitive_ancestry() {
    use tensor_syntax::QueryErrorKind::{NodeType, Structure, Syntax};
    let old = Language::named("json").unwrap();
    let value = old.id_for_node_kind("_value", true);
    assert!(old.node_kind_is_supertype(value));
    assert!(old.supertypes().is_empty() && old.subtypes_for_supertype(value).is_empty());
    assert!(Query::new(&old, "(_value/pair)").is_ok());

    let current = Language::RUST;
    for valid in [
        "(_expression/_literal)",
        "(_literal/integer_literal)",
        "(_type/primitive_type)",
    ] {
        Query::new(&current, valid).unwrap();
    }
    for (language, source, kind, offset, message) in [
        (
            &current,
            "(_expression/integer_literal)",
            Structure,
            0,
            "(_expression/integer_literal)\n^",
        ),
        (
            &current,
            "(identifier/no_such_kind)",
            Structure,
            0,
            "(identifier/no_such_kind)\n^",
        ),
        (&old, "(_value/)", Syntax, 8, "(_value/)\n        ^"),
        (&old, r#"(_value/"xxx")"#, NodeType, 8, r#""""#),
    ] {
        let error = Query::new(language, source).unwrap_err();
        assert_eq!(
            (error.kind, error.offset, &*error.message),
            (kind, offset, message),
            "{source}"
        );
    }
}

#[test]
fn partial_lookahead_name_iteration_preserves_the_remaining_symbols() {
    let language = Language::named("json").unwrap().activate().unwrap();
    let total = language.lookahead_iterator(0).unwrap().iter_names().count();
    assert!(total > 1);
    let mut iterator = language.lookahead_iterator(0).unwrap();
    assert_eq!(iterator.iter_names().take(1).count(), 1);
    assert!(iterator.current_symbol().is_some());
    assert_eq!(iterator.count(), total - 1);
}
#[test]
fn lookahead_includes_nonterminal_transitions() {
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse("fn sample() {}\n");
    let item = tree.root_node().named_child(0).unwrap();
    let entry = item.parse_state();
    let symbol = item.grammar_id();
    assert_ne!(
        language.next_state(entry, symbol),
        0,
        "the syntax transition exists"
    );
    let symbols = language
        .lookahead_iterator(entry)
        .unwrap()
        .collect::<Vec<_>>();
    assert!(
        symbols.contains(&symbol),
        "valid nonterminal transition is absent from lookahead"
    );
}

#[test]
fn leaf_states_follow_lookahead_across_reductions() {
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse("fn ab(x: i32) -> i32 { let y = x + 1; y }\n");
    let root = tree.root_node();

    for (previous, current, kind) in [
        (9..12, 12..13, ")"),
        (17..20, 21..22, "{"),
        (31..32, 33..34, "+"),
        (35..36, 36..37, ";"),
    ] {
        let previous = root
            .descendant_for_byte_range(previous.start, previous.end)
            .unwrap();
        let node = root
            .descendant_for_byte_range(current.start, current.end)
            .unwrap();
        assert_eq!(node.kind(), kind);
        let before_reductions = language.next_state(previous.parse_state(), previous.grammar_id());
        assert_ne!(before_reductions, 0);
        assert_eq!(node.parse_state(), before_reductions, "{kind}");
        assert_eq!(node.next_parse_state(), 0, "{kind}");
    }
}

#[test]
fn recovered_leaves_keep_the_public_state_that_acquired_the_lookahead() {
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse("fn ab() { let x = ; let y = 1 }\n");
    let root = tree.root_node();
    assert_eq!(
        root.to_sexp(),
        concat!(
            "(source_file (function_item name: (identifier) parameters: (parameters) ",
            "body: (block (let_declaration pattern: (identifier) (ERROR)) ",
            "(let_declaration pattern: (identifier) value: (integer_literal) (MISSING \";\")))))",
        )
    );
    for (range, kind, entry) in [(20..23, "let", 650), (26..27, "=", 2003)] {
        let leaf = root
            .descendant_for_byte_range(range.start, range.end)
            .unwrap();
        assert_eq!((leaf.byte_range(), leaf.kind()), (range, kind));
        assert_eq!(
            (leaf.parse_state(), leaf.next_parse_state()),
            (entry, 0),
            "{kind}"
        );
    }

    let tree = language.parse("fn f() { foo(1, 2; let z = 3; }\n");
    let root = tree.root_node();
    assert!(root.has_error());
    let leaf = root.descendant_for_byte_range(19, 22).unwrap();
    assert_eq!((leaf.byte_range(), leaf.kind()), (19..22, "let"));
    assert_eq!((leaf.parse_state(), leaf.next_parse_state()), (644, 0));
}

#[test]
fn uint32_coordinate_projection_matches_the_pinned_public_calls() {
    let high = u32::MAX as usize + 1;
    let source = "fn sample(value: i32) -> i32 { value + 1 }\n";
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse(source);
    let shifted = tree.root_node_with_offset(high + 7, Point::new(high + 2, high + 3));
    assert_eq!(shifted.byte_range(), 7..50);
    assert_eq!(shifted.start_position(), Point::new(2, 3));
    assert_eq!(shifted.end_position(), Point::new(3, 0));
    assert_eq!(
        tree.root_node()
            .named_descendant_for_byte_range(high + 3, high + 9)
            .unwrap()
            .byte_range(),
        3..9
    );
    let query = Query::new(&language, "(identifier) @name").unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(high + 3..high + 9);
    assert_eq!(
        cursor
            .matches(&query, tree.root_node(), source.as_bytes())
            .count(),
        1
    );
    let base = high + 99;
    let edit = tensor_syntax::InputEdit {
        start_byte: base + 3,
        old_end_byte: base + 5,
        new_end_byte: base + 9,
        start_position: Point::new(base, base + 3),
        old_end_position: Point::new(base, base + 5),
        new_end_position: Point::new(base + 1, 2),
    };
    let mut point = Point::new(base, base + 10);
    let mut byte = base + 10;
    edit.edit_point(&mut point, &mut byte);
    assert_eq!((point, byte), (Point::new(100, 7), 113));
}

#[test]
fn pinned_const_query_metadata_and_language_errors_compile_and_run() {
    const fn lengths(query: &Query) -> [usize; 5] {
        [
            query.capture_names().len(),
            query.capture_quantifiers(0).len(),
            query.property_predicates(0).len(),
            query.property_settings(0).len(),
            query.general_predicates(0).len(),
        ]
    }
    const fn captures(item: &tensor_syntax::QueryMatch<'_, '_>) -> usize {
        item.captures().len()
    }
    fn classify(error: tensor_syntax::LanguageError) -> Option<usize> {
        match error {
            tensor_syntax::LanguageError::Version(version) => Some(version),
            tensor_syntax::LanguageError::NotParseable => None,
        }
    }
    assert_eq!(classify(tensor_syntax::LanguageError::Version(0)), Some(0));
    assert_eq!(classify(tensor_syntax::LanguageError::NotParseable), None);
    assert_eq!(
        tensor_syntax::LanguageError::Version(0).to_string(),
        "Incompatible language version 0. Expected minimum 13, maximum 15"
    );
    assert_eq!(
        tensor_syntax::LanguageError::NotParseable.to_string(),
        "Language cannot be used for parsing."
    );
    let language = Language::named("json").unwrap();
    let query = {
        let text = String::from("(number) @value");
        Query::new(&language, &text).unwrap()
    };
    let retained = query.clone();
    drop(query);
    let query = retained.deep_clone();
    drop(retained);
    assert_eq!(lengths(&query), [1, 1, 0, 0, 0]);
    assert_eq!(query.capture_names(), &["value"]);
    let tree = language.parse("1");
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), b"1".as_slice());
    assert_eq!(captures(matches.next().unwrap()), 1);
}

#[test]
fn pinned_tree_cursor_exposes_depth_reset_and_navigation() {
    let tree = Language::RUST.parse("fn ab() { let x = 1; }");
    let root = tree.root_node();
    let mut cursor = root.walk();
    assert_eq!(cursor.depth(), 0);
    assert_eq!(cursor.descendant_index(), 0);
    assert!(cursor.goto_first_child());
    let function = cursor.node();
    assert_eq!(cursor.depth(), 1);
    assert_eq!(cursor.descendant_index(), 1);
    let child = cursor.goto_first_child_for_byte(1);
    assert_eq!(child, Some(0));
    assert_eq!(cursor.node().kind(), "fn");
    assert_eq!(cursor.depth(), 2);
    let mut reset = root.walk();
    reset.reset_to(&cursor);
    assert_eq!(reset.node(), cursor.node());
    assert_eq!(reset.depth(), cursor.depth());
    assert_eq!(reset.descendant_index(), cursor.descendant_index());
    cursor.reset(function);
    assert_eq!(cursor.depth(), 0);
    assert!(cursor.goto_last_child());
    assert_eq!(cursor.depth(), 1);
    assert!(cursor.goto_previous_sibling());
    let previous = cursor.node();
    assert_eq!(cursor.descendant_index(), 0);
    cursor.goto_descendant(0);
    assert_eq!(cursor.node(), previous, "equal tracked index does not move");
    assert!(cursor.goto_next_sibling());
    let block = cursor.node();
    let offset = cursor.descendant_index();
    cursor.goto_descendant(offset + 1);
    assert_eq!(cursor.node(), block.child(0).unwrap());
    cursor.reset(root);
    cursor.goto_descendant(1);
    assert_eq!(cursor.node(), function);
    // Reference 0.27.1 `goto_descendant` arms, measured through the dual
    // caller (rows `C.gd_root.*` and `C.gd_block.*`): an out-of-range target moves to
    // the root and index 0, and a target behind the cursor's tracked
    // descendant index leaves the observable position unchanged.
    cursor.goto_descendant(usize::MAX);
    assert_eq!(cursor.node(), root);
    assert_eq!(cursor.depth(), 0);
    assert_eq!(cursor.descendant_index(), 0);
}

/// Reference 0.27.1 reports the default included window as the whole u32
/// byte/point space, both before any `set_included_ranges` and after an empty
/// slice resets it. Rows `P.included_default` / `P.included_unlimited`.
#[test]
fn pinned_parser_included_ranges_report_the_whole_input_by_default() {
    let mut parser = super::parser_for(&Language::RUST.activate().unwrap());
    let whole = tensor_syntax::Range {
        start_byte: 0,
        end_byte: u32::MAX as usize,
        start_point: Point::new(0, 0),
        end_point: Point::new(u32::MAX as usize, u32::MAX as usize),
    };
    assert_eq!(parser.included_ranges(), vec![whole]);
    let window = tensor_syntax::Range {
        start_byte: 0,
        end_byte: 9,
        start_point: Point::new(0, 0),
        end_point: Point::new(0, 9),
    };
    assert!(parser.set_included_ranges(&[window]).is_ok());
    assert_eq!(parser.included_ranges(), vec![window]);
    assert!(parser.set_included_ranges(&[]).is_ok());
    assert_eq!(parser.included_ranges(), vec![whole]);
}

/// Reference 0.27.1 keeps a caller-declared window `start_point` as the origin
/// of every point inside that window and never reads a window's declared
/// `end_point`: `oracle/raw/tree/joined.ranges` reports 5:6 -> 7:2 where the
/// joined bytes alone say 0:1 -> 0:6, and `raw/tree/gaps.ranges` declares 1:0
/// for a window whose bytes end at 0:9.
#[test]
fn pinned_included_range_points_use_the_declared_window_origin() {
    fn window(
        start_byte: usize,
        end_byte: usize,
        start: (usize, usize),
        end: (usize, usize),
    ) -> tensor_syntax::Range {
        tensor_syntax::Range {
            start_byte,
            end_byte,
            start_point: Point::new(start.0, start.1),
            end_point: Point::new(end.0, end.1),
        }
    }
    let mut parser = super::parser_for(&Language::JSON.activate().unwrap());
    // `joined.ranges`: windows 1-2 and 4-6 of `[1, 22]` join to `122`, so the
    // one number spans both windows at the caller's declared coordinates.
    parser
        .set_included_ranges(&[window(1, 2, (5, 6), (5, 7)), window(4, 6, (7, 0), (7, 2))])
        .unwrap();
    let joined = parser.parse("[1, 22]", None).unwrap();
    let root = joined.root_node();
    assert_eq!(root.to_sexp(), "(document (number))");
    assert_eq!((root.start_byte(), root.end_byte()), (1, 6));
    assert_eq!(
        (root.start_position().row, root.start_position().column),
        (5, 6)
    );
    assert_eq!(
        (root.end_position().row, root.end_position().column),
        (7, 2)
    );
    let number = joined.nodes_of_kind("number")[0];
    assert_eq!((number.start_byte(), number.end_byte()), (1, 6));
    assert_eq!(
        (number.start_position().row, number.start_position().column),
        (5, 6)
    );
    assert_eq!(
        (number.end_position().row, number.end_position().column),
        (7, 2)
    );

    // Rows accumulate inside one window from its declared origin, and that
    // window's declared end (0:0) is ignored: the reference reads 2:3 -> 3:9
    // for the file and 3:0 for the second statement.
    let mut parser = super::parser_for(&Language::RUST.activate().unwrap());
    parser
        .set_included_ranges(&[window(0, 19, (2, 3), (0, 0))])
        .unwrap();
    let spanned = parser.parse("fn a() {}\nfn b() {}\n", None).unwrap();
    let root = spanned.root_node();
    assert_eq!((root.start_byte(), root.end_byte()), (0, 19));
    assert_eq!(
        (root.start_position().row, root.start_position().column),
        (2, 3)
    );
    assert_eq!(
        (root.end_position().row, root.end_position().column),
        (3, 9)
    );
    let second = root.named_child(1).expect("second statement");
    assert_eq!((second.start_byte(), second.end_byte()), (10, 19));
    assert_eq!(
        (second.start_position().row, second.start_position().column),
        (3, 0)
    );
}

#[test]
fn pinned_predicates_inside_an_alternation_apply_to_the_whole_pattern() {
    // The reference accepts a predicate as an alternation member and applies it
    // to the pattern; an arm that leaves the capture unbound still matches.
    let source = "// note\n/// doc\n/* b */\nfn a() {}\n";
    let language = Language::RUST.activate().unwrap();
    let tree = language.parse(source);
    let query = Query::new(
        &language,
        r#"[(line_comment) @line (block_comment) (#not-match? @line "^///")] @comment"#,
    )
    .expect("a predicate is a valid alternation member");
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), source.as_bytes());
    let mut seen = Vec::new();
    while let Some(found) = matches.next() {
        let mut captures: Vec<_> = found
            .captures
            .iter()
            .map(|c| {
                (
                    names[c.index as usize],
                    c.node.kind(),
                    c.node.start_byte(),
                    c.node.end_byte(),
                )
            })
            .collect();
        captures.sort_unstable();
        seen.push(captures);
    }
    assert_eq!(
        seen,
        vec![
            vec![
                ("comment", "line_comment", 0, 7),
                ("line", "line_comment", 0, 7),
            ],
            vec![("comment", "block_comment", 16, 23)],
        ]
    );
}

/// Reference 0.27.1 `Parser::parse` takes `impl AsRef<[u8]>`; the native
/// `Language::parse` door takes the same bytes, so a program that parses bytes
/// compiles unchanged and observes one tree through both doors, with byte (not
/// character) offsets across multi-byte source. Mutants: a `&str`-only door
/// (the test stops compiling), and any character-indexed or re-encoded path
/// (the offsets below move).
#[test]
fn native_parse_takes_the_same_bytes_as_the_reference_parser() {
    let language = Language::RUST.activate().unwrap();
    let source: &[u8] = "// caf\u{e9} \u{2192} ok\nfn main() {}\n".as_bytes();
    let mut parser = super::parser_for(&language);
    let reference = parser.parse(source, None).unwrap();
    let owned: Vec<u8> = source.to_vec();
    for native in [language.parse(source), language.parse(&owned)] {
        assert_eq!(
            native.root_node().to_sexp(),
            reference.root_node().to_sexp()
        );
        assert_eq!(native.root_node().end_byte(), 29);
        let function = native.root_node().named_child(1).unwrap();
        assert_eq!(function.kind(), "function_item");
        assert_eq!(function.start_byte(), 16);
        assert_eq!(function.end_byte(), 28);
    }
}
