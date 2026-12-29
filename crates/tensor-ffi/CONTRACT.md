# tensor-ffi contract

## Purpose and layer

L13. `tensor-ffi` exports the `tensor-syntax` core through a stable C99 ABI
(`rlib` + `staticlib` + `cdylib`) declared in
[`include/tensorast.h`](include/tensorast.h). It is the shared FFI foundation
for foreign language bindings (Go first, with C, Python, and Zig able to bind
the same surface).

It is a thin synchronous adapter over `tensor-syntax`; it defines no grammar,
parser, query, or tags semantics of its own and introduces zero third-party
dependencies.

## Module map

- [`include/tensorast.h`](include/tensorast.h): Hand-maintained C99 header
  declaring all `Ta*` types, `TA_*` constants, and `ta_*` entrypoints.
- [`src/lib.rs`](src/lib.rs): Crate root, ABI version entrypoints, and shared
  memory/error/panic-isolation helpers.
- [`src/types.rs`](src/types.rs): `#[repr(C)]` POD value types, opaque handle
  wrappers, status codes, and node flag bitmasks matching `tensorast.h`.
- [`src/language.rs`](src/language.rs): Language catalog inspection, loading,
  metadata, and query-pack lookup entrypoints.
- [`src/parser.rs`](src/parser.rs): Parser lifecycle, timeout, included ranges,
  and synchronous parsing entrypoints.
- [`src/tree.rs`](src/tree.rs): Tree lifecycle, cloning, incremental edit,
  reparse, range diffs, and bounds-checked `TaNode` navigation entrypoints.
- [`src/query.rs`](src/query.rs): Query compilation, inspection, disabling, and
  batch execution (`ta_query_exec`) entrypoints.
- [`src/tags.rs`](src/tags.rs): Shipped-pack `ta_tree_tags` and custom
  `TaTagsConfig` batch tag generation entrypoints.

## Public surface

All C symbols are prefixed `ta_` and all C types are prefixed `Ta`:

- **Version & Memory**: `ta_abi_version` (returns `1`),
  `ta_language_abi_version` (returns `15`), `ta_string_free`, `ta_ranges_free`.
- **Language**: `ta_language_count`, `ta_language_name_at`, `ta_language_named`,
  `ta_language_from_path`, `ta_language_from_source`, `ta_language_from_bytes`,
  `ta_language_load_installed`, `ta_language_free`, `ta_language_selection_name`,
  `ta_language_name`, `ta_language_abi_version_of`, `ta_language_is_parseable`,
  `ta_language_query_pack`.
- **Parser**: `ta_parser_new`, `ta_parser_free`, `ta_parser_set_language`,
  `ta_parser_set_timeout_micros`, `ta_parser_set_included_ranges`,
  `ta_parser_reset`, `ta_parser_parse`.
- **Tree & Node**: `ta_tree_free`, `ta_tree_clone`, `ta_tree_root_node`,
  `ta_tree_has_error`, `ta_tree_source`, `ta_tree_language`, `ta_tree_edit`,
  `ta_tree_reparse`, `ta_tree_changed_ranges`, `ta_tree_included_ranges`,
  bounds-checked `ta_node_*` navigation functions returning POD `TaNode`
  snapshots, and batch preorder traversal (`ta_node_walk_preorder`,
  `ta_walk_nodes_free`).
- **Query**: `ta_query_new`, `ta_query_free`, `ta_query_pattern_count`,
  `ta_query_capture_count`, `ta_query_capture_name`,
  `ta_query_capture_index_for_name`, `ta_query_disable_capture`,
  `ta_query_disable_pattern`, `ta_query_exec`, `ta_query_result_free`.
- **Tags**: `ta_tree_tags`, `ta_tags_config_new`, `ta_tags_config_free`,
  `ta_tags_generate`, `ta_tags_result_free`.

## Invariants

- Every syntax, query, edit, and tags result comes directly from `tensor-syntax`.
- Input byte slices with `len == 0` accept `ptr == NULL` (treated as `&[]`);
  `len > 0 && ptr == NULL` fails with `TA_ERR_NULL_ARG`.
- Every `ta_node_*` function bounds-checks `desc_idx` against the tree's total
  descendant count before cursor positioning and returns a null `TaNode`
  (`tree == NULL`) when absent or out of bounds.
- Every heap buffer allocated by `tensor-ffi` (`TaOwnedStr`, `TaRange *`,
  `TaWalkNode *`, `TaQueryResult`, `TaTagsResult`, opaque handles) must be freed
  with its paired `ta_*_free` function; never pass Rust-allocated pointers to C
  `free()`.
- Every `ta_*_free` entrypoint is a safe no-op on `NULL` / empty values.
- No Rust panic ever unwinds across an `extern "C"` boundary: every entrypoint
  wraps execution in `std::panic::catch_unwind`. Shipped FFI builds must use
  `--profile release-ffi` (which sets `panic = "unwind"` instead of
  `[profile.release]`'s `panic = "abort"`) so panics are caught and reported as
  `TA_ERR_PANIC` rather than aborting the host process.

## Error model

Fallible entrypoints return a `TaStatus` code (`TA_OK == 0`, non-zero on error)
and accept an optional `TaOwnedStr *err_out` out-parameter. No thread-local
error buffer is used, avoiding races when host runtimes (such as Go goroutines)
migrate across OS threads between calls. On `TA_OK`, `*err_out` (if non-null) is
cleared to `{NULL, 0}` with zero allocation.

## Determinism

Returned trees, node snapshots, query matches, and tags are deterministic when
the delegated `tensor-syntax` inputs and options are deterministic. Opaque
handle addresses are process-local allocations and are not stable across
processes. No background threads, timers, or asynchronous scheduling are
introduced by this crate.

## Fuel, cancellation and call boundary

Calls run synchronously on the invoking host thread. Parse duration can be
bounded ahead of time via `ta_parser_set_timeout_micros` (which returns
`TA_ERR_PARSE_REFUSED` if the timeout expires); there is no cancellation token
or external mechanism to cancel an in-flight parse from C or Go other than
configuring a parser timeout before calling `ta_parser_parse` or
`ta_tree_reparse`. No latency guarantee follows from a timeout setting.

`ta_tree_reparse` parses the entire new buffer for a whole-input tree, even
after an insertion at byte zero. For a restricted tree it reapplies the
edited ranges. Cloning preserves this distinction.

## Unsafe boundary

`crates/tensor-ffi/Cargo.toml` sets `unsafe_code = "allow"` while preserving
`undocumented_unsafe_blocks = "forbid"`. All existing core crates (`L0..L13`)
remain unchanged. Every pointer-taking `extern "C"` function is `pub unsafe
extern "C" fn` with a `# Safety` doc section, and every `unsafe` block carries
an inline `// SAFETY:` justification.

- **`Send` / `Sync` on `PreorderIndex` (`src/tree.rs`):** `PreorderIndex` is an
  internal field of `TaTree` initialized lazily via `OnceLock`. Its cached
  `TaNode` snapshots store `tree = NULL` (stamped on return) and point `kind_ptr`
  / `field_ptr` only to immutable UTF-8 symbol/field strings owned by the
  `Arc`-backed `Language` inside the same `TaTree` (or `'static` literals). The
  index is never exposed outside `TaTree`, is read-only after initialization,
  and is dropped on `ta_tree_edit` or `ta_tree_free`, so `unsafe impl Send` and
  `unsafe impl Sync` are sound.
- **Borrowed pointer lifetimes:** `TaNode.kind_ptr`, `TaNode.field_ptr`, and
  every returned `TaStrView` (`ta_tree_source`, `ta_language_selection_name`,
  `ta_language_name`, `ta_language_query_pack`, `ta_query_capture_name`,
  `ta_node_field_name_for_child`) borrow memory owned by the corresponding
  `TaTree`, `TaLanguage`, or `TaQuery` handle (or static catalog data). They are
  valid only while that owning handle remains alive and unmutated (for trees,
  until `ta_tree_edit` or `ta_tree_free`).
- **Exclusive access vs shared reads:**
  - Exclusive (`&mut`) access is required for `ta_tree_edit`,
    `ta_query_disable_capture`, `ta_query_disable_pattern`, every
    `ta_parser_*` call, and every `ta_*_free` destructor; callers must serialize
    these against all other operations on the same handle.
  - Shared (`&`) read calls on `TaLanguage`, `TaTree`, `TaQuery`, and
    `TaTagsConfig` (navigation, queries, tags, metadata) are safe concurrently
    across threads while no exclusive call is in flight.
- **Caller obligations:**
  - Every non-null pointer must be valid, properly aligned for its C type, and
    readable/writable for the full requested element count (`len == 0` accepts
    `NULL`; `len > isize::MAX / size_of::<T>()` or misaligned pointers are
    rejected with `TA_ERR_INVALID_ARG`).
  - Input and output buffers must not alias/overlap (`out`, `err_out`, and input
    slices must be disjoint writable/readable regions).
  - Owned aggregate results (`TaQueryResult`, `TaTagsResult`, `TaOwnedStr`,
    `TaRange *`, `TaWalkNode *`) own any nested heap allocations (such as
    `TaTag.syntax_type_ptr` and `TaTag.docs_ptr`); callers must free each result
    exactly once via its paired `ta_*_free` function and never free nested
    fields individually.

## Feature flags

- `default = ["all-languages", "embed-compressed", "engine-compiler"]`: embeds
  all 41 shipped languages gzip-compressed (lazy one-time inflation on first
  activation) with `engine-compiler` enabled so arbitrary user `#match?` regex
  predicates outside the built-in bounded subset compile out of the box (shipped
  query packs already run without `engine-compiler`).
- `all-languages`: forwards `tensor-syntax/all-languages`.
- `embed-compressed`: forwards `tensor-syntax/embed-compressed`.
- `engine-compiler`: forwards `tensor-syntax/engine-compiler`.

## Tests

- Core ABI unit tests in [`tests/ffi_unit.rs`](tests/ffi_unit.rs) (5 tests):
  `abi_and_catalog`, `language_lookup_and_errors`,
  `parse_navigate_edit_reparse_query_and_tags_go`,
  `custom_tags_query_options_ranges_and_siblings`, and
  `walk_preorder_full_subtree_leaf_and_errors`.
- Regression, scaling, panic, and catalog tests in
  [`tests/ffi_regression.rs`](tests/ffi_regression.rs) (9 tests):
  `abi_version_and_forced_panic`,
  `parse_rejects_non_utf8`,
  `reparse_preserves_included_ranges_and_timeout`,
  `child_by_field_name_parity_including_csharp_error`,
  `query_options_zero_init_lone_start_byte_and_src_validation`,
  `engine_compiler_regex_catalog_and_packs`,
  `perf_scaling_sibling_walk_preorder_and_ranged_query`,
  `rejects_oversized_slices_and_invalid_utf8_tags`, and
  `edited_tree_query_and_shifted_included_ranges_reparse`.
- Run all 14 Rust FFI tests with `cargo test -p tensor-ffi`.
- C99 header validation: `gcc -std=c99 -Wall -Wextra -Werror -fsyntax-only crates/tensor-ffi/include/tensorast.h`.

## Status and limits

Alpha. Synchronous C99 ABI only; no asynchronous runtime, background threads, or
callbacks across FFI. Inherits all engine parity properties and known limits
recorded in [`docs/KNOWN_ISSUES.md`](../../docs/KNOWN_ISSUES.md).
