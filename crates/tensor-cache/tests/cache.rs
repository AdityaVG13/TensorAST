//! Causal cache hit, invalidation, negative-receipt, and eviction tests.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::sync::OnceLock;
use tensor_cache::{Cache, Key, Stats};
use tensor_index::Workspace;
use tensor_lens::{Lens, LensError};
use tensor_syntax::Language;

fn rust() -> &'static Language {
    static RUST: OnceLock<Language> = OnceLock::new();
    RUST.get_or_init(|| Language::named("rust").expect("roster"))
}

fn single_file_workspace() -> &'static Workspace {
    static WS: OnceLock<Workspace> = OnceLock::new();
    WS.get_or_init(|| {
        let mut workspace = Workspace::new();
        workspace
            .ingest("a.rs", rust(), "fn helper() {}\nfn main() { helper(); }\n")
            .expect("ingest");
        workspace
    })
}

fn two_file_workspace() -> &'static Workspace {
    static WS: OnceLock<Workspace> = OnceLock::new();
    WS.get_or_init(|| {
        let mut workspace = single_file_workspace().clone();
        workspace.ingest("b.rs", rust(), "fn other() {}\n").expect("b");
        workspace
    })
}

#[test]
fn dependency_fingerprints_keep_unrelated_views_valid() {
    let rust = rust();
    let mut workspace = two_file_workspace().clone();

    let mut cache = Cache::new();
    let first = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("first");
    let second = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("second");
    assert_eq!(first, second);
    assert_eq!(
        cache.stats(),
        Stats {
            hits: 1,
            misses: 1
        }
    );

    workspace
        .update("b.rs", rust, "fn other() {}\nfn later() {}\n")
        .expect("b update");
    let third = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("third");
    assert_eq!(third, first);
    assert_eq!(cache.stats().hits, 2);
    assert_eq!(cache.stats().misses, 1);

    workspace
        .update(
            "a.rs",
            rust,
            "fn helper() {}\nfn main() { helper(); helper(); }\n",
        )
        .expect("a update");
    let changed = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("changed");
    assert_eq!(changed.edges.len(), 2);
    assert_eq!(cache.stats().misses, 2);
    assert_eq!(cache.stats().hits, 2);

    // A new file can add a definition with the same name; the recorded files
    // alone cannot see it, so the definition set is checked too.
    workspace
        .ingest("c.rs", rust, "fn main() {}\n")
        .expect("c");
    let widened = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("widened");
    assert_eq!(widened.nodes.len(), 2);
    assert_eq!(cache.stats().misses, 3);

    cache.invalidate(widened.receipt.frontier());
    assert!(cache.is_empty());
}

#[test]
fn inverted_tile_index_evicts_only_dependent_views() {
    let rust = rust();
    let mut workspace = two_file_workspace().clone();
    let mut cache = Cache::new();
    let _ = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("main");
    let _ = cache
        .get_or_materialize(&workspace, Lens::Definitions, "other", 8)
        .expect("other");
    assert_eq!(cache.len(), 2);
    assert_eq!(cache.dependents("a.rs"), 1);
    assert_eq!(cache.dependents("b.rs"), 1);

    let before = workspace.clone();
    workspace
        .update("b.rs", rust, "fn other() {}\nfn later() {}\n")
        .expect("b update");
    cache.invalidate_changed(&before, &workspace);
    assert_eq!(cache.len(), 1, "only the b.rs tile was evicted");
    assert_eq!(cache.dependents("a.rs"), 1);
    assert_eq!(cache.dependents("b.rs"), 0);

    let _ = cache
        .get_or_materialize(&workspace, Lens::Calls, "main", 8)
        .expect("main again");
    assert_eq!(cache.stats().hits, 1);
    assert_eq!(cache.stats().misses, 2);
    assert!((cache.reuse_quotient() - 1.0 / 3.0).abs() < f64::EPSILON);

    let before = workspace.clone();
    workspace
        .update("a.rs", rust, "fn helper() {}\nfn main() { helper(); }\nfn more() {}\n")
        .expect("a update");
    cache.invalidate_changed(&before, &workspace);
    assert!(cache.is_empty());
    assert_eq!(cache.dependents("a.rs"), 0);
}

fn definition_key(name: &str) -> Key {
    Key {
        lens: Lens::Definitions,
        name: name.into(),
        budget: 8,
    }
}

#[test]
fn promotion_estimator_evicts_the_coldest_tile() {
    let workspace = two_file_workspace();

    let mut cache = Cache::with_capacity(1);
    cache
        .get_or_materialize(workspace, Lens::Definitions, "main", 8)
        .expect("main");
    assert_eq!(cache.promotion_score(&definition_key("main")), 0);
    assert!(cache.promote(&definition_key("main")));
    assert_eq!(cache.promotion_score(&definition_key("main")), 1);

    cache
        .get_or_materialize(workspace, Lens::Definitions, "other", 8)
        .expect("other");
    assert_eq!(cache.len(), 1, "capacity one evicts the colder tile");
    assert_eq!(cache.promotion_score(&definition_key("other")), 0);

    cache
        .get_or_materialize(workspace, Lens::Definitions, "main", 8)
        .expect("main hit");
    assert_eq!(cache.stats().hits, 1);
    assert_eq!(cache.promotion_score(&definition_key("main")), 2);
}

#[test]
fn boundary_capsule_matches_the_workspace_horizon() {
    let mut workspace = single_file_workspace().clone();
    let mut cache = Cache::new();
    cache
        .get_or_materialize(&workspace, Lens::Definitions, "main", 8)
        .expect("main");
    let key = definition_key("main");
    let boundary = cache.boundary(&workspace, &key).expect("boundary");
    assert_eq!(boundary.entries().len(), 1);
    assert!(boundary.within(&Cache::horizon(&workspace)));
    workspace
        .update(
            "a.rs",
            rust(),
            "fn helper() {}\nfn main() { helper(); helper(); }\n",
        )
        .expect("update");
    assert!(!boundary.within(&Cache::horizon(&workspace)));
}

#[test]
fn missing_name_is_receipted_and_reused_until_the_horizon_changes() {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.rs", rust, "fn helper() {}\n")
        .expect("a");
    let mut cache = Cache::new();
    let key = definition_key("absent");
    assert!(matches!(
        cache.get_or_materialize(&workspace, Lens::Definitions, "absent", 8),
        Err(LensError::MissingName)
    ));
    let receipt = cache.negative_receipt(&key).expect("negative");
    assert_eq!(receipt.frontier(), workspace.fingerprint());
    assert_eq!(receipt.residue(), "no definition with this name");

    assert!(matches!(
        cache.get_or_materialize(&workspace, Lens::Definitions, "absent", 8),
        Err(LensError::MissingName)
    ));
    assert_eq!(cache.stats().hits, 1, "the negative is a hit, not a rescan");

    workspace
        .ingest("b.rs", rust, "fn absent() {}\n")
        .expect("b");
    let view = cache
        .get_or_materialize(&workspace, Lens::Definitions, "absent", 8)
        .expect("view");
    assert_eq!(view.lens, Lens::Definitions);
    assert!(!view.nodes.is_empty());
    assert!(cache.negative_receipt(&key).is_none());
}

#[test]
fn latency_q99_reports_the_recorded_tail() {
    let mut cache = Cache::new();
    assert_eq!(cache.latency_q99(), None);
    for micros in 1..=100 {
        cache.record_latency(micros);
    }
    assert_eq!(cache.latency_q99(), Some(99));
    for micros in 1..=4096 {
        cache.record_latency(micros);
    }
    assert_eq!(cache.latency_q99(), Some(4056));
}
