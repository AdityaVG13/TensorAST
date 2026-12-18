# Recovery and parity gaps

The [replay ledger](../BENCHMARKS.md) records `45` malformed-input differences on live non-holdout cases, apart from the duplicate pin and quarantined cases. Its differential manifest is external. Every item below is an engine mechanism shared by all grammars; the case numbers are replay rows that reproduce it, not the scope of the fix. A fix lands only when the whole-roster replay moves toward the reference.

## Open work by mechanism

The [latest replay](../architecture/recovery-plan.md#shared-repair-replay) matches **5,447 of 5,452** visible trees, or **5,447 of 5,449** excluding the three HCL quarantines. Of the 41 cases remaining after the pilot, 40 match. These replay counts are `UNREPRODUCIBLE` from this tree: the oracle manifest is not bundled ([reproducibility commands](../BENCHMARKS.md#6-reproducibility-commands), item 4). Every item below is an engine mechanism shared by all grammars.

### Lex-mode borrowing and literal isolation

- [ ] Admit separator-led tokens in error mode when they do not conflict (open PR #34).

### Perl 663: one opener read three times

**Confirmed bug in the Perl extension used for comparison, not a missing TensorAST rule.** The original file has an extra quote on line 13. Both parsers flag it. Both finish the one `USAGE` string on line 23. The reference then starts a second string that never closes, losing both function definitions. TensorAST keeps both functions and reads `exit $code;` as code. Removing the extra quote gives rows `672` and `5074`, where the complete trees agree.

In `tree-sitter-perl` 1.1.2 (crates.io), `src/scanner.c:654` adds a pending name on every successful read. The scanner saves zero bytes and restores nothing (lines 1171-1215). With Tree-sitter 0.27.1, three competing readings of the same marker at byte 385 put `USAGE` on the same list three times. Closing the string removes one entry, leaving two. At byte 446 the scanner starts, but never finishes, a second string.

**Controlled replay.** With the same parser, saving the list alone changed none of the 79 visible Perl trees. Restoring just the list of pending names for each alternative still read the marker three times, but left no entries after the close. Only row `663` changed, and its full output now matched TensorAST byte for byte. A broader experiment restoring all the multiline-string lists and flags also changed how row `669` handled an extra semicolon. This was a diagnostic experiment, not a replacement reference.

**Independent check.** The original is invalid, so use this valid Perl example to check whether the last line is code:

```perl
;print STDOUT <<A;
first
A
exit 7;
```

Perl 5.34.1 and 5.44.0 both print `first` and exit with status 7 under `-Mstrict -Mwarnings`. TensorAST retains the exit call. The pinned parser loses it unless the leading semicolon is removed. [Two real openers with the same name](../../crates/tensor-engine/tests/scan_heredoc.rs) still need two bodies.

- [ ] Recheck `663` when updating the Perl reference. Keep the original expectation and count the difference. Do not let one attempted reading change another or merge identical names.

### Return selection, enclosure folding, and DAG merging

- [ ] Simplify [`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../../crates/tensor-engine/src/parse/recovery/session/returns.rs) toward cost-monotone convergence ordering instead of stacked order-dependent filters.
- [ ] Investigate the [clean-input slowdown](../architecture/recovery-plan.md#shared-repair-replay) without dropping checks for cancellation, scanner state or complete tree output.

### EOF missing nomination and arbitration

- [ ] Preserve the reduced final leaf in an EOF error (open PR #46). Count missing tokens inside unfinished extras and avoid duplicate stop candidates (open PR #48).

### Error-mode unknown-byte coalescing

- [ ] Classify extras using the error state, not the state before the error (open PR #32). Preserve children of hidden extras (open PR #47).

### Resolved in the shared repair stack

- `perl 662, 666`: The live caller rejected a lookahead admitted by a shared reduction row. The [driver](../architecture/runtime.md) now preserves that observation and checks the inner caller before committing. Row `666` additionally needed [sibling return arbitration](../architecture/recovery.md) across a previously published error. The 6,115-row replay gained both cases with no non-holdout losses (`5,405 / 5,449` live, blind aggregate unchanged at `597 / 663`).
- `typescript 1120` and `python_v0_20_4 6132`: [return admission](../architecture/recovery.md#return-admission) now honors a proven, completed recursive sibling after crossing a closer or layout boundary (`5,407 / 5,449` live, `597 / 663` blind).
- `ocaml_type 1032, 1035`: [boundary preparation](../architecture/recovery.md#what-a-rejected-token-can-change) now proves the completed value through every matching reduction before comparing a restart with skipping the suffix.
- `r 860`: [error scanning and closure](../architecture/recovery.md#what-a-rejected-token-can-change) now keep unknown bytes together, reject a missing delimiter that only appears to help by reinterpreting them, and finish nested operations that reach the same state on a shorter stack.
- Remaining 37 visible cases from the [post-pilot comparison](../architecture/recovery-plan.md#shared-repair-replay) (including `kotlin` borrowing, `ocaml`/`moonbit` pattern loans, `julia 628`, EOF arbitration, `tsx`/`typescript_v0_20_3` shift splits, and midstream returns): resolved via the [lexical context](../architecture/lexer.md#when-two-words-start-alike) and [competing repairs](../architecture/recovery.md#what-counts-as-progress) rules.

### Manifest pins, quarantined fixtures, and ignored tests

- **Go 95 and 3804:** Replayed all 4,574 distinct visible (grammar version, source bytes) pairs against the original reference. Of 871 repeated pairs, only these two rows disagree about the expected tree. Both copies are 744 bytes and match the current Go reference for row 95. [One regression case](../../corpora/engine-recovery-v1/real-pins.json) now covers both. Correcting only the expected digest for 3804 in a separate manifest gives `5,448 / 5,452`. The historical manifest, its before/after fields and its score are unchanged.
- **HCL 184, 191 and 202:** Kept in the denominator and in quarantine. The engine now marks just the extra brace in each file (see [One extra brace](#one-extra-brace) below).

- [ ] Keep held-out probes out of routine tests. Cover end-of-input behavior with synthetic examples instead.

### One extra brace

Each file differs from a checked-in clean source by one inserted `}`. In recovery the HCL 1.1.0 extension can accept a multiline-string name without reading any characters (`src/scanner.c:312-323`). It then reads punctuation as text. The old TensorAST result disagreed with that tree but also lost correct structure. Neither tree was a good target for a literal copy.

| Row | Old TensorAST error spans (bytes) | New error span | Clean nodes preserved |
|---|---|---|---:|
| 184 | 0..307 | 194..195 | 141/141 |
| 191 | 7..18, 11..16, 188..189 | 17..18 | 85/85 |
| 202 | 143..151, 153..249 | 151..152 | 114/114 |

Removing the error and its one child and undoing the byte offset preserves the clean sequence of node kinds, nesting depths, fields, flags other than inherited errors, and spans. A separate build of the reference refusing empty names produced exactly these three new trees. It also changed seven previously matching HCL results, so it is **not** a replacement for the reference. [The engine rule](../architecture/recovery.md#what-a-rejected-token-can-change) checks what the grammar can read next instead. The [four single-insertion checks](../../corpora/engine-recovery-v1/README.md#single-insertions) are independent of the historical score.

### Blind holdout aggregate

- [ ] Move aggregate blind holdout above `597 / 663` (`90.05%`) exclusively via general compiler, lexer, or recovery improvements verified on non-holdout grammars and synthetic tests. The 2026-12-12 replay scores `598 / 663` on the existing set, but [earlier diagnosis inspected individual cases from it](../architecture/recovery-plan.md#which-value-belongs-to-the-rule), so that set now serves as regression coverage and cannot settle this item. Meet it on a fresh, isolated sample, and keep its rows isolated.
