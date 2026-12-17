//! Linear-scaling and latency regression tests for `TreeCursor`, `Node` navigation, and ranged `QueryCursor`.
#![cfg(all(feature = "lang-json", feature = "lang-go"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Instant;
use tensor_syntax::{Language, Parser, Query, QueryCursor, StreamingIterator};

fn build_json_array(elems: usize) -> String {
    let mut s = String::with_capacity(elems * 2 + 2);
    s.push('[');
    for i in 0..elems {
        if i > 0 {
            s.push(',');
        }
        s.push('1');
    }
    s.push(']');
    s
}

fn build_large_go(target_bytes: usize) -> String {
    let mut s = String::with_capacity(target_bytes + 128);
    s.push_str("package perf\nfunc first() int { return 1 }\n");
    let line = "func filler(a, b int) int { return a + b }\n";
    while s.len() < target_bytes {
        s.push_str(line);
    }
    s
}

#[test]
fn cursor_walk_and_sibling_navigation_scale_linearly() {
    let json = build_json_array(20_000);
    let mut parser = Parser::new();
    parser.set_language(&Language::JSON).unwrap();
    let t_parse = Instant::now();
    let tree = parser.parse(&json, None).unwrap();
    let parse_ms = t_parse.elapsed().as_secs_f64() * 1000.0;

    let t_walk = Instant::now();
    let mut cursor = tree.walk();
    let mut visited = 0_usize;
    loop {
        visited += 1;
        if cursor.goto_first_child() {
            continue;
        }
        if cursor.goto_next_sibling() {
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
    let walk_ms = t_walk.elapsed().as_secs_f64() * 1000.0;

    let array = tree.root_node().named_child(0).unwrap();
    let t_sib = Instant::now();
    let mut sibs = 0_usize;
    let mut cur = array.child(0);
    while let Some(node) = cur {
        sibs += 1;
        cur = node.next_sibling();
    }
    let sib_ms = t_sib.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "JSON 20k: parse={parse_ms:.2}ms walk({visited} nodes)={walk_ms:.2}ms sibling_loop({sibs} nodes)={sib_ms:.2}ms"
    );
    assert!(visited > 40_000);
    assert_eq!(sibs, array.child_count() as usize);
    assert!(walk_ms < 200.0, "TreeCursor walk took {walk_ms:.2}ms (want <200ms)");
    assert!(sib_ms < 200.0, "Node::next_sibling loop took {sib_ms:.2}ms (want <200ms)");
}

#[test]
fn ranged_query_and_descendant_lookup_on_1mb_go_file() {
    let src = build_large_go(1_024 * 1024);
    let mut parser = Parser::new();
    parser.set_language(&Language::GO).unwrap();
    let t_parse = Instant::now();
    let tree = parser.parse(&src, None).unwrap();
    let parse_ms = t_parse.elapsed().as_secs_f64() * 1000.0;

    let query = Query::new(&Language::GO, "(function_declaration name: (identifier) @fn)").unwrap();

    let t_q_start = Instant::now();
    let mut qcursor = QueryCursor::new();
    qcursor.set_byte_range(0..40);
    let mut count_start = 0_usize;
    let mut matches = qcursor.matches(&query, tree.root_node(), src.as_bytes());
    while matches.next().is_some() {
        count_start += 1;
    }
    let q_start_ms = t_q_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(count_start, 1);

    let mid = src.len() / 2;
    let mid_fn = src[mid..].find("func filler").unwrap() + mid;
    let t_q_mid = Instant::now();
    let mut qcursor2 = QueryCursor::new();
    qcursor2.set_byte_range(mid_fn..mid_fn + 42);
    let mut count_mid = 0_usize;
    let mut matches2 = qcursor2.matches(&query, tree.root_node(), src.as_bytes());
    while matches2.next().is_some() {
        count_mid += 1;
    }
    let q_mid_ms = t_q_mid.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(count_mid, 1);

    let root = tree.root_node();
    let t_desc = Instant::now();
    for i in 0..500 {
        let pos = (src.len() - 60) - (i * 40);
        let d = root.descendant_for_byte_range(pos, pos + 4).unwrap();
        assert!(d.start_byte() <= pos);
    }
    let desc_ms = t_desc.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "Go 1MB: parse={parse_ms:.2}ms ranged_query_start={q_start_ms:.2}ms ranged_query_mid={q_mid_ms:.2}ms 500x_descendant={desc_ms:.2}ms"
    );
    assert!(q_start_ms < 20.0, "ranged query (start) took {q_start_ms:.2}ms (want <20ms)");
    assert!(q_mid_ms < 20.0, "ranged query (mid) took {q_mid_ms:.2}ms (want <20ms)");
    assert!(desc_ms < 20.0, "500x descendant_for_byte_range took {desc_ms:.2}ms (want <20ms)");
}
