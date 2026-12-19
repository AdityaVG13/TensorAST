//! Structural identity, continuity, worldline, and snapshot tests.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::collections::{BTreeSet, HashSet};
use std::sync::OnceLock;
use tensor_identity::{
    BuildError, Channel, Event, Evidence, ExternalField, Family, FieldRefusal, Grade, Index, Merge,
    Orbit, OrbitId, Split, Worldline, wire,
};
use tensor_syntax::Language;

const HELPER_MAIN: &str = "fn helper() {}\nfn main() { helper(); }\n";
const HELPER_ONLY: &str = "fn helper() {}\n";
const DUPLICATE_PY: &str = "def f():\n    pass\n\ndef f():\n    pass\n\nf()\n";

fn rust() -> &'static Language {
    static RUST: OnceLock<Language> = OnceLock::new();
    RUST.get_or_init(|| Language::named("rust").expect("roster"))
}

fn python() -> &'static Language {
    static PYTHON: OnceLock<Language> = OnceLock::new();
    PYTHON.get_or_init(|| Language::named("python").expect("roster"))
}

fn index(language: &Language, file: &str, source: &str) -> Index {
    let tree = language.parse(source);
    Index::build(file, &tree, source.as_bytes()).expect("tags pack")
}

fn orbit<'a>(index: &'a Index, name: &str) -> &'a Orbit {
    index
        .orbits()
        .iter()
        .find(|orbit| orbit.name() == name)
        .expect(name)
}

fn worldline(index: &Index, id: OrbitId) -> &Worldline {
    index
        .worldlines()
        .iter()
        .find(|line| line.id() == id)
        .expect("worldline")
}

fn helper_main_index() -> &'static Index {
    static IDX: OnceLock<Index> = OnceLock::new();
    IDX.get_or_init(|| index(rust(), "a.rs", HELPER_MAIN))
}

fn helper_only_index() -> &'static Index {
    static IDX: OnceLock<Index> = OnceLock::new();
    IDX.get_or_init(|| index(rust(), "a.rs", HELPER_ONLY))
}

fn two_function_index() -> &'static Index {
    static IDX: OnceLock<Index> = OnceLock::new();
    IDX.get_or_init(|| index(rust(), "a.rs", "fn a() {}\nfn b() {}\n"))
}

fn left_right_index() -> &'static Index {
    static IDX: OnceLock<Index> = OnceLock::new();
    IDX.get_or_init(|| index(rust(), "a.rs", "fn left() {}\nfn right() {}\n"))
}

fn ambiguous_python_index() -> &'static Index {
    static IDX: OnceLock<Index> = OnceLock::new();
    IDX.get_or_init(|| index(python(), "a.py", DUPLICATE_PY))
}

#[test]
fn definitions_and_calls_are_structural_evidence_not_resolution() {
    let source = "fn helper() -> i32 { 1 }\nfn main() { let _ = helper(); }\n";
    let index = index(rust(), "a.rs", source);

    let helper = orbit(&index, "helper");
    let calls: Vec<_> = index
        .relations()
        .iter()
        .filter(|relation| relation.name() == "helper" && relation.family() == Family::Invoke)
        .collect();
    assert_eq!(calls.len(), 1, "one call site");
    assert_eq!(calls[0].target(), helper.id());
    assert_eq!(calls[0].evidence().grade(), Grade::E2);
    for orbit in index.orbits() {
        assert_eq!(orbit.evidence().channel(), Channel::Derived);
        assert!(orbit.evidence().grade() <= Grade::E2);
    }
    for relation in index.relations() {
        assert!(relation.evidence().grade() <= Grade::E2);
        assert!(index.orbits().iter().any(|orbit| orbit.id() == relation.target()));
    }
}

#[test]
fn a_renamed_definition_keeps_its_orbit() {
    let language = rust();
    let old = helper_main_index();
    let id = orbit(old, "helper").id();

    let new_source = "fn util() {}\nfn main() { util(); }\n";
    let tree = language.parse(new_source);
    let probe = index(language, "a.rs", new_source);
    let util_span = orbit(&probe, "util").span();
    let new = Index::continue_with_renames(
        old,
        "a.rs",
        &tree,
        new_source.as_bytes(),
        &[tensor_identity::Rename {
            from: id,
            to: util_span,
        }],
    )
    .expect("tags pack");

    let renamed = orbit(&new, "util");
    assert_eq!(renamed.id(), id, "rename is a continuation, not a new birth");
    assert!(worldline(&new, id).events().contains(&Event::Rename));
    assert_eq!(new.epoch(), 1);
}

#[test]
fn explicit_split_continues_the_first_target_and_births_the_rest() {
    let language = rust();
    let old = index(language, "a.rs", "fn root() {}\n");
    let root = old.orbits()[0].id();
    let source = "fn left() {}\nfn right() {}\n";
    let tree = language.parse(source);
    let probe = index(language, "a.rs", source);
    let split = Split {
        from: root,
        into: vec![orbit(&probe, "left").span(), orbit(&probe, "right").span()],
    };
    let next = Index::continue_with_edits(
        &old,
        "a.rs",
        &tree,
        source.as_bytes(),
        &[],
        &[split],
        &[],
    )
    .expect("split");
    let left = orbit(&next, "left");
    let right = orbit(&next, "right");
    assert_eq!(left.id(), root, "first target continues the identity");
    assert_ne!(right.id(), root, "additional targets are births");
    assert!(worldline(&next, root).events().contains(&Event::Split));
    assert_eq!(next.epoch(), 1);
    assert_eq!(Index::decode(&next.encode()).expect("split snapshot"), next);
}

#[test]
fn explicit_merge_continues_the_first_identity_and_retires_the_rest() {
    let language = rust();
    let old = left_right_index();
    let left = orbit(old, "left").id();
    let right = orbit(old, "right").id();
    let source = "fn merged() {}\n";
    let tree = language.parse(source);
    let probe = index(language, "a.rs", source);
    let target = probe.orbits()[0].span();
    let next = Index::continue_with_edits(
        old,
        "a.rs",
        &tree,
        source.as_bytes(),
        &[],
        &[],
        &[Merge {
            from: vec![left, right],
            to: target,
        }],
    )
    .expect("merge");
    let merged = orbit(&next, "merged");
    assert_eq!(merged.id(), left, "first old identity continues");
    assert!(next.retired().contains(&right));
    let right_line = worldline(&next, right);
    assert!(right_line.events().contains(&Event::Merge));
    assert_eq!(right_line.events().last(), Some(&Event::Retire));
    assert_eq!(Index::decode(&next.encode()).expect("merge snapshot"), next);
}

#[test]
fn conflicting_split_and_merge_records_fail_closed() {
    let language = rust();
    let old = left_right_index();
    let left = orbit(old, "left").id();
    let right = orbit(old, "right").id();
    let source = "fn one() {}\nfn two() {}\n";
    let tree = language.parse(source);
    let probe = index(language, "a.rs", source);
    let span = |name| orbit(&probe, name).span();
    let duplicate_target = Split {
        from: left,
        into: vec![span("one"), span("one")],
    };
    assert!(matches!(
        Index::continue_with_edits(old, "a.rs", &tree, source.as_bytes(), &[], &[duplicate_target], &[]),
        Err(BuildError::InvalidEdit)
    ));
    let duplicate_source = Merge {
        from: vec![left, left],
        to: span("one"),
    };
    assert!(matches!(
        Index::continue_with_edits(old, "a.rs", &tree, source.as_bytes(), &[], &[], &[duplicate_source]),
        Err(BuildError::InvalidEdit)
    ));
    assert!(matches!(
        Index::continue_with_edits(old, "a.rs", &tree, source.as_bytes(), &[], &[], &[Merge { from: vec![left, right], to: span("one") }, Merge { from: vec![right], to: span("two") }]),
        Err(BuildError::InvalidEdit)
    ));
}

#[test]
fn retired_worldlines_survive_later_epochs() {
    let language = rust();
    let first = two_function_index();
    let b_id = orbit(first, "b").id();
    let one = "fn a() {}\n";
    let first_tree = language.parse(one);
    let middle = Index::continue_from(first, "a.rs", &first_tree, one.as_bytes())
        .expect("first continuation");
    let second_tree = language.parse(one);
    let later = Index::continue_from(&middle, "a.rs", &second_tree, one.as_bytes())
        .expect("second continuation");
    let line = worldline(&later, b_id);
    assert!(line.events().contains(&Event::Retire));
    assert!(later.retired().contains(&b_id));
}

#[test]
fn a_rename_without_an_edit_record_is_ambiguous_not_guessed() {
    let language = rust();
    let old = helper_main_index();
    let id = orbit(old, "helper").id();
    let source = "fn util() {}\nfn main() { util(); }\n";
    let tree = language.parse(source);
    let new = Index::continue_from(old, "a.rs", &tree, source.as_bytes()).expect("tags pack");
    let util = orbit(&new, "util");
    assert_ne!(util.id(), id, "no identity is invented");
    assert!(
        new.ambiguities()
            .iter()
            .any(|ambiguity| ambiguity.name() == "util"
                && ambiguity.candidates().len() == 1
                && ambiguity.candidates().contains(&id)),
        "the old identity is retained as a candidate"
    );
    assert!(worldline(&new, id).events().contains(&Event::Retire));
    let reopened = Index::decode(&new.bytes()).expect("ambiguous snapshot reopens");
    assert_eq!(reopened, new);
}

#[test]
fn continuity_refuses_a_different_language_or_grammar() {
    let old = helper_only_index();
    let source = "def helper():\n    pass\n";
    let tree = python().parse(source);
    assert!(matches!(
        Index::continue_from(old, "a.py", &tree, source.as_bytes()),
        Err(BuildError::LanguageMismatch)
    ));
}

#[test]
fn an_inserted_definition_does_not_steal_an_existing_identity() {
    let language = rust();
    let old = two_function_index();
    let (a_id, b_id) = (orbit(old, "a").id(), orbit(old, "b").id());
    let source = "fn inserted() {}\nfn a() {}\nfn b() {}\n";
    let tree = language.parse(source);
    let new = Index::continue_from(old, "a.rs", &tree, source.as_bytes()).expect("tags pack");
    assert_eq!(orbit(&new, "a").id(), a_id, "existing a keeps its orbit");
    assert_eq!(orbit(&new, "b").id(), b_id, "existing b keeps its orbit");
    let inserted = orbit(&new, "inserted").id();
    assert_ne!(inserted, a_id);
    assert_ne!(inserted, b_id);
    assert_eq!(worldline(&new, inserted).events(), [Event::Birth]);
}

#[test]
fn moved_definitions_keep_their_orbits() {
    let language = rust();
    let old = two_function_index();
    let a = orbit(old, "a").id();

    let new_source = "fn b() {}\nfn a() {}\n";
    let tree = language.parse(new_source);
    let new = Index::continue_from(old, "a.rs", &tree, new_source.as_bytes()).expect("tags pack");
    assert_eq!(orbit(&new, "a").id(), a);
    assert!(worldline(&new, a).events().contains(&Event::Move));
}

#[test]
fn a_language_without_a_pack_refuses_instead_of_indexing_nothing() {
    let languages = Language::all();
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(4);
    let shard_size = languages.len().div_ceil(workers).max(1);
    let indexed: usize = std::thread::scope(|scope| {
        let jobs: Vec<_> = languages
            .chunks(shard_size)
            .map(|shard| {
                scope.spawn(move || {
                    shard
                        .iter()
                        .filter(|language| indexes_empty_source(language))
                        .count()
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().expect("empty index worker"))
            .sum()
    });
    assert!(
        indexed < languages.len(),
        "at least one roster entry has no usable pack"
    );
    assert!(
        indexed > 0,
        "at least one roster entry indexes an empty file"
    );
}

fn indexes_empty_source(language: &Language) -> bool {
    let source = "";
    let tree = language.parse(source);
    match Index::build("empty", &tree, source.as_bytes()) {
        Ok(index) => {
            assert!(
                index.orbits().is_empty(),
                "{}: empty input has orbits",
                language.selection_name()
            );
            true
        }
        Err(BuildError::Tags(_)) => false,
        Err(BuildError::InvalidRename | BuildError::InvalidEdit | BuildError::LanguageMismatch) => {
            unreachable!("index build has no renames or prior language")
        }

    }
}

#[test]
fn duplicate_names_stay_ambiguous_instead_of_guessing() {
    let index = ambiguous_python_index();

    let f_orbit_ids: BTreeSet<_> = index
        .orbits()
        .iter()
        .filter(|orbit| orbit.name() == "f")
        .map(Orbit::id)
        .collect();
    assert_eq!(f_orbit_ids.len(), 2, "two distinct births");
    assert!(
        index
            .ambiguities()
            .iter()
            .any(|ambiguity| ambiguity.name() == "f"),
        "the call site has two structural targets"
    );
    assert!(
        index
            .relations()
            .iter()
            .all(|relation| relation.name() != "f"),
        "no relation is invented for an ambiguous name"
    );
}

#[test]
fn snapshots_round_trip_with_identity_and_provenance() {
    let old = helper_main_index();
    let bytes = old.bytes();
    let reopened = Index::decode(&bytes).expect("canonical bytes");
    assert_eq!(reopened, *old);
    assert_eq!(reopened.language(), "rust");
    assert_eq!(reopened.file(), "a.rs");
    assert_ne!(reopened.language_digest(), [0; 32]);
    assert_eq!(reopened.language_digest(), old.language_digest());
    assert_eq!(
        reopened.source_digest(),
        tensor_identity::sha256(HELPER_MAIN.as_bytes())
    );
    assert_eq!(reopened.source(), HELPER_MAIN.as_bytes());
    assert_eq!(
        reopened.source_len(),
        u32::try_from(HELPER_MAIN.len()).expect("len")
    );
    assert_eq!(old.digest(), tensor_identity::sha256(&bytes));
}

#[test]
fn corrupt_roots_fail_closed_without_touching_committed_roots() {
    let index = helper_only_index();
    let directory = std::env::temp_dir().join(format!(
        "ta-identity-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ));
    let saved = index.save(&directory).expect("save root");
    assert_eq!(
        Index::open(&directory, saved.digest()).expect("open root"),
        *index
    );

    let corrupt_digest = tensor_identity::sha256(b"not a snapshot");
    std::fs::write(directory.join(tensor_digest::hex(&corrupt_digest)), b"not a snapshot")
        .expect("write corrupt");
    assert!(matches!(
        Index::open(&directory, corrupt_digest),
        Err(tensor_identity::RootError::Corrupt(_))
    ));
    let tampered_digest = tensor_identity::sha256(b"claimed");
    std::fs::write(directory.join(tensor_digest::hex(&tampered_digest)), b"other bytes")
        .expect("write mismatch");
    assert!(matches!(
        Index::open(&directory, tampered_digest),
        Err(tensor_identity::RootError::DigestMismatch)
    ));
    assert_eq!(
        Index::open(&directory, saved.digest()).expect("old root"),
        *index
    );
}

#[test]
fn a_committed_root_reopens_in_a_separate_process() {
    let index = helper_main_index();
    let directory = std::env::temp_dir().join(format!(
        "ta-identity-process-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ));
    let saved = index.save(&directory).expect("save root");
    let hex = tensor_digest::hex(&saved.digest());
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_identity-reopen"))
        .arg(&directory)
        .arg(&hex)
        .output()
        .expect("spawn reopen");
    assert!(
        output.status.success(),
        "reopen failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).expect("utf8");
    assert!(text.contains("language=rust"), "{text}");
    assert!(text.contains("file=a.rs"), "{text}");
    assert!(text.contains("orbits=2"), "{text}");
}

#[test]
fn unresolved_references_survive_the_index() {
    let source = "fn caller() { remote(); }\n";
    let index = index(rust(), "a.rs", source);
    assert!(
        index.relations().is_empty(),
        "no local definition means no local relation"
    );
    let reference = index
        .references()
        .iter()
        .find(|reference| reference.name() == "remote")
        .expect("cross-file reference remains visible");
    assert_eq!(&source.as_bytes()[reference.name_span()], b"remote");
    assert_eq!(reference.kind(), "call");
}

#[test]
fn external_bindings_corroborate_structure_at_e3_or_refuse() {
    let source = HELPER_MAIN;
    let index = helper_main_index();
    let helper = orbit(index, "helper");
    let call = index
        .relations()
        .iter()
        .find(|relation| relation.name() == "helper")
        .expect("call");
    assert_eq!(
        &source.as_bytes()[call.name_span()],
        b"helper",
        "adapter span is the exact identifier"
    );
    let record = tensor_identity::ExternalBinding {
        adapter: "fixture".into(),
        name: "helper".into(),
        span: call.name_span(),
        target: helper.span(),
    };
    let report = index.corroborate(source.as_bytes(), "fixture", std::slice::from_ref(&record));
    assert_eq!(report.refused(), []);
    assert_eq!(report.corroborated().len(), 1);
    let corroboration = &report.corroborated()[0];
    assert_eq!(corroboration.target(), helper.id());
    assert_eq!(corroboration.family(), Some(Family::Invoke));
    assert_eq!(corroboration.evidence().grade(), Grade::E3);
    assert_eq!(corroboration.evidence().channel(), Channel::Imported);

    let start = source.find("helper").expect("definition name");
    let no_candidate = tensor_identity::ExternalBinding {
        adapter: "fixture".into(),
        name: "helper".into(),
        span: start..start + "helper".len(),
        target: helper.span(),
    };
    assert_eq!(
        index
            .corroborate(source.as_bytes(), "fixture", &[no_candidate])
            .refused(),
        [(0, tensor_identity::BindingRefusal::NoStructuralCandidate)]
    );
    let mut wrong_adapter = record.clone();
    wrong_adapter.adapter = "other".into();
    assert_eq!(
        index
            .corroborate(source.as_bytes(), "fixture", &[wrong_adapter])
            .refused(),
        [(0, tensor_identity::BindingRefusal::AdapterMismatch)]
    );
    let wrong_source = index.corroborate(b"other", "fixture", std::slice::from_ref(&record));
    assert_eq!(
        wrong_source.refused(),
        [(0, tensor_identity::BindingRefusal::SourceMismatch)]
    );
    let mut wrong_name = record.clone();
    wrong_name.name = "nope".into();
    assert_eq!(
        index
            .corroborate(source.as_bytes(), "fixture", &[wrong_name])
            .refused(),
        [(0, tensor_identity::BindingRefusal::NameMismatch)]
    );
    let mut wrong_target = record;
    wrong_target.target = orbit(index, "main").span();
    assert_eq!(
        index
            .corroborate(source.as_bytes(), "fixture", &[wrong_target])
            .refused(),
        [(0, tensor_identity::BindingRefusal::UnknownDefinition)]
    );
}

#[test]
fn an_external_binding_resolves_an_ambiguity_without_erasing_it() {
    let source = DUPLICATE_PY;
    let index = ambiguous_python_index();
    let ambiguity = index
        .ambiguities()
        .iter()
        .find(|ambiguity| ambiguity.name() == "f")
        .expect("ambiguous call");
    let target = index
        .orbits()
        .iter()
        .find(|orbit| ambiguity.candidates().contains(&orbit.id()))
        .expect("candidate");
    let record = tensor_identity::ExternalBinding {
        adapter: "fixture".into(),
        name: "f".into(),
        span: ambiguity.span(),
        target: target.span(),
    };
    let report = index.corroborate(source.as_bytes(), "fixture", &[record]);
    assert_eq!(report.refused(), []);
    assert_eq!(report.corroborated()[0].family(), Some(Family::Invoke));
    assert_eq!(report.corroborated()[0].target(), target.id());
    assert!(!index.ambiguities().is_empty(), "candidate set is retained");
}

#[test]
fn every_shipped_tags_pack_indexes_without_language_dispatch() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = std::fs::read_to_string(root.join("corpora/engine-tags-v1/MANIFEST.tsv"))
        .expect("tags manifest");
    let mut seen = HashSet::new();
    let mut indexed = 0usize;
    let mut skipped = 0usize;
    let mut definitions = 0usize;

    for row in manifest.lines().skip(1) {
        let fields: Vec<&str> = row.split('\t').collect();
        if fields.len() < 5 || !seen.insert(fields[0].to_owned()) {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(root.join(fields[3])) else {
            continue;
        };
        let Some(language) = Language::named(fields[0]) else {
            continue;
        };
        let tree = language.parse(&source);
        match Index::build(fields[3], &tree, source.as_bytes()) {
            Ok(index) => {
                indexed += 1;
                definitions += index.orbits().len();
                for orbit in index.orbits() {
                    assert!(!orbit.name().is_empty());
                    assert!(orbit.span().end <= source.len());
                    assert!(index.worldlines().iter().any(|line| line.id() == orbit.id()));
                }
                for relation in index.relations() {
                    assert!(relation.span().end <= source.len());
                    assert!(relation.evidence().grade() <= Grade::E2);
                }
            }
            Err(BuildError::Tags(_)) => skipped += 1,
            Err(BuildError::InvalidRename | BuildError::InvalidEdit | BuildError::LanguageMismatch) => {
                unreachable!("index build has no renames or prior language")
            }
        }
    }

    assert!(indexed >= 10, "only {indexed} tags packs indexed, {skipped} skipped");
    assert!(definitions >= 20, "only {definitions} definitions found");
}

#[test]
fn external_fields_require_a_known_definition() {
    let source = HELPER_ONLY;
    let index = helper_only_index();
    let helper = orbit(index, "helper");
    let range = helper.span();
    let start = source[range.clone()].find("helper").expect("name") + range.start;
    let span = start..start + "helper".len();
    let field = |name: &str, span: std::ops::Range<usize>, value: &str| ExternalField {
        adapter: "test".into(),
        name: name.into(),
        span,
        key: "type".into(),
        value: value.into(),
    };

    let report = index.corroborate_fields(
        source.as_bytes(),
        "test",
        &[field("helper", span.clone(), "() -> u8")],
    );
    assert_eq!(report.accepted().len(), 1);
    assert_eq!(report.accepted()[0].target(), helper.id());
    assert_eq!(report.accepted()[0].key(), "type");
    assert_eq!(report.accepted()[0].evidence().grade(), Grade::E3);

    let bad_name =
        index.corroborate_fields(source.as_bytes(), "test", &[field("other", span.clone(), "x")]);
    assert_eq!(bad_name.refused()[0].1, FieldRefusal::NameMismatch);
    let bad_adapter = index.corroborate_fields(
        source.as_bytes(),
        "other-adapter",
        &[field("helper", span.clone(), "x")],
    );
    assert_eq!(bad_adapter.refused()[0].1, FieldRefusal::AdapterMismatch);
    let bad_value =
        index.corroborate_fields(source.as_bytes(), "test", &[field("helper", span.clone(), "")]);
    assert_eq!(bad_value.refused()[0].1, FieldRefusal::BadValue);
    let mut conflict = field("helper", span, "class");
    conflict.key = "kind".into();
    let conflict = index.corroborate_fields(source.as_bytes(), "test", &[conflict]);
    assert_eq!(conflict.refused()[0].1, FieldRefusal::StructuralConflict);
    let mut agrees = field("helper", start..start + "helper".len(), "function");
    agrees.key = "kind".into();
    let agrees = index.corroborate_fields(source.as_bytes(), "test", &[agrees]);
    assert_eq!(agrees.accepted().len(), 1);
}

type RawSpan = std::ops::Range<usize>;
type RawRelation<'a> = (Family, OrbitId, &'a str, RawSpan, RawSpan);

#[derive(Default)]
struct RawIndex<'a> {
    source_bytes: &'a [u8],
    orbits: Vec<(OrbitId, &'a str, RawSpan, RawSpan)>,
    references: Vec<(&'a str, &'a str, RawSpan, RawSpan)>,
    relations: Vec<RawRelation<'a>>,
    worldlines: Vec<(OrbitId, Vec<Event>)>,
    ambiguities: Vec<(&'a str, RawSpan, Vec<OrbitId>)>,
}

impl RawIndex<'_> {
    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"TAID");
        wire::put_u16(&mut out, 9);
        wire::put_u16(&mut out, 0);
        wire::put_str(&mut out, "test");
        out.extend_from_slice(&[0_u8; 32]);
        wire::put_str(&mut out, "a");
        wire::put_u32(&mut out, 0);
        out.extend_from_slice(&tensor_identity::sha256(self.source_bytes));
        wire::put_u32(&mut out, wire::count(self.source_bytes.len()));
        wire::put_bytes(&mut out, self.source_bytes);
        wire::put_u32(&mut out, wire::count(self.orbits.len()));
        for (id, name, name_span, span) in &self.orbits {
            wire::put_u128(&mut out, id.bits());
            wire::put_str(&mut out, "function");
            wire::put_str(&mut out, name);
            wire::put_str(&mut out, "#root");
            wire::put_str(&mut out, "#root/function-0");
            wire::put_span(&mut out, name_span);
            wire::put_span(&mut out, span);
            wire::put_evidence(&mut out, &Evidence::scoped(span.clone()));
        }
        wire::put_u32(&mut out, 0);
        wire::put_u32(&mut out, wire::count(self.references.len()));
        for (kind, name, span, name_span) in &self.references {
            wire::put_str(&mut out, kind);
            wire::put_str(&mut out, name);
            wire::put_str(&mut out, "#root");
            wire::put_span(&mut out, span);
            wire::put_span(&mut out, name_span);
        }
        wire::put_u32(&mut out, wire::count(self.relations.len()));
        for (family, target, name, span, name_span) in &self.relations {
            wire::put_u8(
                &mut out,
                match family {
                    Family::Bind => 0,
                    Family::Invoke => 1,
                },
            );
            wire::put_u128(&mut out, target.bits());
            wire::put_u8(&mut out, 0);
            wire::put_str(&mut out, name);
            wire::put_span(&mut out, span);
            wire::put_span(&mut out, name_span);
            wire::put_evidence(&mut out, &Evidence::scoped(span.clone()));
        }
        wire::put_u32(&mut out, wire::count(self.worldlines.len()));
        for (id, events) in &self.worldlines {
            wire::put_u128(&mut out, id.bits());
            wire::put_u32(&mut out, wire::count(events.len()));
            for event in events {
                wire::put_u8(&mut out, event.to_byte());
            }
        }
        wire::put_u32(&mut out, wire::count(self.ambiguities.len()));
        for (name, span, candidates) in &self.ambiguities {
            wire::put_str(&mut out, name);
            wire::put_str(&mut out, "#root");
            wire::put_span(&mut out, span);
            wire::put_u32(&mut out, wire::count(candidates.len()));
            for id in candidates {
                wire::put_u128(&mut out, id.bits());
            }
        }
        out
    }
}

#[test]
fn decode_rejects_a_dangling_relation_target() {
    let raw = RawIndex {
        source_bytes: b"f",
        relations: vec![(Family::Bind, OrbitId::birth(&["missing"]), "f", 0..1, 0..1)],
        ..RawIndex::default()
    };
    assert!(Index::decode(&raw.encode()).is_err());
}

#[test]
fn decode_rejects_a_worldline_that_does_not_start_with_birth() {
    let raw = RawIndex {
        source_bytes: b"f",
        worldlines: vec![(OrbitId::birth(&["x"]), vec![Event::Retire])],
        ..RawIndex::default()
    };
    assert!(Index::decode(&raw.encode()).is_err());
}

#[test]
fn decode_rejects_a_live_orbit_without_a_worldline() {
    let raw = RawIndex {
        source_bytes: b"f",
        orbits: vec![(OrbitId::birth(&["a", "f"]), "f", 0..1, 0..1)],
        ..RawIndex::default()
    };
    assert!(Index::decode(&raw.encode()).is_err());
}

#[test]
fn decode_rejects_repeated_birth_and_events_after_retire() {
    let f_id = OrbitId::birth(&["a", "f"]);
    let repeated = RawIndex {
        source_bytes: b"f",
        orbits: vec![(f_id, "f", 0..1, 0..1)],
        worldlines: vec![(f_id, vec![Event::Birth, Event::Birth])],
        ..RawIndex::default()
    };
    assert!(Index::decode(&repeated.encode()).is_err());

    let g_id = OrbitId::birth(&["a", "g"]);
    let after_retire = RawIndex {
        source_bytes: b"g",
        orbits: vec![(g_id, "g", 0..1, 0..1)],
        worldlines: vec![(g_id, vec![Event::Birth, Event::Retire, Event::Continue])],
        ..RawIndex::default()
    };
    assert!(Index::decode(&after_retire.encode()).is_err());
}

#[test]
fn decode_rejects_empty_or_duplicate_ambiguity_candidates() {
    let empty = RawIndex {
        source_bytes: b"f",
        ambiguities: vec![("f", 0..0, Vec::new())],
        ..RawIndex::default()
    };
    assert!(Index::decode(&empty.encode()).is_err());

    let id = OrbitId::birth(&["candidate"]);
    let duplicate = RawIndex {
        source_bytes: b"f",
        ambiguities: vec![("f", 0..0, vec![id, id])],
        ..RawIndex::default()
    };
    assert!(Index::decode(&duplicate.encode()).is_err());
}

#[test]
fn decode_rejects_name_bytes_that_disagree_with_the_name_span() {
    let idx = index(rust(), "a.rs", "fn f() {}\n");
    let mut bytes = idx.encode();
    let needle = [1, 0, 0, 0, b'f'];
    let offset = bytes
        .windows(needle.len())
        .position(|window| window == needle)
        .expect("encoded orbit name");
    bytes[offset + needle.len() - 1] = b'g';
    assert!(Index::decode(&bytes).is_err());
}

#[test]
fn decode_rejects_a_name_span_outside_its_role_span() {
    let raw = RawIndex {
        source_bytes: b"ff",
        references: vec![("call", "f", 0..1, 1..2)],
        ..RawIndex::default()
    };
    assert!(Index::decode(&raw.encode()).is_err());
}

#[test]
fn hash_canonical_and_encoded_len_match_encode_exactly() {
    let initial = index(
        rust(),
        "a.rs",
        "fn helper() {}\nfn main() { helper(); }\n",
    );
    let tree = rust().parse("fn helper() {}\nfn main() { helper(); }\nfn extra() {}\n");
    let updated = Index::continue_from(
        &initial,
        "a.rs",
        &tree,
        b"fn helper() {}\nfn main() { helper(); }\nfn extra() {}\n",
    )
    .expect("continue");
    for idx in [&initial, &updated] {
        let bytes = idx.encode();
        assert_eq!(idx.encoded_len(), bytes.len());
        let mut hasher = tensor_digest::Hasher::new();
        idx.hash_canonical(&mut hasher);
        assert_eq!(hasher.finish(), tensor_identity::sha256(&bytes));
    }
}

#[test]
fn equal_span_definitions_attribute_inner_reference_to_lowest_index_orbit() {
    let language = Language::named("typescript").expect("typescript language");
    let source = "function foo() {}\nconst a = () => foo(), b = 1;\n";
    let tree = language.parse(source);
    let idx = Index::build("tiebreak.ts", &tree, source.as_bytes()).expect("build index");

    let a_orbit = idx
        .orbits()
        .iter()
        .find(|orbit| orbit.name() == "a")
        .expect("orbit a");
    let b_orbit = idx
        .orbits()
        .iter()
        .find(|orbit| orbit.name() == "b")
        .expect("orbit b");
    assert_eq!(
        a_orbit.span(),
        b_orbit.span(),
        "a and b must share the same enclosing lexical_declaration span"
    );

    let foo_relation = idx
        .relations()
        .iter()
        .find(|rel| rel.name() == "foo")
        .expect("relation to foo");
    assert_eq!(
        foo_relation.source(),
        Some(a_orbit.id()),
        "lowest-index equal-span definition must win containing_fast tie-breaking"
    );
}
