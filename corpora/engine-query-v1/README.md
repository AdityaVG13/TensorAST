# Query observations, v1

These are black-box outputs of the external ta-oracle harness (tree-sitter
0.27.1), not snapshots of tensor-engine. Grammar pins are JSON 0.20.2,
TOML 0.5.1, CSS 0.20.0, HTML 0.20.1 (`old`); Lua 0.5.0 and R 1.3.0 (`new`).
`grammars/README.md` records the pinned grammar data and provenance.

## Reproduction

The owned harness module is
`$TA_ORACLE_DIR/ta-oracle/src/query_observe.rs`; its dispatch is
`ta-oracle LANG --query FILE`, or `--query '=INLINE QUERY'`, with source on
stdin. It accepts `--metadata`, `--bytes START END`,
`--points SR SC ER EC`, `--limit N`, and `--output FILE`.
The same mode is available after `--library DYLIB NAME` for scratch grammars.

The suite entry point reads the TSV without executing tensor-engine:

```
/private/tmp/ta-query-oracle-old/release/ta-oracle json --query --suite \
  "$REPO/corpora/engine-query-v1/cases.tsv" old "$REPO/corpora/engine-query-v1"
/private/tmp/ta-query-oracle-new/release/ta-oracle lua --query --suite \
  "$REPO/corpora/engine-query-v1/cases.tsv" new "$REPO/corpora/engine-query-v1"
```

The two binaries were cargo-built only inside the external harness directory,
with separate target directories and the `old` Cargo feature for B pins.
No tensor-engine build or test was run by this lane.

After reboot, persisted parser binaries can predate the query dispatch: a zero
exit that prints a CST is not a query observation. The separately named working
B-pin observer is
`$TA_ORACLE_DIR/ta-oracle/target-old/release/ta-query-observer`, using
those same public-API harness modules. It emits `TA-QUERY/1`; the old parser
executables were not replaced. The eight grouped-child observations below were
captured with it. Exact executable/source hashes and native replay evidence are
in the stabilization `query-observer/` artifacts referenced by ENGINE-HANDOFF.
Use an external output directory when replaying, not the checked-in golden path.

## Data and tests

`cases.tsv` has 77 main observations. The last three (2026-12-18) pin that a
state waiting on a definite step anchored to the previous sibling
(`(pair (string) @s . ":")`) does not stream captures early, while the
unanchored pattern and a later anchor do. Each line is
`name language pin cursor-settings escaped-source escaped-query`, separated by
literal tabs. Backslash escapes in the last two columns are `\\`, `\n`, `\r`,
`\t`; applying them once reconstructs the exact source/query bytes.

`packs.tsv` has 66 observations. Twelve (2026-12-16) run the
`highlights.scm` packs added for issue #8 (yaml_v0_5_0 `old`; hcl, kotlin and
perl `new`) over clean corpus files, `engine-tags-v1/focus/hcl/labels.hcl` and
`operations.hcl`, and one inline kotlin and perl source each that reaches the
keywords, operators and modifiers their clean corpora lack. The last four
(2026-12-18) reach every remaining pattern of the hcl, kotlin and perl packs,
so each of their patterns matches at least once. One of them,
`class P(val x: Int = d)`, pins that a class parameter's default value is not
captured as a parameter, in both the match and the capture streams.
Their outputs come from a rebuilt public-API observer (tree-sitter 0.27.1, the
pinned grammar sources) that first reproduced all eight CSS/JSON/HTML pack
outputs below byte for byte. The original 19 cover shipped packs: unchanged JSON/CSS/HTML
highlights and HTML injections on existing valid/damaged inputs, TOML highlights,
and all four Lua and all three R query files on existing valid inputs, with
additional Lua/R damaged highlights and a positive Lua uppercase-identifier
control. It has the same six columns, with `@/` marking a repository-relative
source or query file rather than escaped inline text. Full native outputs are
`pack-*.out`; shipped patterns are not rewritten. These rows run through the
existing six-pin test in both feature modes, using both actual language files
and direct source-query compilation. Native input, query/executable identities
and fresh parent replays are retained in external `query-observer/pack-native/`,
`pack-json-native/`, `pack-next-native/` and `pack-luar-native-*/` artifacts.

Four further `pack-lua-alias-body-*` observations exercise an aliased public
owner with a positive child/field match and impossible child, field and sibling
order diagnostics. They were captured from the native observer before the repair.
The child-admissibility graph follows every original production body exposed by
the selected public kind, preserving fields instead of treating an alias-only
kind as a rule with no productions. Valid pack queries run both from prepared
files and directly from source in both feature modes. Invalid queries run from
source and must report the frozen diagnostic.

The Lua/R native observer loads the exact already-built Lua 0.5.0/R 1.3.0 grammar
archives, linked outside the repo; both dynamically loaded grammars reproduce the
existing complete basic query observations. The Lua injection observation pins
metadata and an empty result on its input, not a positive injected-content path.
The shared std-only source-regex lowerer now supports ASCII classes and
`*`/`+`/`?` concatenations, including overlap and optional text boundaries.
Unsupported class algebra is not silently treated as a union: the full compiler
handles it or the compiler-free subset refuses explicitly. A class range that
starts or ends at a class escape, such as `[\d-z]`, is refused because the
reference rejects it. Grouped alternation
and capture order are checked by the full corpus replay below. Exact native inputs,
failure-first runs and semantic mutations are retained in external
`query-observer/alias-native-20261101T100916Z/` artifacts.

HTML injections exposed a shared lexical bug: dots were split from bare names
such as `injection.language`. Dots now continue a name, while a leading dot still
acts as an anchor. Three native controls additionally pin bare dotted settings,
property predicates/general directives, unknown dotted kinds and leading-dot
Syntax diagnostics. The real pack and metadata controls fail before this fix and
again when the dot-delimiter mutant is restored. A separate regex-filter-bypass
mutant is caught by the already-working CSS pack. `query-observer/tokens-native/`
records this repair, its native freeze and final compiler/compiler-free runs.

`lane06.tsv` (52 rows) and `guarantee.tsv` (13 rows) use the same six columns
and the same `tests/query.rs` entry point. Their outputs (`lane06-*.out`,
`guarantee-json-*.out`) are produced by
`$TA_ORACLE_DIR/ta-oracle/target-new-offline-old/release/ta-query-observer
json --query --suite <tsv> old <outdir>` and then normalized: `P` rows are cut
to `index start end`; `lane06` drops `D` rows, `guarantee` keeps them
(`D pattern byte` from `--metadata`, enumerated over `0..=len`).

The four `lane06-json-*wildcard*` rows on `[1,,2]` pin that neither `(_)` nor
`_` matches an ERROR node (as a capture or as a parent), while ERROR still
counts as a named sibling for `.` anchors.

The 0.27.1 answers for the old grammar pins come from that
`target-new-offline-old` binary (tree-sitter 0.27.1 with the legacy grammars).
`target-old` is an *older tree-sitter* whose
`is_pattern_guaranteed_at_step` reports `false` for every byte: run the same
javascript query on both and `(pair value: (_) @v)` yields
`D 6 … D 20` on `target-new-offline-old` and no `D` row on `target-old`. Do not
freeze `D` rows from `target-old`; its silence is a version artifact, not the
reference predicate.

`tests/query.rs` compiles grammar data, parses the fixture source, compiles the
query, and compares the entire observation. The tests cover node/anonymous
kinds, fields/negated fields, both wildcards, anchors, sibling groups,
alternations, optional/repeated captures, declaration ids and multiplicities,
supertype context, ERROR/MISSING, text predicates, property/general predicate
data, byte/point clipping, limit 0/1 and a simple retained-list limit 2, and
compile error kinds/byte offsets (including UTF-8 before the error and
binding-level Predicate errors' zero offset/column with the pattern's row).

Output records after `TA-QUERY/1` are:

- `E kind offset row column`: compile error.
- `N capture-id name`, `P pattern-id start end`, `Q pattern-id quantifiers`.
- `S` property settings, `I` property predicates/polarity, `G` general calls.
- `M ordinal pattern-id capture-id name kind start end`, or `M ordinal pattern -`
  for a captureless match. Multiple capture rows share a match ordinal.
- `C ordinal pattern-id capture-id name kind start end` in cursor capture order.
- `L matches-exceeded-limit captures-exceeded-limit`.
- `D pattern-id byte`: the pattern is guaranteed at that byte (`guarantee.tsv`).

## Inferred rules and remaining frontiers

Match completion and capture iteration have different orders. A parent pattern
finishing on a child precedes a newly started pattern on that child; a trailing
repetition finishes on leaving its last child. Quantification cannot cross an
anonymous comma, but `.` ignores anonymous siblings. Repetition is greedy but
can hand its next sibling to a following step. Same-node captures retain
attachment order, even when an id was declared in an earlier pattern. A
quantified top-level capture can be returned repeatedly during extension.

Structural validation is a finite grammar/query-prefix intersection over
pre-alias production RHS data. Hidden recursive helpers are solved by a fixed
point; fields and aliases propagate across hidden edges. Negated fields and
anchors are runtime constraints, not claims that a grammar can omit a field.

Capture-mode prefix snapshots are now covered by `html-predicate*` main
fixtures, including a failed-first competing predicate, repeated capture copies,
root captures and competing leaf patterns. With a string argument, `any-eq?`,
`any-not-eq?`, `any-match?` and `any-not-match?` do not filter; `any-of?`
does filter. With two captures, `any-eq?` and `any-not-eq?` pass on the
first zipped pair satisfying the requested comparison. If no pair does,
they pass only when both capture lists end together, including two empty
lists.

`frontier.tsv` contains 50 native observations through the same
`tests/query.rs` entry point. These cover single-pattern limits, nested and
cross-pattern matches, grouped alternatives, and capture order. For `[1,2,3,4]` and
`(array (number) @a (number) @b) @root`, the frozen number pairs are `12,23,24`
from `matches()` at limit 2, but only `12` from `captures()`; limit 3 gives
matches `12,23,34` and captures `12,34`. Both executions report an exceeded
limit. These results are neither monotone in the limit nor a truncation of
unrestricted output.

The broader rows are failure-first obligations, not passing evidence. The
nested limit-2 observation failed independently before the shared scheduler
repair (now exercised by `complete_frozen_query_observations`); an earlier run also exposes isolated cross-pattern pools. Unlimited
controls pass. Native capacity/order controls rule out suppressing every earlier
pattern: capacity 4 retains both container patterns, and a leaf-first limit-2
query retains its first leaf. All frozen observations remain exact; a candidate
implementation must pass them before nested/cross-pattern eviction is qualified.
Quantified and broader pool semantics remain separate unqualified boundaries.

Regex predicates execute through the shared UTF-8 DFA representation and runtime
lexer walker. The full compiler lowers richer syntax through its existing NFA/DFA
pipeline. The runtime can also compile all shipped query sources without
those compiler dependencies. Its bounded subset covers literal search, classes,
single-atom repetition, alternatives, nested optional groups, and scalar dots.
Escaped punctuation stays literal, except `\<` and `\>`: the reference reads
them as word boundaries, so both feature modes refuse them. Each dot consumes
one Unicode scalar except newline. A group can be optional as a unit; an empty
branch, unsupported repeated
group or oversized expansion is refused rather than approximated.

The ASCII parser caps input and expansion work at 1,024, group depth and branch
length at 64, and generated states at 512. It reuses the existing literal trie
and subset builder. Full builds still prefer the original compiler for composed
syntax and Unicode property classes. Without it, property escapes such as `\d`
have their ASCII meaning. See [direct runtime checks](../../crates/tensor-engine/tests/langfile/activation.rs).
`Query::to_bytes()` exports prepared query metadata and regex DFAs;
`Query::from_bytes()` executes those artifacts without the `compiler` feature.
The compiler-enabled test exports actual language/query files to the absolute
`TA_ENGINE_QUERY_FILES` directory. The second command runs the whole runtime-only
target, including grouped predicates and materialization limits outside the
`query` module. Run both commands with the same fresh directory:

```sh
export TA_ENGINE_QUERY_FILES="$(mktemp -d)"
cargo test -p tensor-engine --test engine query::observations:: -- --ignored
cargo test -p tensor-engine --no-default-features --test langfile -- --include-ignored
```

Eight additional fixed JSON/HTML observations cover grouped child ordering,
parent field constraints through alternatives, sibling anchors, and overlapping
multi-sibling repetition with and without a captured parent. The structural
validator composes groups and branch continuations in its finite prefix program;
repeat starts are suppressed only at complete unit boundaries, not throughout a
prior unit's sibling span. General grouped lookbehind is control-charged but its
cost on long sibling lists is not latency-qualified. Rare same-byte capture
scheduling and broader nested/quantified/cross-pattern pools remain differential
test risks. No full-query-parity or speed claim is made.

Syntax sources: public Tree-sitter query documentation:
https://tree-sitter.github.io/tree-sitter/using-parsers/queries/1-syntax.html
https://tree-sitter.github.io/tree-sitter/using-parsers/queries/2-operators.html
https://tree-sitter.github.io/tree-sitter/using-parsers/queries/3-predicates-and-directives.html
