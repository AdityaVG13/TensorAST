//! One caller-owned core journey through real storage, syntax and semantics.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use tensor_json::{Value, json};
use std::ops::Range;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tensor_codemode::{execute_session, CoreError, CoreSession, Lens, RenameResult};
use tensor_identity::{Event, Grade};
use tensor_index::ExternalWorkspaceBinding;
use tensor_receipt::{Receipt, Verifier};
use tensor_syntax::Language;

#[path = "support/json_call.rs"]
mod json_call;
#[path = "support/sources.rs"]
mod sources;

use json_call::{json_call, json_reply};
use sources::HELPER_MAIN;

fn directory(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ta-core-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

fn rename_helper(
    session: &mut CoreSession,
    expires: u64,
    path: &str,
    new_name: &str,
) -> Result<RenameResult, CoreError> {
    let capsule = session
        .capsule(Lens::Definitions, "helper", 8, Some(100), expires)
        .unwrap();
    session.rename(capsule, path, "helper", new_name)
}

fn bind_external(
    adapter: &str,
    source: &str,
    name: &str,
    span: Range<usize>,
    target_file: &str,
    target_span: Range<usize>,
) -> ExternalWorkspaceBinding {
    ExternalWorkspaceBinding {
        adapter: adapter.into(),
        source: source.into(),
        name: name.into(),
        span,
        target_file: target_file.into(),
        target_span,
    }
}

fn session_call(request: &Value) -> Value {
    json_reply(execute_session, request)
}

fn open_json(label: &str) -> (PathBuf, u64) {
    let store = directory(label);
    let handle = json_call(&json!({"op":"core.open", "store":store.to_str().unwrap()}))["handle"]
        .as_u64()
        .unwrap();
    (store, handle)
}

fn ingest_rust_json(handle: u64, path: &str, source: &str) {
    assert_eq!(
        json_call(&json!({"op":"core.ingest", "handle":handle, "language":"rust", "path":path, "source":source}))["ok"],
        true
    );
}

fn close_json(handle: u64) {
    assert_eq!(
        json_call(&json!({"op":"core.close", "handle":handle}))["ok"],
        true
    );
}

#[test]
fn core_session_commits_reopens_and_renames_without_losing_identity() {
    let directory = directory("journey");
    let mut session = CoreSession::open(&directory).expect("new session");
    let rust = Language::RUST;
    let typescript = Language::named("typescript").expect("typescript");
    session
        .ingest("a.rs", &rust, HELPER_MAIN)
        .expect("rust ingest");
    session
        .ingest(
            "a.ts",
            &typescript,
            "function helper() {}\nfunction main() { helper(); }\n",
        )
        .expect("typescript ingest");
    assert_eq!(session.workspace().len(), 2);

    let view = session.lens(Lens::Calls, "main", 8).expect("calls");
    assert_eq!(view.edges.len(), 2, "both semantic-pair files participate");
    let receipt = Receipt::decode(&view.receipt.encode()).expect("external receipt bytes");
    Verifier::new(receipt.frontier(), Grade::E2, true)
        .verify(&receipt)
        .expect("independent verification");
    assert_eq!(session.lens(Lens::Calls, "main", 8).expect("cached"), view);
    assert_eq!(session.cache_stats().hits, 1);
    let mut isolated = CoreSession::open(directory.clone().join("authority")).expect("isolated");
    isolated
        .ingest("a.rs", &rust, HELPER_MAIN)
        .unwrap();
    let capsule = isolated
        .capsule(Lens::Definitions, "helper", 8, Some(100), 4)
        .expect("capsule");
    assert_eq!(capsule.view.nodes.len(), 1);
    let helper = session.workspace().definitions("helper")[0].orbit.id();

    let before = session
        .workspace()
        .file("a.rs")
        .unwrap()
        .source()
        .to_owned();
    let renamed = isolated
        .rename(capsule.clone(), "a.rs", "helper", "util")
        .expect("rename");
    assert_eq!(renamed.replacements, 2);
    assert_eq!(renamed.orbit, helper);
    assert_eq!(
        isolated.workspace().file("a.rs").unwrap().source(),
        "fn util() {}\nfn main() { util(); }\n"
    );
    assert_ne!(before, isolated.workspace().file("a.rs").unwrap().source());
    assert!(isolated.workspace().saw(helper, Event::Rename));
    assert!(matches!(
        isolated.rename(capsule, "a.rs", "helper", "other"),
        Err(CoreError::StaleCapsule)
    ));

    let first = session.commit().expect("first commit");
    isolated.commit().expect("isolated commit");
    let reopened = CoreSession::open(&directory).expect("reopen");
    let mut old_session = CoreSession::open_at(&directory, first).unwrap();
    let old_capsule = old_session
        .capsule(Lens::Definitions, "helper", 8, Some(100), 1)
        .unwrap();
    old_session
        .ingest("old.rs", &rust, "fn old() {}\n")
        .unwrap();
    assert!(!old_capsule.valid(old_session.workspace(), old_session.epoch()));
    assert!(matches!(
        old_session.rename(old_capsule, "a.rs", "util", "other"),
        Err(CoreError::StaleCapsule)
    ));
    assert_eq!(reopened.workspace(), session.workspace());
    assert_eq!(reopened.current(), Some(first));
    assert_eq!(reopened.workspace().relations_to(helper, None).len(), 1);
    assert_eq!(
        reopened.workspace().file("a.ts").unwrap().source(),
        "function helper() {}\nfunction main() { helper(); }\n"
    );

    let mut stale = CoreSession::open_at(&directory, first).expect("historical root");
    stale
        .ingest("b.rs", &rust, "fn later() {}\n")
        .expect("later");
    stale.commit().expect("child of first");
    assert_eq!(CoreSession::open(&directory).unwrap().workspace().len(), 3);
}

#[test]
#[allow(clippy::too_many_lines)]
fn core_rename_requires_the_actual_target_and_only_bound_references() {
    let rust = Language::RUST;
    let mut session = CoreSession::open(directory("rename-scope")).unwrap();
    let source = "fn helper() {}\nfn caller() { helper(); }\n";
    session.ingest("a.rs", &rust, source).unwrap();
    session.ingest("b.rs", &rust, "fn other() {}\n").unwrap();
    assert!(matches!(
        rename_helper(&mut session, 4, "b.rs", "util"),
        Err(CoreError::CapsuleTarget)
    ));
    let go = Language::named("go").unwrap();
    session
        .ingest(
            "c.go",
            &go,
            "package main\nfunc helper() {}\nfunc caller() { helper() }\n",
        )
        .unwrap();
    let renamed = rename_helper(&mut session, 6, "c.go", "util").unwrap();
    assert_eq!(renamed.replacements, 2);
    assert_eq!(
        session.workspace().file("c.go").unwrap().source(),
        "package main\nfunc util() {}\nfunc caller() { util() }\n"
    );
    let mut selective = CoreSession::open(directory("rename-bound")).unwrap();
    selective.ingest("a.rs", &rust, "fn helper() {}\n").unwrap();
    selective
        .ingest("b.rs", &rust, "fn main() { helper(); }\n")
        .unwrap();
    let helper = selective.workspace().definitions("helper")[0].orbit.id();
    let reference = selective
        .workspace()
        .file("b.rs")
        .unwrap()
        .index()
        .references()
        .iter()
        .find(|reference| reference.name() == "helper")
        .unwrap()
        .name_span();
    let report = selective
        .ingest_cross_bindings(&[bind_external(
            "rust-analyzer",
            "b.rs",
            "helper",
            reference,
            "a.rs",
            0..14,
        )])
        .unwrap();
    assert_eq!(report.corroborated().len(), 1);
    let result = rename_helper(&mut selective, 4, "a.rs", "util").unwrap();
    assert_eq!(result.replacements, 2);
    assert_eq!(result.orbit, helper);
    assert_eq!(
        selective.workspace().file("b.rs").unwrap().source(),
        "fn main() { util(); }\n"
    );

    let mut invalid = CoreSession::open(directory("rename-invalid-name")).unwrap();
    invalid.ingest("a.rs", &rust, HELPER_MAIN).unwrap();
    let error = rename_helper(&mut invalid, 4, "a.rs", "a+b")
        .expect_err("non-identifier replacement");
    assert!(
        matches!(error, CoreError::InvalidName | CoreError::InvalidSyntax),
        "{error}"
    );

    let mut conflicting = CoreSession::open(directory("rename-conflict")).unwrap();
    let conflicting_source = "fn helper() {}\nfn caller(value: helper) { helper(); }\n";
    conflicting
        .ingest("a.rs", &rust, conflicting_source)
        .unwrap();
    let helper = conflicting.workspace().definitions("helper")[0].orbit.id();
    let report = conflicting
        .ingest_cross_bindings(&[bind_external(
            "rust-analyzer",
            "a.rs",
            "helper",
            42..48,
            "a.rs",
            0..14,
        )])
        .unwrap();
    assert_eq!(report.corroborated().len(), 1);
    let result = rename_helper(&mut conflicting, 4, "a.rs", "util").unwrap();
    assert_eq!(result.replacements, 2);
    assert_eq!(result.orbit, helper);
    assert_eq!(
        conflicting.workspace().file("a.rs").unwrap().source(),
        "fn util() {}\nfn caller(value: helper) { util(); }\n"
    );

    let mut ambiguous = CoreSession::open(directory("rename-ambiguous")).unwrap();
    ambiguous
        .ingest(
            "a.rs",
            &rust,
            "struct helper;\nfn helper() {}\nfn caller() { helper(); }\n",
        )
        .unwrap();
    let mut capsule = ambiguous
        .capsule(Lens::Definitions, "helper", 8, Some(100), 4)
        .unwrap();
    capsule.ambiguities = 0;
    assert!(matches!(
        ambiguous.rename(capsule, "a.rs", "helper", "util"),
        Err(CoreError::Ambiguous)
    ));
    assert_eq!(
        ambiguous.workspace().file("a.rs").unwrap().source(),
        "struct helper;\nfn helper() {}\nfn caller() { helper(); }\n"
    );
}

#[test]
fn evidenced_cross_language_rename_preserves_each_grammar_and_reopens() {
    let directory = directory("mixed-rename");
    let mut session = CoreSession::open(&directory).unwrap();
    session
        .ingest("a.rs", &Language::RUST, "fn helper() {}\n")
        .unwrap();
    let source = "function main() { helper(); }\n";
    let typescript = Language::named("typescript").unwrap();
    session.ingest("b.ts", &typescript, source).unwrap();
    let target = session.workspace().definitions("helper")[0].orbit.id();
    let start = source.find("helper").unwrap();
    let report = session
        .ingest_cross_bindings(&[bind_external(
            "polyglot-lsp",
            "b.ts",
            "helper",
            start..start + "helper".len(),
            "a.rs",
            0..14,
        )])
        .unwrap();
    assert_eq!(report.corroborated().len(), 1);
    let renamed = rename_helper(&mut session, 8, "a.rs", "util")
        .expect("mixed-language rename");
    assert_eq!(renamed.orbit, target);
    assert_eq!(renamed.replacements, 2);
    assert_eq!(renamed.source.as_ref(), "fn util() {}\n");
    assert_eq!(
        session.workspace().file("b.ts").unwrap().source(),
        "function main() { util(); }\n"
    );
    assert_eq!(
        session.workspace().file("b.ts").unwrap().language(),
        "typescript"
    );
    let root = session.commit().unwrap();
    let reopened = CoreSession::open(&directory).unwrap();
    assert_eq!(reopened.current(), Some(root));
    assert_eq!(reopened.workspace(), session.workspace());
    assert_eq!(
        reopened.workspace().definitions("util")[0].orbit.id(),
        target
    );
}

#[test]
fn core_json_token_budgets_fail_closed() {
    let (_, handle) = open_json("token-budget");
    let source = "fn helper() {}\n";
    ingest_rust_json(handle, "a.rs", source);
    for op in ["core.lens", "core.capsule", "lens", "capsule"] {
        for tokens in [json!(0), json!(-1), json!("0"), json!(false), json!([])] {
            let result = json_call(
                &json!({"op":op, "handle":handle, "language":"rust", "path":"a.rs", "source":source, "lens":"definitions", "name":"helper", "budget":8, "tokens":tokens, "expires":4}),
            );
            assert_eq!(result["ok"], false, "{op} accepted {tokens}: {result}");
        }
        for tokens in [json!(100), Value::Null] {
            let result = json_call(
                &json!({"op":op, "handle":handle, "language":"rust", "path":"a.rs", "source":source, "lens":"definitions", "name":"helper", "budget":8, "tokens":tokens, "expires":4}),
            );
            assert_eq!(result["ok"], true, "{op} rejected {tokens}: {result}");
        }
    }
    close_json(handle);
}

#[test]
fn foreign_session_cannot_consume_an_owned_capsule() {
    let (_, owner) = open_json("capsule-owner");
    let (_, foreign) = open_json("capsule-foreign");
    ingest_rust_json(owner, "a.rs", "fn helper() {}\n");
    let capsule = json_call(&json!({"op":"core.capsule", "handle":owner, "lens":"definitions", "name":"helper", "budget":8, "tokens":100, "expires":4}))["capsule"].as_u64().unwrap();
    for handle in [foreign, u64::MAX] {
        let result = json_call(
            &json!({"op":"core.rename", "handle":handle, "capsule":capsule, "path":"a.rs", "old":"helper", "new":"util"}),
        );
        assert_eq!(result["ok"], false, "foreign rename: {result}");
    }
    let result = json_call(
        &json!({"op":"core.rename", "handle":owner, "capsule":capsule, "path":"a.rs", "old":"helper", "new":"util"}),
    );
    assert_eq!(result["ok"], true, "owned rename: {result}");
    assert_eq!(result["source"], "fn util() {}\n");
    assert_eq!(
        json_call(
            &json!({"op":"core.rename", "handle":owner, "capsule":capsule, "path":"a.rs", "old":"util", "new":"again"})
        )["ok"],
        false
    );
    for handle in [owner, foreign] {
        close_json(handle);
    }
}

#[test]
fn sessions_follow_the_journal_when_the_pointer_rename_is_lost() {
    let dir = directory("lost-rename");
    let pointer = dir.join("CURRENT");
    let mut writer = CoreSession::open(&dir).unwrap();
    writer.ingest("a.rs", &Language::RUST, "fn a() {}").unwrap();
    let a = writer.commit().unwrap();
    let first = std::fs::read(&pointer).unwrap();
    writer.ingest("b.rs", &Language::RUST, "fn b() {}").unwrap();
    let b = writer.commit().unwrap();

    std::fs::rename(&pointer, dir.join("lost-pointer")).unwrap();
    let mut session = CoreSession::open(&dir).unwrap();
    assert_eq!(session.current(), Some(b));
    assert_eq!(session.workspace().len(), 2);
    assert!(!pointer.exists());

    std::fs::write(&pointer, &first).unwrap();
    let mut historical = CoreSession::open_at(&dir, a).unwrap();
    assert_eq!(historical.workspace().len(), 1);
    historical
        .ingest("c.rs", &Language::RUST, "fn c() {}")
        .unwrap();
    assert!(matches!(
        historical.commit(),
        Err(CoreError::CommitConflict)
    ));
    assert_eq!(std::fs::read(&pointer).unwrap(), first);

    session.reopen().unwrap();
    assert_eq!(session.current(), Some(b));
    session
        .ingest("c.rs", &Language::RUST, "fn c() {}")
        .unwrap();
    let c = session.commit().unwrap();
    let store = tensor_epoch::EpochStore::new(&dir).unwrap();
    assert_eq!(store.load(c).unwrap().parent(), Some(b));
    assert!(store.audit().unwrap().is_chain());
    assert_eq!(CoreSession::open(&dir).unwrap().workspace().len(), 3);
}

#[test]
fn a_damaged_newest_commit_is_reported_and_can_be_saved_over() {
    let dir = directory("damaged-newest");
    let pointer = dir.join("CURRENT");
    let mut live = CoreSession::open(&dir).unwrap();
    live.ingest("a.rs", &Language::RUST, "fn a() {}").unwrap();
    let a = live.commit().unwrap();
    live.ingest("b.rs", &Language::RUST, "fn b() {}").unwrap();
    let b = live.commit().unwrap();
    let mut idle = CoreSession::open(&dir).unwrap();

    let store = tensor_epoch::EpochStore::new(&dir).unwrap();
    let blob = store
        .vault()
        .root()
        .join(store.load(b).unwrap().vault_root().hex());
    std::fs::remove_file(&blob).unwrap();
    let named = std::fs::read(&pointer).unwrap();
    for lost_pointer in [false, true] {
        if lost_pointer {
            std::fs::remove_file(&pointer).unwrap();
        }
        // Neither the older commit nor an empty workspace stands in for it.
        assert!(matches!(
            CoreSession::open(&dir),
            Err(CoreError::Storage(_))
        ));
        assert!(matches!(idle.reopen(), Err(CoreError::Storage(_))));
        assert_eq!(idle.current(), Some(b));
        assert_eq!(idle.workspace().len(), 2);
    }
    std::fs::write(&pointer, named).unwrap();
    assert_eq!(CoreSession::open_at(&dir, a).unwrap().workspace().len(), 1);

    live.ingest("c.rs", &Language::RUST, "fn c() {}").unwrap();
    let c = live.commit().unwrap();
    let healed = CoreSession::open(&dir).unwrap();
    assert_eq!(healed.current(), Some(c));
    assert_eq!(healed.workspace().len(), 3);
}

#[test]
fn core_calls_refuse_stale_handles_bad_syntax_and_conflicting_commits() {
    let directory = directory("refusal");
    let rust = Language::RUST;
    let mut first = CoreSession::open(&directory).unwrap();
    let mut second = CoreSession::open(&directory).unwrap();
    first.ingest("a.rs", &rust, "fn one() {}\n").unwrap();
    second.ingest("b.rs", &rust, "fn two() {}\n").unwrap();
    first.commit().unwrap();
    assert!(matches!(second.commit(), Err(CoreError::CommitConflict)));
    assert_eq!(CoreSession::open(&directory).unwrap().workspace().len(), 1);
    assert!(matches!(
        first.ingest("bad.rs", &rust, "fn broken("),
        Err(CoreError::InvalidSyntax)
    ));
    assert!(matches!(
        first.capsule(Lens::Calls, "one", 8, Some(1), 0),
        Err(CoreError::Lens(_))
    ));

    let opened = session_call(&json!({"op":"core.open", "store":directory.to_str().unwrap()}));
    let handle = opened["handle"].as_u64().unwrap();
    let closed = session_call(&json!({"op":"core.close", "handle":handle}));
    assert_eq!(closed["ok"], true);
    let reclosed = session_call(&json!({"op":"core.close", "handle":handle}));
    assert_eq!(reclosed["ok"], false);
    assert!(reclosed["error"].as_str().unwrap().contains("unknown session"));
}

#[test]
fn rename_tracks_definition_after_earlier_reference_edits() {
    for source in [
        "fn caller() { helper(); } fn helper() {}",
        "fn caller() { helper(); helper(); } fn helper() { helper(); }",
    ] {
        for replacement in ["x", "expanded_name"] {
            let directory = directory("forward-rename");
            let mut session = CoreSession::open(&directory).unwrap();
            session.ingest("a.rs", &Language::RUST, source).unwrap();
            let orbit = session.workspace().definitions("helper")[0].orbit.id();
            let result = rename_helper(&mut session, 8, "a.rs", replacement)
                .expect("forward reference rename");
            assert_eq!(result.source.as_ref(), source.replace("helper", replacement));
            assert_eq!(result.replacements, source.matches("helper").count());
            assert_eq!(result.orbit, orbit);
            assert_eq!(
                session.workspace().definitions(replacement)[0].orbit.id(),
                orbit
            );
            session.commit().unwrap();
            let reopened = CoreSession::open(&directory).unwrap();
            assert_eq!(reopened.workspace(), session.workspace());
        }
    }
}

#[test]
fn reopen_keeps_epoch_monotonic_and_cannot_revive_expired_authority() {
    let (_, handle) = open_json("reopen-lease");
    ingest_rust_json(handle, "a.rs", "fn helper() {}");
    assert_eq!(
        json_call(&json!({"op":"core.commit", "handle":handle}))["ok"],
        true
    );
    let issue = |expires| {
        json_call(&json!({"op":"core.capsule", "handle":handle, "lens":"definitions", "name":"helper", "budget":8, "tokens":100, "expires":expires}))["capsule"].as_u64().unwrap()
    };
    let expired = issue(1);
    let retained = issue(100);
    ingest_rust_json(handle, "b.rs", "fn later() {}");
    let before = json_call(&json!({"op":"core.stats", "handle":handle}))["epoch"]
        .as_u64()
        .unwrap();
    assert_eq!(
        json_call(&json!({"op":"core.reopen", "handle":handle}))["ok"],
        true
    );
    let after = json_call(&json!({"op":"core.stats", "handle":handle}));
    assert!(
        after["epoch"].as_u64().unwrap() > before,
        "reopen rewound epoch: {after}"
    );
    assert_eq!(after["files"], 1);
    assert_eq!(
        json_call(
            &json!({"op":"core.rename", "handle":handle, "capsule":expired, "path":"a.rs", "old":"helper", "new":"util"})
        )["ok"],
        false
    );
    assert_eq!(
        json_call(
            &json!({"op":"core.rename", "handle":handle, "capsule":retained, "path":"a.rs", "old":"helper", "new":"util"})
        )["ok"],
        true
    );
    close_json(handle);
}

#[test]
fn malformed_source_fields_cannot_clear_or_create_files() {
    let (store, handle) = open_json("request-source");
    let source = "fn helper() {}";
    ingest_rust_json(handle, "a.rs", source);
    let original = json_call(&json!({"op":"core.lens", "handle":handle, "lens":"definitions", "name":"helper", "budget":8}))["view"].clone();
    assert_eq!(
        json_call(&json!({"op":"core.commit", "handle":handle}))["ok"],
        true
    );
    for op in [
        "core.replace",
        "core.ingest",
        "parse",
        "query",
        "lens",
        "capsule",
    ] {
        for value in [
            None,
            Some(Value::Null),
            Some(json!(42)),
            Some(json!(false)),
            Some(json!([])),
            Some(json!({})),
        ] {
            let mut request = json!({"op":op, "handle":handle, "language":"rust", "path":if op == "core.ingest" { "b.rs" } else { "a.rs" }, "query":"(function_item) @f", "lens":"definitions", "name":"helper", "budget":8, "expires":8});
            if let Some(value) = value {
                request["source"] = value;
            }
            let response = json_call(&request);
            assert_eq!(
                response["ok"], false,
                "malformed source accepted: {request}: {response}"
            );
            assert_eq!(
                json_call(&json!({"op":"core.stats", "handle":handle}))["files"],
                1
            );
            assert_eq!(
                json_call(
                    &json!({"op":"core.lens", "handle":handle, "lens":"definitions", "name":"helper", "budget":8})
                )["view"],
                original
            );
        }
    }
    for epoch in [json!(42), json!(false), json!([]), json!({})] {
        assert_eq!(
            json_call(&json!({"op":"core.open", "store":store.to_str().unwrap(), "epoch":epoch}))["ok"],
            false
        );
    }
    assert_eq!(
        json_call(&json!({"op":"parse", "language":"rust", "source":""}))["ok"],
        true
    );
    assert_eq!(
        json_call(
            &json!({"op":"core.replace", "handle":handle, "language":"rust", "path":"a.rs", "source":""})
        )["ok"],
        true
    );
    assert_eq!(
        json_call(
            &json!({"op":"core.lens", "handle":handle, "lens":"definitions", "name":"helper", "budget":8})
        )["ok"],
        false
    );
    assert_eq!(
        json_call(&json!({"op":"core.reopen", "handle":handle}))["ok"],
        true
    );
    assert_eq!(
        json_call(
            &json!({"op":"core.lens", "handle":handle, "lens":"definitions", "name":"helper", "budget":8})
        )["view"],
        original
    );
    close_json(handle);
}

#[test]
fn rename_does_not_rewrite_a_reference_externally_bound_to_another_definition() {
    let mut session = CoreSession::open(directory("external-override")).unwrap();
    let source = "fn helper() {} fn caller() { helper(); }";
    session.ingest("a.rs", &Language::RUST, source).unwrap();
    session
        .ingest("b.rs", &Language::RUST, "fn helper() {}")
        .unwrap();
    let at = source.rfind("helper").unwrap();
    let report = session
        .ingest_cross_bindings(&[bind_external(
            "provider",
            "a.rs",
            "helper",
            at..at + 6,
            "b.rs",
            0..14,
        )])
        .unwrap();
    assert_eq!(report.corroborated().len(), 1);
    let result = rename_helper(&mut session, 8, "a.rs", "util").unwrap();
    assert_eq!(result.replacements, 1);
    assert_eq!(
        result.source.as_ref(),
        "fn util() {} fn caller() { helper(); }"
    );
    assert_eq!(
        session.workspace().file("b.rs").unwrap().source(),
        "fn helper() {}"
    );
}

#[test]
fn conflicting_external_targets_refuse_rename_without_mutating_the_base() {
    let mut session = CoreSession::open(directory("external-conflict")).unwrap();
    for path in ["a.rs", "b.rs"] {
        session
            .ingest(path, &Language::RUST, "fn helper() {}")
            .unwrap();
    }
    let source = "fn caller() { helper(); }";
    session.ingest("c.rs", &Language::RUST, source).unwrap();
    let at = source.find("helper").unwrap();
    let records: Vec<_> = ["a.rs", "b.rs"]
        .into_iter()
        .map(|target| bind_external(target, "c.rs", "helper", at..at + 6, target, 0..14))
        .collect();
    let report = session.ingest_cross_bindings(&records).unwrap();
    assert_eq!(report.corroborated().len(), 2);
    let before = session.workspace().bytes();
    assert!(matches!(
        rename_helper(&mut session, 8, "a.rs", "util"),
        Err(CoreError::Ambiguous)
    ));
    assert_eq!(session.workspace().bytes(), before);
}

#[test]
fn supplied_grammar_ownership_survives_core_edits_and_reopen() {
    use tensor_syntax::{
        LanguageArtifact, LanguageBundle, LanguageBundleEntry, LanguageDescriptor,
    };
    let parent = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let file = [
        "tensor-syntax".to_owned(),
        format!("tensor-syntax-{}", env!("CARGO_PKG_VERSION")),
    ]
    .into_iter()
    .map(|dir| parent.join(dir).join("src/languages/rust.tlang.gz"))
    // A package ships recipes, not compiled files: then the store holds it.
    .chain(
        tensor_syntax::store::root()
            .and_then(|root| tensor_syntax::store::language_path(&root, "rust").ok()),
    )
    .find(|path| path.is_file())
    .expect("shipped grammar data fixture");
    let mut descriptor = LanguageDescriptor::new("supplied_review");
    descriptor.queries.tags =
        "(function_item name: (identifier) @name) @definition.function".into();
    let bundle = LanguageBundle::new(vec![LanguageBundleEntry::new(
        descriptor,
        LanguageArtifact::Owned(std::fs::read(file).unwrap().into()),
    )])
    .unwrap();
    let language = bundle.named("supplied_review").unwrap().unwrap();
    assert!(Language::named("supplied_review").is_none());
    let directory = directory("supplied-owner");
    let mut session = CoreSession::open(&directory).unwrap();
    session
        .ingest("a.review", &language, "fn helper() {}")
        .unwrap();
    let orbit = session.workspace().definitions("helper")[0].orbit.id();
    let capsule = session
        .capsule(Lens::Definitions, "helper", 8, Some(100), 8)
        .unwrap();
    assert_eq!(
        session
            .rename(capsule, "a.review", "helper", "util")
            .expect("retain supplied grammar")
            .orbit,
        orbit
    );
    session.commit().unwrap();
    session.reopen().unwrap();
    let capsule = session
        .capsule(Lens::Definitions, "util", 8, Some(100), 8)
        .unwrap();
    assert_eq!(
        session
            .rename(capsule, "a.review", "util", "done")
            .unwrap()
            .orbit,
        orbit
    );
    session.commit().unwrap();
    let mut reopened = CoreSession::open(&directory).unwrap();
    assert!(matches!(
        reopened.provide_language("a.review", &Language::RUST),
        Err(CoreError::Workspace(
            tensor_index::IngestError::LanguageChanged
        ))
    ));
    reopened.provide_language("a.review", &language).unwrap();
    let capsule = reopened
        .capsule(Lens::Definitions, "done", 8, Some(100), 8)
        .unwrap();
    assert_eq!(
        reopened
            .rename(capsule, "a.review", "done", "last")
            .unwrap()
            .orbit,
        orbit
    );
    assert_eq!(
        reopened.workspace().file("a.review").unwrap().source(),
        "fn last() {}"
    );
}
