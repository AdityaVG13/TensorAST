# Recovery and parity gaps

Every clean file in the check-in corpora and replay manifest passes with exact `TSDUMP/2` parity, and the engine finishes all 6,115 replay rows with zero refusals or runtime errors. All remaining parity differences live inside error recovery on malformed source code.

At the Alpha checkpoint (measured in the Wave 7B replay), live non-holdout parity stands at `5,403 / 5,449` (`99.16%`, excluding 3 quarantined `hcl` rows and counting 1 stale duplicate pin `go 3804`). Seventeen of the 34 non-holdout catalog entries sit at `100.0%` parity: `bash`, `c`, `cpp`, `csharp`, `css`, `html`, `java`, `javascript`, `javascript_v0_20_1`, `json`, `lua`, `python`, `rust`, `toml`, `tsx_v0_20_3`, `yaml`, and `yaml_v0_5_0`. Aggregate blind holdout parity sits at `597 / 663` (`90.05%`, 66 remaining diffs).

## Why the tail stalled

Before diving into individual rows, it helps to see why parity gains slowed from `+13` rows in the entry EOF borrowing landing down to `+1..+3` rows across Waves 4-7 while blind holdout stayed frozen at `597 / 663`. The reference parser handles syntax errors by running unbounded GLR branches and picking among surviving trees at convergence. TensorAST parses on a single shift/reduce stack without GLR and explores errors through bounded symbolic summaries ([recovery guide](../architecture/recovery.md)).

Over Waves 1-7, trying to match specific GLR tiebreak choices left two congested areas in the codebase:

1. Recovery return ordering in [`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../../crates/tensor-engine/src/parse/recovery/session/returns.rs) grew into a dense chain of order-dependent predicates where tweaking one condition often trades 1 gained row for 2-49 regressions elsewhere.
2. Lexer error borrowing in [`donors.rs`](../../crates/tensor-engine/src/lexgen/donors.rs), [`pattern_loans.rs`](../../crates/tensor-engine/src/lexgen/pattern_loans.rs), and [`receiver.rs`](../../crates/tensor-engine/src/lexgen/receiver.rs) layers roughly 15 token-lending exceptions over strict external-scanner mask containment (`external <= mask`). When two loan rules interact unexpectedly at an external boundary, one language improves and another drops a closer or literal.

Contributors picking up recovery work should aim at unifying those underlying mechanisms rather than adding another single-case guard, and always verify against a full 6,115-row replay before keeping any change.

## Remaining 45 fixable non-holdout rows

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

### Lex-mode borrowing and literal isolation

- [ ] Fix `kotlin` header-state borrowing (`579, 594, 599, 602`) in [`crates/tensor-engine/src/lexgen/donors.rs`](../../crates/tensor-engine/src/lexgen/donors.rs) and [`crates/tensor-engine/src/lexgen/unified_dfa.rs`](../../crates/tensor-engine/src/lexgen/unified_dfa.rs). Today `_semi`-bearing header states fail to borrow `)` cleanly, falling through to EOF-substituted `_semi` on `579, 599, 602`, while leaking `"` from restricted expression states on `594`. Note that lifting the external-mask check directly breaks pinned lexer tests ([see Sprint 2 dead end](dead-ends.md#lexgen-receiver-and-scanner-dead-ends)); preserve `strict_valid` or conflict-graph edges in `UnifiedAccept` instead.
- [ ] Resolve `ocaml` (`896, 901`) literal-shadowing pattern loan boundary mismatches in [`crates/tensor-engine/src/lexgen/pattern_loans.rs`](../../crates/tensor-engine/src/lexgen/pattern_loans.rs). Prior localized `W6-2` subpattern and literal-shadow prototypes scored `+0 / -0` on replay and were pruned, so check full-mode interaction in the regenerated `.tlang` before patching.
- [ ] Resolve `moonbit` (`760, 778`) lexical subpattern tiebreaks in [`pattern_loans.rs`](../../crates/tensor-engine/src/lexgen/pattern_loans.rs) and [`recovery.rs`](../../crates/tensor-engine/src/lexgen/recovery.rs). `760` emits `ERROR` instead of `lowercase_identifier`, while `778` mis-splits a delimiter-bound subpattern near EOF (`72..74`).

### Return selection, enclosure folding, and DAG merging

- [ ] Fix `perl` (`662, 666`, plus `663, 669`) enclosure folding in [`crates/tensor-engine/src/parse/recovery/nominate/potential.rs`](../../crates/tensor-engine/src/parse/recovery/nominate/potential.rs) and [`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../../crates/tensor-engine/src/parse/recovery/session/returns.rs). Folding `(...)` drops the inner `(` return target at depth 2, forcing returns to unwind out to `block` across all skipped tokens. Do not simply keep all paired groups (`Cut B` regressed `-49` NH / `-3` HO).
- [ ] Close `python_v0_20_4` (`804, 805, 814, 816, 821, 6132`). `816` hits an EOF/layout return ordering issue around `returns.rs` (`lines ~808-817`); `804` wraps `string` inside `with_item`; `805, 814, 821, 6132` are mixed layout/error-block spans. Earlier isolated Wave 6 commits on `816, 821, 6132` caused `-15` Python layout regressions when batched and were pruned.
- [ ] Clear `ocaml_type` (`1032, 1035`) pre-error default reductions on `,` and `)`. An earlier attempt (`complete_public_error_reductions` in `session/paused.rs`) broke `caller_order` tests in `tests/parse/` and was ejected, so re-trace the reduction condition from `facts` and `machine`.
- [ ] Unblock `julia` (`636`), `moonbit` (`756, 759, 761, 768, 780`), `go` (`95`), `go_v0_20_0` (`148, 149`), `php` (`698, 701`), `typescript` (`1117, 1120`), `dart` (`278, 295`), and `elixir` (`120`). `moonbit 761, 768` lose valid CST nodes to `ERROR` wrappers due to sibling/twin return pruning (`twin.rs` Fix 2A/2B helped `768` but lost `-4` blind HO); `dart 278` and `go 95` (`744 B`, post-literal duplicate delimiter) diverge at midstream return selection.
- [ ] Simplify [`crates/tensor-engine/src/parse/recovery/session/returns.rs`](../../crates/tensor-engine/src/parse/recovery/session/returns.rs) toward cost-monotone convergence ordering instead of stacked order-dependent filters.

### EOF missing nomination and arbitration

- [ ] Complete `julia 628` across [`crates/tensor-engine/src/parse/recovery/eof/slot_viability.rs`](../../crates/tensor-engine/src/parse/recovery/eof/slot_viability.rs) and [`crates/tensor-engine/src/parse/recovery/session/paused.rs`](../../crates/tensor-engine/src/parse/recovery/session/paused.rs). `slot_viability.rs` already rejects `_word_identifier` in favor of `_pair_operator` when a sibling terminal reaches `END`, yet scored `+0 / -0` on replay because `paused.rs` must also nominate the second missing `end` afterwards.
- [ ] Fix `moonbit 758, 767` EOF arbitration vs root/block `ERROR` wraps in [`crates/tensor-engine/src/parse/recovery/eof/arbitration.rs`](../../crates/tensor-engine/src/parse/recovery/eof/arbitration.rs) and [`terminator_gates.rs`](../../crates/tensor-engine/src/parse/recovery/eof/terminator_gates.rs). Note that loosening word EOF gates breaks the pinned `"fn f() { let x : "` boundary test.
- [ ] Solve `dart 293` (single-stack commit before EOF followed by EOF recovery). The oracle peaks at 5 versions while [`crates/tensor-engine/src/parse/deferred/version_law.rs`](../../crates/tensor-engine/src/parse/deferred/version_law.rs) already sets `MAX_VERSIONS = 6`, so version caps are not the bottleneck; fixing it requires either LR table re-ranking or EOF recovery adjustments.

### Error-mode unknown-byte coalescing

- [ ] Clear `r` (`858, 860`) in [`crates/tensor-engine/src/parse/input/symbolic.rs`](../../crates/tensor-engine/src/parse/input/symbolic.rs) and upstream receiver/symbolic probing. Unknown-byte run coalescing currently stops on punctuation-stack closer checks rather than coalescing strictly in error mode. Removing only the `is_punctuation_stack_literal` guard (`Cut A`) scored `+0 / -0` on replay, so the active cutoff happens upstream of that single check.

### Committed shift LR table splits

- [ ] Fix `tsx 1069` and `typescript_v0_20_3 1255` in [`crates/tensor-engine/src/lr/conflicts.rs`](../../crates/tensor-engine/src/lr/conflicts.rs) or [`construct.rs`](../../crates/tensor-engine/src/lr/construct.rs). On both rows, the first divergence is a committed shift classification where table actions exist and the oracle reports `version_count: 1`, so pre-recovery keyword-as-word demotion in [`crates/tensor-engine/src/parse/input.rs`](../../crates/tensor-engine/src/parse/input.rs) cannot fire.

### Manifest pins, quarantined fixtures, and ignored tests

- [ ] Fix or deduplicate manifest row `go 3804` (`go quote` lane) in the differential replay manifest. Its source bytes are identical to `go 95`, yet `go 3804` pins a stale historical `before_after` TSDUMP/2 digest while `go 95` matches the current `ta-oracle-new` digest. Fixing `go 95` automatically disagrees with `3804`'s stale pin until `3804` is updated.
- [ ] Resolve disposition of the three quarantined `hcl` rows (`184, 191, 202`) checked against `libhcl110.dylib`. After a stray `}`, the oracle enters error mode where scanner state `1` emits zero-width `heredoc_identifier` plus single-byte `_template_literal_chunk` skips, preserving outer `body`/`block` nodes rather than wrapping them as aggressively as TensorAST's `missing_nom {` path.
- [ ] Investigate pre-existing ignored test `eof_observation_holdout_probe_family_matches_its_frozen_dumps` in [`crates/tensor-engine/tests/support/lexer_cases/token_forms.rs`](../../crates/tensor-engine/tests/support/lexer_cases/token_forms.rs) (ignored since the wire-format baseline).

### Blind holdout aggregate

- [ ] Move aggregate blind holdout above `597 / 663` (`90.05%`) exclusively via general compiler, lexer, or recovery improvements verified on non-holdout grammars and synthetic tests. Do not weaken holdout isolation to inspect those 66 rows.

## Recent parity progress already settled

- [x] Landed wire-format structural foundations (`EndBorrowClass`, `RecoveryDag`, `UnifiedDfa`: `5,365 / 5,449` NH, `597 / 663` HO).
- [x] Landed `+13` via entry EOF observation borrowing, `+5` via zero-cost skipped invisible layout boundaries, `+1` via broad unary reduction preference, and `+1` via unique separator closer lending.
- [x] Landed Wave 3 (`+5`: `664, 670, 671, 807, 832`), Wave 4 (`+2`: `392, 668`), Wave 5 (`+4`: `586, 592, 820, 1031`), Wave 6 (`+3`: `589, 745, 755`), Wave 7A (`+3`: `386, 811, 1125`), and Wave 7B (`+1`: `113`), reaching `5,403 / 5,449` live non-holdout with zero parse errors.
