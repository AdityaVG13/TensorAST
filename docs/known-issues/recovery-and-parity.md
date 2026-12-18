# Recovery and parity gaps

The [replay ledger](../BENCHMARKS.md) records `45` malformed-input differences on live non-holdout cases, apart from the duplicate pin and quarantined cases. Its differential manifest is external. Every item below is an engine mechanism shared by all grammars; the case numbers are replay rows that reproduce it, not the scope of the fix. A fix lands only when the whole-roster replay moves toward the reference.

## Open work by mechanism

### Lex-mode borrowing and literal isolation

- [ ] Keep closer and quote tokens separate when a mode borrows tokens across scanner masks. Check the [donor rules](../../crates/tensor-engine/src/lexgen/donors.rs) against the [receiving mode](../../crates/tensor-engine/src/lexgen/receiver.rs). Cases `579, 584, 594, 599, 602`.
- [ ] Stop [pattern loans](../../crates/tensor-engine/src/lexgen/pattern_loans.rs) from letting a literal shadow a pattern or split a delimiter token. Cases `760, 778, 896, 901`.
- [ ] Keep token declarations distinct when the same spelling is valid in different contexts (open PR #21). Admit separator-led tokens in error mode when they do not conflict (open PR #34).

### Return selection, enclosure folding, and DAG merging

- [ ] Order [recovery returns](../../crates/tensor-engine/src/parse/recovery/session/returns.rs) by cost without losing distinct callers at the same byte (open PR #23). Keep a local error from swallowing the enclosing expression (open PR #24).
- [ ] Preserve inner return targets when folding paired delimiters. Cases `662, 663, 666, 669`.
- [ ] Rank returns at layout tokens, block boundaries and end of file as the reference does. Cases `804, 805, 814, 816, 821, 6132`.
- [ ] Prefer a reduction over an error before separators and closers where the reference does. Cases `1032, 1035`.
- [ ] Resolve competing returns and missing-token insertions at midstream errors. Cases `95, 120, 148, 149, 278, 295, 636, 698, 701, 756, 759, 761, 768, 780, 1117, 1120`.
- [ ] Keep completed rows intact when a later item fails (open PR #25). Check repairs on unseen grammars and edited inputs (open PR #26).

### EOF missing nomination and arbitration

- [ ] Nominate every missing closer at end of file, not only the innermost one. Check [slot viability](../../crates/tensor-engine/src/parse/recovery/eof/slot_viability.rs) and [candidate selection](../../crates/tensor-engine/src/parse/recovery/session/paused.rs) together. Case `628`.
- [ ] Price [EOF choices](../../crates/tensor-engine/src/parse/recovery/eof/arbitration.rs) between missing tokens and a root or block error as the reference does, including a shift just before EOF. Cases `293, 758, 767`.
- [ ] Preserve the reduced final leaf in an EOF error (open PR #46). Count missing tokens inside unfinished extras and avoid duplicate stop candidates (open PR #48).

### Error-mode unknown-byte coalescing

- [ ] Stop [unknown byte runs](../../crates/tensor-engine/src/parse/input/symbolic.rs) next to punctuation where the reference does. Cases `858, 860`.
- [ ] Classify extras using the error state, not the state before the error (open PR #32). Preserve children of hidden extras (open PR #47).

### Committed shift LR table splits

- [ ] Resolve [shift decisions](../../crates/tensor-engine/src/lr/conflicts.rs) that diverge from the reference before recovery starts. Cases `1069, 1255`.

### Manifest pins, quarantined fixtures, and ignored tests

- [ ] Correct or deduplicate case `3804`. It pins a different result for the same bytes as case `95`.
- [ ] Resolve the quarantined cases `184, 191, 202`. They need the declarative scanner to keep nested template frames in order (open PR #49).
- [ ] Resolve the [ignored EOF observation check](../../crates/tensor-engine/tests/support/lexer_cases/token_forms.rs) without exposing blind fixtures.

### Blind holdout aggregate

- [ ] Close the `66` aggregate differences (`597 / 663` matches) through general compiler, lexer and recovery fixes. Use only synthetic and non-holdout cases for diagnosis.
