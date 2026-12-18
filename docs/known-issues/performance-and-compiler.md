# Performance, test latency, and compiler headroom

All measurements here come from [`docs/BENCHMARKS.md`](../BENCHMARKS.md) on the Linux `x86_64` verification host (`Intel Core i7-10710U @ 1.10GHz`, 12 logical cores). None have been extrapolated across machines or profiles.

Three performance problems are open today: an immediate CI/gate blocker in the workspace test latency audit, the Post-Alpha sub-1ms end-to-end parse target, and tight table-cell headroom during grammar compilation for four large grammars.

## Workspace test latency audit failure

All 757 active tests pass, yet [`scripts/test_latency_audit.py`](../../scripts/test_latency_audit.py) (`--profile test-fast --sample-per-test tensor_engine`) fails at the Alpha checkpoint. Earlier suite optimization dropped total wall time from `170.25s` down to `4,657.62 ms`, comfortably inside the `6,500.00 ms` limit. After regenerating the 40 `.tlang.gz` images and adding Waves 3-7 tests (+27 tests), total execution time rose to `11,768.32 ms`.

| Binary | Prior optimized wall time | Alpha checkpoint wall time | Limit | Status |
|---|---:|---:|---:|---|
| `tensor-syntax::api` | (`248.06 ms` after Stage 3B) | `5,446.07 ms` | (in workspace sum) | Regression (`22x` slower; 46.3% of suite) |
| `tensor-syntax::roster` | `3,366.07 ms` | `4,422.87 ms` | `4,500.00 ms` | Passing at 98.3% of limit |
| `tensor-engine::engine` | `752.26 ms` | `1,488.80 ms` | `1,200.00 ms` | Failing (`+288.80 ms` over limit) |
| `tensor-engine::tensor_engine` (lib) | `64.19 ms` (Stage 3B) | `139.66 ms` | (in workspace sum) | `p50=1,831.4 us`, `max=83.6 ms` |
| **Workspace total** | **`4,657.62 ms`** | **`11,768.32 ms`** | **`6,500.00 ms`** | **Failing (`+5,268.32 ms` over limit)** |

- [ ] Profile `tensor-syntax::api` (`87` tests, [`crates/tensor-syntax/tests/api.rs`](../../crates/tensor-syntax/tests/api.rs)) to find why wall time rose from `248.06 ms` (`55` tests) to `5,446.07 ms` (`87` tests). Inspect whether newly added contract/family tests bypass `OnceLock` caches, decompress embedded `.tlang.gz` images repeatedly across processes/fixtures, or run heavy queries under `test-fast`.
- [ ] Profile `tensor-engine::engine` (`417` tests, [`crates/tensor-engine/tests/engine.rs`](../../crates/tensor-engine/tests/engine.rs)) and bring execution back under `1,200.00 ms` without dropping assertion coverage.
- [ ] Give `tensor-syntax::roster` ([`crates/tensor-syntax/tests/roster.rs`](../../crates/tensor-syntax/tests/roster.rs)) headroom below `4,500.00 ms` (currently at `4,422.87 ms`) and inspect `lexgen::unified_dfa::tests::widened_portable_flags_stay_distinct_across_shared_symbol_modes_and_partitions`, which accounted for `83.6 ms` (the max single-test latency in `tensor-engine --lib`, against a net `p50` of `1,831.4 us`).

## Post-alpha sub-1ms runtime latency

Sub-1ms complete-call latency (including cold load and language switches) is the explicit Post-Alpha target once parity and native/SDK qualification are green. Across the 93 clean files in `corpora/engine-perf-v1` (31 languages at ~2 KB, ~10 KB, and ~40 KB, measured via [`crates/tensor-engine/examples/bench.rs`](../../crates/tensor-engine/examples/bench.rs) with `--release --storage owned --samples 21`), `17 / 31` ~2 KB files finish cold under `1.0 ms` and `29 / 31` stay under `1.0 ms` at `warm_p99`. Medium and large files sit much higher: median `cold_p50` / `warm_p50` is `2.71 ms` / `1.97 ms` at 10 KB and `8.24 ms` / `7.56 ms` at 40 KB, with `396.83 ms` cumulative `warm_p50` across all 93 files vs `394.23 ms` in the wire-format baseline (`+0.66%`).

- [ ] Cut cold `.tlang` load time below `1.0 ms` on multi-megabyte grammars (`crates/tensor-engine/src/langfile/`). Today `load_p50` exceeds `1.0 ms` on `scala` (`1,248.0 us`, `12,984 KB` raw), `ocaml_interface` (`1,167.2 us`, `7,910 KB` raw), and `ocaml` (`1,104.2 us`, `8,038 KB` raw) even before parsing begins, driven by eager section decoding, bounds checks, and accelerator index setup across packed `.tlang` tables.
- [ ] Investigate extreme per-byte parse outliers: `cpp` 40 KB (`49.79 ms` warm, `1,244.9 ns/B`), `perl` 10 KB (`10.23 ms` warm, `1,190.5 ns/B`), `dart` 10 KB (`9.79 ms` warm, `963.2 ns/B`), `elixir` 2 KB (`1.42 ms` warm, `689.1 ns/B`), and `moonbit` 40 KB (`67.22 ms` `warm_max` outlier in the separator-closer run). By comparison, `typescript` 40 KB parses at `44.0 ns/B` and `javascript` 10 KB parses at `45.2 ns/B`. Sampled causes (2026-12-16 profiles, `UNREPRODUCIBLE`: the profiler command and host are not recorded): `elixir` 2 KB spends 73% of samples in declared-conflict decisions (`decide_context` from `select_action`), `cpp` 40 KB 84% in decisions under recovery (`resolve_insertion_action` then `decide_owner`), and `perl` 10 KB in direct-lex walks (the masked lexer walks, then those behind `entry_is_widened_portable`). Sharing accept reachability across a parse cut `tsx` 2 KB from `32.28M` to `10.12M` instructions per parse (`UNREPRODUCIBLE`: the `/usr/bin/time -l` invocation and host are not recorded).
- [ ] Measure and tune real incremental reparse reuse in [`crates/tensor-engine/src/parse/reuse.rs`](../../crates/tensor-engine/src/parse/reuse.rs). Current tests establish that `parse_with_old_tree` produces the same tree as a fresh parse, not that typical edits actually achieve proportional incremental speedup across languages.
- [ ] Keep observed parses off the per-charge slow path. With a cancellation flag, timeout, logger or progress callback set, every work charge computes a source point ([`control.rs`](../../crates/tensor-engine/src/control.rs) `unobserved`), so a cancellation flag alone made a 1.10 MB JSON array parse about 5 times slower (`1,131 ms` against `227 ms`). `UNREPRODUCIBLE`: measured for PR #20 (best of 3, test profile); the harness is not checked in.

## Compiler table-cell headroom

All 40 catalog grammars compile cleanly within `CompileLimits` ([`crates/tensor-engine/src/compile/control.rs`](../../crates/tensor-engine/src/compile/control.rs)), taking `8m16s` end-to-end in release mode. Peak allocations dropped meaningfully earlier (`scala` dropped from `9.07 GB` to `8.70 GB`, `67.5%` of the `12 GiB` limit), yet four grammars stay above `80%` of the `134,217,728` `max_table_cells` cap:

| Grammar | Work (`M` / 8,589.9M) | Table cells (`M` / 134.22M) | Cumulative alloc |
|---|---|---|---|
| `scala` | `2,984.1M` (`34.7%`) | `119.78M` (`89.2%`) | `8.70 GB` (`67.5%`) |
| `csharp` | `1,779.1M` (`20.7%`) | `119.00M` (`88.7%`) | `5.34 GB` (`41.4%`) |
| `zig` | `755.5M` (`8.8%`) | `117.98M` (`87.9%`) | `4.37 GB` (`33.9%`) |
| `julia` | `1,709.4M` (`19.9%`) | `112.52M` (`83.8%`) | `5.63 GB` (`43.7%`) |

- [ ] Shrink peak table-cell expansion during LR construction and minimization (`lr/` and `compile/assemble/minimize.rs`) so future upstream grammar bumps on `scala`, `csharp`, `zig`, or `julia` have safe headroom below `CompileErrorKind::Resource`.

## Recent performance work completed

- [x] Added per-language `OnceLock` `QueryStructureIndex` in `tensor-engine` and process-cached `PACKS` / `TAG_CONFIGS` in `tensor-syntax`, speeding up the four slowest syntax query tests by `36.77x` (`72.81s` to `1.98s`).
- [x] Cut compiler allocations and compile wall time using `FinishScratch` buffer reuse, `Rc<[Config]>` subset interning, per-split `CellInterner` rows, single-pass `build_reuse_rivals`, and memoized `pair_walks`.
- [x] Consolidated `tensor-engine` integration test binaries and sharded `tensor-syntax` / `tensor-identity` test runners into parallel focused modules.
