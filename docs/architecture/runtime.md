# Universal Runtime Architecture

With `default-features = false`, `tensor-engine` ships no compiler code, no regex compiler dependencies, and no language-specific branches. Valid code runs through one fast shift/reduce loop with a single stack, and syntax errors fall back to a bounded repair search that stops cleanly when its work budget runs out. Any validated `.tlang` file (`v6..=v12`) runs through this same driver.

## Call Boundary & `Invocation` (`control.rs`, `parse/parser.rs`)

TensorAST has no background thread, daemon, watcher, timer, or environment-variable dependency in library parsing. Every operation runs synchronously inside a caller-owned permission (`control::Invocation`):

- **Phases (`control::Phase`):** `Input`, `Decode`, `Ranges`, `Lex`, `Scan`, `Recognize`, `Recover`, `Publish`, `Reconcile`, `Query`.
- **Refusal (`control::Refusal` / `RefusalKind`):** `Fuel`, `Cancelled`, `Timeout`, `Callback`, `Encoding`, `Range`, `Resource`. Refusal is sticky: the first denial ends the call and publishes no partial `Tree`, `QueryMatch`, or changed-range slice.
- **Coordinates (`parse/encoding.rs`):** `SourceMap` validates and decodes UTF-8, UTF-16 (`Endian`), or chunked reader input while retaining exact original-coordinate byte and `Point` mappings. `Input` (`parse/input.rs`) projects optional `included_ranges` into contiguous lexical bytes (`Included`) and maps every emitted `Token` and `Refusal` back to caller coordinates.
- **`Parser<'l>` (`parse/parser.rs`):** Retains grammar reference (`Borrowed(&'l Language)` or `Shared(Arc<Language>)`), included ranges, timeout, fuel, cancellation flag, and `Logger` across calls without retaining mutable parser stack state.

## Deterministic Single-Stack Driver (`parse/mod.rs`)

The normal fast path is strictly **one pass, one stack, zero GLR**:

```
Invocation + SourceMap + projected Ranges
  │
  ▼
parse_core (ParseDriver::run_step)
  ├─► try_eager_reduction: one non-extra Reduce, scanner-free rows and a checked lookahead
  ├─► acquire_or_recover -> Input::acquire / receiver::observation
  │     ├─► lexer::next_token_with_control (per-mode fast-path DFA)
  │     └─► scan::scan_next (transactional ScanState snapshot interned in Input)
  ├─► try_reuse: ReusePlan verifies entry state, first token, and non-deferred unit
  ├─► select_action: table.actions(state, sym)
  │     ├─► Shift { state, extra: false }  -> push Entry onto single Vec<Entry>
  │     ├─► Shift { state, extra: true }   -> self-target: shift in place;
  │     │                                     non-self: push frame via frames::StackOps
  │     ├─► Reduce { production, child_count } -> Builder::branch + table.goto(caller, lhs)
  │     ├─► Deferred { decision }          -> parse/deferred executes compiled DecisionPlan
  │     └─► Accept                         -> leave extra frame (mark_extra) or finish root
  └─► on_error (syntax mismatch only)
        └─► parse/recovery::run (bounded symbolic recovery, then resume single stack)
  │
  ▼
Builder::finish -> single linear public-view pass -> Tree<'l>
```

A shared LR row can reduce on a token that the actual caller rejects. For a multi-child reduction with a real token, `ReductionFollow` in `parse/actions.rs` keeps that observation instead of eagerly re-lexing after the reduction. The driver and symbolic machine can leave the handle open for recovery when an inner caller can shift that token and the same handle, read from that caller, completes the same node but rejects the token. This check walks the live child symbols through the table, not the source or a representative production's RHS. A valid outer continuation or keyword fallback takes precedence.

### Nonterminal-Extra Frames (`parse/frames.rs`, `parse/mod.rs`)

A non-self `Action::Shift { state: target, extra: true }` enters a standalone extra frame without consuming the lookahead (`frames.push(depth)`). Inside the frame, `Entry::extra_entry` preserves the host's `PublicState`. When an `Accept` action completes the extra frame (`StackOps::leave`), its entries are marked `FLAG_EXTRA` and returned to the host state; eager frame-completing reductions that reach `Accept` leave immediately without lexing an inner lookahead.

### Compiled Conflict Decisions (`parse/deferred.rs`, `parse/deferred/*`)

Declared LR conflicts never fork the main parser stack:

- `DecisionPlan`s are lazily materialized from `.tlang` bytes on first execution (`langfile::decode_plan`) and cached in `DeferredTables`.
- `DecisionCache` (call-local open-addressed table, 16,384 slots) and `ProbeCursor { pos, snapshot }` memoize token/scanner observations across probe cursors without copying `ScanState`.
- `parse/deferred/recognizer.rs` executes tree-free lookahead recognizers and ranks surviving alternatives with `parse/deferred/version_law.rs` (`MAX_VERSIONS = 6` - shared with the compile-time solver and isolated from `RecoveryDag`).
- Call-local `TokenCache` (`TOKEN_SLOTS = 16,384`), `snapshot_slots` (`SNAPSHOT_SLOTS = 8,192`), and `DirectLexMemo` (`parse/input/receiver.rs`, up to `4,096` widened-portable recovery probe entries with exact `Control` step replay) live inside `Input` / `BUFFERS` and recycle safely across calls (`commit_cursor` advances `TokenCache` / snapshots).
- `Input` shares a single `ReachMemo` within one parse across both widened-portable direct lexer checks (`cache`, which ignores skip transitions) and error-recovery lexer walks (`walk_cache`, which traverses all live transitions via `Input::with_reach_memo`). Keeping the two maps separate prevents skipped-transition semantics from mixing, bounds each map to at most 65,536 entries (clearing before inserting into a full map), and never caches budget-bailout results.

## Tree Publication & Public API (`parse/builder.rs`, `tree.rs`, `tree/`)

- **Reduction rope (`parse/builder.rs`):** During parsing, `Builder` appends leaves and `Edge`s into an arena; hidden nodes, flattened repeats, and supertypes remain unexpanded until `Builder::finish`.
- **Linear public-view pass:** `Builder::finish` splices hidden nodes, propagates `FLAG_NESTED`, resolves `ChildInfo` aliases and fields (including inherited field paths and `SearchFence` positions for unexposed raw leaves), reshapes `ERROR` spans, and emits a flat `Tree` whose stored `Node` children are directly the public view. Only an extra's own node carries `FLAG_EXTRA`. The visible children of a hidden extra keep the fields of the extra's own rules and get `FLAG_EXTRA_SCOPE`, so `child_by_field_id` and query field negation on the parent skip them, as the reference lookup skips extra children.
- **`Node` & `NodeRef` (`tree.rs`):** Every `Node` stores `symbol`, `grammar_symbol`, `parse_state`, `next_parse_state`, `public_states: states::NodeStates` (`entry`, `exit`, `completion` `PublicState` provenance, never executed), `field`, `flags` (`FLAG_EXTRA`, `FLAG_MISSING`, `FLAG_HAS_ERROR`, `FLAG_HAS_CHANGES`, `FLAG_NESTED`, `FLAG_EXTRA_SCOPE`), `start`/`end`, `first_child`/`child_count`, and `parent`.
- **Coordinates & Edits (`tree/ranges.rs`, `tree/edit.rs`):** `NodeRef` exposes byte offsets, UTF-8 `(row, column)` `Point`s, `_utf16` variants, `to_sexp`, `TreeCursor` (`tree/cursor.rs`), `Tree::edit(&InputEdit)`, and `Tree::changed_ranges(&Tree)`.
  `Tree::parsed_whole_input` records the original selection separately from
  the edited ranges. The C and Go reparse path only reinstalls those ranges
  for restricted trees, so a new prefix stays inside a whole-input parse.
  `Tree::changed_ranges_with_control` charges included-window boundaries and the
  tree comparison to the same `Reconcile` permission before publishing ranges.
  The comparison ports the 0.25.10 `ts_subtree_get_changed_ranges` walk over
  public children, one search fence per hidden leaf (an extra fence takes the
  next structural child's alias) and the end-of-input token. Error cost,
  fragile states, scanner state and hidden rules are approximated
  ([details](../known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps)).

## Bounded Incremental Reuse (`parse/reuse.rs`)

`parse_with_old_tree` / `parse_with_old_tree_and_trace` builds a read-only `ReusePlan` over an error-free old `Tree` with matching `Language::prepared_identity` (and compatible scanner dependencies). When the driver reaches a proven-unchanged `Unit` at its recorded `entry` state and first token, `Builder::forge` copies the subtree verbatim and advances to `exit`. If recovery triggers below a forged unit (`trace.reused` non-empty and `tree.root().has_error()`), `parse_reusing` falls back cleanly to a fresh parse so incremental output always equals a fresh parse observably.

## External Scanner & Queries (`scan/`, `query/`)

- **External scanner (`scan/`):** Evaluates declarative `ScannerConfig` primitives against immutable `ScanState` snapshots (stack depth bounded by `DEPTH = 64`), returning `(Token, ScanState, row, offside)` transactionally without heap allocation on hot scans. When a non-interpolating quote reaches EOF without emitting content (`after_exhausted_quote`), a declared unconditional `peek` `Dedent` (`< EXPLICIT`) can still fire at the unskipped cursor, whereas an active interpolated quote (`inside_interpolated_quote` or `frame.interpolate`) suppresses non-EOF dedents. Recovery-mode `pattern` rows with `guard: { if_valid: ["__error_recovery"], followed_by: [...] }` allow error-mode external word runs directly before closing delimiters without custom driver code.
- **Queries (`query/`):** `Query::new` (from source in both feature modes; without `compiler`, `#match?` patterns outside the bounded regex subset are refused) or `Query::from_bytes` (prepared files, including precompiled query packs via `Language::query_pack`) builds structural pattern automata and byte regex DFAs. `QueryStructureIndex` (`query/structure.rs`) is lazily derived once per `Language` inside `Language.derived` (`OnceLock`, indexing nonterminals, productions by LHS, extras, canonical symbols, and visible/alias source groups in `O(|P| + |S|)` time), and `compile_with` shares one `Graph` across all patterns in a query; `tensor-syntax` caches builtin prepared query packs (`PACKS`) alongside builtin `TagsConfiguration` in `facade/langfiles.rs`. `QueryCursor` and resumable `QueryWalk` execute ordered matches/captures with text predicates (`QueryText` / `TextMode`) under the shared `Invocation`.
  Each traversal step carries depth and window visibility from the search
  root into local regions. Finite match limits preserve competition for lists
  outside the window; only visible origins can emit rooted matches.
- **Clean-row runtime measurements:** Per-language cold load and warm parse percentiles are tracked in [BENCHMARKS.md](../BENCHMARKS.md).
