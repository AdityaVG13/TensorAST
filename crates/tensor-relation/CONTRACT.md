# tensor-relation contract

## Purpose and layer

L9. `tensor-relation` projects the workspace into graded binary edges, fields and scoped absence records. Queries and contractions consume that store under their budget. A missing edge without a completeness scope is not proof of absence.

There are no hyperedges and no second relation store. One `RelationStore` per
workspace snapshot is the contract.

Dependencies, exactly as declared in `Cargo.toml`:

- `tensor-identity`: `Evidence`, `OrbitId`, `Family`, `Relation`, `sha256`.
- `tensor-index`: `Workspace`, `File`, orbits, bindings and fields.
- `tensor-digest`: re-exported SHA-256 for snapshot names.
- `tensor-vault`: immutable snapshot publication (`save` / `open`).
- dev-only: `tensor-syntax`, used by tests to build real language handles.

Caller today: the dev-only `tensor-measure` harness. `tensor-lens` reads
workspace facts directly and does not use this store.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `#![forbid(unsafe_code)]`, public re-exports, `RelationStore::from_workspace` materialization, `join`, `absence_proofs` |
| `src/model.rs` | `SCHEMA_VERSION` (`2`), `SCHEMA`, `SCHEMA_DIGEST`, `Family`, edge/family constants, `Edge`, `FieldValue`, `Scope`, `Absence`, `AbsenceProof`, `RelationStore`, string interners |
| `src/algebra.rs` | `Semiring`, built-in algebras (`Counting`..`Temporal`), `Contraction`, `EdgeId` |
| `src/persistence.rs` | canonical snapshot v2 (`TARL`), `SavedRelation`, `RelationRootError`, `encode` / `decode` / `save` / `open` |

## Public surface

Schema:

- `SCHEMA_VERSION` (`2`), `SCHEMA` (canonical text), `SCHEMA_DIGEST` (frozen
  array), `schema_digest()` (recomputes it).
- `Family = Arc<str>`; family labels `BIND` (`"bind"`), `INVOKE` (`"invoke"`),
  `CANDIDATE` (`"candidate"`), and the named anti-relations
  `NO_EXTERNAL_CALLER`, `NO_PATH`, `NO_MUTATION_AFTER`, `NO_BLOCKING_EFFECT`,
  `NO_PUBLIC_BREAK`. A new family is a new string; no core branch is needed.

Values:

- `Edge`: `source: Option<OrbitId>`, `target`, `family`, `evidence`, `span`,
  `group: Option<u32>`, `uncertain`.
- `FieldValue`: `new(orbit, key, value, evidence)`, accessors `orbit`, `key`,
  `value`, `evidence`.
- `Scope::new(name, covered, complete)`, `name`, `covered` (`BTreeSet`),
  `complete`.
- `Absence`: `family`, `denied` (the positive family being denied, optional),
  `scope`, `evidence`.
- `AbsenceProof`: `orbit`, `scope`, `evidence`, `structural` (the orbit's
  `kind`/`scope`/`name`/`file` rows), `holds`.

Store:

- `RelationStore::from_workspace(&Workspace)`: one canonical store.
- Reads: `edges()`, `fields()`, `edges_from(source, Option<&str>)`,
  `edges_to(target, Option<&str>)`, `join(first, second)`, `group(id)`,
  `field(orbit, key)`, `with_field(key, value)`.
- Writes: `set_field(FieldValue)`, `declare_absence(...)`.
- Absences: `absences()`, `absences_named(family)`, `is_global_absence(&a)`,
  `absence_proofs(&a)`.
- Algebra: `contract(source, target, max_edges, &semiring) -> Contraction<W>`.
- Persistence: `encode`, `digest`, `decode`, `save(dir) -> SavedRelation`,
  `open(dir, digest)`; `SavedRelation::path`/`digest`; `RelationRootError`.

Algebra (`src/algebra.rs`): `Semiring` (associative `add`/`mul`, identities,
`edge` mapping), `EdgeId`, `Counting`, `Reachability`, `ShortestPath`,
`Witness`, `Set`, `Provenance`, `MinPlus<F>`, `MaxMin<F>`, `Probability<F>`,
`Temporal<F>`, and `Contraction { weight(), basis(), truncated() }`.

## Invariants

- Edges come only from identity-layer facts, in four shapes: a structural
  `Bind`/`Invoke` relation (selected, `uncertain: false`), an ambiguity
  candidate (family `candidate`, grouped, `uncertain: true`), an accepted E3
  binding (imported evidence; family from the selected structural relation, or
  `candidate`/uncertain when the adapter resolved an ambiguity), and nothing
  else. A file-root expression keeps `source: None` and cannot join.
- Deduplication is by canonical edge key; on collision the last inserted edge
  wins, which keeps the strongest provenance for the same (source, target,
  family, group, uncertainty) tuple.
- Candidate and uncertain edges never become proof: `join`, absence
  contradiction and every contraction ignore them.
- Field planes hold one value per `(orbit, key)`. Identical values keep the
  strongest evidence; conflicting values resolve to the stronger grade, then
  canonical value order, so the store round-trips deterministically.
- Structural keys (`kind`, `scope`, `name`, `file`) are corroborated, never
  rewritten. A conflicting adapter value is refused at identity ingestion and
  skipped again at materialization as defense in depth; E2 truth is never
  replaced by an E3 assertion.
- An absence is meaningful only inside its declared `Scope`. `complete: false`
  keeps it partial. `is_global_absence` requires a complete scope and holds only
  when every covered orbit has all four structural fields and no contradiction.
- `denied` names the positive family the anti-relation denies
  (`NO_EXTERNAL_CALLER` denies `INVOKE`), so it is tested against real edges
  rather than its own label. A selected edge contradicts only when it targets a
  covered orbit from outside the scope; an outgoing call made by the covered
  definition does not. Any uncertain edge touching a covered orbit contradicts.
  Without `denied`, the older same-family reading applies.
- Global absence is never inferred from missing edges.
- Edges are stored in canonical key order `(source, target, family, group,
  uncertain)`, so `edges_from` binary-searches a contiguous source range. A
  derived `by_target` index (target, family, source, group, flag) backs
  `edges_to`; `join` walks first-hop source ranges instead of the whole list.
  The derived index is excluded from equality.
- `contract` folds paths by dynamic programming over selected edges with an
  explicit `max_edges`; the empty path contributes when `source == target`;
  cycles terminate at the limit and `truncated()` reports whether more edges
  remained. Every result keeps the inspected `basis` (sorted, unique, with
  evidence), so a scalar or ranking is traceable.
- Contractions never invent confidence: weighted algebras take caller
  cost/capacity/weight functions and are not calibrated probabilities.
- The snapshot covers the frozen schema version and digest, edges, fields and
  absences. Decode refuses schema version or digest drift, truncation, trailing
  bytes, unknown flags/enums, duplicate or noncanonical edges/fields/covered
  identities and reversed evidence spans. Decode interns borrowed strings, so a
  snapshot does not allocate one box per repeated family, key or value. Orbit
  ids are not resolved against a workspace: a store is self-contained and makes
  no claim about a workspace it does not carry.

## Error model

- `RelationRootError`: `Io`, `DigestMismatch`, `Decode(&'static str)` for
  malformed or schema-incompatible bytes.
- Store construction is infallible: it consumes an already-validated workspace
  and cannot manufacture an edge from invalid facts.
- Absence and contradiction APIs return explicit booleans/proofs; missing
  evidence is never reported as falsity.
- Truncation is part of a `Contraction` result, not an error; callers must keep
  and report it.
- Semiring weights and rankings are computational results, never evidence
  upgrades.

## Determinism class

Deterministic for the same workspace facts and declared updates: edge order,
field order, absence order, joins, absence proofs, schema identity and canonical
bytes. Traversal and tie behavior are fixed per algebra.

Not deterministic by construction: nothing here reads a clock, random source,
network or platform layout. Probability-like weights are derived numbers, not
measured truth unless a caller measured them.

## Fuel, cancellation and call boundary

Materialization, joins and contractions are synchronous caller-owned calls.
`contract` is the only operation with bounded fuel (`max_edges`), and it reports
whether the bound stopped a longer walk. There is no watcher, thread, retry loop
or background work, and no resumable partial result. Persistence is synchronous
I/O inside the calling frame. A caller with a deadline must include the whole
derivation and any I/O in that outer budget.

## Unsafe boundary

`#![forbid(unsafe_code)]` at the crate root. No `unsafe` code is used and none is needed; strings are interned with
`Arc<str>` under safe ownership.

## Feature flags

None.

## Tests

`crates/tensor-relation/tests/relations.rs`:

- `relation_snapshots_round_trip_and_fail_closed`
- `malformed_relation_snapshots_fail_closed`
- `short_absences_round_trip_through_canonical_bytes`
- `duplicate_covered_identities_are_refused`
- `semantic_fields_can_be_inserted_with_evidence`
- `named_anti_relation_families_are_exported`
- `the_relation_schema_is_frozen_and_digested`
- `call_edges_name_both_orbits`
- `two_hop_join_is_deterministic_and_selected_only`
- `one_substrate_contracts_under_several_algebras`
- `weighted_algebras_use_caller_weights`
- `algebra_excludes_uncertain_candidate_edges`
- `ambiguity_candidates_stay_in_groups`
- `candidate_groups_do_not_collide_across_files`
- `cross_file_e3_binding_becomes_an_imported_edge`
- `field_planes_and_scoped_absence_are_explicit`
- `absence_names_the_family_it_denies`
- `adapter_fields_populate_the_semantic_plane`
- `outgoing_calls_do_not_contradict_no_external_caller`
- `duplicate_field_keys_are_refused`
- `noncanonical_order_is_refused`
- `duplicate_edges_are_refused`

## Status and limits

Implemented: binary materialization from a workspace, candidate grouping,
deterministic joins, field planes with evidence resolution, scoped absences with
per-orbit proofs, ten built-in contraction algebras, and canonical v2 snapshot
with digest-verified reopen.

Not implemented, therefore not claimed:

- Hyperrelations or N-ary relation authority; the Stage 2 N-ary advantage was
  killed.
- Compiler-grade name resolution, arbitrary semantic predicates, type
  inference, effects or value-flow beyond adapter-supplied E3 rows.
- Multi-valued field planes: one value per `(orbit, key)`.
- Automatic truth discovery or confidence calibration.
- A performance or latency advantage. Acceptance covers the binary-edge scope, not a faster N-ary store. Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
