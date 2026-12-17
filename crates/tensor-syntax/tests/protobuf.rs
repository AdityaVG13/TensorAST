//! Integration tests for the shipped Protocol Buffers (`protobuf`) language recipe.
#![cfg(feature = "lang-protobuf")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fmt::Write as _;
use std::time::Instant;
use tensor_syntax::{InputEdit, Language, Parser, Point, Query, QueryCursor, StreamingIterator};

const SAMPLE_PROTO3: &str = r#"syntax = "proto3";

package acme.billing.v1;

import "google/protobuf/timestamp.proto";

option go_package = "example.com/acme/billing/v1;billingv1";

enum Currency {
  CURRENCY_UNSPECIFIED = 0;
  CURRENCY_USD = 1;
  CURRENCY_EUR = 2;
}

// Money represents a monetary amount in minor units.
message Money {
  Currency currency = 1;
  int64 units = 2;
  map<string, string> labels = 3;

  oneof source {
    string card_id = 4;
    string bank_id = 5;
  }
}

service BillingService {
  rpc Charge(Money) returns (Money);
  rpc StreamCharges(stream Money) returns (stream Money);
}
"#;

#[test]
fn protobuf_catalog_selection_and_parse() {
    let by_name = Language::named("protobuf").expect("protobuf in catalog");
    let by_path = Language::from_path("api/v1/billing.proto").expect(".proto extension");
    assert_eq!(by_name.selection_name(), "protobuf");
    assert_eq!(by_path.selection_name(), "protobuf");
    assert_eq!(Language::PROTOBUF.selection_name(), "protobuf");
    assert_eq!(by_name.abi_version(), 15);
    assert!(by_name.is_parseable());

    let mut parser = Parser::new();
    parser.set_language(&by_name).expect("set_language");
    let tree = parser.parse(SAMPLE_PROTO3, None).expect("parse proto3");
    assert!(
        !tree.has_error(),
        "unexpected parse error: {}",
        tree.root_node().to_sexp()
    );
    assert_eq!(tree.root_node().kind(), "source_file");
}

#[test]
fn protobuf_all_shipped_query_packs_compile_and_tags_extract() {
    let lang = Language::PROTOBUF;
    let packs = ["folds", "highlights", "indents", "injections", "tags"];
    for pack in packs {
        let text = lang
            .query_pack_text(pack)
            .unwrap_or_else(|| panic!("missing query pack {pack}"))
            .unwrap_or_else(|err| panic!("unreadable query pack {pack}: {err}"));
        let query = Query::new(&lang, text)
            .unwrap_or_else(|err| panic!("failed to compile {pack} query pack: {err}"));
        assert!(query.pattern_count() > 0, "{pack} pack has zero patterns");
    }

    let mut parser = Parser::new();
    parser.set_language(&lang).expect("set_language");
    let tree = parser.parse(SAMPLE_PROTO3, None).expect("parse proto3");

    let highlights_src = lang.query_pack_text("highlights").unwrap().unwrap();
    let highlights = Query::new(&lang, highlights_src).expect("compile highlights");
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&highlights, tree.root_node(), SAMPLE_PROTO3.as_bytes());
    let mut match_count = 0_usize;
    while matches.next().is_some() {
        match_count += 1;
    }
    assert!(match_count >= 10, "expected >= 10 highlight matches, got {match_count}");

    let tags = tree.tags().expect("extract protobuf tags");
    let names: Vec<(&str, bool)> = tags
        .iter()
        .map(|t| (&SAMPLE_PROTO3[t.name_range.clone()], t.is_definition))
        .collect();
    assert!(names.contains(&("acme.billing.v1", true)));
    assert!(names.contains(&("Currency", true)));
    assert!(names.contains(&("CURRENCY_USD", true)));
    assert!(names.contains(&("Money", true)));
    assert!(names.contains(&("BillingService", true)));
    assert!(names.contains(&("Charge", true)));
    assert!(names.contains(&("Currency", false)));
    assert!(names.contains(&("Money", false)));
}

#[test]
fn protobuf_incremental_edit_and_malformed_recovery() {
    let lang = Language::PROTOBUF;
    let mut parser = Parser::new();
    parser.set_language(&lang).expect("set_language");

    let src1 = "syntax = \"proto3\";\nmessage User {\n  string name = 1;\n}\n";
    let mut tree = parser.parse(src1, None).expect("parse");
    assert!(!tree.has_error());

    let insert = "  int32 age = 2;\n";
    let insert_at = src1.find("}\n").unwrap();
    let mut src2 = String::with_capacity(src1.len() + insert.len());
    src2.push_str(&src1[..insert_at]);
    src2.push_str(insert);
    src2.push_str(&src1[insert_at..]);
    tree.edit(&InputEdit {
        start_byte: insert_at,
        old_end_byte: insert_at,
        new_end_byte: insert_at + insert.len(),
        start_position: Point::new(3, 0),
        old_end_position: Point::new(3, 0),
        new_end_position: Point::new(4, 0),
    });
    let reparsed = parser.parse(&src2, Some(&tree)).expect("reparse");
    assert!(!reparsed.has_error());
    let changed: Vec<_> = tree.changed_ranges(&reparsed).collect();
    assert!(!changed.is_empty(), "expected non-empty changed ranges");

    let broken = "syntax = \"proto3\";\nmessage Broken {\n  string a = \n}\nmessage Good {\n  int32 id = 1;\n}\n";
    let broken_tree = parser.parse(broken, None).expect("parse broken");
    assert!(broken_tree.has_error());
    assert!(broken_tree.root_node().to_sexp().contains("message"));
}

#[test]
fn protobuf_large_schema_linear_parse() {
    let lang = Language::PROTOBUF;
    let mut parser = Parser::new();
    parser.set_language(&lang).expect("set_language");

    let mut big = String::with_capacity(128 * 1024);
    big.push_str("syntax = \"proto3\";\npackage bench.v1;\n");
    for i in 0..1000 {
        let _ = writeln!(
            big,
            "message Msg{i} {{\n  string id = 1;\n  int64 count = 2;\n}}"
        );
    }

    let start = Instant::now();
    let tree = parser.parse(&big, None).expect("parse large schema");
    let elapsed = start.elapsed();
    assert!(!tree.has_error());
    assert!(
        elapsed.as_millis() < 2000,
        "parsing 1000-message proto took {elapsed:?}"
    );
}
