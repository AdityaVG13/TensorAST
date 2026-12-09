# tensor-vault contract

## Purpose and layer

L0. `tensor-vault` stores immutable blobs addressed by their content digest. `put` and verified `get` operate on bytes. They do not publish an epoch or decide which workspace snapshot is current.

One job: given exact bytes, return their address; given an address, return
exactly those bytes or fail. Interpretation, manifests, publication policy,
retention and lineage belong to layers above (`tensor-epoch`, `tensor-index`,
`tensor-receipt`).

Callers: `tensor-epoch` (segment and root bytes), `tensor-identity`,
`tensor-index` and `tensor-relation` (snapshot publication), and
`tensor-codemode` (call surface over the same stores).
Dependencies (`Cargo.toml`): `tensor-digest` only.

Storage layout: one flat directory chosen by the caller; each blob is a regular
file named by its 64-character lowercase hex digest. No sharding, no index file,
no metadata, no daemon, no watcher, no garbage collector, no background worker.

## Module map

- [`src/lib.rs`](src/lib.rs): complete vault implementation (`BlobId`, `Vault::new`, `Vault::root`, `Vault::put`, `Vault::get`, `Vault::contains`, atomic `.tmp-{pid}-{serial}` staging and verification).

## Public surface

- `BlobId`: a `[u8; 32]` SHA-256 content address (`Copy`, `Ord`, `Hash`; `BlobId::from_bytes([u8; 32])` const constructor, `bytes(self) -> [u8; 32]` const, `hex(self) -> String` lowercase, `Display`). `from_bytes` is a raw constructor that trusts the caller to supply a valid digest; there is no hidden-hash `BlobId::of` shortcut.
- `Vault::new(directory)`: open or create the root (`create_dir_all`).
- `Vault::root(&self) -> &Path`: the storage location for higher-level stores. `Vault` is `Clone`; clones share only the root path.
- `Vault::put(&self, bytes: &[u8]) -> io::Result<BlobId>`: store exact bytes and return their address. If the addressed file already exists with identical bytes, returns the same id without rewriting (idempotent). If it exists with different bytes, refuses with `AlreadyExists` rather than replacing it.
- `Vault::get(&self, id) -> io::Result<Vec<u8>>`: read and verify; returns `InvalidData` when the stored bytes no longer hash to `id`.
- `Vault::contains(&self, id) -> bool`: check whether the addressed path is a regular file. Cheap, and deliberately not an integrity check.

The crate does not parse, interpret or classify blob contents and assigns them no
semantic meaning.

## Invariants

- A returned `BlobId` is the SHA-256 of exactly the bytes passed to `put`.
- A successful `get` returns bytes whose digest equals the requested id; readers
  never receive bytes that failed verification.
- An existing committed name is never silently overwritten with different bytes.
- Write path: create a temporary `.tmp-{pid}-{serial}` in the root, write all
  bytes, `sync_all` the file, `rename` onto the content-addressed path, then
  best-effort `sync_all` of the root directory. The rename is the commit point;
  the directory sync is attempted and its error is ignored.
- No committed blob is modified as part of writing another blob.
- The address of a byte string is stable across runs, hosts and crate versions;
  it depends only on the bytes and this SHA-256.

## Error model

All fallible operations return `std::io::Error`:

| Condition | Kind |
|---|---|
| Root cannot be created, temp cannot be created/written/synced, rename fails, read fails | the underlying `std::io::ErrorKind` (e.g. `NotFound`, `PermissionDenied`) |
| Name exists with different bytes | `AlreadyExists` |
| Stored bytes do not match the requested id | `InvalidData` |

A failed write can leave a `.tmp-*` file. That file is not a committed content
address and is not cleaned up automatically; cleanup is an explicit
administrative action, never a background task.

## Determinism

Addresses and successful reads are pure functions of exact bytes. Filesystem
ordering, temporary names, error timing and partial-write visibility depend on
the host and are not part of the data contract.

## Fuel, cancellation and call boundary

Every operation is a synchronous caller-owned call: no fuel parameter, no
deadline, no cancellation flag, no progress callback. Filesystem calls are not
preemptible by this crate; the caller supplies any outer timeout or process
supervision. Cost is the full read or write of the blob plus one SHA-256 over it
(`put` may hash twice: once for the new address, once to confirm an existing
name).

## Unsafe boundary

`#![forbid(unsafe_code)]`. No raw file descriptor work, mmap, or FFI; only
`std::fs`, `std::io` and `std::path`.

## Feature flags

None. `Cargo.toml` declares no `[features]`; the only dependency is
`tensor-digest`.

## Tests

[`tests/vault.rs`](tests/vault.rs):

- `blobs_round_trip_exactly_and_stay_content_addressed`: put/get of bytes with NUL and trailing newline, idempotent re-put, `BlobId::bytes() == sha256(bytes)`, `contains`, and distinct content yielding a distinct id.
- `missing_and_corrupt_blobs_fail_closed`: missing id returns `NotFound`; tampered file under a valid name returns `InvalidData`; re-put of the original bytes against the tampered name returns `AlreadyExists`.

Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).

`tensor-epoch` tests exercise roots, crash windows and failed publication built
on this store. That is the evidence scope, not proof against every filesystem or
hardware failure.

## Status and limits

Implemented and exercised: content-addressed put/get, exact reconstruction,
idempotence, corrupt-byte refusal, missing-blob refusal.

Honest limits:

- Not a database, version history, access-control boundary, or distributed
  store. No replication, encryption, sharding, quota, compaction or retention.
- `contains` is not an integrity check; a corrupted file still "contains".
- Atomic rename plus a best-effort directory sync does not prove durability
  after every conceivable power, kernel or filesystem failure.
- No cross-process locking. Concurrent writers of *identical* content are safe
  because the final name is the digest; concurrent writers of different content
  under one name resolve to the first committed rename plus an `AlreadyExists`
  refusal from the loser's later `put`.
- No defence against a hostile local filesystem (symlinks, replaced paths,
  permissions changed mid-call). The caller owns the directory.
- No latency, throughput or memory-bound claim is made.
