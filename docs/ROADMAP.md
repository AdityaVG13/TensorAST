# TensorAST Roadmap

TensorAST is organized as a fluid set of independent workstreams rather than strict sequential milestones. Contributors can pick up a speed optimization, a recovery mechanism, a new language recipe, a native dependency replacement, or a language binding without waiting for another track to finish first.

Current measurements live in [the benchmarks ledger](BENCHMARKS.md), system rules live in [the architecture overview](architecture/README.md), and concrete defects alongside approaches that have already failed live in [the known issues guide](KNOWN_ISSUES.md).

## Category overview

| Category | GitHub label | Primary areas | Issue template |
|---|---|---|---|
| [Zero dependencies](#zero-dependencies-pure-native-rust) | `area:zero-deps` | `tensor-syntax`, `tensor-engine`, `tensor-adapter`, `tensor-codemode` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Engine speed and memory](#engine-speed-and-memory) | `area:speed` | `langfile/`, `parse/`, `lr/`, `lexgen/` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Recovery](#recovery) | `area:recovery` | `parse/recovery/`, `parse/input/symbolic.rs` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Lexer and grammar compiler](#lexer-and-grammar-compiler) | `area:lexer-compiler` | `lexgen/`, `lexer/`, `lr/`, `compile/assemble/` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Languages and recipes](#languages-and-recipes) | `area:languages` | `grammars/`, `recipes/`, `scan/`, `catalog.rs`, `build.rs` | [Add a language](../.github/ISSUE_TEMPLATE/add-language.yml) |
| [Drop-in syntax and query API](#drop-in-syntax-and-query-api) | `area:api` | `tree/`, `query/`, `language.rs`, `tensor-syntax` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Bindings and platforms](#bindings-and-platforms) | `area:bindings-platforms` | `tensor-node`, `tensor-syntax/store/`, host toolchains | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Semantic workspace and agent efficiency](#semantic-workspace-and-agent-token-efficiency) | `area:semantic-workspace` | `tensor-epoch`, `tensor-identity` through `tensor-codemode` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |
| [Formal verification (TLA+ and Lean)](#formal-verification-tla-and-lean) | `area:formal-verification` | `langfile/`, `parse/recovery/`, `parse/reuse.rs`, `tensor-epoch`, `tensor-relation`, `tensor-cache` | [Workstream task](../.github/ISSUE_TEMPLATE/workstream.yml) |

## Zero dependencies (pure native Rust)

Ten of the fifteen workspace crates (`L0`, `L7-L12`, and `tensor-measure`) already link zero external libraries across all features, and eleven of fifteen do so when `tensor-engine` builds without its optional `compiler` feature. The remaining goal is replacing every external library crate across the compiler, syntax facade, and adapters with native workspace implementations. (`curl` is treated purely as an install-time download helper in `store::add`, not as a program dependency.)

- [ ] Replace `miniz_oxide` in `tensor-syntax` (`build.rs`, `.tlang.gz` loading, and tarball extraction) with a native DEFLATE/gzip decoder or native compressed framing (`crates/tensor-syntax/src/facade/gzip.rs`, `crates/tensor-syntax/src/store/tar.rs`).
- [ ] Replace `bumpalo` in [`crates/tensor-syntax/src/facade/query.rs`](../crates/tensor-syntax/src/facade/query.rs) with a small native chunked bump arena for capture slices.
- [ ] Replace `streaming-iterator` in [`crates/tensor-syntax`](../crates/tensor-syntax/CONTRACT.md) with a native streaming-iterator trait.
- [x] Replace `filedescriptor` on Unix DOT-graph export in `tensor-syntax` using `std::os::fd`.
- [ ] Replace optional `memmap2` in [`crates/tensor-syntax/src/store/map.rs`](../crates/tensor-syntax/src/store/map.rs) with either a thin native OS file-mapping wrapper or pure `std` owned loading.
- [ ] Replace `serde_json` across `tensor-engine` (`feature = "compiler"`), `tensor-adapter`, and `tensor-codemode` with one shared native JSON parser and serializer.
- [ ] Replace `indexmap` in `tensor-engine` (`feature = "compiler"`) with a native insertion-ordered map preserving grammar rule order.
- [ ] Replace `regex-syntax` in `tensor-engine` (`feature = "compiler"`) with a native regex AST parser feeding [`crates/tensor-engine/src/lexgen/nfa.rs`](../crates/tensor-engine/src/lexgen/nfa.rs) and `query/text.rs`.
- [ ] Evaluate replacing `napi`, `napi-derive`, and `napi-build` inside `tensor-node` with raw Node-API C symbols, or keeping Node ABI glue strictly isolated to the optional Node wrapper.

## Engine speed and memory

Once alpha parity and native/SDK checks settle, runtime parsing targets sub-1ms complete-call latency across typical editor files while keeping grammar compilation fast and comfortably within memory bounds.

- [ ] Bring cold `.tlang` activation below `1.0 ms` on multi-megabyte grammars (`8-13 MB` raw artifacts currently spend `1.10 ms` to `1.25 ms` in load and index setup alone) by reworking [`crates/tensor-engine/src/langfile/`](../crates/tensor-engine/CONTRACT.md#language-file-contract) validation and section layout.
- [ ] Profile and rewrite hot parse and `DecisionPlan` conflict paths on high per-byte cost outliers (`cpp`, `perl`, `dart`, `moonbit`) to move them closer to the `44-45 ns/B` tier seen on `typescript` and `javascript`.
- [ ] Measure and optimize real work reuse during incremental reparses in [`crates/tensor-engine/src/parse/reuse.rs`](../crates/tensor-engine/src/parse/reuse.rs) rather than verifying only tree equality against fresh parses.
- [ ] Compress intermediate LR construction and minimization table expansion so the four tightest grammars (`83.8%` to `89.2%` of the `134.22M` `max_table_cells` ceiling in [the benchmarks ledger](BENCHMARKS.md)) retain wide compilation headroom.

## Recovery

Clean inputs already match at `100%`. At the Alpha checkpoint all remaining differential misses (`45` fixable live non-holdout rows and `66` aggregate blind holdout rows) sat inside malformed-input error recovery. The [shared repair replay](architecture/recovery-plan.md#shared-repair-replay) matches 40 of the 41 cases left after the pilot; the last, [Perl 663](known-issues/recovery-and-parity.md#perl-663-one-opener-read-three-times), traces to the reference's scanner. Contributors working here should check [the dead ends log](known-issues/dead-ends.md) first so effort goes into unifying underlying rules rather than stacking narrow per-row predicates.

- [ ] Simplify [`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../crates/tensor-engine/src/parse/recovery/session/returns.rs) toward cost-monotone convergence ordering instead of stacked order-dependent special cases.
- [x] Close the remaining non-holdout malformed-recovery clusters (`perl`, `python_v0_20_4`, `ocaml_type`, `julia`, `moonbit`, `dart`, `r`, `go`, `php`, `typescript`, `elixir`) via general mechanisms paired with `<15`-token synthetic tests ([details](known-issues/recovery-and-parity.md#open-work-by-mechanism)).
- [ ] Lift aggregate blind holdout parity above `90.05%` (`597 / 663`) exclusively through universal compiler, lexer, and recovery fixes while keeping strict holdout isolation intact.

## Lexer and grammar compiler

Several recovery and public-table divergences begin upstream of the parse recovery loop, inside lexical mode construction and LR table generation.

- [ ] Unify lexical borrowing across `donors.rs`, `pattern_loans.rs`, `receiver.rs`, and `UnifiedAccept` in `crates/tensor-engine/src/lexgen/` so closer and literal lending works cleanly alongside external scanner masks (`kotlin`, `ocaml`, `moonbit`).
- [ ] Fix committed-shift LR table splits (`crates/tensor-engine/src/lr/conflicts.rs`, `construct.rs`) where divergences begin on normal shift actions rather than in error recovery (`tsx`, `typescript_v0_20_3`).
- [ ] Align public parser-state graphs and lookahead ordering (`crates/tensor-engine/src/compile/assemble/states.rs`) with upstream compatibility expectations where needed.

## Languages and recipes

The long-term goal is supporting all programming, configuration, query, and markup languages. We prioritize the most widely used programming languages first beyond the 40 shipped recipes, and welcome anyone contributing or requesting other languages whenever they have a real use case.

Adding a language requires zero per-language Rust parser or recovery code: supply grammar data (`grammar.json`, plus optional declarative `scanner.json` and `.scm` query packs), compile a `.tlang` file, register one row in [`crates/tensor-syntax/src/facade/catalog.rs`](../crates/tensor-syntax/src/facade/catalog.rs), and verify it works cleanly against the shared engine.

- [ ] Expand the catalog with widely used programming and ecosystem languages not yet in the 40-row roster (for example: `sql`, `markdown`, `dockerfile`, `protobuf`, `graphql`, `nix`, `vue`, `svelte`, `clojure`, `erlang`, `objective_c`, `powershell`, `cmake`), plus specialized formats contributed through [Add a language](../.github/ISSUE_TEMPLATE/add-language.yml).
- [ ] Add build-time staleness checks in [`crates/tensor-syntax/build.rs`](../crates/tensor-syntax/build.rs) so edits to `scanner.json` or query packs cannot leave stale `.tlang.gz` artifacts embedded without warning.
- [ ] Keep pinned upstream grammar recipes fresh and add reusable declarative scanner primitives under `crates/tensor-engine/src/scan/` only when a new language family genuinely requires one.
- [x] Author the query packs no pinned upstream source ships (`tags.scm` for `css`, `hcl`; `highlights.scm` for `hcl`, `kotlin`, `perl`; `yaml_v0_5_0` takes tree-sitter-yaml v0.7.2's `highlights.scm`; `html` and `json` have no tags) so every shipped language participates uniformly in `Tree::tags` and structural indexing.

## Drop-in syntax and query API

- [ ] Match upstream `Language::subtypes_for_supertype` declarations across all catalog recipes (`crates/tensor-engine/src/compile/assemble/subtypes.rs`, `language.rs`).
- [ ] Close `Tree::changed_ranges` discrepancies seen on multi-language edit sweeps in [`crates/tensor-engine/src/tree/edit.rs`](../crates/tensor-engine/src/tree/edit.rs).
- [ ] Define and implement windowed `cursor.admits_start` filtering for directive-only query patterns in `emit_directives` ([`crates/tensor-engine/src/query/exec/run.rs`](../crates/tensor-engine/src/query/exec/run.rs)).
- [ ] Resolve progress/cancellation callback cadence differences on tiny inputs and remaining non-frozen edge probes (`bash` heredoc body/prefix handling, `r`/`go`/`js` edit edge cases).

## Bindings and platforms

Bindings are thin language wrappers around the Rust core so tools written in other languages can parse, query, and use workspaces natively without reimplementing the engine.

- [ ] Harden the existing Node.js native module ([`crates/tensor-node`](../crates/tensor-node/CONTRACT.md)) across Linux, macOS `aarch64`, and Windows, add an npm `package.json` plus TypeScript `.d.ts` definitions, and evaluate async N-API ergonomics alongside synchronous calls.
- [ ] Build first-party bindings for Python, Go, C ABI, and WebAssembly (WASM), with clean FFI patterns so more language bindings can be added later.
- [x] Qualify macOS `aarch64` native compiles, clippy, `tensor-syntax`/`tensor-adapter`/`tensor-codemode` tests, N-API module (`node_core.js`), live `tensorast add --all` recipe fetches, and downloadable Alpha SDK archive verification (`scripts/verify-native.sh --run`, `scripts/build-sdk-archive.sh`, and `scripts/verify-sdk.sh --run`).
- [ ] Qualify Windows (`x86_64-pc-windows-msvc`) native compiles, tests, `tensor-node` N-API builds, live `store::add` fetches, `build.rs` auto-bootstrap, Windows store/URI paths, refreshed Linux Alpha SDK archive verification, and `crates.io` publication prep.
- [x] Enforce workspace invariants, clippy, workspace tests, 4-way sharded engine tests, syntax feature tests, macOS `cargo check`, and Rust `1.95` floor checks on `main` and pull requests via [`.github/workflows/pr.yml`](../.github/workflows/pr.yml).

## Semantic workspace and agent token efficiency

Alongside parsing single files, TensorAST includes an upper semantic stack (`tensor-vault`, `tensor-epoch`, `tensor-identity`, `tensor-index`, `tensor-adapter`, `tensor-relation`, `tensor-receipt`, `tensor-lens`, `tensor-cache`, `tensor-codemode`, and `tensor-node` hosts) that tracks definitions across edits, builds multi-file call/binding graphs, corroborates facts through language servers, and serves bounded views to coding agents and IDEs.

When AI agents invoke TensorAST as a standalone CLI command or tool rather than linking it into a host program, output size directly sets context cost. Making every workspace and semantic view maximally token-efficient is a first-class goal here.

- [ ] Design extreme token-efficient CLI and agent projections in `tensor-lens` and `tensor-codemode`: terse line/compact formats, field stripping, path deduplication, and minimal framing overhead so agents burn as few tokens as possible per call.
- [ ] Replace the heuristic `bytes / 4` token budget estimator in [`crates/tensor-lens`](../crates/tensor-lens/CONTRACT.md) with accurate, module-aware token accounting aligned with compact outputs.
- [ ] Upgrade [`crates/tensor-adapter`](../crates/tensor-adapter/CONTRACT.md) with incremental `didChange` updates and reusable long-lived LSP child sessions so corroborating edits does not respawn a fresh server and re-read every file per call.
- [ ] Wire [`crates/tensor-adapter`](../crates/tensor-adapter/CONTRACT.md) (LSP corroboration) and missing session operations (`split`/`merge`, `ingest_cross_bindings`, `provide_language`, custom `.tlang` loading, and full per-call cancellation/timeout bounds) cleanly into `tensor-codemode` and `tensor-node`, and explore cross-file import/module indexing in `tensor-index`.
- [ ] Advance storage and verification primitives: unreferenced-blob garbage collection and multi-parent history/merges in `tensor-epoch`, persistent cross-session view caching in `tensor-cache`, and optional cryptographic signatures on `tensor-receipt`.

## Formal verification (TLA+ and Lean)

TensorAST is designed around finite state machines, explicit fuel limits, content-addressed epochs, and algebraic relation graphs, all under `#![forbid(unsafe_code)]`. That structure makes the core protocols and mathematical invariants strong candidates for machine-checked verification down the line, keeping TLA+ and Lean focused on what each proves best rather than trying to formally prove empirical third-party grammar heuristics.

- [ ] Model-check journaled epoch storage and garbage collection in TLA+ ([`crates/tensor-epoch`](../crates/tensor-epoch/CONTRACT.md)): atomic commits, crash recovery mid-write, fork detection, and reachability safety so blob GC never deletes data reachable from any committed or active epoch.
- [ ] Model-check the bounded symbolic recovery state machine in TLA+ ([`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../crates/tensor-engine/src/parse/recovery/session/returns.rs)): guaranteed termination under finite `Work` and `Invocation` fuel, absence of reduction or recovery livelocks, monotone cost convergence, and rollback isolation of transactional external scanner state.
- [ ] Model-check multi-file workspace transactions and horizon-aware caching in TLA+ ([`crates/tensor-cache`](../crates/tensor-cache/CONTRACT.md), [`crates/tensor-identity`](../crates/tensor-identity/CONTRACT.md)): private branch isolation, `Foam` invalidation soundness so stale views are never served across epoch changes, and `Orbit`/`Worldline` lifecycle transition invariants.
- [ ] Prove `.tlang` binary validator soundness and incremental reparse equivalence in Lean ([`crates/tensor-engine/CONTRACT.md`](../crates/tensor-engine/CONTRACT.md), [`crates/tensor-engine/src/parse/reuse.rs`](../crates/tensor-engine/src/parse/reuse.rs)): every accepted `.tlang` image stays structurally well-formed and in-bounds across DFA/LR tables, and subtree reuse after `InputEdit` matches fresh parsing whenever lookahead and scanner boundaries agree.
- [ ] Prove semantic relation algebra and receipt commitment laws in Lean ([`crates/tensor-relation`](../crates/tensor-relation/CONTRACT.md), [`crates/tensor-receipt`](../crates/tensor-receipt/CONTRACT.md)): semiring contraction laws, completeness-scope monotonicity (a missing edge is never upgraded into proof of absence), evidence-grade (`E0..E5`) ordering, and deterministic receipt digest binding.
- [ ] Bridge formal models to Rust implementation checks using Rust-level verification tooling (such as Kani bounded model checking or Lean translation via Aeneas) for panic-freedom and bounds safety across critical `#![forbid(unsafe_code)]` engine and storage kernels.

## How this roadmap is tracked on GitHub

This document stays high-level and tracks workstreams rather than individual PRs. Concrete execution tasks are tracked in [GitHub Issues](https://github.com/AdityaVG13/TensorAST/issues):

1. Open issues using [Workstream task or improvement](../.github/ISSUE_TEMPLATE/workstream.yml) or [Add a language](../.github/ISSUE_TEMPLATE/add-language.yml), tagged with one matching `area:*` label (`area:zero-deps`, `area:speed`, `area:recovery`, `area:lexer-compiler`, `area:languages`, `area:api`, `area:bindings-platforms`, `area:semantic-workspace`, `area:formal-verification`) plus `good first issue` or `help wanted` where appropriate.
2. Update [the known issues guide](KNOWN_ISSUES.md) and [the dead ends log](known-issues/dead-ends.md) alongside any major investigation so disproved ideas stay visible.
