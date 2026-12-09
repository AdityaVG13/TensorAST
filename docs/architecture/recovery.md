# Bounded Symbolic Recovery & `END`-Borrow Isolation (`parse/recovery/`)

Error recovery activates only when the deterministic fast path encounters a syntax mismatch (`ParseDriver::on_error`) or unrecoverable EOF. It explores compact **tree-free symbolic summaries** over an append-only arena (`Arena`), commits the winning repair sequence once into `Builder` (`publish.rs`), and resumes the single-stack driver.

## Acyclic Module Hierarchy

`crates/tensor-engine/src/parse/recovery/` enforces a strict, cycle-free internal dependency order:

```
facts -> machine -> frontier -> dag -> eof -> nominate -> session -> publish
                                                                       ▲
                                             sole importer of Builder ─┘
```

Cross-cutting support modules:
- `trace.rs`: Zero-overhead call-scoped `RecoveryTrace` (`LawId`, `RecoveryEvent`), activated only by `parse_with_recovery_trace`; never writes to stdout/stderr.
- `shadow.rs` (`#[cfg(feature = "shadow_audit")]`): Differential comparison harness (`ShadowMode::{EndCell, MaskedDfa, RecoveryDag}`, `parse_with_shadow`, `ShadowReport`, `ShadowMismatch`) wired solely from `recovery/mod.rs` and developer tools, with zero `std::env::var` reads.

## Symbolic Machine & Arena (`machine/`, `facts.rs`)

- **`RecoveryIndex` (`facts.rs`):** Lazily derived once per `Language` inside `Derived` (`OnceLock`): caches per-state `potential_reductions`, `missing` candidate terminals, `has_shift`, `hidden_unit`, `SlotRole` (literal/closer/quote/separator/terminator/visible/aliased/external), `by_lhs`, `end_states`, and `lhs_can_end`.
- **`Arena<'a, Step>` (`machine/arena.rs`):** Append-only, `Copy`-handle arena storing `StackNode` (`StackId`, `StackValue`, `depth_non_extra`, `height`, `prefix_err_cost`), `JournalNode<Step>` (`JournalId`), and `IslandNode` (`IslandId`). All growth charges `Work` fuel deterministically.
- **`Head` & `HeadPhase` (`machine/core.rs`):** Each recovery branch carries `(cursor: ProbeCursor, journal: Option<JournalId>, stack: StackId, phase: HeadPhase, look: Option<Observation>, dynamic: i32, frame: Option<usize>)`. `HeadPhase` tracks `Normal`, `PausedAtError`, `ErrorMode(IslandId)`, `InExtraFrame { frame_base, saved_island }`, `Finished { eof_halt }`, and `Halted`. `Step::Reduce` records `before: StackId` so `return_ops.rs::return_with_island_unchecked` (`raw_discard_head`, `seals_discarded_operand`) can unwind unaccepted trailing provisional reductions above a sealed completed operand before publishing or popping raw error shapes.

## Invention 1: `PublicState` + `MaterializedEndCell` (`end_cells.rs`, `eof/gates.rs`)

### Defect Retired
Legacy `caller_end_reduction` linearly scanned `machine.end_states()` matching `(PublicState, valid_externals)` to borrow an `END` reduction when an execution state had no direct `END` cell. A state with an unshifted mandatory delimiter or an unclosed self-nested call frame could borrow a donor's `END` reduction, especially when active external scanner tokens bypassed `self_nested_shiftless_caller`, and prematurely close an outer construct across an inner `ERROR`.

### Compile-Time & Runtime Design
1. **LR Provenance (`lr/mod.rs::RawEndProvenance`):** Captured during LR construction/minimization before `LookItem` sets are dropped (`has_native_end_reduce`, `has_unshifted_mandatory_delim`, `enclosing_nonterminals`).
2. **Pre-Minimization Classification (`compile/assemble/end_cells.rs`):** Runs before `minimize::minimize` and feeds `state_policy: Vec<u16>` into `minimize::Row::end_policy` so states with distinct `EndBorrowClass` never merge:
   - `EndBorrowClass::Direct` (`0xFFFF`): state has direct `END` action(s).
   - `EndBorrowClass::Forbidden` (`0xFFFE`): state has unshifted mandatory delimiters, lacks local reduction membership, fails predecessor reachability, or has exclusively self-nested callers.
   - `EndBorrowClass::MaterializedCell(u16)`: points to a deduplicated `MaterializedEndCell { prod_id: u32, arity: u16, lhs: SymbolId, flags: u8, _pad: u8 }` (`FLAG_FORBID_SELF_NESTED`, `FLAG_REQUIRES_GOTO_MATCH`).
3. **Bounded Runtime Resolution (`eof/gates.rs::resolve_materialized_end_cell`):**
   - For `v11` tables (`table.has_v11_end_policy()`), looks up `table.end_borrow_class(state)` and `table.end_cell(cell_id)` in $O(1)$.
   - Walks backward from `head.stack` across `cell.arity` **non-extra** (`flags & FLAG_EXTRA == 0`) stack entries, charging `Work` per node and **refusing immediately** if the walk hits `Machine::floor(head)` (`InExtraFrame` boundary) before counting `cell.arity` non-extra children.
   - Verifies `table.goto(caller_node.state, cell.lhs).is_some()` when `FLAG_REQUIRES_GOTO_MATCH` is set.
   - If `FLAG_FORBID_SELF_NESTED` is set, checks `has_self_nested_call_enclosure` / `has_self_nested_caller_chain` unconditionally, **regardless of whether external scanner tokens are valid**, preventing inner unclosed self-nested calls from borrowing an outer `END` closure.
   - Pre-`v11` artifacts (`v6..=v10`) fall back cleanly to `caller_end_reduction`.

## Invention 2: Identity-Merged Bounded Recovery Version DAG (`parse/recovery/dag/`)

`parse/recovery/dag/` (`budget.rs`, `dominance.rs`, `merge.rs`, `mod.rs`) replaces the flat `Frontier` + single-slot `alt: Option<Box<Frontier>>` + `MAX_PASTS = 16` + `1800` cost-cliff approximation while leaving `parse/deferred/version_law::MAX_VERSIONS = 6` untouched.

### Internal DAG Layers
- **`dag/budget.rs` (Layer 0):** Beam & packing constants (`MAX_PACKED_EDGES = 4`, `MAX_ACTIVE_CLASSES = 16`, `MIN_PURE_STRUCTURAL_SLOTS = 4`, `LOOKAHEAD_CONFIRM = 2`, `MAX_PRUNE_SPREAD = 4000`, `STACK_VERIFY_DEPTH = 16`, `DAG_MAX_PASTS = 64`), `EvictionRank`, and `Work` fuel charging.
- **`dag/dominance.rs` (Layer 1):** `SavedErrorListId`, `JoinedSeedMask`, `RepairEdge` (`Copy` edge retaining `head`, `cost`, `dynamic`, `line_penalty`, `visible_weight`, `error_bytes`, `missing_count`, `skipped_count`, `confirmed_clean_shifts`, `stack_depth_non_extra`, `owner`, `flags`, `origin`, `halted_raw`, `public_leaf`, `contextual_end`), exact 7-metric Pareto dominance (`edge_pareto_le`), `eof_short_tail_key`, `shallow_return_layout_blocked`, and two-regime `cross_class_dominates`.
- **`dag/merge.rs` (Layer 2):** `RecoveryBucketKey`, `SavedErrorArena`, `EquivalenceClass`, and `RecoveryDag`.
- **`dag/mod.rs` (Layer 3):** Adapter connecting `session/` & `frontier/` (`condense`, `better_exists`) to `RecoveryDag`.

### Key Algorithmic Guarantees
1. **Collision-Free `RecoveryBucketKey`:** Keys equivalence buckets on `(pos, state, snapshot: usize, phase_tag, frame_base, owner_or_zero, non_extra_depth, enclosure_public)` using the **exact interned `ProbeCursor.snapshot` ID** (never a truncated hash), isolating differing external-scanner/layout states. Two edges share an `EquivalenceClass` only after `verify_stack_suffix_compatible` confirms bounded non-extra stack `(state, public)` identity up to `STACK_VERIFY_DEPTH.min(SUMMARY_DEPTH)` (alongside `saved_errors_head` and compatibility gates); incompatible derivations remain isolated in separate `EquivalenceClass` entries in `RecoveryDag::classes`. At normal-phase same-owner buckets where one edge is strictly better on both `effective_cost()` and `dynamic` without increasing `missing_count`, `RecoveryDag::insert_edge_outcome` also eliminates strictly dominated full-stack twins using `verify_full_stack_compatible` and `strict_cost_dynamic_winner`.
2. **Packed Multi-Handle Classes (`MAX_PACKED_EDGES = 4`):** Retains up to 4 Pareto-undominated distinct semantic handles per bucket (instead of 1 `alt` twin) while preserving at least one pure structural (`missing_count == 0`) handle on overflow eviction (`select_packed_evict_slot`).
3. **Two-Regime Pareto Dominance & EOF Short-Tail Rule:**
   - Within a bucket, `strictly_dominates(A, B)` requires all 7 metrics (`cost <=`, `dynamic >=`, `line_penalty <=`, `visible_weight <=`, `missing_count <=`, `skipped_count <=`, `error_bytes <=`) to be at least as good and strictly better on at least one.
   - Across classes (`cross_class_dominates`), when `remaining_non_extra_tokens >= 2`, a `missing_count > 0` branch cannot prune a `missing_count == 0` non-error structural branch unless it has confirmed `confirmed_clean_shifts >= LOOKAHEAD_CONFIRM` (2) and clears `MAX_PRUNE_SPREAD = 4000` (retiring the legacy `1800` cliff).
   - Near EOF (`remaining_non_extra_tokens < 2`), impossible future shifts are not required; branches compete by `eof_short_tail_key = (cost + missing_count * MISSING, line_penalty, visible_weight, Reverse(dynamic))`.
4. **Shallow-Return Layout Protection & Beam Eviction:** `shallow_return_layout_blocked` prevents an immediate `depth == 1` error-bearing return from pruning a `missing_count == 0` `ErrorMode` skip branch at a different scanner `snapshot`. `evict_to_bound` retains up to `MAX_ACTIVE_CLASSES = 16` buckets while reserving `MIN_PURE_STRUCTURAL_SLOTS = 4` slots for pure structural classes.

## Session, EOF Arbitration, and Publication (`eof/`, `nominate/`, `session/`, `publish.rs`)

- **`eof/`:** Evaluates `ExhaustedOutcome` (`resolve_exhausted_layout`), `EofMissingOutcome` (`slot_viability.rs`), `eof_return_with_closer`, `eof_terminator_completion`, and tie-breaking (`arbitration.rs`).
- **`nominate/` (`potential.rs`, `missing.rs`, `repair.rs`, `cohort.rs`):**
  - **Potential-reduction units (`potential.rs`):** Expands potential-reduction pasts and aligns multi-owner cohorts (`cohort.rs`). When two shiftless incomplete 1-child equal-precedence reductions of the same handle compete at a non-EOF non-closing round, `PotentialExpandCtx::prefer_first_unit` sets `PotentialAdvanceFlags::prefer_first` to retain the broad first alternative in the replacement slot instead of a visible named `plain_step(0)` wrapper supported solely as a single reduction on one anonymous non-`END` terminal without deferred participation.
  - **Midstream quote-closer admission (`missing.rs`):** `is_midstream_quote_closer` and `midstream_quote_closer_allowed` scope midstream scanner-changing quote-closer nominations to a same-line unnamed visible non-word non-layout punctuation token (`sym != symbol`) whose source bytes contain no ASCII alphanumeric/`_` or `scanner.quote_bytes()`.
  - **Sealed paired-enclosure protection (`nominate/repair.rs` -> `session/returns.rs`):** `seals_group_before_punctuation` returns `Result<Option<StackId>, Refusal>` identifying the paired opener when missing-closer nomination completes a visible paired enclosure immediately before an observed non-quote ASCII punctuation terminal shifted by the resulting state, so `ReturnPassCtx::sealed_pair` and `should_skip_return_target` suppress both deeper `depth > 0` returns through ancestors strictly containing the sealed enclosure and unreduced sibling returns through ancestors strictly containing the paired opener.
- **`session/` (`driver.rs`, `advance.rs`, `error_step.rs`, `observation.rs`, `paused.rs`, `returns.rs`, `seeds.rs`, `plans.rs`):** Lockstep frontier scheduler caching proven multi-owner plans in `PreparedPlan`.
  - **Zero-cost layout boundary skip (`error_step.rs`):** `apply_error_skip_mode` charges zero tree cost (`0` instead of `TREE`) for skipping a zero-width invisible layout boundary because `tree_delta` adds `TREE` only for non-`ERROR` visible tokens, while span and line penalties still apply.
  - **Parked direct-shift rival observation (`observation.rs`):** `parked_shift_after_units` / `has_rival_parked_shift` treats a direct `Action::Shift { extra: false, .. }` conflict arm as a parked shift rival alongside transparent unary reductions when `current_state != shifted_caller` and `next_state == shifted_caller`.
  - **Return selection & reopen (`returns.rs`):**
    - `opens_layout_frame_at_boundary` exempts non-closing `same_line_pop` when the target caller directly shifts (`Action::Shift { extra: false }`) a `layout_frame_boundary` token at a boundary cursor.
    - `admit_physical_separator_reopen` (`physical_separator_reopen_caller`, `provisional_separator_receiver`) reopens the caller below a zero-width hidden non-layout external separator after one skipped closer when the lookahead is a visible anonymous physical terminal completing a sibling production via `same_node`.
    - `admit_literal_reopen` (`literal_reopen_caller`) reobserves a closing literal delimiter after one adjacent skipped word and offers the raw opener caller before competing `depth >= 1` fresh-opener returns while guarding insertion with `target.depth >= 1` so depth-0 returns are never preempted.
    - `try_arbitrate_alt_past` permits `coalesces_in_session` across distinct single-owner sibling pasts whose `ERROR` caller carries non-zero `err_cost`.
- **`publish.rs`:** Sole module touching `Builder`, `Entry`, and `frames::StackOps`. Replays the winning `JournalId` steps (`replay`), coalesces skipped leaves into `ERROR` islands (`attach.rs`), or applies bounded abort reductions (`recover_on_abort`).
