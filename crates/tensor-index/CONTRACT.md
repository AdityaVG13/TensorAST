# tensor-index contract

## Purpose and layer

L8. `Workspace` binds each path to exact source bytes, language identity and its structural index. External bindings and fields apply to the accepted epoch for that file. The workspace composes syntax and identity for multi-file lookup, change comparison and persistence rather than parsing the files itself.

Dependencies, exactly as declared in `Cargo.toml`:

- `tensor-syntax` (`default-features = false`): `Language` roster handles and
  `TagsError`.
- `tensor-identity`: `Index`, orbits, relations, ambiguity, evidence, edit
  records, snapshot codec, SHA-256 (re-exported as `tensor_identity::sha256`).
- `tensor-digest`: streaming SHA-256 for workspace fingerprints and file content digests.
- `tensor-vault`: immutable snapshot publication for `save` / `open`.

Callers today: `tensor-relation`, `tensor-lens`, `tensor-adapter`,
`tensor-cache`, `tensor-codemode` and the dev-only `tensor-measure` harness.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `#![forbid(unsafe_code)]`, crate documentation, public re-exports |
| `src/model.rs` | `Workspace`, `File`, views (`Definition`, `RelationView`, `AmbiguityView`), `Foam`, `Differential`, `Forecast`, `IngestError`, `ExternalWorkspaceBinding`, `WorkspaceBindingRefusal`, `WorkspaceBindingReport` |
| `src/workspace.rs` | ingestion (`ingest`, `update*`, `remove`), external corroboration, queries, `digest` / `fingerprint*`, `render`, `transplant`, `foam` / `differential` / `forecast` |
| `src/branch.rs` | `Mutation` (`Replace`, `Rename`, `Structural`), `Branch` (`new`, `push`, `materialize`, `foam`) |
| `src/persistence.rs` | canonical workspace snapshot v4 (`TAWS`), `SavedWorkspace`, `OpenError`, `bytes`, `decode`, `save`, `open` |
| `src/fossil.rs` | `Fossil`, `fossil`, `rebirth` |

## Public surface

Values and views:

- `File`: `language`, `source`, `index`, `bindings`, `fields`, `content_bytes`,
  `digest` (memoized).
- `Definition<'a> { path, orbit }`, `RelationView<'a> { path, relation }`,
  `AmbiguityView<'a> { path, ambiguity }`.
- `Foam { changed, preserved, cone, cost }`,
  `Differential { born, continued, retired, relations_added,
  relations_removed, fields_added, fields_removed }`,
  `Forecast { predicted, actual }`.
- `Fossil { files, digest, epoch }` and the free functions `fossil`,
  `rebirth`.

Lifecycle:

- `Workspace::new`, `len`, `is_empty`, `files()` (path order), `file(path)`.
- `ingest(path, &Language, source)`: parse once, build epoch 0.
- `update(path, &Language, source)`: re-ingest, structural continuity only.
- `update_with_renames(path, &Language, source, &[Rename])`: explicit renames.
- `update_with_edits(path, &Language, source, renames, splits, merges)`: all
  explicit continuity records.
- `remove(path)`: drop the file, its facts and every inbound cross-file binding
  that targeted its identities.

External evidence:

- `ingest_bindings(path, adapter, &[ExternalBinding]) -> BindingReport`.
- `ingest_fields(path, adapter, &[ExternalField]) -> FieldReport`.
- `ingest_cross_bindings(&[ExternalWorkspaceBinding]) -> WorkspaceBindingReport`.
- `bindings_named(name)`, `bindings_to(target)` expose accepted E3 bindings.

Queries: `definitions(name)`, `relations_named(name)`,
`relations_to(target, Option<Family>)`, `worldline(id)`, `ambiguities()`,
`saw(id, Event)`.

Digests: `digest()` (canonical bytes, cached), `fingerprint()` (causal
fingerprint, cached), `fingerprint_of(paths)`, `file_digest(path)`,
`changed_files(&other)`.

Candidate work: `Mutation::apply`, `Branch::new` / `push` / `materialize` /
`foam`, `render(path, start, end, replacement) -> Option<String>`,
`transplant(from, orbit, from_source, to, to_source) -> Result<OrbitId,_>`,
`foam(&other)`, `differential(&other)`, `forecast(&other)`.

Persistence: `bytes`, `decode`, `save(dir) -> SavedWorkspace`,
`open(dir, digest)`; `SavedWorkspace::digest`/`path`; `OpenError`.

## Invariants

- Paths are unique. `ingest` refuses a duplicate (`DuplicatePath`); `update`
  refuses an absent one (`MissingPath`); `remove` refuses an absent one.
- Every file index is derived from that file's exact retained source and the
  caller-supplied language artifact. The workspace never picks a language by
  path, extension or name.
- `update` refuses a language or grammar-artifact change (`LanguageChanged`).
  A path's epoch rises only when continuity ran, and continuity runs only on
  update.
- Continuity is whatever the identity layer proved from explicit mediation or a
  unique structural match. Ambiguity is retained as product state; this crate
  never guesses.
- External records add evidence, never syntax. Bindings are deduplicated by
  (adapter, source span, target), fields by (adapter, orbit, key), and each is
  kept sorted so batches are order-insensitive and idempotent.
- Bindings and fields belong to one epoch: `update*` drops them because the
  source changed, and drops inbound cross-file bindings whose target identity
  the edit retired. A saved workspace can therefore always reopen.
- Iteration, query order and canonical bytes are path order then source order.
  Insertion order never leaks into any result.
- `digest()` covers all file bytes plus bindings and fields; the cache is
  dropped by every mutation (`ingest`, `update_with_edits`, `ingest_bindings`,
  `ingest_cross_bindings`, `remove`, `transplant`, ...) and seeded from the
  verified root on `open`. Equality compares files only, never the cache.
- `fingerprint()` folds each file's path and cached content digest under the tag
  `tensor-index-fingerprint/1`, so an unchanged file contributes identical bytes
  across updates. `fingerprint_of(paths)` hashes one sorted, deduplicated
  dependency set under `tensor-index-dependencies/1` (per path: little-endian
  `u32` length, path bytes, 32-byte digest); unknown paths are ignored, so a
  caller cannot borrow another file's validity.
- A `Mutation` applies to a clone; the base is never mutated. `Branch` borrows
  the base and replays declared mutations in order, returning a complete
  candidate or an error. A failed mutation commits nothing.
- `render` copies every byte outside `[start, end)` unchanged; out-of-range or
  reversed spans return `None`.
- `transplant` requires both files to resolve to the target language, the target
  source to continue the same structural key, and the source text to no longer
  contain that orbit; otherwise it refuses and changes nothing.
- `foam().cost == changed.len() + cone`; `cone` counts relations in the receiver
  whose source or target orbit lives in a changed file.
- `rebirth` re-ingests every fossil file and returns the workspace only when the
  rebuilt fingerprint equals the claimed one; a tampered fossil fails closed
  (`None`).
- Snapshot decode re-validates every nested index, its provenance (path,
  language, source digest and length) and every binding/field target against the
  decoded workspace's live orbits. It also refuses duplicate orbit ids across
  files, a binding target absent from the workspace, a binding whose name
  disagrees with its target orbit, and a binding family that disagrees with the
  structural reference.

## Error model

- `IngestError`: `DuplicatePath`, `MissingPath`, `Tags(TagsError)`,
  `InvalidRename`, `LanguageChanged`, `InvalidEdit`. `BuildError` maps onto the
  last four.
- `WorkspaceBindingRefusal`: `MissingSource`, `MissingTarget`,
  `BadReferenceSpan`, `BadTargetSpan`, `NameMismatch`, `UnknownDefinition`,
  `AmbiguousTarget`, `NoStructuralCandidate`, `TargetConflict`.
- `OpenError`: `Io`, `DigestMismatch`, `Decode(&'static str)`. Decode refuses
  truncation, trailing bytes, a bad magic/version, noncanonical file order,
  corrupt nested index bytes, provenance disagreement (path, language, source
  digest or length) and bindings/fields naming an orbit absent from the decoded
  workspace.
- Individual adapter records are refused per index with a reason; valid records
  in the same batch are still accepted. A refusal never mutates the workspace.

A failed operation leaves the workspace as it was. Atomic root publication and
concurrent-writer conflicts belong to `tensor-epoch` and the session above this
crate.

## Determinism class

Deterministic for identical ordered inputs and identical explicit mediation
records: file order, queries, canonical bytes, digests, fingerprints, branch
materialization, foam, differentials and forecasts. Fossil rebirth either
reproduces the claimed fingerprint or refuses.

Not deterministic by construction: external evidence, which is only as stable as
the adapter records supplied to the call. Nothing here reads a clock, a random
source, the network or a platform-dependent layout.

## Fuel, cancellation and call boundary

Every operation is one synchronous caller-owned call. Parsing, tags evaluation
and re-indexing happen inside the triggering operation; `save`/`open` do
synchronous I/O. There is no fuel counter, watcher, thread, retry loop or
background task, and no resumable partial state. A caller with a deadline must
cover the whole workspace operation, not just the parser call. Query results are
materialized `Vec`s; nothing is lazily recomputed after the call returns.

## Unsafe boundary

`#![forbid(unsafe_code)]` at the crate root. No unsafe leaves, no raw pointers.

## Feature flags

None.

## Tests

`crates/tensor-index/tests/workspace.rs`:

- `files_keep_separate_identities_and_relations`
- `update_carries_identity_and_exposes_the_edit`
- `workspace_carries_explicit_split_and_merge_edits`
- `repeated_split_merge_cycles_keep_identity_and_never_reuse_a_retired_id`
- `ingest_and_update_refuse_the_wrong_lifecycle_call`
- `adapter_bindings_attach_to_the_workspace_and_its_root`
- `cross_file_bindings_resolve_to_another_files_orbit`
- `removing_a_file_drops_its_definitions_and_inbound_bindings`
- `updating_a_file_drops_inbound_bindings_to_retired_definitions`
- `workspace_snapshots_round_trip_with_queries_intact`
- `iteration_is_path_order_not_insertion_order`
- `digest_is_cached_and_invalidated_by_every_mutation`
- `fingerprints_name_changed_files_instead_of_the_whole_workspace`
- `adapter_fields_persist_and_drop_on_update`
- `branch_foam_measures_locality_and_preserves_untouched_bytes`
- `rendered_source_keeps_untouched_bytes_and_reingests_to_the_same_facts`
- `transplant_continues_identity_across_files`
- `differential_and_forecast_report_fact_deltas`
- `fossil_rebirth_reproduces_the_exact_workspace_fingerprint`
- `decode_rejects_noncanonical_file_order`
- `streaming_digests_match_canonical_bytes_exactly`

`crates/tensor-codemode/tests/core_session.rs` drives workspace snapshots
through real vault and epoch roots.

## Status and limits

Implemented: multi-file ingest and update, explicit continuity records, external
E3 bindings and fields (local and cross-file), deterministic queries, cached
digests and fingerprints, branch isolation, byte-exact rendering, transplant,
foam/differential/forecast, canonical snapshot v4 with digest-verified reopen,
and fingerprint-checked fossil rebirth.

Not implemented, therefore not claimed:

- Import resolution, module graphs, build systems or type checking. Cross-file
  targets exist only when an adapter named a real reference and a unique
  same-name definition.
- Semantic conflict resolution, three-way merge or multi-agent merge.
- Any theorem of constant-size edits. `Foam` is a measured delta model over the
  facts this crate stores, not a guarantee about future work.
- Durable cache validity across sessions: a cached view must re-check the
  dependency set it actually read (`fingerprint_of`).
- Fossils as a second committed-root authority; they are a factorized snapshot
  plus fingerprint check.
- Any latency claim. No acceptance band or measurement is attached here.

Snapshot persistence is a content-addressed workspace root, not the L0
vault/epoch publication path. Multi-segment publication, crash-during-commit and
root-DAG semantics are `tensor-epoch`'s responsibility and are not implied by
`save`. Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
