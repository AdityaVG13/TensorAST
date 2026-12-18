# TensorAST Roadmap

These workstreams can proceed in parallel. See [known issues](KNOWN_ISSUES.md) for specific defects and [benchmarks](BENCHMARKS.md) for measurements. The [workstream form](../.github/ISSUE_TEMPLATE/workstream.yml) lists the matching `area:*` labels.

## Zero dependencies (pure native Rust)

- [ ] Remove `tree-sitter` package sources from recipes, generation and installation. Use pinned upstream or bundled data. Enforce the rule in [the invariant check](../scripts/check_invariants.py).
- [ ] Remove unsafe code from every crate, including development tools. Replace the logger and capture-name exceptions in `tensor-syntax` and the counting allocator in `tensor-measure`. See [all exceptions](known-issues/api-packaging-and-stack.md).
- [ ] Replace `bumpalo` and `streaming-iterator` in the syntax facade (open PR #33). The proposed capture arena still needs a safe implementation.
- [ ] Replace `miniz_oxide` for build-time compression, image loading and archive extraction (open PR #45).
- [ ] Replace `memmap2` with safe owned loading or another safe way to read installed images.
- [ ] Replace `serde_json` with shared JSON support for the compiler, adapter and JSON host. Replace `indexmap` without changing grammar rule order.
- [ ] Replace `regex-syntax` for [lexer patterns](../crates/tensor-engine/src/lexgen/pattern.rs) and [query expressions](../crates/tensor-engine/src/lexgen/regex.rs).
- [ ] Decide how to remove or isolate `napi`, `napi-derive` and `napi-build` without introducing unsafe bindings.

## Engine speed and memory

- [ ] Meet the [workspace test latency limit](known-issues/performance-and-compiler.md#workspace-test-latency-audit-failure). Bring the engine binary within its own limit (open PR #41).
- [ ] Bring complete calls below `1.0 ms` on typical editor inputs, including cold activation and language switches. Share built-in decodes and reduce validation work (open PR #42).
- [ ] Reduce the cost of conflict decisions, scanner calls and lexer lookups on [clean-file outliers](known-issues/performance-and-compiler.md#post-alpha-sub-1ms-runtime-latency). Reuse lexer reachability results (open PR #44).
- [ ] Avoid repeated work on broken input in the lexer and progress reporting (open PR #35) and in joined repair decisions (open PR #50).
- [ ] Reduce repeated subtree walks in cursor navigation and ranged queries (open PR #54).
- [ ] Measure and tune [subtree reuse](../crates/tensor-engine/src/parse/reuse.rs) on edits across languages. Compare both work and latency with fresh parses.
- [ ] Keep [compiler table-cell use](known-issues/performance-and-compiler.md#compiler-table-cell-headroom) below the limit as grammars grow. Reduce intermediate LR tables rather than raising the budget.

## Recovery

- [ ] Compare repair costs without losing distinct callers (open PR #23). Keep local errors inside their enclosing expressions (open PR #24) and preserve completed rows (open PR #25).
- [ ] Use the error state to classify extras (open PR #32). Preserve hidden extra children in the tree (open PR #47).
- [ ] Resolve missing tokens and return choices at EOF. Preserve final leaf reductions (open PR #46) and charge missing tokens inside unfinished extras (open PR #48).
- [ ] Close the [remaining malformed-input cases](known-issues/recovery-and-parity.md#open-work-by-mechanism), including layout, enclosure folding and unknown byte runs. Check that repairs generalize to unseen grammars (open PR #26).
- [ ] Resolve duplicate and quarantined replay pins. Improve [blind parity](known-issues/recovery-and-parity.md#blind-holdout-aggregate) through general fixes developed on synthetic and non-holdout inputs only.

## Lexer and grammar compiler

- [ ] Unify token borrowing across modes without bypassing scanner masks. Preserve declaration identity and context (open PR #21). Admit nonconflicting separator-led tokens in error mode (open PR #34).
- [ ] Fix [committed shifts](known-issues/recovery-and-parity.md#committed-shift-lr-table-splits) that diverge before recovery starts.
- [ ] Match public state IDs, error-state admission and lookahead order against the [reference observations](../corpora/engine-public-states-v1/README.md).
- [ ] Make `prepared_identity` independent of the storage layout so compiled and loaded languages can share incremental work (open PR #31).

## Languages and recipes

- [ ] Grow the [catalog](../crates/tensor-syntax/src/facade/catalog.rs) toward every published tree-sitter grammar (about 500). A new language is a recipe and its compiled image, never engine code (first new one: open PR #53). Use the [language form](../.github/ISSUE_TEMPLATE/add-language.yml) for requests.
- [ ] Keep upstream revisions current. Grow the declarative scanner model until every upstream external scanner can be expressed as data, with no per-language code. Keep every scanner frame (quotes, interpolations, heredoc labels) on one ordered stack bounded only by fuel (open PR #49).
- [ ] Reject stale embedded images when scanner or query inputs change (open PR #38).
- [ ] Fill the [missing query packs](known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification) where the language supports them (open PR #28).
- [ ] Expose compressed embedding in the Node, JSON and measurement crates (open PR #36).

## Drop-in syntax and query API

- [ ] Match [changed ranges](../crates/tensor-engine/src/tree/edit.rs) across hidden nodes, extras and edit boundaries (open PR #43).
- [ ] Keep decoded input, included ranges and edits in the caller's coordinates (open PR #22).
- [ ] Match progress callback timing on tiny inputs. Publish DOT output only after the final cancellation check (open PR #20).
- [ ] Fix runtime-only regex matching for optional suffixes (open PR #19). Match capture-pair predicates and invalid UTF-8 behavior against the reference.
- [ ] Check the declarative scanner's heredoc expansion and label prefixes, newline change flags, implicit extras and edit deletion boundaries against repeatable reference cases for every grammar.

## Bindings and platforms

- [ ] Package [the Node addon](../crates/tensor-node/CONTRACT.md) with a loader and TypeScript types (open PR #39). Qualify binaries on Linux, macOS and Windows, prepare npm publication and evaluate asynchronous calls.
- [ ] Qualify first-party [C99 ABI](../crates/tensor-ffi/CONTRACT.md) and [Go bindings](../bindings/go/README.md) on macOS and Windows (shipped on Linux `x86_64`), replace or wrap the unsafe C interface without unsafe code, and add Python and browser WebAssembly support.
- [ ] Qualify Windows builds and tests (open PR #40). Verify file URIs, live store installation, automatic bootstrap, SDK extraction and Node loading on Windows.
- [ ] Refresh Linux [native](../scripts/verify-native.sh) and [SDK](../scripts/verify-sdk.sh) checks on the current images. Verify live automatic bootstrap separately. Assess `crates.io` readiness without assuming publication.

## Semantic workspace and agent token efficiency

- [ ] Offer compact CLI and agent views with selected fields, shared paths and less framing. Price the actual output, including module rows, in [lens budgets](../crates/tensor-lens/CONTRACT.md).
- [ ] Reuse [language server sessions](../crates/tensor-adapter/CONTRACT.md) and send `didChange` instead of starting a new server and rereading every file on each edit.
- [ ] Expose LSP evidence, split and merge, cross-file bindings, custom language loading, cancellation and deadlines through [JSON](../crates/tensor-codemode/CONTRACT.md) and Node. Explore import and module resolution in the [index](../crates/tensor-index/CONTRACT.md).
- [ ] Prevent stale repairs and torn journal entries from rolling back the [epoch store](../crates/tensor-epoch/CONTRACT.md) (open PR #29). Add multi-parent history, merges and collection of unreachable blobs.
- [ ] Persist views across sessions with valid dependency checks. Support optional receipt signatures.

## Formal verification (TLA+ and Lean)

- [ ] Model epoch publication, crash recovery and fork detection in TLA+ (open PR #30). Extend the model to prove collection keeps every blob reachable from a committed or active epoch.
- [ ] Model bounded parser fuel in TLA+ (open PR #30). Check recovery termination, cost ordering and rollback of scanner state.
- [ ] Model workspace branch isolation, `Foam` invalidation, cache horizons and `Orbit` and `Worldline` transitions in TLA+.
- [ ] Prove in Lean that accepted `.tlang` tables stay in bounds and incremental reuse agrees with a fresh parse under its lookahead and scanner conditions.
- [ ] Prove relation contraction laws, evidence ordering and receipt digest binding in Lean. Show that incomplete coverage cannot prove absence.
- [ ] Connect the models to Rust bounds and panic checks for engine and storage code. Evaluate Kani or translation to Lean with Aeneas.
