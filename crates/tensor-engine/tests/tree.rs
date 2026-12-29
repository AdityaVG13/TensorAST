//! Public API fixtures obtained from the external 0.27.1 reference harness.
//! These are not snapshots of engine output. See engine-tree-v1/README.md.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
use std::fmt::Write;
use std::path::{Path, PathBuf};
use tensor_engine::{
    Language,
    dump::{dump2, tree_api},
    parse::{parse, parse_with_old_tree, parse_with_ranges},
    tree::{InputEdit, Point, Range},
};

use crate::support::lang_cache;
pub(crate) use lang_cache::compile_grammar_json;

#[path = "tree/changed_ranges.rs"]
mod changed_ranges;
#[path = "tree/edits.rs"]
mod edits;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(root().join("corpora/engine-tree-v1").join(name))
        .expect("frozen reference fixture")
}
fn text(name: &str) -> String {
    String::from_utf8(fixture(name)).expect("UTF-8 oracle output")
}
fn language(name: &str) -> Language {
    let directory = root().join("grammars").join(name);
    let grammar =
        std::fs::read_to_string(directory.join("grammar.json")).expect("pinned grammar data");
    let scanner = std::fs::read_to_string(directory.join("scanner.json")).ok();
    compile_grammar_json(&grammar, scanner.as_deref()).expect("pinned grammar compiles")
}
fn point(source: &[u8], at: u32) -> Point {
    let mut p = (0, 0);
    for &b in &source[..at as usize] {
        if b == b'\n' {
            p.0 += 1;
            p.1 = 0;
        } else {
            p.1 += 1;
        }
    }
    p
}

fn encode_utf16(source: &str, big_endian: bool) -> Vec<u16> {
    source
        .encode_utf16()
        .map(|u| if big_endian { u.to_be() } else { u.to_le() })
        .collect()
}

fn parse_utf16<'l>(
    parser: &tensor_engine::parse::Parser<'l>,
    units: &[u16],
    big_endian: bool,
    old: Option<&tensor_engine::Tree<'l>>,
) -> tensor_engine::Tree<'l> {
    if big_endian {
        parser.parse_utf16_be(units, old)
    } else {
        parser.parse_utf16_le(units, old)
    }
    .unwrap()
}

fn encoded_byte(source: &str, byte: u32) -> u32 {
    (source[..byte as usize].encode_utf16().count() * 2) as u32
}

fn encoded_point(source: &str, byte: u32) -> Point {
    let prefix = &source[..byte as usize];
    (
        prefix.bytes().filter(|&b| b == b'\n').count() as u32,
        (prefix.rsplit('\n').next().unwrap().encode_utf16().count() * 2) as u32,
    )
}

fn encoded_range(source: &str, selected: Range) -> Range {
    Range {
        start_byte: encoded_byte(source, selected.start_byte),
        end_byte: encoded_byte(source, selected.end_byte),
        start_point: encoded_point(source, selected.start_byte),
        end_point: encoded_point(source, selected.end_byte),
    }
}

fn assert_encoded_nodes(
    source: &str,
    canonical: tensor_engine::NodeRef<'_, '_>,
    encoded: tensor_engine::NodeRef<'_, '_>,
) {
    assert_eq!(encoded.kind(), canonical.kind());
    assert_eq!(encoded.symbol(), canonical.symbol());
    assert_eq!(encoded.grammar_id(), canonical.grammar_id());
    assert_eq!(encoded.field_name(), canonical.field_name());
    assert_eq!(
        (
            encoded.is_named(),
            encoded.is_missing(),
            encoded.is_extra(),
            encoded.has_error()
        ),
        (
            canonical.is_named(),
            canonical.is_missing(),
            canonical.is_extra(),
            canonical.has_error()
        ),
    );
    assert_eq!(
        encoded.range(),
        encoded_range(source, canonical.range()),
        "{} uses source bytes",
        encoded.kind()
    );
    assert_eq!(
        encoded.start_point_utf16(),
        (encoded.start_point().0, encoded.start_point().1 / 2)
    );
    assert_eq!(
        encoded.end_point_utf16(),
        (encoded.end_point().0, encoded.end_point().1 / 2)
    );
    assert_eq!(
        canonical.start_point_utf16(),
        (encoded.start_point().0, encoded.start_point().1 / 2)
    );
    assert_eq!(
        canonical.end_point_utf16(),
        (encoded.end_point().0, encoded.end_point().1 / 2)
    );
    assert_eq!(encoded.child_count(), canonical.child_count());
    for i in 0..canonical.child_count() {
        let child = encoded.child(i).unwrap();
        assert_eq!(child.parent().unwrap(), encoded);
        assert_encoded_nodes(source, canonical.child(i).unwrap(), child);
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn original_encoding_coordinates_queries_and_edit_ranges_match_caller_fixture() {
    use tensor_engine::{
        parse::Parser,
        query::{Query, QueryCursor},
    };
    // Same JSON source/coordinate and edit expectations as input_contract.rs;
    // additional pinned engines exercise the shared map, not language adapters.
    for (name, source) in [
        ("json", "[\r\n  \"μ🙂\", 7,\r\n  true\r\n]"),
        ("lua", "-- μ🙂\r\nlocal alpha = kept()\r\n"),
        ("html", "<!-- μ🙂 -->\r\n<alpha>kept</alpha>\r\n"),
        ("css", "/* μ🙂 */\r\nalpha { kept: true; }\r\n"),
        ("toml", "# μ🙂\r\nalpha = \"kept\"\r\n"),
    ] {
        let language = language(name);
        let canonical = parse(&language, source.as_bytes());
        assert!(
            !canonical.root().has_error(),
            "{name}: {}",
            canonical.root().to_sexp()
        );
        let parser = Parser::new(&language);
        for big_endian in [false, true] {
            let units = encode_utf16(source, big_endian);
            let tree = parse_utf16(&parser, &units, big_endian, Some(&canonical));
            assert_eq!(tree.source_len(), units.len() * 2);
            assert_encoded_nodes(source, canonical.root(), tree.root());
            let retained = parse_utf16(&parser, &units, big_endian, Some(&tree));
            assert_eq!(dump2(&retained), dump2(&tree));
            let back = parser.parse(source.as_bytes(), Some(&tree)).unwrap();
            assert_eq!(dump2(&back), dump2(&canonical));
            let cloned = retained.clone();
            drop(units);
            drop(retained);
            drop(tree);
            assert_encoded_nodes(source, canonical.root(), cloned.root());
        }
    }

    let language = language("json");
    let source = "ignored μ🙂\r\n[\"μ🙂\", 7, true]\r\nignored";
    let start = source.find('[').unwrap() as u32;
    let end = source.find(']').unwrap() as u32 + 1;
    let canonical_window = range(start, end, 1, 0, 1, end - start);
    let selected = encoded_range(source, canonical_window);
    let query = Query::new(&language, "((number) @n (#eq? @n \"7\"))").unwrap();
    for big_endian in [false, true] {
        let mut parser = Parser::new(&language);
        parser.set_included_ranges(&[selected]).unwrap();
        let units = encode_utf16(source, big_endian);
        let old = parse_utf16(&parser, &units, big_endian, None);
        assert!(!old.root().has_error());
        assert_eq!(old.included_ranges(), [selected]);
        let frozen = dump2(&old);
        let at = source.find('7').unwrap() as u32;
        let expected_number = encoded_range(source, range(at, at + 1, 0, 0, 0, 0));
        let root = old.root();
        assert_eq!(
            root.named_descendant_for_byte_range(
                expected_number.start_byte,
                expected_number.end_byte
            )
            .unwrap()
            .range(),
            expected_number
        );
        assert_eq!(
            root.named_descendant_for_point_range(
                expected_number.start_point,
                expected_number.end_point
            )
            .unwrap()
            .range(),
            expected_number
        );
        let mut cursor = QueryCursor::new();
        cursor.set_point_range(expected_number.start_point..expected_number.end_point);
        let matches = cursor.matches(&query, root, source.as_bytes());
        assert_eq!(
            matches.len(),
            1,
            "predicate text must not be sliced with UTF-16 bytes"
        );
        assert_eq!(matches[0].captures[0].node.range(), expected_number);
        let after = source.replacen('7', "null", 1);
        let mut edited = old.clone();
        edited.edit(&InputEdit {
            start_byte: encoded_byte(source, at),
            old_end_byte: encoded_byte(source, at + 1),
            new_end_byte: encoded_byte(&after, at + 4),
            start_position: encoded_point(source, at),
            old_end_position: encoded_point(source, at + 1),
            new_end_position: encoded_point(&after, at + 4),
        });
        let updated = encoded_range(&after, range(start, end + 3, 0, 0, 0, 0));
        parser.set_included_ranges(&[updated]).unwrap();
        let changed = encode_utf16(&after, big_endian);
        let new = parse_utf16(&parser, &changed, big_endian, Some(&edited));
        assert!(!new.root().has_error());
        assert_eq!(
            edited.changed_ranges(&new).collect::<Vec<_>>(),
            [encoded_range(&after, range(at, at + 4, 0, 0, 0, 0))]
        );
        assert_eq!(new.included_ranges(), [updated]);
        assert_eq!(dump2(&old), frozen);
        parser.reset();
        assert_eq!(parser.included_ranges(), [updated]);
        let retry = parse_utf16(&parser, &changed, big_endian, Some(&new));
        assert_eq!(dump2(&retry), dump2(&new));
    }
}

#[test]
fn empty_windows_reset_and_invocation_refusal_retain_parser_configuration() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tensor_engine::{
        control::{Progress, RefusalKind},
        parse::{Logger, Parser},
    };
    let language = language("json");
    let source = b"ignored\r\n[1,true]\r\nignored";
    let selected = range(9, 17, 0, 0, 0, 0);
    let mut parser = Parser::new(&language);
    parser.set_included_ranges(&[selected]).unwrap();
    parser.set_timeout_micros(1_000_000);
    let flag = Arc::new(AtomicUsize::new(0));
    parser.set_cancellation_flag(Some(flag.clone()));
    let events = Arc::new(AtomicUsize::new(0));
    let count = events.clone();
    let logger: Logger = Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
    });
    parser.set_logger(Some(logger.clone()));
    let old = parser.parse(source, None).unwrap();
    // Points start at the window's declared origin (0:0), not at the byte's
    // line: the reference reads `document 9 17 0 0 0 8` for this window.
    assert_eq!(
        (old.root().start_point(), old.root().end_point()),
        ((0, 0), (0, 8))
    );
    assert!(
        parser
            .set_included_ranges(&[range(8, 7, 0, 0, 0, 0)])
            .is_err()
    );
    assert_eq!(parser.included_ranges(), &[selected]);
    let frozen = dump2(&old);
    let before = events.load(Ordering::Relaxed);
    let mut refuse = |_: &Progress| false;
    let refusal = parser
        .parse_with_progress(source, Some(&old), Some(&mut refuse))
        .expect_err("callback refusal cannot publish");
    assert_eq!(refusal.kind, RefusalKind::Callback);
    assert!(events.load(Ordering::Relaxed) > before);
    flag.store(1, Ordering::Relaxed);
    parser.reset();
    assert_eq!(parser.timeout_micros(), 1_000_000);
    assert_eq!(parser.included_ranges(), [selected]);
    assert!(std::ptr::eq(parser.language(), &raw const language));
    assert!(Arc::ptr_eq(parser.cancellation_flag().unwrap(), &flag));
    assert!(Arc::ptr_eq(parser.logger().unwrap(), &logger));
    assert_eq!(
        parser.parse(source, Some(&old)).err().unwrap().kind,
        RefusalKind::Cancelled
    );
    flag.store(0, Ordering::Relaxed);
    assert_eq!(dump2(&parser.parse(source, Some(&old)).unwrap()), frozen);
    assert_eq!(dump2(&old), frozen);
    parser
        .set_included_ranges(&[range(0, 0, 0, 0, 0, 0)])
        .unwrap();
    let empty = parser.parse(b"[1,true]", None).unwrap();
    assert_eq!(empty.root().child_count(), 0);
    parser.set_included_ranges(&[]).unwrap();
    let whole = parser.parse(b"[1,true]", Some(&empty)).unwrap();
    assert_eq!(dump2(&whole), dump2(&parse(&language, b"[1,true]")));
    assert_eq!(
        dump2(&parser.clone().parse(b"[1,true]", Some(&whole)).unwrap()),
        dump2(&whole)
    );
}

#[test]
fn navigation_fields_aliases_points_and_cursor_preorder_match_six_pins() {
    // Mutants: use grammar_id for kind_id; discard extras from named children;
    // resolve empty byte ranges on the left; count UTF-8 characters as columns;
    // allow cursor walking above its root; use arena order for descendant_index.
    for name in ["json", "lua", "toml", "css", "html", "r"] {
        let language = language(name);
        let source = fixture(&format!("{name}.source"));
        let tree = parse(&language, &source);
        assert_eq!(
            tree_api(&tree, source.len() as u32),
            text(&format!("{name}.api")),
            "{name}"
        );
        // A cursor reset must remove the previous traversal root and edge field.
        if let Some(child) = tree.root().named_child(0) {
            let mut cursor = tree.walk();
            cursor.reset(child);
            assert_eq!(cursor.node(), child);
            assert_eq!(
                (cursor.depth(), cursor.descendant_index(), cursor.field_id()),
                (0, 0, 0)
            );
            assert_eq!(cursor.field_name(), None);
            assert!(!cursor.goto_parent());
            assert!(!cursor.goto_next_sibling());
        }
    }
}

#[test]
fn hidden_search_fences_survive_public_flattening_clones_and_edits() {
    // Independently observed with the public external-scanner API: a hidden
    // zero-width token wins an empty descendant search before a visible extra,
    // but never becomes a public child or stops first-child-for-byte navigation.
    let grammar = r#"{
      "name":"navigation_fence",
      "rules":{
        "document":{"type":"SEQ","members":[{"type":"SYMBOL","name":"_fence"},{"type":"SYMBOL","name":"_body"}]},
        "_body":{"type":"SYMBOL","name":"item"},
        "item":{"type":"STRING","value":"x"},
        "note":{"type":"PATTERN","value":"@[^\\n]*"}
      },
      "extras":[{"type":"PATTERN","value":"\\s"},{"type":"SYMBOL","name":"note"}],
      "externals":[{"type":"SYMBOL","name":"_fence"}]
    }"#;
    let scanner = r#"{"version":1,"tokens":[{"external":"_fence","primitive":"start"}]}"#;
    for fenced in [false, true] {
        let grammar = if fenced {
            grammar.to_owned()
        } else {
            grammar
                .replace("{\"type\":\"SYMBOL\",\"name\":\"_fence\"},", "")
                .replace(
                    "\"externals\":[{\"type\":\"SYMBOL\",\"name\":\"_fence\"}]",
                    "\"externals\":[]",
                )
        };
        let language = compile_grammar_json(&grammar, fenced.then_some(scanner)).unwrap();
        for source in [b"x".as_slice(), b"@abc\nx".as_slice()] {
            let original = parse(&language, source);
            let mut shifted = original.clone();
            shifted.edit(&InputEdit {
                start_byte: 0,
                old_end_byte: 0,
                new_end_byte: 3,
                start_position: (0, 0),
                old_end_position: (0, 0),
                new_end_position: (1, 2),
            });
            for (tree, byte, point) in [(&original, 0, (0, 0)), (&shifted, 3, (1, 2))] {
                let root = tree.root();
                let first = root.child(0).unwrap();
                assert_eq!(root.child_count(), if source.len() == 1 { 1 } else { 2 });
                assert_eq!(
                    first.kind(),
                    if source.len() == 1 { "item" } else { "note" }
                );
                let expected = if fenced { root } else { first };
                edits::check_offset_descendants(root, expected);
                assert_eq!(root.descendant_for_byte_range(byte, byte), Some(expected));
                assert_eq!(
                    root.named_descendant_for_byte_range(byte, byte),
                    Some(expected)
                );
                assert_eq!(
                    root.descendant_for_point_range(point, point),
                    Some(expected)
                );
                assert_eq!(
                    root.named_descendant_for_point_range(point, point),
                    Some(expected)
                );
                assert_eq!(root.descendant_for_byte_range(byte, byte + 1), Some(first));
                assert_eq!(root.first_child_for_byte(byte), Some(first));
                assert_eq!(root.first_named_child_for_byte(byte), Some(first));
                let mut cursor = tree.walk();
                assert_eq!(cursor.goto_first_child_for_byte(byte), Some(0));
                assert_eq!(cursor.node(), first);
            }
        }
    }
}

#[test]
fn inherited_single_field_lookup_is_not_the_cursor_field_projection() {
    // Mutants: stop at an alias-visible hidden rule; cross one reached through a
    // hidden intermediate; equate single lookup to the cursor iterator; discard
    // outer when a deeper hidden edge overrides its cursor field; return a
    // repeated supertype's child instead of delegating.
    let grammar = text("fields.grammar.json");
    for (name, grammar, source) in [
        ("fields-super", grammar.clone(), "abcdefgfghi"),
        ("fields-overridden", grammar.replace(
            "{\"type\":\"ALIAS\",\"content\":{\"type\":\"SYMBOL\",\"name\":\"_hidden\"},\"named\":true,\"value\":\"box\"}",
            "{\"type\":\"SYMBOL\",\"name\":\"_hidden\"}"), "abcdefgfghi"),
        (
            "fields-hidden",
            grammar.replace("[\"_decl\", \"_chain\"]", "[]"),
            "abcdefgfghi",
        ),
        (
            "fields-direct",
            grammar.replace(
                "{\"type\":\"REPEAT1\",\"content\":{\"type\":\"SYMBOL\",\"name\":\"_decl\"}}",
                "{\"type\":\"SYMBOL\",\"name\":\"_decl\"}",
            ),
            "abcdefghi",
        ),
    ] {
        let language = compile_grammar_json(&grammar, None).expect("field grammar");
        let tree = parse(&language, source.as_bytes());
        assert_eq!(
            tree_api(&tree, source.len() as u32),
            text(&format!("{name}.api")),
            "{name}"
        );
        if name == "fields-overridden" {
            let root = tree.root();
            let a = root.child(0).expect("first exposed hidden child");
            assert_eq!(root.child_by_field_name("outer"), Some(a));
            assert_eq!(root.child_by_field_name("inner"), Some(a));
            assert_eq!(root.children_by_field_name("outer").count(), 0);
            for (pattern, expected) in [("(source !outer) @n", 0), ("(source !decl) @n", 1)] {
                let query = tensor_engine::query::Query::new(&language, pattern).unwrap();
                let matches = tensor_engine::query::QueryCursor::new()
                    .matches(&query, root, source.as_bytes());
                assert_eq!(matches.len(), expected, "{pattern}");
            }
            let mut cursor = tree.walk();
            assert!(cursor.goto_first_child());
            assert_eq!(cursor.field_name(), Some("inner"));
            assert!(cursor.goto_next_sibling());
            assert_eq!(cursor.field_name(), Some("inner"));
        }
    }
    // Reference (tree-sitter-c 0.24.2): `declarator:` reaches the aliased
    // `_function_declaration_declarator` through hidden `_declaration_declarator`,
    // so the declaration itself has no `parameters`.
    let c = language("c");
    let tree = parse(&c, b"int z();\n");
    let declaration = tree.root().child(0).expect("declaration");
    let declarator = declaration
        .child_by_field_name("declarator")
        .expect("declarator");
    assert_eq!(declarator.kind(), "function_declarator");
    assert_eq!(declaration.child_by_field_name("parameters"), None);
    assert!(declarator.child_by_field_name("parameters").is_some());
    // Reference (tree-sitter-c-sharp 0.23.5): ERROR keeps the cursor label
    // `name:` on a child but answers no single-field lookup.
    let cs = language("c_sharp");
    let source = fixture("../engine-csharp-malformed-v1/missing_brace.cs");
    let tree = parse(&cs, &source);
    let error = tree.root().child(0).expect("ERROR");
    assert!(error.is_error() && error.children().any(|c| c.field_name() == Some("name")));
    assert_eq!(error.child_by_field_name("name"), None);
}

#[test]
fn hidden_only_changes_are_ignored_until_a_visible_alias_exposes_the_symbol() {
    // Mutants: compare hidden-symbol ancestry; ignore grammar ids once aliased;
    // call a split of one edited token into same-kind tokens a syntax change.
    let language =
        compile_grammar_json(&text("changes.grammar.json"), None).expect("change grammar");
    for (name, source, start, end, replacement) in [
        ("change-hidden", "hx", 1, 2, "y"),
        ("change-grouping", "gnn", 3, 3, "n"),
        ("change-alias", "anx", 2, 3, "y"),
    ] {
        let source = source.as_bytes();
        let mut changed = source.to_vec();
        changed.splice(start as usize..end as usize, replacement.bytes());
        let mut old = parse(&language, source);
        old.edit(&InputEdit {
            start_byte: start,
            old_end_byte: end,
            new_end_byte: start + replacement.len() as u32,
            start_position: point(source, start),
            old_end_position: point(source, end),
            new_end_position: point(&changed, start + replacement.len() as u32),
        });
        let new = parse_with_old_tree(&language, &changed, Some(&old));
        let oracle = text(&format!("{name}.edit"));
        let (_, oracle) = oracle.split_once("NEW\n").expect("new tree");
        let (dump, ranges) = oracle.split_once("CHANGES\n").expect("changed ranges");
        assert_eq!(dump2(&new), dump, "{name}");
        assert_eq!(edits::format_changed_ranges(&old, &new), ranges, "{name}");
    }
}

#[test]
fn edit_boundaries_padding_multiline_and_structural_changed_ranges() {
    use tensor_engine::control::{Invocation, Phase, Progress, RefusalKind};
    // Mutants: mark every shifted node changed; insertion extends the right token
    // instead of the left token; preserve old columns after adding a newline;
    // call every text replacement a syntax change; zip child indices for diffs.
    let language = language("json");
    let source = fixture("edit.source");
    for (name, start, end, replacement) in [
        ("insert-start", 1, 1, "9"),
        ("insert-end", 2, 2, "0"),
        ("replace-kind", 4, 6, "true"),
        ("replace-text", 4, 6, "7"),
        ("delete-digit", 4, 5, ""),
        ("replace-all", 0, 8, "[true]"),
        ("multiline", 3, 4, "\n  "),
        ("append-newline", 8, 8, "\n"),
        ("insert-comma", 6, 6, ",3"),
    ] {
        let mut changed = source.clone();
        changed.splice(start as usize..end as usize, replacement.bytes());
        let edit = InputEdit {
            start_byte: start,
            old_end_byte: end,
            new_end_byte: start + replacement.len() as u32,
            start_position: point(&source, start),
            old_end_position: point(&source, end),
            new_end_position: point(&changed, start + replacement.len() as u32),
        };
        let mut old = parse(&language, &source);
        old.edit(&edit);
        let mut observed = String::from("EDITED\n");
        observed.push_str(&tree_api(&old, changed.len() as u32));
        let new = parse_with_old_tree(&language, &changed, Some(&old));
        assert_eq!(
            dump2(&new),
            dump2(&parse(&language, &changed)),
            "fresh equivalence: {name}"
        );
        assert!(!new.root().has_changes(), "new revision flags: {name}");
        observed.push_str("NEW\n");
        observed.push_str(&dump2(&new));
        observed.push_str("CHANGES\n");
        observed.push_str(&edits::format_changed_ranges(&old, &new));
        assert_eq!(observed, text(&format!("{name}.edit")), "{name}");
        let old_dump = dump2(&old);
        let new_dump = dump2(&new);
        let denied = Invocation::new(0);
        let refusal = old
            .changed_ranges_with_control(&new, &denied)
            .err()
            .expect("zero reconciliation fuel cannot publish ranges");
        assert_eq!(refusal.kind, RefusalKind::Fuel);
        assert_eq!(refusal.phase, Phase::Reconcile);
        assert!(old.changed_ranges_with_control(&new, &denied).is_err());
        let mut stop = |p: &Progress| p.phase != Phase::Reconcile;
        let refused = Invocation::unlimited().with_progress(&mut stop);
        assert_eq!(
            old.changed_ranges_with_control(&new, &refused)
                .err()
                .unwrap()
                .kind,
            RefusalKind::Callback
        );
        let retry = Invocation::unlimited();
        assert_eq!(
            old.changed_ranges_with_control(&new, &retry)
                .unwrap()
                .collect::<Vec<_>>(),
            old.changed_ranges(&new).collect::<Vec<_>>(),
            "{name}"
        );
        assert_eq!(dump2(&old), old_dump);
        assert_eq!(dump2(&new), new_dump);
    }
}

fn range(start: u32, end: u32, sr: u32, sc: u32, er: u32, ec: u32) -> Range {
    Range {
        start_byte: start,
        end_byte: end,
        start_point: (sr, sc),
        end_point: (er, ec),
    }
}

#[test]
fn included_ranges_join_tokens_keep_extras_and_original_positions() {
    // Mutants: mask excluded bytes as spaces (tokens must join across gaps);
    // rebase positions to the concatenated input; discard inter-range extras;
    // validate points or trust the caller's end point; reject zero-width/past-EOF
    // ranges; accept overlap; treat an empty list as an empty input.
    let language = language("json");
    let cases = [
        (
            "extras",
            "ranges.source",
            vec![
                range(0, 1, 0, 0, 0, 1),
                range(4, 9, 0, 4, 0, 9),
                range(12, 14, 0, 12, 1, 0),
            ],
        ),
        (
            "gaps",
            "gaps.source",
            vec![range(0, 2, 0, 0, 0, 2), range(5, 9, 0, 5, 1, 0)],
        ),
        (
            "joined",
            "edit.source",
            vec![range(1, 2, 5, 6, 5, 7), range(4, 6, 7, 0, 7, 2)],
        ),
        ("end-point", "edit.source", vec![range(1, 2, 9, 8, 1, 0)]),
        ("empty", "edit.source", vec![range(1, 1, 2, 0, 2, 0)]),
        ("past-eof", "edit.source", vec![range(20, 30, 5, 2, 7, 0)]),
        (
            "trailing-empty",
            "edit.source",
            vec![range(1, 2, 0, 1, 0, 2), range(20, 30, 5, 2, 7, 0)],
        ),
        ("default", "edit.source", vec![]),
        (
            "overlap",
            "edit.source",
            vec![range(4, 6, 0, 4, 0, 6), range(1, 2, 0, 1, 0, 2)],
        ),
        ("reversed", "edit.source", vec![range(3, 2, 0, 3, 0, 2)]),
    ];
    for (name, input, ranges) in cases {
        let source = fixture(input);
        let mut observed = String::new();
        match parse_with_ranges(&language, &source, &ranges) {
            Err(e) => {
                let _ = writeln!(observed, "RANGE-ERROR\t{}", e.0);
            }
            Ok(tree) => {
                for r in tree.included_ranges() {
                    let _ = writeln!(
                        observed,
                        "RANGE\t{}\t{}\t{}\t{}\t{}\t{}",
                        r.start_byte,
                        r.end_byte,
                        r.start_point.0,
                        r.start_point.1,
                        r.end_point.0,
                        r.end_point.1
                    );
                }
                observed.push_str(&dump2(&tree));
                let _ = writeln!(observed, "S\t{}", tree.root().to_sexp());
            }
        }
        assert_eq!(observed, text(&format!("{name}.ranges")), "{name}");
    }
}

#[test]
fn missing_and_unexpected_flags_sexps_and_zero_width_navigation() {
    // Mutants: raw ERROR implies has_error; print the raw failed prefix rather
    // than its failure lookahead; escape an unexpected quote; encode Unicode as
    // a quoted character instead of a decimal scalar; hide missing anonymous
    // tokens from the s-expression; count zero-width nodes as next siblings.
    let language = language("json");
    for name in ["missing", "raw", "prefix", "unicode-error", "invalid-utf8"] {
        let source = if name == "invalid-utf8" {
            b"[\xff".to_vec()
        } else {
            fixture(&format!("{name}.source"))
        };
        let tree = parse(&language, &source);
        assert_eq!(
            tree_api(&tree, source.len() as u32),
            text(&format!("{name}.api")),
            "{name}"
        );
    }
    for (byte, display) in [
        (b'\n', "'\\n'"),
        (b'\r', "'\\r'"),
        (b'\t', "'\\t'"),
        (7, "7"),
    ] {
        let tree = parse(&language, &[b'[', b't', b'r', b'u', byte, b']']);
        assert_eq!(
            tree.root().to_sexp(),
            format!("(document (array (ERROR (UNEXPECTED {display}))))")
        );
    }
}

#[test]
fn retained_handles_keep_exact_language_after_caller_bindings_drop() {
    // Failure-first pin for rc81.6 item 2: a retained tree/query must keep the
    // exact prepared grammar after every caller Language binding drops, and
    // the final retaining handle must release it. On the borrowed-only Parser
    // this test does not compile (no owning handle exists); it goes green
    // only because Parser::new_shared/parse_shared retain the exact owner.
    use std::sync::Arc;
    use tensor_engine::{
        parse::Parser,
        query::{Query, QueryCursor},
    };

    // Same display label, divergent prepared behavior: retention must keep the
    // exact grammar, never a lookup by name.
    let first = language("json");
    let mut second = language("json");
    let renamed = second
        .symbols
        .iter()
        .position(|symbol| &*symbol.name == "number")
        .expect("json fixture exposes a number kind");
    second.symbols[renamed].name = "renamed_number".into();
    assert_eq!(second.name, first.name, "display labels collide");
    assert_ne!(
        second.prepared_identity(),
        first.prepared_identity(),
        "equal labels are not identity"
    );
    let label = first.name.clone();

    // The parser retains the exact owner; dropping every caller Arc binding
    // must leave the tree and query usable.
    let owner = Arc::new(first);
    let weak = Arc::downgrade(&owner);
    let parser = Parser::new_shared(owner.clone());
    drop(owner);
    assert!(
        weak.upgrade().is_some(),
        "retained parser keeps its exact grammar owner"
    );
    assert_eq!(parser.language().name, label);
    let tree = parser
        .parse_shared(b"[1]", None)
        .expect("parse under retained owner");
    let query =
        Query::new(parser.language(), "(number) @hit").expect("compile under retained owner");
    let query_clone = query.clone();
    drop(query);
    assert!(!tree.root().has_error());
    assert!(std::ptr::eq(tree.language(), parser.language()));
    assert_eq!(
        tree.language().prepared_identity(),
        parser.language().prepared_identity()
    );
    assert_eq!(
        QueryCursor::new()
            .matches(&query_clone, tree.root(), b"[1]")
            .len(),
        1,
        "retained query still matches its exact grammar"
    );
    let foreign = parse(&second, b"[1]");
    assert!(!foreign.root().has_error());
    assert_eq!(
        QueryCursor::new()
            .matches(&query_clone, foreign.root(), b"[1]")
            .len(),
        0,
        "equal labels do not identify grammar allocations"
    );
    drop(tree);
    drop(query_clone);
    assert!(
        weak.upgrade().is_some(),
        "parser alone still retains the grammar"
    );
    drop(parser);
    assert!(
        weak.upgrade().is_none(),
        "the final retaining handle releases its exact owner"
    );
}

#[test]
fn shared_tree_outlives_parser() {
    // parse_shared used to return Tree<'parser>. The public facade needs the
    // tree to keep the grammar after the parser is dropped.
    use std::sync::Arc;
    use tensor_engine::parse::Parser;

    let owner = Arc::new(language("json"));
    let identity = owner.prepared_identity();
    let weak = Arc::downgrade(&owner);
    let tree = {
        let parser = Parser::new_shared(owner);
        parser
            .parse_shared(b"[1]", None)
            .expect("parse under retained owner")
    };
    let retained = weak
        .upgrade()
        .expect("tree keeps the grammar after the parser drops");
    assert!(std::ptr::eq(tree.language(), retained.as_ref()));
    assert_eq!(tree.language().prepared_identity(), identity);
    assert!(!tree.root().has_error());
    drop(retained);
    drop(tree);
    assert!(
        weak.upgrade().is_none(),
        "dropping the tree releases the owner"
    );
}

// Failure-first: the stub ignored the old tree, so `parse_with_old_tree` never
// skipped recognition. These tests pair complete-result equality with a
// bounded recognition-work trace: forcing full recognition must lose the
// claimed skip, and removing a required invalidation must fail the
// fresh-parse comparison.
fn compile_reuse_grammar(name: &str, hidden_wrapper: bool, hidden_terminal: bool) -> Language {
    let seq_body = tensor_json::json!({
        "type": "SEQ",
        "members": [
            {"type": "SYMBOL", "name": "item"},
            {"type": "REPEAT", "content": {"type": "SEQ", "members": [
                {"type": "STRING", "value": ","},
                {"type": "SYMBOL", "name": "item"}
            ]}}
        ]
    });
    let mut rules = tensor_json::Map::new();
    if hidden_wrapper {
        rules.insert(
            "document".into(),
            tensor_json::json!({"type": "SYMBOL", "name": "_v"}),
        );
        rules.insert("_v".into(), seq_body);
    } else {
        rules.insert("document".into(), seq_body);
    }
    if hidden_terminal {
        rules.insert(
            "item".into(),
            tensor_json::json!({"type": "SEQ", "members": [
                {"type": "SYMBOL", "name": "word"},
                {"type": "SYMBOL", "name": "_h"}
            ]}),
        );
        rules.insert("_h".into(), tensor_json::json!({"type": "PATTERN", "value": "q"}));
    } else {
        rules.insert("item".into(), tensor_json::json!({"type": "SYMBOL", "name": "word"}));
    }
    let word_pat = if hidden_terminal { "[a-pr-z]+" } else { "[a-z]+" };
    rules.insert(
        "word".into(),
        tensor_json::json!({"type": "TOKEN", "content": {"type": "PATTERN", "value": word_pat}}),
    );
    let grammar = tensor_json::json!({
        "name": name,
        "rules": rules,
        "extras": [{"type": "PATTERN", "value": "\\s"}]
    });
    compile_grammar_json(&grammar.to_string(), None).expect("reuse probe grammar compiles")
}

fn reuse_grammar() -> &'static Language {
    static REUSE: std::sync::OnceLock<Language> = std::sync::OnceLock::new();
    REUSE.get_or_init(|| compile_reuse_grammar("reuse_probe", false, false))
}

fn reuse_hidden_wrapper_grammar() -> Language {
    compile_reuse_grammar("reuse_probe_hidden", true, false)
}

fn reuse_hidden_terminal_grammar() -> Language {
    compile_reuse_grammar("reuse_probe_hidden_terminal", false, true)
}

struct CheckedReparse<'l> {
    edited: tensor_engine::Tree<'l>,
    changed: Vec<u8>,
    new: tensor_engine::Tree<'l>,
    fresh: tensor_engine::Tree<'l>,
    trace: tensor_engine::parse::reuse::ReuseTrace,
}

fn reparse_checked<'l>(
    language: &'l Language,
    old: &tensor_engine::Tree<'l>,
    source: &[u8],
    start: u32,
    end: u32,
    replacement: &[u8],
) -> CheckedReparse<'l> {
    let (edited, changed) = edited_clone(old, source, start, end, replacement);
    let (new, trace) =
        tensor_engine::parse::parse_with_old_tree_and_trace(language, &changed, Some(&edited));
    let fresh = parse(language, &changed);
    assert_eq!(dump2(&new), dump2(&fresh), "incremental agrees with fresh");
    CheckedReparse {
        edited,
        changed,
        new,
        fresh,
        trace,
    }
}

fn edited_clone<'l>(
    old: &tensor_engine::Tree<'l>,
    source: &[u8],
    start: u32,
    end: u32,
    replacement: &[u8],
) -> (tensor_engine::Tree<'l>, Vec<u8>) {
    let mut changed = source.to_vec();
    changed.splice(start as usize..end as usize, replacement.iter().copied());
    let mut tree = old.clone();
    tree.edit(&InputEdit {
        start_byte: start,
        old_end_byte: end,
        new_end_byte: start + replacement.len() as u32,
        start_position: point(source, start),
        old_end_position: point(source, end),
        new_end_position: point(&changed, start + replacement.len() as u32),
    });
    (tree, changed)
}

fn query_ranges(
    language: &Language,
    pattern: &str,
    tree: &tensor_engine::Tree<'_>,
    source: &[u8],
) -> Vec<(usize, Vec<(u32, Range)>)> {
    use tensor_engine::query::{Query, QueryCursor};
    let query = Query::new(language, pattern).expect("reuse query compiles");
    QueryCursor::new()
        .matches(&query, tree.root(), source)
        .iter()
        .map(|m| {
            (
                m.pattern_index,
                m.captures
                    .iter()
                    .map(|c| (c.index, c.node.range()))
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>()
}

#[test]
fn reuse_prefix_unit_skips_recognition_and_matches_fresh() {
    use tensor_engine::parse::parse_with_old_tree_and_trace;
    // Mutants: forge the edited unit too (spans diverge from fresh); never
    // forge (no skip is claimed); forge without copying states (chains break).
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    assert!(!old.root().has_error(), "{}", old.root().to_sexp());
    let (edited, changed) = edited_clone(&old, source, 4, 6, b"cc");
    let (fresh, full) = parse_with_old_tree_and_trace(language, &changed, None);
    assert!(!fresh.root().has_error());
    let (new, trace) = parse_with_old_tree_and_trace(language, &changed, Some(&edited));
    assert_eq!(dump2(&new), dump2(&fresh), "complete-result equality");
    edits::check_reused_prefix_lookahead(&new, &fresh);
    assert_eq!(new.root().to_sexp(), fresh.root().to_sexp());
    assert_eq!(
        tree_api(&new, changed.len() as u32),
        tree_api(&fresh, changed.len() as u32)
    );
    assert_eq!(
        trace.reused,
        vec![(0, 2), (2, 3)],
        "untouched prefix and its deterministic comma shift are reusable"
    );
    assert!(
        trace.recognized_steps < full.recognized_steps,
        "incremental {} < full {}",
        trace.recognized_steps,
        full.recognized_steps
    );
    assert_eq!(
        query_ranges(language, "(word) @w", &new, &changed),
        query_ranges(language, "(word) @w", &fresh, &changed),
        "query matches follow the reused tree"
    );
    assert_eq!(
        edited.changed_ranges(&new).collect::<Vec<_>>(),
        edited.changed_ranges(&fresh).collect::<Vec<_>>()
    );
    assert!(!new.root().has_changes());
    assert_eq!(new.root().kind(), "document");
    let first = new.root().child(0).unwrap();
    assert_eq!(first.kind(), "item");
    assert_eq!((first.start_byte(), first.end_byte()), (0, 2));
    assert_eq!(first.parent(), Some(new.root()));
    // Forcing full recognition loses the claimed skip but keeps the tree.
    let (forced, forced_trace) = parse_with_old_tree_and_trace(language, &changed, None);
    assert_eq!(dump2(&forced), dump2(&fresh));
    assert!(
        forced_trace.reused.is_empty(),
        "forced full parse claims no skip"
    );
    assert_eq!(forced_trace.recognized_steps, full.recognized_steps);
    assert_eq!(forced_trace.lex_probes, full.lex_probes);
}

#[test]
fn reuse_suffix_unit_after_leading_edit() {
    // A stack-neutral leading edit keeps the suffix entry state, so the
    // untouched suffix is forged while the edited prefix is recognized.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let reparsed = reparse_checked(language, &old, source, 1, 2, b"x");
    assert_eq!(
        reparsed.trace.reused,
        vec![(2, 3), (4, 6)],
        "stack-neutral suffix is reused"
    );
    assert!(!reparsed.new.root().has_error());
    assert_eq!(
        query_ranges(language, "(word) @w", &reparsed.new, &reparsed.changed),
        query_ranges(language, "(word) @w", &reparsed.fresh, &reparsed.changed)
    );
}

#[test]
fn reuse_boundary_insertion_flags_the_touched_prefix() {
    // Inserting at the prefix end flags it, so only the shifted suffix reuses.
    // A mutant reusing the flagged prefix diverges from the fresh parse.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let reparsed = reparse_checked(language, &old, source, 2, 2, b"x");
    assert_eq!(reparsed.trace.reused, vec![(3, 4), (5, 7)]);
}

#[test]
fn reuse_lookahead_change_at_the_boundary_invalidates() {
    // Replacing the continuation token changes the prefix lookahead, so no
    // unit may be forged even though the prefix bytes are untouched.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let reparsed = reparse_checked(language, &old, source, 2, 3, b";");
    assert_eq!(
        reparsed.new.root().has_error(),
        reparsed.fresh.root().has_error()
    );
    assert!(
        reparsed.trace.reused.is_empty(),
        "lookahead-dependent prefix must not reuse: {:?}",
        reparsed.trace.reused
    );
}

#[test]
fn reuse_identical_input_claims_no_reuse() {
    use tensor_engine::parse::parse_with_old_tree_and_trace;
    // An unedited old tree proves no seam, so even byte-identical input gets
    // a full parse with an empty trace.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let (new, trace) = parse_with_old_tree_and_trace(language, source, Some(&old));
    assert_eq!(dump2(&new), dump2(&old));
    assert!(trace.reused.is_empty());
}

#[test]
fn reuse_error_after_forge_falls_back_to_full_parse() {
    // The forged prefix is proven, but recovery runs in the edited suffix, so
    // the parse falls back and reports no skip while matching fresh exactly.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let reparsed = reparse_checked(language, &old, source, 6, 6, b"!");
    assert!(reparsed.fresh.root().has_error());
    assert!(
        reparsed.trace.reused.is_empty(),
        "recovery falls back to full parse"
    );
}

#[test]
fn reuse_hidden_wrapper_splices_identically() {
    // A hidden interior wrapper splices deterministically, so items under it
    // forge exactly like top-level units.
    let language = reuse_hidden_wrapper_grammar();
    let source = b"aa, bb";
    let old = parse(&language, source);
    assert!(!old.root().has_error(), "{}", old.root().to_sexp());
    let reparsed = reparse_checked(&language, &old, source, 4, 6, b"cc");
    assert_eq!(reparsed.trace.reused, vec![(0, 2), (2, 3)]);
    assert_eq!(
        query_ranges(&language, "(word) @w", &reparsed.new, &reparsed.changed),
        query_ranges(&language, "(word) @w", &reparsed.fresh, &reparsed.changed)
    );
}

#[test]
fn reuse_hidden_terminal_falls_back_and_keeps_fence_navigation() {
    // A hidden token leaves search fences a verbatim copy would drop. The
    // law is per node: a node parenting a fence is never forged (no reused
    // span covers a hidden token), its fence-free leaves may be, and fence
    // navigation agrees either way.
    let language = reuse_hidden_terminal_grammar();
    let source = b"aaq, bbq";
    let old = parse(&language, source);
    assert!(!old.root().has_error(), "{}", old.root().to_sexp());
    let lhs: std::collections::BTreeSet<u16> = language.productions.iter().map(|p| p.lhs).collect();
    let hidden_terminals: Vec<u16> = language
        .symbols
        .iter()
        .enumerate()
        .filter(|(id, symbol)| {
            *id != usize::from(tensor_engine::language::END)
                && *id != usize::from(tensor_engine::language::ERROR)
                && !lhs.contains(&(*id as u16))
                && !symbol.visible
        })
        .map(|(id, _)| id as u16)
        .collect();
    let reparsed = reparse_checked(&language, &old, source, 5, 7, b"cc");
    assert!(!reparsed.trace.reused.is_empty());
    if !hidden_terminals.is_empty() {
        for &(start, end) in &reparsed.trace.reused {
            assert!(
                [(2, 3), (7, 8)]
                    .iter()
                    .all(|&(hidden, hidden_end)| !(start <= hidden && end >= hidden_end)),
                "a forged unit must not swallow a hidden token: {:?}",
                reparsed.trace.reused
            );
        }
    }
    for at in [2u32, 3, 7, 8] {
        let probe = |tree: &tensor_engine::Tree<'_>| {
            tree.root()
                .descendant_for_byte_range(at, at)
                .map(|n| (n.kind().to_string(), n.range()))
        };
        assert_eq!(
            probe(&reparsed.new),
            probe(&reparsed.fresh),
            "fence navigation at {at}"
        );
    }
}

#[test]
fn reuse_saves_caller_fuel_after_real_edit() {
    use tensor_engine::parse::Parser;
    // Independent work measure: the engine's own fuel accounting. A full
    // parse plus claimed ranges cannot pass: only genuinely skipped
    // recognition fits under the incremental budget.
    let language = reuse_grammar();
    let words: Vec<String> = (0..30)
        .map(|i| {
            format!(
                "{}{}",
                (b'a' + (i / 26) as u8) as char,
                (b'a' + (i % 26) as u8) as char
            )
        })
        .collect();
    let source = words.join(", ");
    let old = parse(language, source.as_bytes());
    assert!(!old.root().has_error());
    let at = source.len() as u32 - 1;
    let (edited, changed) = edited_clone(&old, source.as_bytes(), at, at + 1, b"z");
    let succeeds = |language: &Language, source: &[u8], old: Option<&tensor_engine::Tree<'_>>, fuel: u64| {
        let mut parser = Parser::new(language);
        parser.set_fuel(fuel);
        parser.parse(source, old).is_ok()
    };
    assert!(!succeeds(language, &changed, None, 0));
    let min_fuel = |old: Option<&tensor_engine::Tree<'_>>| {
        let mut hi = 1u64;
        while !succeeds(language, &changed, old, hi) {
            hi = hi.checked_mul(2).expect("fuel bound");
        }
        let mut lo = 0u64;
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if succeeds(language, &changed, old, mid) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hi
    };
    let full = min_fuel(None);
    let incremental = min_fuel(Some(&edited));
    assert!(
        incremental < full,
        "incremental fuel {incremental} < full fuel {full}"
    );
    let mut parser = Parser::new(language);
    parser.set_fuel(full - 1);
    let (_, trace) = parser.parse_with_trace(&changed, Some(&edited)).unwrap();
    assert!(!trace.reused.is_empty());
    assert!(!succeeds(language, &changed, None, full - 1));
    assert_eq!(
        dump2(&parse_with_old_tree(language, &changed, Some(&edited))),
        dump2(&parse(language, &changed))
    );
}

#[test]
fn reuse_chained_edits_keep_proven_states() {
    // Forged nodes record engine states, so a second edit reuses again.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let first = reparse_checked(language, &old, source, 4, 6, b"cc");
    assert_eq!(first.trace.reused, vec![(0, 2), (2, 3)]);
    let second = reparse_checked(language, &first.new, &first.changed, 0, 2, b"dd");
    assert_eq!(second.trace.reused, vec![(2, 3), (4, 6)]);
}

#[test]
fn reuse_identity_switch_falls_back() {
    use tensor_engine::parse::parse_with_old_tree_and_trace;
    // Same display label, different prepared language: source correspondence
    // alone is not reuse proof.
    let language = reuse_grammar();
    let other = compile_reuse_grammar("reuse_probe_renamed", false, false);
    assert_ne!(
        other.prepared_identity(),
        language.prepared_identity(),
        "renamed language hashes differently"
    );
    let source = b"aa, bb";
    let old = parse(language, source);
    let (edited, changed) = edited_clone(&old, source, 4, 6, b"cc");
    let (new, trace) = parse_with_old_tree_and_trace(&other, &changed, Some(&edited));
    assert_eq!(dump2(&new), dump2(&parse(&other, &changed)));
    assert!(trace.reused.is_empty(), "language switch must not reuse");
}

#[test]
fn reuse_error_old_tree_falls_back() {
    // Recovery dependencies in the old tree are never trusted for reuse.
    let language = reuse_grammar();
    let old = parse(language, b"aa, bb!");
    assert!(old.root().has_error());
    let reparsed = reparse_checked(language, &old, b"aa, bb!", 4, 6, b"bc");
    assert!(reparsed.trace.reused.is_empty());
}

#[test]
fn reuse_ranged_parser_falls_back_and_agrees() {
    use tensor_engine::parse::Parser;
    // A non-default included window is part of the entry proof: the ranged
    // path parses fully and still agrees with a fresh ranged parse.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let (edited, changed) = edited_clone(&old, source, 4, 6, b"cc");
    let mut parser = Parser::new(language);
    parser
        .set_included_ranges(&[range(0, 2, 0, 0, 0, 2)])
        .unwrap();
    let (new, trace) = parser.parse_with_trace(&changed, Some(&edited)).unwrap();
    let fresh = parse_with_ranges(language, &changed, &[range(0, 2, 0, 0, 0, 2)]).unwrap();
    assert_eq!(dump2(&new), dump2(&fresh));
    assert!(trace.reused.is_empty());
}

#[test]
fn reuse_parser_controls_preserve_old_tree() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tensor_engine::parse::{Logger, Parser};
    // Parser configuration (logger, fuel) survives reuse, and refusal leaves
    // the old tree untouched.
    let language = reuse_grammar();
    let source = b"aa, bb";
    let old = parse(language, source);
    let (edited, changed) = edited_clone(&old, source, 4, 6, b"cc");
    let frozen = dump2(&edited);
    let mut parser = Parser::new(language);
    let events = Arc::new(AtomicUsize::new(0));
    let count = events.clone();
    let logger: Logger = Arc::new(move |_| {
        count.fetch_add(1, Ordering::Relaxed);
    });
    parser.set_logger(Some(logger));
    let (new, trace) = parser.parse_with_trace(&changed, Some(&edited)).unwrap();
    let reused = trace.reused;
    assert_eq!(dump2(&new), dump2(&parse(language, &changed)));
    assert_eq!(reused, vec![(0, 2), (2, 3)]);
    assert!(events.load(Ordering::Relaxed) > 0);
    assert_eq!(dump2(&edited), frozen, "parse must not mutate the old tree");
    parser.set_fuel(0);
    let refusal = parser.parse(&changed, Some(&edited)).err().unwrap();
    assert_eq!(refusal.kind, tensor_engine::control::RefusalKind::Fuel);
    assert_eq!(dump2(&edited), frozen, "refusal preserves the old tree");
}

#[test]
fn reuse_without_an_unchanged_scanner_suffix_agrees() {
    // The edit leaves no complete unchanged line after it. These scanner
    // languages must recognize the result normally.
    for (name, source, needle) in [
        ("javascript", "const a = 1;\nconst b = 2;\n", "2"),
        ("python", "a = 1\nb = 2\n", "2"),
    ] {
        let language = language(name);
        let old = parse(&language, source.as_bytes());
        let at = source.rfind(needle).unwrap() as u32;
        let reparsed = reparse_checked(&language, &old, source.as_bytes(), at, at + 1, b"3");
        assert_eq!(
            reparsed.new.root().to_sexp(),
            reparsed.fresh.root().to_sexp(),
            "{name}"
        );
        assert_eq!(
            reparsed.new.root().has_error(),
            reparsed.fresh.root().has_error(),
            "{name}"
        );
        assert!(
            reparsed.trace.reused.is_empty(),
            "{name} claims no skip: {:?}",
            reparsed.trace.reused
        );
    }
}

#[test]
fn reuse_supertype_language_reuses_reproducible_units() {
    // json carries a hidden `_value` supertype. Units whose public copy would
    // drop supertype ancestry (`pair` over a `number` value) are refused per
    // node; the rest (`{`, the key strings) are forged and the result still
    // equals a fresh parse, including supertype-sensitive queries.
    let language = language("json");
    let source = "{\"a\": 1, \"b\": 2}";
    let old = parse(&language, source.as_bytes());
    let at = source.rfind('2').unwrap() as u32;
    let reparsed = reparse_checked(&language, &old, source.as_bytes(), at, at + 1, b"3");
    assert_eq!(
        reparsed.new.root().to_sexp(),
        reparsed.fresh.root().to_sexp()
    );
    assert!(!reparsed.trace.reused.is_empty(), "json forges reproducible units");
    for pattern in ["(pair) @p", "(_value) @v", "(pair value: (_) @v)"] {
        assert_eq!(
            query_ranges(&language, pattern, &reparsed.new, &reparsed.changed),
            query_ranges(&language, pattern, &reparsed.fresh, &reparsed.changed),
            "{pattern} follows the reused tree"
        );
    }
}

#[test]
fn reuse_sweep_builtin_edits_agree_with_fresh() {
    // Whatever each language proves or refuses, incremental and from-scratch
    // observations agree across structural, lexical and recovery edits.
    for name in ["json", "lua", "toml", "css", "html", "r"] {
        let language = language(name);
        let source = fixture(&format!("{name}.source"));
        if source.is_empty() {
            continue;
        }
        let at = (source.len() / 2) as u32;
        let end = at + u32::from(at < source.len() as u32);
        let old = parse(&language, &source);
        let reparsed = reparse_checked(&language, &old, &source, at, end, b"X");
        assert_eq!(
            reparsed.new.root().to_sexp(),
            reparsed.fresh.root().to_sexp(),
            "{name}"
        );
        assert_eq!(
            reparsed.new.root().has_error(),
            reparsed.fresh.root().has_error(),
            "{name}"
        );
    }
}

#[test]
fn reuse_deferred_languages_agree_at_every_edit() {
    // Scanner-free grammars with declared conflicts: deferred cells are a
    // per-unit fact, so units whose actions avoid them may be forged. Every
    // one-byte replacement must still equal a fresh parse.
    for (name, source) in [
        (
            "go",
            "package p\n\nfunc f(a int) int {\n\tx := g(a) * 2\n\treturn x\n}\n",
        ),
        (
            "c",
            "int f(int a) {\n  int x = (a) * 2;\n  return g(x);\n}\n",
        ),
    ] {
        let language = language(name);
        let source = source.as_bytes();
        let old = parse(&language, source);
        for at in 0..source.len() as u32 {
            for replacement in [b"z", b" "] {
                let _ = reparse_checked(&language, &old, source, at, at + 1, replacement);
            }
        }
    }
}
