# Byte Lexer & Unified Masked DFA (`lexgen/`, `lexer/`, `parse/input/receiver.rs`)

`tensor-engine` compiles all Unicode regular expressions and literal tokens at build time (`lexgen/`) into dense, byte-classed finite automata. The runtime lexer (`lexer/mod.rs`) is allocation-free and contains zero regex or Unicode dependencies.

## Compile-Time Lexical Pipeline (`lexgen/`)

1. **Unicode HIR -> Byte NFA (`lexgen/regex.rs`, `lexgen/pattern.rs`, `lexgen/nfa.rs`):** Lowers pattern rules and string literals into byte-range NFA transitions with `Accept { symbol, precedence, order, from_string }`.
2. **Byte Equivalence Classes (`lexgen/dfa.rs`):** Partitions the 256 byte values by NFA edge endpoints into `class_count <= 256` classes (`byte_classes: [u8; 256]`).
3. **Mode Interning & Keyword Extraction (`lexgen/mod.rs`, `lexgen/separators.rs`):**
   - Each automaton state's `(valid_terminals, reserved_terminals, external_mask)` interns to a lexical mode id `u16`.
   - `demote_keywords` and `WordInteractions` determine whether keywords extract through the grammar's `word` token (`keywords` / `keywords_after_separator`) or remain ordinary literals.
   - `error_tokens` (`lexgen/recovery.rs`) computes the conflict-free error-mode token set; `separator_start` compiles pure-token extras (`skip` edges).
   - **Entry EOF Borrowing (`lexgen/mod.rs`):** `borrow_entry_eof_without_rivals` upgrades a scanner-bearing receiver mode from `Eof::Reject` to `Eof::End` when an observing entry mode admits EOF, `Automaton::lexical_rivals_bounded` is true, reserved sets match, `same_eof_externals` confirms identical `ScannerConfig::external_can_match_eof` subsets, keyword regimes align, and `mode_compatible_with_entry` finds no crossing lexical reuse rival or unshared special boundary.
   - **Separator Closer Loans (`lexgen/donors.rs`, `lexgen/mod.rs`):** `separator_closes` scans non-probe LR rows for native non-extra shifts on non-internal-backed scanner `is_terminator` externals, checks successor states in `successor_close` via `LrAction::Shift { extra: false, .. }` or `LrAction::Reduce { .. }` for a unique paired portable non-immediate ordinary closing literal (`paired_closing_literals`, vetoing `SymKind::End` or conflicting closers), and `Restricted::separator_loan` grants that closer into modes carrying the certified separator without conflicting closers.
   - **Unshadowed Pattern Loans (`lexgen/pattern_loans.rs`, `lexgen/receiver.rs`):** `PatternLoans::build` (`PatternDonors::can_lend`) borrows unshadowed pattern tokens from compatible ordinary modes into `build_ordinary_mode` (`PatternLoans::apply`), including anchoring compatible pattern loans over foreign string literals (`from_string`) on a native non-extra `word` token when the receiver has no contextual non-recovery tokens, while verifying via `error_shadows` that borrowed patterns do not shadow existing tokens in the mode or alter global error-mode ranking. `PatternDonors::word_offers` and `PatternDonors::foreign_word` also lend competing word-shadowing patterns through witnessed lexical modes (`follow.shifted`) when the receiver lacks native word or keyword tokens and matches the donor's external mask and reserved set.
4. **Per-Mode Fast-Path `LexTables` & Compile Reuse (`lexgen/dfa.rs`, `lexgen/separators.rs`, `lexgen/receiver.rs`):** Builds `Mode` descriptors (`start`, `after_separator`, `keywords`, `keywords_after_separator`, `word_allowed`, `word_allowed_after_separator`, `separators`, `Eof::{End, Reject, LiteralNul}`, `invalid_atoms`, `recheck_rejected`) and minimized DFA rows (`MAX_STATES = 131_072`, `MAX_CELLS = 16_777_216`, `MAX_WORK = 100_000_000`, `MAX_SUBSET_CELLS = 4_194_304`). Subset construction reuses generation-stamped `FinishScratch` buffers, `Rc<[Config]>` state keys, memoized `pair_walks` (cleared on DFA mutation), single-pass `build_reuse_rivals`, and `cached_first_bytes`.

## Invention 3: Unified Masked Token DFA (`lexgen/unified_dfa.rs`)

### Architecture
Instead of relying solely on lossy compile-time mode widening across `error_mode`, `lexgen/unified_dfa.rs` unions internal token NFAs and separator NFAs into `UnifiedDfa`:

- **`UnifiedAccept` (`lexer/mod.rs`):** Preserves full `i32` `precedence` (never narrowed), `symbol: SymbolId`, `order: u16` (context-ranked `effective_order`), `mode_bitset_id: u32` (deduplicated index into `mode_bitsets: Vec<u64>`), and `flags: u8`:
  - `FLAG_FROM_STRING` (`1 << 0`)
  - `FLAG_START_CTX` (`1 << 1`)
  - `FLAG_AFTER_SEP_CTX` (`1 << 2`)
  - `FLAG_IS_KEYWORD` (`1 << 3`)
  - `FLAG_IS_SEPARATOR` (`1 << 4`)
  - `FLAG_EXTERNAL_ARB` (`1 << 5`: isolated delimiters or unreachable dialect tokens guarded against cross-mode leakage)
  - `FLAG_WIDENED_PORTABLE` (`1 << 6`: portable literal widened into a mode beyond its direct valid set; computed by `ModeProvenance::widened_tokens` while exempting `valid`, `shared_doubles`, `separator_loan`, `closer_loans`, and strict prefixes of valid literals via `is_prefix_of_valid`)
- **Budget-Safe Partitioned Fallback (`build_unified_dfa_with_limits`):** If unifying all modes into one `UnifiedDfaPartition` would exceed `PartitionLimits` (`max_states`, `max_cells`, `max_subset_cells`, `max_work`, `max_wire_bytes`), modes are deterministically clustered and split into multiple `UnifiedDfaPartition`s, each strictly within budget while retaining identical masked semantics.
- **Per-Mode Masks & Policies:**
  - `direct_masks[mode]`: singleton bitset of `mode`.
  - `recovery_mode_masks[mode]`: recovery-eligible mode bitset (`error_mode` for ordinary modes; self for `error_mode` / `word_mode`).
  - `external_arb[mode]`: `ExternalArb::{LongestWins, PreferExternalRun, PreferInternalDirect}` computed from mode keyword/word/scanner properties (`PreferInternalDirect` for keyword-free modes).
- **Compile-Time Equivalence Proof (`verify_fast_path_equivalence`):** Before `lexgen::build` finishes, probes representative byte classes, reachable start paths, and post-separator sequences across every mode, verifying that `next_token_unified_direct` matches `next_token_with_word_boundary` bit-for-bit (including `word_boundary`).

## Runtime Lexing & Arbitration (`lexer/mod.rs`, `parse/input/receiver.rs`)

### Normal Fast Path (`lexer::next_token_with_control`)
- Executes directly over per-mode DFA rows (`Dense` when freshly compiled, `PackedDfa` with direct-mapped atomic `Cells` cache when loaded from `.tlang`) with **zero** extra heap allocations or `UnifiedDfa` overhead.
- `walk` tracks `(best, token_start)` across `separators` skip transitions, applying `rank(precedence, from_string, order)` on equal-length ties and two-stage keyword lookup (`keywords` / `keywords_after_separator`) when `tables.word` matches.

### Recovery Lexing & External Arbitration (`parse/input/receiver.rs`)
- **Masked Recovery (`next_token_unified_recovery_detailed`, `walk_after_separators`):** Consulted on recovery fallback (`error_recovery_fallback`, `layout_displaced_dfa`). When fast per-mode `error_mode` DFA rows exist, validates any `is_external_arb_symbol` match against `direct_valid(symbol)` (`O(1)` admissibility check); otherwise walks `UnifiedDfa` with `direct_mask` (`unified_direct_mask`), `recovery_mode_masks` (`unified_recovery_mask`), `walk_unified_mask` (`FLAG_START_CTX`), and `walk_after_separators` (`FLAG_AFTER_SEP_CTX`), filtering `FLAG_EXTERNAL_ARB` accepts against `direct_mask` so isolated quote/delimiter tokens from unrelated modes cannot leak into `ERROR` spans.
- **External vs. Internal Arbitration (`arbitrate_external_recovery`, `parse/input/symbolic.rs`):** Combines `UnifiedDfa::external_arb` (`unified_external_arb`, selecting `PreferExternalRun`, `LongestWins`, or `PreferInternalDirect`), per-mode widened provenance (`entry_is_widened_portable` -> `lexer::unified_direct_is_widened_portable`), and transactional `scan::recovery_run_may_replace` so widened portable literals yield to stopped external recovery runs while native and closer-certified internal tokens remain preserved. When unconstrained (`control.is_none()`), `arbitrate_external_recovery` skips the widening probe whenever `can_cover` is false or `PreferInternalDirect` is active; otherwise, call-local `DirectLexMemo` (`parse/input/receiver.rs`, bounded to `4,096` entries and `65,536` steps) caches `(mode, pos, token)` widening results and replays exact `DirectLexRecorder` `Control` charges/checkpoints (up to `256` steps) on hits. EOF-substituted covering recovery runs (`scan::recovery_run_symbol`, `scanner.substituted_eof`, and `parse/input/symbolic.rs`) are admitted only when the receiving state rejects the substituted symbol (`table.actions(state, run.token.symbol).is_empty()`).
- **Misplaced Layout Recovery (`misplaced_layout_recovery`):** Unconditionally consults `self.language.table.allows_misplaced_layout_fallback(state)` (precomputed from action/scanner reachability at compile time for `v11` artifacts and derived at `langfile` decode time for `v6..=v10` artifacts). It never reads `supertypes` or `subtypes` in `parse/` (`subtype_in_parse == 0` is enforced by `check_invariants.py`).
