//! End-to-end evidence collection through a language-neutral LSP fixture.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};
use tensor_adapter::{AdapterLimits, LspAdapter, LspProvider};
use tensor_index::Workspace;
use tensor_syntax::Language;

const INTERPRETER: &str = if cfg!(windows) { "python" } else { "python3" };

fn python() -> &'static Language {
    static PYTHON: OnceLock<Language> = OnceLock::new();
    PYTHON.get_or_init(|| Language::named("python").expect("roster"))
}

const SERVER: &str = r#"
import json, sys
source = sys.stdin.buffer
output = sys.stdout.buffer

def send(value):
    body = json.dumps(value, separators=(",", ":")).encode()
    output.write(("Content-Length: %d\r\n\r\n" % len(body)).encode() + body)
    output.flush()

while True:
    length = None
    while True:
        line = source.readline()
        if not line:
            raise SystemExit(0)
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1])
    request = json.loads(source.read(length))
    method = request.get("method")
    if method == "initialize":
        send({"jsonrpc":"2.0", "id":request["id"], "result":{
            "capabilities":{"positionEncoding":"utf-16", "definitionProvider":True,
                            "hoverProvider":True}}})
    elif method == "textDocument/definition":
        position = request["params"]["position"]
        if position != {"line":4, "character":14}:
            send({"jsonrpc":"2.0", "id":request["id"],
                  "error":{"code":-32602, "message":"unexpected position " + str(position)}})
            continue
        target = request["params"]["textDocument"]["uri"].replace("main.py", "lib.py")
        send({"jsonrpc":"2.0", "id":request["id"], "result":[{
            "targetUri":target,
            "targetRange":{"start":{"line":1,"character":0},"end":{"line":1,"character":15}},
            "targetSelectionRange":{"start":{"line":1,"character":4},
                                    "end":{"line":1,"character":10}}
        }]})
    elif method == "textDocument/hover":
        position = request["params"]["position"]
        contents = ({"kind":"markdown", "value":"```python\ndef caller() -> int\n```"}
                    if position == {"line":0, "character":4} else None)
        send({"jsonrpc":"2.0", "id":request["id"], "result":{"contents":contents}})
    elif method == "shutdown":
        send({"jsonrpc":"2.0", "id":request["id"], "result":None})
    elif "id" in request:
        send({"jsonrpc":"2.0", "id":request["id"], "error":{"code":-32601,
                                                               "message":"unsupported"}})
"#;

fn directory(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ta-universal-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos())
    ))
}

fn python_project(label: &str, files: &[(&str, &str)]) -> (PathBuf, Workspace) {
    let root = directory(label);
    fs::create_dir_all(&root).expect("project");
    let python = python();
    let mut workspace = Workspace::new();
    for &(path, source) in files {
        fs::write(root.join(path), source).expect(path);
        workspace.ingest(path, python, source).expect(path);
    }
    (root, workspace)
}

fn python_adapter(script: &str, max_message_bytes: usize) -> LspAdapter {
    let provider = LspProvider::new(INTERPRETER, "python").with_arguments(["-u", "-c", script]);
    LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(2),
        max_message_bytes,
    })
}

#[test]
fn one_lsp_adapter_collects_cross_file_python_evidence_with_utf16_coordinates() {
    let source = "def caller():\n    pass\n\n\nemoji = \"😀\"; helper()\n";
    let (root, mut workspace) = python_project(
        "python",
        &[
            ("lib.py", "# 😀\ndef helper():\n    pass\n"),
            ("main.py", source),
        ],
    );
    let provider = LspProvider::from_json(
        &serde_json::json!({
            "name": "fixture-lsp",
            "program": INTERPRETER,
            "arguments": ["-u", "-c", SERVER],
            "languageId": "python"
        })
        .to_string(),
    )
    .expect("provider data");
    let adapter = LspAdapter::new(provider);
    let evidence = adapter
        .collect(&workspace, &root, "main.py")
        .expect("universal evidence");

    assert_eq!(evidence.source.as_ref(), "main.py");
    assert_eq!(evidence.bindings.len(), 1);
    assert_eq!(evidence.bindings[0].target_file.as_ref(), "lib.py");
    assert_eq!(evidence.bindings[0].target_span, 11..17);
    assert!(evidence
        .fields
        .iter()
        .any(|field| field.key.as_ref() == "signature"
            && field.value.contains("def caller() -> int")));
    let report = evidence.clone().apply(&mut workspace).expect("apply");
    assert_eq!(report.bindings.refused(), []);
    assert_eq!(report.bindings.corroborated().len(), 1);
    assert!(
        report.fields.refused().is_empty(),
        "{:?}",
        report.fields.refused()
    );
    workspace
        .update("lib.py", python(), "# 😀\ndef helper():\n    return 1\n")
        .expect("changed workspace");
    assert!(
        evidence.apply(&mut workspace).is_err(),
        "stale evidence must not apply"
    );
}

#[test]
fn disk_workspace_divergence_is_refused_before_server_startup() {
    let (root, workspace) = python_project(
        "stale-disk",
        &[
            ("lib.py", "def helper():\n    return 1\n"),
            ("main.py", "helper()\n"),
        ],
    );
    fs::write(root.join("lib.py"), "def helper():\n    pass\n").expect("lib");
    let provider = LspProvider::new("program-that-must-not-start", "python");
    let adapter = LspAdapter::new(provider);
    let error = adapter
        .collect(&workspace, &root, "main.py")
        .expect_err("stale disk");
    assert!(error.to_string().contains("disk source"), "{error}");
}

#[test]
fn ambiguous_definition_answers_are_not_multiple_bindings() {
    let (root, mut workspace) = python_project(
        "ambiguous",
        &[
            ("lib.py", "def helper():\n    pass\n"),
            ("main.py", "\n\n\n\nhelper()\n"),
        ],
    );
    let server = SERVER.replace(
        "if position != {\"line\":4, \"character\":14}:",
        "if position != {\"line\":4, \"character\":0}:",
    ).replace(
        "\"result\":[{\n            \"targetUri\":target,",
        "\"result\":[{\n            \"targetUri\":target,\n            \"targetRange\":{\"start\":{\"line\":1,\"character\":0},\"end\":{\"line\":1,\"character\":15}},\n            \"targetSelectionRange\":{\"start\":{\"line\":1,\"character\":4},\"end\":{\"line\":1,\"character\":10}}\n        },{\n            \"targetUri\":target,",
    );
    assert_ne!(server, SERVER);
    let adapter = LspAdapter::new(
        LspProvider::new(INTERPRETER, "python").with_arguments(["-u", "-c", &server]),
    );
    let evidence = adapter
        .collect(&workspace, &root, "main.py")
        .expect("collect");
    assert!(
        evidence.bindings.is_empty(),
        "ambiguous response must be omitted"
    );
    assert_eq!(evidence.omitted, 1);
    let report = evidence.apply(&mut workspace).expect("apply");
    assert!(report.bindings.corroborated().is_empty());
    assert!(report.bindings.refused().is_empty());
}

#[test]
fn server_request_with_client_id_is_not_accepted_as_a_response() {
    let (root, workspace) = python_project("request-id", &[("main.py", "helper()\n")]);
    let server = SERVER.replace(
        "elif method == \"textDocument/definition\":",
        "elif method == \"textDocument/definition\":\n        send({\"jsonrpc\":\"2.0\", \"id\":request[\"id\"], \"method\":\"workspace/configuration\", \"params\":{\"items\":[]}})",
    ).replace(
        "if position != {\"line\":4, \"character\":14}:",
        "if position != {\"line\":0, \"character\":0}:",
    );
    let adapter = python_adapter(&server, 4096);
    let evidence = adapter
        .collect(&workspace, &root, "main.py")
        .expect("valid response");
    assert_eq!(evidence.omitted, 1);
}

#[test]
fn response_limits_fail_closed_instead_of_allocating_an_unbounded_message() {
    let (root, workspace) = python_project("limit", &[("main.py", "helper()\n")]);
    let adapter = python_adapter(
        "import sys; sys.stdout.buffer.write(b'Content-Length: 999999\\r\\n\\r\\n{}'); sys.stdout.buffer.flush(); sys.stdin.read()",
        128,
    );
    let error = adapter
        .collect(&workspace, &root, "main.py")
        .expect_err("oversized response must fail");
    assert!(error.to_string().contains("message"), "{error}");
}

#[test]
#[ignore = "requires rust-analyzer on PATH"]
fn rust_analyzer_resolves_references_into_e3_bindings() {
    use tensor_identity::Family;

    let root = directory("rust-analyzer");
    fs::create_dir_all(root.join("src")).expect("src");
    let project = serde_json::json!({
        "sysroot": null,
        "crates": [{
            "root_module": "src/lib.rs",
            "edition": "2021",
            "deps": [],
            "cfg": [],
            "env": {},
            "is_workspace_member": true
        }]
    });
    fs::write(
        root.join("rust-project.json"),
        serde_json::to_vec(&project).expect("project JSON"),
    )
    .expect("project");
    let source = "pub fn helper() -> u8 {\n    1\n}\n\npub fn caller() -> u8 {\n    helper()\n}\n";
    let file = root.join("src/lib.rs");
    fs::write(&file, source).expect("source");

    let rust = Language::named("rust").expect("roster");
    let binary = std::env::var("TENSOR_RUST_ANALYZER").unwrap_or_else(|_| "rust-analyzer".into());
    let provider = LspProvider::new(binary, "rust")
        .with_capabilities(serde_json::json!({"experimental": {"serverStatusNotification": true}}))
        .with_ready_notification(
            "experimental/serverStatus",
            "/params/quiescent",
            serde_json::Value::Bool(true),
        );
    let adapter = LspAdapter::new(provider);
    let mut workspace = Workspace::new();
    workspace
        .ingest("src/lib.rs", &rust, source)
        .expect("ingest");
    let evidence = adapter
        .collect(&workspace, &root, "src/lib.rs")
        .expect("adapter");
    let bindings = &evidence.bindings;
    assert!(
        !bindings.is_empty(),
        "rust-analyzer resolved no reference; omitted={} fields={:?}",
        evidence.omitted,
        evidence.fields
    );
    assert!(bindings
        .iter()
        .all(|binding| binding.name.as_ref() == "helper"));
    let fields = &evidence.fields;
    assert!(
        !fields.is_empty(),
        "rust-analyzer reported no definition signature"
    );
    let helper_field = fields
        .iter()
        .find(|field| field.name.as_ref() == "helper")
        .expect("helper signature");
    assert_eq!(helper_field.key.as_ref(), "signature");
    assert!(
        helper_field.value.contains("u8"),
        "unexpected helper signature: {:?}",
        helper_field.value
    );
    let helper = workspace.definitions("helper")[0].orbit.id();
    let report = evidence.apply(&mut workspace).expect("evidence");
    assert!(
        !report.bindings.corroborated().is_empty(),
        "no binding corroborated"
    );
    assert!(
        report.bindings.refused().is_empty(),
        "refused: {:?}",
        report.bindings.refused()
    );
    assert!(report
        .bindings
        .corroborated()
        .iter()
        .all(|entry| entry.target() == helper && entry.family() == Some(Family::Invoke)));
    assert!(report
        .bindings
        .corroborated()
        .iter()
        .all(|entry| entry.evidence().grade() == tensor_identity::Grade::E3));
    assert!(!report.fields.accepted().is_empty(), "no field accepted");
    assert!(
        report.fields.refused().is_empty(),
        "refused: {:?}",
        report.fields.refused()
    );
    assert!(report
        .fields
        .accepted()
        .iter()
        .any(|field| field.target() == helper && field.key() == "signature"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires typescript-language-server on PATH"]
fn typescript_uses_the_same_lsp_evidence_engine() {
    let root = directory("ts-lsp");
    fs::create_dir_all(root.join("src")).expect("src");
    let source = "interface Shape {\n    size: number;\n}\n\nexport function area(shape: Shape): number {\n    return shape.size;\n}\n";
    fs::write(root.join("src/lib.ts"), source).expect("source");
    let binary = std::env::var("TENSOR_TYPESCRIPT_LSP")
        .unwrap_or_else(|_| "typescript-language-server".into());
    let adapter = LspAdapter::new(LspProvider::new(binary, "typescript").with_arguments(["--stdio"]));
    let language = Language::named("typescript").expect("roster");
    let mut workspace = Workspace::new();
    workspace.ingest("src/lib.ts", &language, source).expect("ingest");
    let evidence = adapter.collect(&workspace, &root, "src/lib.ts").expect("adapter");
    assert!(!evidence.bindings.is_empty(), "the server resolved no reference");
    assert!(evidence.bindings.iter().all(|binding| binding.name.as_ref() == "Shape"));
    assert!(evidence.fields.iter().any(|field| field.name.as_ref() == "Shape"
        && field.key.as_ref() == "signature" && field.value.contains("Shape")));
    let shape = workspace.definitions("Shape")[0].orbit.id();
    let report = evidence.apply(&mut workspace).expect("evidence");
    assert!(report.bindings.refused().is_empty(), "refused: {:?}", report.bindings.refused());
    assert!(report.bindings.corroborated().iter().all(|entry| entry.target() == shape));
    assert!(report.fields.refused().is_empty(), "refused: {:?}", report.fields.refused());
    assert!(report.fields.accepted().iter().any(|field| field.target() == shape
        && field.key() == "signature"));

    let _ = fs::remove_dir_all(&root);
}
