# tensor-node contract

## Purpose and layer

L13. `tensor-node` exports the compiler-free core through a Node N-API `cdylib`. Host calls delegate to the Rust core; there is no JavaScript parser, extra semantic authority or background service.

It is a thin adapter over `tensor-codemode` and `tensor-syntax`; it defines no
syntax, query, lens or identity behavior of its own. The Node host owns the
process, the module lifetime and the call sequence. There is no server,
watcher, background thread or autonomous commit.

## Module map

- [`src/lib.rs`](src/lib.rs): N-API `cdylib` entrypoint exporting 7 synchronous JavaScript functions (`languageNames`, `parseSexp`, `queryTexts`, `lensView`, `capsuleView`, `coreExecute`, `execute`) with checked `f64 -> usize`/`u64` parameter validation.
- [`package.json`](package.json): dependency-free npm manifest (`main`, `types`, `exports`, `files`, `os`/`cpu`, `engines` from the N-API 9 floor). Binary names follow the napi-rs `<binaryName>.<platform>-<arch>[-<abi>].node` convention, recorded in its `napi` block.
- [`scripts/stage-notices.js`](scripts/stage-notices.js): the pack-time hook stages the repository license, notice and grammar terms under `licenses/`. If the notice cites the vendored iterator license, its text is included in the staged notice. Pack from the source checkout with lifecycle scripts enabled. No install hook is needed.
- [`index.js`](index.js): platform loader. It requires `tensor-node.darwin-arm64.node` or `tensor-node.linux-x64-gnu.node` from the package directory and refuses any other host (a musl Linux host, detected from `process.report`, included), a missing binary or a failed load with an error naming the host or target and the path. It exports the native module object itself, with static named exports so ESM `import { parseSexp } from "tensor-node"` works.
- [`index.d.ts`](index.d.ts): strict declarations for the 7 exports and the JSON payloads they return (`LensView`, `CapsuleView`, `View`, `ExecuteRequest` and `ExecuteResponse<Op>`, `CoreRequest` and `CoreResponse<Op>`, `Failure`), derived from `src/lib.rs` and the `tensor-codemode` serializers.

## Public surface

Each exported function is an ordinary synchronous N-API call. The `napi` macro
publishes them under camelCase names.

| Export | Delegates to | Returns |
| --- | --- | --- |
| `languageNames()` | `Language::all()` | catalog selection names in roster order |
| `parseSexp(language, source)` | `tensor_codemode::parse_sexp` | root S-expression string |
| `queryTexts(language, source, query)` | `tensor_codemode::query_texts` | capture text, match order |
| `lensView(language, path, source, lens, name, budget, mode, tokens?)` | `tensor_codemode::lens_view` | lens view JSON (view, plan, receipt) |
| `capsuleView(language, path, source, lens, name, budget, mode, tokens?, expires)` | `tensor_codemode::capsule_view` | view JSON plus `intent`, `fuel`, `expires_epoch`, `ambiguous` |
| `coreExecute(request)` | `tensor_codemode::execute_session` | core-session JSON result |
| `execute(request)` | `tensor_codemode::execute` | stateless JSON result, or a routed `core.*` session call |

The JSON operations and their semantics are defined in
`crates/tensor-codemode/CONTRACT.md`. This crate does not duplicate them.

Numeric arguments (`budget`, `tokens`, `expires`) are typed `f64` and validated
before delegation: the value must be finite, non-negative, integral and no
greater than `4294967295`. A 32-bit integer parameter read by the host would
apply JavaScript `ToUint32`, so `-1` would arrive as `4294967295`, `1.5` as `1`
and `2 ** 32` as `0`; a malformed budget would then be granted, or a valid one
silently narrowed. Malformed values refuse and name the field. Optional
`tokens` may be omitted or `null`, which is the documented "no limit" case.
`expires` passes through the same count validation and converts to `u64`.

## Invariants

- Every syntax, lens and semantic result comes from the shared Rust core.
- No language name selects an alternate Node implementation.
- Calls are ordinary synchronous N-API invocations returning values or errors.
- Core session and capsule handles are process-local, owned by the module
  registry, and released by `core.close` or process exit.
- The module creates no server, watcher, worker or autonomous commit.
- Returned tree text and JSON require no JavaScript knowledge of Rust memory
  layout.

## Error model

Rust helper errors become N-API errors carrying the reason string; malformed
numeric arguments refuse with a field-naming message. `execute` and
`coreExecute` never throw for request problems: they return a structured JSON
result with `ok:false` and an `error` string.

Unknown languages, malformed requests, stale handles, invalid edits, stale
capsules and commit conflicts fail closed. N-API conversion failures and host
runtime failures remain host concerns; the adapter does not claim to recover
from process abort or every embedding failure.

## Determinism

Returned values are deterministic when the delegated request and core state are
deterministic. Handle numbering is process-local allocation order and is not
stable across processes. No Node scheduling, promise queue or asynchronous
ordering is introduced by this crate.

## Fuel, cancellation and call boundary

Calls run synchronously on the invoking Node thread. Node and token budgets,
capsules and engine controls apply exactly where the delegated operation
exposes them. The adapter itself has no cancellation token, deadline or
absolute timeout; a host that needs to bound total duration must supervise the
call externally. No latency claim follows from a budget field.

## Unsafe boundary

The crate sets `unsafe_code = "allow"` because `napi-derive` expands Node ABI
glue. The hand-written surface in `src/lib.rs` contains no unchecked pointer
work, and the only pointer-shaped work is the validated `f64 -> usize`
conversion, whose range proof is written next to it.

## Feature flags

- `embed-compressed` (off by default): enables `tensor-syntax/embed-compressed`,
  so the module embeds every language file gzip-compressed and inflates each
  once, on its first activation, instead of embedding the raw files.

Dependencies: `napi` (features `napi9`, `dyn-symbols`), `napi-derive`,
`napi-build` (build), `tensor-codemode`, and `tensor-syntax` with
`default-features = false` (no grammar compiler in the shipped module).

## Tests

- [`tests/node_core.js`](tests/node_core.js) loads the real native library and checks: the exact
  catalog order (including HCL and the older YAML pin), clean and damaged parses through a scanner-bearing grammar
  (python) and a format (json), the stateless `execute` route, capture texts,
  refusals for unknown language and invalid query, lens/capsule views, numeric
  argument refusals, reported capsule fuel, and the core
  ingest/capsule/rename/commit/reopen journey including a refused request that
  must leave the candidate unchanged. Run it as
  `node tests/node_core.js <built library or package directory>`.
- [`tests/package_surface.js`](tests/package_surface.js) loads the package through `index.js` and fails when the native exports, the ESM named exports and the `index.d.ts` declarations differ, or when the loader stops refusing unsupported hosts and a missing binary. The CI pack check passes `--pack-list` to verify that the tarball includes the three redistribution notices.
- [`tests/types/`](tests/types/consumer.ts) is a strict TypeScript consumer that calls every export, narrows the payload types and keeps `@ts-expect-error` controls for wrong lens names, modes, argument types and missing arguments: `npx --yes --package typescript@7.0.2 tsc --strict --noEmit -p tests/types`.
- Package run: copy the built `libtensor_node.dylib` or `libtensor_node.so` to `tensor-node.darwin-arm64.node` or `tensor-node.linux-x64-gnu.node` here, then `npm test` (runs `node_core.js` through the loader, then `package_surface.js`). CI job `node-package` in [`pr.yml`](../../.github/workflows/pr.yml) does this on Linux `x86_64` with Node 22 and 24.
- Clippy on the crate with warnings denied, as a targeted check.

## Status and limits

Alpha. This is not a general Node AST ecosystem compatibility layer, an
asynchronous parser service or a browser/WASM binding. It adds no semantic
capability beyond the shared core.

Package layout: the loader, declarations and `npm test` pass on macOS `aarch64` (Node 26, `2026-12-16`); the Linux `x86_64` loader run is the `node-package` CI job, and Windows `x86_64-pc-windows-msvc` CI runs `tests/node_core.js`. The package is not published to npm, and no release job assembles all platform binaries into one tarball yet; a tarball carries only the binaries present when it is packed (about 132 MB unpacked per platform). The staged notices cover TensorAST, the grammar data, and the adapted iterator notice (`streaming_iterator.LICENSE`), while the licenses of the remaining external Rust crates linked into the binary (`napi`, `serde_json`, and their dependencies) are not carried yet, and publication waits on them.

Verification and open gates: macOS `aarch64` native and SDK runs passed (`docs/BENCHMARKS.md`), Linux `x86_64` [`scripts/verify-native.sh`](../../scripts/verify-native.sh) and [`scripts/verify-sdk.sh`](../../scripts/verify-sdk.sh) last ran on `2026-12-07`, and Windows CI runs `tests/node_core.js`. Re-running Linux `verify-native.sh` and `verify-sdk.sh` on current `v11` images, Windows SDK/packaging qualification, npm publication, and Post-Alpha sub-1ms latency remain open (see [`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md) and [`docs/architecture/stack.md`](../../docs/architecture/stack.md)). Parity divergences in the shared engine are recorded in [`docs/KNOWN_ISSUES.md`](../../docs/KNOWN_ISSUES.md); this adapter inherits them rather than fixing or hiding them.
