# engine-tags-v1 -- tree-sitter-tags oracle transcripts (TAGS/2)

Frozen 2026-11-06 as TAGS/1 and refrozen 2026-11-16 as TAGS/2 (every `Tag` field)
by `freeze.sh` (run from the repo root), before any engine-side run.
Oracle: `ta-tags-observer` (outside the repo: tree-sitter 0.27.1 +
tree-sitter-tags 0.27.1 used as a black-box library, pinned grammars), invoked
as `LANG PACK.scm [--locals LOCALS.scm]`. Build (in `$TA_ORACLE_DIR/ta-oracle`,
`src/bin/ta-tags-observer.rs`, the same pinned grammar sets as `ta-query-observer`):

    CARGO_TARGET_DIR=target-new cargo build --release --locked --bin ta-tags-observer
    CARGO_TARGET_DIR=target-old cargo build --release --features old --locked --bin ta-tags-observer

    target-new/release/ta-tags-observer  f1042e5bbf2763fcdf163a64e04e819b6dfd903cf93b624bfcd3eb43cafc25bf
    target-old/release/ta-tags-observer  b95242ec1415cf4628bcb5d6b2ea6a41e5db71d8061b5723b55385d4e1a64df3

2026-11-07: Bash `v1/substitution` was re-observed with the pinned oracle because
its corrected source now includes three additional valid expansion cases and
their call references. Both input/output manifest hashes were updated.

2026-11-13: TypeScript and TSX packs were extended with function, class, method,
variable, property, enum and type definitions plus call and type references;
their transcripts and MANIFEST rows were refrozen. The pinned
`typescript_v0_20_3` upstream pack is unchanged.

2026-11-16: TAGS/2. Every row now carries all eight reference `Tag` fields;
each `locals.scm` a grammar ships is passed to the oracle and pinned beside the
pack (`<spec>/locals.scm`), so the frozen output is the reference's tags *with*
locals; `focus/<spec>/` adds inputs that reach `@doc`, `#strip!`,
`#select-adjacent!`, `#is-not? local` and multi-byte `utf16_column_range`, which
the tree corpora do not. `swift` and `csharp` ship packs the reference refuses
(`@local.definition.import`, `@module`), so their transcripts are that one `E`
row: the reference produces no tags for them at all.

2026-12-15: `tsx_v0_20_3` added (its grammar now ships the upstream v0.20.3
`tags.scm`, no locals). The original observer builds were not on the freezing
host, so `target-old` was rebuilt to the same description: tree-sitter 0.27.1 +
tree-sitter-tags 0.27.1 from crates.io, TypeScript and TSX parsers compiled from
the tree-sitter-typescript v0.20.3 sources the old oracle library is built from
(`ts-oracles/sources/grammars.tar.gz`, `typescript/`; `grammar.json` SHA-256
equal to the shipped pins), binary
`05b7c94161c809213f3a62a0485e10e7cf80f553499105b262b53bbba9df307f`. Before
freezing, `freeze.sh typescript_v0_20_3 tsx typescript` with the rebuilt
observers (a `target-new` over the 0.23.2 crate) rewrote all 64 existing
transcripts of those specs (202 tag rows, focus included) and their
`MANIFEST.tsv` rows byte-identically.

2026-12-16: `css` (old pin) and `hcl` (new pin) added with their
TensorAST-authored packs, plus `focus/hcl/labels.hcl` for bare identifier
labels and comments, which the hcl tree corpus lacks. The observer was rebuilt
once more with the css 0.20.0 and hcl 1.1.0 sources linked in; it first
rewrote the 64 `typescript_v0_20_3`, `tsx` and `typescript` transcripts and
their `MANIFEST.tsv` rows byte-identically.

Later on 2026-12-16 both packs were extended from their grammars and every
`css` and `hcl` transcript was re-frozen. `focus/hcl/operations.hcl` holds
operands whose traversal the grammar attaches outside their operation;
`focus/css/names.css` holds `@namespace`, `@property` and a vendor-prefixed
`animation`. The tree corpora gained 3 `@namespace` definitions
(`css/v1/up_statements_002`) and 7 operand references (hcl).

The CSS longhand/shorthand split adds `focus/css/animation_names.css`.
A CSS-only `ta-tags-observer` rebuild (tree-sitter and tree-sitter-tags
0.27.1, parser and scanner from the pinned tree-sitter-css 0.20.0 crate)
first reproduced all 45 existing CSS transcripts byte-for-byte. Re-freezing
with the split pack leaves those transcripts unchanged. The new fixture
requires `linear` and `reverse` references in the longhand only.

2026-12-18: the shorthand list also excludes `default`, which the longhand
list already excluded. `animation_names.css` gained `animation: 1s default`
and `animation-name: default`; neither gives a reference. Re-freezing with the
rebuilt observer leaves the 45 tree-corpus CSS transcripts unchanged.

2026-12-18: `protobuf` added (`tree-sitter-proto` 0.6.1, `tree-sitter-tags`
0.27.1, `TAGS/2`): 8 transcripts across `v1` and `malformed-v1` recorded in
`MANIFEST.tsv` using `protobuf/tags.scm`.

Layout: `<spec>/tags.scm` and `<spec>/locals.scm` are the exact packs frozen (the
ones `pack_dirs()` selects for the spec's grammar); `<spec>/<suffix>/<stem>.tags`
is the transcript for `corpora/engine-<spec>-<suffix>/<stem>.<ext>` (every input
of the frozen tree corpora that has a `.ts2`, suffix `v1` or `malformed-v1`);
`focus/<spec>/` holds hand-written inputs, their transcripts and the packs they
were frozen with. `MANIFEST.tsv` records input, input/pack/transcript sha256 and
the oracle build per row.

TAGS/2:

    TAGS/2
    T <def|ref> <syntax_type_name> <id> <name_start> <name_end> <start> <end>
      <line_start> <line_end> <span_srow> <span_scol> <span_erow> <span_ecol>
      <utf16_start> <utf16_end> <docs>            one row per tag, oracle order
    E <error>                                     configuration/generation error
    H <true|false>                                whether the parse had errors

`docs` is `-` for `None`, else the string with `\` `\t` `\n` `\r` escaped.

Consumer: `crates/tensor-syntax/tests/roster.rs`
`every_tags_pack_matches_the_frozen_tags_oracle` builds
`TagsConfiguration::new(language, tags, locals)` from the frozen packs, runs
`TagsContext::generate_tags` over each input and compares TAGS/2 byte for byte,
then asserts `Tree::tags()` yields the same tag rows (one code path).
`tests/api/tags_dropin.rs` compiles a program written against the reference
signatures.

Rules, observed black-box (probe queries on the oracle, then confirmed over every
transcript here by replaying them against the oracle's own query matches):

- Captures: `name`, `doc`, `ignore`, `local.scope`, `local.definition`,
  `local.reference`, `definition.<x>`, `reference.<x>`; any other (incl. `_x`,
  bare `definition`, `local.definition.<x>`) refuses the pack:
  `E InvalidCapture("<first such name>")` for both the tags and the locals query.
- Syntax types are the role suffixes numbered in capture-declaration order; id 0
  is the first, and a placeholder uses it.
- Per match, in match order: role = last `definition.*`/`reference.*` capture,
  name = last `name` or `ignore` capture. No name, or a zero-width name: nothing.
  No role but an `ignore` capture: a placeholder entry whose `range` is
  `usize::MAX..usize::MAX` and whose line, span and utf16 fields are zero.
  Otherwise range = role node range joined with the name range.
- Entries wait in a queue ordered by name start. A new entry first emits every
  queued entry from the front whose name ends at or before its name start
  (placeholders are dropped there); an entry with the same name range as a
  queued one keeps the lower pattern index. At the end the queue is emitted in
  order, and a placeholder still queued then is emitted as
  `ref <id 0> name usize::MAX usize::MAX` (visible in five elixir transcripts).
- `span` is the name's points. `line_range` is the *trimmed* extent of the line
  the name starts on: first non-whitespace byte, through the last non-whitespace
  byte before the newline (`   foo();   ` -> `3..9`; a multi-line name still
  reports its first line only). `utf16_column_range` counts UTF-16 code units
  from that line's start to the name's start and end, so a name containing
  astral characters spans two units per code point and a multi-line name spans
  the bytes between the two offsets.
- `docs`: the pattern's `@doc` captures, in match order, joined with `\n`. Empty
  captures survive as empty strings (`#`-only lines give a trailing `\n`).
  `#strip! @cap "pattern"` deletes *every* match of the pattern from each
  capture's text (`/* acbbd */` with `bb` gives `/* acd */`); `^`/`$` are the
  text's ends, so `^/\*\s*` may consume a newline. `#strip!` on `@name` is inert
  (moonbit's `^\.` changes no name range). `#select-adjacent! @doc @anchor` keeps
  only captures whose end is at most one line above the anchor's start and never
  after it; `#set-adjacent!` (go's spelling) is inert, so go keeps detached docs.
- `#is-not? local [@capture]` (ruby) drops a match whose name (or the named
  capture's node) is a local variable: a node captured as `@local.definition`,
  or a `@local.reference` whose text resolves to a definition in its own or any
  enclosing `@local.scope`. Ruby's `local.scope-inherits false` does not gate
  this: a block inside a method still resolves that method's parameters. Without
  a locals query nothing is local. `#is? local` filters nothing.
- The cancellation flag is inert: a nonzero flag still yields every tag.
- Syntax types are numbered per configuration, so `definition.function` is id 0
  for go and id 2 for rust (two role suffixes are declared earlier there).

Known divergence at this alpha: `malformed-v1/half_call.mbt` reports `docs = |`
here where the reference has none, because our query execution captures the
leading `(comment)* @doc` inside the surrounding ERROR node and the reference's
does not (`ta-query-observer moonbit --query` on the same input). Engine-side
query capture, not a tags rule.
