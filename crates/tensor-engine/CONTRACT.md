# tensor-engine contract

## Purpose and layer

`tensor-engine` compiles grammar data into a language file and executes that file with one runtime. A new grammar changes data, not the driver. Lexer observations, declared conflicts, recovery and query behavior are derived from tables or shared scanner capabilities; a language name, file path or node kind cannot select parser code.

Layer L1 of [`docs/architecture/layers.md`](../../docs/architecture/layers.md).
The compiler produces a `Language`; the runtime consumes one. The
compiler sits *beside* the runtime, never below it: `default-features = false`
drops compilation entirely and still loads, parses, edits, ranges and queries.

Callers: `tensor-syntax` is the only production consumer (it depends on this crate
with `default-features = false` and forwards `compiler` through its own
`engine-compiler` feature). Everything above (`tensor-identity`,
`tensor-index`, `tensor-adapter`, `tensor-relation`, `tensor-lens`, `tensor-cache`,
`tensor-receipt`, `tensor-node`, `tensor-codemode`, `tensor-ffi`) reaches the engine through
that facade. `tensor-measure` is a dev-only harness. Nothing calls upward.

Dependencies (`Cargo.toml`): `tensor-digest` (always; content identity),
`tensor-json` and `regex-syntax` (optional, only under feature `compiler`).

## Crate map

Source tree by layer; each row is a real directory or file.

| Area | Files | Responsibility |
|---|---|---|
| compiler entry | `compile.rs`, `compile/` (`control.rs`, `partition.rs`, `assemble/`) | `compile_grammar_json*`, stage assembly, call-local budget, `EndBorrowClass`/`MaterializedEndCell` precomputation (`end_cells.rs`), layout fallback (`states/layout.rs`), partition/minimization (`minimize.rs`), `CellInterner`, and public-state graph freeze (`states.rs`). |
| grammar input | `grammar/` | Load untrusted `grammar.json`, normalize, flatten, promote, lower to `PreparedGrammar` (`finish.rs` with `FinishScratch` reuse). |
| vocabulary | `vocab/` | Number public symbols, names, flags and field ids to match the oracle's `Language` API. |
| LR construction | `lr/` | Deterministic LR(1)-family automaton; static precedence; declared conflicts only; minimization; `RawEndProvenance` capture. |
| decisions | `resolve/` | Compile declared conflicts into bounded decision automata (or refuse by name). |
| lexical compiler | `lexgen/` | Unicode becomes byte DFAs here; per-mode lexer tables, recovery token sets, closer/pattern loans (`donors.rs`, `pattern_loans.rs`), `FLAG_WIDENED_PORTABLE`, and unified masked DFA (`unified_dfa.rs`). |
| driver | `parse/mod.rs`, `actions.rs`, `frames.rs`, `parser.rs` | One shift/reduce driver, one stack, one tree; retained `Parser` configuration. |
| input | `parse/input.rs`, `input/{coordinates,decisions,receiver,symbolic}.rs`, `encoding.rs` | Token buffering, interned scanner snapshots, call-local token cache, masked recovery arbitration, source decoding with original-coordinate maps. |
| runtime lexer | `lexer/` | Allocation-free byte lexer over per-mode DFA rows and masked `UnifiedDfa` partitions. |
| scanner | `scan/` (`model`, `lexical`, `runs`, `delimited`, `families`, `layout`, `markup`, `guard`, `geometry`, `heads`, `stack`, `borrow`, `langfile`, `config`) | External tokens from scanner data through shared primitives; transactional snapshots. [`src/scan/INVENTORY.md`](src/scan/INVENTORY.md) lists primitives. |
| decisions runtime | `parse/deferred.rs`, `deferred/` | Execute the compiled decision automata; tree-free recognizers, memo, rejected-reading ordering, version law. |
| recovery | `parse/recovery/{mod,facts,frontier,eof,machine,nominate,session,publish,trace,shadow}.rs` (+ `dag/mod.rs` and subdirs `{dag,eof,frontier,machine,nominate,session,publish}/*`), `parse/error.rs`, `parse/facts.rs` | Bounded acyclic symbolic recovery over persistent LR summaries (`facts -> machine -> frontier -> dag -> eof -> nominate -> session -> publish`, with `publish.rs` as sole `Builder` importer), `EndBorrowClass` EOF separation, and identity-merged `RecoveryDag`. See [`docs/architecture/recovery.md`](../../docs/architecture/recovery.md). |
| tree build | `parse/builder.rs` | Reduction arena; hidden lists stay ropes until one linear public-view pass. |
| tree | `tree.rs`, `tree/` (`navigation`, `cursor`, `ranges`, `sexp`, `edit`) | Public node API, cursors, byte/row/UTF-16 coordinates, s-expressions, edits. |
| reuse | `parse/reuse.rs` | Bounded reuse of an old tree after edits; must equal a fresh parse observably. |
| query | `query/`, `query/` (`compile`, `exec`, `structure`, `text`, `codec`) | Compile and execute structural patterns, captures and predicates; prepared packs; `OnceLock` `QueryStructureIndex` in `derived`. |
| language model | `language.rs`, `table.rs`, `states.rs`, `langfile/` | `Language` and its section codecs (vocabulary, productions, parse tables + v11 end/layout tails, lexer + v11 `UnifiedDfa` tail, decisions, scanner, queries, states). See [`docs/architecture/wire-format.md`](../../docs/architecture/wire-format.md). |
| runtime support | `control.rs`, `derived.rs`, `fasthash.rs` (`tensor-digest` re-exported as `sha256`) | One call-owned invocation permission; first-use `Derived` slot caches over immutable language data (`v0.5`: `QueryStructureIndex`); hashing. |
| tooling | `dump.rs`, `examples/{dump,bench,query}.rs` | TSDUMP/2 rendering and developer probes (`shadow_audit` CLI compare in `examples/dump.rs`). Library code must never call tooling. |
| research | `crucible.rs`, `kernel.rs` | Stage 9 sketches. Not used by parsing, queries, edits or loading. |

## Public surface

`src/lib.rs` re-exports `Language`, `SymbolId`, `FieldId`, `Steps`, `Tree`,
`NodeRef`, `LangFileError`, and (feature `compiler`) `CompileError`,
`CompileErrorKind`, `CompileLimits`, `CompileStats`, `compile_grammar_json`,
`compile_grammar_json_with_limits`.

- `Language` owns vocabulary, public symbol/field mappings, productions, parser
  tables, lexer tables, scanner configuration, deferred decisions, query packs
  and public-state graph. `Language::from_bytes` / `from_owned_bytes` /
  `from_static_bytes` validate a complete file before publishing (borrowed input
  is copied, owned input retained, static input keeps its lifetime).
  `Language::to_bytes` writes one. `Language::prepared_identity` hashes
  behavior-bearing content, including effective kind lookups. Caches and
  package metadata are excluded. Rebuild caches and identity indexes that
  used version 1 prepared identities; artifact-digest indexes are unaffected.
  `MAX_IDS = 1 << 16`; `SymbolId`/`FieldId` are `u16`; `END = 0`,
  `ERROR = u16::MAX`. Lookup helpers: `symbol`, `symbol_name`, `id_for_kind`,
  `field_id`, `field_name`, `public_symbol`, `subtypes_for_supertype`,
  `query_pack`, `add_query_pack`, `is_named`/`is_visible`/`is_supertype`.
- `parse::parse(language, source) -> Tree` is the unfueled entry. Controlled
  entries are `parse_with_control`, `parse_utf16_with_control`,
  `parse_with_reader_and_control`, `parse_with_ranges`,
  `parse_with_old_tree`, `parse_with_old_tree_and_trace`.
- `parse::Parser` retains language (`new`, `new_shared`, `set_language`,
  `set_language_shared`), included ranges, `set_timeout_micros`, `set_fuel`,
  `set_cancellation_flag`, `set_logger`. `reset` does not discard them. Parse
  methods: `parse`, `parse_with_control`, `parse_utf16_with_control`,
  `parse_with_reader_and_control`, `parse_with_decoder_and_control`,
  `parse_utf16_with_reader_and_control`, `parse_utf16_le`/`_be`,
  `parse_with_trace`, `parse_with_progress`, `parse_shared`.
- `Tree` exposes `root`, `root_node`, `root_node_with_offset`, `nodes`, `walk`,
  `language`, `included_ranges`, `with_offset`, `source_len`,
  `canonical_source`, `original_byte`, `is_retained_source`,
  `tree_source_bytes`, `canonical_byte_range`, `edit(&InputEdit)`,
  `changed_ranges(&Tree)` and `changed_ranges_with_control(&Tree, &dyn Control)`.
  Each `Node` carries `index`, `id` (opaque
  process-local identity), `symbol`, `next_parse_state` (execution state, reuse
  only), `public_states` (`states::NodeStates`: entry/exit `PublicState`, never
  used to execute actions) and `field`. `NodeRef` is the borrowed public view:
  `kind`, `is_named`/`is_extra`/`is_missing`/`is_error`/`has_error`,
  `start_byte`/`end_byte`, `start_point`/`end_point` (row, column) and their
  `_utf16` forms, `child_count`, `child`, `field_name_for_child`, `field_id`,
  `field_name`, `parent`, `to_sexp`.
- `control::{Invocation, Refusal, RefusalKind, Phase, Progress}` is the call
  permission. `Phase` = Input, Decode, Ranges, Lex, Scan, Recognize, Recover,
  Publish, Reconcile, Query. `RefusalKind` = Fuel, Cancelled, Timeout, Callback,
  Encoding, Range, Resource.
- `query::Query::new(language, source)` / `from_bytes` / `to_bytes`; accessors for
  capture names, pattern count and extents, rootedness, predicates, guarantees;
  `disable_pattern`, `disable_capture`, `satisfies_text_predicates`. `QueryCursor`
  applies `set_byte_range`, `set_point_range`, `set_containing_byte_range`,
  `set_containing_point_range`, `set_max_start_depth`, `set_match_limit`,
  `set_text_mode`, then `matches`/`captures` (plain or `_with_control`) or
  `execute_with`. `walk` returns a resumable `QueryWalk`; `next_with` consumes
  predicate text within the next required scheduling scope. Dropping the walk
  does not finish the search. Controlled batch calls remain all-or-nothing. Errors: `QueryError`/`QueryErrorKind`. `QueryText`/`TextMode`
  select original bytes or an authoritative caller provider.
  A window whose nonzero start and end are equal selects the nodes that
  strictly contain that position, as the reference does, in both byte and
  point windows. An end of zero still means unbounded. Finite lists can see
  pressure outside a window but do not expand the search domain.
- `dump::dump2(&Tree) -> String` renders the complete TSDUMP/2 parity form.
- `states::{PublicState, NodeStates, PublicStates}` is the caller-visible grammar
  observation graph (empty for artifacts predating it).
- `crucible::interpret` is a fuel-bounded trace interpreter; `kernel::ingest` /
  `KernelRegion::{verify, self_ingest, commit}` is a quine-seal sketch. Both are
  experimental bookshelves, not engine mechanisms.

## Language-file contract

`langfile/` owns the wire format (magic `TALANG\0\0`). `VERSION = 12`,
`SECTIONS = 7`, header `72 + 7*16 = 184` bytes (`176` for v6); readers accept
versions 6 through 12 (`(6..=VERSION)`) and refuse others by number instead of
reinterpreting them. The seven sections are vocabulary (with the v9/v10/v11
public-state graph, ordered lookaheads and execution-frame origins, encoded in
v12 as `parse_table`-derived rows with `global_self`/`global_const`, interned
sparse patches, and pooled `LookaheadOrder`),
productions, parse tables (with v11 `MaterializedEndCell`s, `state_end_policy`,
and `layout_fallback` bitset), lexer tables (with v11 `UnifiedDfa` partitions,
`mode_bitsets`, `direct_masks`, `recovery_mode_masks`, and `external_arb`, see
[`docs/architecture/lexer.md`](../../docs/architecture/lexer.md)), deferred
decisions, scanner configuration and query packs. When `Language::to_bytes`
re-encodes a packed `v6..=v10` artifact, it appends canonical conservative v11
tail metadata; `v6..=v11` public states upgrade to canonical v12 derived
encoding so reloaded bytes always validate as v12. The header carries
optional grammar package semantic-version metadata; it is not part of behavior
identity. See [`docs/architecture/wire-format.md`](../../docs/architecture/wire-format.md).

The scanner's `missing_stateless` flag preserves scanner state when recovery
inserts a missing external token. Scanned tokens still apply their effects.
Setting this flag changes the prepared behavior identity. Leaving it clear
preserves the existing identity for that scanner.

Readers use checked little-endian access (`wire.rs`), bounded counts charged
before allocation (`wire::Budget`), aligned section spans and cross-table
validation (`validate.rs`) before any runtime call. Unknown versions, tags,
flags, symbol roles, actions or scanner primitives are errors, never ignored.

Load limits: `MAX_VOCABULARY_NAME_BYTES = 16 MiB` per expanded name and
`MAX_LANGFILE_MATERIALIZATION_BYTES = 256 MiB` cumulative per load (bytes,
counted arrays, expanded data). These are wire-accounting limits, not heap or
RSS quotas. A failed load publishes no partial language and leaves prior owners
unchanged. `source_info(&[u8])` borrows only the header/name prefix; it is not
whole-artifact validation.

Packed rows and DFA payloads keep their backing bytes where possible; decoding
also builds the lookup indices the runtime requires, so validation and index
work belong to loading, not to an unreported first parse. Derived accelerators
(`derived::Derived<T>`, e.g. scanner head candidates) are `OnceLock` caches over
immutable file bytes: exact, never serialized, never compared, empty after clone.

## Compiler

Feature `compiler` (default). Entry points `compile_grammar_json(grammar,
scanner)` and `compile_grammar_json_with_limits(grammar, scanner, limits)`.
The methods `compile(grammar, scanner, limits)` and `vocabulary_of(grammar)` on
a `grammar::Generator` value (`PreSchema`, `PreReserved` or `Current`) build for
that generator target instead of inferring it from `$schema` and `reserved`. The
source digest still names the unmodified bytes.

Stage order (`compile/control.rs::STAGES`): load, prepare, vocab, lr, resolve,
lexgen, scan, assemble. `CompileLimits` fields and defaults:

| Field | Default |
|---|---|
| `max_input_bytes` | 16 MiB (grammar + scanner JSON, checked before decoding) |
| `max_depth` | 96 |
| `max_work` | 8_589_934_592 aggregate |
| `max_stage_work` | 2_147_483_648 per stage |
| `max_allocation_bytes` | 12 GiB cumulative charge (not peak RSS) |
| `max_table_cells` | 134_217_728 |
| `max_duration` | 180 s cooperative |

One `Budget` (shared, never renewable) spans the whole call; nested work cannot
reset it. Charges are explicit work plus conservative storage envelopes, not CPU
counts, allocator samples or a preemptive timeout. Exhaustion is
`CompileErrorKind::Resource`; grammar defects are a distinct kind. Semantics per
stage are in [`docs/architecture/compiler.md`](../../docs/architecture/compiler.md).

Compiler success proves only that a `Language` was produced; it says nothing
about runtime latency, parity, or packaging.

## Runtime

One parse call, top to bottom (full mechanism in
[`docs/architecture/runtime.md`](../../docs/architecture/runtime.md)):

```
encoding            decode UTF-8/UTF-16/custom/chunked reader into a SourceMap
Invocation          one call-owned permission; first refusal is sticky
parse_core          ONE shift/reduce loop: one stack, one tree
  Input::current    next token: lexer::next_token_with_control, scan::scan_next
  table             packed action/goto rows
  deferred          declared-conflict cells resolved by tree-free recognizers
  frames            nonterminal extras in their own frame
  reduce            Builder::branch
  on_error          bounded recovery, then continue
Builder::finish     hidden nodes spliced, aliases, fields, ERROR reshaping
Tree                arena whose stored children are the public view
```

Invariants:

- One stack, one tree. Lookahead and recovery explore *summaries*, never
  competing trees. No GLR, no backtracking over trees, input read once.
- Every input-sized loop charges work or polls the invocation; denial ends the
  call with a structured refusal and publishes nothing.
- Caches inside a call are exact functions of (cursor, scanner snapshot, mode).
  Caches across calls are `derived::Derived<T>` over immutable language data.
- No kind names or language names in conditions. Fences, separators, closers and
  shape predicates are inferred from table and production data; the only
  spelling-derived recovery classes live in one lexical table keyed by symbol.
  Misplaced layout recovery uses per-state
  `ParseTable::allows_misplaced_layout_fallback(state)` (precomputed on `v11`
  tables, derived at decode on `v6..=v10` tables; zero subtype checks in
  `parse/`, enforced at `== 0` by `check_invariants.py`).
- Nonterminal-extra frames reaching an eager frame-completing reduction with
  immediate `Accept` leave without scanning/lexing an inner lookahead; scanner
  exhaustion checks eager `Primitive::Eof` explicit-end prefixes first, then
  multiline continuation recovery (`exhausted_document`), then `Primitive::EofExhausted`
  explicit-end prefixes (preserving anonymous bare-delimiter error halts).
- Error recovery sits behind a sealed `parse/recovery` facade with explicit
  state machines (`parse/recovery/dag/` implements the identity-merged bounded
  recovery version DAG over `RecoveryBucketKey` + `EquivalenceClass` with
  `MAX_PACKED_EDGES = 4`, `MAX_ACTIVE_CLASSES = 16`, two-regime Pareto dominance,
  and `EndBorrowClass` / `MaterializedEndCell` `END` isolation, leaving
  `parse/deferred/version_law` untouched). `parse_with_recovery_trace` captures
  structured call-scoped `RecoveryTrace` decisions (`LawId` / `RecoveryEvent`)
  with zero overhead when inactive and no stdout/stderr output. See
  [`docs/architecture/recovery.md`](../../docs/architecture/recovery.md).
- Old trees are read-only reuse hints. `parse/reuse.rs` must produce output
  observably identical to a fresh parse; a passing reuse test is not proof that
  incremental recognition reused work.
- Byte offsets and `Point`s are reported in the caller's original encoding
  coordinates, including UTF-16 and chunked-reader input.
- `Tree::included_ranges` preserves the declared windows on a fresh parse.
  Edits move these coordinates but never change `Tree::parsed_whole_input`.
  Node points need not equal those declarations. A token ending at a shared
  byte uses the left window's extent; a token starting there uses the right
  window's origin subject to the preceding token's position. A later-row
  empty marker can extend the left token at that boundary. A marker inside
  a token does not split it.

## Error model

Three separate channels, never conflated:

- `LangFileError`: offset plus a stable invariant reason for malformed,
  truncated, unsupported or inconsistent language-file bytes. Corrupt input
  gives this error, never a panic or out-of-bounds read.
- `CompileError`/`CompileErrorKind`: grammar or resource failure at a named
  stage, with no partial `Language` returned.
- `Refusal` (`control.rs`): the call could not continue due to fuel, cancellation,
  deadline, callback denial/reentry, invalid encoding, invalid included range, or
  a finite engine representation limit. Sticky: the first refusal wins and no
  partial tree, query result or changed-range result is published. Retry needs a
  new `Invocation`.

Malformed but validly encoded source is *not* an error channel: it produces
`ERROR`/`MISSING` nodes in a complete tree.
During recovery, returning from a nonterminal extra does not erase repair
cost from the candidate tree.

## Determinism

Given identical prepared data, input, included ranges and configuration,
observable output is deterministic: tree shape and order, node kinds, fields,
capture order, s-expressions and TSDUMP/2 bytes. No randomness, clock, locale,
environment variable or hash iteration order participates. Symbol numbering,
state numbering and minimization are functions of the grammar file.

Refusals are deterministic in the sense that they depend only on the declared
limits and the observed work, not on scheduling or the host.

## Fuel, cancellation, call boundary

There is no main loop, daemon, watcher, timer, thread, or ambient registry.
Every operation is a call with a named caller:

- `Invocation` carries cumulative work fuel, a cooperative deadline, a
  cancellation flag and a progress callback. Input acquisition, decoding,
  ranges, lexing, scanning, recognition, recovery, publication, reconciliation
  and query traversal share that one permission. Helpers receive a sealed view
  and cannot reset it.
- Controlled changed-range comparison charges included-window boundaries in
  `Phase::Reconcile` as well as tree traversal. Refusal leaves both trees
  unchanged and returns no partial range list.
- Reader callbacks may split scalars across chunks; permission is checked after
  callback return, including at EOF.
- Compilation has its own `CompileLimits` budget; encoding a language file is a
  separate call.
- Standard-library bulk operations, allocation, destruction and host callbacks
  are cooperative boundaries, not preemptible instructions. No absolute
  cancellation latency bound, panic containment guarantee or allocator quota
  follows from fuel support.

## Unsafe boundary

`#![forbid(unsafe_code)]` at crate root. No module relaxes it. There is no
`unsafe` block, no raw pointer, no FFI and no SIMD intrinsic in this crate.

## Feature flags

| Feature | Default | Effect |
|---|---|---|
| `compiler` | on | Adds `compile`, `grammar`, `vocab`, `lr`, `resolve`, `lexgen`, `recipe`, `dep:tensor-json` (bounded, order-preserving RFC 8259 JSON) and `dep:regex-syntax`. |
| `shadow_audit` | off | Exposes `parse::recovery::shadow` (`ShadowMode`, `ShadowReport`, `ShadowMismatch`, `parse_with_shadow`) for side-by-side differential testing; zero overhead and zero env-var reads when disabled. |

With `default-features = false` the crate loads language files, parses, builds
trees, edits, computes ranges and runs prepared queries using only std plus
`tensor-digest`. regex or `#match?` predicates that need the full compiler refuse
explicitly; they never silently degrade to literal or unfiltered matches. Public
`sha256` re-exports `tensor_digest::sha256`: there is no second compressor.

## Tests

Integration tests are consolidated under `Cargo.toml` (`autotests = false`) into two binaries plus `#[cfg(test)]` unit submodules that include files from `tests/` (`langfile/mod.rs`, `lexgen/mod.rs`, `lexgen/donors.rs`, `parse/recovery/mod.rs` and `query/codec.rs`); run those with `--lib`. `control.rs` keeps its unit test inline. `tests/support/` holds shared helpers (`ts2.rs`, `wire.rs`, `scan.rs`, `par.rs`, `lang_cache.rs`) and fixture-freezing scripts.

| Target / Module | Entry / Files | Covers |
|---|---|---|
| `langfile` (`--no-default-features` compatible) | `tests/langfile.rs` -> `langfile/{activation,packed_tables,budgets,deferred,aggregate_budget,fixture}.rs`, `crucible.rs`, `kernel.rs`; without `compiler` also `query.rs` -> `query/{aggregate_budget,observations,predicates}.rs` | Language-file conformance (`v12` derived public states and pooled lookahead orders, `v11` literal fixtures, `v6..=v11` backward read + `to_bytes()` upgrade, wire budgets, zero-copy packed tables) and the two research modules' fuel/seal gates. Without `compiler` it also replays the query files that `engine`'s ignored `query::observations::` tests export to `TA_ENGINE_QUERY_FILES`. |
| `engine` (`--features compiler`) | `tests/engine.rs` -> `parity.rs`, `compile.rs`, `grammar.rs`, `vocab.rs`, `lr.rs`, `resolve.rs`, `lexer.rs`, `lexer/unified_masked_dfa.rs`, `scan.rs`, `scan_eof.rs`, `scan_heredoc.rs`, `langfile_live.rs`, `parse.rs`, `tree.rs`, `tree/edits.rs`, `parse/encoding.rs`, `query.rs`, `soak.rs`, `unseen.rs` | Complete TSDUMP/2 parity floors, compile stages against oracle dumps, unified masked DFA recovery/partition controls, scanner EOF/heredoc primitives, live compiled-vs-wire equality, edit/encoding/query checks, full corpus soak roundtrips, and unseen synthetic grammars. |
| Library unit tests | `cargo test -p tensor-engine --lib` (`src/parse/recovery/mod.rs` -> `tests/parse/recovery_{deferred,eof,extra_frame,nested_eof_caller,end_cell,dag}.rs`, plus `tests/query/small_query_budget.rs`) | Direct internal invariants for `EndBorrowClass`, `RecoveryDag`, extra-frame unwind, EOF nomination, and compact query codec bounds. |

A passing target proves only its named scope. Every suite is anchored to frozen
external observations or checked-in corpora, not to this engine's own output.

## Status and limits

Implemented: grammar compilation, language-file write/read for versions 6-12
(the encoder writes version 12; versions 6-11 remain loadable and upgrade cleanly
on `to_bytes()`), deterministic recognition without GLR, bounded `RecoveryDag` +
`EndBorrowClass` + `UnifiedDfa` recovery, tree/edit/range APIs, queries and
predicates, and control refusals. Complete TSDUMP/2 parity is the acceptance
standard. Checked-in corpora and serialized Linux `x86_64` oracle replays measure that
standard (see [`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md) for verified results);
this contract states invariants and boundaries, never unverified checkout guarantees.

Architecture guides: [`README.md`](../../docs/architecture/README.md) · [`layers.md`](../../docs/architecture/layers.md) · [`compiler.md`](../../docs/architecture/compiler.md) · [`runtime.md`](../../docs/architecture/runtime.md) · [`recovery.md`](../../docs/architecture/recovery.md) · [`lexer.md`](../../docs/architecture/lexer.md) · [`wire-format.md`](../../docs/architecture/wire-format.md) · [`BENCHMARKS.md`](../../docs/BENCHMARKS.md) · [`tensorast-architecture.html`](../../docs/architecture/tensorast-architecture.html).

Not qualified, and not claimed here:

- Canonical reference state numbering, error-state admission and lookahead
  ordering (the public-state graph exists from version 9 and is written in
  version 10; it is not certified drop-in).
- Real edit-recognition reuse as a measured incremental mechanism.
- Any latency claim. Sub-1 ms applies only to a complete public call on an
  editor-typical file, measured on a declared machine with frozen inputs and
  first use included; no such result is claimed by this document.
- Panic containment, allocator quotas, host portability beyond the tested
  targets, or universal grammar acceptance from a finite corpus.
- `crucible` and `kernel` as self-computing/self-modifying mechanisms.
- Packaging, semantic identity, relation evidence and later research stages.

Known parity differences for the alpha drop-in target are recorded in
[`docs/KNOWN_ISSUES.md`](../../docs/KNOWN_ISSUES.md).
Note: this is a repository path and does not resolve inside an extracted SDK package. This
contract does not restate the differences.
