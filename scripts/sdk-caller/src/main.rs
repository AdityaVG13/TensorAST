//! Compiler-free caller of extracted Cargo archives, not workspace sources.
use tensor_cache::Cache;
use tensor_epoch::{Catalog, EpochStore};
use tensor_identity::{Channel, Family, Grade, Index};
use tensor_index::Workspace;
use tensor_lens::Lens;
use tensor_receipt::{Receipt, Verifier};
use tensor_relation::{Counting, INVOKE, RelationStore, SCHEMA_DIGEST, SCHEMA_VERSION};
use tensor_syntax::{
    InputEdit, Language, Parser, Point, Query, QueryCursor, StreamingIterator,
};
use tensor_vault::Vault;

fn main() {
    assert_eq!(env!("CARGO_PKG_VERSION"), "0.1.0");
    // The roster count is catalog data, so this caller asserts the shape it can
    // check from outside: a non-empty roster of distinct selection names. The
    // packaged `roster` lane qualifies the exact shipped set.
    let roster = Language::all();
    assert!(!roster.is_empty());
    let mut names: Vec<&str> = roster.iter().map(Language::selection_name).collect();
    names.sort_unstable();
    let distinct = names.len();
    names.dedup();
    assert_eq!(names.len(), distinct, "roster repeats a selection name");

    assert!(Language::from_bytes(b"not a language").is_err());
    let rust = Language::RUST.parse("fn kept() {}");
    assert_eq!(rust.root_node().kind(), "source_file");
    assert_eq!(rust.query("(function_item) @f").unwrap().len(), 1);

    let source = "fn helper() {}\nfn main() { helper(); }\n";
    let tree = Language::RUST.parse(source);
    let index = Index::build("main.rs", &tree, source.as_bytes()).unwrap();
    assert_eq!(index.source(), source.as_bytes());
    assert_eq!(
        index
            .orbits()
            .iter()
            .filter(|orbit| orbit.name() == "helper")
            .count(),
        1
    );
    assert_eq!(index.relations().len(), 1);
    assert!(matches!(index.relations()[0].family(), Family::Invoke));
    let mut workspace = Workspace::new();
    workspace
        .ingest("main.rs", &Language::RUST, source)
        .unwrap();
    let helper = workspace.definitions("helper")[0].orbit.id();
    let main = workspace.definitions("main")[0].orbit.id();
    let store = RelationStore::from_workspace(&workspace);
    assert_eq!(store.edges_to(helper, Some(INVOKE)).len(), 1);
    let counted = store.contract(main, helper, 2, &Counting);
    assert_eq!(*counted.weight(), 1);
    assert!(!counted.truncated());
    let view = Lens::Calls.materialize(&workspace, "main", 16).unwrap();
    assert_eq!(view.edges.len(), 1);
    let frontier = workspace.fingerprint_of(view.dependencies());
    assert_eq!(
        Verifier::new(frontier, Grade::E2, true).verify(&view.receipt),
        Ok(())
    );
    let mut cache = Cache::new();
    let cached = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 16)
        .unwrap();
    assert_eq!(cached, view);
    let _ = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 16)
        .unwrap();
    assert_eq!(cache.stats().hits, 1);
    assert_eq!(SCHEMA_VERSION, 2);
    assert_eq!(tensor_relation::schema_digest(), SCHEMA_DIGEST);
    let directory = std::env::temp_dir().join(format!("ta-package-{}", std::process::id()));
    let saved = store.save(&directory).unwrap();
    assert_eq!(
        RelationStore::open(&directory, saved.digest()).unwrap(),
        store
    );

    let vault =
        Vault::new(std::env::temp_dir().join(format!("ta-package-vault-{}", std::process::id())))
            .unwrap();
    let blob = vault.put(b"stage0").unwrap();
    assert_eq!(vault.get(blob).unwrap(), b"stage0");
    let epoch_dir = std::env::temp_dir().join(format!("ta-package-epoch-{}", std::process::id()));
    let epoch = EpochStore::new(&epoch_dir).unwrap();
    let epoch_blob = epoch.vault().put(b"stage0").unwrap();
    let segments = Catalog::new(vec![epoch_blob]).unwrap();
    let packs = Catalog::new(Vec::new()).unwrap();
    let root = epoch
        .root(
            None,
            epoch.vault().put(b"vault").unwrap(),
            &segments,
            &packs,
            epoch.vault().put(b"receipt").unwrap(),
        )
        .unwrap();
    let epoch_id = epoch.commit(&root, None).unwrap();
    assert_eq!(epoch.current().unwrap(), Some(epoch_id));

    let receipt = Receipt::new(
        tensor_digest::sha256(b"frontier"),
        vec![tensor_digest::sha256(b"rules")],
        Grade::E2,
        Channel::Derived,
        tensor_digest::sha256(b"result"),
        "no dynamic calls",
    );
    assert_eq!(
        Verifier::new(tensor_digest::sha256(b"frontier"), Grade::E2, true).verify(&receipt),
        Ok(())
    );
    assert!(
        tensor_codemode::execute(r#"{"op":"parse","language":"rust","source":"fn kept() {}"}"#)
            .contains("ok")
    );

    // Caller-supplied artifact: the repository's own invented grammar, built by
    // the same writer as every shipped image and deliberately absent from the
    // roster. The SDK ships it as `mini.tlang`.
    let bytes = std::fs::read(std::env::args().nth(1).expect("supplied image")).unwrap();
    let supplied = Language::from_bytes(&bytes).unwrap();
    assert_eq!(supplied.name(), Some("mini"));
    assert!(Language::named("mini").is_none());
    let query = Query::new(&supplied, "(string_literal) @literal").unwrap();
    let mut parser = Parser::new();
    parser.set_language(&supplied).unwrap();
    drop((bytes, supplied));
    let source = String::from("\"ab\"");
    let tree = parser.parse(&source, None).unwrap();
    drop((source, parser));
    assert!(!tree.has_error());
    assert_eq!(tree.root_node().kind(), "source");
    let matched = {
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(&query, tree.root_node(), tree.source());
        matches.next().is_some()
    };
    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: 1,
        old_end_byte: 2,
        new_end_byte: 2,
        start_position: Point::new(0, 1),
        old_end_position: Point::new(0, 2),
        new_end_position: Point::new(0, 2),
    });
    let mut parser = Parser::new();
    parser.set_language(&tree.language()).unwrap();
    drop(tree);
    let edited = parser.parse("\"zb\"", Some(&old)).unwrap();
    assert!(!edited.has_error());
    assert_eq!(edited.root_node().kind(), "source");
    println!(
        "builtins={} rust=parse+query+identity+workspace+relation+roots+lens+cache+receipt+codemode supplied=mini roster_entry=none matched={matched} owners+query+edit=ok",
        roster.len()
    );
}
