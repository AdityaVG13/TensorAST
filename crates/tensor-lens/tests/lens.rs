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
