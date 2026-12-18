# API, packaging, and upper stack gaps

## Unsafe code in the workspace

The [workspace lint](../../Cargo.toml) forbids `unsafe`, but not every crate inherits it. The goal is zero unsafe code across the whole workspace, including development tools, with no regressions.

- [ ] Replace the counting allocator in [`tensor-measure/src/main.rs`](../../crates/tensor-measure/src/main.rs). It calls the system allocator through `GlobalAlloc`.
- [ ] Remove the manual `Sync` promise for the logger in [`tensor-syntax/src/lib.rs`](../../crates/tensor-syntax/src/lib.rs), the lifetime extension for query names in [`src/capture_names.rs`](../../crates/tensor-syntax/src/capture_names.rs) and the optional file mapping in [`src/store/map.rs`](../../crates/tensor-syntax/src/store/map.rs).
- [ ] Review generated Node ABI code too. The [Node manifest](../../crates/tensor-node/Cargo.toml) allows unsafe code for macro expansion. The handwritten wrapper does not use it.

Two temporary exceptions are approved on `main` for now, and both must be replaced later with no regressions.

- [ ] Replace raw writes and slice construction in the query capture arena, `crates/tensor-syntax/src/arena.rs` (temporary exception on `main`, landed in #33), with no regressions.
- [ ] Replace or wrap the C interface in `crates/tensor-ffi` without unsafe code and with no regressions before calling the workspace clean (temporary exception on `main`, landed in #52). The interface uses raw pointers to exchange data with C. At `abebee989bac`, `git grep -nE 'unsafe (impl|fn|extern|\{)' abebee989bac -- 'crates/tensor-ffi/src/*.rs' | wc -l` counts 272 matching lines, excluding export attributes.

## `tree-sitter` package sources in recipes

- [ ] Remove `tree-sitter` crate and npm sources from [recipes](../../recipes/). The [store](../../crates/tensor-syntax/src/store/fetch.rs) can fetch those archives on a cache miss. The [build script](../../crates/tensor-syntax/build.rs) can invoke the same installer.
- [ ] Make [recipe generation](../../scripts/generate-recipes.py) use pinned upstream revisions or bundled files instead of package archives.
- [ ] Extend the [invariant check](../../scripts/check_invariants.py) to reject these sources in recipes, not just dependencies in Cargo files.

## Public syntax, query, and edit API gaps

- [ ] Match reference state numbering, error-state admission and [lookahead order](../../crates/tensor-engine/src/compile/assemble/states/layout.rs). The [engine contract](../../crates/tensor-engine/CONTRACT.md) does not guarantee these.
- [ ] Match the reference capture stream for matches that release captures before they finish. On a node `a "b" a`, the trailing-anchor pattern `(p (a) @c "b" .)` streams both `a` in the reference but only the second in the engine. Under an enclosing node step, `(q (p (a) @c "b"))` streams the second `a`, which never completes, in the reference but not in the engine.
- [ ] Account for the Unix DOT API difference. The [syntax facade](../../crates/tensor-syntax/CONTRACT.md) requires `AsFd`, so callers cannot pass a bare `RawFd`.
- [ ] Evaluate capture pairs for `#any-eq?` and `#any-not-eq?` instead of accepting them unconditionally. Keep invalid UTF-8 bytes distinct from replacement characters in `#match?`.
- [ ] Match the reference `Node::field_name_for_child` below a hidden non-terminal extra ([`tree.rs`](../../crates/tensor-engine/src/tree.rs)). When the 0.25.10 runtime descends into a hidden extra it reads the field of the previous structural sibling (`structural_child_index - 1` in `ts_node_field_name_for_child`), so a child of the extra without a field of its own reports that sibling's field: `#` in `a #b = 1` gets `k` for the rule `item: seq(field('k', word), '=', field('v', num))` with extra `_blk: seq('#', field('name', word))`. TensorAST returns the cursor field (`None`), which the cursor, TSDUMP/2 and `child_by_field_id` share with the reference. The `tensor-syntax` `Node::field_name_for_named_child` has the same gap, because `ts_node_field_name_for_named_child` descends the same way. Matching it needs a per-node side table carried through publish, edits and reuse. No shipped language has a hidden non-terminal extra (only `ini`, `vala` and `vhdl` among 180 cached grammars), so the gap stays open.

## Drop-in platform and registry readiness

- [ ] Refresh Linux `x86_64` [native checks](../../scripts/verify-native.sh), [SDK packaging](../../scripts/build-sdk-archive.sh) and [extracted SDK verification](../../scripts/verify-sdk.sh) on the current images.
- [ ] Finish Windows `x86_64-pc-windows-msvc` qualification beyond CI builds, workspace tests and [Node addon](../../crates/tensor-node/tests/node_core.js) smoke (now running in CI): verify live store downloads, automatic bootstrap, SDK extraction and packaged Windows Node binaries.
- [ ] Prepare the product crates for possible `crates.io` distribution. The SDK ships as an archive and `tensor-engine` disables publication.
- [ ] Publish `tensor-node` to npm with prebuilt Linux `x86_64`, macOS `aarch64` and Windows binaries. The package layout (`package.json`, strict `index.d.ts`, and `index.js` loader for `linux-x64-gnu` and `darwin-arm64`) is in place; Windows support and npm publication remain open.
- [ ] Qualify [C99 ABI](../../crates/tensor-ffi/CONTRACT.md) and [Go bindings](../../bindings/go/README.md) on macOS and Windows (shipped on Linux `x86_64`), and add Python and browser WebAssembly bindings.

## Packaging and platform qualification

- [ ] Verify live [build-time installation](../../crates/tensor-syntax/build.rs) when a requested image is missing. Running `tensorast add` directly does not exercise that path.
- [ ] Reject stale embedded images after scanner or query changes. The build checks the embedded grammar digest, not the full set of inputs used to build that image (open PR #38).

## Storage, semantic, and host stack (L0 and L7-L13)

- [ ] Support multiple parents, merges and safe collection of unreachable blobs. [Epoch history](../../crates/tensor-epoch/CONTRACT.md) has a single parent per root.
- [ ] Resolve imports and modules in the [index](../../crates/tensor-index/CONTRACT.md). Cross-file bindings need outside evidence. [Identity](../../crates/tensor-identity/CONTRACT.md) cannot track cloning or resurrection.
- [ ] Reuse [language server sessions](../../crates/tensor-adapter/CONTRACT.md) and send `didChange`. Nonempty collections recheck the workspace on disk and start a new server for one file. Evidence requests cover definitions and hover only.
- [ ] Account for module rows and actual output tokens in [lens budgets](../../crates/tensor-lens/CONTRACT.md). The estimate is `bytes / 4`.
- [ ] Expose missing session operations in [JSON](../../crates/tensor-codemode/CONTRACT.md) and [Node](../../crates/tensor-node/CONTRACT.md): LSP collection, split and merge, `ingest_cross_bindings`, `provide_language`, custom images, cancellation and deadlines. Node calls are synchronous.
- [ ] Persist [cached views](../../crates/tensor-cache/CONTRACT.md) across sessions and support optional [receipt signatures](../../crates/tensor-receipt/CONTRACT.md). A digest checks integrity, not who signed the result.
