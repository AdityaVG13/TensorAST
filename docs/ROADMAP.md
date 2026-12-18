# TensorAST Roadmap

These workstreams can proceed in parallel. See [known issues](KNOWN_ISSUES.md) for specific defects and [benchmarks](BENCHMARKS.md) for measurements. The [workstream form](../.github/ISSUE_TEMPLATE/workstream.yml) lists the matching `area:*` labels.

## Zero dependencies (pure native Rust)

- [ ] Remove `tree-sitter` package sources from recipes, generation and installation. Use pinned upstream or bundled data. Enforce the rule in [the invariant check](../scripts/check_invariants.py).
- [ ] Remove unsafe code from every crate, including development tools and temporary exceptions in `tensor-syntax/src/arena.rs` and `tensor-ffi`, with no regressions. Replace the logger and capture-name exceptions in `tensor-syntax` and the counting allocator in `tensor-measure`. See [all exceptions](known-issues/api-packaging-and-stack.md).
- [ ] Replace `memmap2` with safe owned loading or another safe way to read installed images.
- [ ] Replace `serde_json` with shared JSON support for the compiler, adapter and JSON host. Replace `indexmap` without changing grammar rule order.
- [ ] Replace `regex-syntax` for [lexer patterns](../crates/tensor-engine/src/lexgen/pattern.rs) and [query expressions](../crates/tensor-engine/src/lexgen/regex.rs).
- [ ] Decide how to remove or isolate `napi`, `napi-derive` and `napi-build` without introducing unsafe bindings.

## Engine speed and memory

- [ ] Meet the [workspace test latency limit](known-issues/performance-and-compiler.md#workspace-test-latency-audit-failure). Wire-backed fixture caching landed for the engine binary; verify the engine binary and workspace total against both limits on Linux.
- [ ] Bring complete calls below `1.0 ms` on typical editor inputs, including first cold activation and language switches (built-in decode sharing and faster order-row validation landed).
- [ ] Reduce the cost of conflict decisions, scanner calls and lexer lookups on [clean-file outliers](known-issues/performance-and-compiler.md#post-alpha-sub-1ms-runtime-latency).
- [ ] Measure and tune [subtree reuse](../crates/tensor-engine/src/parse/reuse.rs) on edits across languages. Compare both work and latency with fresh parses.
- [ ] Keep [compiler table-cell use](known-issues/performance-and-compiler.md#compiler-table-cell-headroom) below the limit as grammars grow. Reduce intermediate LR tables rather than raising the budget.

## Recovery

- [ ] Simplify [recovery returns](../crates/tensor-engine/src/parse/recovery/session/returns.rs) toward cost-monotone convergence ordering and close remaining [external-grammar edit differences](architecture/recovery-plan.md#one-hundred-external-specifications).
- [ ] Improve [blind parity](known-issues/recovery-and-parity.md#blind-holdout-aggregate) on a fresh, isolated sample through general fixes developed on synthetic and non-holdout inputs only.

## Lexer and grammar compiler

- [ ] Fix [committed shifts](known-issues/recovery-and-parity.md#committed-shift-lr-table-splits) that diverge before recovery starts.
- [ ] Match public state IDs, error-state admission and lookahead order against the [reference observations](../corpora/engine-public-states-v1/README.md).

## Languages and recipes

- [ ] Grow the [catalog](../crates/tensor-syntax/src/facade/catalog.rs) toward every published tree-sitter grammar (about 500). A new language is a recipe and its compiled image, never engine code (41 shipped including `protobuf`). Use the [language form](../.github/ISSUE_TEMPLATE/add-language.yml) for requests.
- [ ] Keep upstream revisions current. Grow the declarative scanner model until every upstream external scanner can be expressed as data, with no per-language code.
- [ ] Reject stale embedded images when scanner or query inputs change (open PR #38).

## Drop-in syntax and query API

- [ ] Match capture-pair predicates and invalid UTF-8 behavior in query predicates against the reference.
- [ ] Check the declarative scanner's heredoc expansion and label prefixes, newline change flags, implicit extras and edit deletion boundaries against repeatable reference cases for every grammar.

## Bindings and platforms

- [ ] Qualify [the Node addon](../crates/tensor-node/CONTRACT.md) binaries on Linux, macOS and Windows, prepare npm publication and evaluate asynchronous calls. The package layout, loader and TypeScript declarations are in place.
- [ ] Qualify first-party [C99 ABI](../crates/tensor-ffi/CONTRACT.md) and [Go bindings](../bindings/go/README.md) on macOS and Windows (shipped on Linux `x86_64`), replace or wrap the unsafe C interface without unsafe code, and add Python and browser WebAssembly support.
- [ ] Finish Windows qualification beyond CI builds, workspace tests and Node smoke: verify live store installation, automatic bootstrap, SDK extraction and packaged Windows artifacts.
- [ ] Refresh Linux [native](../scripts/verify-native.sh) and [SDK](../scripts/verify-sdk.sh) checks on the current images. Verify live automatic bootstrap separately. Assess `crates.io` readiness without assuming publication.

## Semantic workspace and agent token efficiency

- [ ] Offer compact CLI and agent views with selected fields, shared paths and less framing. Price the actual output, including module rows, in [lens budgets](../crates/tensor-lens/CONTRACT.md).
- [ ] Reuse [language server sessions](../crates/tensor-adapter/CONTRACT.md) and send `didChange` instead of starting a new server and rereading every file on each edit.
- [ ] Expose LSP evidence, split and merge, cross-file bindings, custom language loading, cancellation and deadlines through [JSON](../crates/tensor-codemode/CONTRACT.md) and Node. Explore import and module resolution in the [index](../crates/tensor-index/CONTRACT.md).
- [ ] Add multi-parent history, merges and collection of unreachable blobs in the [epoch store](../crates/tensor-epoch/CONTRACT.md).
- [ ] Persist views across sessions with valid dependency checks. Support optional receipt signatures.

## Formal verification (TLA+ and Lean)

The first bounded TLC models are in [`formal/`](../formal/README.md): epoch publication, recovery and repair (modeling `c46390a4`), and the fuel charged by the parse and recovery loops. They do not cover `CURRENT` journal-position ordering, blob GC, livelocks, cost convergence or scanner rollback, so the items below stay open.

- [ ] Model epoch publication, crash recovery and fork detection in TLA+. Extend the model to cover journal-position ordering in `CURRENT` and prove collection keeps every blob reachable from a committed or active epoch.
- [ ] Model bounded parser fuel in TLA+. Extend the model to check recovery termination, cost ordering and rollback of scanner state.
- [ ] Model workspace branch isolation, `Foam` invalidation, cache horizons and `Orbit` and `Worldline` transitions in TLA+.
- [ ] Prove in Lean that accepted `.tlang` tables stay in bounds and incremental reuse agrees with a fresh parse under its lookahead and scanner conditions.
- [ ] Prove relation contraction laws, evidence ordering and receipt digest binding in Lean. Show that incomplete coverage cannot prove absence.
- [ ] Connect the models to Rust bounds and panic checks for engine and storage code. Evaluate Kani or translation to Lean with Aeneas.
