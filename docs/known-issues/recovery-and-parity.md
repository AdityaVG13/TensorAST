# Recovery and parity gaps

Every clean file in the check-in corpora and replay manifest passes with exact `TSDUMP/2` parity, and the engine finishes all 6,115 replay rows with zero refusals or runtime errors. All remaining parity differences live inside error recovery on malformed source code.

At the Alpha checkpoint (measured in the Wave 7B replay), live non-holdout parity stands at `5,403 / 5,449` (`99.16%`, excluding 3 quarantined `hcl` rows and counting 1 stale duplicate pin `go 3804`). Seventeen of the 34 non-holdout catalog entries sit at `100.0%` parity: `bash`, `c`, `cpp`, `csharp`, `css`, `html`, `java`, `javascript`, `javascript_v0_20_1`, `json`, `lua`, `python`, `rust`, `toml`, `tsx_v0_20_3`, `yaml`, and `yaml_v0_5_0`. Aggregate blind holdout parity sits at `597 / 663` (`90.05%`, 66 remaining diffs).

## Why the tail stalled

Before diving into individual rows, it helps to see why parity gains slowed from `+13` rows in the entry EOF borrowing landing down to `+1..+3` rows across Waves 4-7 while blind holdout stayed frozen at `597 / 663`. The reference parser handles syntax errors by running unbounded GLR branches and picking among surviving trees at convergence. TensorAST parses on a single shift/reduce stack without GLR and explores errors through bounded symbolic summaries ([recovery guide](../architecture/recovery.md)).

Over Waves 1-7, trying to match specific GLR tiebreak choices left two congested areas in the codebase:

1. Recovery return ordering in [`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../../crates/tensor-engine/src/parse/recovery/session/returns.rs) grew into a dense chain of order-dependent predicates where tweaking one condition often trades 1 gained row for 2-49 regressions elsewhere.
2. Lexer error borrowing in [`donors.rs`](../../crates/tensor-engine/src/lexgen/donors.rs), [`pattern_loans.rs`](../../crates/tensor-engine/src/lexgen/pattern_loans.rs), and [`receiver.rs`](../../crates/tensor-engine/src/lexgen/receiver.rs) layers roughly 15 token-lending exceptions over strict external-scanner mask containment (`external <= mask`). When two loan rules interact unexpectedly at an external boundary, one language improves and another drops a closer or literal.

Contributors picking up recovery work should aim at unifying those underlying mechanisms rather than adding another single-case guard, and always verify against a full 6,115-row replay before keeping any change.

## 45 fixable non-holdout rows at the Alpha checkpoint

| Language / pin | Pass / total | Fixable fails | Failing row IDs | Primary area |
|---|---|---|---|---|
| `moonbit` | `418 / 427` | `9` | `756, 758, 759, 760, 761, 767, 768, 778, 780` | Lexgen borrowing + DAG / EOF recovery |
| `python_v0_20_4` | `156 / 162` | `6` | `804, 805, 814, 816, 821, 6132` | Layout/EOF return ranking and recovery |
| `kotlin` | `67 / 72` | `5` | `579, 584, 594, 599, 602` | Lexer header mode borrowing (`_semi`, `)`) |
| `perl` | `75 / 79` | `4` | `662, 663, 666, 669` | Enclosure folding and repeated-token recovery |
| `dart` | `2,100 / 2,103` | `3` | `278, 293, 295` | Unmatched-opener returns, EOF arbitration |
| `go_v0_20_0` | `56 / 58` | `2` | `148, 149` | Midstream / EOF return tiebreaks |
| `julia` | `57 / 59` | `2` | `628, 636` | Dual missing `end` at EOF; midstream return |
| `ocaml` | `58 / 60` | `2` | `896, 901` | Literal-shadowing pattern boundaries |
| `ocaml_type` | `51 / 53` | `2` | `1032, 1035` | Pre-error default reductions on `,` and `)` |
| `php` | `54 / 56` | `2` | `698, 701` | Midstream and EOF return ranking |
| `r` | `60 / 62` | `2` | `858, 860` | Error-mode unknown-byte coalescing |
| `typescript` | `74 / 76` | `2` | `1117, 1120` | Midstream return / missing arbitration |
| `elixir` | `63 / 64` | `1` | `120` | EOF halt vs return selection |
| `go` | `172 / 174` | `1` | `95` (`3804` is duplicate stale pin) | Post-literal duplicate closer recovery |
| `tsx` | `52 / 53` | `1` | `1069` | Committed shift LR table split |
| `typescript_v0_20_3` | `49 / 50` | `1` | `1255` | Committed shift LR table split |

## Open work by mechanism

The [latest replay](../architecture/recovery-plan.md#shared-repair-replay) matches **5,447 of 5,452** visible trees, or **5,447 of 5,449** excluding the three HCL quarantines. Of the 41 cases remaining after the pilot, 40 match. The 45-row table above is the historical starting point, not the current backlog. These replay counts are `UNREPRODUCIBLE` from this tree: the oracle manifest is not bundled ([reproducibility commands](../BENCHMARKS.md#6-reproducibility-commands), item 4).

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

### Resolved after the Alpha checkpoint

- [x] `perl 662, 666`: The live caller rejected a lookahead admitted by a shared reduction row. The [driver](../architecture/runtime.md) now preserves that observation and checks the inner caller before committing. Row `666` additionally needed [sibling return arbitration](../architecture/recovery.md) across a previously published error. The 6,115-row replay gained both cases with no non-holdout losses: `5,405 / 5,449` live, blind aggregate unchanged at `597 / 663`. This left 43 fixable non-holdout cases.
- [x] `typescript 1120` and `python_v0_20_4 6132`: [return admission](../architecture/recovery.md#return-admission) now honors a proven, completed recursive sibling after crossing a closer or layout boundary. The [pilot](../architecture/recovery-plan.md) reaches `5,407 / 5,449` live, with no lost visible passes and `597 / 663` blind. That left 41 fixable cases before the [next three](../architecture/recovery-plan.md#three-more-shared-repairs).
- [x] `ocaml_type 1032, 1035`: [boundary preparation](../architecture/recovery.md#what-a-rejected-token-can-change) now proves the completed value through every matching reduction before comparing a restart with skipping the suffix. Enabling all shared reductions unconditionally lost nine visible matches in a separate experiment.
- [x] `r 860`: [error scanning and closure](../architecture/recovery.md#what-a-rejected-token-can-change) now keep the unknown bytes together, reject a missing delimiter that only appears to help by reinterpreting them, and finish nested operations that reach the same state on a shorter stack.
- [x] The other 37 visible cases from the [post-pilot comparison](../architecture/recovery-plan.md#shared-repair-replay) now match. The [lexical context](../architecture/lexer.md#when-two-words-start-alike) and [competing repairs](../architecture/recovery.md#what-counts-as-progress) explain the rules and link to their controls. Original investigations of individual symptoms are not proof that the suspected module caused the mismatch.

### Manifest pins, quarantined fixtures, and ignored tests

- [x] **Go 95 and 3804:** Replayed all 4,574 distinct visible (grammar version, source bytes) pairs against the original reference. Of 871 repeated pairs, only these two rows disagree about the expected tree. Both copies are 744 bytes and match the current Go reference for row 95. [One regression case](../../corpora/engine-recovery-v1/real-pins.json) now covers both. Correcting only the expected digest for 3804 in a separate manifest gives 5,448/5,452. The historical manifest, its before/after fields and its score are unchanged.
- [x] **HCL 184, 191 and 202:** Keep all three in the denominator and in quarantine. The engine now marks just the extra brace in each file. [How the two comparisons differ](#one-extra-brace).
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

## Recent parity progress already settled

- [x] Landed wire-format structural foundations (`EndBorrowClass`, `RecoveryDag`, `UnifiedDfa`: `5,365 / 5,449` NH, `597 / 663` HO).
- [x] Landed `+13` via entry EOF observation borrowing, `+5` via zero-cost skipped invisible layout boundaries, `+1` via broad unary reduction preference, and `+1` via unique separator closer lending.
- [x] Landed Wave 3 (`+5`: `664, 670, 671, 807, 832`), Wave 4 (`+2`: `392, 668`), Wave 5 (`+4`: `586, 592, 820, 1031`), Wave 6 (`+3`: `589, 745, 755`), Wave 7A (`+3`: `386, 811, 1125`), and Wave 7B (`+1`: `113`), reaching `5,403 / 5,449` live non-holdout with zero parse errors.
