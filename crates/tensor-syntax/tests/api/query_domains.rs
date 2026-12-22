//! Query text domains on encoded and windowed trees: predicates and cursor
//! ranges stay in the caller's original byte coordinates.
use tensor_syntax::{
    CaptureQuantifier, Language, Point, Query, QueryCursor, Range, StreamingIterator,
};

#[test]
#[allow(clippy::too_many_lines)]
fn standalone_directives_and_cursor_windows_follow_the_reference() {
    // Reference pins (ta-query-observer on tree-sitter 0.27.1): a pattern whose
    // whole body is a directive is unrooted, keeps a zero quantifier for every
    // capture name, and still emits one capture-free match per visited node
    // after that node's rooted matches, skipping ERROR subtrees. A reversed
    // cursor window is unrestricted while an empty window at a node boundary
    // selects only the nodes that strictly contain it.
    let mut parser = super::parser_for(&Language::JSON);
    let source = r#"{"a":1}"#;
    let tree = parser.parse(source, None).expect("json tree");
    let query = Query::new(&tree.language(), "(object) @o\n(#set! role \"x\")\n").unwrap();
    assert_eq!(query.pattern_count(), 2);
    assert!(query.is_pattern_rooted(0));
    assert!(!query.is_pattern_rooted(1));
    assert_eq!(
        query.capture_quantifiers(1),
        &[CaptureQuantifier::Zero][..],
        "a directive pattern never captures"
    );
    assert_eq!(&*query.property_settings(1)[0].key, "role");
    assert_eq!(
        query.property_settings(1)[0].value.as_deref(),
        Some("x"),
        "#set! stays a property setting, not a general predicate"
    );
    assert!(query.general_predicates(1).is_empty());
    let ordered: Vec<_> = QueryCursor::new()
        .matches(&query, tree.root_node(), source)
        .map_deref(|found| (found.pattern_index, found.captures.len()))
        .collect();
    assert_eq!(ordered.len(), 12, "eleven nodes plus the object match");
    assert_eq!(ordered[0], (1, 0), "the directive follows its own node");
    assert_eq!(ordered[1], (0, 1));
    // Reference (`ta-query-observer json --bytes 3 4`): a window that selects
    // only the closing quote still yields all 12 matches, so an iterator window
    // must not drop directive matches.
    let mut window = QueryCursor::new();
    let mut retained = window.matches(&query, tree.root_node(), source);
    retained.set_byte_range(3..4);
    assert_eq!(
        retained.count(),
        12,
        "an iterator window keeps directive matches"
    );

    let damaged = "[1,,2]";
    let damaged_tree = parser.parse(damaged, None).expect("damaged json tree");
    let directive = Query::new(&damaged_tree.language(), "(#set! role \"x\")").unwrap();
    assert!(!directive.is_pattern_rooted(0));
    assert_eq!(
        QueryCursor::new()
            .matches(&directive, damaged_tree.root_node(), damaged)
            .count(),
        7,
        "nine nodes minus the ERROR node and its one child"
    );

    let array = "[1,2,3]";
    let array_tree = parser.parse(array, None).expect("json tree");
    let numbers = Query::new(&array_tree.language(), "(number) @n").unwrap();
    let spans = |cursor: &mut QueryCursor| -> Vec<_> {
        cursor
            .matches(&numbers, array_tree.root_node(), array)
            .map(|found| found.captures[0].node.byte_range())
            .cloned()
            .collect()
    };
    let mut reversed = QueryCursor::new();
    reversed.set_byte_range(6..5);
    assert_eq!(
        spans(&mut reversed),
        [1..2, 3..4, 5..6],
        "a reversed window is unrestricted"
    );
    let mut empty = QueryCursor::new();
    empty.set_byte_range(5..5);
    assert!(
        spans(&mut empty).is_empty(),
        "an empty window at a number's start does not select it"
    );
    // Reference (tree-sitter 0.27.1): `2..2` inside `[123]` still selects the
    // enclosing nodes, with or without a match limit, by bytes and by points.
    let digits = "[123]";
    let digits_tree = parser.parse(digits, None).expect("json tree");
    let nodes = Query::new(&digits_tree.language(), "(_) @n").unwrap();
    for (at, expected) in [
        (1, &["document", "array"][..]),
        (2, &["document", "array", "number"][..]),
        (3, &["document", "array", "number"][..]),
        (4, &["document", "array"][..]),
        (5, &[][..]),
    ] {
        for limit in [None, Some(64)] {
            for points in [false, true] {
                let mut cursor = QueryCursor::new();
                if let Some(limit) = limit {
                    cursor.set_match_limit(limit);
                }
                if points {
                    cursor.set_point_range(Point::new(0, at)..Point::new(0, at));
                } else {
                    cursor.set_byte_range(at..at);
                }
                let kinds: Vec<_> = cursor
                    .matches(&nodes, digits_tree.root_node(), digits)
                    .map_deref(|found| found.captures[0].node.kind().to_owned())
                    .collect();
                assert_eq!(kinds, expected, "at {at}, limit {limit:?}, points {points}");
            }
        }
    }
    let array_directive = Query::new(&array_tree.language(), r#"(#set! role "x")"#).unwrap();
    for (range, count) in [(6..5, 9), (0..1, 5), (3..4, 7), (6..7, 5), (7..8, 1)] {
        let mut bytes = QueryCursor::new();
        bytes.set_byte_range(range.clone());
        assert_eq!(
            bytes
                .matches(&array_directive, array_tree.root_node(), array)
                .count(),
            count,
            "bytes {range:?}"
        );
        let mut points = QueryCursor::new();
        points.set_point_range(
            tensor_syntax::Point::new(0, range.start)..tensor_syntax::Point::new(0, range.end),
        );
        assert_eq!(
            points
                .matches(&array_directive, array_tree.root_node(), array)
                .count(),
            count,
            "points {range:?}"
        );
    }
    // Standalone repeated values have no public list node. Descending through
    // its balanced hidden branches visits siblings even outside the window.
    for (source, expected) in [
        ("1 2 3 4 5", &[4, 4, 4, 4, 2][..]),
        ("1 2 3 4 5 6", &[5, 5, 3, 4, 4, 2][..]),
    ] {
        let tree = parser.parse(source, None).unwrap();
        for (n, &expected) in expected.iter().enumerate() {
            let mut cursor = QueryCursor::new();
            cursor.set_byte_range(2 * n..2 * n + 1);
            assert_eq!(
                cursor
                    .matches(&array_directive, tree.root_node(), source)
                    .count(),
                expected,
                "{source} item {n}"
            );
        }
    }

    // Missing closing bracket at 2..2 has parent `array` (0..2) which does not
    // intersect 2..3; both local and whole-tree scopes must return 0 `]` captures.
    let unclosed = "[1";
    let unclosed_tree = parser.parse(unclosed, None).expect("unclosed json array");
    for source_query in [r#""]" @c"#, "\"]\" @c\n(#set! k \"v\")\n"] {
        let q = Query::new(&unclosed_tree.language(), source_query).unwrap();
        let mut cursor = QueryCursor::new();
        cursor.set_byte_range(2..3);
        let captures: Vec<_> = cursor
            .captures(&q, unclosed_tree.root_node(), unclosed)
            .map_deref(|(m, i)| m.captures()[*i].node.kind())
            .collect();
        assert!(
            captures.is_empty(),
            "expected 0 `]` captures for {source_query:?}, got {captures:?}"
        );
    }
}

#[test]
fn declared_range_origins_preserve_point_descendant_and_query_windows() {
    let source = "[12345,6]";
    let mut parser = super::parser_for(&Language::JSON);
    parser
        .set_included_ranges(&[
            Range {
                start_byte: 0,
                end_byte: 6,
                start_point: Point::new(0, 0),
                end_point: Point::new(0, 1),
            },
            Range {
                start_byte: 6,
                end_byte: 9,
                start_point: Point::new(0, 1),
                end_point: Point::new(0, 4),
            },
        ])
        .unwrap();
    let tree = parser.parse(source, None).expect("windowed json");
    let array = tree.root_node().named_child(0).expect("array");
    let first_num = array.named_child(0).expect("first number");
    assert_eq!(first_num.kind(), "number");
    assert_eq!(first_num.byte_range(), 1..6);

    let d = array
        .descendant_for_point_range(Point::new(0, 3), Point::new(0, 4))
        .expect("descendant");
    assert_eq!(d.id(), first_num.id(), "point descendant must return first number, not `]`");

    let nd = array
        .named_descendant_for_point_range(Point::new(0, 3), Point::new(0, 4))
        .expect("named descendant");
    assert_eq!(nd.id(), first_num.id(), "named point descendant must return first number");

    for q_src in ["(number) @n", "(number) @n\n(#set! k \"v\")\n"] {
        let query = Query::new(&tree.language(), q_src).unwrap();
        let mut cursor = QueryCursor::new();
        cursor.set_point_range(Point::new(0, 5)..Point::new(0, 6));
        let found: Vec<_> = cursor
            .captures(&query, tree.root_node(), source)
            .map_deref(|(m, i)| m.captures()[*i].node.byte_range())
            .collect();
        assert_eq!(
            found,
            vec![1..6],
            "point window 0:5..0:6 must return first number for {q_src:?}"
        );
    }
}

#[test]
fn match_limit_exceeded_parity_across_local_and_whole_scopes() {
    let source = "[1]";
    let mut parser = super::parser_for(&Language::JSON);
    let tree = parser.parse(source, None).expect("json");
    for q_src in [
        "(number) @a\n(number) @b\n",
        "(number) @a\n(number) @b\n(#set! k \"v\")\n",
    ] {
        let query = Query::new(&tree.language(), q_src).unwrap();
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(1);
        cursor.set_byte_range(0..1);
        let number_captures: usize = cursor
            .captures(&query, tree.root_node(), source)
            .count();
        assert_eq!(number_captures, 0, "no captures inside 0..1 for {q_src:?}");
        assert!(
            cursor.did_exceed_match_limit(),
            "did_exceed_match_limit() must be true for {q_src:?}"
        );
    }
}

fn large_json_array_source(elems: usize) -> String {
    let mut source = String::with_capacity(elems * 2 + 2);
    source.push('[');
    for i in 0..elems {
        if i > 0 {
            source.push(',');
        }
        source.push('1');
    }
    source.push(']');
    source
}

#[test]
fn navigation_correctness_on_large_array() {
    let source = large_json_array_source(20_000);
    let mut parser = super::parser_for(&Language::JSON);
    let tree = parser.parse(&source, None).expect("20k json array");

    let mut expected_preorder = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        expected_preorder.push(node.id());
        let mut children = Vec::with_capacity(usize::try_from(node.child_count()).unwrap());
        for i in 0..node.child_count() {
            if let Some(c) = node.child(i) {
                children.push(c);
            }
        }
        for c in children.into_iter().rev() {
            stack.push(c);
        }
    }

    let mut cursor = tree.walk();
    let mut cursor_preorder = Vec::with_capacity(expected_preorder.len());
    loop {
        assert_eq!(
            cursor.descendant_index(),
            cursor_preorder.len(),
            "descendant_index mismatch"
        );
        cursor_preorder.push(cursor.node().id());
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        let mut done = false;
        loop {
            if !cursor.goto_parent() {
                done = true;
                break;
            }
            if cursor.goto_next_sibling() {
                break;
            }
        }
        if done {
            break;
        }
    }
    assert_eq!(cursor_preorder, expected_preorder);

    let array = tree.root_node().named_child(0).expect("array");
    let direct_children: Vec<_> = (0..array.child_count())
        .map(|i| array.child(i).unwrap().id())
        .collect();
    let mut forward = Vec::with_capacity(direct_children.len());
    let mut cur = array.child(0);
    while let Some(n) = cur {
        forward.push(n.id());
        cur = n.next_sibling();
    }
    assert_eq!(forward, direct_children);

    let mut backward = Vec::with_capacity(direct_children.len());
    let mut cur = array.child(array.child_count() - 1);
    while let Some(n) = cur {
        backward.push(n.id());
        cur = n.prev_sibling();
    }
    backward.reverse();
    assert_eq!(backward, direct_children);
}

#[test]
fn ranged_query_correctness_on_large_array() {
    let elems = 20_000_usize;
    let source = large_json_array_source(elems);
    let mut parser = super::parser_for(&Language::JSON);
    let tree = parser.parse(&source, None).expect("20k json array");

    let query = Query::new(&tree.language(), "(number) @n").unwrap();
    let all_numbers: Vec<_> = QueryCursor::new()
        .captures(&query, tree.root_node(), &source)
        .map_deref(|(m, i)| {
            let n = m.captures()[*i].node;
            (n.byte_range(), n.start_position(), n.end_position())
        })
        .collect();
    assert_eq!(all_numbers.len(), elems);

    for window in [0..10, 10_000..10_020, 39_990..40_002] {
        let expected_bytes: Vec<_> = all_numbers
            .iter()
            .filter(|(r, _, _)| r.end > window.start && r.start < window.end)
            .map(|(r, _, _)| r.clone())
            .collect();
        let mut qc = QueryCursor::new();
        qc.set_byte_range(window.clone());
        let got_bytes: Vec<_> = qc
            .captures(&query, tree.root_node(), &source)
            .map_deref(|(m, i)| m.captures()[*i].node.byte_range())
            .collect();
        assert_eq!(got_bytes, expected_bytes, "byte window {window:?}");

        let p_start = Point::new(0, window.start);
        let p_end = Point::new(0, window.end);
        let expected_points: Vec<_> = all_numbers
            .iter()
            .filter(|(_, sp, ep)| *ep > p_start && *sp < p_end)
            .map(|(r, _, _)| r.clone())
            .collect();
        let mut qp = QueryCursor::new();
        qp.set_point_range(p_start..p_end);
        let got_points: Vec<_> = qp
            .captures(&query, tree.root_node(), &source)
            .map_deref(|(m, i)| m.captures()[*i].node.byte_range())
            .collect();
        assert_eq!(got_points, expected_points, "point window {p_start:?}..{p_end:?}");
    }
}

#[test]
fn query_capture_pause_releases_an_undecided_list_without_exceeding_the_limit() {
    let source = "fn f(a: T, b: T) { g(a, b); g(b, a); }\nfn h(c: T) { g(c, c); }\n";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    let root = tree.root_node();
    let identifiers = [3, 5, 11, 19, 21, 24, 28, 30, 33, 42, 44, 52, 54, 57];
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(2);
    for pattern in [
        "(call_expression function: (identifier) @callee arguments: (arguments (identifier) @arg (identifier) @arg)) @call",
        "(function_item name: (identifier) @name parameters: (parameters (parameter)+ @param) body: (block . (expression_statement)+ @stmt)) @fn",
        "(function_item name: (identifier) @name parameters: (parameters . (parameter (identifier) @arg type: (primitive_type))) body: (block)) @fn",
    ] {
        let query = Query::new(&tree.language(), &format!("{pattern}\n(identifier) @id")).unwrap();
        for captures in [false, true] {
            let rows: Vec<_> = if captures {
                cursor
                    .captures(&query, root, source)
                    .map_deref(|(m, i)| {
                        (m.id(), m.pattern_index, m.captures()[*i].node.start_byte())
                    })
                    .collect()
            } else {
                cursor
                    .matches(&query, root, source)
                    .map_deref(|m| (m.id(), m.pattern_index, m.captures()[0].node.start_byte()))
                    .collect()
            };
            assert_eq!(
                rows,
                identifiers
                    .iter()
                    .enumerate()
                    .map(|(id, &byte)| (u32::try_from(id).unwrap(), 1, byte))
                    .collect::<Vec<_>>(),
                "{pattern}"
            );
            assert_eq!(cursor.did_exceed_match_limit(), !captures, "{pattern}");
        }
    }

    for (fields, exceeded) in [
        ("(identifier) @f (arguments) @args", true),
        (
            "function: (identifier) @f arguments: (arguments) @args",
            false,
        ),
    ] {
        let query = Query::new(
            &tree.language(),
            &format!("(call_expression {fields}) @call\n(identifier) @id"),
        )
        .unwrap();
        let captures: Vec<_> = cursor
            .captures(&query, root, source)
            .map_deref(|(m, _)| m.pattern_index)
            .collect();
        assert_eq!(captures.iter().filter(|&&pattern| pattern == 0).count(), 9);
        assert_eq!(
            captures.iter().filter(|&&pattern| pattern == 1).count(),
            identifiers.len()
        );
        assert_eq!(cursor.did_exceed_match_limit(), exceeded, "{fields}");
    }
}

#[test]
fn finite_queries_keep_the_owner_while_entering_a_required_field_body() {
    let source = "fn f(a: T, b: T) { g(a,b); }";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    let root = tree.root_node();
    let body = "(call_expression function: (identifier) @f arguments: (arguments (identifier) @arg (identifier) @arg)) @root";
    let mut cursor = QueryCursor::new();
    for competing in [false, true] {
        let query = Query::new(
            &tree.language(),
            &format!(
                "{body}{}",
                if competing { "\n(identifier) @id" } else { "" }
            ),
        )
        .unwrap();
        check_required_field_paths(&mut cursor, &query, root, source, competing);
    }
}

fn check_required_field_paths(
    cursor: &mut QueryCursor,
    query: &Query,
    root: tensor_syntax::Node<'_>,
    source: &str,
    competing: bool,
) {
    for (limit, exceeded_solo, exceeded_competing) in [
        (1, true, true),
        (2, true, false),
        (3, true, true),
        (4, false, true),
    ] {
        cursor.set_match_limit(limit);
        let rows: Vec<_> = cursor
            .captures(query, root, source)
            .map_deref(|(m, i)| {
                let capture = &m.captures()[*i];
                (capture.index, capture.node.start_byte())
            })
            .collect();
        let (expected, exceeded): (&[_], _) = if competing {
            (
                &[(3, 3), (3, 5), (3, 11), (3, 19), (3, 21), (3, 23)],
                exceeded_competing,
            )
        } else {
            (&[(2, 19), (0, 19), (1, 21), (1, 23)], exceeded_solo)
        };
        assert_eq!(rows, expected, "limit {limit}, competing {competing}");
        assert_eq!(
            cursor.did_exceed_match_limit(),
            exceeded,
            "limit {limit}, competing {competing}"
        );

        let rows: Vec<_> = cursor
            .matches(query, root, source)
            .map_deref(|m| {
                (
                    m.pattern_index,
                    m.captures()
                        .iter()
                        .map(|c| (c.index, c.node.start_byte()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let expected = required_field_match_rows(competing, limit);
        assert_eq!(rows, expected, "limit {limit}, competing {competing}");
        assert_eq!(cursor.did_exceed_match_limit(), competing || exceeded_solo);
    }
}

fn required_field_match_rows(competing: bool, limit: u32) -> Vec<(usize, Vec<(u32, usize)>)> {
    let nested = (0, vec![(2, 19), (0, 19), (1, 21), (1, 23)]);
    if !competing {
        return vec![nested];
    }
    let mut expected: Vec<_> = [3, 5, 11, 19, 21, 23]
        .map(|byte| (1, vec![(3, byte)]))
        .into();
    if limit >= 3 {
        expected.insert(expected.len() - 1, nested);
    }
    expected
}

#[test]
fn nested_query_retains_capture_tail_and_does_not_retry_a_capture_free_body() {
    let source = "fn f() { take(g(1), g(x), x, y); take(g(2)); }";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    let root = tree.root_node();
    let pattern = "(call_expression arguments: (arguments (call_expression arguments: (arguments (integer_literal))) (identifier) @tail)) @outer";
    let query = Query::new(&tree.language(), pattern).unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(2);
    let rows: Vec<_> = cursor
        .captures(&query, root, source)
        .map_deref(|(m, i)| (m.id(), *i, m.captures()[*i].node.byte_range()))
        .collect();
    assert_eq!(rows, [(0, 0, 9..31), (0, 1, 26..27)]);
    assert!(cursor.did_exceed_match_limit());

    cursor.set_match_limit(u32::MAX);
    for (capture, expected) in [("", None), (" @inner", Some(22..23))] {
        let pattern = format!(
            "(call_expression arguments: (arguments (call_expression arguments: (arguments (identifier){capture})))) @outer"
        );
        let query = Query::new(&tree.language(), &pattern).unwrap();
        let rows: Vec<_> = cursor
            .matches(&query, root, source)
            .map_deref(|m| m.captures().last().unwrap().node.byte_range())
            .collect();
        assert_eq!(rows, expected.into_iter().collect::<Vec<_>>(), "{pattern}");
        assert!(!cursor.did_exceed_match_limit());
    }
}

#[test]
fn overlapping_queries_expose_the_current_capture_list() {
    let source = "fn f() { take(g(1), g(x), x, y); take(g(2)); }";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    let linear = "(call_expression function: (identifier) @f arguments: (arguments) @args) @root";
    let nested = "(call_expression arguments: (arguments (call_expression))) @other";
    for (limit, reversed, outer_pattern, outer_width) in [
        (2, true, 1, 2),
        (4, true, 0, 1),
        (4, false, 0, 2),
        (u32::MAX, false, 0, 2),
    ] {
        let (first, second) = if reversed {
            (nested, linear)
        } else {
            (linear, nested)
        };
        let query = Query::new(
            &tree.language(),
            &format!("{first}\n{second}\n(identifier) @id"),
        )
        .unwrap();
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(limit);
        let rows: Vec<_> = cursor
            .captures(&query, tree.root_node(), source)
            .map_deref(|(m, i)| {
                (
                    m.id(),
                    m.pattern_index,
                    *i,
                    m.captures()[*i].node.start_byte(),
                    m.captures().len(),
                )
            })
            .collect();
        assert_eq!(
            rows[1],
            (1, outer_pattern, 0, 9, outer_width),
            "limit {limit}, reversed {reversed}"
        );
        if limit == 4 && !reversed {
            assert_eq!(rows[3], (2, 1, 0, 9, 1));
        }
        if limit == u32::MAX {
            assert_eq!(rows[6], (4, 0, 0, 14, 2));
        }
    }
}

#[test]
fn intervening_leaf_does_not_release_a_competing_nested_capture_list() {
    let source = "fn f() { take(x, g(1), y); }";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    let linear = "(call_expression function: (identifier) @f arguments: (arguments) @args) @root";
    let nested = "(call_expression arguments: (arguments (call_expression))) @other";
    let reversed = Query::new(
        &tree.language(),
        &format!("{nested}\n{linear}\n(identifier) @id"),
    )
    .unwrap();
    let query = Query::new(
        &tree.language(),
        &format!("{linear}\n{nested}\n(identifier) @id"),
    )
    .unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(4);
    for (query, pulls, exceeded) in [
        (&reversed, 1, false),
        (&reversed, 2, true),
        (&query, 3, false),
        (&query, 4, true),
    ] {
        assert_capture_pressure(&mut cursor, query, &tree, source, pulls, exceeded);
    }
    assert_intervening_leaf_rows(&mut cursor, &tree, source, &query, &reversed);

    let source = "fn f() { g(0); g(1); g(2); }";
    let tree = parser.parse(source, None).unwrap();
    cursor.set_match_limit(6);
    for (query, pressure_at) in [(&query, 8), (&reversed, 6)] {
        for (pulls, exceeded) in [(pressure_at - 1, false), (pressure_at, true)] {
            assert_capture_pressure(&mut cursor, query, &tree, source, pulls, exceeded);
        }
    }
}

fn assert_capture_pressure(
    cursor: &mut QueryCursor,
    query: &Query,
    tree: &tensor_syntax::Tree,
    source: &str,
    pulls: usize,
    exceeded: bool,
) {
    let mut stream = cursor.captures(query, tree.root_node(), source);
    for _ in 0..pulls {
        assert!(stream.next().is_some());
    }
    drop(stream);
    assert_eq!(
        cursor.did_exceed_match_limit(),
        exceeded,
        "after {pulls} pulls"
    );
}

fn assert_intervening_leaf_rows(
    cursor: &mut QueryCursor,
    tree: &tensor_syntax::Tree,
    source: &str,
    query: &Query,
    reversed: &Query,
) {
    let captures: Vec<_> = cursor
        .captures(query, tree.root_node(), source)
        .map_deref(|(m, i)| (m.pattern_index, m.captures()[*i].node.start_byte()))
        .collect();
    assert_eq!(
        captures,
        [
            (2, 3),
            (0, 9),
            (0, 9),
            (2, 9),
            (0, 13),
            (2, 14),
            (2, 17),
            (2, 23)
        ]
    );
    assert!(cursor.did_exceed_match_limit());
    let captures: Vec<_> = cursor
        .captures(reversed, tree.root_node(), source)
        .map_deref(|(m, i)| {
            (
                m.id(),
                m.pattern_index,
                *i,
                m.captures().len(),
                m.captures()[*i].node.start_byte(),
            )
        })
        .collect();
    assert_eq!(
        captures,
        [
            (0, 2, 0, 1, 3),
            (1, 1, 0, 3, 9),
            (1, 1, 1, 3, 9),
            (2, 2, 0, 1, 9),
            (1, 1, 2, 3, 13),
            (3, 2, 0, 1, 14),
            (4, 1, 0, 2, 17),
            (4, 1, 1, 2, 17),
            (4, 1, 2, 3, 18),
            (5, 2, 0, 1, 23),
        ]
    );
    cursor.set_match_limit(3);
    let captures: Vec<_> = cursor
        .captures(reversed, tree.root_node(), source)
        .map_deref(|(m, i)| (m.pattern_index, *i, m.captures().len()))
        .collect();
    assert_eq!(&captures[1..3], &[(1, 0, 3), (1, 1, 3)]);
    assert!(!cursor.did_exceed_match_limit());

    cursor.set_match_limit(5);
    for (query, expected) in [
        (query, &[(0, 9), (1, 9)][..]),
        (reversed, &[(0, 9), (1, 9), (1, 17)][..]),
    ] {
        let roots: Vec<_> = cursor
            .captures(query, tree.root_node(), source)
            .map_deref(|(m, i)| (m.pattern_index, *i, m.captures()[*i].node.start_byte()))
            .filter_map(|(pattern, index, byte)| {
                (index == 0 && pattern < 2).then_some((pattern, byte))
            })
            .collect();
        assert_eq!(roots, expected);
        assert!(cursor.did_exceed_match_limit());
    }
}

#[test]
fn finite_nested_anchors_and_optional_bodies_spend_lists_on_live_paths() {
    let source = "fn f() { take(g(1), g(x), x, y); take(g(2)); }";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    assert_nested_body_limits(&tree, source);
    let optional = nested_body_query(&tree, "", "?");
    let anchored = nested_body_query(&tree, ". ", "");
    assert_nested_body_capture_pressure(&mut parser, &anchored, &optional);
    assert_optional_body_backtracking(&mut parser, &optional);
    assert_optional_body_tail_limits(&mut parser, &optional);
}

fn nested_body_query(tree: &tensor_syntax::Tree, anchor: &str, quantifier: &str) -> Query {
    Query::new(&tree.language(), &format!(
        "(call_expression arguments: (arguments {anchor}(call_expression arguments: (arguments (integer_literal))){quantifier} (identifier) @tail)) @outer"
    )).unwrap()
}

fn match_tail_bytes(
    cursor: &mut QueryCursor,
    query: &Query,
    tree: &tensor_syntax::Tree,
    source: &str,
) -> Vec<usize> {
    cursor
        .matches(query, tree.root_node(), source)
        .map_deref(|m| m.captures()[1].node.start_byte())
        .collect()
}

fn capture_tail_bytes(
    cursor: &mut QueryCursor,
    query: &Query,
    tree: &tensor_syntax::Tree,
    source: &str,
) -> Vec<usize> {
    cursor
        .captures(query, tree.root_node(), source)
        .map_deref(|(m, i)| (*i, m.captures()[*i].node.start_byte()))
        .filter_map(|(index, byte)| (index == 1).then_some(byte))
        .collect()
}

fn assert_nested_body_limits(tree: &tensor_syntax::Tree, source: &str) {
    for (anchor, quantifier, limit, match_tails, capture_tails, match_limit, capture_limit) in [
        (". ", "", 2, &[26, 29][..], &[26][..], false, true),
        (". ", "", 4, &[26, 29][..], &[26, 29][..], false, false),
        ("", "?", 2, &[22][..], &[22][..], true, true),
        ("", "?", 4, &[22, 26, 29][..], &[22][..], false, true),
    ] {
        let query = nested_body_query(tree, anchor, quantifier);
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(limit);
        let matches = match_tail_bytes(&mut cursor, &query, tree, source);
        assert_eq!(
            matches, match_tails,
            "limit {limit}, anchor {anchor:?}, optional {quantifier:?}"
        );
        assert_eq!(cursor.did_exceed_match_limit(), match_limit);
        let tails = capture_tail_bytes(&mut cursor, &query, tree, source);
        assert_eq!(
            tails, capture_tails,
            "limit {limit}, anchor {anchor:?}, optional {quantifier:?}"
        );
        assert_eq!(cursor.did_exceed_match_limit(), capture_limit);
    }
}

fn assert_nested_body_capture_pressure(
    parser: &mut tensor_syntax::Parser,
    anchored: &Query,
    optional: &Query,
) {
    for (query, limit, first) in [(anchored, 2, 26), (optional, 4, 22)] {
        for (source, exceeded) in [
            ("fn f() { take(g(1), g(x), y, x, z); }", false),
            ("fn f() { take(g(1), g(x), y, x, z); take(g(2)); }", true),
        ] {
            let tree = parser.parse(source, None).unwrap();
            let mut cursor = QueryCursor::new();
            cursor.set_match_limit(limit);
            let mut captures = cursor.captures(query, tree.root_node(), source);
            assert_eq!(
                captures.next().unwrap().0.captures()[1].node.start_byte(),
                first
            );
            drop(captures);
            assert_eq!(cursor.did_exceed_match_limit(), exceeded, "{source}");
        }
    }
}

fn assert_optional_body_backtracking(parser: &mut tensor_syntax::Parser, optional: &Query) {
    let source = "fn f() { take(g(x), g(1), x, y); }";
    let tree = parser.parse(source, None).unwrap();
    let mut cursor = QueryCursor::new();
    cursor.set_match_limit(4);
    let mut matches = cursor.matches(optional, tree.root_node(), source);
    assert_eq!(matches.next().unwrap().captures()[1].node.start_byte(), 16);
    drop(matches);
    assert!(cursor.did_exceed_match_limit());
    let tails = match_tail_bytes(&mut cursor, optional, &tree, source);
    assert_eq!(tails, [16, 26, 29]);
    cursor.set_match_limit(5);
    let tails = match_tail_bytes(&mut cursor, optional, &tree, source);
    assert_eq!(tails, [16, 26, 29]);
    assert!(!cursor.did_exceed_match_limit());

    let source = "fn f() { take(x, g(1), y); }";
    let tree = parser.parse(source, None).unwrap();
    cursor.set_match_limit(3);
    let mut matches = cursor.matches(optional, tree.root_node(), source);
    assert_eq!(matches.next().unwrap().captures()[1].node.start_byte(), 14);
    drop(matches);
    assert!(!cursor.did_exceed_match_limit());

    cursor.set_match_limit(4);
    let source = "fn f() { take(1, x, g(1), y, z); }";
    let tree = parser.parse(source, None).unwrap();
    let captures: Vec<_> = cursor
        .captures(optional, tree.root_node(), source)
        .map_deref(|(m, i)| (m.id(), *i, m.captures()[1].node.start_byte()))
        .collect();
    assert_eq!(
        captures,
        [
            (0, 0, 17),
            (1, 0, 26),
            (2, 0, 29),
            (0, 1, 17),
            (1, 1, 26),
            (2, 1, 29)
        ]
    );
    assert!(cursor.did_exceed_match_limit());

    let source = "fn f() { take(g(g(1)), g(2), x); }";
    let tree = parser.parse(source, None).unwrap();
    for (limit, exceeded) in [(5, true), (6, false)] {
        cursor.set_match_limit(limit);
        let matches = match_tail_bytes(&mut cursor, optional, &tree, source);
        assert_eq!(matches, [29]);
        assert_eq!(cursor.did_exceed_match_limit(), exceeded);
        let captures: Vec<_> = cursor
            .captures(optional, tree.root_node(), source)
            .map_deref(|(m, i)| (*i, m.captures()[1].node.start_byte()))
            .collect();
        assert_eq!(captures, [(0, 29), (1, 29)]);
        assert_eq!(cursor.did_exceed_match_limit(), exceeded);
    }
}

fn assert_optional_body_tail_limits(parser: &mut tensor_syntax::Parser, optional: &Query) {
    for (source, limit, expected, exceeded) in [
        ("fn f() { take(g(1), x); }", 2, &[][..], true),
        ("fn f() { take(x, g(1), y); }", 4, &[14, 23][..], true),
        ("fn f() { take(g(1), g(2), x); }", 4, &[26][..], false),
    ] {
        let tree = parser.parse(source, None).unwrap();
        let mut cursor = QueryCursor::new();
        cursor.set_match_limit(limit);
        let tails = capture_tail_bytes(&mut cursor, optional, &tree, source);
        assert_eq!(tails, expected, "{source}");
        assert_eq!(cursor.did_exceed_match_limit(), exceeded, "{source}");
    }
}

#[test]
fn query_stream_ids_follow_delivery_and_remove_only_the_selected_match() {
    let source = "fn f(a: T, b: T) { g(a, b); g(b, a); }\nfn h(c: T) { g(c, c); }\n";
    let mut parser = super::parser_for(&Language::RUST);
    let tree = parser.parse(source, None).unwrap();
    let root = tree.root_node();
    let query = Query::new(
        &tree.language(),
        "(call_expression (identifier) @a (arguments) @b) @root\n(identifier) @id",
    )
    .unwrap();
    let mut cursor = QueryCursor::new();
    for limit in [u32::MAX, 2] {
        cursor.set_match_limit(limit);
        let first_call_id = cursor
            .matches(&query, root, source)
            .find(|m| m.pattern_index == 0)
            .unwrap()
            .id();
        assert_eq!(first_call_id, 4, "match-completion order at limit {limit}");
        let mut captures = cursor.captures(&query, root, source);
        let mut rows = Vec::new();
        while let Some((m, index)) = captures.next() {
            let node = m.captures()[*index].node;
            if node.start_byte() > 21 {
                break;
            }
            rows.push((m.id(), m.pattern_index, *index, node.start_byte()));
            if (m.pattern_index, node.start_byte()) == (0, 19) {
                assert_eq!(m.captures().len(), 2, "the arguments have not arrived yet");
                m.remove();
            }
        }
        assert_eq!(
            rows,
            [
                (0, 1, 0, 3),
                (1, 1, 0, 5),
                (2, 1, 0, 11),
                (3, 0, 0, 19),
                (4, 1, 0, 19),
                (5, 1, 0, 21),
            ],
            "the call's later captures disappear, including its same-byte identifier, but the independent match survives at limit {limit}"
        );
    }
    cursor.set_match_limit(u32::MAX);
    let query = Query::new(
        &tree.language(),
        "((identifier) @bad (#eq? @bad \"not-in-source\"))\n(identifier) @id\n(call_expression (identifier) @name (arguments) @args)\n(#set! role \"x\")",
    )
    .unwrap();
    let mut matches = cursor.matches(&query, root, source);
    let first_id = matches.find(|m| m.pattern_index == 1).unwrap().id();
    assert_eq!(
        first_id, 4,
        "three earlier directive rows and the rejected match consume match IDs"
    );
    let rows: Vec<_> = cursor
        .captures(&query, root, source)
        .map_deref(|(m, i)| {
            (
                m.id(),
                m.pattern_index,
                *i,
                m.captures()[*i].node.start_byte(),
            )
        })
        .take_while(|row| row.3 <= 20)
        .collect();
    assert_eq!(
        rows,
        [
            (1, 1, 0, 3),
            (3, 1, 0, 5),
            (5, 1, 0, 11),
            (7, 1, 0, 19),
            (8, 2, 0, 19),
            (8, 2, 1, 20)
        ]
    );
}

#[test]
fn custom_decoded_queries_use_original_bytes() {
    let source: &[u8] = b"fn caf\xe9() { let n = 7; }";
    let canonical = "fn café() { let n = 7; }";
    let mut parser = super::parser_for(&Language::RUST);
    let mut read = |offset: usize, _: Point| &source[offset.min(source.len())..];
    let tree = parser
        .parse_custom_encoding::<super::custom_decoding::Latin1, _, _>(&mut read, None, None)
        .expect("latin1 tree");
    assert_eq!(tree.source(), canonical);

    let name = tree.nodes_of_kind("identifier")[0];
    assert_eq!(name.byte_range(), 3..7, "original bytes, not canonical");
    let same = Query::new(&tree.language(), "((identifier) @id (#eq? @id \"café\"))").unwrap();
    assert_eq!(
        QueryCursor::new()
            .matches(&same, tree.root_node(), tree.source().as_bytes())
            .count(),
        1,
        "retained canonical text matches"
    );
    assert_eq!(
        QueryCursor::new()
            .matches(&same, tree.root_node(), source)
            .count(),
        0,
        "original Latin-1 bytes are not the UTF-8 needle"
    );

    let spans = |cursor: &mut QueryCursor| -> Vec<_> {
        cursor
            .matches(
                &Query::new(&tree.language(), "(identifier) @id").unwrap(),
                tree.root_node(),
                source,
            )
            .map(|found| found.captures[0].node.byte_range())
            .cloned()
            .collect()
    };
    let mut touching = QueryCursor::new();
    touching.set_byte_range(6..7);
    assert_eq!(spans(&mut touching), [3..7], "range intersects the name");
    let mut contained = QueryCursor::new();
    contained.set_containing_byte_range(6..7);
    assert!(spans(&mut contained).is_empty(), "name is not contained");
    let mut whole = QueryCursor::new();
    whole.set_containing_byte_range(3..7);
    assert_eq!(spans(&mut whole), [3..7]);
}

#[test]
fn included_range_queries_see_only_the_window() {
    let source = "xx[7]yy";
    let mut parser = super::parser_for(&Language::JSON);
    parser
        .set_included_ranges(&[Range {
            start_byte: 2,
            end_byte: 5,
            start_point: Point::new(0, 2),
            end_point: Point::new(0, 5),
        }])
        .unwrap();
    let tree = parser.parse(source, None).expect("windowed parse");
    assert_eq!(tree.root_node().byte_range(), 2..5);

    let number = Query::new(&tree.language(), "(number) @n").unwrap();
    assert_eq!(
        QueryCursor::new()
            .matches(&number, tree.root_node(), source)
            .map(|found| found.captures[0].node.byte_range())
            .cloned()
            .collect::<Vec<_>>(),
        [3..4]
    );
    let same = Query::new(&tree.language(), "((number) @n (#eq? @n \"7\"))").unwrap();
    assert_eq!(
        QueryCursor::new()
            .matches(&same, tree.root_node(), source)
            .count(),
        1,
        "provided window bytes supply the predicate text"
    );
}
