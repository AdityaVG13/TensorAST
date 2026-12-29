# tensor-codemode contract

## Purpose and layer

L13. `tensor-codemode` accepts bounded JSON requests and returns structured results or refusals. Its caller-owned `CoreSession` coordinates storage, syntax, identity, indexing, views, cache and mutation. The host decides when to invoke each operation.

It must stay an adapter. Parsing, querying, evidence and mutation semantics
belong to the lower layers; JSON-specific reimplementations of them are a
defect, not a feature. There is no daemon: every operation is a call the host
makes, and the host owns the cache, storage root and commit timing.

The crate also builds `src/main.rs`, a line-oriented binary: one request per
line, one result per line, blank lines skipped, stdin decoding and stdout
write/flush failures propagated as IO errors instead of being reported as a
successful end of input.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `#![forbid(unsafe_code)]`, stateless JSON helpers (`parse_sexp`, `query_texts`, `lens_view`, `capsule_view`, `execute`), and request/response marshaling |
| `src/core.rs` | `CoreSession`, `CoreError`, `RenameResult`, caller-owned `EpochStore`/`Workspace`/`Cache` orchestration, mediated renames, commit/reopen lifecycle |
| `src/session.rs` | process-local `OnceLock<Mutex<Registry>>` session & capsule table, `execute_session` JSON dispatch for `core.*` operations |
| `src/main.rs` | synchronous stdio line-JSON CLI wrapper around `tensor_codemode::execute` |

## Public surface

Rust helpers (library):

| Item | Behavior |
| --- | --- |
| `parse_sexp(language, source)` | parse one string, return the root S-expression |
| `query_texts(language, source, pattern)` | run one query, return capture text in match order |
| `lens_view(...)` | ingest one file into a fresh workspace, return the view JSON |
| `capsule_view(...)` | the same plus `intent`, `fuel`, `expires_epoch`, `ambiguous` |
| `execute(line)` | decode one JSON request; `core.*` ops route to the session adapter |
| `execute_session(line)` | decode and dispatch a `core.*` request only |
| `CoreSession` | caller-owned session with the Rust API below |
| `CoreError`, `RenameResult` | structured refusal; rename outcome |

Re-exported for callers of the session API: `Value` (from `tensor-json`), `tensor_identity`, `Fuel`, `Lens`.

Stateless JSON ops (each creates only the workspace that request needs):
`parse`, `query`, `lens`, `capsule`. Fields: `language`, `source`, `query`;
`path` (default `"input"`), `lens`, `name`, `budget` (default `0`), `mode`
(`"exact"` or `"degrade"`, default `"exact"`), `tokens` (optional; omitted or
`null` means no limit), `expires` (default `0`).

Core JSON ops, all on the process-global handle registry:

- `core.open`: open the published root, an empty store, or a historical epoch
  (`store` must be a non-empty path; optional `epoch` is exactly 32 bytes as
  hex). Returns a numeric `handle`.
- `core.close`: release a session and every capsule it owns.
- `core.ingest`: parse and index one file (`language`, `path`, `source`).
- `core.replace`: apply a validated full-file replacement through a private
  branch.
- `core.lens`: materialize a view through the session's call-scoped cache.
- `core.capsule`: issue a scoped capsule; returns its process-local handle and
  the view.
- `core.rename`: consume `capsule` and rename one unique definition on `path`.
- `core.commit`: publish the candidate as an immutable epoch.
- `core.reopen`: reload the published root into this session.
- `core.stats`: files, cache hits/misses, epoch counter and current parent.

`CoreSession` Rust API: `open`, `open_at`, `reopen`, `provide_language`,
`ingest`, `ingest_cross_bindings`, `replace`, `lens`, `capsule`, `rename`,
`commit`, `workspace`, `current`, `store_path`, `cache_stats`, `epoch`.
`ingest_cross_bindings` and `provide_language` have no JSON operation today.

## Invariants

- Unknown operations and malformed JSON return an explicit error result, never
  a panic. Required text fields must be present as JSON strings; a missing or
  wrongly typed source never means an empty replacement.
- Language selection and syntax behavior come from `tensor-syntax`. Ingest and
  replacement refuse source that does not parse cleanly.
- A semantic rename requires a valid definitions capsule for the current
  workspace frontier and epoch, sufficient fuel, the capsule's actual file
  target, a unique definition of that name on that path, and no unresolved
  ambiguity.
- Capsule handles belong to their creating session. A foreign session cannot
  consume another session's capsule; any capsule is consumed at most once.
  Handles are process-local and are not durable identity.
- A branch never mutates its base. Rename rewrites only the definition span and
  references structurally or externally bound to its orbit, including accepted
  cross-file references. A span externally bound to a different target is
  excluded from structural fallback; conflicting external targets on a selected
  span refuse as ambiguous.
- Every mutated file is rendered and reparsed with that file's own grammar
  (retained per path). A supplied grammar handle is never replaced by the
  built-in name catalog during an edit.
- Untouched source bytes stay exact. A candidate installs only after parsing
  without errors; any failure leaves the base workspace unchanged.
- Open and reopen use the newest publication (`EpochStore::head`) without
  rewriting `CURRENT`. When its stored bytes are damaged they fail with
  `Storage` and never fall back to an older root. `open_at` reads only the
  requested historical root. All three paths compare against the same head
  under the publication lease on a dirty commit, so a session that still holds
  the workspace can save it after the stored copy is damaged.
- Commit writes one complete canonical workspace segment, its receipt and an
  immutable root, then publishes with expected-parent protection. A conflict
  leaves the previous root authoritative.
- Reopen rebuilds from committed bytes and advances (never rewinds) the
  session's epoch counter; restoring a prior frontier cannot revive expired
  capsules. A failed reopen leaves the session unchanged.
- A session cache entry is valid only for the dependency frontier and definition
  set it was built for; invalidation is call-scoped, never time-based.
- Numeric fields are validated unsigned integers. Omitted or `null` `tokens`
  means no limit; a malformed value never becomes an unlimited grant. The
  stateless `expires` field refuses a value that does not fit its epoch width
  instead of wrapping.

## Error model

`CoreError` is the structured refusal: `Storage`, `Workspace`, `Lens`,
`StaleCapsule`, `FuelDenied`, `Ambiguous`, `UnknownDefinition`, `InvalidName`
(empty or contains whitespace), `InvalidSpan`, `NoChange`, `UnknownLanguage`,
`InvalidSyntax`, `CapsuleTarget`, `CommitConflict`, `InvalidNumber`,
`UnknownSession`, `InvalidRequest`, `InvalidField`.

JSON results are `{"ok":true,...}` or `{"ok":false,"error":"<message>"}`, where
the message is the structured error's `Display` text. Object keys follow
insertion order, not sorted order. Requests nest at most 128 containers deep;
their size and value count are the host's to bound. A JSON decode failure is
an error result, not a process panic. Closing or using an unknown handle fails;
cross-session capsule use fails; a stale or conflicting commit is never
automatically merged or retried. Heap allocation failure, process termination
and OS failures outside the captured types remain outside a total recovery
guarantee.

## Determinism

For identical requests, language artifacts, source, store state and explicit
session sequence, semantic output and canonical committed bytes are
deterministic. Digest and epoch values are lowercase hex. Numeric handles are
process-local allocation order and differ across processes. Cache hit counts
depend on the request sequence; concurrent commit winners are decided by
expected-parent refusal, not by timing-based merge.

## Fuel, cancellation and call boundary

All calls are synchronous and caller-owned. Stateless lens and capsule requests
carry node and token budgets; core capsules carry fuel and an epoch lease for
later authorized work. A capsule's `fuel.tokens` is the same ceiling its
`intent` names. In the stateless `capsule` op, an absent limit is reported as
`null` in both; in core capsules the stored fuel records the platform maximum
token count (`usize::MAX`) for "no limit".

There is no owned event loop, watcher or background thread, and the JSON session
adapter does not expose the engine's full cancellation/deadline configuration on
every operation. A host needing an absolute bound must supervise the call
externally. No latency guarantee follows from any budget field.

## Unsafe boundary

`#![forbid(unsafe_code)]` applies to the whole crate. Requests are decoded with
`tensor-json`; the registry is a `OnceLock<Mutex<Registry>>` of ordinary safe
values.

## Feature flags

- `embed-compressed` (off by default): enables `tensor-syntax/embed-compressed`,
  so the `tensor-codemode` binary embeds every language file gzip-compressed
  and inflates each once, on its first activation. A library that depends on
  this crate leaves it off.

Dependencies: `tensor-json`, `tensor-cache`, `tensor-epoch`, `tensor-index`,
`tensor-identity`, `tensor-lens`, `tensor-vault`, and `tensor-syntax` with
`default-features = false` (compiler-free). `tensor-receipt` is a dev-dependency
used by the tests to verify receipts independently.

## Tests

- [`tests/codemode.rs`](tests/codemode.rs) (using `tests/support/{json_call,sources}.rs`): stateless parse/query share the core; JSON failures are
  errors rather than panics; the binary reports input errors instead of
  succeeding silently; `lens` returns a view with a checkable receipt;
  `capsule` reports the fuel and token ceiling actually granted and refuses
  negative, fractional, string and boolean numeric fields.
- [`tests/core_session.rs`](tests/core_session.rs): real storage commit/reopen and historical roots;
  identity-preserving rename; the capsule must name the actual target and only
  bound references are rewritten; evidenced cross-language rename preserves each
  file's grammar and reopens; token budgets fail closed; a foreign session
  cannot consume an owned capsule; stale handles, invalid syntax and conflicting
  commits refuse; definition identity survives earlier reference edits; reopen
  keeps the epoch monotonic and cannot revive expired authority; malformed
  source fields cannot clear or create files; a reference externally bound to
  another definition is not rewritten; conflicting external targets refuse
  without mutating the base; supplied grammar ownership survives edits and
  reopen.
- [`node_core.js`](../tensor-node/tests/node_core.js) (in `crates/tensor-node`) drives the same session
  operations through the real native module.

## Status and limits

Alpha. The session exposes a narrower operation set than the internal mutation
vocabulary (replace and rename, not split/merge or general conflict
resolution), and every semantic operation remains bounded by available
structural and external evidence plus the refusal rules above.

Not built: general multi-agent merge, coordination leases, persisted view
caching, runtime evidence ingestion, autonomous proposals and broad conflict
resolution. Package, native-host and complete-call latency qualification remain
separate release gates, and no sub-1ms claim is made here. Engine parity
divergences are recorded in
[`docs/KNOWN_ISSUES.md`](../../docs/KNOWN_ISSUES.md);
this surface inherits them. Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md), [`docs/architecture/stack.md`](../../docs/architecture/stack.md), and [`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md).
