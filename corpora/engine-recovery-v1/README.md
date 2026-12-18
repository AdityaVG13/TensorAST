# Engine recovery v1: black-box evidence

98 TSDUMP/2 observations: twenty-six scratch-grammar families (96 cases)
and one pinned JSON cost family (2 cases), plus thirty-four separate source/golden
controls and references to all six malformed rows and thirteen TOML regressions
in `real-pins.json`. These are oracle outputs,
not engine snapshots. Except for the two word compositions described below,
each scratch manifest stores the grammar, exact input
(no implicit final newline), and dump lines; append one LF after joining lines.
The separate `eof-completion.json`, `.txt` and `.ts2` files instead hold one
grammar, its input with a final LF, and its complete oracle output.
`json-cost.json` and `real-pins.json` instead reference existing pinned data.

## Single insertions

The `single_insertions` section of [real-pins.json](real-pins.json) records one ASCII insertion at a zero-based byte offset in each original file. The [test](../../crates/tensor-engine/tests/parse/recovery_gates.rs) rejects duplicate grammar/input pairs, checks the full dump on compiled and reloaded grammars, verifies the exact and one-short work limits, then replays the edit and its undo. The `reference` field names where each `dump_sha256` comes from:

- `stock`: unmodified Go reference (`ta-oracle-new go --dump2`). A second copy of the same input has a stale expectation in the historical replay.
- `nonempty opener control`: independent HCL 1.1.0 comparison, **not** the published reference. Build the original parser with the scanner declining the opening-name branch at `src/scanner.c:312` if its identifier loop would consume nothing. Use `ta-oracle-new --library LIB hcl --dump2`. The same dumps result from disabling opening names when both quote boundaries are valid. These three inputs are the quarantined replay rows `hcl 184, 191, 202`. [Original results and control limits](../../docs/known-issues/recovery-and-parity.md#one-extra-brace).

## Return admission transfer panel

[transfer.json](transfer.json) and [transfer.tsv](transfer.tsv) are a separate panel from the original families above. The [generator and replay](../../crates/tensor-engine/tests/parse/recovery_transfer.rs) are part of the regular engine suite:

```sh
cargo test -p tensor-engine --test engine --profile test-fast recovery_transfer -- --nocapture
```

In file order, cross shell, item and body. Add their rules in that order, then the common name rule. The item surrounds the sample; the shell supplies the prefix, two gaps and suffix around three copies. Edit five sites: each `x` operand and the first two item terminators in source order. Delete the token, duplicate it (separate adjacent words by a space), add `}` after it, or truncate immediately before it. Retain all whitespace, including trailing spaces. There is no implicit final newline.

The SHA-256 of the ordered `shape<TAB>case<TAB>input<LF>` rows followed by all compact ordered grammar JSONs, without separators, was fixed before reference scoring. For each grammar, outside the workspace, use the [black-box commands](#provenance-and-reproduction) with CLI 0.25.10, `generate --abi 14 src/grammar.json`, symbol `probe` and `ta-oracle-new` (SHA-256 prefix `a29d1592`). Hash the complete `--dump2` output including its final LF. No reference binary or generated parser is needed for tests.

- `baseline_multi` records multiple live frontiers after condensation at least once, before the pilot. It never affects the parser.
- `pass` and `gain` require an exact reference digest. A gain failed in the pre-pilot engine. `open` retains the reference digest for scoring without requiring the current disagreement. The 63 original pilot misses, including the 36 promoted to `gain` by the shared repair comparison, also pin the ordered leaf rows, omitting the path, parent field and child count (one-based columns 2–8 and 10–14, tab-separated, LF after each row). The limited alphabet here contains no literal tab or newline tokens.
- The separate compound diagnostic adds a pair of strings just after the first and second item, before the gaps. With `t` the item terminator, pairs were `(t,t+"}")`, `("?","))")`, `("]",")")`, `("}","}")`, `("x;","];")` and `("?",t+"]")`. These 600 checks are not part of the 2,000-edit gate. See [results and limits](../../docs/architecture/recovery-plan.md#first-transfer-measurement).

## External grammar transfer

[external-10.tsv](external-10.tsv) and [external-90.tsv](external-90.tsv) contain hand-written inputs, edit sites, grammar SHA-256s and reference SHA-256s. Neither includes grammar implementations. The original ten scanner-free specifications come from locally cached packages outside the shipped roster. The [90 additional sources](external-90.sources.tsv) pin raw specification data by repository revision and content hash, in groups of 30 and 60. These are test inputs, not new shipped languages.

Set `TA_GRAMMAR_CACHE` to a directory containing `<package>/src/grammar.json` for each first-column package in the sample table. [`scripts/fetch_external_grammars.py`](../../scripts/fetch_external_grammars.py) builds that directory: it takes the first ten from their published crates.io archives and the other 90 from their pinned source URLs, checks every file against its pinned SHA-256 and fails on any mismatch. Only the JSON is needed. The opt-in tests verify the hashes again and compile locally with TensorAST. They do not download anything or link any external language crate. The [transfer checks workflow](../../.github/workflows/transfer-checks.yml) runs both panels when the engine, syntax crate or fixtures change, weekly and on demand.

```sh
python3 scripts/fetch_external_grammars.py /path/to/cache
TA_GRAMMAR_CACHE=/path/to/packages cargo test --offline --locked -p tensor-syntax --profile test-fast --test roster external_grammar_transfer -- --ignored --nocapture
TA_GRAMMAR_CACHE=/path/to/extension cargo test --offline --locked -p tensor-syntax --profile test-fast --test roster extended_grammar_transfer -- --ignored --nocapture
```

The [public parser replay](../../crates/tensor-syntax/tests/roster/recovery_pins/external.rs) compiles each unmodified description twice. The default build infers the original generator. The second build selects `Generator::Current` for every description, matching the generation step below. Both paths load serialized bytes. Each row has prefix, token and suffix bytes. Decode `↵` in the prefix and suffix as LF, join the three pieces without separators and append a single LF. Preserve spaces. Cases in order: original, delete the marked token, duplicate it (separate with a space for an alphanumeric or `#` start), insert `)` after it (`]` after `)`), truncate to the prefix without a final LF. Each five-bit mask follows that order. `required` is a shared mask or `inferred/current` when the builds differ. It protects 232/237 matches in the first ten and 2,131/2,147 in the other 90. `has_error` records the reference root, not an inference from the edit. Every edited input, including current misses, must match a fresh parse after the edit and again after undo.

Reference: copy only the pinned `grammar.json` to `src/grammar.json` outside the workspace. Use CLI 0.25.10 with ABI 14 and the same black-box commands as the synthetic panel, passing the grammar's declared name as the library symbol. SHA-256 covers the entire TSDUMP/2 stream including the last LF. [Results and limitations](../../docs/architecture/recovery-plan.md#one-hundred-external-specifications).

## Provenance and reproduction

`sub-owner-partial.pl` and `.ts2` pin a **0.27.1** Perl observation:
`ta-oracle-new perl --dump2 < sub-owner-partial.pl`. Its exact 52 bytes have
no final newline. Adding one changes the reference tree, so this boundary
must not be normalized. The incomplete caller retains the third declaration
fragments, unlike the existing completed four-declaration control.
`sub-owner-partial-lf.*` pins that distinct 53-byte LF observation.
`sub-owner-keyword.*` pins the 63-byte four-declaration plus final keyword
observation, also without a final LF. The latter completes a call containing
earlier syntax; it must not borrow the isolated final-word ownership rule.
`sub-owner-partial-region.*` pins the corresponding 52-byte `s` tail, also
without LF. An occupied LR head cannot discard a differently priced nominated
past or move its continuation ahead of an earlier repair version. The final
substitution retains its three ordinary empty delimiters.
`sub-owner-forward.*` pins the 386-byte, final-LF forward-caller observation.
Two comment extras precede the recovered caller. A cheaper expression enclosing
ERROR must not prune the separate caller before either enclosing owner resumes.
This does not change the progress margin for MISSING-only completions.
`sub-owner-forward-third.*` pins the distinct 410-byte continuation with one
more declaration. Its larger adjoining ERROR must retain the preceding call.

Scratch observations used the tree-sitter CLI v0.25.10 at
`$TA_ORACLE_DIR/tree-sitter-cli` and
`$TA_ORACLE_DIR/ta-oracle-new --library LIB NAME --dump2`.
No tree-sitter implementation or generated parser/scanner source was read.
CLI generation warned that, without tree-sitter.json, it emitted ABI 14.
JSON cost observations used `ta-oracle-old json --dump2` (v0.20.2 pin).
The original scratch directories are `/private/tmp/ta-w2c-{seq,nest,repeat,four,
choice,immediate,cost,cost-hidden}`. New observations use `/private/tmp/ta-w3c-
{hidden,list,dynamic,prefix-c3b,lex,anon-c3b}`. These are disposable, not fixture
inputs. The oracle's public `--log` observation also distinguishes a locally
viable missing token from one whose later continuation accepts; no runtime or
generated implementation source was opened.

`eof-completion.*` uses the frozen **0.27.1** `ta-oracle-new` runtime.
Generate/build its grammar with CLI 0.25.10, then observe through
`ta-oracle-new --library LIB eof_unit_completion_probe --dump2`, not CLI parse.
The input must retain a binary expression inside ERROR at EOF. It distinguishes
ordered completion from an over-broad ban. The existing EOF regression also
checks Moonbit half-assignment/half-call against their original frozen dumps,
using compiled/loaded language data and normal/controlled calls.

`terminator-word.mbt` and `.ts2` pin another **0.27.1** Moonbit observation:
`ta-oracle-new moonbit --dump2 < terminator-word.mbt`. A repeated identifier
cannot certify a closed handle merely because its symbol and spelling repeat.
It stays in ERROR with the stray parenthesis. The same compiled/loaded and
normal/controlled regression checks this control beside the missing-brace case.

`layout-boundary.scala` and `.ts2` pin a **0.27.1** Scala observation:
`ta-oracle-new scala --dump2 < layout-boundary.scala`. Six nested wrappers around
the frozen malformed call distinguish an observed closing frame from EOF alone.
The same compiled/loaded and normal/controlled regression checks this control
beside the original missing-parenthesis and unfinished-call observations.

`empty-region{,-caller}.pl` and `.ts2` pin **0.27.1** Perl observations:
`ta-oracle-new perl --dump2 < empty-region.pl`. Exact sources `s` and `sub ::s`
have no final newline. The substitution publishes three ordinary zero-width
delimiter nodes. `nonempty-region.pl` instead contains exact `s/foo/` and retains
ERROR without an invented end delimiter. All three source/golden pairs match
the independent observations byte-for-byte. The strict regression checks
compiled/loaded and normal/controlled calls; the scanner suite also specifies
an independent `~` plus empty-envelope contract, not an external oracle claim.

`eof-arrow.pl` and `.ts2` pin a **0.27.1** Perl observation:
`ta-oracle-new perl --dump2 < eof-arrow.pl`. A visible terminal at EOF
must not gain a speculative unary wrapper inside ERROR. The same strict
compiled/loaded, normal/controlled regression retains the complete unfinished
call and the existing multi-child closing-handle controls.

`hidden-word{,-newline}.dart` and `.ts2` pin **0.27.1** observations:
`ta-oracle-new dart --dump2 < hidden-word.dart`. Recognized hidden words keep
their lexical identity inside ERROR, rather than becoming a visible sibling
pattern from another lexer context. The strict compiled/loaded and
normal/controlled regression also checks the existing valid strings fixture,
where real interpolation identifiers must remain visible.

`type-prefix{,-comment}.dart` and `.ts2` pin **0.27.1** observations:
`ta-oracle-new dart --dump2 < type-prefix.dart`. A typed declaration with two
successive names retains the first name as an identifier inside ERROR.
The unfinished-comment reduction exposes the same ownership gap. These are
independent public observations, not regenerated engine snapshots.

`selection.json` also pins **0.27.1** `eof_prefix_progress_probe`, generated
with CLI 0.25.10 (ABI 14). A hidden recursive separator before a required
closer cannot borrow EOF merely because the same separator can end the root.
Its owner only shifts, so the oracle inserts `close`, preserving the declaration
and its completed entry. The widened borrowing candidate failed this independent
control before the reducing-owner check existed. Reproduce it using the
family's grammar and exact input, including the explicit final LF.

`unfinished_operator_owner_probe` in the same manifest independently pins a
contextual operator shadowed by a literal and omitted from the recovery union.
With nonterminal extras, its hidden lexical leaf owns an empty-child ERROR;
the complete expression still exposes the named operator. Both public observers
agree on these three observations (CLI 0.25.10 generation, ABI 14).

`insertion_owner_probe` adds four **0.27.1** observations to `selection.json`.
A completed quoted value has two reduction histories. The retained qualified
history owns MISSING `->`; the discarded assignment history cannot nominate
an earlier comma instead. Two valid inputs preserve both ordinary forms.
A nonterminal comment also pins the missing anchor and extra ownership.

`insertion_head_probe` adds three independent **0.27.1** observations (CLI
0.25.10 generation, ABI 14). An unfinished ten-unit spine must stop at the
bounded ERROR completion instead of inventing a closer or completing all units.
A trailing nonterminal comment preserves that boundary and its lexical owner.
The complete ordinary form still reduces the entire spine. The manifest matches
the generated grammar, exact inputs and public dumps byte-for-byte.
Generate with CLI 0.25.10 (ABI 14), then use the public `--library` observer
above. The selection regression checks compiled/loaded and normal/controlled
calls. The frozen Perl unterminated-string regression checks the same paths.

To reconstruct a family, serialize its `grammar` object into a scratch
`src/grammar.json`, preserving object order; serialize each `input` as UTF-8
without a newline. Then, from that scratch directory:

```sh
$TA_ORACLE_DIR/tree-sitter-cli generate src/grammar.json
$TA_ORACLE_DIR/tree-sitter-cli build -o probe.dylib
$TA_ORACLE_DIR/ta-oracle-new --library "$PWD/probe.dylib" w2c_seq --dump2 < input.txt
```

Use the manifest's `grammar.name` in place of `w2c_seq`. Compare stdout with
`"\n".join(probe["dump"]) + "\n"`. JSON probes use the pinned grammar/binary,
not a generated scratch library. Only generate/build/run; never open parser.c.

## What the families distinguish

- `seq`: missing final versus non-reducible middle terminal; insertion position
  before trailing padding; coalesced unknown runs; raw ERROR leaf flags;
  first/interior/final duplicate ties, including EOF padding; interleaved extras.
- `four`: the duplicate tie follows the reduction boundary, not "third token".
- `nest`: missing named word through a wrapper/field; missing closer; two missing
  closers do not become an arbitrary insertion chain; sole reductions survive
  inside ERROR; repeated siblings and trailing comments survive failed regions.
- `repeat`: missing separator, incomplete final item, recognized skipped token,
  and coalescing after a provisional synchronization itself fails.
- `choice`: equal insertion candidates use symbol order; recovered children lose
  the former grammar field while the retained child keeps it.
- `immediate`: the recovery lexer excludes even named greedy IMMEDIATE_TOKENs;
  otherwise the invalid byte consumes synchronization tokens. Recognized skipped
  punctuation stays distinct, unlike an unlexable raw run.
- `cost`: a visible reduced expression of 10 bytes is discarded; 11 bytes gets
  a missing semicolon. UTF-8 10/11 behaves identically, ruling out character cost.
  A four-byte expression spanning LF gets insertion, ruling out byte-only cost.
- `cost-hidden`: hiding the same expression exposes a three-tree forest and
  changes a five-byte region from deletion to insertion.
- `json-cost`: a one-token deletion beats a one-token insertion; missing a value
  beats throwing away the multi-token key/colon prefix.
- `selection`: invisible regexes are not insertable; insertion needs a shifted
  nonempty prefix; the first locally viable symbol beats higher dynamic rank;
  popping resumes only at the nearest direct shift boundary (`[1,]` deletes,
  `[1,2,]` inserts); hidden greedy regexes cannot swallow synchronization tokens.
- `anonymous-cost`: a hidden three-literal expression still exposes three trees;
  counting named nodes only incorrectly makes deleting the expression cheaper.
- `real-pins`: exact whole malformed rows, including R's MISSING external `)` at
  17 (scanner opener must pop before the separate call at 18..30), TOML hidden
  line-ending fences and EOF comments, and the 83-byte quoted-key pathology.

The public MISSING documentation says insertion must be followed by reduction
and selected by lowest error cost:
https://tree-sitter.github.io/tree-sitter/using-parsers/queries/1-syntax.html#the-missing-node

`discarded-unit.dart`, `resumed-unit.dart` and `complete-unit.dart` pin three
public 0.27.1 observations. A discarded hidden word does not become a public
identifier merely because a reduction row exists. A later admitted continuation
and the complete ordinary form still own their legitimate identifier.

`sub-owner-{single,repeated,body}.pl` and `.ts2` pin three public 0.27.1 Perl
observations (`ta-oracle-new perl --dump2`). A single damaged declaration can
finish its anonymous function at EOF. A following declaration can instead leave
the earlier wrapper unowned, with distinct empty and nonempty body controls.
`sub-owner-calls` and `sub-owner-nested` compose those observations with multiple
statements and nested blocks. Earlier committed errors remain relevant after a
normal parsing resume, not only within the recovery pass that created them.

`sub-owner-four.pl` and `clean-error-forest.pl` add two public **0.27.1**
observations (`ta-oracle-new perl --dump2`). Four declarations retain a repaired
call inside an earlier ERROR, rather than losing it when equivalent recovery
heads are condensed. A clean discarded assignment remains a forest, not a
speculatively cheaper binary-expression wrapper. Both complete dumps are checked
through compiled/loaded data and normal/controlled calls. Disabling repaired
growth fails the first case; unrestricted forest repricing fails the second.

`attribute-eof.pl` pins the exact seven-byte **0.27.1** Perl input `sub ::w`,
without a final LF. An unfinished attribute retains the second colon's ERROR
inside its first-colon owner. Completed-body controls keep the opposite repair.
`eof-twin.json` independently describes both a body-requiring declaration and
an EOF-finishable declaration. Its original three `.txt`/`.ts2` pairs (with final LF)
pin the unfinished region, finishable owner and completed-body continuation.
Three further pairs have no final LF: `eof-twin-semicolon` retains the unfinished
owner's absorbed repair, `eof-twin-finished-semicolon` leaves an unaccepted
semicolon outside a finishable owner, and `eof-twin-open-body` preserves ordinary
repair ordering while MISSING `}` completes its body. Their sources and complete
dumps are copied verbatim from the independent **0.27.1** observations.
Observe using CLI 0.25.10 generation (ABI 14), then **0.27.1**
`ta-oracle-new --library LIB eof_twin_probe --dump2`. The strict compiled/loaded,
normal/controlled regression fails before the EOF proof exists. Disabling the
proof fails the unfinished tree; treating acceptance as failure breaks the
finishable-owner control.

`eof_owned_forest_implicit_probe` adds five independent **0.27.1** observations
to `selection.json` (CLI 0.25.10 generation, ABI 14). A damaged unfinished list
with an omitted final separator retains the EOF ERROR root. An explicit separator
and a clean omitted separator retain the ordinary enclosing root; the complete
form still parses. A repair flag alone is not enough to change EOF weighting.

The two `decision_room` families in `selection.json` pin eight-way and nested
nine-way conflicts, with omitted and damaged suffixes. Ordered live versions
share a six-entry frontier after each token boundary. A later viable suffix
cannot revive a discarded version. `decision-room-word.json` checks the same
boundary with a grammar word; `decision-room-padding.json`
distinguishes an admitted atom from padding consumed only in another mode.
All are public **0.27.1** observations, generated with CLI 0.25.10 (ABI 14).
The existing selection regression checks compiled/loaded and normal/controlled
calls. Missing compiler/runtime capacity, missing equal-forest prefix selection,
and overlapping-padding union mutants fail their respective complete dumps.
The atom-only compiler shares a lexical probe only for disjoint singleton ASCII
token languages, including a word whose entire language is one such atom.
Padding cannot consume any atom; scanners and tree-bearing extras are excluded.

`decision-room-nested-word.json` pins nine independently observed compositions.
Clone `decision_nested_room_probe` from `selection.json`, set its name to
`decision_nested_word_room_probe`, add word `identifier` with pattern `[x]`,
and replace each `head_0` through `head_2` rule with that symbol. Marker 1, 3
and 4 remain ERROR, not clean trees. The separate public
`decision_room_word_run_probe` observation clones `decision-room-word.json`'s
grammar and changes identifier to `[x]+`; its three complete dumps are
byte-identical. This second composition cannot use singleton union and keeps
runtime capacity covered. Original scratch directories are
`$TA_ORACLE_DIR/decision-{nested-word-room,room-word-run}-probe`.
Disabling the compiler word proof and runtime capacity fails the respective
whole-tree observations, with both mutations restored.

`unit-alias.json` pins unit-reduction elimination through an alias. `_eq:
alias(_eqtok, '=')` is the only use of `_eqtok`, a simple alias: the CLI
debug log has no `reduce sym:_eq`, the state after `_eqtok` shifts `num`,
and `b 2;` gets no MISSING `=`. `_coltok` also appears unaliased, so
`_colon` renames it: `reduce sym:_colon` is logged and `let b 2;` gets
MISSING `:`. Swift's `_equal_sign` is the first shape (`func a(_ i: E {`
inserts `)`, not `=`). Public **0.27.1**, CLI 0.25.10 (ABI 14); scratch
directory `/tmp/ts-scratch-eq/G`.

## Runtime and limits

`src/parse/recover.rs` contains the inferred law and candidate/tie rules;
`recover_cost.rs` is one grammar-independent loss algebra. The representative
ranking is 100 per exposed tree + full discarded byte extent + 30 per LF versus
110 for one insertion; deletion wins equality. The observations establish
inequalities, not the reference's absolute tree weight or complete cost model;
the exact LF multiplier and multi-repair interactions are still underconstrained.
There are no token-kind, field-name, or language-name recovery checks.

Search summaries contain LR states/extents/costs only. All candidates inspect
ONE shared buffer keyed by offset, lexer mode, error-vs-normal mode and scanner
snapshot; no Input is forked per trial. The winner is committed through the
normal reduction/builder path once. Bounds: 32 stack entries, 24 skipped units,
256 candidates, 6 future ordinary shifts, 192 actions per summary. A failed
continuation does not get a one-tree discount. Insertion checks the original
failing lookahead, not a different token re-lexed after a hypothetical shift.
The first locally viable missing symbol owns that slot even if its continuation
later fails (Lua's incomplete local function must not try a later missing end).
Empty external scanner fences are not skippable units. Hidden discarded tokens
retain ERROR extent but produce no visible leaves or empty ERROR wrappers.
No survivor means a finite linear tail and ERROR root, not silent success.
Adjacent committed ERRORs use an invisible arena rope, avoiding repeated copies.

`tests/parse.rs` compares all scratch/JSON dumps through compilation/parse/
dump2, then every fixture in the six malformed rows plus the referenced TOML
regressions. Original-wave tests were written before fixes but NOT run: the wave
brief forbids repository builds. Scratch generation/build/oracle observation
succeeded. Full malformed parity, frozen EOF selection (especially Lua's
half-table), long multi-repair TOML regions, and sub-1ms latency are not claimed
verified. The speed change removes per-trial Input/scanner/cache reconstruction;
no measured timing claim is made.

Continuation verification (2026-11-08): all 110 scoped engine checks pass,
including the expanded EOF regression and independent reducing-owner control.
Prefix-progress, dropped-prefix and shift-only-owner mutants fail and are
restored. Full diagnostic replay is 846/861, zero losses against 845. This does not close
the remaining correctness or public/package/native/performance gates.
