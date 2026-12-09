//! Run with: `cargo run -p tensor-syntax --example parse_query`
//! Only the public facade is imported; no grammar compiler is needed.
//!
//! `Query::new` compiles the query text, so this example needs the crate's
//! default `engine-compiler` feature; `--no-default-features` is not a
//! supported way to run it.
#![allow(clippy::expect_used)]

use tensor_syntax::{LanguageBundle, Parser, Query, QueryCursor, StreamingIterator};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bundle = LanguageBundle::builtins();
    let cases = [
        ("rust", "fn kept() {}", "source_file", "function_item"),
        (
            "javascript",
            "function kept() {}",
            "program",
            "function_declaration",
        ),
        (
            "python",
            "def kept():\n  return 1\n",
            "module",
            "function_definition",
        ),
        (
            "go",
            "package main\nfunc kept() {}\n",
            "source_file",
            "package_clause",
        ),
        ("json", "{\"ok\":true}", "document", "object"),
    ];
    for (name, source, root_kind, first_kind) in cases {
        let language = bundle.named(name)?.expect("shipped grammar");
        let mut parser = Parser::new();
        parser.set_language(&language).expect("loaded language");
        let tree = parser.parse(source, None).expect("parse completed");
        assert!(!tree.has_error());
        assert_eq!(tree.root_node().kind(), root_kind);
        assert_eq!(
            tree.root_node().named_child(0).expect("child").kind(),
            first_kind
        );
        drop(parser);
        if name == "rust" {
            let query = Query::new(&language, "(function_item name: (identifier) @name)")?;
            let mut cursor = QueryCursor::new();
            let mut matches = cursor.matches(&query, tree.root_node(), source);
            let hit = matches.next().expect("one function");
            let name_node = hit.captures[0].node;
            assert_eq!(name_node.utf8_text(source.as_bytes())?, "kept");
            assert!(matches.next().is_none());
            println!("rust query name=kept");
        }
        println!("{name} root={root_kind} first={first_kind} retained=true");
    }
    Ok(())
}
