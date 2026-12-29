# tensor-lens contract

## Purpose and layer

L11. A `Lens` evaluates one bounded structural question over a workspace. Its `View` includes the answer, a canonical `Receipt`, a `Hologram` summary and the files read. Unreturned facts and uncorroborated claims are part of the result boundary.

A lens is a selector over facts that already exist in the workspace. It is not a parser, a type checker or an inference engine: it
cannot invent a definition, call edge, field value or language.

Who calls it:

- `tensor-cache` calls `Lens::materialize` through `Cache::get_or_materialize`.
- `tensor-codemode` exposes `lens` and `capsule` operations; `tensor-node`
  re-exports them as `lensView` / `capsuleView`.
- `tensor-measure` times repeated `Calls` views for diagnostics.

Cargo dependencies: `tensor-digest` (rule/result digests), `tensor-identity`
(`Grade`, `Channel`, `Family`, `OrbitId`), `tensor-index` (`Workspace` and its
definitions) and `tensor-receipt` (`Receipt`). `tensor-syntax` is a
dev-dependency used only by the tests to build real workspaces.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `#![forbid(unsafe_code)]`, crate re-exports, `Lens::{materialize, materialize_budgeted, materialize_with, plan}` entry methods |
| `src/types.rs` | `Lens` (8 families), `Node`, `Edge`, `Field`, `Module`, `Hologram`, `View`, `Mode`, `Budget`, `Plan`, `LensError`, `Capsule`, `Intent`, `Fuel`, `Lease` |
| `src/materialize.rs` | sufficiency planning, deterministic filtering of workspace definitions, relations and fields, E2/E3 grading, `Receipt` construction (`tensor-lens/structural/2`) |

## Public surface

From [`src/lib.rs`](src/lib.rs) and [`src/types.rs`](src/types.rs):

- `Lens`: `Definitions`, `Calls`, `Dataflow`, `Fields`, `Effect`, `Security`,
  `Architecture`, `Polyglot`.
- `Node { path, name, kind, language, span, orbit }`: one definition.
- `Edge { path, name, language, target_language, target, span, corroborated }`:
  one direct BIND/INVOKE edge.
- `Field { orbit, key, value, grade }`: one field-plane row.
- `Module { path, language, definitions }`: architecture grouping row.
- `Hologram`: pre-budget definition/edge/field counts, included counts,
  estimated bytes/tokens and the view grade.
- `View { lens, nodes, edges, fields, modules, receipt, hologram }`: includes
  `View::dependencies()` (sorted, deduplicated file paths read by the view).
- `Mode::{Exact, Degrade}`, `Budget { nodes, tokens }`.
- `Plan { lens, definitions, nodes, edges, fields, minimum_budget, sufficient,
  grade, estimated_bytes, estimated_tokens }`.
- `LensError::{MissingName, BudgetExceeded, TokenBudgetExceeded}` (implements
  `Display` and `std::error::Error`).
- `Lens::materialize`, `Lens::materialize_budgeted`, `Lens::materialize_with`,
  `Lens::plan`.
- `Capsule { view, lease, intent, fuel, ambiguities }`,
  `Intent { lens, name, budget, tokens }`, `Fuel { nodes, tokens }`,
  `Lease { frontier, expires_epoch }`; `Capsule::new`, `valid`, `authorize`,
  `spend`, `remaining`, `ambiguous`.

Lens semantics:

- `Definitions`: definitions with the exact requested name.
- `Calls`: INVOKE edges whose source is one of those definitions.
- `Dataflow`: BIND edges from the same source set.
- `Fields` / `Effect` / `Security`: field-plane values of those definitions;
  the latter two keep only the `effect` / `trust` key.
- `Architecture`: the definitions plus their file/language `Module` rows.
- `Polyglot`: INVOKE edges whose target language differs from the source
  file language, plus modules.

Nodes follow `Workspace::definitions` order. Edges are sorted by
`(path, span.start, span.end, target)`; fields by `(orbit, key, value)`;
modules by `(path, language)`.

## Invariants

- Every output fact comes from the workspace. A missing name is an error, never an empty success.
- `Mode::Exact` refuses an exact view that exceeds the node budget. `Degrade`
  keeps the first `budget` definitions in workspace order and names the count
  omitted in the receipt residue.
- `materialize_budgeted` checks the plan's token estimate before any result
  records are built; an over-token request is refused without paying for
  materialization.
- The receipt frontier is `Workspace::fingerprint_of` over the paths of the
  included nodes and edges. It is a dependency frontier, not the whole
  workspace digest; `fingerprint_of` ignores paths the workspace does not
  contain.
- The receipt binds the result digest of the fixed canonical encoding, the
  rule id `tensor-lens/structural/2` (stored as its digest), channel
  `Derived`, the view grade and an explicit residue naming scope (and
  truncation, when degraded).
- Grade is E2 unless an included edge is corroborated by an accepted E3
  binding or an included field carries E3 evidence, in which case it is E3.
  Caching or repeating a view cannot raise it.
- A `Capsule` is reusable only while `epoch <= expires_epoch` and the current
  dependency fingerprint equals `lease.frontier`. `spend` refuses to exceed
  the remaining grant. `ambiguous()` reports that the caller must resolve
  ambiguity before mutating; the capsule itself performs no mutation.

## Error model

`LensError` is the only failure type: `MissingName` when no definition has the
requested name, `BudgetExceeded` when exact mode cannot fit the node budget,
`TokenBudgetExceeded` when the plan estimate exceeds the token budget. The
crate returns no partial view on error.

Capsule operations return `bool` instead of errors: `valid` false for a moved
frontier or expired epoch, `authorize`/`spend` false for insufficient fuel.
Persistent storage, commit and cache failures belong to the layers that own
them.

## Determinism

For identical workspace facts, lens, name, budget and mode, plans, views,
ordering, holograms, receipts and capsule decisions are identical. Ordering
comes from `BTreeMap`/sorted vectors, never hash iteration. No clock, RNG or
ambient state participates. Estimated bytes/tokens are arithmetic on recorded
fact lengths, not measurements.

## Fuel, cancellation and call boundary

Every operation is a synchronous, caller-owned call: no thread, timer, watcher,
server or background task exists. Budgets (`Budget`, `Fuel`) bound result
shape, not CPU time; the caller owns any outer deadline. `Lens::plan` does no
view construction, so a refusal or grade question can be answered without
materializing nodes or edges. Each `materialize` reads directly from the
workspace for matched definitions and retains nothing between calls.

## Unsafe boundary

`#![forbid(unsafe_code)]`.

## Feature flags

None.

## Tests

`crates/tensor-lens/tests/lens.rs` builds real workspaces with the dev
dependency on `tensor-syntax`:

- `call_lens_returns_a_receipt_bound_to_the_workspace`
- `lens_limits_are_explicit`
- `e3_bindings_raise_the_view_fidelity`
- `degrade_truncates_and_names_the_omission`
- `plan_reports_the_exact_requirement_before_materializing`
- `dataflow_lens_reads_bind_edges_from_the_relation_store`
- `observer_capsule_lease_tracks_frontier_and_epoch`
- `effect_and_security_lenses_filter_the_field_plane`
- `architecture_groups_files_and_polyglot_filters_same_language_calls`
- `polyglot_keeps_cross_file_cross_language_calls`
- `token_budget_rejects_under_plan_and_accepts_exact_fit_for_fields_and_calls`
- `many_same_named_definitions_with_adapter_bindings_attribute_every_call_once`
- `mixed_evidence_duplicate_relations_keep_last_inserted_edge`

Caller surfaces are covered elsewhere: `crates/tensor-codemode/tests/codemode.rs`
(`lens_op_returns_a_view_with_a_checkable_receipt`,
`capsule_fuel_and_numeric_fields_report_what_was_granted`),
`crates/tensor-codemode/tests/core_session.rs` (cached lens reuse and capsule
validity across rename/ingest) and `crates/tensor-node/tests/node_core.js`
(`lensView` / `capsuleView`).

## Status and limits

- The eight lens families are implemented over structural facts and the field
  plane. No type, effect or runtime semantics are derived.
- Cross-file call edges appear only when an E3 adapter binding was ingested
  into the workspace; the structural relation layer itself resolves within one
  file.
- `Effect` and `Security` return only fields that carry an `effect` or `trust`
  key; without adapter evidence those views are empty for the named
  definitions.
- The token estimate is `bytes / 4`, not a tokenizer's count. `estimated_bytes`
  is a heuristic over path/name/key/value lengths with a fixed per-record
  overhead; module rows are not priced.
- No persisted capsule, no intent/history lens family, no GPU or scan
  strategy, and no observer publication protocol beyond the local lease.
- Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
