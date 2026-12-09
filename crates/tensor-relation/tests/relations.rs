//! Binary relation substrate, semiring contraction, absence, and snapshot tests.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::sync::OnceLock;
use tensor_identity::{Evidence, Grade, OrbitId};
use tensor_index::{ExternalWorkspaceBinding, Workspace};
use tensor_relation::{
    Counting, MaxMin, MinPlus, Probability, Provenance, Reachability, RelationStore, Scope,
    Semiring, Set, ShortestPath, Temporal, Witness, BIND, CANDIDATE, INVOKE, NO_BLOCKING_EFFECT,
    NO_EXTERNAL_CALLER, NO_MUTATION_AFTER, NO_PATH, NO_PUBLIC_BREAK,
};
use tensor_syntax::Language;

fn rust() -> &'static Language {
    static RUST: OnceLock<Language> = OnceLock::new();
    RUST.get_or_init(|| Language::named("rust").expect("roster"))
}

fn python() -> &'static Language {
    static PYTHON: OnceLock<Language> = OnceLock::new();
    PYTHON.get_or_init(|| Language::named("python").expect("roster"))
}

fn rust_workspace(source: &str) -> (Workspace, &'static Language) {
    let rust = rust();
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.rs", rust, source)
        .expect("ingest");
    (workspace, rust)
}

fn definition_id(workspace: &Workspace, name: &str) -> OrbitId {
    workspace.definitions(name)[0].orbit.id()
}

fn is_global_absence_for(
    store: &mut RelationStore,
    family: &str,
    denied: Option<&str>,
    name: &str,
    target: OrbitId,
) -> bool {
    store.declare_absence(
        family,
        denied,
        Scope::new(name, [target], true),
        Evidence::scoped(0..0),
    );
    let absence = store.absences().last().expect("absence");
    store.is_global_absence(absence)
}

fn helper_main_store() -> &'static (Workspace, RelationStore) {
    static STORE: OnceLock<(Workspace, RelationStore)> = OnceLock::new();
    STORE.get_or_init(|| {
        let (workspace, _) = rust_workspace("fn helper() {}\nfn main() { helper(); }\n");
        let store = RelationStore::from_workspace(&workspace);
        (workspace, store)
    })
}

fn three_hop_store() -> &'static (Workspace, RelationStore) {
    static STORE: OnceLock<(Workspace, RelationStore)> = OnceLock::new();
    STORE.get_or_init(|| {
        let (workspace, _) =
            rust_workspace("fn a() { b(); c(); }\nfn b() { c(); }\nfn c() {}\n");
        let store = RelationStore::from_workspace(&workspace);
        (workspace, store)
    })
}

#[test]
fn relation_snapshots_round_trip_and_fail_closed() {
    let (workspace, base_store) = helper_main_store();
    let mut store = base_store.clone();
    let helper = definition_id(workspace, "helper");
    store.declare_absence(
        BIND,
        None,
        Scope::new("complete", [helper], true),
        Evidence::scoped(0..0),
    );
    let decoded = RelationStore::decode(&store.encode()).expect("canonical");
    assert_eq!(decoded, store);
    let directory = std::env::temp_dir().join(format!(
        "ta-relation-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ));
    let saved = store.save(&directory).expect("save");
    assert_eq!(RelationStore::open(&directory, saved.digest()).expect("open"), store);
    let claimed = tensor_identity::sha256(b"claimed");
    std::fs::write(directory.join(tensor_digest::hex(&claimed)), b"other").expect("corrupt");
    assert!(matches!(
        RelationStore::open(&directory, claimed),
        Err(tensor_relation::RelationRootError::DigestMismatch)
    ));
}

#[test]
fn malformed_relation_snapshots_fail_closed() {
    let (_, store) = helper_main_store();
    let bytes = store.encode();
    assert!(RelationStore::decode(&bytes[..bytes.len() - 1]).is_err());
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(RelationStore::decode(&trailing).is_err());
    let mut drift = bytes.clone();
    drift[10] ^= 1;
    assert!(RelationStore::decode(&drift).is_err());
    let mut truncated = bytes;
    truncated.truncate(6);
    assert!(RelationStore::decode(&truncated).is_err());
}

#[test]
fn short_absences_round_trip_through_canonical_bytes() {
    let mut store = RelationStore::default();
    for _ in 0..8 {
        store.declare_absence(
            "",
            None,
            Scope::new("", std::iter::empty(), true),
            Evidence::scoped(0..0),
        );
    }
    let bytes = store.encode();
    assert_eq!(RelationStore::decode(&bytes).expect("own canonical bytes"), store);
}

#[test]
fn duplicate_covered_identities_are_refused() {
    let id = OrbitId::birth(&["duplicate-scope"]);
    let mut store = RelationStore::default();
    store.declare_absence(
        BIND,
        None,
        Scope::new("scope", [id], true),
        Evidence::scoped(0..0),
    );
    let mut bytes = store.encode();
    let start = 44;
    let relative = bytes[start..]
        .windows(16)
        .position(|window| window == id.bits().to_le_bytes())
        .expect("covered id");
    let position = start + relative;
    bytes.splice(position + 16..position + 16, id.bits().to_le_bytes());
    bytes[position - 4..position].copy_from_slice(&2_u32.to_le_bytes());
    assert!(RelationStore::decode(&bytes).is_err());
}

#[test]
fn semantic_fields_can_be_inserted_with_evidence() {
    let (workspace, _) = rust_workspace("fn helper() {}\n");
    let helper = definition_id(&workspace, "helper");
    let mut store = RelationStore::from_workspace(&workspace);
    store.set_field(tensor_relation::FieldValue::new(
        helper,
        "type",
        "i32",
        Evidence::scoped(0..0),
    ));
    assert_eq!(store.field(helper, "type").expect("type").value(), "i32");
    store.set_field(tensor_relation::FieldValue::new(
        helper,
        "type",
        "u64",
        Evidence::scoped(0..0),
    ));
    assert_eq!(store.field(helper, "type").expect("type").value(), "u64");
    assert_eq!(RelationStore::decode(&store.encode()).expect("canonical"), store);
}

#[test]
fn named_anti_relation_families_are_exported() {
    for family in [
        NO_EXTERNAL_CALLER,
        NO_PATH,
        NO_MUTATION_AFTER,
        NO_BLOCKING_EFFECT,
        NO_PUBLIC_BREAK,
    ] {
        assert!(!family.is_empty());
    }
}

#[test]
fn the_relation_schema_is_frozen_and_digested() {
    assert_eq!(tensor_relation::SCHEMA_VERSION, 2);
    assert_eq!(
        tensor_relation::schema_digest(),
        tensor_relation::SCHEMA_DIGEST
    );
}

#[test]
fn call_edges_name_both_orbits() {
    let (workspace, store) = helper_main_store();
    let helper = definition_id(workspace, "helper");
    let main = definition_id(workspace, "main");
    let edges = store.edges_from(main, Some(INVOKE));
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0].target(), helper);
    assert_eq!(edges[0].source(), Some(main));
    assert!(!edges[0].uncertain());
    assert_eq!(edges[0].evidence().grade(), Grade::E2);
}

#[test]
fn two_hop_join_is_deterministic_and_selected_only() {
    let (workspace, _) = rust_workspace(
        "fn a() { b(); }\nfn b() { c(); }\nfn c() {}\n",
    );
    let store = RelationStore::from_workspace(&workspace);
    assert_eq!(
        store.join(INVOKE, INVOKE),
        vec![(
            definition_id(&workspace, "a"),
            definition_id(&workspace, "b"),
            definition_id(&workspace, "c"),
        )]
    );
}

#[test]
fn one_substrate_contracts_under_several_algebras() {
    let (workspace, store) = three_hop_store();
    let (a, b, c) = (
        definition_id(workspace, "a"),
        definition_id(workspace, "b"),
        definition_id(workspace, "c"),
    );
    let before = store.clone();

    let counted = store.contract(a, c, 4, &Counting);
    assert_eq!(*counted.weight(), 2, "direct and two-hop paths");
    assert!(!counted.truncated());
    assert!(!store.contract(a, c, 2, &Counting).truncated(), "walk ended at a dead end");
    assert!(counted
        .basis()
        .iter()
        .any(|edge| edge.source() == Some(a) && edge.target() == c));

    let reached = store.contract(a, c, 4, &Reachability);
    assert!(*reached.weight());
    let shortest = store.contract(a, c, 4, &ShortestPath);
    assert_eq!(*shortest.weight(), 1);
    let unreachable = store.contract(c, a, 4, &ShortestPath);
    assert_eq!(*unreachable.weight(), u64::MAX);
    let set = store.contract(a, c, 4, &Set);
    assert!(set.weight().as_ref().is_some_and(|set| set.contains(&c)));

    let witness = store.contract(a, c, 4, &Witness);
    let witnessed = witness.weight().as_ref().expect("a path exists");
    assert!(witnessed
        .iter()
        .any(|edge| edge.source() == Some(a) && edge.target() == b));
    assert!(witnessed
        .iter()
        .any(|edge| edge.source() == Some(b) && edge.target() == c));
    assert!(store
        .contract(c, a, 4, &Witness)
        .weight()
        .is_none(), "no path is distinct from the empty path");
    assert_eq!(
        witness.basis().len(),
        3,
        "basis retains the evidence-bearing edges inspected"
    );

    let cyclic = rust_workspace("fn looped() { looped(); }\n").0;
    let cyclic_store = RelationStore::from_workspace(&cyclic);
    let looped = cyclic.definitions("looped")[0].orbit.id();
    let bounded = cyclic_store.contract(looped, looped, 3, &Counting);
    assert_eq!(*bounded.weight(), 4, "empty path plus three bounded cycles");
    assert!(bounded.truncated());
    assert_eq!(*store, before, "contraction never re-ingests or mutates input");
    let witness_algebra = Witness;
    assert!(witness_algebra.zero().is_none());
    assert!(witness_algebra.add(&None, &None).is_none());
    assert_eq!(witness_algebra.one(), Some(std::collections::BTreeSet::new()));
    assert_eq!(
        store.contract(a, a, 0, &Witness).weight(),
        &Some(std::collections::BTreeSet::new())
    );
}

#[test]
fn weighted_algebras_use_caller_weights() {
    let (workspace, store) = three_hop_store();
    let (a, c) = (definition_id(workspace, "a"), definition_id(workspace, "c"));
    let cost = |edge: &tensor_relation::Edge| if edge.target() == c { 1 } else { 10 };
    assert_eq!(*store.contract(a, c, 2, &MinPlus::new(cost)).weight(), 1);
    let capacity = |edge: &tensor_relation::Edge| if edge.target() == c { 9 } else { 3 };
    assert_eq!(*store.contract(a, c, 2, &MaxMin::new(capacity)).weight(), 9);
    let probability = |_: &tensor_relation::Edge| 5_000;
    assert_eq!(
        *store.contract(a, c, 2, &Probability::new(probability)).weight(),
        6_250,
        "5000 direct union 5000*5000/10000 via b"
    );
    let counted = store.contract(a, c, 2, &Counting);
    let provenance = store.contract(a, c, 2, &Provenance);
    let total: u64 = provenance.weight().values().sum();
    assert_eq!(total, *counted.weight(), "provenance counts every path");
    assert!(provenance.weight().keys().all(|label| !label.is_empty()));
    assert_eq!(
        store.contract(a, a, 0, &Provenance).weight(),
        &std::collections::BTreeMap::from([(Box::from(""), 1)])
    );
    let temporal = Temporal::new(|edge: &tensor_relation::Edge| {
        edge.evidence().span().start as u64..edge.evidence().span().end as u64
    });
    let validity = store.contract(a, c, 2, &temporal);
    assert!(!validity.weight().is_empty());
    assert!(validity
        .weight()
        .iter()
        .all(|range| range.start < range.end));
    assert_eq!(
        temporal.add(
            &std::iter::once(0..5).collect(),
            &std::iter::once(3..8).collect()
        ),
        std::iter::once(0..8).collect::<Vec<_>>()
    );
    assert_eq!(
        temporal.mul(
            &std::iter::once(0..5).collect(),
            &std::iter::once(3..8).collect()
        ),
        std::iter::once(3..5).collect::<Vec<_>>()
    );
    assert_eq!(temporal.zero(), Vec::new());
    assert_eq!(
        temporal.one(),
        std::iter::once(0..u64::MAX).collect::<Vec<_>>()
    );
    let provenance = Provenance;
    assert_eq!(
        provenance.add(
            &std::collections::BTreeMap::from([(Box::from("A"), 1)]),
            &std::collections::BTreeMap::from([(Box::from("A"), 2), (Box::from("B"), 1)])
        ),
        std::collections::BTreeMap::from([(Box::from("A"), 3), (Box::from("B"), 1)])
    );
    assert_eq!(
        provenance.mul(
            &std::collections::BTreeMap::from([(Box::from("A"), 2)]),
            &std::collections::BTreeMap::from([(Box::from("B"), 3)])
        ),
        std::collections::BTreeMap::from([(Box::from("A*B"), 6)])
    );
}

#[test]
fn algebra_excludes_uncertain_candidate_edges() {
    let mut workspace = Workspace::new();
    workspace
        .ingest(
            "a.py",
            python(),
            "def f():\n    pass\n\ndef f():\n    pass\n\ndef g():\n    f()\n",
        )
        .expect("ingest");
    let store = RelationStore::from_workspace(&workspace);
    let g = workspace.definitions("g")[0].orbit.id();
    let candidate = store
        .edges()
        .iter()
        .find(|edge| edge.family() == CANDIDATE)
        .expect("candidate");
    assert_eq!(candidate.source(), Some(g));
    let counted = store.contract(g, candidate.target(), 2, &Counting);
    assert_eq!(*counted.weight(), 0);
    assert!(!*store.contract(g, candidate.target(), 2, &Reachability).weight());
    assert!(counted.basis().is_empty());
}

#[test]
fn ambiguity_candidates_stay_in_groups() {
    let mut workspace = Workspace::new();
    workspace
        .ingest("a.py", python(), "def f():\n    pass\n\ndef f():\n    pass\n\nf()\n")
        .expect("ingest");
    let mut store = RelationStore::from_workspace(&workspace);
    let candidates: Vec<_> = store
        .edges()
        .iter()
        .filter(|edge| edge.family() == CANDIDATE)
        .collect();
    assert_eq!(candidates.len(), 2);
    assert!(candidates.iter().all(|edge| edge.uncertain()));
    let group = candidates[0].group().expect("group");
    assert_eq!(store.group(group).len(), 2);
    assert!(store.join(INVOKE, INVOKE).is_empty());
    let target = candidates[0].target();
    store.declare_absence(
        INVOKE,
        None,
        Scope::new("candidate-absence", [target], true),
        Evidence::scoped(0..0),
    );
    let absence = store
        .absences()
        .iter()
        .find(|absence| absence.scope().name() == "candidate-absence")
        .expect("absence");
    assert!(!store.is_global_absence(absence), "uncertain evidence blocks a global claim");
}

#[test]
fn candidate_groups_do_not_collide_across_files() {
    let python = python();
    let mut workspace = Workspace::new();
    for path in ["a.py", "b.py"] {
        workspace
            .ingest(
                path,
                python,
                "def f():\n    pass\n\ndef f():\n    pass\n\nf()\n",
            )
            .expect(path);
    }
    let store = RelationStore::from_workspace(&workspace);
    let groups: std::collections::BTreeSet<u32> = store
        .edges()
        .iter()
        .filter(|edge| edge.family() == CANDIDATE)
        .filter_map(tensor_relation::Edge::group)
        .collect();
    assert_eq!(groups.len(), 2, "each ambiguity has its own group");
    for group in groups {
        assert_eq!(store.group(group).len(), 2);
    }
}

#[test]
fn cross_file_e3_binding_becomes_an_imported_edge() {
    let (mut workspace, rust) = rust_workspace("fn helper() {}\n");
    workspace
        .ingest("use.rs", rust, "fn caller() { helper(); }\n")
        .expect("use");
    let helper = workspace.definitions("helper")[0].orbit.id();
    let (source, span) = {
        let file = workspace.file("use.rs").expect("use file");
        let source = file
            .index()
            .orbits()
            .iter()
            .find(|orbit| orbit.name() == "caller")
            .expect("caller")
            .id();
        let span = file
            .index()
            .references()
            .iter()
            .find(|reference| reference.name() == "helper")
            .expect("reference")
            .name_span();
        (source, span)
    };
    let target_span = workspace.definitions("helper")[0].orbit.span();
    let report = workspace.ingest_cross_bindings(&[ExternalWorkspaceBinding {
        adapter: "fixture".into(),
        source: "use.rs".into(),
        name: "helper".into(),
        span,
        target_file: "a.rs".into(),
        target_span,
    }]);
    assert_eq!(report.refused(), []);
    let store = RelationStore::from_workspace(&workspace);
    let edges = store.edges_from(source, Some(INVOKE));
    let edge = edges
        .iter()
        .find(|edge| edge.target() == helper)
        .expect("E3 edge");
    assert_eq!(edge.evidence().grade(), Grade::E3);
    assert!(!edge.uncertain());
}

#[test]
fn field_planes_and_scoped_absence_are_explicit() {
    let (workspace, base_store) = helper_main_store();
    let helper = definition_id(workspace, "helper");
    let main = definition_id(workspace, "main");
    assert_eq!(
        base_store.field(helper, "kind").expect("kind").value(),
        "function"
    );
    assert_eq!(base_store.field(helper, "file").expect("file").value(), "a.rs");
    assert_eq!(base_store.with_field("name", "helper").len(), 1);
    let mut store = base_store.clone();
    let declare = |store: &mut RelationStore, family, name: &str, orbits: &[OrbitId], complete| {
        store.declare_absence(
            family,
            None,
            Scope::new(name, orbits.iter().copied(), complete),
            Evidence::scoped(0..0),
        );
        store
            .absences()
            .iter()
            .find(|absence| absence.scope().name() == name)
            .cloned()
            .expect(name)
    };
    let partial = declare(&mut store, BIND, "partial", &[helper], false);
    let complete = declare(&mut store, BIND, "complete", &[helper], true);
    assert!(!store.is_global_absence(&partial));
    assert!(store.is_global_absence(&complete));
    let contradicted = declare(&mut store, INVOKE, "contradicted", &[main], true);
    assert!(!store.is_global_absence(&contradicted));
    let unknown = declare(&mut store, BIND, "unknown", &[OrbitId::birth(&["nowhere"])], true);
    assert!(!store.is_global_absence(&unknown));
    let empty = declare(&mut store, BIND, "empty", &[], true);
    assert!(!store.is_global_absence(&empty));
    let proofs = store.absence_proofs(&complete);
    assert_eq!(proofs.len(), 1);
    assert_eq!(proofs[0].orbit, helper);
    assert_eq!(proofs[0].scope.as_ref(), "complete");
    assert!(proofs[0].holds);
    assert_eq!(proofs[0].structural.len(), 4);
    assert!(proofs[0].structural.iter().any(|field| field.key() == "kind"));
    assert!(!store.absence_proofs(&partial)[0].holds);
    assert!(!store.absence_proofs(&contradicted)[0].holds);
    let unknown_proof = &store.absence_proofs(&unknown)[0];
    assert!(!unknown_proof.holds);
    assert!(unknown_proof.structural.is_empty());
    assert!(store.absence_proofs(&empty).is_empty());
}

#[test]
fn absence_names_the_family_it_denies() {
    let (workspace, store) = helper_main_store();
    let helper = definition_id(workspace, "helper");

    assert!(
        !is_global_absence_for(&mut store.clone(), NO_EXTERNAL_CALLER, Some(INVOKE), "helper", helper),
        "a real external call must contradict NO_EXTERNAL_CALLER"
    );
    assert!(
        is_global_absence_for(&mut store.clone(), NO_EXTERNAL_CALLER, None, "helper", helper),
        "the family-string reading is the tautology this field removes"
    );

    let (workspace, _) = rust_workspace("fn lonely() {}\n");
    let mut store = RelationStore::from_workspace(&workspace);
    let lonely = definition_id(&workspace, "lonely");
    assert!(is_global_absence_for(
        &mut store,
        NO_EXTERNAL_CALLER,
        Some(INVOKE),
        "lonely",
        lonely
    ));
}

#[test]
fn adapter_fields_populate_the_semantic_plane() {
    let source = "fn helper() {}\n";
    let (mut workspace, _) = rust_workspace(source);
    let (helper, span) = {
        let file = workspace.file("a.rs").expect("file");
        let orbit = file
            .index()
            .orbits()
            .iter()
            .find(|orbit| orbit.name() == "helper")
            .expect("helper");
        let range = orbit.span();
        let start = source[range.clone()].find("helper").expect("name") + range.start;
        (orbit.id(), start..start + "helper".len())
    };
    let field = |adapter: &str, key: &str, value: &str| tensor_identity::ExternalField {
        adapter: adapter.into(),
        name: "helper".into(),
        span: span.clone(),
        key: key.into(),
        value: value.into(),
    };
    workspace
        .ingest_fields(
            "a.rs",
            "test",
            &[field("test", "type", "() -> u8"), field("test", "kind", "function")],
        )
        .expect("fields");
    let store = RelationStore::from_workspace(&workspace);
    let value = store.field(helper, "type").expect("type field");
    assert_eq!(value.value(), "() -> u8");
    assert_eq!(value.evidence().grade(), Grade::E3);
    assert_eq!(
        store.field(helper, "kind").expect("kind").evidence().grade(),
        Grade::E3,
        "an adapter corroboration must not be shadowed by the structural row"
    );

    // An adapter cannot rewrite a structural value; a conflicting key is
    // refused at the plane, while a matching value may upgrade its grade.
    workspace
        .ingest_fields("a.rs", "wrong", &[field("wrong", "kind", "class")])
        .expect("wrong kind");
    let store = RelationStore::from_workspace(&workspace);
    assert_eq!(
        store.field(helper, "kind").expect("kind").value(),
        "function",
        "a structural value is corroborated, never rewritten"
    );

    // A second adapter may disagree on a semantic key; the store stays
    // single-valued per (orbit, key) and must still round-trip through its own
    // decoder.
    workspace
        .ingest_fields("a.rs", "rival", &[field("rival", "type", "() -> u16")])
        .expect("rival field");
    let store = RelationStore::from_workspace(&workspace);
    let types = store
        .fields()
        .iter()
        .filter(|field| field.orbit() == helper && field.key() == "type")
        .count();
    assert_eq!(types, 1, "one value per (orbit, key)");
    assert!(
        RelationStore::decode(&store.encode()).is_ok(),
        "the canonical decoder must accept the store it just encoded"
    );
}

#[test]
fn outgoing_calls_do_not_contradict_no_external_caller() {
    let source = "fn helper() {}\nfn caller() { helper(); }\n";
    let (workspace, _) = rust_workspace(source);
    let mut store = RelationStore::from_workspace(&workspace);
    let caller = definition_id(&workspace, "caller");
    assert!(
        is_global_absence_for(&mut store, NO_EXTERNAL_CALLER, Some(INVOKE), "caller", caller),
        "a call made by the definition is not an external caller"
    );

    let (workspace, base_store) = helper_main_store();
    let mut store = base_store.clone();
    let helper = definition_id(workspace, "helper");
    assert!(
        !is_global_absence_for(&mut store, NO_EXTERNAL_CALLER, Some(INVOKE), "helper", helper),
        "an incoming call from another definition contradicts the claim"
    );
}

fn edge_byte_len(bytes: &[u8]) -> usize {
    let mut pos = 1 + if bytes[0] == 1 { 16 } else { 0 } + 16;
    let family_len = u32::from_le_bytes(bytes[pos..pos + 4].try_into().expect("u32")) as usize;
    pos += 4 + family_len + 18;
    pos += 1 + if bytes[pos] == 1 { 4 } else { 0 };
    pos + 1
}

fn encode_two_fields(first: &str, second: &str) -> Vec<u8> {
    let orbit = OrbitId::birth(&["field"]);
    let encode_one = |value: &str| {
        let mut store = RelationStore::default();
        store.set_field(tensor_relation::FieldValue::new(
            orbit,
            "name",
            value,
            Evidence::scoped(0..0),
        ));
        store.encode()
    };
    let b1 = encode_one(first);
    let b2 = encode_one(second);
    let mut out = Vec::new();
    out.extend_from_slice(&b1[..48]);
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&b1[52..b1.len() - 4]);
    out.extend_from_slice(&b2[52..b2.len() - 4]);
    out.extend_from_slice(&0_u32.to_le_bytes());
    out
}

#[test]
fn duplicate_field_keys_are_refused() {
    assert!(matches!(
        RelationStore::decode(&encode_two_fields("a", "b")),
        Err(tensor_relation::RelationRootError::Decode(
            "duplicate field key"
        ))
    ));
    assert!(RelationStore::decode(&encode_two_fields("a", "a")).is_err());
}

#[test]
fn noncanonical_order_is_refused() {
    assert!(matches!(
        RelationStore::decode(&encode_two_fields("b", "a")),
        Err(tensor_relation::RelationRootError::Decode(
            "fields are not in canonical order"
        ))
    ));

    let (workspace, _) = rust_workspace("fn a() {}\nfn b() {}\nfn main() { a(); b(); }\n");
    let bytes = RelationStore::from_workspace(&workspace).encode();
    let len0 = edge_byte_len(&bytes[48..]);
    let len1 = edge_byte_len(&bytes[48 + len0..]);
    let mut swapped_edges = Vec::new();
    swapped_edges.extend_from_slice(&bytes[..48]);
    swapped_edges.extend_from_slice(&bytes[48 + len0..48 + len0 + len1]);
    swapped_edges.extend_from_slice(&bytes[48..48 + len0]);
    swapped_edges.extend_from_slice(&bytes[48 + len0 + len1..]);
    assert!(matches!(
        RelationStore::decode(&swapped_edges),
        Err(tensor_relation::RelationRootError::Decode(
            "edges are not in canonical order"
        ))
    ));

    let orbit = OrbitId::birth(&["order"]);
    let encode_absence = |name: &str| {
        let mut store = RelationStore::default();
        store.declare_absence(
            BIND,
            None,
            Scope::new(name, [orbit], true),
            Evidence::scoped(0..0),
        );
        store.encode()
    };
    let a1 = encode_absence("a");
    let a2 = encode_absence("z");
    let mut swapped_absences = Vec::new();
    swapped_absences.extend_from_slice(&a1[..52]);
    swapped_absences.extend_from_slice(&2_u32.to_le_bytes());
    swapped_absences.extend_from_slice(&a2[56..]);
    swapped_absences.extend_from_slice(&a1[56..]);
    assert!(matches!(
        RelationStore::decode(&swapped_absences),
        Err(tensor_relation::RelationRootError::Decode(
            "absences are not in canonical order"
        ))
    ));
}

#[test]
fn duplicate_edges_are_refused() {
    let (_, store) = helper_main_store();
    let bytes = store.encode();
    let len0 = edge_byte_len(&bytes[48..]);
    let mut dup = Vec::new();
    dup.extend_from_slice(&bytes[..44]);
    dup.extend_from_slice(&2_u32.to_le_bytes());
    dup.extend_from_slice(&bytes[48..48 + len0]);
    dup.extend_from_slice(&bytes[48..48 + len0]);
    dup.extend_from_slice(&bytes[48 + len0..]);
    assert!(RelationStore::decode(&dup).is_err());
}