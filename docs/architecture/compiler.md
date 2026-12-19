# Universal Compiler Architecture (`feature = "compiler"`)

The `tensor-engine` compiler converts untrusted `grammar.json` and optional `scanner.json` descriptions into a portable, validated `Language` table bundle (`.tlang`). Doing that heavy work ahead of time lets runtime applications disable the compiler (`default-features = false`) and load languages quickly with zero regex-compiler or JSON-parser dependencies, while a single non-renewable `compile::control::Budget` bounds every compilation step.

## Entry Points & Resource Budget (`compile.rs`, `compile/control.rs`)

Public entry points in `src/compile.rs`:

- `compile_grammar_json(grammar, scanner) -> Result<Language, CompileError>`
- `compile_grammar_json_with_limits(grammar, scanner, limits) -> Result<(Language, CompileStats), CompileError>`
- `vocabulary_of(grammar_json) -> Result<Vocab, CompileError>` (runs `load -> prepare -> vocab` for caller-visible vocabulary inspection without table construction)
- `grammar::Generator::Current.compile(grammar, scanner, limits)` and `Generator::Current.vocabulary_of(grammar)` select a specific target for both operations.

The first three calls infer the original generator conventions from `$schema` and `reserved`. Use these to reproduce a pinned build. When regenerating an older description with a known newer generator, select that target instead. The same bytes can legitimately produce different trees: on a hidden rule for a literal between brackets, the older build hides the literal while the newer build exposes an anonymous child. Target selection follows input validation and precedes preparation. It never rewrites the description or changes its source digest. Bind caches to the prepared language, not the source digest alone. [Paired test](../../crates/tensor-engine/tests/compile.rs).

Every compilation allocates one shared `Budget` (`Rc<State>`) spanning eight budget stages (`compile::control::STAGES = ["load", "prepare", "vocab", "lr", "resolve", "lexgen", "scan", "assemble"]`, where `lexgen` is `STAGES[5]` and `scan` is `STAGES[6]`). In actual pipeline execution (`compile.rs`), `scan::configure` runs immediately before `lexgen::build` so lexer generation already sees `Some(&scanner)` and `Some(&deferred)`:

1. `load`: parses grammar JSON in a single pass with `tensor-json` under `Budget::parse_json` (`max_input_bytes = 16 MiB`, `max_depth = 96`), preserving declaration order natively.
2. `prepare`: normalizes, flattens, promotes, and prunes rules (`grammar::prepare`).
3. `vocab`: numbers public symbols, canonical public aliases, lookup symbols, and field ids (`vocab::number`).
4. `lr`: builds and minimizes the deterministic LR(1)-family automaton (`lr::build_with_vocab`).
5. `resolve`: compiles declared conflicts into deterministic decision automata (`resolve::build_with_vocab`).
6. `scan` (`STAGES[6]`): configures external-scanner primitives and compiles nested pattern DFAs (`scan::configure`).
7. `lexgen` (`STAGES[5]`): lowers Unicode regex HIR to byte classes, per-mode DFAs, recovery token sets, and `UnifiedDfa` (`lexgen::build`, using `&scanner` and `&deferred`).
8. `assemble` (`STAGES[7]`): freezes `PublicStates`, computes `EndBorrowClass` / `MaterializedEndCell`, minimizes tables, computes the layout fallback bitset, indexes rows, and publishes `Language` (`compile::assemble`).

### `CompileLimits` Defaults

Default resource ceilings enforce bounded compiler work, memory allocation, table cells, and wall-clock time across all eight stages.

| Limit | Default | Enforcement |
|---|---|---|
| `max_input_bytes` | `16 MiB` | Checked against combined `grammar.len() + scanner.len()` before decoding. |
| `max_depth` | `96` | Enforced on JSON containers (`Budget::parse_json`) and recursive rule expansion. |
| `max_work` | `8_589_934_592` | Aggregate visit/copy charge across all 8 stages. |
| `max_stage_work` | `2_147_483_648` | Per-stage work ceiling indexed by `STAGES`. |
| `max_allocation_bytes` | `12 GiB` | Cumulative requested storage charge (not peak RSS; never refunded on drop). |
| `max_table_cells` | `134_217_728` | Aggregate derived table cells across LR, resolver, lexer, and assembly. |
| `max_duration` | `180 s` | Cooperative elapsed-time check polled every `CLOCK_STRIDE = 4096` charges. |

Exhaustion records a sticky `CompileError { kind: CompileErrorKind::Resource, .. }` and returns no partial `Language`. Grammar defects return `CompileErrorKind::Unsupported` naming the refusing stage and grammar fact.

## Pipeline Stages

### 1. Grammar Input & Preparation (`grammar/`)

- `grammar/load.rs` parses `grammar.json` into AST `Rule` trees (`Blank`, `String`, `Pattern`, `Symbol`, `Seq`, `Choice`, `Repeat`, `Repeat1`, `Field`, `Alias`, `Prec`, `DynamicPrec`, `Token { immediate, .. }`, `Reserved`).
- `grammar/prepare.rs` and submodules (`alias_uses`, `flatten`, `lexical`, `lower`, `promote`, `reachability`, `finish`) lower rule expressions into flat `Production`s over indexed `Sym` (`End`, `Terminal`, `External`, `NonTerminal`), extract token definitions, compute `reserved_sets`, and identify `extra_symbols` and `supertypes`.
- [Token declarations](../../crates/tensor-engine/src/grammar/prepare/lexical.rs) are indexed before simplification. One plain outer token wrapper can denote the same declaration as its contents. Nested wrappers, immediacy and explicit precedence can separate declarations even when the two match the same bytes. Only a shared declaration inherits its first occurrence's priority. Promotion, lowering, extras and reserved sets use the same index; none reconstruct identity from the compiled matcher.
- A token has no internal syntax children. Its matcher strips fields, aliases and dynamic precedence inside the token, retains lexical precedence, and takes immediacy from the declaration rather than an arbitrary branch. Invalid embedded symbols still fail preparation.
- An inlined rule is not a pasted sequence. [Lowering](../../crates/tensor-engine/src/grammar/prepare/lower.rs) retains its scope in the expression arena. [Flattening](../../crates/tensor-engine/src/grammar/prepare/flatten.rs) ends the definition's own reduction scope independently of an empty caller suffix. A field supplied by the caller still binds the expanded steps. The distinction disappears before LR construction. See the [paired reference controls](../../crates/tensor-engine/tests/parse/tree_shape.rs).

### 2. Vocabulary Numbering (`vocab/`)

- `vocab/numbering.rs` assigns deterministic `SymbolId` (`u16`) and `FieldId` (`u16`, slot `0` unused) tables, keeping `END = 0` and reserving `ERROR = u16::MAX`.
- Tracks `public_symbols` (canonical alias targets), `lookup_symbols` (original kind-name lookup identities), `grammar_visible` (visibility before alias substitution), and `SymbolInfo { name, named, visible, supertype, role }`.

### 3. LR(1) Automaton & `RawEndProvenance` (`lr/`)

- `lr/model.rs` computes `FIRST` sets, `nullable` flags, dotted `ItemMeta`, pinned terminals (`END`, externals, and internal-aliased externals), and extra entry roots.
- `lr/construct.rs` builds LR(1) states under `MergeLaw::Lookahead` (or `MergeLaw::Exact` on conflict-solver retry), preserving kernel lookahead correlations, `danger::Danger` lookahead guards, and caller-local `PublicObservation` lineage.
- **Pre-discard `RawEndProvenance` capture (`lr/mod.rs`, `lr/construct.rs`, `lr/minimize.rs`):** Because `Automaton` discards heavy `LookItem` sets after LR construction and minimization, each state records a compact `RawEndProvenance` summary while dotted items still exist:
  - `has_native_end_reduce`: true when a completed item in the state carries `END` in its native lookahead.
  - `has_unshifted_mandatory_delim`: true when an active item (`dot > 0`) still expects an unshifted terminal delimiter ahead of the dot.
  - `enclosing_nonterminals`: sorted, deduplicated variable indices (`lhs`) of open active items (`0 < dot < rhs.len()`).
- `lr/minimize.rs` merges compatible same-core states (`RawEndProvenance` is preserved conservatively across merges), interns class-mapped action slices per split via `CellInterner`, `flat_row`, and `find_group_slot`, and numbers states in deterministic BFS order.
- `Automaton::lexical_rivals_bounded` (`lr/mod.rs`, `lr/construct.rs`) records whether `lexical_reuse_rivals` came from a complete union-DFA walk, gating EOF borrowing in `lexgen/`.

### 4. Declared Conflict Resolution (`resolve/`)

- Every multi-action LR cell (`Automaton::conflict_cells`) compiles into a single deterministic `LrAction::Deferred { decision }` backed by a `DecisionPlan` in `DeferredTables` (`resolve/mod.rs`, `resolve/continuation/*`).
- The resolver first attempts bounded finite-product construction (`Mechanism::Lookahead(u8)` / `CombinedStates` / `DynamicPrecedence` / `RuleOrder` / `BalancedGroups`, up to 512 product nodes, 8,192 configurations, 128 exposed stack edges, 131,072 reduction-closure steps, 16 cursor registers).
- When finite bounds or caller-dependent continuations refuse, the resolver falls back to tree-free runtime recognizer tables (`Mechanism::Recognizers`), or retries once on `MergeLaw::Exact`. Unproved ambiguous ties fail with explicit `CompileError` refusals, never silent action-zero choices.

### 5. External Scanner Configuration (`scan/`)

- `scan::configure` lowers optional `scanner.json` declarations into `ScannerConfig` data primitives (`pattern`, `balanced`, `delimiter`, `region`, `heredoc`, `block`, `until`, `terminator`, `layout`, `literal`, `eof`, `eof_exhausted`, `never`) with bounded guards and transactional `ScanState` effects.
- `ScannerConfig::external_can_match_eof` (`scan/mod.rs`) reports whether an external scanner symbol can match at physical EOF or trailing padding without a physical opening byte.

### 6. Lexical Compiler (`lexgen/`)

- `lexgen/regex.rs` and `lexgen/pattern.rs` compile Unicode HIR patterns (`regex-syntax`) into byte NFAs (`lexgen/nfa.rs`) and partition the byte alphabet into equivalence classes (`byte_classes: [u8; 256]`, `class_count <= 256`).
- `lexgen/mod.rs` and `lexgen/dfa.rs` intern lexical modes from automaton terminal/reserved/external signatures, build per-mode fast-path DFAs (`LexTables::modes`) reusing generation-stamped `FinishScratch` buffers, `Rc<[Config]>` subset interning, memoized `pair_walks`, single-pass `build_reuse_rivals` (`lexgen/separators.rs`), and `cached_first_bytes` (`lexgen/receiver.rs`), compute `separator_start`, `word` / keyword extraction DFAs, and `error_mode` (`lexgen/recovery.rs`), and borrow `Eof::End` from an observing entry mode (`borrow_entry_eof_without_rivals`) when reserved sets, EOF-capable externals, keyword regimes, and bounded lexical rivals do not interfere.
- Compiled resource metrics across all 41 catalog grammars are tracked in [BENCHMARKS.md](../BENCHMARKS.md) (Alpha checkpoint table covers the initial 40).
- `lexgen/unified_dfa.rs` builds `UnifiedDfa` (single minimized global byte DFA with deterministic mode-cluster fallback partitioning under `PartitionLimits`), `UnifiedAccept` metadata, `direct_masks`, `recovery_mode_masks`, and `external_arb`, and runs `verify_fast_path_equivalence` across every mode's boundary probes. See [lexer.md](lexer.md).

### 7. Assembly & Minimization (`compile/assemble/`)

`compile/assemble/mod.rs` executes the final assembly sequence in strict phase order:

1. **Productions & deferred symbol remapping (`assemble_productions`, `remap_deferred`):** Lowers `ProdRef`s to `ProductionInfo` (`Steps<ChildInfo>`, `Steps<SymbolId>`) and computes `own_identity` and transparent `unit_capabilities`.
2. **Parse table construction (`build_parse_table`):** Translates `LrState` rows into `ParseState`s and interns `external_valid` masks.
3. **Public-state freeze (`compile/assemble/states.rs::freeze`):** Freezes `PublicStates` (`PublicState` graph, `origins`, and sparse `LookaheadOrder` permutations) *before* execution compaction so caller-visible state observations stay decoupled from execution table numbering.
4. **`EndBorrowClass` & `MaterializedEndCell` computation (`compile/assemble/end_cells.rs::compute`):** Runs *before* execution-state minimization using `minimize::baseline_classes` and `group_public_state` to inspect donor cohorts sharing `(PublicState, external_mask)` without splitting baseline minimized states. Classifies each pre-minimization state into `Direct`, `Forbidden`, or `MaterializedCell(u16)`, enforcing local reduction membership, unshifted mandatory-delimiter rejection (`RawEndProvenance`), predecessor reachability (`predecessors_at_arity`), and `FLAG_FORBID_SELF_NESTED` / `FLAG_REQUIRES_GOTO_MATCH`.
5. **Execution-state minimization (`compile/assemble/minimize.rs::minimize`):** Coarsest stable partition over `minimize::Row { seed, lex_mode, external_mode, end_policy, actions, gotos }`. Including `end_policy` in `Row` guarantees states with incompatible `EndBorrowClass` never merge. Remaps `table.start`, `deferred`, `public_states.origins`, and `state_end_policy` through `execution_map`.
6. **Layout recovery fallback & row indexing:** `states::layout::compute_layout_recovery_fallback` computes the per-state `layout_fallback: Vec<u64>` bitset strictly from parse-table actions and scanner capabilities; `table.indexed()` builds `StateIndex` (`Small` / `Dense` / `Sparse`); `subtypes::build` builds `supertypes` / `subtypes`.
