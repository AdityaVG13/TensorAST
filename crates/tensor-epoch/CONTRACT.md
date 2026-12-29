# tensor-epoch contract

## Purpose and layer

L0. `tensor-epoch` publishes a single immutable manifest and its two ordered catalogs through `CURRENT`. The vault stores the bytes; this layer checks their completeness and guards the transition against an unexpected parent. Recovery of a damaged pointer is explicit.

Dependencies, exactly as declared in `Cargo.toml`:

- `tensor-digest`: the single SHA-256 implementation.
- `tensor-vault`: `BlobId`, `Vault::put`, `Vault::get`.

No other crate. The crate never parses syntax, never reads a workspace and
never decides what a root means; it stores bytes the caller already produced.

Callers today: `tensor-codemode` (`src/core.rs`) commits and reopens
workspaces beneath an epoch root, and `crates/tensor-epoch/tests/epoch.rs`
plus `examples/storage.rs` drive the API directly. Nothing below L0 uses it,
because it is the bottom of the semantic stack.

The store is one caller-owned directory:

```
<dir>/vault/                  member blobs, named by 64-char lowercase hex
<dir>/CURRENT                 `<root id> <journal position> <check>`, newline terminated
<dir>/JOURNAL                 published root ids, newline terminated, append-only
<dir>/LEASE                   advisory lock target (empty marker)
<dir>/.tmp-<pid>-<n>          transient pointer temp, renamed onto CURRENT
```

## Module map

- [`src/lib.rs`](src/lib.rs): complete epoch publisher and recovery engine (`EpochId`, `Catalog`, `EpochRoot`, `EpochStore`, `Recovery`, `Audit`, `RootError`, `TEER` v2 manifest codec, `TCAT` v1 catalog codec, advisory `LEASE` locking, atomic `CURRENT` rename, `JOURNAL` append).

## Public surface

Identity and values:

- `EpochId`: a root manifest's content address (`bytes`, `from_bytes`, `hex`, `Display`, `From<BlobId>` / `From<EpochId>` for `BlobId`).
- `Catalog`: ordered, duplicate-free `BlobId` list (`new` refusing duplicates, `members`, `len`, `is_empty`, `encode`, `decode`, `digest`).
- `EpochRoot`: `new(parent, vault_root, segment_catalog, pack_catalog, receipts)`, accessors `parent`, `vault_root`, `segment_catalog`, `pack_catalog`, `receipts`, plus `encode`, `decode`, `digest`.
- `Recovery { id, root, current, superseded }`: the newest readable root and whether `CURRENT` already names it.
- `Audit { roots, unreadable, forks, dangling, discontinuities, current, current_journaled, later }`: includes `is_chain()`, the single-root chain proof over the journal.

Publisher:

- `EpochStore::new(dir)` creates the directory and the vault.
- `vault()` exposes the backing vault.
- `current()` reads the pointer (`Ok(None)` when absent).
- `root(parent, vault_root, segments, packs, receipts)` stores both catalogs and
  returns the manifest that names them.
- `verify(&root)` decodes both catalogs and reads and hashes every named blob,
  including the vault and receipt roots.
- `load(id)` decodes the manifest and runs `verify`.
- `stage(&root)` writes the manifest to the vault without moving `CURRENT`.
- `publish(id, expected)` takes the lease, re-checks the parent, atomically
  replaces `CURRENT` with the root and the journal length (where the root's
  own journal line will begin), then appends to `JOURNAL` best-effort. When
  the journal length cannot be read, or `JOURNAL` is not a regular file, it
  refuses before the rename: such a pointer could not be ordered.
- `commit(&root, expected)` = `stage` + `publish`, returning the root id.
- `head()` returns the id of the newest publication: `CURRENT`, or the last
  root journaled at or after its position. It does not load the root, so a
  damaged head is reported to whoever loads it and never replaced by an older
  root. A line that names no stored manifest is skipped while `CURRENT` is
  intact. With a corrupt `CURRENT` it returns the root `recover()` finds, and
  refuses when that would step back past a journaled or partly named root.
- `commit_recovered(&root, expected)` compares against `head()` under the same
  lease as publication. It requires a readable journal when present and writes
  only the new child. A damaged parent does not refuse the child. `commit`
  retains its raw pointer comparison for callers that manage recovery
  themselves.
- `recover()` returns the newest readable root journaled at or after
  `CURRENT`'s journal position (a power loss can undo a rename while its synced
  journal line survives), else the current root, else the newest journal
  entry that still loads. A root published again later is ordered by its new
  line. A corrupt `CURRENT` keeps evidence in its leading hex digits.
  Sixteen or more (64 bits) identify the one intact root they begin, which is
  recovered even when the journal missed that publish. Fewer could match by
  chance, so they only guard the fallback: when they match an intact root the
  journal does not record, recovery fails closed instead of rolling that root
  back. A corrupt pointer that identifies a journaled root other than the
  newest readable one is refused too: its journal position is lost, so it may
  predate that publication or republish it. One case stays open: a root
  published again whose journal append failed, with its pointer later cut
  below sixteen digits, cannot be told apart from its earlier publication.
- `repair()` republishes the recovered root under the lease. It
  recovers again under the lease and yields `Conflict` when the pointer or the
  recovered root changed since the first look, so a root a concurrent publisher
  journaled in between is never rolled back.
- `audit()` reports distinct journaled roots in order, unreadable entries,
  forks, dangling parents, whether `CURRENT`'s own publication is journaled,
  and the roots journaled after it (`later`).

Constants: `JOURNAL_FILE` (`"JOURNAL"`), `LEASE_FILE` (`"LEASE"`).

## On-disk formats

Manifest (magic `TEER`, version `2`, flags `u16 = 0`):
parent flag byte (`0` none, `1` + 32-byte id), `vault_root`, segment catalog
id, pack catalog id, receipt root, then a SHA-256 trailer over the payload.
Decode rejects a short buffer, wrong magic, wrong version, nonzero flags, a
bad parent flag, a trailing payload and an integrity mismatch.

Catalog (magic `TCAT`, version `1`, flags `u16 = 0`): `u32` member count, then
`count × 32`-byte ids, then a SHA-256 trailer. Decode rejects a short buffer,
wrong magic/version/flags, a count larger than the remaining bytes allows, a
trailing payload, an integrity mismatch and duplicate members.

Manifest and catalog encoding is canonical: the same logical contents always
produce the same bytes, so the digest is a stable name.

## Invariants

- Root and catalog bytes are immutable and content addressed; publishing never
  rewrites a stored blob.
- Publication is one atomic rename of `CURRENT` performed while holding an
  exclusive advisory lock on `LEASE`. The expected-parent check
  compares both the manifest parent and the selected head to `expected`
  inside the lock. On Unix, publication and repair require a successful sync of the
  vault directory before replacing the pointer, including when all blobs
  already existed. The pointer directory sync is still best effort.
- A process crash before the rename leaves the previous pointer authoritative;
  a process crash after it leaves the new pointer authoritative. Readers never
  see a half-written pointer. Power loss is different: directory sync is best
  effort, so an older intact pointer can survive while the synced journal
  records a newer publication. The pointer's journal position orders the two,
  and recovery returns the newer one. A publication whose rename and journal
  line are both lost is not recoverable. Two double faults stay open: journal
  lines lost after a failed sync shift later offsets below a surviving
  pointer's position, and a damaged pointer that names an older unjournaled
  root is still taken for the newest publish the journal missed.
- `stage` verifies before it writes, so an unverifiable manifest is never
  stored as a candidate.
- `load` is all-or-nothing: bad catalogs, missing members and tampered bytes
  fail the whole load.
- `JOURNAL` is evidence, not authority. A failed append does not undo a
  published pointer; `audit().current_journaled` reports the degraded journal.
  One `write_all` may take multiple writes. A complete id without its final
  newline is readable. The next append terminates any unterminated line so
  even an incomplete id cannot hide a later root. If the publisher only has
  append access, it adds the separator unconditionally to a nonempty journal;
  readers ignore blank lines. Recovery still requires read access when it
  needs the journal.
- `Audit::is_chain` requires: no unreadable entry, no fork, no dangling parent,
  one parentless first root, each later distinct root naming its predecessor,
  `CURRENT`'s own line in the journal with no line after it, and `CURRENT`
  equal to the last distinct journaled root.
- Root ids are the SHA-256 of the encoded manifest; a root never aliases another
  root's id.
- `CURRENT` is written as 64 lowercase hex digits, a space, the decimal journal
  length, a space, 8 hex digits of the SHA-256 of the text before them, and a
  newline, or is absent. Readers accept either hex case and a missing final
  newline (the check proves the rest whole); anything else, including a check
  that does not match, is a decode error and takes the corrupt-pointer path.
- Journal appends happen under the lease after the rename, so journal line
  order is publication order and every line at or after a pointer's position
  belongs to that publication or a later one.

## Error model

`RootError`:

- `Io(io::Error)`: filesystem or vault failure.
- `Decode(&'static str)`: malformed manifest, catalog, or pointer text.
- `MissingMember(BlobId)`: a catalog or the manifest names bytes the vault does not hold.
- `DuplicateMember(BlobId)`: a catalog repeats a member (refused at construction and at decode).
- `Conflict`: the caller's expected parent no longer matches the pointer, or the manifest's declared parent differs. The caller must reopen and reconcile instead of retrying blind. From `repair`, it means `CURRENT` or the recovered root changed between the first look and the second recovery under the lease (a concurrent publish or journal append, or another repair); calling `repair` again recovers from the new state.
- `Busy`: another process holds the lease; retry policy belongs to the caller.

Journal append failure after publication is intentionally swallowed; the
published pointer stands and `audit` exposes the gap. `repair` is explicit and
can itself fail with `Conflict` or `Busy`.

`recover` and `repair` fall back only past bytes that are missing or corrupt
(`Decode`, `MissingMember`, `DuplicateMember`, or a vault digest mismatch). Any
other I/O error reading `CURRENT`, `JOURNAL`, the vault listing or a manifest
fails closed, because it says nothing about whether the root is still good.
`audit` reports an unreadable journal as empty through `current_journaled`.

## Determinism class

Deterministic for identical logical inputs: encoding, digests, pointer text and
catalog order are canonical. Nondeterministic by construction: which concurrent
publisher reaches the lease first, and directory iteration order in the
`audit`-adjacent paths. Conflicting publication fails instead of choosing a
winner by timing. Temporary pointer names use pid and a process-local counter;
they never influence a stored id.

## Fuel, cancellation and call boundary

Every operation is one synchronous caller-owned filesystem call. There is no
poller, watcher, timer, background thread, retry loop or continuation. The lease
has no TTL: it is an OS advisory lock released when the guard drops or the
process exits, so a killed publisher leaves nothing to steal. Fuel for semantic
work belongs to the calling layer; storage calls pay their real I/O cost and are
not cancellable mid-syscall.

## Unsafe boundary

`#![forbid(unsafe_code)]` at the crate root. The only OS interaction is
`std::fs` plus `std::fs::File::try_lock`; atomic replacement relies on POSIX
rename semantics.

## Feature flags

None. The default feature set is the whole crate.

## Tests

`crates/tensor-epoch/tests/epoch.rs`:

- `commits_publish_catalogs_and_parent_chain_is_immutable`
- `catalogs_are_all_or_nothing_and_reject_damage`
- `kill_between_stage_and_publish_keeps_previous_root` (real SIGKILL child)
- `exclusive_lease_blocks_until_released`
- `concurrent_process_spawn_does_not_leak_lease_across_commits`
- `corruption_falls_back_to_prior_root_and_repair_rewrites_pointer`
- `missing_pointer_recovers_from_journal_and_repairs`
- `corrupt_pointer_recovers_from_journal_and_repairs`
- `corrupt_pointer_without_journal_fallback_returns_error`
- `unreadable_pointer_fails_closed_without_overwriting`
- `truncated_pointer_restores_an_unjournaled_newest_root`
- `truncated_pointer_restores_a_first_root_the_journal_never_saw`
- `short_truncated_pointer_never_promotes_an_unpublished_root`
- `short_truncated_pointer_never_restores_an_older_root`
- `short_truncated_pointer_never_rolls_back_a_new_first_root`
- `short_truncated_pointer_never_rolls_back_a_root_published_after_a_repair`
- `unreadable_journal_fails_closed_instead_of_reporting_an_empty_store`
- `unreadable_manifest_fails_closed_instead_of_rolling_back`
- `repair_never_rolls_back_a_root_journaled_after_it_looked` (`JOURNAL` FIFO forces the interleaving)
- `a_torn_journal_append_does_not_hide_later_roots`
- `recovery_restores_the_newest_publication_after_a_lost_rename`
- `write_only_journal_preserves_publishes_with_or_without_a_torn_line` (Unix)
- `corrupt_pointer_scan_reads_only_manifests`
- `journal_failure_does_not_fail_a_published_pointer`
- `audit_rejects_a_journal_that_extends_past_current`
- `audit_proves_one_chain_and_detects_a_fork`
- `audit_rejects_disconnected_histories`
- `head_names_the_newest_publication_even_when_it_is_damaged`
- `member_damage_is_not_a_metadata_failure`
- `unsyncable_vault_cannot_advance_pointer`

`crates/tensor-epoch/examples/storage.rs` prints put/get timings, bytes and
cardinality with a host provenance line. Its output is a diagnostic, not an
acceptance measurement. `crates/tensor-codemode/tests/core_session.rs` exercises
commit and reopen of a real workspace through this crate.

[`formal/epoch/EpochPublish.tla`](../../formal/README.md) is a bounded TLC model
of `publish`, `recover` and `repair`, with mutants TLC must catch. It is not
run in CI; a change to those functions should come with a change to the model.

## Status and limits

Implemented and tested: single-root manifests, ordered catalogs, atomic
pointer publication under a lease, expected-parent conflict refusal, journal
recovery, explicit repair and journal audit.

Not implemented, therefore not claimed:

- Any root DAG, multi-parent history or Temporal Sheaf attachment.
- Segment-level or per-member partial publication: catalogs are consumed
  all-or-nothing.
- Multi-writer merge, distributed consensus, replication, access control,
  encryption or garbage collection of unreferenced blobs.
- Reconstruction after arbitrary storage-device failure; `recover`/`repair`
  only choose among bytes that still decode.
- Any latency claim. `examples/storage.rs` prints numbers without an acceptance
  band.

Portability: publication needs an atomic replace and an exclusive advisory lock, so Linux and macOS are the proven platforms. Directory `fsync` is best effort where the platform refuses to open a directory. Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
