# tensor-json contract

## Purpose and layer

L0. `tensor-json` is a dependency-free, bounded, order-preserving RFC 8259 JSON
parser and writer shared by the grammar compiler (`tensor-engine` under feature
`compiler`), the universal LSP client (`tensor-adapter`), and the JSON host
surface (`tensor-codemode`).

It replaces both `serde_json` and `indexmap`: object storage keeps exact
source insertion order and overwrites duplicate keys in place at their
first-seen position, so grammar declaration tables remain deterministic without
any external crate.

Cargo dependencies: none (`std` only).

## Module map

| File | Responsibility |
|---|---|
| `src/lib.rs` | `#![forbid(unsafe_code)]`, `Limits`, `Error`, `ErrorKind`, `json!` macro, public re-exports |
| `src/value.rs` | `Value`, `Number`, order-preserving `Map` (lazy hash index above 16 entries), `Index`, RFC 6901 `pointer`/`pointer_mut`, `From` and `PartialEq` impls |
| `src/parse.rs` | Strict single-pass iterative RFC 8259 parser with upfront `max_bytes`, `max_depth`, and `max_values` enforcement, UTF-16 surrogate pair decoding, and lazy line/column errors |
| `src/write.rs` | Compact canonical iterative RFC 8259 serializer preserving object order and float round-trip fidelity (`.0` suffix and compact scientific notation when needed) |

## Public surface

- Parsing: `from_str`, `from_str_with_limits`, `from_slice`,
  `from_slice_with_limits`.
- Writing: `to_string`, `to_vec`, `write_fmt`, `write_string`, `Display for Value`.
- Types: `Value`, `Number`, `Map`, `MapIter`, `MapIterMut`, `Limits`, `Error`, `ErrorKind`, `Index`.
- Construction: declarative `json!` macro supporting `null`, booleans, arrays,
  objects, trailing commas, and borrowed expressions via `ToValue` (reusable
  without moving).

## Invariants

- Strictly RFC 8259: accepts only `' '`, `'\t'`, `'\r'`, `'\n'` whitespace;
  rejects unescaped control characters (`< 0x20`), leading numeric zeros,
  trailing commas, trailing tokens, invalid escapes, and lone UTF-16
  surrogates.
- Resource limits (`max_bytes`, `max_depth`, `max_values`) are enforced before
  descending into nested containers or growing child storage.
- Parsing, serialization, equality, `Clone`, `Debug`, and `Drop` for `Value`
  and `Map` are all iterative using explicit heap stacks, so deeply nested
  documents cannot overflow the call stack even under elevated `max_depth` or
  `Limits::unlimited()`.
- Object iteration and serialization preserve exact insertion order; duplicate
  keys replace their value in place at the first-seen index. Object equality
  (`PartialEq`) is order-independent per RFC 8259.
- Small objects (`<= 16` entries) allocate no hash map; larger objects build a
  boxed `HashMap<String, usize>` index lazily for O(1) lookup and replacement.
  `remove` is O(n), because it preserves order.
- `Number` stores only finite values; `NaN` and infinities are rejected by
  parsing and `Number::from_f64`. `Float(1.0)` serializes as `1.0` so it
  round-trips as a float rather than an integer, and extreme finite floats
  (`|x| >= 1e21` or `0 < |x| < 1e-6`) serialize in compact shortest scientific
  notation with bit-exact round-trip.

## Error model

`Error` carries `ErrorKind` (`MaxBytes`, `MaxDepth`, `MaxValues`,
`InvalidUtf8`, `Syntax`, `UnexpectedEof`, `TrailingCharacters`,
`InvalidEscape`, `InvalidNumber`, `NumberOutOfRange`), byte `offset`, 1-based
`line` and `column` (computed only on failure), and a message.

## Determinism

Parsing and compact serialization are deterministic for identical input bytes.
Map iteration and serialization always follow insertion order.

## Fuel, cancellation and call boundary

All calls are synchronous and caller-owned. No threads, I/O, clocks, or global
mutable state exist. Default `Limits` cap inputs at `64 MiB`, depth `128`, and
`4,000,000` values; callers may tighten limits, keep only the depth cap with
`Limits::depth_only()`, or opt into `Limits::unlimited()`.

## Unsafe boundary

`#![forbid(unsafe_code)]`.

## Feature flags

None.

## Tests

`crates/tensor-json/tests/json.rs` covers RFC 8259 parsing and rejection cases,
escape and surrogate decoding, numeric edge cases (`-0`, `u64::MAX`,
`i64::MIN`, overflow), small and large order-preserving `Map` operations and
order-independent equality, random `Map` edits against an ordered list, exact
`Limits` boundaries, RFC 6901 JSON pointers and `json!` macro forms. The tests
read no file outside the crate, so the packaged SDK can run them. Round trips
of repository grammar data live in `crates/tensor-engine/tests/grammar.rs`.

## Status and limits

- Compact output only (no pretty-printer needed by current callers).
- No `serde` derive traits by design; callers read typed fields through `Value`
  and `Map`.
- Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md).
