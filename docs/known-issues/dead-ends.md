# Dead ends and lessons learned

During Waves 1-7 and Sprints 1-2, we tried dozens of targeted heuristics and architectural shortcuts against the 6,115-row replay suite. Most of those experiments failed fast: they either broke pinned synthetic engine tests, traded one fixed non-holdout row for double-digit regressions elsewhere, regressed aggregate blind holdout, or scored `+0 / -0` across the entire corpus.

Reading this log before editing `parse/recovery/`, `lexgen/`, or `lr/` avoids burning build cycles on hypotheses that are already falsified.

## Recovery search, DAG dominance, and EOF arbitration

Every rule inside [`crates/tensor-engine/src/parse/recovery/`](../../crates/tensor-engine/src/parse/recovery/mod.rs) interacts globally across languages because error-mode unwinds and missing-token probes share cost rankings:

- Unconditional EOF ancestor sweeps in `error_step.rs:finish_error_at_eof` caused `-658` non-holdout regressions and broke stack preservation across pre-EOF commits. Never unconditionally unwind ancestors at EOF.
- Exempting resumed `ErrorMode` peers from zero-spread dominance in `dag/dominance.rs` caused `-170` NH and `-18` blind holdout regressions (`579 / 663`). Keep equal-cursor dominance intact unless strict cost and dynamic agreement holds.
- Blocking sibling regrowth in `protects_committed_siblings` broke 23 pinned `engine` integration tests and dropped `+1 / -107` NH (`-6` HO) by forcing over-aggressive coalescing across `ERROR`.
- Stopping paired-group folding inside [`crates/tensor-engine/src/parse/recovery/nominate/potential.rs`](../../crates/tensor-engine/src/parse/recovery/nominate/potential.rs) (`Cut B`, tested alongside `Cut A` and isolated) regressed `+0 / -49` NH (mostly `python` and `moonbit` rows) and `-3` HO (`594 / 663`), even though paired folding hides the inner target on `perl 662/666`. Any fix here must gate tightly on the outer caller rather than keeping folded groups broadly.
- Changing [`potential.rs`](../../crates/tensor-engine/src/parse/recovery/nominate/potential.rs) unwind ordering unconditionally from `reduced.pop()` to forward `iter.next()` gained `+1` (`776`) at the cost of `-2` live NH (`801, 4594`, both on the same pattern where forward reduction picks dead-end state `1830` instead of continuing state `1829`).
- Dropping leading zero-width external skips in [`publish.rs`](../../crates/tensor-engine/src/parse/recovery/publish.rs) broke `leading_extras_keep_empty_root_returns_and_exclude_accepting_roots_from_errors` and regressed `-27` NH.
- Allowing `returns_into_foreign_closer` regressed `-10` NH and `-2` HO.
- Global birth-order swaps and equal-cost replacement overrides in [`frontier/twin.rs`](../../crates/tensor-engine/src/parse/recovery/frontier/twin.rs) (`Fix 2A/2B`) gained `moonbit 768` (`+1`) while losing `-4` aggregate blind holdout (`593 / 663`). Same for Wave 5's `twin.rs` earlier-leaf equal-cost slide, which broke pinned `engine` `>>>>` tests.
- Relaxing EOF word-slot and shift-free hidden-unit gates (`eof/slot_viability.rs` and `eof/terminator_gates.rs`) repeatedly broke `eof_insertion_uses_the_observed_boundary_of_its_caller` ([`line_end.rs:600`](../../crates/tensor-engine/tests/parse/line_end.rs#L600)) on `"fn f() { let x : "`.
- Deferring `discards_stalled_eof_insertion` whenever live siblings remain (`eof/arbitration.rs`) broke `eof_handle_completion_selects_applicable_reductions_and_preserves_first_slice_ties` ([`eof_cohort.rs:768`](../../crates/tensor-engine/tests/parse/eof_cohort.rs#L768)). Meanwhile, rejecting word slots via `public_end_rival` in `slot_viability.rs` passed all tests cleanly yet scored `+0 / -0` on replay because `julia 628` also requires a second `end` nomination step in `session/paused.rs`.
- Pushing popped finished siblings back onto the LR stack (`publish/attach.rs`) broke 15 `engine` integration tests by bypassing LR state transitions.
- Calling `complete_public_error_reductions` or `captured_error_leaf` in `session/paused.rs` either broke pinned `caller_order` tests in `tests/parse/` or produced `+0 / -0`.
- Allowing `keeps_repeated_token` in `session/error_step.rs` broke 4 adjacent-operator tests (`=~=~`, `..`, `>>>>`).
- Batch A's un-pruned `session/returns.rs` and `nominate/repair.rs` combinations caused `-15` Python layout regressions and `-2` blind holdout losses when combined.
- Wave 7B single-row reverts: `raw_discard_head` (`return_ops.rs`), `version += 1` (`eof/primitives.rs`), zero-skip peer acceptance in [`observation.rs`](../../crates/tensor-engine/src/parse/recovery/session/observation.rs) (gained `elixir 113` but lost `-1` HO before parked direct-shift rival observation solved `113` cleanly), `better_exists` (`go 95`, lost `[222, 5183]`), and Strike 3 v1 in [`dag/merge.rs`](../../crates/tensor-engine/src/parse/recovery/dag/merge.rs) (gained `1125` but regressed `[324, 4980]` before adding the strict dynamic-cost agreement requirement).
- Letting a single-child wrapping reduction of the last leaf through the end-of-input filter in [`eof/completion.rs`](../../crates/tensor-engine/src/parse/recovery/eof/completion.rs) fixed `project a` (`ERROR(project, name(identifier))`) but flipped 20 matching tree-differential rows from backtrack to stop, because `keeps_eof_completion` (`eof/arbitration.rs`) reads the top of the stack. The fix publishes the reduced form after the decision instead (`eof/cost.rs` `eof_unit_display`). Retry only if the stop-or-backtrack decision stops reading the displayed head.
- Setting a higher `MAX_VERSIONS` cap for `dart 293`: [`version_law.rs`](../../crates/tensor-engine/src/parse/deferred/version_law.rs) already caps at `6`, while the oracle on `293` peaks at `5`.
- Admitting the EOF unit reduction before arbitration fixed `project a` but changed 20 matching backtracks to halts (UNREPRODUCIBLE: PR #46 differential manifest and harness not bundled). `keeps_eof_completion` reads the stack top. Retry only if that decision uses the raw top independently of the past selected for publication.

## Lexgen, receiver, and scanner dead ends

Most lexical recovery regressions come from loosening mode separation or misreading table metadata flags:

- Bypassing external-mask containment in [`crates/tensor-engine/src/lexgen/donors.rs`](../../crates/tensor-engine/src/lexgen/donors.rs) (Sprint 2 conflict-graph lending prototype) passed a new synthetic `conflict_graph` unit test, then broke three pinned integration tests in [`tests/engine.rs`](../../crates/tensor-engine/tests/engine.rs): `lexical_cohorts_preserve_literal_keyword_boundaries`, `literal_nul_at_physical_eof_depends_on_the_lexical_context`, and `a_closing_literal_can_be_observed_across_scanner_masks` ([`lexer/receiver.rs:1168`](../../crates/tensor-engine/tests/lexer/receiver.rs#L1168)). External-scanner visibility and restricted lexical modes are genuinely coupled on edge boundaries.
- Broadly setting `FLAG_EXTERNAL_ARB` across prefix tokens broke 16 `tests/lexer` tests.
- Promoting `closer_before_recovery_run` in `parse/input/receiver.rs` (`Slice A`) gained `kotlin` `+2 / -0` (`586, 598`) while breaking [`a_closing_literal_can_be_observed_across_scanner_masks`](../../crates/tensor-engine/tests/lexer/receiver.rs#L1168). That cluster was solved cleanly later via unique separator closer lending and widened-portable arbitration.
- Marking `eof_external` unconditionally in `scan/mod.rs::is_recovery_run` gained `kotlin 589` while regressing `kotlin 588, 600` (later fixed safely by scoping strictly to rejected lookahead).
- Blanket rejection of midstream `Quoted::Close` in `nominate/missing.rs` gained `python_v0_20_4 820` while regressing `738, 809` (later fixed safely via same-line punctuation scoping).
- Removing only the `is_punctuation_stack_literal` check in [`crates/tensor-engine/src/parse/input/symbolic.rs`](../../crates/tensor-engine/src/parse/input/symbolic.rs) (`Cut A`, targeting `r 858/860`) compiled cleanly and produced `+0 / -0` on the 6,115-row replay because upstream token gating prevented execution from reaching that branch.
- Zero-gain isolated `lexgen` patches (`W6-2` subpattern tie `778`, `W6-2` literal-shadow boundary `896, 901`, `W4-1` in `input.rs`) were pruned after full `.tlang` regeneration and replay scored `+0 / -0`. Note that the `W4-1` input patch also broke `a_recovery_word_can_fill_the_previous_operand_slot` (`"((i ; 2))"`).

Watch out for a subtle trap in `RecoveryFacts`: [`crates/tensor-engine/src/language.rs`](../../crates/tensor-engine/src/language.rs) sets the quote-byte bit (`is_quote_terminal == true`) on symmetric delimiters and punctuation such as Python slice `:`. Filtering on `!is_quote_terminal` alone silently drops colon handling; check `sym != symbol` alongside `scanner.quote_bytes()` instead.

## LR compiler and deferred decision dead ends

- Do NOT implement a keyword/word completion state fence in [`crates/tensor-engine/src/lr/minimize.rs`](../../crates/tensor-engine/src/lr/minimize.rs) (`Rank 2` hypothesis from Wave 4 diagnostics). A black-box probe against the reference generator proved it merges `'end'`-reduce and `id`-reduce states when `word` is declared (`14` vs `20` states; `11` vs `14` reduce-only), so splitting them moves the LR table away from the reference automaton.
- Do NOT expect pre-recovery deferred conflicts (`parse/deferred/`) to fix `1069`, `1125`, or `1255`: oracle traces stay at `version_count: 1`, with the first divergence already inside committed shift table entries.
- Taking ownership via `std::mem::take(&mut self.projected)` in [`crates/tensor-engine/src/lr/construct.rs`](../../crates/tensor-engine/src/lr/construct.rs) looked free on inspection, but regressed `finite_checkpoint` by `+0.65s` wall time and `+247 MB` allocation and was reverted before commit.
- PR #23 dropped passing action cells from the recognizer to the next parser step. The review reported only 0.2% to 0.8% fewer instructions for about 140 lines of code (UNREPRODUCIBLE: the experimental patch, counter command, input list and host are missing). Retry only if a profile shows that rereading those cells costs more than 1% of clean-parse instructions.

## Workflow lessons

Two process mistakes accounted for most of the wasted time before the Alpha checkpoint:

1. Subagent patches written without running remote Cargo tests and the full 6,115-row replay produced blind edits that either did nothing (`+0 / -0`) or hid `-15` to `-49` cross-language regressions until bisecting them back out.
2. Fishing for one failing non-holdout row at a time with narrow local predicates drove diminishing returns (`+13` to `+1` per wave) without moving the `597 / 663` blind holdout aggregate. Future recovery work needs mechanism-level simplifications tested immediately against both pinned unit tests and the full 6,115-row replay.
