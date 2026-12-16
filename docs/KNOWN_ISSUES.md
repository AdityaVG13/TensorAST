# Known issues and open work

At the Alpha checkpoint on `main`, TensorAST compiles all 40 catalog grammars into portable `.tlang` images, matches clean inputs across the test suite with zero parse or refusal errors across 6,115 differential replay rows, and passes all 757 active workspace tests. It is not yet a drop-in replacement or finished release.

The system laws in [the architecture overview](architecture/README.md) require one zero-per-language grammar engine, one single-stack bounded-fuel parser without GLR, zero `tree-sitter` dependencies, a compiler-free runtime, and sub-1ms end-to-end latency once alpha parity converges. Against [the current benchmarks](BENCHMARKS.md), remaining gaps fall into three active buckets plus a log of approaches that have already failed so new contributors do not repeat them. For forward workstreams, see [the roadmap](ROADMAP.md).

| Area | Current state (Alpha checkpoint) | Where to look |
|---|---|---|
| Malformed-input recovery parity | Alpha checkpoint: `5,403 / 5,449` (`99.16%`) live non-holdout and `597 / 663` (`90.05%`) aggregate blind holdout. This branch's [replay](architecture/recovery-plan.md#shared-repair-replay): `5,447 / 5,452` visible (`5,447 / 5,449` live) and `598 / 663` aggregate on a set that diagnosis has since inspected, so it is no longer a blind measure | [Recovery and parity](known-issues/recovery-and-parity.md) |
| Test speed, runtime latency, compiler headroom | Workspace audit fails at `11,768.32 ms` (limit `6,500 ms`); 17 of 31 2 KB files under 1 ms cold; 4 grammars above 80% `max_table_cells` | [Performance and compiler headroom](known-issues/performance-and-compiler.md) |
| Public API parity, SDK packaging, stack scope | Public state graph, windowed directives, `changed_ranges`, Linux SDK re-verification on current images, Windows deferred to roadmap, L7-L13 scope limits | [API, packaging, and upper stack](known-issues/api-packaging-and-stack.md) |
| Approaches already tried | Reverted recovery/lexgen cuts, LR rank-2 falsification, subtle flag traps (`QUOTE` bit, `MAX_VERSIONS`) | [Dead ends and lessons learned](known-issues/dead-ends.md) |

## Before you write a patch

Before picking up any item below, check a few workflow constraints that save hours of wasted compile time:

- [ ] Enforce the workspace rules locally after every edit with `python3 scripts/check_invariants.py --strict-docs && git diff --check`. Non-test source in `crates/tensor-engine/src/` cannot contain language names, `unsafe`, `.unwrap()`, print macros, or thread/process spawns.
- [ ] Add `<15`-token abstract-grammar synthetic unit controls alongside any engine fix, exercised on both compiled `Language` values and `.tlang` round-trips (`from_bytes`), including an `Invocation` fuel-refusal check.
- [ ] Respect blind holdout isolation. Never inspect, dump, or publish per-language or per-row parity results for held-out grammars; measure fixes on non-holdout diagnostics and aggregate blind holdout delta (`N / 663`).
- [ ] Run `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace --profile test-fast` after edits. Linux `x86_64` (workspace tests/clippy/parity) and macOS `aarch64` (clippy, native & SDK qualification) are active; Linux SDK refresh and Windows qualification are tracked below and on the [roadmap](ROADMAP.md).
- [ ] Read [Dead ends and lessons learned](known-issues/dead-ends.md) before modifying `crates/tensor-engine/src/lexgen/`, `crates/tensor-engine/src/parse/recovery/`, or `crates/tensor-engine/src/lr/`.

## Master checklist

### Blockers for alpha qualification

- [ ] Repair the workspace test latency audit failure in [`scripts/test_latency_audit.py`](../scripts/test_latency_audit.py): `tensor-syntax::api` jumped from `248.06 ms` to `5,446.07 ms` and `tensor-engine::engine` reached `1,488.80 ms` (limit `1,200 ms`), pushing the suite to `11,768.32 ms` against a `6,500.00 ms` ceiling ([details](known-issues/performance-and-compiler.md#workspace-test-latency-audit-failure)).
- [ ] Refresh Linux native/SDK qualification on the current images ([`scripts/verify-native.sh`](../scripts/verify-native.sh), [`scripts/build-sdk-archive.sh`](../scripts/build-sdk-archive.sh), [`scripts/verify-sdk.sh`](../scripts/verify-sdk.sh)), and qualify Windows (`x86_64-pc-windows-msvc`) host builds and SDK archives once Windows qualification is scheduled on the [roadmap](ROADMAP.md) ([details](known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification)).
- [ ] Package [`crates/tensor-node`](../crates/tensor-node/CONTRACT.md) with `package.json`, TypeScript `.d.ts` definitions, and cross-platform N-API artifacts ([details](known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification)).
- [ ] Close the remaining `65 / 663` aggregate holdout differences without single-row or per-language special cases, and measure any new blind claim on a fresh, isolated sample ([details](known-issues/recovery-and-parity.md#blind-holdout-aggregate)).
- [ ] Recheck [Perl 663](known-issues/recovery-and-parity.md#perl-663-one-opener-read-three-times) when the Perl extension changes. It counts one opening marker three times. The [branch replay](architecture/recovery-plan.md#shared-repair-replay) still counts this as a mismatch: 40 of 41 match.
- [x] [Verify the Go duplicate and the three HCL quarantines](known-issues/recovery-and-parity.md#manifest-pins-quarantined-fixtures-and-ignored-tests). Preserve original counts. Recheck the HCL cases when the extension changes.

### Public API parity and distribution gaps

- [ ] Align `Language::subtypes_for_supertype` with declared `node-types` supertypes across all 40 recipes ([details](known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps)).
- [ ] Express the last `Tree::changed_ranges` reference class, an extra that inherits the next child's alias (`1 / 14,909` comparable edits on the 16,880-edit sweep, `0` on the 786- and 5,446-edit sweeps) ([details](known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps)).
- [ ] Investigate windowed directive query filtering (`emit_directives` vs `cursor.admits_start`) without breaking frozen query rows ([details](known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps)).
- [ ] Decide reference compatibility rules for public parser-state graph IDs, non-monotonic lookahead ordering, and progress-callback cadence ([details](known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps)).
- [ ] Test remaining unexercised `tensor-syntax::store` paths: `build.rs` auto-bootstrap downloads, native Windows host verification for store/LSP path handling, and staleness detection when `scanner.json` or query packs change without a wire bump ([details](known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification)).

### Post-alpha performance and compiler headroom

- [ ] Bring cold `.tlang` loading below `1.0 ms` on multi-megabyte grammars (`8-13 MB` raw payloads exceeding `1.10 ms` to `1.25 ms` on `load_p50`) ([details](known-issues/performance-and-compiler.md#post-alpha-sub-1ms-runtime-latency)).
- [ ] Cut hot per-byte parse outliers on large clean files (`cpp` 40 KB at `1,244.9 ns/B`, `perl` 10 KB at `1,190.5 ns/B`, `dart` 10 KB at `963.2 ns/B`, `moonbit` 40 KB `67.22 ms` max) toward the `44-45 ns/B` tier seen on `typescript` and `javascript` ([details](known-issues/performance-and-compiler.md#post-alpha-sub-1ms-runtime-latency)).
- [ ] Benchmark and tune incremental reparse work reuse (`crates/tensor-engine/src/parse/reuse.rs`) rather than only testing output equivalence ([details](known-issues/performance-and-compiler.md#post-alpha-sub-1ms-runtime-latency)).
- [ ] Lower peak compiler `table_cells` usage below 80% of the `134.22M` ceiling on the four tightest grammars (`83.8%` to `89.2%` utilization) ([details](known-issues/performance-and-compiler.md#compiler-table-cell-headroom)).

### Upper semantic and host stack (L0, L7-L13)

- [ ] Review and prioritize out-of-scope or incomplete L0 and L7-L13 capabilities: wiring `tensor-adapter` (LSP) into `tensor-codemode`/`tensor-node`, adding `split`/`merge`/`ingest_cross_bindings`/cancellation plumbing in JSON and N-API, shipping missing `tags.scm`/`highlights.scm` packs (`css`, `hcl`, `html`, `json`, `kotlin`, `perl`, `tsx_v0_20_3`, `yaml_v0_5_0`), plus multi-parent epoch roots and blob GC in `tensor-epoch` ([details](known-issues/api-packaging-and-stack.md#storage-semantic-and-host-stack-l0-and-l7-l13)).

## Settled baseline milestones

- [x] Landed current `.tlang` wire format (`EndBorrowClass`, `RecoveryDag`, `UnifiedDfa`, backward upgrades on `to_bytes()`).
- [x] Reached `100.00%` clean-row parity and `0` engine/refusal errors across all `6,115` `TSDUMP/2` replay rows (`5,403 / 5,449` live non-holdout across Waves 1-7B, clearing 17 of 34 non-holdout catalog entries to `100%`).
- [x] Eliminated the quadratic `query/structure.rs` scan (`36.77x` speedup across the four heaviest syntax query tests), added `OnceLock` `PACKS` caching in `tensor-syntax`, cut compile-time allocations (`-373 MB` peak allocation on the heaviest grammar), and consolidated workspace test binaries to cut test-fast wall time from `170.25s` to `6.28s` in the prior demonolithized suite before the latest test-latency regression noted above.
- [x] Retired arbitrary file and workspace size gates from [`crates/tensor-engine/Cargo.toml`](../crates/tensor-engine/Cargo.toml).
- [x] Added GitHub Actions CI checks ([`pr.yml`](../.github/workflows/pr.yml)) running on `main` and pull requests (invariants, clippy, workspace tests, 4-way sharded engine tests, syntax feature tests, Rust `1.95` floor check, and macOS `cargo check`), archived/removed the six unreferenced experimental modules (`hole`, `objective`, `genesis`, `plenum`, `collapse`, `dream`), cleaned `scripts/` bloat, and replaced the legacy downloader `USER_AGENT`.
- [x] Qualified macOS `aarch64` workspace clippy, `tensor-syntax::store` tests, `scripts/verify-native.sh --run`, `scripts/build-sdk-archive.sh`, and `scripts/verify-sdk.sh --run` (including live `tensorast add --all` recipe fetches across all `40` grammars and `tensor-node` N-API `node_core.js`), and landed cross-platform fixes in `tensor-syntax::store::write_once` and `crates/tensor-adapter/src/protocol.rs` ahead of future Windows qualification on the roadmap.
