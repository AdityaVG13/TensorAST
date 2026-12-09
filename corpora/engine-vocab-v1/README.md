# Caller-observable vocabulary oracle, version 1

Test-only observations; never compiler input. The engine derives every entry
from grammar data. Runtime oracle: tree-sitter **0.27.1**, language bindings
**0.1.9**. Harness: `$TA_ORACLE_DIR/ta-oracle` (outside this repo).
No runtime, generator, scanner or generated parser implementation source was read.

## Pins

| File | Binary | Grammar pin |
| --- | --- | --- |
| json.tsv | old | v0.20.2, c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2 |
| toml.tsv | old | v0.5.1, 474fbbec27e27d76b45aeaf9191e8acb13a699e2 |
| css.tsv | old | v0.20.0, 98c7b3dceb24f1ee17f1322f3947e55638251c37 |
| html.tsv | old | v0.20.1, 74cab04e10b71811a32dfdde10fd0162d55c54cc |
| lua.tsv | new | 0.5.0 |
| r.tsv | new | 1.3.0 |
| go.tsv | new | 0.25.0 |
| python.tsv | new | 0.25.0 |
| javascript.tsv | new | 0.25.0 |

Grammar provenance/hashes: `../../grammars/README.md`.

There are 40 grammar/schema TSV fixtures outside `probes/`; nested paths identify alternate pins and modes. The harness discovers these files rather than assigning rows by language in the engine. Earlier vocabulary freeze observations record the prior reference run and tool hashes, not a new run on all 40. Re-observe to scratch and compare; never overwrite expected data from product output.

`roster.supertypes` records the 40 recipe pins through the public 0.27.1 `ts_language_supertypes` and `ts_language_subtypes` calls. Per catalog name, `S` precedes the ordered supertype IDs, then each ID precedes its ordered direct subtype IDs. The blank list for ABI 13/14 is independent of individual node-kind flags. No row is compiler input.

## Reproduce

Build only outside TensorAST, in the harness directory:

```sh
cargo build --release --offline
cp target/release/ta-oracle ../ta-oracle-new
cargo build --release --offline --features old
cp target/release/ta-oracle ../ta-oracle-old
```

From the repository root, freeze each row above with:

```sh
$TA_ORACLE_DIR/ta-oracle-old --symbols json > corpora/engine-vocab-v1/json.tsv
$TA_ORACLE_DIR/ta-oracle-old --symbols toml > corpora/engine-vocab-v1/toml.tsv
$TA_ORACLE_DIR/ta-oracle-old --symbols css > corpora/engine-vocab-v1/css.tsv
$TA_ORACLE_DIR/ta-oracle-old --symbols html > corpora/engine-vocab-v1/html.tsv
$TA_ORACLE_DIR/ta-oracle-new --symbols lua > corpora/engine-vocab-v1/lua.tsv
$TA_ORACLE_DIR/ta-oracle-new --symbols r > corpora/engine-vocab-v1/r.tsv
$TA_ORACLE_DIR/ta-oracle-new --symbols go > corpora/engine-vocab-v1/go.tsv
$TA_ORACLE_DIR/ta-oracle-new --symbols python > corpora/engine-vocab-v1/python.tsv
$TA_ORACLE_DIR/ta-oracle-new --symbols javascript > corpora/engine-vocab-v1/javascript.tsv
```

`TA-VOCAB/1` begins each TSV. `C symbol_count field_count` excludes special
ERROR and the unused field 0. `S id name named visible supertype` includes every
id (including hidden symbols and helper names). `F id name` lists all fields.
`E 65535 ERROR named visible supertype` observes the out-of-table ERROR symbol.
Names escape backslash, tab, LF and CR as `\\`, `\t`, `\n`, `\r`.
Booleans are 0/1. The public Language API, not node-types.json, supplies all rows.

## Scratch probes

`probes/` holds our own grammar descriptions and complete oracle tables.
The black-box CLI is tree-sitter **0.25.10** (da6fe9beb4f7f67beb75914ca8e0d48ae48d6406).
For a probe named NAME in a scratch directory with `src/grammar.json`:

```sh
$TA_ORACLE_DIR/tree-sitter-cli generate src/grammar.json
$TA_ORACLE_DIR/tree-sitter-cli build -o /private/tmp/probe.dylib
$TA_ORACLE_DIR/ta-oracle-new --symbols-library /private/tmp/probe.dylib NAME
```

`word-token-order` pins word-aware pruning before token numbering. The same
probe built with CLI 0.20.8 retains unreachable `>` before `!`; CLI 0.24.7
and 0.25.10 remove the unreachable rule before assigning ids. The modern
fixture was observed through the 0.27.1 runtime. Pre-schema descriptions retain
the older ordering. The test fails with word-aware pruning disabled.

The CLI compiles its output without us opening it. Probes with externals use our
own no-op scanner (always returns false); it cannot affect vocabulary. Aliases
probe pins simple/global renaming, non-simple aliases, existing-id reuse, and
anonymous/named aliases with the same spelling. Supertype probe additionally
observed `--library ... NAME --lookups`: a supertype is hidden/unnamed in metadata
but resolves through the **named** kind lookup; ordinary hidden symbols do not.
Shared-lexical probe pins duplicate lexical rule wrappers and unused externals.
Repeats probe pins anonymous/named duplicate names, globally aliased hidden
rules, external/internal identity, and sharing identical REPEAT/REPEAT1 helpers
under their first name. Aliased-supertype pins replacement of all supertype
metadata by a simple alias. Unused-duplicate pins pruning before lexical
promotion and outer-alias-wins nesting. Nested-fields pins outer-field-wins at
the same step and omission of fields on BLANK/unreachable productions; its
`x;` dump is frozen too (`printf 'x;' | ... --library ... e5_fields --dump2`).
