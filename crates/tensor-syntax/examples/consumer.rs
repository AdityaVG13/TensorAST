//! The extracted-package consumer: `cargo run -p tensor-syntax --example consumer
//! -- ARTIFACT [BUILTIN_ARTIFACT]`.
//!
//! One program proves the shipped crate works outside the repository: built-in
//! Rust, a layout grammar (`python`) and a format (`json`) parse valid and
//! damaged source, a query yields ordered captures, an edit re-parses with
//! changed ranges, public states/lookahead and vocabulary metadata come from the
//! embedded image, owners can be dropped while a tree stays valid, and a
//! caller-supplied artifact loads through the ordinary loader beside a
//! name-colliding built-in. A rejected artifact publishes nothing and leaves the
//! previously retained language usable.
//!
//! Every line this program prints is deterministic, so an extraction hashes the
//! transcript instead of trusting a green exit status. `ARTIFACT` is the
//! extraction's `mini.tlang`; `BUILTIN_ARTIFACT` is optional and, when given,
//! must be one built-in's language file (`src/languages/<name>.tlang.gz` in the
//! checkout, `tensorast path <name>` in a store), which exercises a supplied
//! file whose display name collides with a roster entry.
//!
//! `Query::new` compiles query text, so the query sections need the default
//! `engine-compiler` feature. With `--no-default-features` they print `skipped`
//! and the rest of the contract still runs.
use std::process::ExitCode;

use tensor_syntax::{InputEdit, Language, LanguageBundle, Parser, Point};

#[cfg(feature = "engine-compiler")]
use tensor_syntax::{Query, QueryCursor, StreamingIterator as _};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("consumer: {error}");
            ExitCode::from(1)
        }
    }
}

#[allow(clippy::too_many_lines)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let artifact = std::env::args().nth(1).ok_or("usage: consumer ARTIFACT")?;
    let bundle = LanguageBundle::builtins();

    // Built-in Rust: valid source, exact field, complete span.
    let rust = bundle.named("rust")?.ok_or("rust is shipped")?;
    let source = "fn add(a: i32) -> i32 { a + 1 }";
    let tree = rust.parse(source);
    assert!(!tree.has_error(), "valid Rust reported an error");
    assert_eq!(tree.root_node().kind(), "source_file");
    let item = tree.root_node().named_child(0).ok_or("one item")?;
    assert_eq!(item.kind(), "function_item");
    let name = item.child_by_field_name("name").ok_or("name field")?;
    let name_text = name.utf8_text(source.as_bytes())?;
    assert_eq!(name_text, "add");
    println!(
        "rust valid root={} item={} name={name_text} span={}..{}",
        tree.root_node().kind(),
        item.kind(),
        item.start_byte(),
        item.end_byte()
    );

    // Damaged input is a result, not a refusal.
    let damaged = rust.parse("fn add(a: i32) -> i32 {");
    assert!(damaged.has_error(), "unterminated body reported no error");
    println!(
        "rust damaged root={} error={} children={}",
        damaged.root_node().kind(),
        damaged.has_error(),
        damaged.root_node().child_count()
    );

    // A layout grammar and a format, through the same engine and entry point.
    let python = bundle.named("python")?.ok_or("python is shipped")?;
    let python_tree = python.parse("def kept():\n  return 1\n");
    assert_eq!(python_tree.root_node().kind(), "module");
    let json = bundle.named("json")?.ok_or("json is shipped")?;
    let json_tree = json.parse("[1, true]");
    assert_eq!(
        json_tree.root_node().to_sexp(),
        "(document (array (number) (true)))"
    );
    println!(
        "python layout root={} first={} error={}",
        python_tree.root_node().kind(),
        python_tree
            .root_node()
            .named_child(0)
            .ok_or("one definition")?
            .kind(),
        python_tree.has_error()
    );
    println!("json format sexp={}", json_tree.root_node().to_sexp());

    // A rich query with ordered captures.
    #[cfg(feature = "engine-compiler")]
    {
        let query = Query::new(&rust, "(function_item name: (identifier) @name) @item")?;
        let name_index = query.capture_index_for_name("name").ok_or("name capture")?;
        let item_index = query.capture_index_for_name("item").ok_or("item capture")?;
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&query, tree.root_node(), source);
        let hit = matches.next().ok_or("one match")?;
        let order: Vec<&str> = hit
            .captures
            .iter()
            .map(|capture| query.capture_names()[capture.index as usize])
            .collect();
        let text = hit
            .captures
            .iter()
            .find(|capture| capture.index == name_index)
            .ok_or("name capture present")?
            .node
            .utf8_text(source.as_bytes())?;
        assert_eq!(text, "add");
        println!(
            "query matches=1 captures={} order={} name_indices={name_index},{item_index} text={text}",
            query.capture_names().len(),
            order.join(",")
        );
        assert!(matches.next().is_none(), "one function only");
        assert!(Query::new(&rust, "(function_item)").is_ok());
    }
    #[cfg(not(feature = "engine-compiler"))]
    println!("query skipped=compiler-free");

    // An edit re-parses against the old tree and reports changed ranges.
    let edit_byte = source.find("a + 1").ok_or("pattern")? + 4;
    let edited_source = "fn add(a: i32) -> i32 { a + 2 }";
    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: edit_byte,
        old_end_byte: edit_byte + 1,
        new_end_byte: edit_byte + 1,
        start_position: Point::new(0, edit_byte),
        old_end_position: Point::new(0, edit_byte + 1),
        new_end_position: Point::new(0, edit_byte + 1),
    });
    let mut parser = Parser::new();
    parser.set_language(&rust)?;
    let reparsed = parser.parse(edited_source, Some(&old)).ok_or("reparse")?;
    let changed: Vec<_> = old.changed_ranges(&reparsed).collect();
    let edited_name = reparsed.root_node().named_child(0).ok_or("one item")?;
    let edited_name = edited_name.child_by_field_name("name").ok_or("name")?;
    assert_eq!(edited_name.utf8_text(edited_source.as_bytes())?, "add");
    // A same-width literal replacement changes no structure, only source bytes.
    assert_eq!(
        reparsed.root_node().to_sexp(),
        tree.root_node().to_sexp(),
        "one-token replacement changed the tree shape"
    );
    println!(
        "edit changed={} first={}..{} name={} sexp={} error={}",
        changed.len(),
        changed.first().map_or(0, |range| range.start_byte),
        changed.first().map_or(0, |range| range.end_byte),
        edited_name.utf8_text(edited_source.as_bytes())?,
        reparsed.root_node().to_sexp(),
        reparsed.has_error()
    );

    // Public states, lookahead and vocabulary, all from the embedded image.
    let keyword = item.child(0).ok_or("fn keyword")?;
    let state = keyword.parse_state();
    let mut lookahead = rust.lookahead_iterator(state).ok_or("valid state")?;
    let names: Vec<&str> = lookahead.iter_names().collect();
    assert!(names.contains(&"fn"), "the state does not admit its own token");
    assert!(rust.node_kind_count() > usize::from(item.kind_id()));
    println!(
        "states parse_state_count={} node_state={state} next={} lookahead={} kinds={} fields={}",
        rust.parse_state_count(),
        keyword.next_parse_state(),
        names.iter().take(8).copied().collect::<Vec<_>>().join(","),
        rust.node_kind_count(),
        rust.field_count()
    );
    println!(
        "vocab kind_for_id={:?} field_name={:?}",
        rust.node_kind_for_id(item.kind_id()),
        rust.field_name_for_id(1)
    );

    // Owners move and drop; retained trees stay valid.
    let moved = {
        let language = Language::named("json").ok_or("json")?;
        language.parse("[1, true]")
    };
    assert_eq!(moved.root_node().kind(), "document");
    println!("owners moved_sexp={}", moved.root_node().to_sexp());

    // A caller-supplied artifact is data, never a roster entry.
    let bytes = std::fs::read(&artifact)?;
    let supplied = Language::from_bytes(&bytes)?;
    assert_eq!(supplied.name().ok_or("artifact name")?, "mini");
    assert!(
        Language::named("mini").is_none(),
        "a supplied artifact became a built-in"
    );
    let supplied_tree = supplied.parse("\"ok\"");
    assert_eq!(supplied_tree.root_node().kind(), "source");
    println!(
        "supplied name={} abi={} kinds={} root={} error={} roster=absent",
        supplied.name().ok_or("name")?,
        supplied.abi_version(),
        supplied.node_kind_count(),
        supplied_tree.root_node().kind(),
        supplied_tree.has_error()
    );
    #[cfg(feature = "engine-compiler")]
    {
        let query = Query::new(&supplied, "(string_literal) @literal")?;
        println!(
            "supplied query=compiled patterns={} captures={}",
            query.pattern_count(),
            query.capture_names().len()
        );
    }

    // A supplied file named like a built-in keeps its own owner.
    if let Some(builtin) = std::env::args().nth(2) {
        let collision = Language::from_bytes(&std::fs::read(&builtin)?)?;
        // The pinned JSON grammar is ABI 14: like the reference, `name()` is `None`.
        assert_eq!(collision.name(), None);
        assert_eq!(collision.parse("[1]").root_node().kind(), "document");
        let roster_json = Language::named("json").ok_or("json is a roster entry")?;
        assert_eq!(roster_json.parse("[1]").root_node().kind(), "document");
        println!("collision supplied=json roster_owner=json");
    }

    // Rejection publishes nothing and damages nothing already retained.
    assert!(Language::from_bytes(b"not a language file").is_err());
    let survived = supplied.parse("\"still\"");
    assert_eq!(survived.root_node().kind(), "source");
    println!("refusal rejected=true prior_owner=usable");
    Ok(())
}
