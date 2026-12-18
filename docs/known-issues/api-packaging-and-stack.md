# API, packaging, and upper stack gaps

## Unsafe code in the workspace

The [workspace lint](../../Cargo.toml) forbids `unsafe`, but not every crate inherits it. The goal is zero unsafe code across the whole workspace, including development tools, with no regressions.

- [ ] Replace the counting allocator in [`tensor-measure/src/main.rs`](../../crates/tensor-measure/src/main.rs). It calls the system allocator through `GlobalAlloc`.
- [ ] Remove the manual `Sync` promise for the logger in [`tensor-syntax/src/lib.rs`](../../crates/tensor-syntax/src/lib.rs), the lifetime extension for query names in [`src/capture_names.rs`](../../crates/tensor-syntax/src/capture_names.rs) and the optional file mapping in [`src/store/map.rs`](../../crates/tensor-syntax/src/store/map.rs).
- [ ] Review generated Node ABI code too. The [Node manifest](../../crates/tensor-node/Cargo.toml) allows unsafe code for macro expansion. The handwritten wrapper does not use it.

Two proposed exceptions are approved temporarily for now, and both must be replaced later with no regressions. Neither is on main yet.

- [ ] Replace raw writes and slice construction in the query capture arena, `crates/tensor-syntax/src/arena.rs` (open PR #33, temporary exception), with no regressions.
- [ ] Replace or wrap the C interface in `crates/tensor-ffi` without unsafe code and with no regressions before calling the workspace clean (open PR #52, temporary exception). The proposed interface uses raw pointers to exchange data with C. At `abebee989bac`, `git grep -nE 'unsafe (impl|fn|extern|\{)' abebee989bac -- 'crates/tensor-ffi/src/*.rs' | wc -l` counts 272 matching lines, excluding export attributes.

## `tree-sitter` package sources in recipes

- [ ] Remove `tree-sitter` crate and npm sources from [recipes](../../recipes/). The [store](../../crates/tensor-syntax/src/store/fetch.rs) can fetch those archives on a cache miss. The [build script](../../crates/tensor-syntax/build.rs) can invoke the same installer.
- [ ] Make [recipe generation](../../scripts/generate-recipes.py) use pinned upstream revisions or bundled files instead of package archives.
- [ ] Extend the [invariant check](../../scripts/check_invariants.py) to reject these sources in recipes, not just dependencies in Cargo files.

## Public syntax, query, and edit API gaps

- [ ] Match the reference walk for [`Tree::changed_ranges`](../../crates/tensor-engine/src/tree/edit.rs) when edits cross hidden nodes or extras (open PR #43).
- [ ] Match reference state numbering, error-state admission and [lookahead order](../../crates/tensor-engine/src/compile/assemble/states/layout.rs). The [engine contract](../../crates/tensor-engine/CONTRACT.md) does not guarantee these.
- [ ] Give compiled and loaded copies of the same language the same `prepared_identity`. Different table layouts can prevent subtree reuse (open PR #31).
- [ ] Preserve caller coordinates across decoding, included ranges and edits. A decode window can split a valid UTF-8 character (open PR #22).
- [ ] Match the reference capture stream for matches that release captures before they finish. On a node `a "b" a`, the trailing-anchor pattern `(p (a) @c "b" .)` streams both `a` in the reference but only the second in the engine. Under an enclosing node step, `(q (p (a) @c "b"))` streams the second `a`, which never completes, in the reference but not in the engine. Open PR #28 fixes a step anchored to the previous sibling.
- [ ] Match progress and cancellation timing on tiny inputs. Do not write a DOT graph before the last cancellation check (open PR #20).
- [ ] Account for the Unix DOT API difference. The [syntax facade](../../crates/tensor-syntax/CONTRACT.md) requires `AsFd`, so callers cannot pass a bare `RawFd`.
- [ ] Fix unanchored optional suffixes in the compiler-free matcher. `(ab)?$` must match `a` (open PR #19).
- [ ] Evaluate capture pairs for `#any-eq?` and `#any-not-eq?` instead of accepting them unconditionally. Keep invalid UTF-8 bytes distinct from replacement characters in `#match?`.

## Drop-in platform and registry readiness

- [ ] Refresh Linux `x86_64` [native checks](../../scripts/verify-native.sh), [SDK packaging](../../scripts/build-sdk-archive.sh) and [extracted SDK verification](../../scripts/verify-sdk.sh) on the current images.
- [ ] Qualify Windows `x86_64-pc-windows-msvc` builds and tests (open PR #40). Also verify store downloads, file URIs, SDK extraction and the [Node addon](../../crates/tensor-node/tests/node_core.js) on Windows.
- [ ] Prepare the product crates for possible `crates.io` distribution. The SDK ships as an archive and `tensor-engine` disables publication.
- [ ] Package `tensor-node` with a loader, `package.json` and TypeScript declarations (open PR #39). Shipping platform binaries and publishing to npm are separate steps.
- [ ] Provide Go and C bindings (open PR #52). Python and browser WebAssembly bindings are also missing.

## Packaging and platform qualification

- [ ] Verify live [build-time installation](../../crates/tensor-syntax/build.rs) when a requested image is missing. Running `tensorast add` directly does not exercise that path.
- [ ] Reject stale embedded images after scanner or query changes. The build checks the embedded grammar digest, not the full set of inputs used to build that image (open PR #38).
- [ ] Forward `embed-compressed` through `tensor-node`, `tensor-codemode` and `tensor-measure` (open PR #36).
- [ ] Ship a highlights pack and a tags pack with every recipe whose upstream defines them (open PR #28 fills the current gaps). Packs are data; the query engine stays language-free.

## Storage, semantic, and host stack (L0 and L7-L13)

- [ ] Prevent [epoch repair](../../crates/tensor-epoch/src/lib.rs) from restoring an older root after a concurrent publish. Keep a torn journal entry from hiding the next entry (open PR #29).
- [ ] Publish the [crash-test marker](../../crates/tensor-epoch/tests/epoch.rs) only after its contents are complete (open PR #51). The same race is addressed in #20 and #29.
- [ ] Support multiple parents, merges and safe collection of unreachable blobs. [Epoch history](../../crates/tensor-epoch/CONTRACT.md) has a single parent per root.
- [ ] Resolve imports and modules in the [index](../../crates/tensor-index/CONTRACT.md). Cross-file bindings need outside evidence. [Identity](../../crates/tensor-identity/CONTRACT.md) cannot track cloning or resurrection.
- [ ] Reuse [language server sessions](../../crates/tensor-adapter/CONTRACT.md) and send `didChange`. Nonempty collections recheck the workspace on disk and start a new server for one file. Evidence requests cover definitions and hover only.
- [ ] Account for module rows and actual output tokens in [lens budgets](../../crates/tensor-lens/CONTRACT.md). The estimate is `bytes / 4`.
- [ ] Expose missing session operations in [JSON](../../crates/tensor-codemode/CONTRACT.md) and [Node](../../crates/tensor-node/CONTRACT.md): LSP collection, split and merge, `ingest_cross_bindings`, `provide_language`, custom images, cancellation and deadlines. Node calls are synchronous.
- [ ] Persist [cached views](../../crates/tensor-cache/CONTRACT.md) across sessions and support optional [receipt signatures](../../crates/tensor-receipt/CONTRACT.md). A digest checks integrity, not who signed the result.
