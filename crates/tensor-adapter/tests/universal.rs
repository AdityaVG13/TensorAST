//! End-to-end evidence collection through a language-neutral LSP fixture.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};
use tensor_adapter::{AdapterLimits, LspAdapter, LspProvider};
use tensor_index::Workspace;
use tensor_syntax::Language;

fn interpreter() -> &'static str {
    #[cfg(windows)]
    {
        static READY: std::sync::Once = std::sync::Once::new();
        READY.call_once(|| {
            let status = std::process::Command::new("python")
                .args(["-c", "import json"])
                .status()
                .expect("start Python fixture interpreter");
            assert!(status.success(), "Python fixture requires json");
        });
        "python"
    }
    #[cfg(not(windows))]
    {
        "python3"
    }
}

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
    let provider = LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", script]);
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
        &tensor_json::json!({
            "name": "fixture-lsp",
            "program": interpreter(),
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
        LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", &server]),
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
    let project = tensor_json::json!({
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
        tensor_json::to_vec(&project),
    )
    .expect("project");
    let source = "pub fn helper() -> u8 {\n    1\n}\n\npub fn caller() -> u8 {\n    helper()\n}\n";
    let file = root.join("src/lib.rs");
    fs::write(&file, source).expect("source");

    let rust = Language::named("rust").expect("roster");
    let binary = std::env::var("TENSOR_RUST_ANALYZER").unwrap_or_else(|_| "rust-analyzer".into());
    let provider = LspProvider::new(binary, "rust")
        .with_capabilities(tensor_json::json!({"experimental": {"serverStatusNotification": true}}))
        .with_ready_notification(
            "experimental/serverStatus",
            "/params/quiescent",
            tensor_json::Value::Bool(true),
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

const SESSION_SERVER: &str = r#"
import json, sys
source = sys.stdin.buffer
output = sys.stdout.buffer
docs = {}
events = []

def send(value):
    body = json.dumps(value, separators=(",", ":")).encode()
    output.write(("Content-Length: %d\r\n\r\n" % len(body)).encode() + body)
    output.flush()

def find_def(name):
    for uri, text in docs.items():
        needle = "def " + name + "("
        for lineno, line in enumerate(text.splitlines()):
            col = line.find(needle)
            if col >= 0:
                start = col + 4
                return uri, lineno, start, start + len(name)
    return None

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
        events.append("initialize")
        send({"jsonrpc":"2.0", "id":request["id"], "result":{
            "capabilities":{"positionEncoding":"utf-16", "textDocumentSync":1,
                            "definitionProvider":True, "hoverProvider":True}}})
    elif method == "textDocument/didOpen":
        td = request["params"]["textDocument"]
        docs[td["uri"]] = td["text"]
        events.append("open:" + td["uri"].rsplit("/", 1)[-1] + ":v" + str(td["version"]))
    elif method == "textDocument/didChange":
        td = request["params"]["textDocument"]
        docs[td["uri"]] = request["params"]["contentChanges"][-1]["text"]
        events.append("change:" + td["uri"].rsplit("/", 1)[-1] + ":v" + str(td["version"]))
    elif method == "textDocument/didClose":
        uri = request["params"]["textDocument"]["uri"]
        docs.pop(uri, None)
        events.append("close:" + uri.rsplit("/", 1)[-1])
    elif method == "textDocument/definition":
        uri = request["params"]["textDocument"]["uri"]
        pos = request["params"]["position"]
        lines = docs.get(uri, "").splitlines()
        line = lines[pos["line"]] if pos["line"] < len(lines) else ""
        word = ""
        for ch in line[pos["character"]:]:
            if ch.isalnum() or ch == "_":
                word += ch
            else:
                break
        hit = find_def(word)
        if hit:
            t_uri, t_line, t_start, t_end = hit
            send({"jsonrpc":"2.0", "id":request["id"], "result":[{
                "targetUri": t_uri,
                "targetRange": {"start":{"line":t_line,"character":0},"end":{"line":t_line,"character":t_end}},
                "targetSelectionRange": {"start":{"line":t_line,"character":t_start},"end":{"line":t_line,"character":t_end}}
            }]})
        else:
            send({"jsonrpc":"2.0", "id":request["id"], "result":[]})
    elif method == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":request["id"], "result":{"contents":"|".join(events)}})
    elif method == "shutdown":
        send({"jsonrpc":"2.0", "id":request["id"], "result":None})
    elif method == "exit":
        raise SystemExit(0)
    elif "id" in request:
        send({"jsonrpc":"2.0", "id":request["id"], "error":{"code":-32601,"message":"unsupported"}})
"#;

#[test]
fn reusable_session_sends_did_change_without_restarting_or_rereading_disk() {
    let (root, mut workspace) = python_project(
        "session-reuse",
        &[
            ("lib.py", "def helper():\n    return 1\n"),
            ("main.py", "def caller():\n    return helper()\n"),
        ],
    );
    let adapter = python_adapter(SESSION_SERVER, 65536);
    let mut session = adapter.session(&root).expect("start session");

    let first = session.ingest(&mut workspace, "main.py").expect("first ingest");
    assert_eq!(first.bindings.corroborated().len(), 1);
    assert_eq!(session.open_document_count(), 2);
    assert_eq!(session.document_version("lib.py"), Some(1));
    assert_eq!(session.document_version("main.py"), Some(1));

    // Edit both files in memory only; disk files are intentionally left stale.
    workspace
        .update("lib.py", python(), "# moved down\n\ndef helper():\n    return 2\n")
        .expect("update lib");
    workspace
        .update("main.py", python(), "def caller():\n    x = 1\n    return helper()\n")
        .expect("update main");

    let second = session.collect(&workspace, "main.py").expect("second collect");
    assert_eq!(second.bindings.len(), 1);
    assert_eq!(second.bindings[0].target_file.as_ref(), "lib.py");
    assert_eq!(second.bindings[0].target_span, 18..24);
    assert_eq!(session.document_version("lib.py"), Some(2));
    assert_eq!(session.document_version("main.py"), Some(2));
    let log = second.fields[0].value.as_ref();
    assert_eq!(log.matches("initialize").count(), 1, "server restarted: {log}");
    assert!(log.contains("change:lib.py:v2"), "missing lib didChange: {log}");
    assert!(log.contains("change:main.py:v2"), "missing main didChange: {log}");

    // Unchanged workspace sends no extra didChange.
    let third = session.collect(&workspace, "main.py").expect("third collect");
    assert_eq!(session.document_version("lib.py"), Some(2));
    assert_eq!(session.document_version("main.py"), Some(2));
    assert_eq!(third.fields[0].value.matches("change:").count(), 2);

    // Removing a file sends didClose; re-adding it restarts version at 1.
    workspace.remove("lib.py").expect("remove lib");
    session.sync(&workspace).expect("sync after remove");
    assert_eq!(session.open_document_count(), 1);
    assert_eq!(session.document_version("lib.py"), None);

    workspace
        .ingest("lib.py", python(), "def helper():\n    return 3\n")
        .expect("re-add lib");
    let readded = session.collect(&workspace, "main.py").expect("re-added target");
    assert_eq!(readded.bindings.len(), 1);
    assert_eq!(readded.bindings[0].target_file.as_ref(), "lib.py");
    assert_eq!(session.document_version("lib.py"), Some(1));

    // Definitions also resolve into unsaved in-memory buffers that do not exist on disk.
    workspace.remove("lib.py").expect("remove lib again");
    workspace
        .ingest("unsaved/lib2.py", python(), "def helper():\n    return 4\n")
        .expect("ingest unsaved");
    let fourth = session.collect(&workspace, "main.py").expect("unsaved target");
    assert_eq!(fourth.bindings.len(), 1);
    assert_eq!(fourth.bindings[0].target_file.as_ref(), "unsaved/lib2.py");
    assert_eq!(session.document_version("unsaved/lib2.py"), Some(1));

    session.shutdown().expect("clean shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_rejects_path_traversal_without_poisoning_and_poisons_on_protocol_error() {
    let (root, workspace) = python_project(
        "session-guards",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let adapter = python_adapter(SESSION_SERVER, 65536);
    let mut session = adapter.session(&root).expect("start session");
    session.sync(&workspace).expect("initial sync");

    let mut bad = Workspace::new();
    bad.ingest("../escape.py", python(), "def bad():\n    pass\n")
        .expect("ingest bad path");
    let err = session.sync(&bad).expect_err("must reject traversal");
    assert!(err.to_string().contains("traversal"), "{err}");

    // Session stays healthy after caller-side path validation error.
    assert!(!session.is_poisoned());
    let ok_batch = session.collect(&workspace, "main.py").expect("still healthy");
    assert_eq!(ok_batch.fields.len(), 1);

    // A protocol/stream failure poisons the session so later calls fail closed.
    let crash_adapter = python_adapter(
        r"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
 b = json.dumps(v).encode()
 out.write(('Content-Length: %d\r\n\r\n' % len(b)).encode() + b); out.flush()
while True:
 l = 0
 while True:
  line = src.readline()
  if not line: raise SystemExit(0)
  if line in (b'\r\n', b'\n'): break
  if line.lower().startswith(b'content-length:'): l = int(line.split(b':',1)[1])
 req = json.loads(src.read(l))
 if req.get('method') == 'initialize':
  send({'jsonrpc':'2.0','id':req['id'],'result':{'capabilities':{'textDocumentSync':1}}})
 elif req.get('method') == 'textDocument/hover':
  raise SystemExit(1)
",
        4096,
    );
    let mut crashed = crash_adapter.session(&root).expect("spawn crash server");
    assert!(!crashed.is_poisoned());
    let first_err = crashed.collect(&workspace, "main.py").expect_err("stream closed");
    assert!(first_err.to_string().contains("closed"), "{first_err}");
    assert!(crashed.is_poisoned());
    let second_err = crashed.collect(&workspace, "main.py").expect_err("poisoned");
    assert!(second_err.to_string().contains("poisoned"), "{second_err}");
    let shut_err = crashed.shutdown().expect_err("poisoned shutdown");
    assert!(shut_err.to_string().contains("poisoned"), "{shut_err}");

    session.shutdown().expect("shutdown healthy session");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_rejects_unsupported_text_document_sync_and_timeout_overflow() {
    let (root, _) = python_project("sync-cap", &[("main.py", "def caller():\n    pass\n")]);
    for caps in [
        "{}",
        "{\"textDocumentSync\": 0}",
        "{\"textDocumentSync\": {\"change\": 1}}",
        "{\"textDocumentSync\": {\"openClose\": false, \"change\": 1}}",
        "{\"textDocumentSync\": {\"openClose\": true, \"change\": 0}}",
    ] {
        let minimal = format!(
            r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
caps = json.loads({caps:?})
def send(v):
    b = json.dumps(v).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = 0
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    if req.get("method") == "initialize":
        send({{"jsonrpc":"2.0", "id":req["id"], "result":{{"capabilities":caps}}}})
"#
        );
        let err = python_adapter(&minimal, 65536)
            .session(&root)
            .expect_err("must reject unsupported textDocumentSync");
        assert!(err.to_string().contains("textDocumentSync"), "{err}");
    }

    // Numeric 1/2 and explicit {"openClose": true, "change": 1|2} must be accepted.
    for caps in [
        "{\"textDocumentSync\": 1}",
        "{\"textDocumentSync\": 2}",
        "{\"textDocumentSync\": {\"openClose\": true, \"change\": 1}}",
        "{\"textDocumentSync\": {\"openClose\": true, \"change\": 2}}",
    ] {
        let minimal = format!(
            r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
caps = json.loads({caps:?})
def send(v):
    b = json.dumps(v).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = 0
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        send({{"jsonrpc":"2.0", "id":req["id"], "result":{{"capabilities":caps}}}})
    elif m == "shutdown":
        send({{"jsonrpc":"2.0", "id":req["id"], "result":None}})
    elif m == "exit":
        raise SystemExit(0)
"#
        );
        let session = python_adapter(&minimal, 65536)
            .session(&root)
            .expect("full sync capability must be accepted");
        session.shutdown().expect("shutdown");
    }

    // Timeout overflow must return an error rather than panicking.
    let overflow_adapter = LspAdapter::new(
        LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", SESSION_SERVER]),
    )
    .with_limits(AdapterLimits {
        timeout: Duration::MAX,
        max_message_bytes: 65536,
    });
    let overflow_err = overflow_adapter
        .session(&root)
        .expect_err("Duration::MAX must fail cleanly");
    assert!(overflow_err.to_string().contains("overflow"), "{overflow_err}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_rejects_non_normalized_paths_dirs_regular_parent_and_zero_candidate_escape() {
    let (root, mut workspace) = python_project(
        "path-edges",
        &[("main.py", "def caller():\n    pass\n")],
    );
    fs::create_dir_all(root.join("src")).expect("src dir");
    let adapter = python_adapter(SESSION_SERVER, 65536);
    let mut session = adapter.session(&root).expect("start session");
    session.sync(&workspace).expect("initial sync");

    // Non-normalized paths, existing directory, and regular-file parent must all fail without poisoning.
    for bad_path in [
        "a//b.py",
        "a/./b.py",
        "a/b.py/",
        r"a\b.py",
        "src",
        "main.py/child.py",
    ] {
        let mut bad = Workspace::new();
        bad.ingest(bad_path, python(), "def x():\n    pass\n")
            .expect("ingest");
        let err = session
            .sync(&bad)
            .expect_err(&format!("must reject {bad_path}"));
        assert!(!session.is_poisoned(), "validation error poisoned session: {err}");
    }

    // Zero-candidate file still validates path traversal and still syncs edits.
    let mut bad_empty = Workspace::new();
    bad_empty
        .ingest("../escape.py", python(), "# comment only\n")
        .expect("ingest empty escape");
    let err = session
        .collect(&bad_empty, "../escape.py")
        .expect_err("zero-candidate escape must be rejected");
    assert!(err.to_string().contains("traversal"), "{err}");
    assert!(!session.is_poisoned());

    workspace
        .update("main.py", python(), "# now empty of symbols\n")
        .expect("update main to comment-only");
    let empty_batch = session
        .collect(&workspace, "main.py")
        .expect("sync comment-only edit");
    assert!(empty_batch.bindings.is_empty());
    assert!(empty_batch.fields.is_empty());
    assert_eq!(session.document_version("main.py"), Some(2));

    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn session_rejects_symlinks_dangling_escapes_eacces_self_and_duplicate_uris() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let (root, mut workspace) = python_project(
        "symlink-edges",
        &[("lib.py", "def helper():\n    return 1\n")],
    );
    let outside = directory("symlink-outside");
    fs::create_dir_all(&outside).expect("outside dir");
    fs::write(outside.join("secret.py"), "def secret():\n    pass\n").expect("secret");

    // 1. Dangling leaf symlink and intermediate dangling directory symlink.
    symlink(outside.join("missing.py"), root.join("dangling.py")).expect("dangling leaf");
    symlink(outside.join("missing_dir"), root.join("dangling_dir")).expect("dangling dir");
    // 2. Symlink escapes (existing file and nonexistent tail under escaped dir).
    symlink(outside.join("secret.py"), root.join("escape.py")).expect("escape file");
    symlink(&outside, root.join("escape_dir")).expect("escape dir");
    // 3. Self-symlink pointing to project root (`.`).
    symlink(".", root.join("self_root")).expect("self symlink");
    // 4. Internal symlink aliasing `lib.py` (duplicate canonical URI).
    symlink(root.join("lib.py"), root.join("alias.py")).expect("alias symlink");
    // 5. EACCES directory containing a symlink escape.
    let locked = root.join("locked");
    fs::create_dir_all(&locked).expect("locked dir");
    symlink(outside.join("secret.py"), locked.join("escape.py")).expect("locked escape");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("chmod 000");

    let adapter = python_adapter(SESSION_SERVER, 65536);
    let mut session = adapter.session(&root).expect("start session");

    for bad_path in [
        "dangling.py",
        "dangling_dir/new.py",
        "escape.py",
        "escape_dir/new.py",
        "self_root",
        "locked/escape.py",
    ] {
        let mut bad = Workspace::new();
        bad.ingest(bad_path, python(), "def x():\n    pass\n")
            .expect("ingest");
        let err = session
            .sync(&bad)
            .expect_err(&format!("must reject {bad_path}"));
        assert!(!session.is_poisoned(), "rejected {bad_path} with {err}");
    }

    // Duplicate canonical URI (`lib.py` + `alias.py` -> same file) skips the alias without blocking healthy files.
    workspace
        .ingest("alias.py", python(), "def helper():\n    return 1\n")
        .expect("ingest alias");
    session
        .sync(&workspace)
        .expect("sync must skip duplicate alias without failing healthy files");
    assert!(!session.is_poisoned());
    assert_eq!(session.open_document_count(), 1);
    assert_eq!(session.document_version("lib.py"), Some(1));
    assert_eq!(session.document_version("alias.py"), None);
    let lib_batch = session
        .collect(&workspace, "lib.py")
        .expect("healthy target remains collectable");
    assert_eq!(lib_batch.fields.len(), 1);
    let dup_err = session
        .collect(&workspace, "alias.py")
        .expect_err("collecting duplicate alias must fail cleanly");
    assert!(
        dup_err.to_string().contains("duplicate canonical URI"),
        "{dup_err}"
    );
    assert!(!session.is_poisoned());

    // Restore permissions before cleanup.
    let _ = fs::set_permissions(&locked, fs::Permissions::from_mode(0o755));
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&outside);
}

#[test]
fn session_scopes_polyglot_workspace_languages_and_checks_outbound_limit_upfront() {
    let rust = Language::named("rust").expect("rust");
    let (root, mut workspace) = python_project(
        "polyglot-limit",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let rust_source = "pub fn helper() -> u8 { 1 }\n";
    fs::write(root.join("lib.rs"), rust_source).expect("lib.rs");
    workspace
        .ingest("lib.rs", &rust, rust_source)
        .expect("ingest rust");

    let provider = LspProvider::from_json(
        &tensor_json::json!({
            "program": interpreter(),
            "arguments": ["-u", "-c", SESSION_SERVER],
            "languageId": "python",
            "workspaceLanguages": ["python"]
        })
        .to_string(),
    )
    .expect("provider");
    let max_message_bytes = 1024 + root.as_os_str().len() * 4;
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(2),
        max_message_bytes,
    });
    let mut session = adapter.session(&root).expect("start session");

    let batch = session.collect(&workspace, "main.py").expect("collect python");
    assert_eq!(session.open_document_count(), 1);
    assert_eq!(session.document_version("main.py"), Some(1));
    assert_eq!(session.document_version("lib.rs"), None);
    let log = batch.fields[0].value.as_ref();
    assert!(!log.contains("lib.rs"), "rust file should not be opened: {log}");

    // Collecting an excluded language fails closed without poisoning.
    let excluded = session
        .collect(&workspace, "lib.rs")
        .expect_err("excluded language must fail");
    assert!(excluded.to_string().contains("workspaceLanguages"), "{excluded}");
    assert!(!session.is_poisoned());

    // Outbound max_message_bytes skips only huge.py so small.py and main.py remain usable.
    workspace
        .ingest("small.py", python(), "def small():\n    pass\n")
        .expect("small");
    let huge = format!(
        "def huge():\n    return \"{}\"\n",
        "x".repeat(max_message_bytes + 256)
    );
    workspace.ingest("huge.py", python(), &huge).expect("huge");
    session
        .sync(&workspace)
        .expect("sync must skip oversized file without blocking healthy files");
    assert!(!session.is_poisoned());
    assert_eq!(session.open_document_count(), 2);
    assert_eq!(session.document_version("small.py"), Some(1));
    assert_eq!(session.document_version("huge.py"), None);
    let small_batch = session
        .collect(&workspace, "small.py")
        .expect("healthy small.py remains collectable");
    assert_eq!(small_batch.fields.len(), 1);
    let limit_err = session
        .collect(&workspace, "huge.py")
        .expect_err("collecting oversized huge.py must fail cleanly");
    assert!(limit_err.to_string().contains("limit"), "{limit_err}");
    assert!(!session.is_poisoned(), "oversized file error must not poison session");

    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_handles_ready_notification_chatty_traffic_server_requests_and_graceful_exit() {
    let (root, mut workspace) = python_project(
        "chatty-graceful",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let sentinel = root.join("clean_exit.txt");
    let server = format!(
        r#"import json, sys, time
src, out = sys.stdin.buffer, sys.stdout.buffer
sentinel = {sentinel:?}
asked_config = False
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b)
    out.flush()
def recv():
    l = None
    while True:
        line = src.readline()
        if not line: return None
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    return json.loads(src.read(l))

while True:
    req = recv()
    if req is None:
        raise SystemExit(0)
    method = req.get("method")
    if method == "initialize":
        send({{"jsonrpc":"2.0", "id":req["id"], "result":{{"capabilities":{{"textDocumentSync":1, "hoverProvider":True}}}}}})
    elif method == "textDocument/didOpen":
        # Flood >100 chatty notifications (exceeding sync_channel capacity 64)
        # AND issue a server-to-client request on the first open.
        for i in range(120):
            send({{"jsonrpc":"2.0", "method":"textDocument/publishDiagnostics", "params":{{"uri":"file:///x", "diagnostics":[]}}}})
        if not asked_config:
            asked_config = True
            send({{"jsonrpc":"2.0", "id":999, "method":"workspace/configuration", "params":{{"items":[{{"section":"a"}}]}}}})
            while True:
                reply = recv()
                assert reply is not None
                if reply.get("id") == 999:
                    assert reply.get("result") == [None], reply
                    break
            send({{"jsonrpc":"2.0", "method":"custom/ready", "params":{{"ready":True}}}})
    elif method == "textDocument/hover":
        send({{"jsonrpc":"2.0", "id":req["id"], "result":{{"contents":"ok"}}}})
    elif method == "shutdown":
        if "params" in req:
            send({{"jsonrpc":"2.0", "id":req["id"], "error":{{"code":-32602, "message":"params forbidden"}}}})
            continue
        send({{"jsonrpc":"2.0", "id":req["id"], "result":None}})
    elif method == "exit":
        assert "params" not in req, req
        time.sleep(0.05)
        with open(sentinel, "w") as f:
            f.write("graceful")
        raise SystemExit(0)
"#,
        sentinel = sentinel.to_str().expect("utf8 path")
    );

    let provider = LspProvider::new(interpreter(), "python")
        .with_arguments(["-u", "-c", &server])
        .with_ready_notification("custom/ready", "/params/ready", tensor_json::Value::Bool(true));
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(5),
        max_message_bytes: 65536,
    });
    let mut session = adapter.session(&root).expect("start session");
    for idx in 0..4 {
        workspace
            .ingest(
                &format!("extra_{idx}.py"),
                python(),
                &format!("def f_{idx}():\n    pass\n"),
            )
            .expect("ingest extra");
    }
    let batch = session
        .collect(&workspace, "main.py")
        .expect("chatty sync and readyNotification must succeed without deadlock");
    assert_eq!(batch.fields.len(), 1);
    assert_eq!(batch.fields[0].value.as_ref(), "ok");

    session.shutdown().expect("graceful shutdown without params: null");
    assert_eq!(
        fs::read_to_string(&sentinel).expect("server must write sentinel before SIGKILL"),
        "graceful"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_resolves_excluded_language_target_and_ignores_deep_outside_uri_without_disk_fallback() {
    let rust = Language::named("rust").expect("rust");
    let (root, mut workspace) = python_project(
        "excluded-uri-map",
        &[("main.py", "def caller():\n    helper()\n    ghost()\n")],
    );
    let rust_source = "pub fn helper() -> u8 {\n    1\n}\n";
    fs::write(root.join("lib.rs"), rust_source).expect("lib.rs");
    workspace
        .ingest("lib.rs", &rust, rust_source)
        .expect("ingest rust");

    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    method = req.get("method")
    if method == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "definitionProvider":True}}})
    elif method == "textDocument/definition":
        line = req["params"]["position"]["line"]
        if line == 1:
            target = req["params"]["textDocument"]["uri"].replace("main.py", "lib.rs")
            send({"jsonrpc":"2.0", "id":req["id"], "result":[{
                "targetUri": target,
                "targetRange": {"start":{"line":0,"character":0},"end":{"line":0,"character":15}},
                "targetSelectionRange": {"start":{"line":0,"character":7},"end":{"line":0,"character":13}}
            }]})
        else:
            deep = "file:///nonexistent_outside_root" + ("/a" * 100)
            send({"jsonrpc":"2.0", "id":req["id"], "result":[{
                "uri": deep,
                "range": {"start":{"line":0,"character":0},"end":{"line":0,"character":5}}
            }]})
    elif method == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif method == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif method == "exit":
        raise SystemExit(0)
"#;

    let provider = LspProvider::new(interpreter(), "python")
        .with_arguments(["-u", "-c", server])
        .with_workspace_languages(["python"]);
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(2),
        max_message_bytes: 65536,
    });
    let mut session = adapter.session(&root).expect("start session");
    let batch = session
        .collect(&workspace, "main.py")
        .expect("collect with excluded target");
    assert_eq!(session.open_document_count(), 1);
    assert_eq!(batch.bindings.len(), 1);
    assert_eq!(batch.bindings[0].target_file.as_ref(), "lib.rs");
    assert_eq!(batch.bindings[0].name.as_ref(), "helper");
    // ghost() definition (deep nonexistent outside URI) and caller() hover (null) are omitted.
    assert_eq!(batch.omitted, 2);

    // Editing the excluded file in memory makes it diverge from disk; its proposal must be omitted.
    workspace
        .update("lib.rs", &rust, "pub fn helper() -> u16 {\n    2\n}\n")
        .expect("update excluded rust file in memory");
    let stale_batch = session
        .collect(&workspace, "main.py")
        .expect("collect with stale excluded target");
    assert_eq!(stale_batch.bindings.len(), 0);
    assert_eq!(stale_batch.omitted, 3);

    // An oversized excluded file on disk (length mismatch) must be rejected cleanly without unbounded read.
    fs::write(root.join("lib.rs"), "x".repeat(256 * 1024)).expect("oversized disk lib.rs");
    let oversized_batch = session
        .collect(&workspace, "main.py")
        .expect("collect with oversized excluded disk file");
    assert_eq!(oversized_batch.bindings.len(), 0);
    assert_eq!(oversized_batch.omitted, 3);

    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_rejects_header_flood_plus_content_length_and_ignores_null_id_notifications() {
    let (root, workspace) = python_project(
        "hardening-framing",
        &[("main.py", "def caller():\n    pass\n")],
    );

    // 1. Infinite header flood must fail fast on header limit, not hang until timeout.
    let flood_script = r#"import sys
out = sys.stdout.buffer
for _ in range(10000):
    try:
        out.write(b"X-Pad: 1\r\n")
        out.flush()
    except BrokenPipeError:
        break
"#;
    let flood_err = python_adapter(flood_script, 65536)
        .session(&root)
        .expect_err("header flood must fail fast");
    assert!(flood_err.to_string().contains("header"), "{flood_err}");

    // 2. Leading `+` on Content-Length must be rejected.
    let plus_script = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
l = 0
while True:
    line = src.readline()
    if not line or line in (b"\r\n", b"\n"): break
    if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
req = json.loads(src.read(l))
b = json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"capabilities":{"textDocumentSync":1}}}).encode()
out.write(("Content-Length: +%d\r\n\r\n" % len(b)).encode() + b); out.flush()
"#;
    let plus_err = python_adapter(plus_script, 65536)
        .session(&root)
        .expect_err("leading plus Content-Length must be rejected");
    assert!(plus_err.to_string().contains("Content-Length"), "{plus_err}");

    // 3. Notification with `"id": null` must NOT trigger an unsolicited `-32601` error reply.
    let reply_log = root.join("null_id_replies.txt");
    let null_id_script = format!(
        r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
log = open({log:?}, "w")
def recv():
    l = None
    while True:
        line = src.readline()
        if not line: return None
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    return json.loads(src.read(l))
def send(v):
    b = json.dumps(v).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    r = recv()
    if not r: break
    if "method" not in r:
        log.write(json.dumps(r) + "\n"); log.flush()
        continue
    m = r.get("method")
    if m == "initialize":
        send({{"jsonrpc":"2.0","id":None,"method":"window/logMessage","params":{{"type":3,"message":"hi"}}}})
        send({{"jsonrpc":"2.0","id":r["id"],"result":{{"capabilities":{{"textDocumentSync":1}}}}}})
    elif m == "shutdown":
        send({{"jsonrpc":"2.0","id":r["id"],"result":None}})
    elif m == "exit":
        break
"#,
        log = reply_log.to_str().expect("utf8 path")
    );
    let mut session = python_adapter(&null_id_script, 65536)
        .session(&root)
        .expect("session");
    session.sync(&workspace).expect("sync");
    session.shutdown().expect("shutdown");
    assert_eq!(
        fs::read_to_string(&reply_log).expect("read log").trim(),
        "",
        "null-id notification must not trigger client reply"
    );

    let _ = fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[test]
fn session_kills_stalled_child_immediately_on_read_timeout() {
    let (root, workspace) = python_project(
        "read-timeout-kill",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let pid_file = root.join("stalled.pid");
    let script = format!(
        r#"import json, os, sys, time
open({pf:?}, "w").write(str(os.getpid()))
src, out = sys.stdin.buffer, sys.stdout.buffer
def recv():
    l = None
    while True:
        line = src.readline()
        if not line: return None
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    return json.loads(src.read(l))
def send(v):
    b = json.dumps(v).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    r = recv()
    if not r: break
    m = r.get("method")
    if m == "initialize":
        send({{"jsonrpc":"2.0","id":r["id"],"result":{{"capabilities":{{"textDocumentSync":1,"hoverProvider":True}}}}}})
    elif m == "textDocument/hover":
        time.sleep(30)
"#,
        pf = pid_file.to_str().expect("utf8 path")
    );
    let provider = LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", &script]);
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(1),
        max_message_bytes: 65536,
    });
    let mut session = adapter.session(&root).expect("start session");
    let err = session
        .collect(&workspace, "main.py")
        .expect_err("stalled hover must time out");
    assert!(err.to_string().contains("timed out"), "{err}");
    assert!(session.is_poisoned());
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid");
    // Child must already be killed and reaped while `session` is still held in scope.
    assert!(
        !std::path::Path::new(&format!("/proc/{pid}")).exists(),
        "stalled child pid {pid} still alive after read timeout"
    );
    drop(session);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_times_out_stalled_outbound_write_and_poisons_session() {
    let (root, mut workspace) = python_project(
        "write-timeout",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let server = r#"import json, sys, time
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
l = None
while True:
    line = src.readline()
    if not line: raise SystemExit(0)
    if line in (b"\r\n", b"\n"): break
    if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
req = json.loads(src.read(l))
if req.get("method") == "initialize":
    send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1}}})
# Stop reading stdin while keeping the pipe open so large writes block.
time.sleep(30)
"#;
    let provider = LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", server]);
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(1),
        max_message_bytes: 2 * 1024 * 1024,
    });
    let mut session = adapter.session(&root).expect("start session");
    // 512 KiB source exceeds OS stdin pipe buffer (~16-64 KiB Unix, ~4 KiB Windows).
    let big = format!("def big():\n    return \"{}\"\n", "a".repeat(512 * 1024));
    workspace.ingest("big.py", python(), &big).expect("big");

    let err = session
        .sync(&workspace)
        .expect_err("stalled outbound write must time out");
    assert!(err.to_string().contains("timed out"), "{err}");
    assert!(session.is_poisoned());
    let second = session
        .sync(&workspace)
        .expect_err("poisoned session must fail closed");
    assert!(second.to_string().contains("poisoned"), "{second}");

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn session_revalidates_retargeted_symlink_before_sending_edit() {
    use std::os::unix::fs::symlink;

    let root = directory("retarget-symlink");
    fs::create_dir_all(&root).expect("root");
    fs::write(root.join("target_a.py"), "def alpha():\n    return 1\n").expect("a");
    fs::write(root.join("target_b.py"), "def beta():\n    return 2\n").expect("b");
    symlink(root.join("target_a.py"), root.join("active.py")).expect("symlink a");

    let mut workspace = Workspace::new();
    workspace
        .ingest("active.py", python(), "def alpha():\n    return 1\n")
        .expect("ingest active");

    let adapter = python_adapter(SESSION_SERVER, 65536);
    let mut session = adapter.session(&root).expect("start session");
    let first = session.collect(&workspace, "active.py").expect("first collect");
    assert_eq!(session.document_version("active.py"), Some(1));
    assert!(first.fields[0].value.contains("open:target_a.py:v1"));

    // Retarget symlink active.py -> target_b.py and edit active.py in memory.
    fs::remove_file(root.join("active.py")).expect("unlink active");
    symlink(root.join("target_b.py"), root.join("active.py")).expect("symlink b");
    workspace
        .update("active.py", python(), "def beta():\n    return 99\n")
        .expect("update active");

    let second = session
        .collect(&workspace, "active.py")
        .expect("retarget must close target_a and open target_b");
    let log = second.fields[0].value.as_ref();
    assert!(log.contains("close:target_a.py"), "missing close for A: {log}");
    assert!(log.contains("open:target_b.py:v1"), "missing open for B: {log}");
    assert!(
        !log.contains("change:target_a.py"),
        "must not send didChange to stale target_a URI: {log}"
    );
    assert_eq!(session.document_version("active.py"), Some(1));

    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_ignores_server_request_matching_ready_notification() {
    let (root, workspace) = python_project(
        "ready-request-ignored",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let server = r#"import json, sys, time
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    method = req.get("method")
    if method == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1}}})
    elif method == "textDocument/didOpen":
        # Send a server REQUEST (with an "id"), not a notification.
        send({"jsonrpc":"2.0", "id":77, "method":"custom/ready", "params":{"ready":True}})
        time.sleep(5)
"#;
    let provider = LspProvider::new(interpreter(), "python")
        .with_arguments(["-u", "-c", server])
        .with_ready_notification("custom/ready", "/params/ready", tensor_json::Value::Bool(true));
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(1),
        max_message_bytes: 65536,
    });
    let mut session = adapter.session(&root).expect("start session");
    let err = session
        .sync(&workspace)
        .expect_err("server request with id must not satisfy readyNotification");
    assert!(err.to_string().contains("timed out"), "{err}");
    assert!(session.is_poisoned());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_observes_ready_notification_emitted_before_initialize_response() {
    let (root, workspace) = python_project(
        "early-ready",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    method = req.get("method")
    if method == "initialize":
        send({"jsonrpc":"2.0", "method":"custom/ready", "params":{"ready":True}})
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "hoverProvider":True}}})
    elif method == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":"early-ok"}})
    elif method == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif method == "exit":
        raise SystemExit(0)
"#;
    let provider = LspProvider::new(interpreter(), "python")
        .with_arguments(["-u", "-c", server])
        .with_ready_notification("custom/ready", "/params/ready", tensor_json::Value::Bool(true));
    let adapter = LspAdapter::new(provider).with_limits(AdapterLimits {
        timeout: Duration::from_secs(2),
        max_message_bytes: 65536,
    });
    let mut session = adapter.session(&root).expect("start session");
    let batch = session
        .collect(&workspace, "main.py")
        .expect("early readyNotification must not time out");
    assert_eq!(batch.fields.len(), 1);
    assert_eq!(batch.fields[0].value.as_ref(), "early-ok");

    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_sends_ranged_full_document_did_change_for_incremental_sync_servers() {
    let (root, mut workspace) = python_project(
        "inc-sync",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
ranges = []
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{
            "textDocumentSync":{"openClose":True, "change":2}, "hoverProvider":True}}})
    elif m == "textDocument/didChange":
        chg = req["params"]["contentChanges"][0]
        assert "range" in chg, chg
        ranges.append(chg["range"])
    elif m == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":json.dumps(ranges)}})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let mut session = python_adapter(server, 65536)
        .session(&root)
        .expect("incremental sync session");
    session.sync(&workspace).expect("initial sync");
    workspace
        .update("main.py", python(), "def caller():\n    return 42\n")
        .expect("edit");
    let batch = session.collect(&workspace, "main.py").expect("collect");
    assert_eq!(session.document_version("main.py"), Some(2));
    // Initial source "def caller():\n    pass\n" ends at line 2, char 0.
    let parsed: tensor_json::Value =
        tensor_json::from_str(&batch.fields[0].value).expect("valid JSON range log");
    assert_eq!(
        parsed,
        tensor_json::json!([{"start": {"line": 0, "character": 0}, "end": {"line": 2, "character": 0}}])
    );
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_omits_excluded_target_after_disk_and_workspace_swap() {
    let rust = Language::named("rust").expect("rust");
    let (root, mut workspace) = python_project(
        "excluded-swap",
        &[("main.py", "def caller():\n    helper()\n")],
    );
    let lib_a = "pub fn helper() -> u8 {\n    1\n}\n";
    let lib_b = "// shifted\npub fn helper() -> u8 {\n    2\n}\n";
    fs::write(root.join("lib_a.rs"), lib_a).expect("lib_a");
    fs::write(root.join("lib_b.rs"), lib_b).expect("lib_b");
    workspace.ingest("lib_a.rs", &rust, lib_a).expect("ingest a");
    workspace.ingest("lib_b.rs", &rust, lib_b).expect("ingest b");

    // Server caches lib_a.rs at startup (line 0) and always answers with that cached line.
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "definitionProvider":True}}})
    elif m == "textDocument/definition":
        target = req["params"]["textDocument"]["uri"].replace("main.py", "lib_a.rs")
        send({"jsonrpc":"2.0", "id":req["id"], "result":[{
            "targetUri": target,
            "targetRange": {"start":{"line":0,"character":0},"end":{"line":0,"character":15}},
            "targetSelectionRange": {"start":{"line":0,"character":7},"end":{"line":0,"character":13}}
        }]})
    elif m == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let provider = LspProvider::new(interpreter(), "python")
        .with_arguments(["-u", "-c", server])
        .with_workspace_languages(["python"]);
    let mut session = LspAdapter::new(provider).session(&root).expect("session");
    let first = session.collect(&workspace, "main.py").expect("first collect");
    assert_eq!(first.bindings.len(), 1);
    assert_eq!(first.bindings[0].target_file.as_ref(), "lib_a.rs");

    // Swap lib_a.rs and lib_b.rs BOTH on disk AND in Workspace (same name `helper`, different file content!).
    let lib_a_swapped = "pub fn helper() -> u8 {\n    2\n}\n";
    fs::write(root.join("lib_a.rs"), lib_a_swapped).expect("write swapped a");
    workspace
        .update("lib_a.rs", &rust, lib_a_swapped)
        .expect("update a");
    let second = session.collect(&workspace, "main.py").expect("second collect");
    assert_eq!(
        second.bindings.len(),
        0,
        "excluded target modified after session baseline must be omitted"
    );
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_omits_rpc_error_on_definition_and_hover_without_poisoning() {
    let (root, workspace) = python_project(
        "rpc-error-nonpoison",
        &[
            ("lib.py", "def helper():\n    return 1\n"),
            ("main.py", "def caller():\n    return helper()\n"),
        ],
    );
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
calls = 0
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "definitionProvider":True, "hoverProvider":True}}})
    elif m == "textDocument/definition":
        calls += 1
        if calls == 1:
            send({"jsonrpc":"2.0", "id":req["id"], "error":{"code":-32801, "message":"content modified"}})
        else:
            target = req["params"]["textDocument"]["uri"].replace("main.py", "lib.py")
            send({"jsonrpc":"2.0", "id":req["id"], "result":[{"uri":target, "range":{"start":{"line":0,"character":4},"end":{"line":0,"character":10}}}]})
    elif m == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":"sig"}})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let mut session = python_adapter(server, 65536).session(&root).expect("session");
    let first = session.collect(&workspace, "main.py").expect("first collect");
    assert_eq!(first.bindings.len(), 0);
    assert!(first.omitted >= 1);
    assert!(!session.is_poisoned(), "RPC error must not poison session");

    let second = session.collect(&workspace, "main.py").expect("second collect");
    assert_eq!(second.bindings.len(), 1);
    assert_eq!(second.bindings[0].target_file.as_ref(), "lib.py");
    assert!(!session.is_poisoned());

    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn session_and_oneshot_drain_inbound_requests_during_large_writes() {
    let (root, mut workspace) = python_project(
        "write-drain-burst",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let big = format!("def big():\n    return \"{}\"\n", "a".repeat(200 * 1024));
    fs::write(root.join("big.py"), &big).expect("big.py");
    workspace.ingest("big.py", python(), &big).expect("ingest big");

    // 1. LspSession with 200 KB second file + 600 burst server requests before reading stdin.
    let session_server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
def recv():
    l = None
    while True:
        line = src.readline()
        if not line: return None
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    return json.loads(src.read(l))
while True:
    req = recv()
    if not req: raise SystemExit(0)
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "hoverProvider":True}}})
        # Burst 600 server requests right after initialize before reading the 200 KB didOpen!
        for i in range(600):
            send({"jsonrpc":"2.0", "id":1000+i, "method":"window/workDoneProgress/create", "params":{"token":str(i)}})
    elif m == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":"burst-ok"}})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let mut session = LspAdapter::new(
        LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", session_server]),
    )
    .with_limits(AdapterLimits {
        timeout: Duration::from_secs(5),
        max_message_bytes: 1024 * 1024,
    })
    .session(&root)
    .expect("session");
    let batch = session
        .collect(&workspace, "main.py")
        .expect("600 burst requests + 200KB write must not deadlock");
    assert_eq!(batch.fields[0].value.as_ref(), "burst-ok");
    session.shutdown().expect("shutdown");

    // 2. One-shot LspAdapter::collect with 3,000 burst server requests before reading didOpen.
    let oneshot_server = session_server.replace("range(600)", "range(3000)");
    let oneshot_adapter = LspAdapter::new(
        LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", &oneshot_server]),
    )
    .with_limits(AdapterLimits {
        timeout: Duration::from_secs(5),
        max_message_bytes: 1024 * 1024,
    });
    let oneshot_batch = oneshot_adapter
        .collect(&workspace, &root, "big.py")
        .expect("3000 burst requests on one-shot collect must not deadlock");
    assert_eq!(oneshot_batch.fields[0].value.as_ref(), "burst-ok");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mutation_kill_per_call_deadline_reset() {
    let (root, workspace) = python_project(
        "deadline-reset",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let server = r#"import json, sys, time
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "hoverProvider":True}}})
    elif m == "textDocument/hover":
        time.sleep(0.85)
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":"ok"}})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let adapter = LspAdapter::new(
        LspProvider::new(interpreter(), "python").with_arguments(["-u", "-c", server]),
    )
    .with_limits(AdapterLimits {
        timeout: Duration::from_secs(2),
        max_message_bytes: 65536,
    });
    let mut session = adapter.session(&root).expect("session");
    // 3 sequential calls * 850ms = 2550ms > 2000ms single-call timeout; must succeed if deadline resets per call.
    for _ in 0..3 {
        let batch = session.collect(&workspace, "main.py").expect("collect must reset deadline");
        assert_eq!(batch.fields[0].value.as_ref(), "ok");
    }
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mutation_kill_drain_between_did_open_messages() {
    let (root, workspace) = python_project(
        "drain-between-opens",
        &[
            ("a.py", "def alpha():\n    pass\n"),
            ("b.py", "def beta():\n    pass\n"),
        ],
    );
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
opens = 0
queued = []
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
def recv():
    l = None
    while True:
        line = src.readline()
        if not line: return None
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    return json.loads(src.read(l))
while True:
    req = queued.pop(0) if queued else recv()
    if not req: raise SystemExit(0)
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "hoverProvider":True}}})
    elif m == "textDocument/didOpen":
        opens += 1
        if opens == 1:
            send({"jsonrpc":"2.0", "id":501, "method":"workspace/configuration", "params":{"items":[{"section":"py"}]}})
            while True:
                msg = recv()
                assert msg is not None
                if msg.get("id") == 501:
                    assert msg.get("result") == [None], msg
                    break
                queued.append(msg)
    elif m == "textDocument/hover":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":"drained"}})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let mut session = python_adapter(server, 65536).session(&root).expect("session");
    let batch = session.collect(&workspace, "a.py").expect("drain between didOpen");
    assert_eq!(batch.fields[0].value.as_ref(), "drained");
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mutation_kill_reader_filters_unsolicited_notifications() {
    let (root, workspace) = python_project(
        "reader-filter-flood",
        &[("main.py", "def caller():\n    pass\n")],
    );
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        for i in range(200):
            send({"jsonrpc":"2.0", "method":"window/logMessage", "params":{"type":3, "message":"flood " + str(i)}})
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"textDocumentSync":1, "hoverProvider":True}}})
    elif m == "textDocument/hover":
        for i in range(200):
            send({"jsonrpc":"2.0", "method":"window/logMessage", "params":{"type":3, "message":"hover " + str(i)}})
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"contents":"filtered"}})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let mut session = python_adapter(server, 65536).session(&root).expect("session");
    let batch = session.collect(&workspace, "main.py").expect("collect after 400 notifications");
    assert_eq!(batch.fields[0].value.as_ref(), "filtered");
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mutation_kill_utf16_location_after_astral_emoji() {
    // Target line has `"😀"` (4 UTF-8 bytes, 2 UTF-16 units) before `def target()` on the same line:
    // `x = "😀"; def target(): pass\n`
    // UTF-16 columns: `x = "` (5) + `😀` (2) + `"; def ` (7) = 14..20 (`target`).
    let (root, workspace) = python_project(
        "utf16-astral-target",
        &[
            ("lib.py", "x = \"😀\"; def target(): pass\n"),
            ("main.py", "target()\n"),
        ],
    );
    let server = r#"import json, sys
src, out = sys.stdin.buffer, sys.stdout.buffer
def send(v):
    b = json.dumps(v, separators=(",", ":")).encode()
    out.write(("Content-Length: %d\r\n\r\n" % len(b)).encode() + b); out.flush()
while True:
    l = None
    while True:
        line = src.readline()
        if not line: raise SystemExit(0)
        if line in (b"\r\n", b"\n"): break
        if line.lower().startswith(b"content-length:"): l = int(line.split(b":", 1)[1])
    req = json.loads(src.read(l))
    m = req.get("method")
    if m == "initialize":
        send({"jsonrpc":"2.0", "id":req["id"], "result":{"capabilities":{"positionEncoding":"utf-16", "textDocumentSync":1, "definitionProvider":True}}})
    elif m == "textDocument/definition":
        target = req["params"]["textDocument"]["uri"].replace("main.py", "lib.py")
        send({"jsonrpc":"2.0", "id":req["id"], "result":[{"uri":target, "range":{"start":{"line":0,"character":14},"end":{"line":0,"character":20}}}]})
    elif m == "shutdown":
        send({"jsonrpc":"2.0", "id":req["id"], "result":None})
    elif m == "exit":
        raise SystemExit(0)
"#;
    let mut session = python_adapter(server, 65536).session(&root).expect("session");
    let batch = session.collect(&workspace, "main.py").expect("collect utf16 astral target");
    assert_eq!(batch.bindings.len(), 1);
    assert_eq!(batch.bindings[0].target_file.as_ref(), "lib.py");
    assert_eq!(batch.bindings[0].name.as_ref(), "target");
    assert_eq!(
        &workspace.file("lib.py").expect("lib").source()[batch.bindings[0].target_span.clone()],
        "target"
    );
    session.shutdown().expect("shutdown");
    let _ = fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires rust-analyzer on PATH"]
fn rust_analyzer_reusable_session_tracks_in_memory_edits() {
    let root = directory("rust-analyzer-session");
    fs::create_dir_all(root.join("src")).expect("src");
    let project = tensor_json::json!({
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
        tensor_json::to_vec(&project),
    )
    .expect("project");
    let initial = "pub fn helper() -> u8 {\n    1\n}\n\npub fn caller() -> u8 {\n    helper()\n}\n";
    fs::write(root.join("src/lib.rs"), initial).expect("source");

    let rust = Language::named("rust").expect("roster");
    let binary = std::env::var("TENSOR_RUST_ANALYZER").unwrap_or_else(|_| "rust-analyzer".into());
    let provider = LspProvider::new(binary, "rust")
        .with_workspace_languages(["rust"])
        .with_capabilities(tensor_json::json!({"experimental": {"serverStatusNotification": true}}))
        .with_ready_notification(
            "experimental/serverStatus",
            "/params/quiescent",
            tensor_json::Value::Bool(true),
        );
    let adapter = LspAdapter::new(provider);
    let mut workspace = Workspace::new();
    workspace
        .ingest("src/lib.rs", &rust, initial)
        .expect("ingest");

    let mut session = adapter.session(&root).expect("start rust-analyzer session");
    let first = session
        .collect(&workspace, "src/lib.rs")
        .expect("first collect");
    assert!(!first.bindings.is_empty());
    let first_span = first.bindings[0].target_span.clone();
    assert_eq!(session.document_version("src/lib.rs"), Some(1));

    // In-memory edit only (incremental ranged didChange); disk file remains unchanged.
    let edited = "// shifted down\n\npub fn helper() -> u16 {\n    2\n}\n\npub fn caller() -> u16 {\n    helper()\n}\n";
    workspace
        .update("src/lib.rs", &rust, edited)
        .expect("update in memory");
    let second = session
        .collect(&workspace, "src/lib.rs")
        .expect("second collect after incremental ranged didChange");
    assert!(!second.bindings.is_empty());
    assert_ne!(second.bindings[0].target_span, first_span);
    assert_eq!(session.document_version("src/lib.rs"), Some(2));
    assert!(second
        .fields
        .iter()
        .any(|field| field.name.as_ref() == "helper" && field.value.contains("u16")));

    session.shutdown().expect("graceful rust-analyzer shutdown");
    let _ = fs::remove_dir_all(&root);
}
