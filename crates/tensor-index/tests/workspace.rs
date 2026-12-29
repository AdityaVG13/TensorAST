//! Workspace lifecycle: identity, explicit edits, bindings and snapshots.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use tensor_identity::{Event, ExternalBinding, Family, Index, Merge, OrbitId, Rename, Split, wire::put_str};
use tensor_index::{
    Branch, ExternalWorkspaceBinding, File, IngestError, Mutation, OpenError, Workspace, fossil,
    rebirth,
};
use tensor_syntax::Language;

const HELPER_MAIN: &str = "fn helper() {}\nfn main() { helper(); }\n";

fn rust() -> &'static Language {
    static RUST: OnceLock<Language> = OnceLock::new();
    RUST.get_or_init(|| Language::named("rust").expect("roster"))
}

fn directory(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ta-index-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ))
}

fn probe_index(path: &str, source: &str) -> Index {
    let tree = rust().parse(source);
    Index::build(path, &tree, source.as_bytes()).expect("probe")
}

fn orbit_span(index: &Index, name: &str) -> Range<usize> {
    index
        .orbits()
        .iter()
        .find(|orbit| orbit.name() == name)
        .expect(name)
        .span()
}

fn single_file_workspace() -> &'static Workspace {
    static WS: OnceLock<Workspace> = OnceLock::new();
    WS.get_or_init(|| {
        let mut workspace = Workspace::new();
        workspace
            .ingest("a.rs", rust(), HELPER_MAIN)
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

fn cross_file_unbound_workspace() -> &'static (Workspace, OrbitId, ExternalWorkspaceBinding) {
    static WS: OnceLock<(Workspace, OrbitId, ExternalWorkspaceBinding)> = OnceLock::new();
    WS.get_or_init(|| {
        let rust = rust();
        let mut workspace = Workspace::new();
        workspace
            .ingest("lib.rs", rust, "fn helper() {}\n")
            .expect("lib");
        workspace
            .ingest("use.rs", rust, "fn caller() { helper(); }\n")
            .expect("use");
        let (helper_id, helper_span) = {
            let file = workspace.file("lib.rs").expect("lib file");
            let helper = file
                .index()
                .orbits()
                .iter()
                .find(|orbit| orbit.name() == "helper")
                .expect("helper");
            (helper.id(), helper.span())
        };
        let call_span = workspace
            .file("use.rs")
            .expect("use file")
            .index()
            .references()
            .iter()
            .find(|reference| reference.name() == "helper")
            .expect("reference")
            .name_span();
        let record = ExternalWorkspaceBinding {
            adapter: "fixture".into(),
            source: "use.rs".into(),
            name: "helper".into(),
            span: call_span,
            target_file: "lib.rs".into(),
            target_span: helper_span,
        };
        (workspace, helper_id, record)
    })
}

fn cross_file_bound_workspace() -> &'static (Workspace, OrbitId) {
    static WS: OnceLock<(Workspace, OrbitId)> = OnceLock::new();
    WS.get_or_init(|| {
        let (mut workspace, helper_id, record) = cross_file_unbound_workspace().clone();
        let report = workspace.ingest_cross_bindings(std::slice::from_ref(&record));
        assert!(report.refused().is_empty());
        (workspace, helper_id)
    })
}

#[test]
fn files_keep_separate_identities_and_relations() {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.rs", rust, HELPER_MAIN)
        .expect("a");
    workspace
        .ingest("b.rs", rust, "fn helper() {}\nfn caller() { helper(); }\n")
        .expect("b");

    let definitions = workspace.definitions("helper");
    assert_eq!(definitions.len(), 2);
    assert_ne!(definitions[0].orbit.id(), definitions[1].orbit.id());
    assert_eq!(definitions[0].path, "a.rs");
    assert_eq!(definitions[1].path, "b.rs");

    for definition in definitions {
        let calls = workspace.relations_to(definition.orbit.id(), Some(Family::Invoke));
        assert_eq!(calls.len(), 1, "each file keeps its own call target");
        assert_eq!(calls[0].path, definition.path);
    }
}

#[test]
fn update_carries_identity_and_exposes_the_edit() {
    let rust = rust();
    let mut workspace = single_file_workspace().clone();
    let id = workspace.definitions("helper")[0].orbit.id();
    let source = "fn util() {}\nfn main() { util(); }\n";
    let probe = probe_index("a.rs", source);
    let util_span = orbit_span(&probe, "util");
    workspace
        .update_with_renames(
            "a.rs",
            rust,
            source,
            &[Rename {
                from: id,
                to: util_span,
            }],
        )
        .expect("update");

    let renamed = workspace.definitions("util");
    assert_eq!(renamed.len(), 1);
    assert_eq!(renamed[0].orbit.id(), id);
    assert!(workspace.saw(id, Event::Rename));
    assert_eq!(workspace.file("a.rs").expect("file").index().epoch(), 1);
    assert_eq!(workspace.relations_to(id, None).len(), 1);
}

#[test]
fn workspace_carries_explicit_split_and_merge_edits() {
    let rust = rust();
    let mut split_workspace = Workspace::new();
    split_workspace
        .ingest("a.rs", rust, "fn root() {}\n")
        .expect("ingest");
    let root = split_workspace.definitions("root")[0].orbit.id();
    let split_source = "fn left() {}\nfn right() {}\n";
    let split_probe = probe_index("a.rs", split_source);
    split_workspace
        .update_with_edits(
            "a.rs",
            rust,
            split_source,
            &[],
            &[Split {
                from: root,
                into: vec![orbit_span(&split_probe, "left"), orbit_span(&split_probe, "right")],
            }],
            &[],
        )
        .expect("split update");
    assert_eq!(split_workspace.definitions("left")[0].orbit.id(), root);
    assert_ne!(split_workspace.definitions("right")[0].orbit.id(), root);

    let mut merge_workspace = Workspace::new();
    merge_workspace
        .ingest("m.rs", rust, "fn left() {}\nfn right() {}\n")
        .expect("ingest");
    let left = merge_workspace.definitions("left")[0].orbit.id();
    let right = merge_workspace.definitions("right")[0].orbit.id();
    let merge_source = "fn merged() {}\n";
    let merge_probe = probe_index("m.rs", merge_source);
    merge_workspace
        .update_with_edits(
            "m.rs",
            rust,
            merge_source,
            &[],
            &[],
            &[Merge {
                from: vec![left, right],
                to: merge_probe.orbits()[0].span(),
            }],
        )
        .expect("merge update");
    assert_eq!(merge_workspace.definitions("merged")[0].orbit.id(), left);
    assert!(merge_workspace.saw(left, Event::Merge));
    assert!(merge_workspace.saw(right, Event::Merge));
}

#[test]
fn repeated_split_merge_cycles_keep_identity_and_never_reuse_a_retired_id() {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace
        .ingest("cycle.rs", rust, "fn item() {}\n")
        .expect("ingest");
    let item = workspace.definitions("item")[0].orbit.id();

    let rounds = 24;
    let mut branches = Vec::new();
    for round in 0..rounds {
        let split_source = "fn item() {}\nfn branch() {}\n";
        let split_probe = probe_index("cycle.rs", split_source);
        workspace
            .update_with_edits(
                "cycle.rs",
                rust,
                split_source,
                &[],
                &[Split {
                    from: item,
                    into: vec![orbit_span(&split_probe, "item"), orbit_span(&split_probe, "branch")],
                }],
                &[],
            )
            .expect("split");
        assert_eq!(workspace.definitions("item")[0].orbit.id(), item);
        let branch = workspace.definitions("branch")[0].orbit.id();
        assert_ne!(branch, item);
        assert!(workspace.saw(branch, Event::Birth));
        assert!(workspace.saw(item, Event::Split));

        let merge_source = "fn item() {}\n";
        let merge_probe = probe_index("cycle.rs", merge_source);
        workspace
            .update_with_edits(
                "cycle.rs",
                rust,
                merge_source,
                &[],
                &[],
                &[Merge {
                    from: vec![item, branch],
                    to: merge_probe.orbits()[0].span(),
                }],
            )
            .expect("merge");
        assert_eq!(workspace.definitions("item")[0].orbit.id(), item);
        assert!(workspace.definitions("branch").is_empty());
        assert_eq!(
            workspace.worldline(branch).expect("retired line").1.events(),
            &[Event::Birth, Event::Merge, Event::Retire][..]
        );
        assert_eq!(
            workspace.file("cycle.rs").expect("file").index().epoch(),
            u32::try_from(round * 2 + 2).expect("epoch")
        );
        branches.push(branch);
    }

    assert_eq!(branches.iter().copied().collect::<BTreeSet<_>>().len(), rounds);
    let index = workspace.file("cycle.rs").expect("file").index();
    assert_eq!(index.orbits().len(), 1);
    assert_eq!(index.retired(), branches.as_slice());
    let events = workspace.worldline(item).expect("item").1.events();
    assert_eq!(events.len(), rounds * 2 + 1);
    assert_eq!(events[events.len() - 2], Event::Split);
    assert_eq!(events[events.len() - 1], Event::Merge);
    assert_eq!(Index::decode(&index.encode()).expect("snapshot"), *index);
}

#[test]
fn ingest_and_update_refuse_the_wrong_lifecycle_call() {
    let rust = Language::named("rust").expect("roster");
    let mut workspace = Workspace::new();
    assert_eq!(
        workspace.update("a.rs", &rust, "fn a() {}\n"),
        Err(IngestError::MissingPath)
    );
    workspace.ingest("a.rs", &rust, "fn a() {}\n").expect("ingest");
    assert_eq!(
        workspace.ingest("a.rs", &rust, "fn a() {}\n"),
        Err(IngestError::DuplicatePath)
    );
    let python = Language::named("python").expect("roster");
    assert_eq!(
        workspace.update("a.rs", &python, "def a():\n    pass\n"),
        Err(IngestError::LanguageChanged)
    );
    assert_eq!(
        workspace.update_with_renames(
            "a.rs",
            &rust,
            "fn a() {}\n",
            &[Rename {
                from: OrbitId::birth(&["missing"]),
                to: 0..0,
            }],
        ),
        Err(IngestError::InvalidRename)
    );
}

#[test]
fn adapter_bindings_attach_to_the_workspace_and_its_root() {
    let rust = rust();
    let mut workspace = single_file_workspace().clone();
    let (helper_id, target_span, call_span) = {
        let file = workspace.file("a.rs").expect("file");
        let helper = file
            .index()
            .orbits()
            .iter()
            .find(|orbit| orbit.name() == "helper")
            .expect("helper");
        let call = file
            .index()
            .relations()
            .iter()
            .find(|relation| relation.name() == "helper")
            .expect("call");
        (helper.id(), helper.span(), call.name_span())
    };
    let record = ExternalBinding {
        adapter: "fixture".into(),
        name: "helper".into(),
        span: call_span,
        target: target_span,
    };
    let report = workspace
        .ingest_bindings("a.rs", "fixture", std::slice::from_ref(&record))
        .expect("bindings");
    assert_eq!(report.refused(), []);
    assert_eq!(workspace.bindings_to(helper_id).len(), 1);
    assert_eq!(workspace.bindings_named("helper").len(), 1);
    assert_eq!(
        workspace.bindings_named("helper")[0].1.evidence().grade(),
        tensor_identity::Grade::E3
    );
    workspace
        .ingest_bindings("a.rs", "fixture", std::slice::from_ref(&record))
        .expect("repeat");
    assert_eq!(workspace.bindings_named("helper").len(), 1, "batch replaces");

    let directory = directory("bind");
    let saved = workspace.save(&directory).expect("save");
    let reopened = Workspace::open(&directory, saved.digest()).expect("open");
    assert_eq!(reopened, workspace);
    assert_eq!(reopened.bindings_named("helper").len(), 1);

    workspace
        .update("a.rs", rust, "fn helper() {}\nfn main() { helper(); helper(); }\n")
        .expect("update");
    assert!(workspace.bindings_named("helper").is_empty(), "bindings are per epoch");
}

#[test]
fn cross_file_bindings_resolve_to_another_files_orbit() {
    let (mut workspace, helper_id, record) = cross_file_unbound_workspace().clone();
    let report = workspace.ingest_cross_bindings(std::slice::from_ref(&record));
    assert_eq!(report.refused(), []);
    assert_eq!(report.corroborated().len(), 1);
    assert_eq!(report.corroborated()[0].target(), helper_id);
    let bound = workspace.bindings_to(helper_id);
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].0, "use.rs");

    let directory = directory("cross");
    let saved = workspace.save(&directory).expect("save");
    let reopened = Workspace::open(&directory, saved.digest()).expect("open");
    assert_eq!(reopened.bindings_to(helper_id).len(), 1);

    let mut missing = record.clone();
    missing.target_file = "absent.rs".into();
    assert_eq!(
        workspace.ingest_cross_bindings(&[missing]).refused(),
        [(0, tensor_index::WorkspaceBindingRefusal::MissingTarget)]
    );
    let target_len = workspace
        .file("lib.rs")
        .expect("lib file")
        .source()
        .len();
    let mut wrong = record;
    wrong.target_span = target_len..target_len + 1;
    assert_eq!(
        workspace.ingest_cross_bindings(&[wrong]).refused(),
        [(0, tensor_index::WorkspaceBindingRefusal::BadTargetSpan)]
    );
}

#[test]
fn removing_a_file_drops_its_definitions_and_inbound_bindings() {
    let (mut workspace, helper_id) = cross_file_bound_workspace().clone();
    assert_eq!(workspace.bindings_to(helper_id).len(), 1);

    workspace.remove("lib.rs").expect("remove");
    assert!(workspace.file("lib.rs").is_none());
    assert!(workspace.definitions("helper").is_empty());
    assert!(workspace.bindings_to(helper_id).is_empty());
    assert!(workspace.file("use.rs").is_some());
    assert!(matches!(
        workspace.remove("lib.rs"),
        Err(IngestError::MissingPath)
    ));
}

#[test]
fn updating_a_file_drops_inbound_bindings_to_retired_definitions() {
    let (mut workspace, helper_id) = cross_file_bound_workspace().clone();
    assert_eq!(workspace.bindings_to(helper_id).len(), 1);

    workspace
        .update("lib.rs", rust(), "fn other() {}\n")
        .expect("update retires helper");
    assert!(workspace.definitions("helper").is_empty());
    assert!(workspace.bindings_to(helper_id).is_empty());

    let directory = directory("retire");
    let saved = workspace.save(&directory).expect("save");
    let reopened = Workspace::open(&directory, saved.digest()).expect("reopen");
    assert_eq!(reopened, workspace);
}

#[test]
fn workspace_snapshots_round_trip_with_queries_intact() {
    let python = Language::named("python").expect("roster");
    let mut workspace = Workspace::new();
    workspace
        .ingest("b.rs", rust(), HELPER_MAIN)
        .expect("rust");
    workspace
        .ingest("a.py", &python, "def helper():\n    pass\n\nhelper()\n")
        .expect("python");
    let bytes = workspace.bytes();
    let decoded = Workspace::decode(&bytes).expect("canonical workspace");
    assert_eq!(decoded, workspace);
    assert_eq!(decoded.definitions("helper").len(), 2);

    let directory = directory("snapshot");
    let saved = workspace.save(&directory).expect("save workspace");
    let reopened = Workspace::open(&directory, saved.digest()).expect("open workspace");
    assert_eq!(reopened, workspace);
    assert_eq!(
        reopened.file("a.py").expect("python file").source(),
        "def helper():\n    pass\n\nhelper()\n"
    );
    assert_eq!(reopened.definitions("helper").len(), 2);
}

#[test]
fn iteration_is_path_order_not_insertion_order() {
    let rust = Language::named("rust").expect("roster");
    let mut workspace = Workspace::new();
    workspace.ingest("z.rs", &rust, "fn z() {}\n").expect("z");
    workspace.ingest("a.rs", &rust, "fn a() {}\n").expect("a");
    let paths: Vec<&str> = workspace.files().map(|(path, _)| path).collect();
    assert_eq!(paths, ["a.rs", "z.rs"]);
}

#[test]
fn digest_is_cached_and_invalidated_by_every_mutation() {
    let rust = Language::named("rust").expect("roster");
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.rs", &rust, "fn a() {}\n")
        .expect("ingest");
    let first = workspace.digest();
    assert_eq!(first, workspace.digest());
    assert_eq!(first, tensor_identity::sha256(&workspace.bytes()));

    workspace
        .ingest("b.rs", &rust, "fn b() {}\n")
        .expect("ingest");
    let second = workspace.digest();
    assert_ne!(first, second);
    assert_eq!(second, tensor_identity::sha256(&workspace.bytes()));

    workspace
        .update("a.rs", &rust, "fn a() {}\nfn c() {}\n")
        .expect("update");
    let third = workspace.digest();
    assert_ne!(second, third);
    assert_eq!(third, tensor_identity::sha256(&workspace.bytes()));
}

#[test]
fn fingerprints_name_changed_files_instead_of_the_whole_workspace() {
    let rust = Language::named("rust").expect("roster");
    let mut workspace = Workspace::new();
    workspace.ingest("a.rs", &rust, "fn a() {}\n").expect("a");
    workspace.ingest("b.rs", &rust, "fn b() {}\n").expect("b");
    let before = workspace.fingerprint();
    assert_eq!(before, workspace.fingerprint());
    assert!(workspace.changed_files(&workspace.clone()).is_empty());

    let snapshot = workspace.clone();
    workspace
        .update("a.rs", &rust, "fn a() {}\nfn c() {}\n")
        .expect("update");
    assert_ne!(workspace.fingerprint(), before);
    assert_eq!(workspace.changed_files(&snapshot), vec![Box::<str>::from("a.rs")]);

    let mut extended = workspace.clone();
    extended.ingest("c.rs", &rust, "fn c() {}\n").expect("c");
    assert_eq!(
        extended.changed_files(&workspace),
        vec![Box::<str>::from("c.rs")]
    );
}

#[test]
fn adapter_fields_persist_and_drop_on_update() {
    let rust = Language::named("rust").expect("roster");
    let source = "fn helper() {}\n";
    let mut workspace = Workspace::new();
    workspace.ingest("a.rs", &rust, source).expect("ingest");
    let (_helper, span) = {
        let file = workspace.file("a.rs").expect("file");
        let helper = file
            .index()
            .orbits()
            .iter()
            .find(|orbit| orbit.name() == "helper")
            .expect("helper")
            .id();
        let orbit = file
            .index()
            .orbits()
            .iter()
            .find(|orbit| orbit.id() == helper)
            .expect("orbit");
        let range = orbit.span();
        let start = source[range.clone()].find("helper").expect("name") + range.start;
        (helper, start..start + "helper".len())
    };
    let record = tensor_identity::ExternalField {
        adapter: "test".into(),
        name: "helper".into(),
        span,
        key: "type".into(),
        value: "() -> u8".into(),
    };
    let report = workspace
        .ingest_fields("a.rs", "test", &[record])
        .expect("fields");
    assert_eq!(report.accepted().len(), 1);
    assert_eq!(workspace.file("a.rs").expect("file").fields().len(), 1);

    let decoded = Workspace::decode(&workspace.bytes()).expect("decode");
    assert_eq!(decoded, workspace);

    workspace
        .update("a.rs", &rust, "fn helper() {}\n")
        .expect("update");
    assert!(workspace.file("a.rs").expect("file").fields().is_empty());
}

#[test]
fn branch_foam_measures_locality_and_preserves_untouched_bytes() {
    let rust = rust();
    let base = two_file_workspace();

    let mut branch = Branch::new(base);
    branch.push(Mutation::Replace {
        path: "a.rs".into(),
        source: "fn helper() {}\nfn main() { helper(); helper(); }\n".into(),
    });
    let current = branch.materialize(rust).expect("branch");
    let foam = branch.foam(rust).expect("foam");
    assert_eq!(foam.changed.len(), 1);
    assert_eq!(&*foam.changed[0], "a.rs");
    assert_eq!(foam.preserved, 1);
    assert_eq!(foam.cone, 1, "the helper call is the cone");
    assert_eq!(foam.cost, 2);

    assert_eq!(
        base.file("b.rs").expect("base b").source(),
        current.file("b.rs").expect("branch b").source(),
    );
    assert_ne!(
        base.file("a.rs").expect("base a").source(),
        current.file("a.rs").expect("branch a").source(),
    );
    assert_eq!(&*base.foam(&current).changed[0], "a.rs");
}

#[test]
fn rendered_source_keeps_untouched_bytes_and_reingests_to_the_same_facts() {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.rs", rust, "fn helper() {}\nfn main() { }\n")
        .expect("a");
    workspace.ingest("b.rs", rust, "fn other() {}\n").expect("b");
    let source = workspace.file("a.rs").expect("a").source().to_owned();
    let main = workspace.definitions("main")[0].orbit.id();
    let start = source.find("fn main() { ").expect("main") + "fn main() { ".len();
    let rendered = workspace
        .render("a.rs", start, start, "helper(); ")
        .expect("render");
    assert_eq!(rendered, "fn helper() {}\nfn main() { helper(); }\n");
    assert_eq!(&rendered[..start], &source[..start]);
    assert_eq!(rendered.replace("helper(); ", ""), source);

    workspace.update("a.rs", rust, &rendered).expect("update");
    assert_eq!(workspace.definitions("main")[0].orbit.id(), main);
    assert_eq!(workspace.definitions("helper").len(), 1);
    assert_eq!(
        workspace.file("b.rs").expect("b").source(),
        "fn other() {}\n",
        "untouched files keep byte-identical source"
    );
    assert_eq!(workspace.render("a.rs", 5, 4, ""), None);
}

#[test]
fn transplant_continues_identity_across_files() {
    let mut workspace = two_file_workspace().clone();
    let orbit = workspace.definitions("helper")[0].orbit.id();
    let moved = workspace
        .transplant(
            "a.rs",
            orbit,
            "fn main() { helper(); }\n",
            "b.rs",
            "fn other() {}\nfn helper() {}\n",
        )
        .expect("transplant");
    assert_eq!(moved, orbit);
    let helper = workspace.definitions("helper");
    assert_eq!(helper.len(), 1);
    assert_eq!(helper[0].path, "b.rs");
    assert_eq!(helper[0].orbit.id(), orbit);
    assert!(
        workspace.saw(orbit, Event::Retire),
        "the source file retires the moved orbit"
    );
    assert_eq!(workspace.definitions("main").len(), 1);
}

#[test]
fn differential_and_forecast_report_fact_deltas() {
    let base = single_file_workspace();
    let mut branch = Branch::new(base);
    branch.push(Mutation::Replace {
        path: "a.rs".into(),
        source: "fn helper() {}\nfn main() { helper(); helper(); }\n".into(),
    });
    let current = branch.materialize(rust()).expect("branch");
    let differential = base.differential(&current);
    assert_eq!(differential.born, 0);
    assert_eq!(differential.retired, 0);
    assert_eq!(differential.continued, 2);
    assert_eq!(differential.relations_added, 0);
    assert_eq!(differential.relations_removed, 0);
    assert_eq!(differential.fields_added, 0);
    let forecast = base.forecast(&current);
    assert_eq!(forecast.predicted.changed.len(), 1);
    assert_eq!(forecast.actual.continued, 2);
}

#[test]
fn fossil_rebirth_reproduces_the_exact_workspace_fingerprint() {
    let workspace = two_file_workspace();
    let fossil = fossil(workspace, 7);
    assert_eq!(fossil.epoch, 7);
    let reborn = rebirth(&fossil).expect("rebirth");
    assert_eq!(reborn.fingerprint(), workspace.fingerprint());
    let mut tampered = fossil.clone();
    tampered.files[0].2 = "fn changed() {}\n".into();
    assert!(rebirth(&tampered).is_none(), "tampered fossil fails closed");
}

#[test]
fn decode_rejects_noncanonical_file_order() {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace.ingest("a.rs", rust, "fn a() {}\n").expect("a");
    workspace.ingest("b.rs", rust, "fn b() {}\n").expect("b");
    let canonical = workspace.bytes();
    let files: Vec<(&str, &File)> = workspace.files().collect();
    let mut swapped = Vec::new();
    swapped.extend_from_slice(&canonical[..12]);
    for (path, file) in files.iter().rev() {
        put_str(&mut swapped, path);
        swapped.extend_from_slice(&file.content_bytes());
    }
    assert!(matches!(
        Workspace::decode(&swapped),
        Err(OpenError::Decode("files are not in canonical path order"))
    ));
    assert!(Workspace::decode(&canonical).is_ok());
}

#[test]
fn streaming_digests_match_canonical_bytes_exactly() {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.rs", rust, "fn helper() {}\nfn main() { helper(); }\n")
        .expect("a");
    workspace
        .ingest("b.rs", rust, "fn other() {}\n")
        .expect("b");
    workspace
        .update("a.rs", rust, "fn helper() {}\nfn main() { helper(); }\nfn extra() {}\n")
        .expect("update");
    for (_, file) in workspace.files() {
        assert_eq!(
            file.digest(),
            tensor_identity::sha256(&file.content_bytes()),
            "streaming file digest must match sha256(content_bytes)"
        );
    }
    assert_eq!(
        workspace.digest(),
        tensor_identity::sha256(&workspace.bytes()),
        "streaming workspace digest must match sha256(bytes)"
    );
}
