# tensor-adapter contract

## Purpose and layer

L8. `tensor-adapter` calls an explicitly configured language server over LSP JSON-RPC. It turns definition responses and bounded signature evidence into proposals for `tensor-index`; the workspace, not the server transport, decides which records apply to the current source.

There is no Rust-specific, TypeScript-specific or other per-language executable
path. A language needs provider configuration data (`program`, `languageId`,
arguments, environment, optional initialization options) and a compatible
server; it does not need adapter code.

Who calls it: an embedding surface or tool that explicitly wants external
semantic evidence. It is never reached by an ordinary parse, query, edit or
lens call.

Cargo dependencies: `tensor-json` (configuration and protocol), `tensor-identity`
(`ExternalField`, `FieldReport`) and `tensor-index` (`Workspace`,
`ExternalWorkspaceBinding`, `IngestError`, `WorkspaceBindingReport`).
`tensor-syntax` is a dev-dependency used to build real workspaces in tests.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `#![forbid(unsafe_code)]`, `LspProvider`, `ReadyNotification`, `AdapterLimits`, `LspAdapter`, `LspSession`, `EvidenceBatch`, `EvidenceReport`, `AdapterError`, one-shot and reusable session collection/ingestion pipeline |
| `src/client.rs` | bounded JSON-RPC 2.0 child-process LSP transport (`Client`) with shared timeout, bounded message size, and `Drop` process termination |
| `src/protocol.rs` | `Content-Length` wire framing, `file://` URI conversion, `PositionEncoding` (`utf-8`/`utf-16`/`utf-32`), `LineIndex`, `Location`/`LocationLink` and hover decoding |

## Public surface

From [`src/lib.rs`](src/lib.rs):

- `Value`: re-exported from `tensor-json` for provider configuration and
  readiness payloads.
- `LspProvider`: process and language configuration, with private fields.
  `LspProvider::{new, from_json, name, with_arguments, with_environment,
  with_workspace_languages, with_initialization_options, with_capabilities,
  with_ready_notification}`.
  `from_json` requires `program` and `languageId`; optional fields are `name`
  (defaults to `program`), `arguments` (strings), `environment` (string
  values), `workspaceLanguages` (nonempty strings matching `File::language()`;
  empty by default, syncing every workspace file under `languageId`),
  `initializationOptions`, `capabilities` and `readyNotification`
  (`method`, `valuePointer`, `expected`).
- `ReadyNotification { method, value_pointer, expected }`: provider-declared
  readiness notification, expressed as data.
- `AdapterLimits { timeout, max_message_bytes }`: defaults to `30 s` and
  `1 MiB`.
- `LspAdapter`: `new(provider)`, `with_limits`, `provider`, `collect`,
  `ingest`, `session(project) -> Result<LspSession, AdapterError>`.
- `LspSession`: caller-owned reusable server session (`provider`, `project`,
  `open_document_count`, `document_version`, `is_poisoned`, `sync`, `collect`,
  `ingest`, `shutdown`). Keeps one child process alive across workspace edits,
  requires the server to advertise `textDocumentSync` support for open/close
  and full (`1`) or incremental (`2`) changes (explicit `"openClose": true` is
  required for the object form), tracks open documents by `(source_digest,
  source_len, end_position)` without duplicating source text, sends
  `textDocument/didOpen`, full-document `textDocument/didChange` (unranged for
  full sync, ranged `0:0..prev_end` for incremental sync, monotonically
  incremented version), and `textDocument/didClose` without rereading unchanged
  files from disk, resets the per-call timeout on each operation, validates
  workspace paths upfront, skips individual duplicate-URI or oversized files as
  uncollectable without blocking healthy files, drains incoming traffic and
  services server-to-client requests during `sync` and outbound writes, omits
  ordinary JSON-RPC error replies on `definition`/`hover` without poisoning,
  and poisons/kills itself on transport/framing/timeout failure so subsequent
  calls fail closed.
- `EvidenceBatch { provider, frontier, source, bindings, fields, omitted }`:
  paired with `EvidenceBatch::apply(workspace) -> Result<EvidenceReport,
  AdapterError>`.
- `EvidenceReport { omitted, bindings: WorkspaceBindingReport, fields:
  FieldReport }`.
- `AdapterError`: opaque reason string; implements `Display`,
  `std::error::Error` and `From<IngestError>`.

Protocol behavior:

- `collect(workspace, project, path)` takes the source file's reference name
  spans and definition name spans from the workspace index. With no candidates
  it returns an empty batch without touching disk and without spawning a
  server.
- Otherwise it verifies that every workspace file's bytes equal
  `project.join(path)` on disk before spawning. Any mismatch is refused.
- It spawns one child with the configured program, arguments, environment and
  `current_dir = canonical(project)`, then sends `initialize` (`rootUri`,
  `workspaceFolders`, `processId: null`, `initializationOptions`, and standard
  capabilities for UTF-8/16/32 position encodings, definition `linkSupport`
  and plaintext/markdown hover), sends `initialized`, then `didOpen` with the
  workspace source and configured `languageId`. If the provider declares a
  readiness notification, it waits for that notification and JSON-pointer
  value before requests.
- Each reference name span becomes one `textDocument/definition` request.
  A response may be one location or an array. `Location` and `LocationLink`
  are both accepted; `targetSelectionRange` is preferred over `range`, and
  `targetUri` over `uri`.
- A returned target is decoded against the workspace's exact target source
  (never the disk file), must be a `file://` URI inside the canonical project,
  and must match exactly one definition orbit named like the source reference
  whose name span equals the range or whose definition span contains it. A
  location that does not decode is skipped. A reference with exactly one
  decoded proposal becomes a binding; zero or several distinct proposals are
  counted in `omitted`.
- Each definition name span becomes one `textDocument/hover` request. Hover
  text is joined, trimmed, bounded to 256 bytes at a character boundary and
  stored as an `ExternalField` with key `signature`. Empty or absent hover
  text is counted in `omitted`.
- Server-to-client requests with an id are answered while waiting:
  `workspace/configuration` returns nulls for the requested items,
  `client/registerCapability` and `window/workDoneProgress/create` return
  null, and any other method returns JSON-RPC error `-32601`.
- `apply` refuses a changed workspace frontier (`Workspace::fingerprint`), then
  calls `ingest_cross_bindings` and `ingest_fields`. Acceptance, refusal and
  E3 capping stay in `tensor-index` / `tensor-identity`; refusals are returned
  in the report and stored nowhere.

## Invariants

- No code path dispatches on a language name, node kind, grammar path or
  source spelling. Behavior is provider data plus LSP messages.
- Candidate spans come from the existing workspace/tree/identity path;
  definition name spans are stored on orbits.
- Every accepted record names an exact source path and span; every binding
  names an exact target workspace path and span.
- Unsupported, null, malformed, ambiguous, out-of-workspace or incoherent
  responses never become evidence.
- Applying a batch requires the unchanged workspace fingerprint; stale
  evidence is never partially applied.
- External evidence is capped at E3 and keeps provider provenance. A server
  answer is a proposal, not ground truth.
- The adapter does not modify the workspace during `collect`.

## Error model

`AdapterError` is an opaque reason string. It covers: malformed provider JSON,
missing/empty `program`, `languageId`, `name` or `workspaceLanguages` entries,
non-string arguments or environment values, non-object capabilities,
malformed ready notification (non-pointer `valuePointer`, missing
`expected`), zero timeout, clock-overflowing timeout or zero message bound,
absent workspace path, file excluded by `workspaceLanguages`, non-normalized
workspace path, path traversal, dangling symlink, symlink escape, directory or
project-root path, nonexistent tail depth limit, duplicate canonical URI
collision, document version overflow, unsupported server `textDocumentSync`,
poisoned `LspSession`, canonicalization/IO failure, workspace/disk divergence,
spawn failure, malformed JSON-RPC, missing/duplicate `Content-Length`,
oversized header or body (inbound or outbound), non-UTF-8 protocol text and
URI escapes, unsupported position encoding, timeout, stream closure, and
stale-frontier or ingestion errors on `apply`.

One timeout covers startup, initialization and every request in one collection.
An oversized message is refused before an unbounded body is allocated. A failed
collection returns no partial batch and no workspace mutation.

## Determinism

Record construction is deterministic for identical provider data, workspace
state, external tool version and responses: candidates follow workspace index
order, protocol requests are sequential, and the frontier is the workspace
fingerprint. Server behavior, caching and tool versions are external
dependencies and are not determinism guarantees of TensorAST. The negotiated
position encoding defaults to UTF-16 when the server does not name one.

## Fuel, cancellation and call boundary

`collect`, `ingest`, `apply`, and `LspSession` methods are synchronous
caller-owned calls. One-shot `LspAdapter::collect` spawns one child per
collection; `LspAdapter::session` spawns one child for the lifetime of the
returned `LspSession` and resets the timeout deadline per call. Each `Client`
runs one bounded reader thread (`sync_channel(64)`) that discards unsolicited
notifications other than a configured `readyNotification` immediately after
size validation, and one bounded writer thread (`sync_channel(1)`) so outbound
writes respect the call deadline (killing and reaping a stalled child on write
timeout), while `sync` drains pending messages and answers server-to-client
requests so chatty notifications cannot grow memory without bound. If
`readyNotification` is configured, initial semantic readiness is observed once
on or before the first non-empty `sync` (notifications only, never server
requests with an `id`). `LspSession::shutdown` sends JSON-RPC 2.0 `shutdown`
and `exit` (omitting `params`), closes stdin, and waits up to a bounded grace
slice (`<= 1 s`, capped by `timeout`) via `try_wait()` before `Drop` falls
back to `kill()` and `wait()`. No background daemon, watcher, global server
registry or connection pool exists.

The deadline covers protocol waits, not process spawn or filesystem work. Host
supervision is still required for an absolute hard kill. External semantic
calls can take seconds and are outside the parser's timing contract.

## Unsafe boundary

`#![forbid(unsafe_code)]`.

## Feature flags

None.

## Tests

`crates/tensor-adapter/tests/universal.rs` drives a scripted Python LSP
subprocess:

- `one_lsp_adapter_collects_cross_file_python_evidence_with_utf16_coordinates`
  (standard initialization, provider JSON, UTF-16 offsets with non-ASCII text,
  cross-file `LocationLink`, signature evidence, ingestion, stale-evidence
  refusal)
- `disk_workspace_divergence_is_refused_before_server_startup`
- `ambiguous_definition_answers_are_not_multiple_bindings`
- `server_request_with_client_id_is_not_accepted_as_a_response`
- `response_limits_fail_closed_instead_of_allocating_an_unbounded_message`
- `reusable_session_sends_did_change_without_restarting_or_rereading_disk`
  (single `initialize` across edits, in-memory `didOpen`/full-text
  `didChange`/`didClose` with stale disk files, no-op on unchanged workspace,
  version restart on re-add, unsaved buffers, clean `shutdown`/`exit`)
- `session_rejects_path_traversal_without_poisoning_and_poisons_on_protocol_error`
- `session_rejects_unsupported_text_document_sync_and_timeout_overflow`
- `session_rejects_non_normalized_paths_dirs_regular_parent_and_zero_candidate_escape`
- `session_rejects_symlinks_dangling_escapes_eacces_self_and_duplicate_uris`
  (Unix)
- `session_scopes_polyglot_workspace_languages_and_checks_outbound_limit_upfront`
- `session_handles_ready_notification_chatty_traffic_server_requests_and_graceful_exit`
- `session_resolves_excluded_language_target_and_ignores_deep_outside_uri_without_disk_fallback`
- `session_observes_ready_notification_emitted_before_initialize_response`
- `session_times_out_stalled_outbound_write_and_poisons_session`
- `session_revalidates_retargeted_symlink_before_sending_edit` (Unix)
- `session_ignores_server_request_matching_ready_notification`
- `session_rejects_header_flood_plus_content_length_and_ignores_null_id_notifications`
- `session_kills_stalled_child_immediately_on_read_timeout` (Linux)
- `session_sends_ranged_full_document_did_change_for_incremental_sync_servers`
- `session_omits_excluded_target_after_disk_and_workspace_swap`
- `session_omits_rpc_error_on_definition_and_hover_without_poisoning`
- `session_and_oneshot_drain_inbound_requests_during_large_writes`
- `mutation_kill_per_call_deadline_reset`
- `mutation_kill_drain_between_did_open_messages`
- `mutation_kill_reader_filters_unsolicited_notifications`
- `mutation_kill_utf16_location_after_astral_emoji`

Optional live lanes in `crates/tensor-adapter/tests/universal.rs`, ignored by
default because they need binaries on `PATH`:
`rust_analyzer_resolves_references_into_e3_bindings` (needs `rust-analyzer`),
`rust_analyzer_reusable_session_tracks_in_memory_edits` (needs
`rust-analyzer`), and `typescript_uses_the_same_lsp_evidence_engine` (needs
`typescript-language-server`). A live run qualifies only its named server,
host and fixture.

## Status and limits

- Only `textDocument/definition` and `textDocument/hover` are used. No
  references, diagnostics, symbols, completion, rename, type hierarchy or code
  actions are requested.
- No batch mode: each `collect` or `ingest` call collects evidence for one
  source file.
- One-shot `LspAdapter::collect` verifies workspace files against disk on each
  non-empty collection; use `LspAdapter::session` (`LspSession`) to keep the
  server alive across edits and send full-document `textDocument/didChange`
  updates (unranged for full sync `1`, or ranged `0:0..prev_end` for
  incremental sync `2`) without rereading disk.
- `LspSession` requires the server to advertise `textDocumentSync` support for
  open/close and full (`1`) or incremental (`2`) changes (explicit
  `"openClose": true` for object form); servers without it are declined at
  session startup so stale disk state is never mistaken for in-memory edits.
- Each `LspProvider` carries one `languageId`. For polyglot workspaces, set
  `workspaceLanguages` (`LspProvider::with_workspace_languages`) to restrict
  which `File::language()` entries are synced to that server; when unset, all
  workspace files are synced stamped with `languageId`.
- Signature text is stored verbatim; it is not parsed into a type, effect or
  proof.
- Unsafe-free, no embedded program or language-specific crate; the caller
  supplies and trusts the provider program and environment.
- `apply` inserts accepted cross-file bindings before signature fields; the
  frontier check prevents stale batches, not a partial batch if field
  ingestion then fails (it only fails when the source path is absent).
- A language without a compatible configured semantic server keeps structural
  evidence and receives no invented E3 facts. Provider trust, server
  compatibility and semantic correctness remain the caller's responsibility.
- Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
