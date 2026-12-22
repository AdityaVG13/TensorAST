//! Programmatic JSON tool-calling surface tests.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use tensor_json::{Value, json};
use tensor_codemode::{execute, execute_session, parse_sexp, query_texts};

#[path = "support/json_call.rs"]
mod json_call;
#[path = "support/sources.rs"]
mod sources;

use json_call::json_call;
use sources::HELPER_MAIN;

fn rust_lens_call(
    path: &str,
    source: &str,
    lens: &str,
    name: &str,
    budget: u64,
    mode: &str,
) -> Value {
    json_call(&json!({
        "op": "lens",
        "language": "rust",
        "path": path,
        "source": source,
        "lens": lens,
        "name": name,
        "budget": budget,
        "mode": mode,
    }))
}

#[test]
fn parse_and_query_share_the_public_core() {
    assert!(
        parse_sexp("rust", "fn kept() {}")
            .expect("parse")
            .contains("function_item")
    );
    assert_eq!(
        query_texts(
            "rust",
            "fn kept() {}",
            "(function_item name: (identifier) @name)"
        )
        .expect("query"),
        ["kept"]
    );
}

#[test]
fn json_calls_fail_closed_and_never_panic() {
    assert!(
        execute(r#"{"op":"parse","language":"rust","source":"fn kept() {}"}"#)
            .contains("\"ok\":true")
    );
    assert!(execute(r#"{"op":"query","language":"rust","source":"fn kept() {}","query":"(function_item name: (identifier) @name)"}"#).contains("kept"));
    assert!(execute(r#"{"op":"parse","language":"missing","source":""}"#).contains("\"ok\":false"));
    assert!(execute("not json").contains("\"ok\":false"));
}

#[test]
fn request_size_is_bounded_by_the_host_not_by_the_json_defaults() {
    let defaults = tensor_json::Limits::default();
    let small = r#"{"op":"parse","language":"json","source":"1"}"#;
    let expected = execute(small);
    assert!(expected.contains("\"ok\":true"), "{expected}");

    let long = format!("{small}{}", " ".repeat(defaults.max_bytes));
    assert_eq!(execute(&long), expected);
    assert!(execute_session(&long).contains("unknown"), "decoded, then refused by op");
    drop(long);

    let wide = small.replacen('{', &format!("{{\"ignored\":[0{}],", ",0".repeat(defaults.max_values)), 1);
    assert_eq!(execute(&wide), expected);

    let deep = small.replacen('{', &format!("{{\"ignored\":{}{},", "[".repeat(128), "]".repeat(128)), 1);
    assert!(execute(&deep).contains("max_depth"));
}

#[test]
fn cli_reports_input_errors_instead_of_succeeding_silently() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_tensor-codemode"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start CodeMode");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(&[0xff, b'\n'])
        .expect("invalid UTF-8 request");
    let output = child.wait_with_output().expect("CodeMode exit");
    assert!(
        !output.status.success(),
        "input failure must not become successful EOF"
    );
    assert!(
        output.stdout.is_empty(),
        "no successful reply may be fabricated"
    );
    assert!(!output.stderr.is_empty(), "the IO failure must be reported");
}

#[test]
fn lens_op_returns_a_view_with_a_checkable_receipt() {
    let value = rust_lens_call("a.rs", HELPER_MAIN, "calls", "main", 8, "exact");
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["edges"].as_array().expect("edges").len(), 1);
    assert_eq!(value["view"]["receipt"]["grade"], "E2");
    assert!(
        !value["view"]["receipt"]["frontier"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    let dependencies = value["view"]["dependencies"]
        .as_array()
        .expect("dependencies");
    assert_eq!(dependencies.len(), 1);
    assert_eq!(dependencies[0]["path"], "a.rs");
    assert!(!dependencies[0]["digest"].as_str().unwrap().is_empty());
    assert!(
        !value["view"]["receipt"]["residue"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert_eq!(value["view"]["hologram"]["definitions"], 1);
    assert_eq!(value["view"]["hologram"]["included"], 1);
    assert_eq!(value["view"]["hologram"]["included_edges"], 1);
    assert_eq!(value["view"]["hologram"]["grade"], "E2");

    let value = rust_lens_call("d.rs", "struct S {}\nfn f(x: S) {}\n", "dataflow", "f", 8, "exact");
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["edges"].as_array().expect("edges").len(), 1);
    assert_eq!(value["view"]["edges"][0]["name"], "S");
    assert_eq!(value["view"]["receipt"]["grade"], "E2");

    let value = rust_lens_call("d.rs", "fn dup() {}\nfn dup() {}\n", "definitions", "dup", 1, "degrade");
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["nodes"].as_array().expect("nodes").len(), 1);
    assert!(
        value["view"]["receipt"]["residue"]
            .as_str()
            .unwrap()
            .contains("1 of 2")
    );

    let value = rust_lens_call("d.rs", "fn dup() {}\nfn dup() {}\n", "definitions", "dup", 1, "exact");
    assert_eq!(value["ok"], false);
    assert!(
        value["error"].as_str().unwrap().contains("needs 2 nodes"),
        "a refusal must name the exact requirement: {}",
        value["error"]
    );
    let value = json_call(&json!({
        "op": "lens", "language": "rust", "path": "a.rs",
        "source": HELPER_MAIN, "lens": "calls", "name": "main",
        "budget": 8, "mode": "exact", "tokens": 0
    }));
    assert_eq!(value["ok"], false);
    assert!(
        value["error"].as_str().unwrap().contains("token budget"),
        "a refusal must name the token budget: {}",
        value["error"]
    );
    let value = rust_lens_call("a.rs", HELPER_MAIN, "fields", "main", 8, "exact");
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["lens"], "fields");
    assert_eq!(value["view"]["fields"].as_array().expect("fields").len(), 4);
    assert_eq!(value["view"]["hologram"]["fields"], 4);
    assert_eq!(value["view"]["hologram"]["included_fields"], 4);
    let value = rust_lens_call("a.rs", HELPER_MAIN, "effect", "main", 8, "exact");
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["lens"], "effect");
    assert!(
        value["view"]["fields"]
            .as_array()
            .expect("fields")
            .is_empty()
    );

    let value = rust_lens_call("a.rs", HELPER_MAIN, "architecture", "main", 8, "exact");
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["lens"], "architecture");
    assert_eq!(value["view"]["modules"][0]["language"], "rust");
    assert_eq!(value["view"]["modules"][0]["definitions"], 1);
    assert_eq!(value["view"]["plan"]["nodes"][0], "main");

    let value = json_call(&json!({
        "op": "capsule", "language": "rust", "path": "a.rs",
        "source": HELPER_MAIN, "lens": "calls", "name": "main",
        "budget": 8, "mode": "exact", "tokens": 100, "expires": 3
    }));
    assert_eq!(value["ok"], true);
    assert_eq!(value["view"]["intent"]["lens"], "calls");
    assert_eq!(value["view"]["intent"]["tokens"], 100);
    assert_eq!(value["view"]["fuel"]["nodes"], 8);
    assert_eq!(value["view"]["expires_epoch"], 3);
    assert_eq!(value["view"]["ambiguous"], 0);
    assert_eq!(value["view"]["nodes"][0]["language"], "rust");
}

/// A capsule's `fuel` must report the ceilings the call actually granted. An
/// absent token limit is "no limit", so reporting `0` would claim the opposite
/// of what was granted; a malformed limit must refuse rather than become one.
#[test]
fn capsule_fuel_and_numeric_fields_report_what_was_granted() {
    let base = json!({
        "op": "capsule",
        "language": "rust",
        "path": "a.rs",
        "source": HELPER_MAIN,
        "lens": "calls",
        "name": "main",
        "budget": 8,
        "mode": "exact",
    });
    let request = |extra: Value| {
        let mut fields = (*base.as_object().expect("object")).clone();
        for (key, value) in extra.as_object().expect("object") {
            fields.insert(key.clone(), value.clone());
        }
        Value::Object(fields)
    };
    for (extra, expected) in [
        (json!({"tokens": 100, "expires": 3}), json!(100)),
        (json!({"expires": 3}), Value::Null),
        (json!({"tokens": null, "expires": 3}), Value::Null),
    ] {
        let value = json_call(&request(extra));
        assert_eq!(value["ok"], true, "{value}");
        assert_eq!(value["view"]["fuel"]["tokens"], expected, "{value}");
        assert_eq!(
            value["view"]["fuel"]["tokens"], value["view"]["intent"]["tokens"],
            "reported fuel must be the ceiling the call names: {value}"
        );
    }
    for field in ["budget", "tokens", "expires"] {
        for bad in [json!(-1), json!(1.5), json!("8"), json!(true)] {
            let mut extra = tensor_json::Map::new();
            extra.insert(field.to_owned(), bad.clone());
            let value = json_call(&request(Value::Object(extra)));
            assert_eq!(value["ok"], false, "{field}={bad} was accepted: {value}");
        }
    }
}
