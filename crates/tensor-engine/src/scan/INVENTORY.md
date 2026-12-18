# External-token scanner data: oracle observations and recipes

`scanner.json` (one per grammar under `grammars/*/`) binds every declared external
name to one data primitive. Configuration is not a claim of full-language parity.
Oracle references are pinned externally (`$TA_ORACLE_DIR/README.md`).

## Runtime laws

Each successful primitive returns a span and one bounded state effect; selection
commits only the winning effect. `selection=first` or `longest` is data; ties
retain token-array order. Error sentinels disable scanning rather than emit.
Snapshot stacks hold their first frames inline and allow `DEPTH` (1024) frames
each, refusing overflow rather than truncating. The reference keeps an external
scanner's whole state in a 1024-byte serialization buffer and every frame costs
at least one byte there, so no reference scanner nests deeper. Snapshots contain source
spans: relocating captures/tags across edits belongs to incremental reuse.

A `never` row can still serve as a valid-set marker. If the grammar also has an
internal literal, the ordinary lexer owns its bytes. Both pinned Python grammars
use this for bracket closers: an external space-skipping `}` would steal the
format-specifier token in `f"{x: }"`. Both quote openers participate in error
mode. The current pin can emit indent and dedent there, but not an ordinary
statement newline; padding at the end remains EOF.

Root `neutral_checkpoint: true` retains checkpoint presence after a successful
external even when its payload is neutral. Default false makes neutral payloads
empty. This is scanner state data, not a recovery preference: snapshot equality,
hashing and compiled/loaded behavior preserve the distinction. Failed or
discarded observations never initialize the committed scanner.

Root `missing_stateless: true` keeps the scanner state unchanged across a
synthesized `MISSING` external. The reference builds a missing leaf without
running the scanner, so it carries no external scanner state and the next token
is scanned from the last real one's state. Default false applies the closer's
source-independent effect (`missing` below). It is bit 1 of the checkpoint flags
word; older readers reject it. HCL needs it: its scanner serializes one context
stack (quoted template, interpolation, directive, heredoc) that only scanned
tokens push and pop, and a popped stack would let an inserted directive closer
relex `;}` as template text.

Quote and interpolation openers that share a punctuation row push one frame
each and their closers pop one, so the stack tracks depth, not context type.
Heredoc labels live in a separate FIFO pending queue, so the scanner does not
keep their order relative to punctuation frames. A heredoc opened inside an
interpolation inside another heredoc's body therefore cannot be read the way a
reference scanner with one ordered context stack reads it. Reference scanners
also differ on such a heredoc: some read it before the enclosing body ends,
others queue it after. Closing this gap needs one ordered context stack and a
data flag for nest-or-queue, not a per-grammar rule. Recovery rows stay per-row
data: a grammar may admit a quote opener in error mode without its other
punctuation rows.

Any entry may set `recovery: true`: the row answers in the error lexing mode.
The reference lexes ERROR with every external valid, so the answer is the
scanner's own and is per-row data (no grammar property predicts it). Only
`recovery` rows (and counted-quote rows) run there, each evaluating guards and EOF
externals against the all-valid set; sibling rows of the same external stay out,
and a sentinel does not refuse them.

A row may set `context.unconditional: true` to participate even when its
external is absent from the parser valid set. Guards still see the original
valid set, and the primitive must match normally; `recovery` remains independent.
Such rows also prevent eager parser reductions from bypassing scanner state.
Python EOF dedents after a recovered indent require this capability, not a
post-parse indentation-based tree rewrite. The context wire flag is bit 2;
older files leave it clear.

A row may set `peek: true`: its `skip` only looks ahead, so a zero-width
answer reports the *unskipped* cursor, and the row answers at most once per
(cursor, row). Absent, a zero-width answer sits after the skipped trivia, like any
other token; the primitive kind decides nothing. The language file carries it
as bit 2 of the row's skip byte, clear in older files, so an image written
before this datum must be rebuilt for any grammar that declares it. See
"Zero-width position" below for the per-row decisions.

Entries may also control `ScanState::hold` declaratively with `hold: true`
(`HoldAction::Arm`, absorbing one following line break across `hold_comments`)
or `clear_hold: true` (`HoldAction::Clear`, clearing any armed hold in skip-byte
bit 3); combining both on one row is rejected at compile and load time.

First-stop lookahead is raw-byte and bounded by source length; it never skips
quotes/comments or consumes its examined suffix. Optional `nest` byte pairs
bracket it: stops are inert inside a bracket and an unopened closer rejects
(Haskell `_cond_context`: `f :: (A w, B w) => w`). `indent` supplies a
nonzero tab width to cross rejected line breaks only onto more-indented nonblank
lines, relative to the probe's original physical line. `accept_prefixes` and
`stop_prefixes` declare literal boundaries outside brackets; accepting prefixes
are checked first, then rejecting prefixes, then single-byte stops. This lets
`=>` accept while `=` and a following declaration body stop the probe. All
scanned bytes remain caller-budgeted; the settings roundtrip in language files
and participate in prepared identity. An unset extension leaves old files intact.

`ScanState::fingerprint` and `equivalent` read the same list: every active stack
slice and every scalar. `missing(config, state, symbol)` applies only
source-independent effects of an inserted external closer/punctuation token, so
recovery does not leave newline suppression stuck after a synthesized closer.

## Position origins

`scan_with_origin(..., PositionOrigin { byte, row, column })` receives the physical
point of the current projected range. Layout seeds its initial column from the
origin, then counts included bytes and resets on LF. The two Python `--tree-ranges`
observations are deliberately different: `[0,5)+[10,14)` on `if x:\n    y\nz\n`
puts y in the suite, but `[0,6)+[10,14)` gives an empty suite and a standalone y.
A later range's declared column must NOT be reapplied after the scanner has
counted a physical LF.

## Oracle observations

Inputs embedded in `tests/scan.rs` have literal observed complete dumps.

* Lua `return [==[ ]] ]==]`: open 7..11, content 11..15, close 15..19;
  `return [[]]` has required content 9..9. `--[=[ x ]==] y ]=]` is one comment.
* TOML `x = """a""b"""`: short quote run is content, full string ends at 14.
  `x=1\ny=2\n` has pair spans 0..3 and 4..7: boundary looks ahead at newline.
  `x = 1  \n` pair ends at 7, including horizontal space but not newline.
* HTML `<ul><li>a<li>b</ul>` implicitly closes each list item without consuming
  the next `<`. `<script>x < y; </SCRIPT>` raw text preserves `<` and closes
  case-insensitively. `</scriptx>` still stops raw text at its prefix (then errors).
  `<br>` is clean; `<p>x` is erroneous at EOF: never synthesize all missing tags.
  `<input></input>` remains one element with an explicit end tag (void does
  not override a matching closer). The implicit row's optional `names` list
  distinguishes exact names from the shared class of unlisted names. An
  unmatched end tag stays within the open element if it reaches neither an
  exact ancestor nor an open name in that class. An implicit unwind pops one
  frame without consuming the closer. Opening names require the physical
  opener before their padding. Recovery can return to the open child
  on the scanner's EOF close after skipping a nameless closer. `<br>x` keeps
  its text child until EOF. `rb`, `rt`, `rp` cross-close one another; `rtc` does
  not participate. `td`/`th` close on `tr` but not on `tbody`. `colgroup` permits
  only `col` as a child start tag; other named starts close it. A document-level
  closer `</x>` is raw ERROR text.
* R `x <- r"--(a )-" b)--"`: content 10..17, close 17..21. `x<-r"()"`
  has no content node (unlike Lua's mandatory empty content). `x[[1]]` uses the
  two-byte bracket tokens. Newline-before-else joins only inside braces.
* Python `if x:\n    y\nz\n`: block 10..11, no trailing newline in its span.
  `f"{{x}} {a}"`: start 0..2, doubled-brace escapes 2..4 and 5..7,
  interpolation 8..11, end 11..12. `r"a\\b"` retains its backslash content.
  Single-line quotes treat `\r` as ordinary content, consume a leading `\n`
  when no content precedes it (`"\nxyz"`, `f"{a}\nxyz"`), and decline without
  emitting zero-width content or popping `strings` on `\n` after content.
  Outside a quote body/closer state, `inside_interpolated_quote` suppresses
  non-EOF dedents (never indents or newlines) until any quote closes or a
  non-interpolating quote opens; open quote bodies never retry after grammar separators.
  Before EOF, `after_exhausted_quote` permits a declared unconditional `peek` `Dedent` (`< EXPLICIT`) when an exhausted quote frame is non-interpolating and `inside_interpolated_quote` is clear.
* CSS `a b{}` has a hidden boundary, not an operator child; `a :hover b:hover`
  demonstrates whitespace precedence before a contextual colon.
  `::slotted(button) {}` emits the internal anonymous `::`, never external `:`.
  `a:hover {}` and `a { b:hover {} }` choose selector colons; `a { color: red }`
  and `a { b:c(d); }` choose declaration colons. The first raw `{`, `;`, `}` or
  EOF decides: `a:b(";"){}` rejects external `:`, while `a:b/*{*/;}` accepts it.
  Quotes/comments/escapes do not protect a terminator. Descendants start with
  ASCII letters, `-`, `.`, `#`, `[`, `:`, `*`, not `_`, digits, non-ASCII or `|`.
  A descendant `:` rejects following whitespace and shares the first-stop
  classifier (except `::`); `a :b; c{}` is a declaration, `a |b{}` a namespace.
  When descendant is valid, a colon cannot jump over whitespace and bypass it.
* JavaScript: `` ` hi ${x} tail ` `` preserves spaces in fragments;
  `a?.3:4` uses ternary `?`, `a?.b` uses optional-chain, `a??b` nullish-coalesces.
  `<!--x` and `-->x` are comments at statement start, including after `x;`, but
  `x<!--x` and `x\n<!--x` continue a relational expression. `x\n-->x` breaks first.
  `a\nb`, `a\n++b`, `a\n!b` break; `a\n+b`, `a\n!=b`, `a\nin b`,
  `a\ninstanceof b`, `a\n(b)`, `a\n[b]`, and a following template continue
  (modern pins only; the v0.20.x pins break there).
  `a\n/*x*/b` breaks but `a\n/*x*/+b` continues; `a/*\n*/b` is erroneous.
  The oracle even attaches `return\n+x`, so ECMAScript folklore is not substituted
  for pinned observations. JSX spaces-only text is retained, newline-only blank
  runs are suppressed; `&`, braces and angle brackets stop text. Regex bracket
  classes and escapes come from the existing immediate grammar token automata.
* MoonBit multiline resets are guarded by the valid external set: consume a
  newline before `#|` or `$|` only when a fragment is currently accepted. After
  a completed pipe expression the newline must remain available to the automatic
  semicolon. `fn init {\n#| a\n|> f\n#| b\n}\n` has two body expressions;
  `tests/scan.rs::multiline_reset_does_not_consume_a_statement_boundary` pins the
  complete oracle dump. This uses the shared `guard.if_valid` capability.
* Explicit layout delimiters (`literal` rows with `stack: "layout_push"` /
  `"layout_pop"`) share `ScanState::indents` with `open`/`align`/`offside`/
  `frame`/`unframe`. `layout_push` opens an explicit layout block (`EXPLICIT`)
  once an outer layout block is open, `layout_pop` matches only when `EXPLICIT`
  is innermost, `align` and `offside` require an implicit column (`< EXPLICIT`),
  `close` pops implicit or explicit blocks when unframed, and `close_framed`
  closes implicit blocks inside an enclosing bracket frame or explicit block.
* Python has no general bracket-depth tracking because its opening delimiters are
  internal tokens: valid LR flags suppress newline scans inside bracket contexts.
* Perl `s` at physical EOF emits ordinary zero-width start, separator and end
  delimiter nodes, as do its empty-delimiter operator siblings. `s/foo/` instead
  remains erroneous: a real unfinished delimiter cannot borrow that empty end.

## Zero-width position

A row's `skip` normally moves the token start, so an answer that consumes
nothing sits after the trivia. A row whose skip only looks ahead declares
`peek` and reports the unskipped cursor instead. That is one row datum,
declared per row from black-box observation. No rule reads the primitive kind;
PHP `_eof` (an `eof` row) peeks while Perl's `_automatic_semicolon` (also
`eof`) does not. Every nullable `pattern` row peeks (an empty answer is a pure
observation of its guards), except scala `_outdent`, whose `lead` and layout
context already fix its position and repetition.

Two kinds of evidence, both from outside this engine: a frozen `--dump2` span
(`$TA_ORACLE_DIR`, source on stdin) when a node carries the answer, and
the parity corpus (`corpora/`, frozen `.ts2` beside each input) when only the
whole tree does. The corpus floors are the tiebreaker for a row no single dump
separates.

| Row | Evidence | Decision |
|---|---|---|
| php `_eof` (`eof`, skip space) | `<?php echo 1; ?>\n` -> `text_interpolation` 14..16, `program` 0..17 | `peek` |
| perl[49] `_automatic_semicolon` (`eof`, skip space) | `for ($i=0,$j=0; $j<4; $j++) { }\n` -> `block` 28..32, `}` 30..31 | default: owns the trailing break |
| nullable `pattern` rows: perl[51] and php[1] `_automatic_semicolon`, haskell `_cond_*`, c_sharp[0] `;?`, bash `_empty_value`/`_concat`, perl pod/data, rust `_line_doc_content`, scala string middles | php `<?php f($x) ?>` -> `expression_statement` 6..11; the parity floor was measured with every such row on the unskipped cursor | `peek` |
| every other row (yaml `_eof`, scala `_outdent` `eof`, toml/ruby/r/bash `line_end`, css/elixir/scala `boundary`, layout rows) | the parity floor was measured with these rows on the skipped end | default |

Counter-evidence for a universal "zero width reports the unskipped cursor" law:
with every row defaulting to it, the parity sweep regressed haskell 0/15,
yaml 3/15, scala 6/15, elixir 1/15, html 14/22 and perl 15/18, and haskell
and haskell `perf_10k.hs` stopped terminating within the sweep's 8 s limit.

The same datum governs every other row that can answer zero-width after a
skipped run: `region` `empty_open`/`empty_boundary` (perl, ruby), `delimiter` content or
close at EOF (perl `s///` emits zero-width `start_delimiter`,
`separator_delimiter` and `end_delimiter` at the same byte; `corpora/engine-recovery-v1/empty-region.ts2`),
`layout` rows that report an indent change without
consuming, and `until` with `empty`. These rows default to the skipped end; a parity
difference names the exact row to mark `peek`. The zero-width delimiter nodes observed so far sit at EOF with
no skipped trivia (`s` at 1, `x = s` at 7), so both sides are the same byte there.

Repeat refusal is per (cursor, row), not per cursor: several `peek` rows
can answer at one cursor (bash `_concat`), so `ScanState::borrowed` holds a
bounded set of that cursor's answers, included in snapshot equality, hashing and
`live()`.

## The scanner's own end verdict (`eof_exhausted`)

`eof` answers only at the last byte. `eof_exhausted` is the row datum for a
scanner that reports its own end token *before* the last byte, which the
reference does when nothing else can be lexed at the position and ordinary
content still follows: yaml 0.7.2 `plugins: [a, b\nmode: read\n` logs
`detect_error lookahead:_eof`, the same bytes against 0.5.0 log
`lookahead:end`. A document that only ends keeps the builtin end (same input
with nothing after the break: `lookahead:end`), so the datum requires trailing
non-trivia content. The row is asked only on an exhausted request: the
scanner is consulted after both the normal row set and the internal lexer found
nothing, with every external valid (the reference's error lexing mode) and no
mode row list. Only `eof_exhausted` rows answer this request. Ordinary
token selection has already exhausted its candidates at that cursor.

Without the datum an exhausted request yields nothing, which is what keeps the
0.5.0 pin on its own early-halt behaviour (`recover_eof`, no pop).

## Recipe glossary


* `pattern` is a prefix-anchored DFA compiled by the regex/NFA/DFA compiler
  (`query::text::compile`). It uses the same transition/accept accessors as the
  internal lexer, including packed language files. `indented` uses a per-line
  pattern and continues over any number of more-indented physical lines; blank
  lines do not impose a fixed lookahead count. The enclosing layout stack supplies
  the indentation threshold. With `repeat_boundary`, a continuation line can
  include all but the last byte of an unmatched run of two or more delimiters.
  The delimiter is specified by the grammar as a nonblank byte.
* `balanced` consumes a prefix/run with configured opening/closing pairs, stops
  and escape byte. It uses a bounded local closer stack, not a regex nesting
  approximation. Shell regex and case-pattern spans use this recipe.
* `delimiter` groups are the one opener/body/closer span: opener = prefix, a
  counted marker run or a captured name (a byte class with a length bound), and
  a pair-open byte; closer = pair-close byte, same count/name, prefix tail.
  Phases open/content/close (stack frame) and `whole` (one token, for block
  comments). Body policy: escape byte, self-nesting, a unit bound, EOF policy,
  and `skips` (other groups jumped over whole: OCaml strings/chars/`{id|..|id}`
  inside `(* *)`). `bare` leaves pair bytes to the grammar (C++ `R"d(..)d"`),
  `peek_tail` requires but does not consume the tail (OCaml `|id` before `}`).
  Content with no frame of its group ends at the group's first closer (Rust
  `/* */` body, C++ raw strings without a name).
* `region` handles quoted, percent-delimited and whitespace-separated regions.
  Data supplies prefixes, allowed bare quotes, paired delimiters, raw/word flags,
  interpolation stop prefixes, escape byte, close suffixes, and rejected dynamic
  delimiter bytes. Separators between word-array elements stay in the grammar.
  `eof_fails`: a nonempty run reaching EOF is no token (Ruby, not Perl).
  `empty_open` explicitly pushes an empty frame at physical EOF only;
  `empty_boundary` preserves it and `close` pops it, both at EOF only.
  These are ordinary tokens, not recovery insertions. Real delimiter frames
  never acquire empty closing behavior. Selection and refusal use the ordinary
  transactional effect path and the existing stack bound.
* `heredoc` queues pending source-span names FIFO. Open/begin/content/whole/plain/
  close are separate phases. `name_class` selects a byte class for bare labels;
  `empty_name` permits an empty label before a source byte, never at EOF.
  `context.pending_heredoc` gates a row on queue presence, including in error mode.
  An empty label can advance the scanner snapshot without consuming input.
  Data supplies prefix, quote/raw-quote policy, the
  label escape byte, end followers, indentation modifiers (pairs of byte and
  policy 0/1/2/3), interpolation boundaries, and whether leading/trailing line breaks
  belong to the grammar. `end_at_label: true` allows any byte after a complete
  line-leading label and leaves that byte to the caller. Ruby uses
  `end_eof: false` to keep a label at EOF as content. `end_owns_indent: true`
  starts the end token at its line start (Perl `<<~`). `literal_indent_stops`
  keeps a stop that opens an indented
  line inside the body (`cat <<E` then `  ${v} y`); column 0 and a stop after a
  content byte still split. A separate whole token is the uninterpolated body.
* `block` consumes a marked indentation header and its content,
  stopping before a sibling's separating LF. `context` predicates distinguish
  same-row, newly indented, aligned, or column-zero entries, with push/pop effects.
* `guard.no_indented_continuation` tests the first content line after a match
  followed by a line break. The row declines if that line is deeper than the
  line on which the match began. Blank lines and lines beginning with the
  configured `comment` prefix are skipped. Optional `tab` defaults to eight.
  The guard leaves the matched span and scanner snapshot intact.
* Suffix guards `followed_by`, `not_followed_by`, and `except_followed_by`
  match a configured prefix. An empty prefix matches only physical EOF.
  An introducer can require an adjacent name byte by rejecting EOF and the
  delimiters of its name. `eof` and `adjacent` are explicit zero-width predicates. The latter
  requires a following byte, never EOF. A zero-width answer of a `peek` row
  reports the unskipped cursor while its guards stay on the skipped one (see
  "Zero-width position"): PHP `<?php echo 1; ?>\n` closes `text_interpolation`
  at the `?>` end (16), while Perl's `eof` row keeps `block` 28..32. An empty
  `peek` match makes no progress, so such a row answers only once per
  (cursor, row); the repeat is refused and the caller falls back to internal
  lexing (see `borrow.rs`).
* `lead` is a regex consumed after `skip` that stays out of the token (skipping
  after consuming moves the token start). An empty primitive result cannot undo
  that consumed prefix: its start/end stay at or after the lead's end.
  `until` may name an `eof_external`: a run
  reaching EOF before any stop is that token where it is valid, and no token
  otherwise; it can suppress runs containing only whitespace and a newline.
  `terminator` accepts continuation byte/prefix/whole-word sets, newline exceptions
  and configured comment pairs; lookahead through comments does not count a
  block-comment newline as layout.
