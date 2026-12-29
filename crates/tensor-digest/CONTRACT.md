# tensor-digest contract

## Purpose and layer

L0. `tensor-digest` provides the same SHA-256 byte identity to the vault, epoch roots, evidence and receipts. A matching digest identifies bytes, not their grammar, semantic meaning or publication status.

`src/lib.rs` is the entire crate. It has no filesystem, syntax, grammar,
network, clock, process or allocation dependency.

Callers (`Cargo.toml` edges today): `tensor-vault`, `tensor-epoch`,
`tensor-identity`, `tensor-index`, `tensor-cache`, `tensor-lens`,
`tensor-relation`, `tensor-receipt`, `tensor-syntax` (build script and facade)
and `tensor-engine` (`pub use tensor_digest as sha256` re-export and
`IdentityHasher` streaming state). Dependency direction is one-way: L0 imports nothing from the workspace.

## Module map

- [`src/lib.rs`](src/lib.rs): complete crate implementation (SHA-256 initial state `H0`, round constants `K`, unrolled block compression, FIPS 180-4 padding, `Digest` alias `[u8; 32]`, `Hasher`, `sha256`, `hex`). No submodules or build script.

## Public surface

- `sha256(data: &[u8]) -> [u8; 32]`: the standard SHA-256 digest of the complete input, in standard big-endian digest byte order. `#[must_use]`.
- `Hasher`: stack-allocated streaming SHA-256 state (`Hasher::new()`, `Hasher::default()`, `update(&mut self, data: &[u8])`, `finish(self) -> [u8; 32]`) sharing the same compression round and padding.
- `hex(bytes: &[u8]) -> String`: lowercase hexadecimal spelling of any byte slice (`2 * bytes.len()` ASCII characters). `#[must_use]`.

There is no key, salt, or personalization string; `sha256` and `Hasher` perform
no heap allocation, while `hex` allocates the returned `String`.

Implementation: fixed `K`/`H0` tables, a 16-word rolling message schedule kept in
registers, and fully unrolled round groups. Empty input, single-block input and
multi-block input all take the same code path; padding is the FIPS 180-4
`0x80` + zeros + 64-bit big-endian bit length.

## Invariants

- Equal byte strings always produce equal 32-byte digests.
- Standard SHA-256 initial state, round constants, message schedule and padding.
- The encoded bit length is the input length times 8, wrapping in `u64` exactly
  as the length field requires.
- The function borrows its input only for the duration of the call and retains
  nothing.
- A digest is not proof of authorship, freshness, semantic correctness or
  authorization. Content addressing assumes collision resistance; this crate
  does not prove that assumption.

## Error model

The public operation is infallible and has no error channel. Allocation failure
and process failure are outside its error model. Callers own higher-level
failures: digest mismatch, corrupt bytes, wrong blob, tampered file.

## Determinism

Pure and deterministic across runs, processes and supported platforms. No
randomness, no native-endian output, no global or thread-local state, no
environment input, no time.

## Fuel, cancellation and call boundary

One ordinary synchronous function call owns all work; work is linear in input
length. There is no callback, fuel parameter, deadline, cancellation point or
internal loop that polls anything. A caller with a deadline must bound the bytes
it hands over. There is no daemon, cache, thread or background worker.

## Unsafe boundary

`#![forbid(unsafe_code)]`. No `unsafe` block, raw pointer, FFI or intrinsic.
Portable safe Rust only; no architecture dispatch.

## Feature flags

None. `Cargo.toml` declares no `[features]` and no dependencies; only the
workspace version/edition/lints are inherited.

## Tests

[`tests/digest.rs`](tests/digest.rs) (`standard_vectors_and_streaming_chunks` and `hex_formats_empty_and_all_byte_values_in_lowercase`): empty input, `abc`, the standard multi-block vector, 55/56/119/120-byte padding boundaries, multi-chunk streaming splits across 64-byte block boundaries, and lowercase hex encoding across `0x00..=0xff`.

Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).

Higher-layer evidence lives where the consequence lives: `tensor-vault`
`tests/vault.rs` proves that a returned id equals `sha256` of the stored bytes and
that a tampered blob is refused; epoch tests prove canonical root identity and
crash windows. Those results are evidence for this function only insofar as they
compare against it.

## Status and limits

Complete and dependency-free; nothing about it is provisional. Limits are scope,
not maturity:

- Not a password hash, signature scheme, MAC, KDF or random generator.
- Does not make mutable files immutable and does not validate the meaning of the
  bytes it hashes.
- No claimed throughput or latency figure. Any speed statement would need a
  declared machine, input shape and measurement; none is made here.
- Caller-driven: streaming updates borrow slices synchronously with no internal I/O.
