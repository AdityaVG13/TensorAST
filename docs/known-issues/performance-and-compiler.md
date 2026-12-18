# Performance, test latency, and compiler headroom

The figures below are the Linux `x86_64` measurements in [Benchmarks](../BENCHMARKS.md). They are not estimates for other hosts.

## Workspace test latency audit failure

The [test-fast audit](../../scripts/test_latency_audit.py) recorded `11,768.32 ms` against a `6,500.00 ms` limit. The engine binary also exceeded its own limit.

- [ ] Reduce the largest contributor to the total, `tensor-syntax::api` at `5,446.07 ms`. It has no separate limit.
- [ ] Bring `tensor-engine::engine` from `1,488.80 ms` below `1,200.00 ms` without losing coverage (open PR #41).

## Post-alpha sub-1ms runtime latency

The target covers loading and parsing, including language switches. On the [clean-file benchmark](../../crates/tensor-engine/examples/bench.rs), `17 / 31` small files finish cold in under `1.0 ms`. At the same size, about 2 KB, `29 / 31` stay under `1.0 ms` at `warm_p99`.

- [ ] Bring cold activation of large `.tlang` files below `1.0 ms`. Built-in decode sharing and faster 64-bit order-row checks landed, while first load and activation of large files still need separate work.
- [ ] Reduce the slowest per-byte cost and the warm maximum across the whole roster ([outliers](../BENCHMARKS.md)). Check conflict decisions, scanner calls and lexer lookups. Share repeated lexer reachability checks across a parse (open PR #44).
- [ ] Avoid repeated lexer walks and needless progress calculations on broken input (open PR #35). Reuse identical repair decisions when recovery joins paths (open PR #50).
- [ ] Avoid rescanning siblings and counting whole subtrees on cursor moves. Skip irrelevant subtrees in bounded queries (open PR #54).
- [ ] Measure [incremental reuse](../../crates/tensor-engine/src/parse/reuse.rs) on typical edits. Compare work and elapsed time against a fresh parse of the same text.
- [ ] Keep observed parses off the per-charge slow path. With a cancellation flag, timeout, logger or progress callback set, every work charge computes a source point ([`control.rs`](../../crates/tensor-engine/src/control.rs) `unobserved`), so a cancellation flag alone made a 1.10 MB JSON array parse about 5 times slower (`1,131 ms` against `227 ms`). `UNREPRODUCIBLE`: measured for PR #20 (best of 3, test profile); the harness is not checked in.

## Compiler table-cell headroom

The [compiler budget](../../crates/tensor-engine/src/compile/control.rs) counts table cells across stages, not just the size of the final tables. Large grammars leave little room for new rules.

- [ ] Reduce intermediate cells in [LR construction](../../crates/tensor-engine/src/lr/construct.rs) and [minimization](../../crates/tensor-engine/src/lr/minimize.rs) without raising `max_table_cells`.
