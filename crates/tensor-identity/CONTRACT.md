# tensor-identity contract

## Purpose and layer

L7. `tensor-identity` consumes one parsed tree and records graded structural facts: definition orbits, worldlines, reference sites and the BIND and INVOKE families. An identity claim retains its evidence grade; structural proximity is not external corroboration.

Dependencies, exactly as declared in `Cargo.toml`:

- `tensor-syntax` (`default-features = false`): the public `Language`, `Tree`
  and `Tag` surface. The crate never reaches into `tensor-engine` internals.
- `tensor-digest`: SHA-256 for source, snapshot and language identity.
- `tensor-vault`: immutable snapshot publication (`put`, `get`, `contains`).

Callers today: `tensor-index` (workspace files), `tensor-relation` (edges and
field planes), `tensor-receipt` (identity receipts), `tensor-adapter`
(corroboration requests), `tensor-cache`, `tensor-lens`, `tensor-codemode` and
the dev-only `tensor-measure` harness.

Language participation is data. A language ships a `tags` query pack; adding a
language costs zero lines here. No language name, grammar path or node-kind
string appears in this crate, and no branch may be added for one.

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | crate docs, re-exports, `#![forbid(unsafe_code)]` |
| `src/index.rs` | `Index`, `BuildError`, `Rename`/`Split`/`Merge`, continuity, `language_identity` |
| `src/orbit.rs` | `OrbitId`, `Orbit`, `Event`, `Worldline`, `Ambiguity` |
| `src/evidence.rs` | `Grade`, `Channel`, `Evidence` |
| `src/reference.rs` | `Reference` (structural reference site) |
| `src/relation.rs` | `Family` (`Bind`, `Invoke`), `Relation` |
| `src/binding.rs` | `ExternalBinding`, `Corroboration`, `BindingRefusal`, `BindingReport`, `Index::corroborate` |
| `src/field.rs` | `ExternalField`, `CorroboratedField`, `FieldRefusal`, `FieldReport`, `Index::corroborate_fields` |
| `src/codec.rs` | canonical snapshot v9, `Index::encode` / `encoded_len` / `hash_canonical` / `decode`, `DecodeError`, `wire` cursor/writers |
| `src/root.rs` | `SavedRoot`, `RootError`, `Index::bytes` / `digest` / `save` / `open` |
| `src/intern.rs` | per-build string interner |
| `src/bin/identity-reopen.rs` | separate-process reopen check used by tests |

## Public surface

Identity:

- `Grade`: `E0`..`E5`, ordered and monotone (`label()`, `join()` max,
  `to_byte()`, `from_byte()`).
- `Channel`: `Imported`, `Declared`, `Derived`, `EngineProposed`,
  `Transplanted`, `FossilTrusted` (`to_byte()`, `from_byte()`).
- `Evidence`: grade + channel + byte span; constructors `from_parts`,
  `structural` (E1/Derived), `scoped` (E2/Derived), `imported` (E3/Imported).
- `OrbitId` (128-bit `u128`): `bits`, `from_bits`, `birth(parts)` (FNV-1a over
  role/position parts), `Display` as 32 hex digits.
- `Orbit`: `id`, `kind`, `name`, `scope`, `slot`, `name_span`, `span`,
  `evidence`.
- `Event`: `Birth`, `Continue`, `Rename`, `Move`, `Split`, `Merge`, `Retire`,
  `Ambiguous` (`to_byte()`, `from_byte()`).
- `Worldline`: `id`, `events`.
- `Ambiguity`: `name`, `scope`, `span`, `candidates`.

Facts and edits:

- `Reference`: `kind`, `name`, `scope`, `span`, `name_span`.
- `Family`: `Bind` and `Invoke`. `Relation`: `family`, `target`,
  `source`, `name`, `span`, `name_span`, `evidence`.
- `Rename { from, to }`, `Split { from, into }`, `Merge { from, to }`.
- `BuildError`: `Tags(TagsError)`, `InvalidRename`, `LanguageMismatch`,
  `InvalidEdit`.

Building and continuity:

- `Index::build(file, tree, source)`: first epoch (epoch 0).
- `Index::continue_from(old, file, tree, source)`: structural matching only.
- `Index::continue_with_renames(.., renames)`: explicit renames plus matching.
- `Index::continue_with_edits(.., renames, splits, merges)`: all explicit
  records plus matching; the epoch rises by one.
- `language_identity(language)`: artifact digest, else prepared-behavior
  identity, else `[0; 32]`; query packs are covered by the artifact digest.

Accessors: `file`, `epoch`, `language`, `language_digest`, `source_digest`,
`source_len`, `source`, `orbits`, `retired`, `relations`, `references`,
`worldlines`, `ambiguities`.

External evidence:

- `ExternalBinding { adapter, name, span, target }` and
  `Index::corroborate(source, adapter, records) -> BindingReport`.
- `ExternalField { adapter, name, span, key, value }` and
  `Index::corroborate_fields(source, adapter, records) -> FieldReport`.
- Accepted records: `Corroboration`, `CorroboratedField`, both E3/`Imported`.
  Refusals are returned per record index; a valid record in a bad batch is kept.

Persistence: `Index::encode`, `encoded_len`, `hash_canonical`, `decode`
(`DecodeError`), `bytes`, `digest`,
`save(dir) -> SavedRoot`, `open(dir, digest)` (`RootError`), and shared
`wire::{Cursor, count, put_*}` helpers used by higher-layer snapshot codecs.

## Invariants

- A tags capture proves grammar shape and a role, never type, effect, binding
  resolution or authoritative semantics. Structural facts stop at E2.
- Birth ids come from structural parts only: file path, structural address
  (role suffixes and sibling ordinals), role and name. They never come from
  source bytes or a bare name. A repeated key inside one build is disambiguated
  with an ascending counter rather than by reaching into content.
- A structural key match requires exactly one unused candidate. Zero candidates
  is a birth; more than one is an `Ambiguity` and assigns no identity.
- Continuity order is fixed: explicit renames, then explicit splits/merges, then
  global phase 1 (kind + scope + name), then global phase 2 (kind + name across
  scopes). Phases are global, not per-definition source order, so an inserted
  definition cannot steal an existing identity from a later exact match.
- Retired worldlines are carried forward unchanged; only live old ids are
  re-emitted with the new epoch's event. No event is appended after `Retire`.
- Explicit records are validated before matching. Duplicate targets, duplicate
  old identities, a target already matched, or an identity used by two records
  fail with `InvalidRename` / `InvalidEdit`.
- A reference resolves only when its name matches definitions in its own or an
  ancestor scope and exactly one definition sits at the nearest such scope.
  `Relation::source` is the smallest enclosing definition orbit, or `None` for a
  file-root expression.
- External records cannot invent syntax. Acceptance requires the index's exact
  source digest, a reference span whose bytes equal the claimed name, a
  declaration span inside a known orbit of that name, and a structural relation
  (or ambiguity) at that reference span that selects that candidate. A
  structural relation naming a different orbit is `TargetConflict`.
- An adapter may corroborate a structural key but not rewrite it: a disagreeing
  `name`, `kind`, `scope` or `file` value is `StructuralConflict`.
- Snapshot format v9 stores language name and digest, file, exact source bytes,
  digest and length, epoch, references, graded facts, both spans per orbit and
  the explicit retired set. Equal indexes encode identically.

## Error model

- `BuildError`: `Tags` (no usable pack, or a query failure), `InvalidRename`,
  `LanguageMismatch` (different language or grammar artifact), `InvalidEdit`.
- `DecodeError`: carries byte offset and reason. Refuses truncation, unknown
  tags/enums, out-of-range or uncontained spans, names that disagree with source
  bytes, dangling relations, duplicate or noncanonical facts, trailing bytes and
  malformed worldlines (repeated birth, or events after retirement). Older
  formats are refused, not reinterpreted.
- `RootError`: `Io`, `DigestMismatch`, `Corrupt(DecodeError)`.
- `BindingRefusal`: `SourceMismatch`, `BadReferenceSpan`, `BadTargetSpan`,
  `NameMismatch`, `UnknownDefinition`, `AmbiguousDefinition`, `TargetConflict`,
  `NoStructuralCandidate`, `AmbiguousCandidate`, `AdapterMismatch`.
- `FieldRefusal`: `SourceMismatch`, `BadSpan`, `NameMismatch`,
  `UnknownDefinition`, `AmbiguousDefinition`, `BadKey`, `BadValue`,
  `StructuralConflict`, `AdapterMismatch`.

Ambiguity is product state, not an exception and not permission to choose a
candidate. A batch whose source digest differs refuses every record with
`SourceMismatch` rather than partially applying.

## Determinism class

Deterministic for the same language artifact, source, tags data and explicit
mediation records: orbits, events, relations and canonical bytes are identical
across runs and platforms. Interner growth order does not leak into output.

Not deterministic by construction: external evidence, which is whatever the
adapter returned for that call. It is recorded, never recomputed or assumed
stable, and belongs to one epoch.

`OrbitId` is a stable structural hash, not a global uniqueness proof: it names
"this definition at this path and position", not a semantic entity. Two runs that
produce the same structural key produce the same id; renamed or moved
definitions keep their id only through the mediation rules above.

## Fuel, cancellation and call boundary

Building or continuing an index is one synchronous caller-owned call over an
already-completed tree. Snapshot `save`/`open` perform synchronous I/O. The
crate owns no fuel counter, deadline, watcher, thread or retry loop. A caller
that needs a deadline must include index construction and snapshot I/O inside
that outer budget; there is no partial result to resume and no cancellation
point inside the call.

## Unsafe boundary

`#![forbid(unsafe_code)]` at the crate root. There are no unsafe leaves and no
raw-pointer or layout tricks to audit.

## Feature flags

None. All dependencies are mandatory; the crate has no `default-features = true`
surface of its own.

## Tests

`crates/tensor-identity/tests/identity.rs` (one file, named integration cases):

- `definitions_and_calls_are_structural_evidence_not_resolution`
- `a_renamed_definition_keeps_its_orbit`
- `explicit_split_continues_the_first_target_and_births_the_rest`
- `explicit_merge_continues_the_first_identity_and_retires_the_rest`
- `conflicting_split_and_merge_records_fail_closed`
- `retired_worldlines_survive_later_epochs`
- `a_rename_without_an_edit_record_is_ambiguous_not_guessed`
- `continuity_refuses_a_different_language_or_grammar`
- `an_inserted_definition_does_not_steal_an_existing_identity`
- `moved_definitions_keep_their_orbits`
- `a_language_without_a_pack_refuses_instead_of_indexing_nothing`
- `duplicate_names_stay_ambiguous_instead_of_guessing`
- `snapshots_round_trip_with_identity_and_provenance`
- `corrupt_roots_fail_closed_without_touching_committed_roots`
- `a_committed_root_reopens_in_a_separate_process` (uses `src/bin/identity-reopen.rs`)
- `unresolved_references_survive_the_index`
- `external_bindings_corroborate_structure_at_e3_or_refuse`
- `an_external_binding_resolves_an_ambiguity_without_erasing_it`
- `every_shipped_tags_pack_indexes_without_language_dispatch` (data-driven sweep
  over the first input of every shipped tags pack)
- `external_fields_require_a_known_definition`
- `decode_rejects_a_dangling_relation_target`
- `decode_rejects_a_worldline_that_does_not_start_with_birth`
- `decode_rejects_a_live_orbit_without_a_worldline`
- `decode_rejects_repeated_birth_and_events_after_retire`
- `decode_rejects_empty_or_duplicate_ambiguity_candidates`
- `decode_rejects_name_bytes_that_disagree_with_the_name_span`
- `decode_rejects_a_name_span_outside_its_role_span`
- `hash_canonical_and_encoded_len_match_encode_exactly`
- `equal_span_definitions_attribute_inner_reference_to_lowest_index_orbit`

## Status and limits

Implemented: structural derivation from tags packs, orbit identity, worldlines
with explicit mediated edits, BIND/INVOKE relations, E3 corroboration and fields,
canonical v9 snapshot with digest-verified reopen.

Not implemented, therefore not claimed:

- Name binding, type inference, effect or value-flow analysis; E2 means shape.
- Cross-file identity, imports, module resolution or re-exports.
- Clone, translate or resurrect continuity events.
- Any language-specific recovery or name-resolution rule, and no write authority
  that a language merely because its syntax parses.
- Generalization of adapter acceptance beyond the named adapter and environment
  that produced the records.
- Any latency claim. No measurement is attached to this crate's contract.

Persistence is a single-file content-addressed snapshot, not the L0 vault/epoch
publication path; multi-segment, crash-during-commit and root-DAG claims belong
to `tensor-epoch`. Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
