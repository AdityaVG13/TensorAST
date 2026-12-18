# API, packaging, and upper stack gaps

Matching S-expressions on a static file does not qualify TensorAST as a drop-in runtime or finished platform. Several public API behaviors still differ from the reference library, current host/SDK archives need fresh verification after regenerating the 40 `.tlang.gz` images, and the upper semantic crates (`L7..L13`) carry documented scope limits in their contracts.

## Drop-in safe API baseline (shipped)

Tracked against [`crates/tensor-syntax/CONTRACT.md`](../../crates/tensor-syntax/CONTRACT.md) to drive the live compatibility meter alongside the open gaps below:

- [x] Core `Language`, `Parser`, `Tree`, `Node`, `TreeCursor`, `Node::to_sexp`, child/named/field iteration, and `LANGUAGE_VERSION = 15` (`MIN_COMPATIBLE_LANGUAGE_VERSION = 13`) support
- [x] Input encodings and slicing: UTF-8 (`&str` / `&[u8]`), UTF-16 LE/BE, chunked `parse_with`, custom `Decode` adapters, and `Parser::set_included_ranges`
- [x] Synchronous execution controls and diagnostics: `Parser::set_timeout_micros`, `ParseOptions` / `Invocation` fuel bounds, `set_cancellation_flag`, `set_logger`, and `print_dot_graphs` on Unix (`print_dot_graph` / `print_dot_graphs` take `&impl AsFd` where the reference takes `&impl AsRawFd`, so a bare `RawFd` does not compile; see the syntax contract)
- [x] Incremental edits and tree delta primitives: `InputEdit` (`edit_point`, `edit_range`), `Tree::edit`, `Tree::reparse`, and `Tree::try_reparse`
- [x] S-expression query engine: `Query`, `QueryCursor`, `QueryMatches`, `QueryCaptures`, quantifiers, predicates, `set_match_limit`, `set_max_start_depth`, `TextProvider`, and compiler-free ASCII subset
- [x] `tree-sitter-tags` compatible `tags` module (`TagsConfiguration`, `TagsContext`, `Tag`, `#strip!`, `#select-adjacent!`, `#is-not? local`)
- [x] Compiler-free `.tlang` runtime activation (`Language::from_bytes`, offline content-addressed `store`, zero `tree-sitter` C or crate dependencies)
- [x] Grammar inspection and language selection (`Language::named`, `from_path`, `from_source`, `supertypes`, `abi_version`, `grammar_digest`, `prepared_identity`)
- [x] Reference surface alignment landed in source (`QueryError` line/column formatting, `php` EOF `peek`, caller-owned `ParseState` and `LookaheadIterator`)

## Drop-in platform and registry readiness

- [x] macOS `aarch64` native tests, CLI/store `tensorast add --all` recipe builds, isolated SDK extraction (`scripts/verify-sdk.sh --run`), and N-API native addon (`node_core.js`)
- [x] Linux `x86_64` full workspace tests (`757` passed), clippy, differential parity verification, and N-API native addon (`node_core.js`)
- [ ] Linux `x86_64` refreshed SDK bundle run on regenerated `.tlang.gz` images and live `build.rs` auto-bootstrap network verification
- [ ] Windows (`x86_64-pc-windows-msvc`) host compiles, native/store/SDK tests, and `tensor-node` N-API addon qualification
- [ ] `crates.io` publication across the `14` workspace product crates
- [ ] `npm` package publication for `crates/tensor-node` (`package.json`, TypeScript `.d.ts` definitions, and prebuilt platform binaries)
- [ ] Browser/WASM compilation target plus first-party Python, Go, and C ABI bindings

## Public syntax, query, and edit API gaps

Cross-checking [the engine contract](../../crates/tensor-engine/CONTRACT.md), [the syntax contract](../../crates/tensor-syntax/CONTRACT.md), and [the master known issues ledger](../KNOWN_ISSUES.md) against current source shows five open compatibility gaps plus several non-frozen edit/probe edge cases:

- [ ] Align `Language::subtypes_for_supertype` ([`language.rs`](../../crates/tensor-engine/src/language.rs), [`subtypes.rs`](../../crates/tensor-engine/src/compile/assemble/subtypes.rs)) with declared upstream `node-types` supertypes across all 40 recipes. Early probes showed supertype `238` in `rust` reporting `[246]` from grammar productions instead of the full declared 40-id subtype set.
- [ ] Close remaining `Tree::changed_ranges` mismatches in [`crates/tensor-engine/src/tree/edit.rs`](../../crates/tensor-engine/src/tree/edit.rs) (`changed_ranges` and `collect_changed_ranges`). Checked-in `.edit` fixtures pass, yet a broader 489-case 11-language reference sweep showed 38 mismatches on the active rule (and 29 on the next-best tested alternative), where each candidate heuristic fixed one edit class and broke another.
- [ ] Investigate directive-only query window semantics in `emit_directives` ([`crates/tensor-engine/src/query/exec/run.rs`](../../crates/tensor-engine/src/query/exec/run.rs)). Pinned reference tests (`crates/tensor-syntax/tests/api/query_domains.rs`) show iterator byte windows preserve standalone directive matches, so any future windowed directive filtering must keep that pinned behavior intact.
- [ ] Establish reference rules for public parser-state graph IDs and lookahead iteration order in [`crates/tensor-engine/src/compile/assemble/states.rs`](../../crates/tensor-engine/src/compile/assemble/states.rs). At alpha, `lua` emits 284 public states against 282 in the reference, `rust` emits 3,999 against 3,825 (with row-identical state pairs requiring item-level lookahead discrimination), and `PublicStates` emits lookaheads in ascending symbol-ID order instead of the reference's non-monotonic order.
- [ ] Resolve remaining non-frozen behavioral probes recorded at the Alpha checkpoint:
  - `bash` heredoc body children (`${v}` inside `cat <<E`) and label-prefix termination (`Ex` matching leading `E`).
  - `r` zero-width `_newline` `has_changes` flag attribution (3 of 278 edit positions) and `go` whole-tree extra node count (41 of 41 positions keep identical S-expressions but omit two implicit `\n` extra wrappers).
  - `javascript` raw hidden structure inside `variable_declarator` on `let x = 1;` deletion (1 of 391 edit-query rows).
  - Progress and cancellation callback invocation cadence on tiny inputs (42-byte probe where the reference never polls progress and completes while TensorAST polls and cancels).

Earlier alpha API gaps resolved in source: `QueryError` formatting in [`query/types.rs`](../../crates/tensor-engine/src/query/types.rs) (`Query error at {row+1}:{column+1}. ...`) and the stale `php` EOF `peek` image artifact (cleared by regenerating all 40 images for the Alpha checkpoint).

## Packaging and platform qualification

[`docs/BENCHMARKS.md`](../BENCHMARKS.md) records the prior Linux `x86_64` passes of [`scripts/verify-native.sh`](../../scripts/verify-native.sh) and [`scripts/verify-sdk.sh`](../../scripts/verify-sdk.sh) before Waves 1-7 and the latest image rebuild. On macOS `aarch64`, both native verification and live SDK archive extraction pass cleanly on current `main`; Linux needs a fresh SDK pass and Windows qualification is deferred onto the [roadmap](../ROADMAP.md):

- [x] Qualify macOS `aarch64` native verification (`scripts/verify-native.sh --run`), downloadable Alpha SDK archive packaging (`scripts/build-sdk-archive.sh alpha-macos`), and full extracted SDK qualification (`scripts/verify-sdk.sh --check` and `--run`, including live `tensorast add --all` across all 40 recipes and [`crates/tensor-node/tests/node_core.js`](../../crates/tensor-node/tests/node_core.js)).
- [ ] Re-run `sh scripts/verify-native.sh --run` and `sh scripts/build-sdk-archive.sh` + `sh scripts/verify-sdk.sh --run` on Linux `x86_64` against the regenerated `.tlang.gz` images.
- [ ] Qualify Windows (`x86_64-pc-windows-msvc`) host builds, SDK extraction, and [`crates/tensor-node/tests/node_core.js`](../../crates/tensor-node/tests/node_core.js) (deferred to roadmap), and add an npm `package.json` plus TypeScript `.d.ts` definitions to `crates/tensor-node/`.
- [ ] Add missing query packs (`tags.scm` for `css`, `hcl`, `html`, `json`, `tsx_v0_20_3`; `highlights.scm` for `hcl`, `kotlin`, `perl`, `tsx_v0_20_3`, `yaml_v0_5_0`).
- [ ] Exercise remaining untested installation paths in [`crates/tensor-syntax/src/store/`](../../crates/tensor-syntax/src/store/mod.rs) and [`crates/tensor-syntax/build.rs`](../../crates/tensor-syntax/build.rs): `build.rs` auto-bootstrap downloads and native Windows host execution (NTFS read-only temp placement in `write_once` and Windows file-URI normalization in `crates/tensor-adapter/src/protocol.rs` are fixed and unit-tested offline).
- [ ] Add image-staleness detection in `tensor-syntax/build.rs` or recipe hashing when `scanner.json` or query packs change without bumping the wire format version. Currently `build.rs` checks only header magic/version and `grammar_digest`, so modified non-grammar assets can embed stale pre-edit `.tlang.gz` payloads silently unless regenerated manually.

## Storage, semantic, and host stack (`L0` and `L7-L13`)

Every crate above the syntax facade is constrained by explicit contract boundaries in its `CONTRACT.md` (overview in [`docs/architecture/stack.md`](../architecture/stack.md)). These items track real capability limits documented today rather than engine bugs:

- [ ] `tensor-epoch` (`L0`, [`CONTRACT.md`](../../crates/tensor-epoch/CONTRACT.md)): supports only a single-parent linear root chain under `CURRENT` with no multi-parent DAG, multi-writer merge, or garbage collection of unreferenced blobs in `tensor-vault`.
- [ ] `tensor-identity` & `tensor-index` (`L7-L8`, [`tensor-identity/CONTRACT.md`](../../crates/tensor-identity/CONTRACT.md), [`tensor-index/CONTRACT.md`](../../crates/tensor-index/CONTRACT.md)): structural facts stop at grade `E2` (shape and lexical scope) with no import resolution or module graphs; cross-file edges exist only when an external E3 adapter supplies matching targets, and continuity tracks explicit rename/split/merge records without clone/resurrect events.
- [ ] `tensor-adapter` (`L8`, [`CONTRACT.md`](../../crates/tensor-adapter/CONTRACT.md)): issues only `textDocument/definition` and `textDocument/hover` requests, spawns a fresh child server per single-file collection without `didChange` incremental sync or process reuse, and hashes/verifies every workspace file against disk on each non-empty collection.
- [ ] `tensor-relation` & `tensor-lens` (`L9-L11`, [`tensor-relation/CONTRACT.md`](../../crates/tensor-relation/CONTRACT.md), [`tensor-lens/CONTRACT.md`](../../crates/tensor-lens/CONTRACT.md)): binary edges only (one value per `(orbit, key)` on field planes, `bytes / 4` token budget heuristic ignoring module rows), and `Effect` / `Security` / cross-language `Polyglot` views rely on caller-supplied external fields or bindings rather than automatic type/effect inference.
- [ ] `tensor-receipt` (`L10`, [`CONTRACT.md`](../../crates/tensor-receipt/CONTRACT.md)): binds SHA-256 integrity suffixes (`TRCP` / `TIDR`) and three fixed verifier rules; it does not provide cryptographic signatures, key management, or semantic truth checking beyond what the caller proved.
- [ ] `tensor-cache`, `tensor-codemode`, & `tensor-node` (`L12-L13`, [`tensor-cache/CONTRACT.md`](../../crates/tensor-cache/CONTRACT.md), [`tensor-codemode/CONTRACT.md`](../../crates/tensor-codemode/CONTRACT.md), [`tensor-node/CONTRACT.md`](../../crates/tensor-node/CONTRACT.md)): caching is in-memory and process-local (`Cache`), `tensor-node` is synchronous N-API only (no async interface or browser/WASM build), and the JSON/Node hosts omit `tensor-adapter` LSP orchestration, `split`/`merge`, `ingest_cross_bindings`, `provide_language`, and full `Parser` cancellation/timeout controls.
- [x] Set up GitHub Actions CI checks ([`pr.yml`](../../.github/workflows/pr.yml)) running on `main` and pull requests (invariants, clippy, workspace tests, 4-way sharded engine tests, syntax feature tests, Rust `1.95` floor check, and macOS `cargo check`), archived/removed the six unreferenced experimental modules, cleaned `scripts/` bloat, and replaced the hardcoded downloader `USER_AGENT` in `store/fetch.rs`.

## `tree-sitter` package sources in recipes

[Rule 2 in CONTRIBUTING.md](../../CONTRIBUTING.md#rules-every-change-must-keep) says TensorAST depends on no `tree-sitter` package. The recipes still do:

- [ ] All 40 recipes in [`recipes/`](../../recipes/) have a `source crate tree-sitter-*` line, and 26 also have a `source npm` line for a `tree-sitter` package. When a file is not already in the store, `tensorast add` (`Fetcher::upstream` in [`store/fetch.rs`](../../crates/tensor-syntax/src/store/fetch.rs)) tries the sources in order, so it downloads the crates.io `.crate` or npm `.tgz` tarball and takes `grammar.json`, the licence and the query packs out of it. [`build.rs`](../../crates/tensor-syntax/build.rs) runs `tensorast add` the same way when it bootstraps a missing language file.
- [ ] [`scripts/generate-recipes.py`](../../scripts/generate-recipes.py) writes those lines from its `UPSTREAM` table. It looks for grammar and query files only inside crate and npm tarballs; with no package source, it bundles them as `@` files from `grammars/<dir>/`.
- [ ] [`scripts/check_invariants.py`](../../scripts/check_invariants.py) looks for `tree-sitter` only in Cargo manifests and `Cargo.lock`, so it does not see recipe sources.

Done when no recipe names a `tree-sitter` crate or npm package, `tensorast add` and `build.rs` get grammar data only from the pinned upstream git tag or the bundled `grammars/` files, `generate-recipes.py` writes no package sources, and `check_invariants.py` fails on a recipe `source` line that names a `tree-sitter` crate or npm package.
