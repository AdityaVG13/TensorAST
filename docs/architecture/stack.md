# Storage, Facade, Semantic & Host Stack (`L0`, `L6..L13`, `L99`)

While [`tensor-engine`](../../crates/tensor-engine/CONTRACT.md) (`L1`) owns grammar compilation and parsing, the surrounding 16 workspace crates turn syntax trees into portable language files, cross-edit symbol tracking, multi-file workspace analysis, hash-checked proof records, token-budgeted code views, invalidation-aware caches, and host bindings without violating layer separation.

## 1. Content-Addressed Storage & Epoch Ordering (`L0`)

- **[`tensor-digest`](../../crates/tensor-digest/CONTRACT.md):** Pure FIPS 180-4 `sha256`, stack-allocated streaming `Hasher`, and lowercase `hex` formatting with zero OS, clock, allocation, or syntax dependencies. Re-exported across storage, engine identity, and receipts so every layer computes identical digests.
- **[`tensor-json`](../../crates/tensor-json/CONTRACT.md):** Bounded, order-preserving RFC 8259 JSON parser, writer, RFC 6901 pointer resolver, and `json!` macro shared by the compiler, LSP adapter, and JSON host with zero external dependencies.
- **[`tensor-vault`](../../crates/tensor-vault/CONTRACT.md):** Immutable content-addressed blob directory (`BlobId` = `[u8; 32]`). `Vault::put` stores bytes atomically under their 64-char hex digest, treats identical re-writes as idempotent, and refuses hash mismatches with `AlreadyExists`. `Vault::get` verifies content digest on read.
- **[`tensor-epoch`](../../crates/tensor-epoch/CONTRACT.md):** Publishes immutable `EpochRoot` manifests containing two ordered catalogs (`Catalog`) backed by `Vault`. Uses `<dir>/CURRENT`, append-only `<dir>/JOURNAL`, `<dir>/LEASE` advisory locking, and atomic temp-rename publication. Provides explicit `Audit` (fork detection, parent-chain proof) and `Recovery` without background threads.

## 2. Public Syntax Facade & Artifact Store (`L6`: [`tensor-syntax`](../../crates/tensor-syntax/CONTRACT.md))

`tensor-syntax` is the sole production caller of `tensor-engine` (linked with `default-features = false`; its default `engine-compiler` feature enables `tensor-engine/compiler` solely for `#match?` query regex compilation and on-demand recipe builds).

### Catalog, Recipes & Distribution (`catalog.tsv`, `store/`)
- **Catalog (`catalog.tsv`):** Single tab-separated table defining 41 shipped selections (`35` `core` grammars across 26 programming and 6 data/schema/markup/style families, plus `6` `compat` older upstream ABI pins: `yaml_v0_5_0`, `go_v0_20_0`, `javascript_v0_20_1`, `typescript_v0_20_3`, `tsx_v0_20_3`, `python_v0_20_4`). `build.rs` generates `SPECS`, O(log N) `SPECS_BY_NAME` lookup, and `Language` constants for `core`/`compat` rows; future `extended` rows omit Cargo features and `Language::*` constants and embed only via `TENSORAST_EMBED_LANGUAGES` or load from the store.
- **Offline Machine Store (`store/mod.rs`, `store/recipe.rs`):** Each shipped language has a pinned `recipes/<name>.recipe` recording ABI, version, pinned upstream git commit provenance (40-character lowercase hex commit SHAs), SHA-256 digests, and `@file` authored inputs (`scanner.json`, `queries/*.scm`). `store::cache_key` hashes `(LANGFILE_VERSION, crate_version, recipe, abi, version, inputs)` to locate `<store>/v12/<key>.tlang` and `<key>.LICENSE`.
- **Installer & CLI (`store/add.rs`, `bin/tensorast.rs`, `store/fetch.rs`):** `tensorast add <lang|--all>` verifies existing installed images or mirrors, fetches only pinned recipe files via batched `curl --compressed` direct raw-file requests (no tarball or package-registry downloads) if missing and `TENSORAST_NO_FETCH` is unset, invokes the shared compiler (`tensor_engine::recipe::build`), syncs read-only `.tlang` files, and collects upstream notices (`third_party_notices()`). Installed store files load into safe shared owned buffers (`Arc<Vec<u8>>`).
- **Checkout Build Embedding:** In development checkouts, `.cargo/config.toml` sets `TENSORAST_LANG_DIR = "crates/tensor-syntax/src/languages"`, embedding 8-byte-aligned raw `.tlang` payloads by default (or `.tlang.gz` payloads with feature `embed-compressed` for lazy one-time inflation) with build-time SHA-256 verification and zero network activity. Packaged Cargo archives ship recipes instead of `.tlang.gz` payloads.

### Runtime Services (`facade/`)
- **Facade API (`facade/language.rs`, `parser.rs`, `tree.rs`, `query.rs`, `projection.rs`):** Exposes `Language`, `Parser` (`Send + Sync`, owning its `LoggerSlot`, `ParseOptions`, timeout, fuel, cancellation `Arc<AtomicUsize>`, and `included_ranges`), `Tree`, `Node`, `TreeCursor`, `InputEdit`, `Query`, `QueryCursor`, and `compile_span` / `construct_at_line` / `format_sexp`.
- **Pack & Tags Sharing (`facade/langfiles.rs`, `facade/tags.rs`, `facade/strip.rs`):** `static PACKS` caches per-language activated `TagsConfiguration` and builtin query packs in `OnceLock` slots so repeated `Tree::tags()` / `Language::query_pack()` calls pay zero redundant compilation. `tags` implements the `tree-sitter-tags` 0.27.1 surface (`TagsConfiguration`, `TagsContext`, `Tag`, `#strip!`, `#select-adjacent!`, `#is-not? local`) without regex crate coupling in compiler-free builds.
- **Audited `unsafe` Leaves (`tensor-syntax`):** `tensor-engine` enforces `#![forbid(unsafe_code)]`; `tensor-syntax` isolates 3 audited primitives outside its `#[forbid(unsafe_code)]` facade and store modules: `LoggerSlot` (`Send + 'static` `unsafe impl Sync`), `capture_names` (erased-lifetime immutable array view held alongside `Arc` owners), and `arena` (chunked bump storage for `QueryMatch::captures`, reset only through `&mut QueryCursor`).

- **Streaming adapters:** The native `StreamingIterator::fuse()` adapter is terminal after exhaustion, including its size hint.

## 3. Semantic, Evidence & Cache Stack (`L7..L12`)

```
tensor-syntax (L6: Tree, Tag packs, Language)
  │
  ▼
L7  tensor-identity   Orbits, Worldlines, Ambiguity, Grade/Channel (E0..E5), snapshot v9
  │
  ├──► L8  tensor-index     Multi-file Workspace, Branch/Mutation, Foam, Fossil, TAWS v4
  │          ▲
  │          │ corroborates E3 external bindings & fields
  ├──► L8  tensor-adapter   Declarative LspProvider JSON-RPC client (no per-language code)
  │
  ▼
L9  tensor-relation   RelationStore (BIND/INVOKE binary edges, Semiring, Scope absence, TARL v2)
  │
  ▼
L10 tensor-receipt    Receipt, IdentityReceipt, ConstantsLedger, offline Verifier (no re-parse)
  │
  ▼
L11 tensor-lens       8 bounded Lenses (Definitions..Polyglot), Hologram bounds, Capsules
  │
  ▼
L12 tensor-cache      Key + Horizon + Boundary invalidation cache, latency_q99, negative receipts
```

The diagram shows layer order. [Workspace layers](layers.md) lists each crate's direct dependencies.

### Layer Responsibilities
- **`L7` [`tensor-identity`](../../crates/tensor-identity/CONTRACT.md):** Builds per-file structural `Index` from a parsed `Tree` and `tags` pack with zero language dispatch. Tracks persistent symbol identity across edits (`OrbitId`s and `Worldline` events: `Birth`, `Rename`, `Split`, `Merge`, `Retire`), unresolved `Ambiguity` sets, and confidence `Evidence` (`Grade` & `Channel`). Structural proximity stops short of external proof until `Index::corroborate` / `corroborate_fields` attaches external `E3` evidence confirmed by a language server. Persists via canonical snapshot v9.
- **`L8` [`tensor-index`](../../crates/tensor-index/CONTRACT.md):** Manages multi-file `Workspace` mapping paths to `File` (`language`, `source`, `Index`, external bindings/fields, memoized SHA-256). Computes `Foam` (the narrow set of files affected by an edit so unchanged files are not re-indexed), `Differential` and `Forecast` deltas across edits, `Transplant`, and `Fossil`/`rebirth` workspace replay, persisted as `TAWS` v4 snapshots in `Vault`.
- **`L8` [`tensor-adapter`](../../crates/tensor-adapter/CONTRACT.md):** Drives any configured language server over JSON-RPC using declarative `LspProvider` data (`program`, `languageId`, `arguments`, `workspaceLanguages`, `initializationOptions`, `readyNotification`). Supports both one-shot `LspAdapter::collect` and reusable caller-owned `LspSession` (`didOpen`, full-text `didChange`, `didClose`, verified `textDocumentSync` capability, bounded reader channel, and graceful `shutdown`/`exit`). Never imported by `parse` or `query`; never emits unverified facts directly into `Workspace`.
- **`L9` [`tensor-relation`](../../crates/tensor-relation/CONTRACT.md):** Materializes one `RelationStore` per workspace snapshot containing typed binary edges (`BIND`, `INVOKE`), graded field values, and explicit completeness `Scope` / `Absence` proofs (so a missing edge is never mistaken for proof that nothing exists). Supports configurable `Semiring` rules (algebraic rules for combining evidence along multi-step paths) and persistent `TARL` v2 snapshots.
- **`L10` [`tensor-receipt`](../../crates/tensor-receipt/CONTRACT.md):** Defines canonical hash-checked accountability records (`Receipt`, `IdentityReceipt`, `Mediation`, `ConstantsLedger`) linking a result digest to its `Horizon` (exact set of input files and dependencies read), active rule packs, evidence grade/channel, and explicit omitted `Residue`. `Verifier` checks integrity offline without re-running parsing or resolution.
- **`L11` [`tensor-lens`](../../crates/tensor-lens/CONTRACT.md):** Evaluates 8 token-budgeted code views (`Definitions`, `Calls`, `Dataflow`, `Fields`, `Effect`, `Security`, `Architecture`, `Polyglot`) under explicit node/token `Budget` (`Mode::Exact` or `Mode::Degrade`), returning a `View` carrying truncated `Hologram` totals (how much was omitted to fit the budget), files read, and an integrity-bound `Receipt`. Never invents facts absent from `Workspace`.
- **`L12` [`tensor-cache`](../../crates/tensor-cache/CONTRACT.md):** Caller-owned in-memory view cache keyed by `(Lens, target, Budget)`. Tracks `Boundary` (read file digests + receipt frontier) and `Horizon` invalidation (`invalidate_changed` recomputes only entries whose inputs changed), caches negative receipts, scores `Promotion` eviction, and records `latency_q99`.

## 4. Host Adapters (`L13`) & Measurement Harness (`L99`)

- **`L13` [`tensor-codemode`](../../crates/tensor-codemode/CONTRACT.md):** JSON adapter (library API + line-oriented stdio binary in `src/main.rs`) exposing stateless single-file ops (`parse`, `query`, `lens`, `capsule`) and caller-owned stateful `CoreSession` transactions (`core.*`: workspace ingest, file updates, `corroborate`, atomic commits via `tensor-epoch`, `reopen`, bounded `RenameResult`, and cached lens views). Open and reopen load `EpochStore::head`, the newest publication, and report damage instead of opening an older root. `commit_recovered` checks that same head under the publication lease, so an older `CURRENT` cannot authorize a stale writer. Zero daemon or ambient background loops.
- **`L13` [`tensor-ffi`](../../crates/tensor-ffi/CONTRACT.md):** Synchronous C99 ABI (`rlib`/`staticlib`/`cdylib`, header [`include/tensorast.h`](../../crates/tensor-ffi/include/tensorast.h)) built with `--profile release-ffi` (`panic = "unwind"`) backing first-party [Go bindings](../../bindings/go/README.md) and native foreign-language callers.
- **`L13` [`tensor-node`](../../crates/tensor-node/CONTRACT.md):** Synchronous N-API `cdylib` exporting `languageNames`, `parseSexp`, `queryTexts`, `lensView`, `capsuleView`, `coreExecute`, and `execute` to Node.js. Validates numeric parameters as `f64` (`0..=4_294_967_295`, finite, integer) before forwarding to `tensor-codemode` so JS `ToUint32` cannot silently coerce negative or fractional budgets.
  The npm pack hook stages redistribution notices from the source checkout; installation runs no hook.
- **`L99` [`tensor-measure`](../../crates/tensor-measure/CONTRACT.md):** Development-only benchmark binary featuring a private `Counting` global allocator (`allocs`, `bytes`, `nanos`) and `--complete MODE CASES.tsv REPEATS` runner (`parse`, `walk`, `query`, `edit`, `dump`, `work`). Excluded from product dependencies and SDK bundles.

## 5. SDK Archive Packaging & Verification (`scripts/`)

1. **`scripts/regenerate-language-files.sh`:** Compiles every catalog row sequentially via `examples/dump` (recording `--inputs-out` digests of the exact compiled buffers), round-trip validates via the runtime loader, compresses deterministically (`gzip -9 -n`), updates `crates/tensor-syntax/src/languages/*.tlang.gz` and their version-independent receipts in `receipts.tsv` (verified by `build.rs` together with all `grammars/<dir>` inputs in a checkout), and writes `target/langfile/manifest.tsv`.
   Refresh affected recipes with `python3 scripts/generate-recipes.py [names]` before regenerating changed inputs. With `--stage-images` it writes the fresh images and `receipts.tsv` under `target/langfile/staged` instead; `scripts/check_language_files.sh` uses that to verify every shipped image's raw SHA-256 and `receipts.tsv` match a fresh build.
2. **`scripts/build-sdk-archive.sh`:** Packages all 15 product crates via `cargo package` (omitting `src/languages/*.tlang.gz` payloads and excluding `tensor-measure` and `tensor-ffi`), stages `@file` recipe inputs, builds `mini.tlang` as an uncataloged caller-supplied artifact, freezes `packages/Cargo.lock`, bundles `scripts/verify-sdk.sh`, and verifies zero `/Users/` paths or `tree-sitter` references in the extracted archive.
3. **`scripts/verify-native.sh` & `scripts/verify-sdk.sh`:** `verify-native.sh --run` exercises workspace `.cargo` aliases (`verify-syntax`, `verify-core`, `build-napi` + `node_core.js`, `verify-example`). `verify-sdk.sh --run` qualifies an isolated archive extraction by installing all 41 recipes into a fresh `TENSORAST_STORE`, proving compiler-free dependency separation (`tensor-json`, `serde_json`, `regex-syntax`, and `indexmap` absent from `cargo tree --no-default-features`), running `api`, `query_names`, `roster`, doc-tests, deterministic `consumer` transcripts, `tensor-syntax-package-caller`, `tensor-json`, `tensor-codemode`, and native host `tensor-node`.
