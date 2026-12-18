# Known issues and open work

See the [benchmarks](BENCHMARKS.md) for measurements, the [roadmap](ROADMAP.md) for planned work and [Contributing](../CONTRIBUTING.md) for patch and verification rules. Rejected approaches belong in the [dead ends log](known-issues/dead-ends.md).

## Engine law gaps

- [ ] Remove unsafe code from every crate with no regressions. `tensor-measure` uses it for allocation counts. `tensor-syntax` uses it for the logger, query names and memory mapping. The query capture arena (`crates/tensor-syntax/src/arena.rs`) and C interface (`crates/tensor-ffi`) are approved as temporary exceptions for now and must be replaced later with no regressions. See [unsafe code and packaging](known-issues/api-packaging-and-stack.md).
- [ ] Remove `tree-sitter` package sources from [recipes and the installer](known-issues/api-packaging-and-stack.md#tree-sitter-package-sources-in-recipes). Reject them in the invariant check.

## Recovery and parity

- [ ] Simplify [recovery returns](known-issues/recovery-and-parity.md#open-work-by-mechanism), close remaining external-grammar edit differences, and recheck [Perl 663](known-issues/recovery-and-parity.md#perl-663-one-opener-read-three-times) when the Perl reference updates.
- [ ] Close the remaining `65 / 663` aggregate holdout differences on a [fresh, isolated sample](known-issues/recovery-and-parity.md#blind-holdout-aggregate) and keep held-out probes out of routine tests.

## Performance and compiler headroom

- [ ] Bring the [test latency audit](known-issues/performance-and-compiler.md#workspace-test-latency-audit-failure) under both limits. Wire-backed engine fixture caching landed, and the engine binary and workspace total still need a fresh Linux audit run.
- [ ] Reduce [cold load and parse latency](known-issues/performance-and-compiler.md#post-alpha-sub-1ms-runtime-latency). Measure typical edit costs and reduce repeated work during parsing, recovery and queries.
- [ ] Reduce [compiler table-cell use](known-issues/performance-and-compiler.md#compiler-table-cell-headroom) so grammar updates fit within the budget.

## Public API and distribution

- [ ] Close [syntax and query gaps](known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps) in state numbering, lookahead order, edits and predicates.
- [ ] Refresh Linux SDK checks, finish Windows SDK extraction, live bootstrap and release qualification (Windows builds, workspace tests and Node smoke now run in CI) and finish [platform and registry work](known-issues/api-packaging-and-stack.md#drop-in-platform-and-registry-readiness), including npm publication for Node (package layout and TypeScript types are in place; prebuilt binaries and npm publication remain).
- [ ] Verify [automatic installation](known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification) and reject stale scanner and query images (open PR #38).

## Storage and workspace

- [ ] Address [workspace limits](known-issues/api-packaging-and-stack.md#storage-semantic-and-host-stack-l0-and-l7-l13) in history, cross-file indexing, language server reuse, token budgets, caching and host controls.
