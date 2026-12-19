# Architecture Layers, Crate Stack & Module Boundaries

[`scripts/check_invariants.py`](../../scripts/check_invariants.py) mechanically verifies the workspace dependency DAG (`L0` primitives -> `L1` engine -> `L6` facade -> `L7..L13` semantic and host stack; `L99` dev-only harness), checks every Markdown link, forbids `tree-sitter` in `Cargo.toml` / `Cargo.lock`, enforces pinned 40-char git commit SHAs with zero `crates.io` / `npmjs.org` sources across `recipes/`, `grammars/origins.json`, `crates/tensor-syntax/src/store/`, and `scripts/`, and enforces zero per-language literals, zero `unsafe`, zero `.unwrap()`, zero stdout/stderr print macros, and zero thread/process spawns in non-test `tensor-engine` source.

In plain terms, dependencies only point downward: `L0` stores content-addressed snapshots safely, `L1` compiles grammars and parses text into syntax trees, `L6` provides the public syntax API and offline language store, `L7..L12` track symbols across edits, connect files, record hash-checked proofs, and summarize code inside a token budget, `L13` exposes those features to JSON CLIs, Node.js, C, and Go, and `L99` is the dev-only benchmark harness.

## Workspace Crate Stack (`17` Members, `446` `.rs` Files)

Counts reflect workspace source and test files across all 17 crates.

| Layer | Crate | Direct Workspace Deps | `src/` Files | All `.rs` Files | Role |
|---|---|---|---|---|---|
| `L0` | [`tensor-digest`](../../crates/tensor-digest/CONTRACT.md) | (none) | `1` | `2` | Pure FIPS 180-4 SHA-256 and lowercase hex formatting |
| `L0` | [`tensor-json`](../../crates/tensor-json/CONTRACT.md) | (none) | `4` | `5` | Bounded, order-preserving RFC 8259 JSON parser, writer, and `json!` macro |
| `L0` | [`tensor-vault`](../../crates/tensor-vault/CONTRACT.md) | `digest` | `1` | `2` | Immutable content-addressed blob storage |
| `L0` | [`tensor-epoch`](../../crates/tensor-epoch/CONTRACT.md) | `digest`, `vault` | `1` | `3` | Atomic `CURRENT`/`JOURNAL`/`LEASE` epoch catalog store |
| `L1` | [`tensor-engine`](../../crates/tensor-engine/CONTRACT.md) | `digest` (+ optional `json` under `compiler`) | `200` | `305` | Universal grammar compiler (`feature = "compiler"`) and std-only runtime (`default-features = false`) |
| `L6` | [`tensor-syntax`](../../crates/tensor-syntax/CONTRACT.md) | `engine` (runtime), `digest` | `26` | `68` | Public syntax API, 41-row `catalog.tsv`, offline `.tlang` store, `tags`, `tensorast` CLI |
| `L7` | [`tensor-identity`](../../crates/tensor-identity/CONTRACT.md) | `syntax` (runtime), `digest`, `vault` | `12` | `13` | Orbits, worldlines, `Ambiguity`, graded `Evidence` (`E0..E5`), snapshot v9 |
| `L8` | [`tensor-index`](../../crates/tensor-index/CONTRACT.md) | `syntax` (runtime), `identity`, `vault` | `6` | `7` | Multi-file `Workspace`, `Foam`, `Differential`, `Fossil`, `TAWS` v4 persistence |
| `L8` | [`tensor-adapter`](../../crates/tensor-adapter/CONTRACT.md) | `json`, `identity`, `index` | `3` | `4` | Declarative `LspProvider` JSON-RPC bridge feeding E3 corroborations |
| `L9` | [`tensor-relation`](../../crates/tensor-relation/CONTRACT.md) | `identity`, `index`, `digest`, `vault` | `4` | `5` | `RelationStore` binary edges (`BIND`/`INVOKE`), semirings, scoped absences, `TARL` v2 |
| `L10` | [`tensor-receipt`](../../crates/tensor-receipt/CONTRACT.md) | `digest`, `identity` | `4` | `5` | Canonical `Receipt`, `IdentityReceipt`, `ConstantsLedger`, offline `Verifier` |
| `L11` | [`tensor-lens`](../../crates/tensor-lens/CONTRACT.md) | `digest`, `identity`, `index`, `relation`, `receipt` | `3` | `4` | 8 bounded structural lenses (`Definitions..Polyglot`), `Hologram`, `Capsule` |
| `L12` | [`tensor-cache`](../../crates/tensor-cache/CONTRACT.md) | `index`, `lens`, `receipt`, `identity`, `digest` | `1` | `2` | Horizon and boundary view cache with `latency_q99` tracking |
| `L13` | [`tensor-codemode`](../../crates/tensor-codemode/CONTRACT.md) | `json`, `syntax`, `epoch`, `vault`, `identity`, `index`, `lens`, `cache` | `4` | `8` | Stateless JSON adapter, `CoreSession` orchestrator, stdio JSON CLI |
| `L13` | [`tensor-node`](../../crates/tensor-node/CONTRACT.md) | `syntax`, `codemode` | `1` | `2` | Synchronous N-API `cdylib` host bindings (`f64`-validated counts) |
| `L13` | [`tensor-ffi`](../../crates/tensor-ffi/CONTRACT.md) | `syntax` (runtime) | `7` | `9` | C99 ABI `rlib`/`staticlib`/`cdylib` (`include/tensorast.h`) backing Go and native bindings |
| `L99` | [`tensor-measure`](../../crates/tensor-measure/CONTRACT.md) | product crates (dev-only) | `2` | `2` | Counting-allocator benchmark binary (`--complete`); excluded from SDK |
| **Sum** | **All 17 Workspace Members** | Strictly Acyclic `L0 -> L13` | **`280`** | **`446`** | `tests/` + `examples/` + `build.rs` add `166` `.rs` files |

## Intra-Crate Separation (`tensor-engine`)

Inside `crates/tensor-engine/src/`:

- **Compile plane (`#[cfg(feature = "compiler")]`):** `grammar/`, `vocab/`, `lr/`, `resolve/`, `lexgen/`, `recipe.rs`, `compile.rs`, `compile/` (`control.rs`, `partition.rs`, `assemble/`). Produces a `Language`; never imported by `default-features = false` runtime paths.
- **Artifact / wire boundary:** `language.rs`, `table.rs`, `states.rs`, `langfile/` (`mod.rs`, `wire.rs`, `compact.rs`, `vocab.rs`, `states.rs`, `parse_table.rs`, `packed_table.rs`, `lexer.rs`, `deferred.rs`, `queries.rs`, `validate.rs`). Shared data definitions and checked byte-backed views.
- **Runtime plane (`std` + `tensor-digest` only):** `control.rs`, `derived.rs`, `fasthash.rs`, `lexer/`, `scan/`, `parse/` (`mod.rs`, `parser.rs`, `actions.rs`, `frames.rs`, `encoding.rs`, `error.rs`, `facts.rs`, `provenance.rs`, `builder.rs`, `reuse.rs`, `deferred/`, `input/`, `recovery/`), `tree.rs`, `tree/`, `query/`.
- **Tooling & Research shelves (`3` files, excluded from library parsing):** `dump.rs`, `crucible.rs`, `kernel.rs`.

## Sanctioned Intra-Crate / Cross-Module Seams (keep true)

- `parse <-> tree`: `tree.rs` re-enters `parse::Parser` for incremental `reparse`; runtime-only split.
- `control -> parse::encoding / tree::Point`: Refusals carry original-encoding byte/point coordinates (data types only).
- `language/langfile <-> parse/query/scan`: Each runtime subsystem owns its section codec inside `Language`.
- `scan/query -> lexgen/compile`: Pattern compilation reuses `lexgen` strictly under `#[cfg(feature = "compiler")]`.
- `resolve -> parse::deferred`: Compile-time decision-table builder shares runtime automaton definitions & `version_law.rs`.
- `lr -> compile::assemble::end_cells -> table / parse::recovery::eof`: `lr::construct` and `lr::minimize` capture compact `RawEndProvenance` before `LookItem` sets are discarded; `compile::assemble::end_cells` computes pre-minimization `EndBorrowClass` and `MaterializedEndCell` policy (fed into `minimize::Row::end_policy`) and writes them into `ParseTable` / `.tlang`; `parse::recovery::eof::gates` consumes `EndBorrowClass` without scanning `machine.end_states()` on current artifacts.
- `lexgen::unified_dfa -> lexer / parse::input`: `lexgen::unified_dfa` compiles `UnifiedDfa`, `UnifiedAccept`, mode bitsets, `recovery_mode_masks`, and `ExternalArb`, proving compile-time equivalence against per-mode fast-path `LexTables`; runtime `lexer::next_token_unified_recovery` and `parse::input::receiver` consume the packed/compiled masks strictly from table data.
- `parse::recovery::dag`: Strictly internal to `parse/recovery/` in the acyclic hierarchy `facts -> machine -> frontier -> dag -> eof -> nominate -> session -> publish` (with `publish.rs` as the sole `Builder` importer and `parse::deferred::version_law` untouched).
- `parse::recovery::shadow` (`#[cfg(feature = "shadow_audit")]`): Feature-gated differential harness wired only from `parse/recovery/mod.rs` and developer tools (`examples/dump.rs`), never using environment variables in library parsing.

## Documentation Index

- [Architecture overview](README.md)
- [Storage, facade, semantic & host stack (`L0`, `L6..L13`, `L99`)](stack.md)
- [Engine contract](../../crates/tensor-engine/CONTRACT.md)
- [Compiler pipeline](compiler.md)
- [Runtime driver & tree publication](runtime.md)
- [Bounded recovery DAG & END-borrow isolation](recovery.md)
- [Byte lexer & unified masked DFA](lexer.md)
- [Language-file wire format](wire-format.md)
- [Benchmarks & verification ledger](../BENCHMARKS.md)
- [Interactive system diagram](tensorast-architecture.html)
