# tensor-cache contract

## Purpose and layer

L12. `Cache` retains a lens result only while its request, dependency fingerprint and lookup horizon remain valid. It indexes dependencies for invalidation and records negative results and measured latencies. Retaining a view is an optimization; it cannot change the answer.

The cache is an ordinary in-memory structure owned by a caller or core session.
It is not a parser shortcut, a persistent store or a coherence protocol.

Who calls it: `tensor-codemode`'s core session (which owns one `Cache` and
serves `lens` calls from it) and `tensor-measure`'s diagnostics.

Cargo dependencies: `tensor-index` (`Workspace`), `tensor-lens` (`Lens`,
`LensError`, `View`), `tensor-receipt` (`Receipt`), `tensor-identity` (`Grade`,
`Channel`) and `tensor-digest` (`sha256`, used for a negative result digest).
`tensor-syntax` is a dev-dependency for real workspaces in tests.

## Module map

- [`src/lib.rs`](src/lib.rs): complete in-memory horizon cache (`Key`, `Boundary`, `Horizon`, `Stats`, `Cache`, inverted file-dependency index, `MissingName` negative receipts, and 4096-entry latency ring buffer).

## Public surface

From [`src/lib.rs`](src/lib.rs):

- `Key { lens, name, budget }`: request key; ordered so it can key a
  `BTreeMap`.
- `Boundary`: the paths and content digests one cached view read, plus the
  receipt frontier (`Boundary::{entries, frontier, within}`).
- `Horizon`: `BTreeMap<Box<str>, [u8; 32]>`, a workspace's observed file-digest
  map.
- `Stats { hits, misses }`.
- `Cache::{new, with_capacity, get_or_materialize, promote, promotion_score,
  invalidate, invalidate_changed, dependents, reuse_quotient, boundary,
  horizon, stats, len, is_empty, negative_receipt, record_latency,
  latency_q99}`.

`boundary` and `horizon` are methods; `boundary` takes the workspace and a key,
`horizon` is an associated function over a workspace. Private helpers (`Entry`,
`Negative`, `remove`, `evict`) are not part of the surface.

Lookup semantics:

- A negative receipt is checked first. It matches only when its stored
  frontier equals the current full `Workspace::fingerprint`; the negative is
  consumed by the check either way. A matching negative is a receipted hit and
  returns `Err(LensError::MissingName)` with `Stats::hits` incremented.
- A positive entry is a hit only when both hold: the fingerprint of the
  recorded dependency paths equals the view's receipt frontier, and the current
  definition paths for the requested name equal the paths recorded on the
  view's nodes. The second check closes the open-world gap where an unread file
  adds or removes a same-named definition.
- Anything else removes the entry and calls `Lens::materialize`. A
  `MissingName` result stores a negative receipt (`frontier =
  Workspace::fingerprint()`, no rules, E2, `Derived`,
  `result = sha256(name)`, residue "no definition with this name").
  Other lens errors propagate unchanged and store nothing.
- An inserted tile records its dependency paths in the inverted index so
  `invalidate_changed` costs O(changed files + dependent tiles). `dependents`
  reports the number of tiles attached to one path. Removal drops empty index
  entries.

Retention and accounting:

- `with_capacity(n)` sets a tile ceiling. After each insert, the tile with the
  lowest reuse count is removed (ties by `Key` order) until the ceiling holds.
  Reuse counts saturate rather than wrapping.
- `promote(key)` increments a tile's reuse count explicitly; `promotion_score`
  reports it. A hit also increments it.
- `invalidate(frontier)` removes every view built at that receipt frontier and
  every negative receipt at that frontier.
- `invalidate_changed(before, after)` uses `Workspace::changed_files` (paths
  whose digest differs, plus added and removed paths) to remove only tiles in
  the inverted index, then clears all negative receipts because a new or
  changed file could satisfy any missing name.
- `boundary` returns the recorded paths with their current digests
  (`[0; 32]` when a recorded path is no longer in the workspace) and the stored
  receipt frontier. `Boundary::within(horizon)` is true only when every
  recorded path has the same digest in the horizon.
- `reuse_quotient()` is `hits / requests` over this instance, `0.0` with no
  requests. `record_latency(micros)` appends to a 4096-entry FIFO ring;
  `latency_q99()` is the nearest-rank 99th percentile of that ring in
  microseconds, or `None` when empty.

## Invariants

- A hit is the same `View` that materialization would produce for the same
  lens, name, budget and workspace facts; the cache never edits a view.
- Validation is exact at file granularity: dependency fingerprint equality
  plus definition-path equality. Unrelated file changes keep a view valid; a
  dependency change is a miss.
- Caching cannot raise fidelity: receipts, residues, holograms and grades are
  stored and returned unchanged.
- Eviction and promotion change retention only, never lens semantics.
- The tile index is an optimization. Read-time validation is the correctness
  gate, so a stale proactive entry can never be returned as valid.
- `Stats` and `reuse_quotient` describe this instance's request sequence only.

## Error model

`LensError` from materialization propagates unchanged; a failed materialization
never becomes a successful cached view. A missing name is recorded as an
inspectable `Receipt` and returned as `MissingName`, not as an empty view.
There is no decode or corruption model because nothing is persisted; workspace
and storage errors belong to their owning layers.

## Determinism

For the same workspace history, request sequence and capacity policy, returned
views and hit/miss counts are deterministic. `BTreeMap`/`BTreeSet` ordering
replaces hash iteration. Latency values are wall-clock observations of one
machine and run, never deterministic outputs.

## Fuel, cancellation and call boundary

Every operation is a synchronous call taking `&self`/`&mut self`; there is no
watcher, timer, eviction thread, deferred refresh or background invalidation.
Materialization inherits the lens node budget and the caller's outer deadline.
`Instant` is used only to record a request latency. The cache is not shared
across threads by this crate; the caller decides ownership.

## Unsafe boundary

`#![forbid(unsafe_code)]`.

## Feature flags

None.

## Tests

`crates/tensor-cache/tests/cache.rs`:

- `dependency_fingerprints_keep_unrelated_views_valid`
- `inverted_tile_index_evicts_only_dependent_views`
- `promotion_estimator_evicts_the_coldest_tile`
- `boundary_capsule_matches_the_workspace_horizon`
- `missing_name_is_receipted_and_reused_until_the_horizon_changes`
- `latency_q99_reports_the_recorded_tail`

`crates/tensor-codemode/tests/core_session.rs` exercises a real lens request
through the core session and asserts the repeated call returns the same cached
view.

## Status and limits

- In-memory and call-scoped. No persistence, crash recovery, distributed
  coherence, stale-while-revalidate or parser cache.
- `invalidate_changed` is advisory for positives (it only knows recorded
  dependencies) and deliberately conservative for negatives (clears all).
- A negative receipt is valid only at the exact full-workspace fingerprint it
  was recorded at, so any workspace change is a miss for that name.
- Latency Q99 is this instance's request tail, not a workload distribution and
  not the release p100 gate.
- One `Cache` serves one owner's request sequence; concurrent access requires
  external synchronization.
- Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
