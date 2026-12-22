//! Structural lens materialization, budget, capsule, and receipt tests.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::sync::OnceLock;
use tensor_identity::{Channel, ExternalBinding, Grade};
use tensor_index::Workspace;
use tensor_lens::{Budget, Capsule, Fuel, Intent, Lens, LensError, Mode};
use tensor_receipt::Verifier;
use tensor_syntax::Language;

fn rust() -> &'static Language {
    static RUST: OnceLock<Language> = OnceLock::new();
    RUST.get_or_init(|| Language::named("rust").expect("roster"))
}

const HELPER_MAIN: &str = "fn helper() {}\nfn main() { helper(); }\n";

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

#[test]
fn call_lens_returns_a_receipt_bound_to_the_workspace() {
    let workspace = single_file_workspace();
    let view = Lens::Calls.materialize(workspace, "main", 8).expect("lens");
    assert_eq!(view.nodes.len(), 1);
    assert_eq!(view.edges.len(), 1);
    assert_eq!(view.hologram.definitions, 1);
    assert_eq!(view.hologram.edges, 1);
    assert_eq!(view.hologram.included, 1);
    assert_eq!(view.hologram.included_edges, 1);
    assert_eq!(view.hologram.grade, Grade::E2);
    assert_eq!(
        view.hologram.estimated_tokens,
        view.hologram.estimated_bytes / 4
    );
    let frontier = workspace.fingerprint_of(view.dependencies());
    assert_eq!(frontier, view.receipt.frontier());
    let verifier = Verifier::new(frontier, Grade::E2, true);
    assert_eq!(verifier.verify(&view.receipt), Ok(()));
    assert_eq!(view.receipt.channel(), Channel::Derived);
}

#[test]
fn lens_limits_are_explicit() {
    let workspace = single_file_workspace();
    assert_eq!(
        Lens::Definitions.materialize(workspace, "missing", 8),
        Err(LensError::MissingName)
    );
    assert_eq!(
        Lens::Definitions.materialize(workspace, "main", 0),
        Err(LensError::BudgetExceeded)
    );
    assert_eq!(
        Lens::Definitions.materialize_budgeted(
            workspace,
            "main",
            Budget { nodes: 8, tokens: 0 },
            Mode::Exact
        ),
        Err(LensError::TokenBudgetExceeded)
    );
    assert!(Lens::Definitions
        .materialize_budgeted(
            workspace,
            "main",
            Budget {
                nodes: 8,
                tokens: 1_000_000
            },
            Mode::Exact
        )
        .is_ok());
}

#[test]
fn e3_bindings_raise_the_view_fidelity() {
    let mut workspace = single_file_workspace().clone();
    let (span, target) = {
        let file = workspace.file("a.rs").expect("file");
        let call = file
            .index()
            .references()
            .iter()
            .find(|reference| reference.kind() == "call")
            .expect("call");
        (
            call.name_span(),
            workspace.definitions("helper")[0].orbit.span(),
        )
    };
    let binding = ExternalBinding {
        adapter: "test".into(),
        name: "helper".into(),
        span,
        target,
    };
    let report = workspace
        .ingest_bindings("a.rs", "test", &[binding])
        .expect("bindings");
    assert_eq!(report.corroborated().len(), 1);

    let view = Lens::Calls.materialize(&workspace, "main", 8).expect("lens");
    assert_eq!(view.edges.len(), 1);
    assert!(view.edges[0].corroborated);
    assert_eq!(view.receipt.grade(), Grade::E3);
    let frontier = workspace.fingerprint_of(view.dependencies());
    assert_eq!(
        Verifier::new(frontier, Grade::E3, true).verify(&view.receipt),
        Ok(())
    );
}

#[test]
fn degrade_truncates_and_names_the_omission() {
    let mut workspace = Workspace::new();
    workspace
        .ingest("d.rs", rust(), "fn dup() {}\nfn dup() {}\n")
        .expect("ingest");
    assert_eq!(workspace.definitions("dup").len(), 2);
    let view = Lens::Definitions
        .materialize_with(&workspace, "dup", 1, Mode::Degrade)
        .expect("degraded view");
    assert_eq!(view.nodes.len(), 1);
    assert!(view.receipt.residue().contains("1 of 2"));
    assert_eq!(view.hologram.definitions, 2);
    assert_eq!(view.hologram.included, 1);
    assert_eq!(view.hologram.included_edges, 0);
    let frontier = workspace.fingerprint_of(view.dependencies());
    assert_eq!(
        Verifier::new(frontier, Grade::E2, true).verify(&view.receipt),
        Ok(())
    );
    assert_eq!(
        Lens::Definitions.materialize_with(&workspace, "dup", 1, Mode::Exact),
        Err(LensError::BudgetExceeded)
    );
}

#[test]
fn plan_reports_the_exact_requirement_before_materializing() {
    let workspace = single_file_workspace();
    let plan = Lens::Calls.plan(workspace, "main", 8).expect("plan");
    assert_eq!(plan.definitions, 1);
    assert_eq!(plan.nodes.len(), 1);
    assert_eq!(&*plan.nodes[0], "main");
    assert_eq!(plan.edges, 1);
    assert_eq!(plan.minimum_budget, 1);
    assert!(plan.sufficient);
    assert_eq!(plan.grade, Grade::E2);
    assert!(plan.estimated_bytes > 0);
    assert_eq!(plan.estimated_tokens, plan.estimated_bytes / 4);
    let plan = Lens::Calls.plan(workspace, "main", 0).expect("plan");
    assert!(!plan.sufficient);
    assert_eq!(plan.minimum_budget, 1);
    assert_eq!(
        Lens::Definitions.plan(workspace, "missing", 8),
        Err(LensError::MissingName)
    );
}

#[test]
fn dataflow_lens_reads_bind_edges_from_the_relation_store() {
    let mut workspace = Workspace::new();
    workspace
        .ingest("d.rs", rust(), "struct S {}\nfn f(x: S) {}\n")
        .expect("ingest");
    let view = Lens::Dataflow
        .materialize(&workspace, "f", 8)
        .expect("dataflow");
    assert_eq!(view.nodes.len(), 1);
    assert_eq!(view.edges.len(), 1);
    assert_eq!(view.edges[0].name.as_ref(), "S");
    assert_eq!(view.receipt.grade(), Grade::E2);
    let plan = Lens::Dataflow.plan(&workspace, "f", 8).expect("plan");
    assert_eq!(plan.edges, 1);
    let frontier = workspace.fingerprint_of(view.dependencies());
    assert_eq!(
        Verifier::new(frontier, Grade::E2, true).verify(&view.receipt),
        Ok(())
    );
}

#[test]
fn observer_capsule_lease_tracks_frontier_and_epoch() {
    let workspace = single_file_workspace();
    let view = Lens::Calls.materialize(workspace, "main", 8).expect("view");
    let mut capsule = Capsule::new(
        view,
        3,
        Intent {
            lens: Lens::Calls,
            name: "main".into(),
            budget: 8,
            tokens: None,
        },
        Fuel {
            nodes: 8,
            tokens: 100,
        },
        0,
    );
    assert!(!capsule.ambiguous());
    assert!(capsule.authorize(Fuel {
        nodes: 8,
        tokens: 100,
    }));
    assert!(!capsule.authorize(Fuel {
        nodes: 9,
        tokens: 100,
    }));
    assert!(capsule.spend(Fuel {
        nodes: 3,
        tokens: 40,
    }));
    assert_eq!(
        capsule.remaining(),
        Fuel {
            nodes: 5,
            tokens: 60,
        }
    );
    assert!(!capsule.spend(Fuel {
        nodes: 6,
        tokens: 60,
    }));
    assert_eq!(
        capsule.remaining(),
        Fuel {
            nodes: 5,
            tokens: 60,
        }
    );
    assert!(capsule.valid(workspace, 3));
    assert!(!capsule.valid(workspace, 4));
    let mut changed = workspace.clone();
    changed
        .update(
            "a.rs",
            rust(),
            "fn helper() {}\nfn main() { helper(); helper(); }\n",
        )
        .expect("update");
    assert!(!capsule.valid(&changed, 3));
}

#[test]
fn effect_and_security_lenses_filter_the_field_plane() {
    let mut workspace = single_file_workspace().clone();
    let start = HELPER_MAIN.find("main").expect("main");
    let field = tensor_identity::ExternalField {
        adapter: "fixture".into(),
        name: "main".into(),
        span: start..start + "main".len(),
        key: "effect".into(),
        value: "read".into(),
    };
    let report = workspace
        .ingest_fields("a.rs", "fixture", std::slice::from_ref(&field))
        .expect("fields");
    assert_eq!(report.accepted().len(), 1);

    let effect = Lens::Effect
        .materialize(&workspace, "main", 8)
        .expect("effect");
    assert_eq!(effect.fields.len(), 1);
    assert_eq!(effect.fields[0].key.as_ref(), "effect");
    assert_eq!(effect.fields[0].value.as_ref(), "read");
    assert_eq!(effect.receipt.grade(), Grade::E3);
    assert!(Lens::Security
        .materialize(&workspace, "main", 8)
        .expect("security")
        .fields
        .is_empty());
    assert_eq!(
        Lens::Effect.plan(&workspace, "main", 8).expect("plan").fields,
        1
    );
}

#[test]
fn architecture_groups_files_and_polyglot_filters_same_language_calls() {
    let workspace = single_file_workspace();
    let architecture = Lens::Architecture
        .materialize(workspace, "main", 8)
        .expect("architecture");
    assert_eq!(architecture.modules.len(), 1);
    assert_eq!(&*architecture.modules[0].path, "a.rs");
    assert_eq!(&*architecture.modules[0].language, "rust");
    assert_eq!(architecture.modules[0].definitions, 1);
    assert_eq!(architecture.receipt.grade(), Grade::E2);

    let polyglot = Lens::Polyglot
        .materialize(workspace, "main", 8)
        .expect("polyglot");
    assert!(
        polyglot.edges.is_empty(),
        "same-language calls are not polyglot edges"
    );
    assert_eq!(&*polyglot.modules[0].language, "rust");
    assert_eq!(
        Lens::Calls
            .materialize(workspace, "main", 8)
            .expect("calls")
            .edges
            .len(),
        1
    );
}

#[test]
fn polyglot_keeps_cross_file_cross_language_calls() {
    let typescript = Language::named("typescript").expect("roster");
    let mut workspace = Workspace::new();
    let ts_source = "export function run() { helper(); }\n";
    workspace
        .ingest("a.rs", rust(), "fn helper() {}\nfn main() { }\n")
        .expect("rust");
    workspace.ingest("b.ts", &typescript, ts_source).expect("ts");
    let target_span = workspace.definitions("helper")[0].orbit.span();
    let start = ts_source.find("helper()").expect("reference");
    let report = workspace.ingest_cross_bindings(&[tensor_index::ExternalWorkspaceBinding {
        adapter: "test".into(),
        source: "b.ts".into(),
        name: "helper".into(),
        span: start..start + "helper".len(),
        target_file: "a.rs".into(),
        target_span,
    }]);
    assert!(report.refused().is_empty(), "{:?}", report.refused());

    let polyglot = Lens::Polyglot
        .materialize(&workspace, "run", 8)
        .expect("polyglot");
    assert_eq!(polyglot.edges.len(), 1);
    assert_eq!(&*polyglot.edges[0].language, "typescript");
    assert_eq!(&*polyglot.edges[0].target_language, "rust");
    assert_eq!(polyglot.modules.len(), 1);
    assert_eq!(&*polyglot.modules[0].language, "typescript");
}

#[test]
fn token_budget_rejects_under_plan_and_accepts_exact_fit_for_fields_and_calls() {
    let workspace = single_file_workspace();
    for lens in [Lens::Fields, Lens::Calls] {
        let plan = lens.plan(workspace, "main", 8).expect("plan");
        assert!(plan.estimated_tokens > 0);

        // Zero and one-under token budgets must fail with TokenBudgetExceeded.
        for tight in [0, plan.estimated_tokens - 1] {
            let refused = lens.materialize_budgeted(
                workspace,
                "main",
                tensor_lens::Budget {
                    nodes: 8,
                    tokens: tight,
                },
                Mode::Exact,
            );
            assert_eq!(refused, Err(LensError::TokenBudgetExceeded));
        }

        // Exact-fit token budget must succeed and match planned counts.
        let view = lens
            .materialize_budgeted(
                workspace,
                "main",
                tensor_lens::Budget {
                    nodes: 8,
                    tokens: plan.estimated_tokens,
                },
                Mode::Exact,
            )
            .expect("exact-fit token budget");
        assert_eq!(view.nodes.len(), plan.definitions);
        assert_eq!(view.fields.len(), plan.fields);
        assert_eq!(view.edges.len(), plan.edges);
        assert_eq!(view.hologram.estimated_tokens, plan.estimated_tokens);
    }
}

#[test]
fn many_same_named_definitions_with_adapter_bindings_attribute_every_call_once() {
    use std::fmt::Write as _;

    let mut source = String::from("fn target() {}\n");
    for idx in 0..400 {
        let _ = writeln!(
            source,
            "mod m{idx} {{ pub fn work() {{ target(); target(); target(); target(); target(); }} }}"
        );
    }
    // Also verify nested same-named definitions attribute inner calls only to the inner orbit.
    source.push_str("fn nested_work() { fn nested_work() { target(); } target(); }\n");

    let mut workspace = Workspace::new();
    workspace
        .ingest("many.rs", rust(), &source)
        .expect("ingest many.rs");
    let target_orbit = workspace.definitions("target")[0].orbit;
    let target_span = target_orbit.span();
    let target_id = target_orbit.id();

    let file = workspace.file("many.rs").expect("many.rs");
    let expected_spans: Vec<_> = file
        .index()
        .references()
        .iter()
        .filter(|reference| reference.name() == "target")
        .map(tensor_identity::Reference::name_span)
        .collect();
    assert_eq!(expected_spans.len(), 2002);

    let records: Vec<tensor_identity::ExternalBinding> = expected_spans
        .iter()
        .map(|span| tensor_identity::ExternalBinding {
            adapter: "test".into(),
            name: "target".into(),
            span: span.clone(),
            target: target_span.clone(),
        })
        .collect();
    let report = workspace
        .ingest_bindings("many.rs", "test", &records)
        .expect("ingest bindings");
    assert_eq!(report.refused().len(), 0);
    assert_eq!(report.corroborated().len(), 2002);

    let plan = Lens::Calls.plan(&workspace, "work", 500).expect("plan");
    assert_eq!(plan.definitions, 400);
    assert_eq!(plan.edges, 2000);
    assert_eq!(plan.grade, Grade::E3);

    let view = Lens::Calls
        .materialize(&workspace, "work", 500)
        .expect("calls");
    assert_eq!(view.nodes.len(), 400);
    assert_eq!(view.edges.len(), 2000);
    assert_eq!(view.hologram.edges, 2000);
    assert_eq!(view.hologram.grade, Grade::E3);
    assert!(view.edges.iter().all(|edge| edge.corroborated
        && edge.target == target_id
        && &*edge.name == "target"));
    let view_spans: Vec<_> = view.edges.iter().map(|edge| edge.span.clone()).collect();
    assert_eq!(view_spans, expected_spans[..2000]);

    let nested = Lens::Calls
        .materialize(&workspace, "nested_work", 8)
        .expect("nested calls");
    assert_eq!(nested.nodes.len(), 2);
    assert_eq!(nested.edges.len(), 2);
    assert!(nested.edges.iter().all(|edge| edge.corroborated));
    let nested_spans: Vec<_> = nested.edges.iter().map(|edge| edge.span.clone()).collect();
    assert_eq!(nested_spans, expected_spans[2000..]);
}

#[test]
fn mixed_evidence_duplicate_relations_keep_last_inserted_edge() {
    let source = "fn helper() {}\nfn main() { helper(); }\n";
    let mut workspace = Workspace::new();
    workspace.ingest("a.rs", rust(), source).expect("ingest");

    let file = workspace.file("a.rs").expect("file");
    let rel = &file.index().relations()[0];
    let target = rel.target();
    let src_orbit = rel.source().expect("source orbit");
    let span = rel.span();
    let name_span = rel.name_span();
    let ev_span = rel.evidence().span();

    // Build exact wire bytes of the single encoded Relation inside TAID v9.
    let mut rel_bytes = Vec::new();
    rel_bytes.push(1); // Family::Invoke
    rel_bytes.extend_from_slice(&target.bits().to_le_bytes());
    rel_bytes.push(1); // Some(source)
    rel_bytes.extend_from_slice(&src_orbit.bits().to_le_bytes());
    rel_bytes.extend_from_slice(&u32::try_from(rel.name().len()).expect("name len fits u32").to_le_bytes());
    rel_bytes.extend_from_slice(rel.name().as_bytes());
    rel_bytes.extend_from_slice(&(span.start as u64).to_le_bytes());
    rel_bytes.extend_from_slice(&(span.end as u64).to_le_bytes());
    rel_bytes.extend_from_slice(&(name_span.start as u64).to_le_bytes());
    rel_bytes.extend_from_slice(&(name_span.end as u64).to_le_bytes());
    let grade_offset = rel_bytes.len();
    rel_bytes.push(rel.evidence().grade().to_byte());
    rel_bytes.push(rel.evidence().channel().to_byte());
    rel_bytes.extend_from_slice(&(ev_span.start as u64).to_le_bytes());
    rel_bytes.extend_from_slice(&(ev_span.end as u64).to_le_bytes());

    let mut e3_rel = rel_bytes.clone();
    e3_rel[grade_offset] = Grade::E3.to_byte();

    // Patch the TAWS v4 snapshot so the file's TAID v9 index carries [E3, E2] at the same span.
    let raw = workspace.bytes();
    let taid_pos = raw
        .windows(4)
        .position(|w| w == b"TAID")
        .expect("TAID magic");
    let idx_len_pos = taid_pos - 4;
    let old_idx_len = u32::from_le_bytes(raw[idx_len_pos..taid_pos].try_into().expect("len"));

    let mut needle = Vec::with_capacity(4 + rel_bytes.len());
    needle.extend_from_slice(&1_u32.to_le_bytes());
    needle.extend_from_slice(&rel_bytes);
    let rel_count_pos = raw
        .windows(needle.len())
        .position(|w| w == needle.as_slice())
        .expect("encoded single relation");

    let mut patched = Vec::with_capacity(raw.len() + e3_rel.len());
    patched.extend_from_slice(&raw[..rel_count_pos]);
    patched.extend_from_slice(&2_u32.to_le_bytes());
    patched.extend_from_slice(&e3_rel);
    patched.extend_from_slice(&rel_bytes);
    patched.extend_from_slice(&raw[rel_count_pos + needle.len()..]);
    let new_idx_len = old_idx_len + u32::try_from(e3_rel.len()).expect("len fits u32");
    patched[idx_len_pos..taid_pos].copy_from_slice(&new_idx_len.to_le_bytes());

    let decoded = Workspace::decode(&patched).expect("decode patched workspace");
    assert_eq!(decoded.file("a.rs").expect("file").index().relations().len(), 2);

    // Last inserted edge (E2) must win over the earlier E3 duplicate.
    let plan = Lens::Calls.plan(&decoded, "main", 8).expect("plan");
    assert_eq!(plan.edges, 1);
    assert_eq!(plan.grade, Grade::E2);

    let view = Lens::Calls.materialize(&decoded, "main", 8).expect("calls");
    assert_eq!(view.edges.len(), 1);
    assert!(!view.edges[0].corroborated);
    assert_eq!(view.hologram.grade, Grade::E2);

    // Structural E2 followed by an adapter E3 binding must still upgrade the edge to E3.
    let helper_span = workspace.definitions("helper")[0].orbit.span();
    let report = workspace
        .ingest_bindings(
            "a.rs",
            "test",
            &[tensor_identity::ExternalBinding {
                adapter: "test".into(),
                name: "helper".into(),
                span: name_span,
                target: helper_span,
            }],
        )
        .expect("ingest binding");
    assert_eq!(report.refused().len(), 0);

    let upgraded = Lens::Calls
        .materialize(&workspace, "main", 8)
        .expect("upgraded calls");
    assert_eq!(upgraded.edges.len(), 1);
    assert!(upgraded.edges[0].corroborated);
    assert_eq!(upgraded.hologram.grade, Grade::E3);
}
