# Engine grammar specifications (oracle-matched pins)

These are unmodified specification data, not parser implementations. Each
`<lang>/grammar.json` was copied byte-for-byte from `src/` under the origin
below. The `node-types.json` copies were removed on 2026-11-16 because nothing
reads them; their recorded hashes and line counts below remain as provenance.
Rule order and whitespace are intentionally kept.
No `parser.c`, `scanner.c`, runtime, or generator source is vendored or consulted.
`scanner.json` belongs to the independent shared-scanner lane.

Origins use `D = $TA_ORACLE_DIR/` and
`R = $CARGO_HOME/registry/src/.../`.
Use each recipe’s license input and the [third-party notice table](../THIRD-PARTY-GRAMMARS.md) for redistribution. Licenses differ by upstream package; not all archives include a license text.
The W2 additions below use the exact parser packages already linked into the
oracle binaries; TSX is a TypeScript variant, not another language family.

| Language | Version / commit | Origin directory (append `src/grammar.json` or `src/node-types.json`) | Oracle | License origin |
|---|---|---|---|---|
| json | v0.20.2 / c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2 | D/tree-sitter-json-c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2/ | ta-oracle-old | origin/LICENSE |
| lua | 0.5.0 | D/tree-sitter-lua-0.5.0/ | ta-oracle-new | upstream 10fe0054734eec83049514ea2e718b2a56acd0c9/LICENSE.md (see below) |
| toml | v0.5.1 / 474fbbec27e27d76b45aeaf9191e8acb13a699e2 | D/tree-sitter-toml-474fbbec27e27d76b45aeaf9191e8acb13a699e2/ | ta-oracle-old | origin/LICENSE |
| css | v0.20.0 / 98c7b3dceb24f1ee17f1322f3947e55638251c37 | D/tree-sitter-css-98c7b3dceb24f1ee17f1322f3947e55638251c37/ | ta-oracle-old | origin/LICENSE |
| html | v0.20.1 / 74cab04e10b71811a32dfdde10fd0162d55c54cc | D/tree-sitter-html-74cab04e10b71811a32dfdde10fd0162d55c54cc/ | ta-oracle-old | origin/LICENSE |
| r | 1.3.0 | D/tree-sitter-r-1.3.0/ | ta-oracle-new | origin/LICENSE |
| hcl | 1.1.0 | tree-sitter-hcl 1.1.0 crate (`src/`) | ta-oracle-new `--library libhcl110.dylib` | crate root/LICENSE (Apache-2.0) |
| go | 0.25.0 | R/tree-sitter-go-0.25.0/ | ta-oracle-new | origin/LICENSE |
| python | 0.25.0 | R/tree-sitter-python-0.25.0/ | ta-oracle-new | origin/LICENSE |
| javascript | 0.25.0 | R/tree-sitter-javascript-0.25.0/ | ta-oracle-new | origin/LICENSE |
| c | 0.24.2 | R/tree-sitter-c-0.24.2/ | ta-oracle-new | origin/LICENSE |
| rust | 0.24.2 | R/tree-sitter-rust-0.24.2/ | ta-oracle-new | origin/LICENSE |
| typescript | 0.23.2 | R/tree-sitter-typescript-0.23.2/typescript/ | ta-oracle-new | upstream tree-sitter/tree-sitter-typescript v0.23.2/LICENSE |
| tsx | 0.23.2 | R/tree-sitter-typescript-0.23.2/tsx/ | ta-oracle-new | same TypeScript notice |
| bash | 0.25.1 | D/tree-sitter-bash-0.25.1/ | ta-oracle-new | origin/LICENSE |
| java | 0.23.5 | R/tree-sitter-java-0.23.5/ | ta-oracle-new | upstream tree-sitter/tree-sitter-java v0.23.5/LICENSE |
| ruby | 0.23.1 | R/tree-sitter-ruby-0.23.1/ | ta-oracle-new | upstream tree-sitter/tree-sitter-ruby v0.23.1/LICENSE |
| php | 0.25.1 (LANGUAGE_PHP, mixed-document mode) | R/tree-sitter-php-0.25.1/php/ | ta-oracle-new | package root/LICENSE |
| cpp | 0.23.4 | R/tree-sitter-cpp-0.23.4/ | ta-oracle-new | upstream tree-sitter/tree-sitter-cpp v0.23.4/LICENSE |
| yaml | 0.7.2 | tree-sitter-yaml 0.7.2 crate (`src/`) | ta-oracle-new `--library libyaml072.dylib` | crate root/LICENSE |
| yaml_v0_5_0 | v0.5.0 / 6129a83eeec7d6070b1c0567ec7ce3509ead607c | D/tree-sitter-yaml-6129a83eeec7d6070b1c0567ec7ce3509ead607c/ | ta-oracle-old | origin/LICENSE |
| zig | 1.1.2 | D/tree-sitter-zig-1.1.2/ | ta-oracle-new | upstream tree-sitter-grammars/tree-sitter-zig v1.1.2/LICENSE |

The Lua crate omits its license file. Its MIT notice (Munif Tanjim, 2021) was
extracted **alone** from
`D/tree-sitter-lua-10fe0054734eec83049514ea2e718b2a56acd0c9-corpus.tar.gz`,
member `tree-sitter-lua-10fe0054734eec83049514ea2e718b2a56acd0c9/LICENSE.md`.
The frozen Lua corpus README records that this upstream tag's grammar is
byte-identical to the oracle crate's grammar.

## SHA-256 (exact file bytes)

| Language | grammar.json | node-types.json |
|---|---|---|
| json | fd9dc11a4c1a232267afb6227b5ca1e07c1c7f85ef0c5b37f7e9fa47f7e01624 | 09ea9e736adf43dae421d40ab8184596b1903c2b07760114477e83aaa99c344c |
| lua | 016172714e10e7b5a3b25433cfd2a9626c983c6ede228fcc8301537da516e462 | 12ea1259c9e644754a13068eafd6160a9c5561c7a69e9cb9c8cd6c968b5e09fc |
| toml | e88dd504146ca9726644f9bfe34d68d9a47b4d2ad54358670ca349dbf46958e1 | bf44d4cd7ff142dc9312cc60a3b73e5cab845efa100060a9df2b22106100d8cc |
| css | f62b6b06922668bb8449806bb529f1c372dcf02c55f73940eafaece69c929fbe | 0d5c54102b36c6ed152a82832109112ba5f9b21d979011808e879c0fe814ee90 |
| html | aa7365a7632b2a161b2ccecd6ff232069cfd888153f05c37c0fd3cd80849c7c2 | ccb71799bc6efab76f74004a19cb47a76dbedb08e6e46bb18f149e1a7ce62dc2 |
| r | 90a92dc73949699d60c0dc29add88c8158411d36a11c0fadada07d96764a30b1 | 94d900768d13cfc5daa8eefa829c297c1bc0c09582574f381f9ff8a6c5103062 |
| go | 0dcc665aa521a1b73a200be13b4e376780cca037d764a165f12864babfe28000 | 8d77e723df0f0dfccb66d4571a5c3c17ecfb6c90959044c0992146b21f383bff |
| python | 2adc15e78f4dae293e85de1517c45bcee2f8b075fa30a083c658925b944afec4 | a2456847bea3adff5b2222b2f7b03a870159470d8908622204e6eb29ee2fe45e |
| javascript | 7d9364b824be9250ba023065784550475d277b9dc9a7d20f9bebe9e471c908c3 | 188a8baa97018edaf63bf7ece372c07bc0d74d1301004bc8f211eb7dee5a6e70 |
| c | d0bc53bfd8e9eff4d5e0c3ca2c8049bec2caa8a15f119807de68fd527f172368 | 23e819ef1eefd357bb6eba844f47f8492f6a88da3e5046b06ec4acd4da8a9fd6 |
| rust | b0f58f41f5461fa141bb98d81fe8abece3056cff979c4068a2e6cddee5aa0663 | 4b73a1248978340336100db455bf0731c23f9190568c9ae62265fa4a80a327d5 |
| typescript | 99dc4b95424dff47c89acb50d5d3f25b081b07eaff43994b7881dccd4186b214 | c790a733fc756b54d4e54dceeb7d2d51e40d8b57136e70277753a75804cce3e3 |
| tsx | f98a7830b67be266c9e9effb673a5fc154ad6aa26f87f7c6d4a9191e09d8b357 | 78b5789145286799a27a0a7ecc36cc1bcb151f94ec7fa631b248459867010c8c |
| bash | 6c14f325170826cbc6c523ff5c2aeaa46f24bbff3a6e5eadb4533d9838fe3d81 | b644629f7f9460cb0af080cb88f3bef898e6c47b6f8a76ed512b67ae16ef5ac5 |
| java | 47ca521cd7a888d671d9f26301e8697fa686e04912032e959d242b5f25877eb6 | 19c46facc653381c337ff6cad75dd8b052524179a366c80825d6d0010520eef2 |
| ruby | ff0a0ab48788daea51cb418d9cfc14086dfcad50ac10e4981776be8b4d9296ab | 9683f80e7be3dd93f1d6f575800de3f3445cda8af1f313f1f80003229c328e8b |
| php | 605061f232135ae8622a64abdd716b67df2c36a50f52089e46fccb2c0af82736 | 45fddbaad542a86cf413ca204bb232ea4478f8d634dc3beac4b2c8d837ce49ff |
| cpp | c0a93751d708440bb2c1929d738a5b03c4b835f61e5aeb580d0af269faf68f8d | fdfd4b1f3dca1516616a1eb615bb6c1ad3082b8937ad21070d0def5dcfe7e535 |
| yaml | a2c03fcc9bd9b7843780854f5e8264c9d465a34172b530d9511d6e89c5d2630e | 1238b6c89fc6afb9723b6463a365843aa87e478025490660e5acfc9adaaf809b |
| yaml_v0_5_0 | 6746b39a47439ebb0411c1e70da326a608fe34e9d11d783cf6a404cd75c5e651 | 93373f7be5e500b1fcea0e52e51af1bb0d8fc37a3dadc80ccc776e885ab11de7 |
| hcl | 058d12ff07abbbc27ff368e84249254b2aeacdf7d4830a0a7132fb7437f7f7bc | d86638c95d20335b960abb62f6758ab53f78fd0efbe4b6669473b5a20dfd1fb5 |
| zig | 83b0b4f6a58d5803aa4be2fdc4eeeecab8cbd5724543239e23ad06fc9abfafde | dd85513d4bf1b5f03fe6404376162b66924ee23c8b6d5a18e20d9360000be4d0 |

## Pin confirmation and corpora

`D/README.md` identifies the exact A/new and B/old versions above; both binaries'
`--list` outputs confirm language availability. New fixture dumps were obtained
with the matching binary's `LANG --batch2 DIR EXT`, and independently compared
to its `LANG --dump2` output for every input. The runtime is tree-sitter 0.27.1.
Oracle binary SHA-256 at corpus creation (before E5's observation-mode rebuild):

- new: `8d33ffcf4265ba85de687deadc45e55269c19e1f400352ac38292f2a6e6479c4`
- old: `cc447889ec046b0467a02f23b517b3cb050a6b189846327aa0d6b0041983543c`

| Language | Corpus | Inputs | Pin evidence |
|---|---|---:|---|
| json | corpora/engine-json-v1 | 9 | B v0.20.2; six upstream input sections + three handwritten |
| lua | corpora/kernel-lua-probes-v1 | 76 | existing README: A 0.5.0, upstream tag byte-identical to crate |
| toml | corpora/kernel-toml-probes-v1 | 154 | existing README: B v0.5.1, exact 474fbbec commit |
| css | corpora/engine-css-v1 | 38 | B v0.20.0; 35 upstream input sections + three handwritten |
| html | corpora/engine-html-v1 | 22 | B v0.20.1; 19 upstream input sections + three handwritten |
| r | corpora/engine-r-v1 | 6 | A 1.3.0; local crate has no test/corpus; handwritten ordinary source |
| go | corpora/kernel-go-heldout-v1 | 40 | every existing .ts2 equals A 0.25.0 oracle output |
| python | corpora/kernel-python-heldout-v1 | 40 | every existing .ts2 equals A 0.25.0 oracle output (.py and .pyi) |
| javascript | corpora/kernel-js-heldout-v1 | 41 | every existing .ts2 equals A 0.25.0 oracle output (.js and .jsx) |

The three heldout directories have MANIFEST.tsv but no README; pin identity was
therefore checked directly on **all** frozen dumps (40/40, 40/40, 41/41), without
changing them. No replacement engine corpora are needed for those matching pins.
Original engine corpora are clean. Reused Lua/TOML probes retain their existing
mixed populations: Lua 75 clean + 1 malformed; TOML 141 clean + 13 malformed.
Their aggregate rows and ratcheted floors remain unchanged.

## W2 editor corpus expansion

Each of the 11 new grammar variants has 15 original editor-style clean files in
`corpora/engine-<lang>-v1`. All 20 variants, including the original nine, have six
original unfinished buffers in `corpora/engine-<lang>-malformed-v1`. No old fixture
or expectation was moved or regenerated. Missing closers, stray tokens,
unterminated strings and half-typed declarations/expressions are scored separately.
The new files exercise declarations, generics, macros, comments, literals,
interpolation, templates/JSX, preprocessor syntax, heredocs and layout as applicable.
Markdown was absent from both pinned oracle `--list` outputs; no pin is invented.

The 285 additions were preflighted against the matching pinned oracle: all 165
clean roots have `hasError=false`; all 120 malformed roots have `hasError=true`.
Every frozen `.ts2` was produced by `--batch2` and byte-compared to an independent
`--dump2` observation. Each corpus README records the exact batch command, grammar
and oracle binary SHA-256; its three-column `MANIFEST.tsv` retains the existing
`stem/origin/sha256` format and records authorship, parser pin and input hash.
All handwritten examples are original MIT-licensed fixture data.

Create-only import/freezing commands, from `D/ta-oracle/` (external test harness):
```sh
rustup run 1.98.0 cargo build --offline --bin freeze --features old
./target/debug/freeze import "$PWD" /private/tmp/ta-w2h-specs.tsv
./target/debug/freeze seed "$PWD" /private/tmp/ta-w2h-fixtures.tsv
```
The helper is `D/ta-oracle/src/bin/freeze.rs`, outside the product repository.
It opens only grammar.json, node-types.json and LICENSE in grammar packages;
refuses existing destination files; and delegates dump production to the pinned
oracle binaries. Missing package notices were downloaded **alone** from the exact
upstream version-tag LICENSE URLs identified in the origins table above, checked
as MIT and byte-copied. It does not read implementations or infer scanner behavior.

The W2 `parity-corpora.tsv` had 40 rows and 711 inputs (577 clean, 134 malformed).
Its columns are `row lang corpus extensions inputs class`; row keys are independent
of grammar names so a grammar is compiled once across clean/malformed rows.
`class` is checked against the frozen oracle root's hasError flag, not source
heuristics. Legacy Lua/TOML rows use `mixed` and display both category counts.
`../corpora/engine-parity-floor.tsv` keeps its `lang/min_matching` header and every
existing number. Its key is the corpus row; the 31 new rows start at zero. Only the
orchestrator ratchets floors after measuring the engine. This is evidence coverage,
**not** a claim that these grammars compile or that the engine matches the oracle.

The test prints one compact line per row, with clean/malformed matching counts,
aggregate score, floor, positive delta, and any explicit compile refusal.
`TA_ENGINE_PARITY_DIFF=all` (or a row, language or input stem) selects first-byte/row
differences; `TA_ENGINE_PARITY_OUT=DIR` writes mismatching engine dumps and matching
frozen oracle sidecars under `DIR/<lang>/`, plus full row diffs when the complete
oracle is available. Tests never run an oracle or regenerate expectations.

## Byte-copy size approval item (W2 additions)

These exact upstream data files cannot meet the 1500-line per-file ceiling without
ceasing to be byte-identical. Approval remains an owner decision, not an inferred
exception. Counts include all physical lines; all new inputs/dumps are below 1500.

| Directory under grammars/ | grammar.json lines | node-types.json lines |
|---|---:|---:|
| c | 9736 | 4615 |
| rust | 9754 | 5552 |
| typescript | 11970 | 6038 |
| tsx | 11974 | 6288 |
| bash | 7145 | 2894 |
| java | 7870 | 4586 |
| ruby | 8364 | 4108 |
| php | 10456 | 6192 |
| cpp | 17084 | 7997 |
| yaml | 7055 | 551 |
| hcl | 1786 | 1288 |
| zig | 6570 | 3178 |

## W3 real editor files and additional held-outs

`corpora/engine-perf-v1` adds 59 whole, byte-identical real files across all 20 pins,
with nominal 2KB, 10KB and 40KB tiers. Actual sizes, origin, permissive license,
input SHA-256, complete dump SHA-256/length, oracle binary SHA-256 and grammar
SHA-256 are in its 16-column MANIFEST.tsv. Selected source distributions include
Cargo packages, Python wheels, Go/LuaJIT/LLVM/CPython/Ghidra/Homebrew installations
and npm dependencies. Missing local R/PHP/TSX sources use exact-tag upstream test
or example files, with URL and archive hash where applicable. Original license
notices are retained. No input is repeated, concatenated, trimmed or minified.

Bash has two files, not three: no suitable local permissive large source was found,
and the approved raw tj/n v9.2.3 candidate exceeded 1500 lines. Its empty 40k tier
is an explicit `class=absent` manifest row, never counted as a fixture. Other tiers
are approximate (Lua 1/9/34KB, CSS 2/10/23KB, Ruby 2/9/30KB); exact byte counts win.
There are 50 clean and 9 malformed perf roots, classified solely by hasError, not
source provenance or presumed validity. Rows `<lang>-perf` have independent zero
floors, with mixed classification where appropriate.

`corpora/engine-heldout-v1` adds 20 additional clean input sections each for
Go/Python/JavaScript/C/Rust/TypeScript (120 total). Exact release-tag grammar JSON
hashes match the vendored pins. Inputs were checked not to overlap any preexisting
fixture's bytes. Origins identify the original corpus path and byte interval;
source, dump, oracle, grammar and archive hashes plus MIT notices are retained.
Rows `<lang>-heldout` score them independently, initially with zero floors.

The complete index now has **66 rows / 890 fixtures** (747 clean, 143 malformed).
Every old floor is unchanged. The harness caches successful compilations and
explicit refusals once per language across all rows; deterministic scorecard lines
have no timings or ns/byte fields. The benchmark consumes the same index.

Every W3 checked-in data file is <=1500 physical lines; there are **no new oversized
data files requiring owner approval**. Large oracle dumps are frozen outside the
repository, not split or abbreviated. A checked-in `<stem>.ts2.sha256` contains
`TSDUMP/2-SHA256`, 64 lowercase hex digits, complete dump byte count and root class,
separated by tabs. Full bytes default to
`/private/tmp/ta-engine-oracle/<corpus>/<lang>/<stem>.ts2`, or the same relative path
under `TA_ENGINE_ORACLE_DIR`. Their SHA-256 and length are validated before use.
Parity compares complete engine-dump SHA-256 and length even without an external
copy; with one present, first-byte diagnostics and exported full diffs remain
available. Small `.ts2` expectations retain exact-byte comparison. Tests never run
an oracle, synthesize expectations, or silently skip a digest-backed fixture.

The create-only outside-repo freeze helper now reads genuine fixture/source data
and notices as well as specification JSON. It refuses tree-sitter implementation
paths, imports corpus input intervals only, preflights source/notice line limits,
and produces observations exclusively through the pinned oracle's `--dump2`.

## Required older B query packs (2026-10-31 bounded acquisition)

These versioned directories add public query specification data and MIT notices
only. They do **not** add, activate or admit the older grammars. The unversioned
JavaScript/TypeScript/TSX/Python/Go files above retain their newer A identities.
All ten older grammar/schema files differ from those newer files; a newer family
entry cannot satisfy the additional B schema contract.

The exact B commits are fixed by the catalog pins. For every landed file below, its
origin URL is `https://raw.githubusercontent.com/<repository>/<commit>/<path>`.
The upstream path is the path after the version directory (`LICENSE` or
`queries/<name>.scm`). Files are unmodified UTF-8 bytes, including upstream
predicates, spelling and whitespace.

| Data directory under grammars/ | Repository | Exact commit | Required schema/modes |
|---|---|---|---|
| javascript/v0.20.1/ | `tree-sitter/tree-sitter-javascript` | `f1e5a09b8d02f8209a68249c93f0ad647b228e6e` | B JavaScript/JSX v0.20.1 |
| typescript/v0.20.3/ | `tree-sitter/tree-sitter-typescript` | `c604297f8197b468026f2ea32119935887e01c67` | B TypeScript and TSX v0.20.3; these three upstream queries are shared, stored once |
| python/v0.20.4/ | `tree-sitter/tree-sitter-python` | `c01fb4e38587e959b9058b8cd34b9e6a3068c827` | B Python v0.20.4 |
| go/v0.20.0/ | `tree-sitter/tree-sitter-go` | `bbaa67a180cfe0c943e50c55130918be8efb20bd` | B Go v0.20.0 |
| ocaml/v0.26.0/ | `tree-sitter/tree-sitter-ocaml` | `e3c9cf368f68bffd2f81188229aefa7b434eda65` | B OCaml v0.26.0; one shared upstream queries pack covers ocaml, ocaml-interface and ocaml_type, stored once |

| Landed file under grammars/ | SHA-256 | Physical lines |
|---|---|---:|
| `javascript/v0.20.1/LICENSE` | `2e0110e07abef7c2548b26ec9d6969775617ca539a0dc8dbeeb14d6452c711d1` | 21 |
| `javascript/v0.20.1/queries/highlights-jsx.scm` | `0cad1712acaf40804bc5dc7c8476858752c1f549cdf7d8c63c747317be0f8fa6` | 8 |
| `javascript/v0.20.1/queries/highlights-params.scm` | `bbe7a58cacfb1c954cb0eab44779fd80421ed59b762b975723447207635de50d` | 12 |
| `javascript/v0.20.1/queries/highlights.scm` | `1f93ffa86c0b4d4367ff1fbd178f3ae6d3d056129d03a87244906420368452c8` | 205 |
| `javascript/v0.20.1/queries/injections.scm` | `ccca928988045b8f2bc1956fd0545569b88617deb2ce922833b46b54dd80d7ba` | 32 |
| `javascript/v0.20.1/queries/locals.scm` | `534d9106ba17b21f21d31ac7b6bb0fa62204bb9c51757cc40010e9548b0d6594` | 23 |
| `javascript/v0.20.1/queries/tags.scm` | `78ce46b5a4847569f66084eafe54d674805d8b732b7876993530362bc1ecc8c4` | 99 |
| `typescript/v0.20.3/LICENSE` | `c873307dab492c1ea6e6d26bf43d0ef9aaac09447d25ff017b20e590f9c6ebe2` | 21 |
| `typescript/v0.20.3/queries/highlights.scm` | `e0c35adb819127bfd4f853fac5419e7d8ba44760246201d04a4a5ce0228a10c5` | 35 |
| `typescript/v0.20.3/queries/locals.scm` | `c3680f9b56276fb2ccc9f1d5f4d03dbca5d64bdf3e6d52ce5a4ad342cec162d5` | 2 |
| `typescript/v0.20.3/queries/tags.scm` | `b391288bcc71b513a5df7c9bb232d8bc7418d7e274b125aa0aa4bdd6121a0338` | 23 |
| `python/v0.20.4/LICENSE` | `d724405ce238a22c0d35769c5a36b386ad5958192efe8bbb304fb2896254575f` | 21 |
| `python/v0.20.4/queries/highlights.scm` | `c7fb56611eab34cd2c7cf1e3a46119da2cc2765349ab0064e745c18695a7e6a5` | 132 |
| `python/v0.20.4/queries/tags.scm` | `d0f3e577878167bfabc30e526e497bce58d1699b9bcabf8ab3a50698efb5ca3e` | 14 |
| `go/v0.20.0/LICENSE` | `2e0110e07abef7c2548b26ec9d6969775617ca539a0dc8dbeeb14d6452c711d1` | 21 |
| `go/v0.20.0/queries/highlights.scm` | `16b616d2f4f35534d14169fc7c50889bc534e5f9807609d33a17121c60e030fe` | 123 |
| `go/v0.20.0/queries/structure.scm` | `10db32be32ab3e0dc60e6d30f0ab1999ae619810fc3beefa2d023d0dd14dc583` | 175 |
| `go/v0.20.0/queries/tags.scm` | `5f372652f0553021f534af36f3955668260dc6b9951adc5812f66c2b4963d3ff` | 30 |
| `ocaml/v0.26.0/LICENSE` | `f977a20805dd6e275f14bc090a5f8e638401dad4df366841c1060f12c75b74ae` | 21 |
| `ocaml/v0.26.0/queries/highlights.scm` | `0e4e33416c72feca0b9c797bf9615a85dc31bd83bc3361e1c8adb124b0eeb54e` | 208 |
| `ocaml/v0.26.0/queries/locals.scm` | `594e282fa69c85a54255e54f574c525c9400b8357db81c314ab4b93e59f49363` | 24 |
| `ocaml/v0.26.0/queries/tags.scm` | `bed0a869d8e842e9a5b4e84f0f4940293801b3791c21dcee8b9f73f67776a2d1` | 170 |

These are all `.scm` blobs under query directories at the four exact commits:
JavaScript 6, TypeScript 3, Python 2, Go 3. Recursive Git tree metadata was checked
as complete (`truncated=false`); implementation blobs were never opened. In those
snapshots, Python and Go have no `queries/locals.scm` or
`queries/injections.scm`; TypeScript has no `queries/injections.scm`. No empty
substitutes were created. The OCaml queries above are the single shared upstream
`queries/` pack at its exact commit (highlights, locals, tags; no injections pack
ships there), byte-identical in the local immutable directory and the matching
tarball, stored once for all three OCaml modes. Absence here means absent at that
upstream pin, not unneeded by consumers. The TypeScript pack is not a replacement
for JavaScript query data. Consumer inline/generated queries, pack-composition
configuration and all other primary/B query packs remain separate required inputs,
not acquired by this packet. No capture ordering, predicates or query execution
is qualified here.

**B roster entries.** These pins ship as name-only roster entries `go_v0_20_0`,
`javascript_v0_20_1`, `typescript_v0_20_3`, `tsx_v0_20_3`, `python_v0_20_4`
(corpora `corpora/engine-<name>{,-malformed}-v1`, 15 + 6 inputs each, frozen with
the B oracle build `ta-oracle/target-old/release/ta-query-observer`). The
`scanner.json` in `javascript/v0.20.1`, `typescript/v0.20.3`, `tsx/v0.20.3` and
`python/v0.20.4` is TensorAST configuration, not upstream data: the newer pin's
bindings restricted to the externals the B grammar declares (every B external is
covered; none added).

Each directory retains the exact upstream MIT notice: JavaScript and Go,
Copyright (c) 2014 Max Brunsfeld; Python, Copyright (c) 2016 Max Brunsfeld;
TypeScript, Copyright (c) 2017 GitHub; OCaml, Copyright (c) 2020 Max Brunsfeld
and Pieter Goetschalckx. Redistribution is permitted subject to
retaining the copyright and permission notice, including in substantial copies.
These notices cover the acquired upstream specification data, not unacquired
consumer implementations or a product-wide license ruling.

### Older B schemas now landed as exact oversized copies

These JSON files are now in-repo as unmodified `src/` copies. Hashes match the
previously external acquisition table. All still exceed 1,500 physical lines.
They were not minified, split or rewritten. Landing them does **not** grant a
file-size exemption, grammar admission, compiler qualification or oracle parity.
Owner approval of the oversized copies, or of a bounded representation plus
loader, remains an explicit decision.

| Landed file under grammars/ | Physical lines | SHA-256 |
|---|---:|---|
| `javascript/v0.20.1/grammar.json` | 6724 | `9bb6f4de847952cc53ff91ffcb5acd68544f3b5725071be428fea32e737dd128` |
| `javascript/v0.20.1/node-types.json` | 3594 | `8cfb14a0acbfa193e3a58197b361ab49949ecbbdd6ebb7f1a30b197ee433486c` |
| `tsx/v0.20.3/grammar.json` | 11431 | `f8465bb3a1ab48ed5420cf3fe44539fa23fa85900ace7e1865ae323f90f2806c` |
| `tsx/v0.20.3/node-types.json` | 6618 | `461f23b03ed35a657ad668b4eb45fd3897b5a36505181a328520f12088a7a312` |
| `typescript/v0.20.3/grammar.json` | 11431 | `a4818025e7a617b239f4dc0a756f6a4144c6f402bac80f863dcf514a2ef97171` |
| `typescript/v0.20.3/node-types.json` | 6633 | `9b01fe01b948ae19d4d98878967ca1b8d6d6ee78677157968705becdbaecb35f` |
| `python/v0.20.4/grammar.json` | 6302 | `be819972686a29af258d7cee2f0028b7e44fc9a6dba7d14dc7940496b6ee97ed` |
| `python/v0.20.4/node-types.json` | 3736 | `13b9ab8ced3219641b8cced06ce28476ebcfad46a7306da11772b217269b1f52` |
| `go/v0.20.0/grammar.json` | 6910 | `55d50cbdb1447c5fda1f99834ecd17db7109810514f7ff5e3ffb95dbcc76e9a3` |
| `go/v0.20.0/node-types.json` | 2890 | `0b64bc4f2f51cf25c5f0de0ea45af3359ed05033ee74fa563f4bea2d394355c6` |
| `ocaml/ocaml/grammar.json` | 14116 | `f6bc047d8cf03c469da4cadafdec88148034d06eecd698b2fa00f33bc301d97a` |
| `ocaml/ocaml/node-types.json` | 7526 | `3be4cd8f70c23b64e74b54a8c5c49f7cc5efe8aa6dfcc29c29680a54364093b2` |
| `ocaml/ocaml-interface/grammar.json` | 14100 | `4b1cfea493807d51dea4280cb8668a068368ab1e431b09b1376162fd3e5cfacb` |
| `ocaml/ocaml-interface/node-types.json` | 7521 | `e43768176a6ff052ae76a34a6e21f673a714c7cb470fafbd3c72e9600aebf07c` |
| `ocaml/ocaml_type/grammar.json` | 14121 | `c7d53b1de88964351731b1cf9d618a4d05673004e09e1b17a7a46e9a7a0b5fc9` |
| `ocaml/ocaml_type/node-types.json` | 7510 | `92b7b0000c33b966d968c4305760a26407049332c6db2760fccd01973a1176d0` |

OCaml mode schemas were copied from the same `e3c9cf36` pin as `ocaml/v0.26.0/`
queries. Files that omit a final newline have a physical-line count one higher
than `wc -l`. `v0.26.0/queries` and `v0.26.0/LICENSE` were not rewritten.

### Remaining required data (not admission claims)

Unversioned `grammar.json` / `node-types.json` now exist for the previously
missing primary families C#, Kotlin, Swift, Dart, MoonBit, Scala, Haskell,
Elixir, Julia and Perl, plus the three OCaml modes and the five older B
schemas above. That is specification-data presence only. Compiler admission,
exact parity, query execution and sub-1ms claims are not made here.
Julia and Perl pins ship no LICENSE file (Cargo.toml declares MIT, no text).
Kotlin's crate omits LICENSE; the MIT notice was taken from upstream tag
`v1.1.0`. Kotlin 1.1.0 ships no `queries/`. Perl 1.1.2 ships no `queries/`.
MoonBit extra modes `mbtp` and `quotation` were not copied.
`ta-rc81.9` stays open until owner ceiling approval, remaining query-pack
gaps and engine admission are settled separately. Existing oversized
byte-copy debt is not approval for these new files.

## Secondary Catalog Remaining Primary Pins (2026-11-02)

Copied `src/grammar.json`, `src/node-types.json`, LICENSE when present, and
shipped `queries/*.scm` only. No `parser.c` / `scanner.c` / runtime. Origins
`D = $TA_ORACLE_DIR/` or crates.io as noted. Crate checksums are
crates.io `checksum` fields.

| Language | Pin | Origin | grammar.json SHA-256 | node-types SHA-256 |
|---|---|---|---|---|
| c_sharp | tree-sitter-c-sharp 0.23.5 | crates.io crate `c1aac67f1ad71de1d6d39708d34811081c26dfa495658de6c14c34200849357c` | `143aeac9b44ab76868c59b601d0d67a475dddd77ab782fa7db79ce30372ecd14` | `91d69f7e0d97c002e738a09caadd8ddfa36b1552f7ae94303cc53b03b28551c0` |
| kotlin | tree-sitter-kotlin-ng 1.1.0 | crates.io crate `e800ebbda938acfbf224f4d2c34947a31994b1295ee6e819b65226c7b51b4450` | `c795af096c42fef46ca242a7d1eee1830e2d95fe462ccacefe04cda91885822a` | `0f21509031ad37902dc05d5828f178fed3545c466ffcf38ef30d969cb64e8e9d` |
| swift | tree-sitter-swift 0.7.4 | crates.io crate `2688c06564afa397313e0db17d140a73e2c6a47f3884794614246167c9dd5dfd` | `d53a541b8aab32c84138a1be8360a9ad2f6e6a6823a79e69c7cc8b957ebbcdb1` | `9e9977b371d34d6c6863585a6cc4c63b83b1331b4a1536548d7ec73a83872fe1` |
| scala | tree-sitter-scala 0.26.3 | D/tree-sitter-scala-0.26.3/ | `9bad70143466fe4f25028c382832650c0f5ba68c10ce5a12a2d65364b47a9665` | `0b14e692da4700b06390e13e40e5e206ead297e3e1da950b9d2d34a0098d9daf` |
| haskell | tree-sitter-haskell 0.24.1 | D/tree-sitter-haskell-0.24.1/ | `235f99308b0bdc7e639007ca8c154cd2226c4470f602a6738ed02268f1371ebe` | `7b2cbafd1956c46ca11e0812d81bb0cc7b2b27885670124f50684e276ed2f846` |
| elixir | tree-sitter-elixir 0.3.5 | D/tree-sitter-elixir-0.3.5/ | `320c4af03d6d34085c744ac9923d9b963848bd639a97c5f04401472931b059c4` | `34d6d28dba5c089e3cf9c760a0f6d94026b4e25b74ec936d58d6767a9daf061a` |
| julia | tree-sitter-julia 0.23.1 | D/tree-sitter-julia-0.23.1/ | `7f55ea01fddf342e3c87d24a4f7b1dfd4026ad8a8443f3d897d8b65b77963337` | `a2edf45f69bec7ea7819ebd72637fc96e146bb31fc648f688a08953d676c2102` |
| perl | tree-sitter-perl 1.1.2 | D/tree-sitter-perl-1.1.2/ | `5629a7b8e5d759cdc89752b87696affc7a8f1bc8b5467888103e84f2cfba3f06` | `83f44dd6a37ce377c46a806fd4f05e9fa11f32ec0a69a7035d6315c06c1804b0` |
| dart | tree-sitter-dart 0.2.0 | crates.io crate `325dd1e24ee9ee21111e9c43680ae7d6010aaa9f282b048a99b9c7163c1cf553` | `d31255ccd7db351af7df681030f4fd3ac9c9b33c823e29a898efeec35d741ef2` | `830855c240eb478c737c4ef913bbcedd8ab79c968f64a4cebf814d7c2426834a` |
| moonbit | commit b63ce9169bcd831157f3b79ef8ff9219d305f9d0 | D/tree-sitter-moonbit-b63ce9169bcd831157f3b79ef8ff9219d305f9d0/ | `3438bce28a2213ed7da0e9a97ab1c5500cd53014b0f7d63704510a5525f763e7` | `1d4d31b864a9f092508d4c1a8fa0055f33582c01181038f01f116dba32867d29` |

Dart `v0.2.0/queries` and MoonBit `b63ce916…/queries` were left byte-identical.

## MoonBit primary query data

`moonbit/b63ce9169bcd831157f3b79ef8ff9219d305f9d0/` retains all seven main
`queries/*.scm` files and the Apache-2.0 LICENSE from the exact required 0.1.0
commit in `moonbitlang/tree-sitter-moonbit`. No patterns or bytes were rewritten.
Parent independently compared every landed file against both the local snapshot
and its exact archive member, then matched the Git blob identities against
GitHub's complete (`truncated=false`) tree metadata at that commit. Only metadata
was fetched, with the required User-Agent; no implementation blob was read.

| File below the pin directory | SHA-256 | Physical lines |
|---|---|---:|
| `LICENSE` | `c71d239df91726fc519c6eb72d318ec65820627232b2f796219e87dcf35d0ab4` | 201 |
| `queries/folds.scm` | `6933a386edaeaa9b379c158c13767ee9d0821ea3c9a835c27deaf5af22140edd` | 12 |
| `queries/highlights.scm` | `d2f9af6461bbc7cc8d59f7b59fdf4f98653074692976cdc5c41205bceb226f3a` | 316 |
| `queries/indents.scm` | `260d14b10e163dd8847236a2c504b18d2232c4778daffa6445200fcfabbeea17` | 18 |
| `queries/injections.scm` | `6f60a322b7e8d4065e0abd61031fb76a17334da334fccaf03d4dfc9b5fbc5a54` | 16 |
| `queries/locals.scm` | `b2372e0ae7377ef2fa1bce236dae8f49963b6f3fcad68921d1f4027cf7b1fa23` | 42 |
| `queries/tags.scm` | `bc5984f700a9433725a70721ac61075c165f511c1a7e97c0ff6c522ac52307d2` | 56 |
| `queries/textobjects.scm` | `6cb38331b70367982c87d9eaacab4554e10cc2be6d09f6f8267ecc676b578567` | 182 |

Retain the Apache-2.0 license and applicable notices in redistribution; no root
NOTICE file exists in this pin. These are unmodified data, not imported runtime
or generator code. The main schemas are now also at `moonbit/grammar.json` and
`moonbit/node-types.json` (13,261 and 8,303 physical lines; same hashes).
Both omit a final newline. No file-size exemption, grammar admission,
consumer-mode behavior or query execution is claimed. Separate mbtp/quotation
data are not supplied by this packet; ta-rc81.9 remains open. Exact directory,
archive and upstream readbacks are retained under the stabilization handoff's
`query-data/moonbit-{parent-byte,upstream-pin}-verification.json` artifacts.

## Dart primary query data

`dart/v0.2.0/` retains the three query files and MIT LICENSE shipped in the
exact `tree-sitter-dart` 0.2.0 registry package, without rewriting bytes.
The archive SHA-256 is
`325dd1e24ee9ee21111e9c43680ae7d6010aaa9f282b048a99b9c7163c1cf553`,
independently matched to crates.io's version-specific checksum. Its package
metadata names `nielsenko/tree-sitter-dart` and VCS commit
`b57d734c84f510bbd524097902cab671e4dbfca9`; no implementation member was opened.
Parent compared every landed file with both the exact archive member and the
external extraction, and enumerated the archive's complete query inventory.

| File below the pin directory | SHA-256 | Physical lines |
|---|---|---:|
| `LICENSE` | `37255daf7e1cfaa7f90f56bcfe02d8dd4452587fabec5fae84790344ae3a3be2` | 21 |
| `queries/highlights.scm` | `643ae417f816ef0258f8e6e4de8e3c33da16a99d6a7d3045a87fad42931465dd` | 335 |
| `queries/locals.scm` | `23617204af9b987467fe6c30a4498f138c7b5d12f500b8eabe52f633e45dc325` | 96 |
| `queries/tags.scm` | `82f5e1a33add350503abbfc52dba2f0a1ff49589484c42e4170019f59fa3fc03` | 118 |

The registry package contains no other query files or root NOTICE; no absent
injections pack was invented. Retain Copyright (c) 2026 Kasper Overgård Nielsen
and the MIT permission notice in copies or substantial portions. This is the
published package's data inventory, not qualification of a Dart SDK or consumer.
The two exact, JSON-validated schemas are now also at `dart/grammar.json` and
`dart/node-types.json` (13,596 and 18,446 physical lines; same hashes).
No schema exemption, grammar admission or query execution is claimed;
`ta-rc81.9` remains open. Exact acquisition, archive-byte comparisons and registry
readback live in the stabilization evidence's
`query-data/dart-v0.2.0/{acquisition,parent-byte-verification,parent-registry-verification}.json`.

## ta-rc81.9 absent query packs: kotlin, perl, yaml (2026-11-02)

The following three query packs are `class=absent` at their exact pins.
No `.scm` file was invented, substituted, or borrowed from another pin.
Absence here means absent at that pinned source, not unneeded by consumers.

| Language | Pin identity | class | Search roots checked (zero `*.scm` in each) |
|---|---|---|---|
| kotlin | tree-sitter-kotlin-ng 1.1.0, crates.io checksum `e800ebbda938acfbf224f4d2c34947a31994b1295ee6e819b65226c7b51b4450` | absent | `grammars/kotlin/` (LICENSE, grammar.json, node-types.json only); `R/tree-sitter-kotlin-ng-1.1.0/` (crate root lists Cargo.lock, Cargo.toml, Cargo.toml.orig, README.md, bindings, grammar.js, src, tree-sitter.json; no `queries/` directory exists; recursive `find -name '*.scm'` returns 0) |
| perl | tree-sitter-perl 1.1.2, `D/tree-sitter-perl-1.1.2/` | absent | `grammars/perl/` (grammar.json, node-types.json only); `D/tree-sitter-perl-1.1.2/` full recursive `find -name '*.scm'` returns 0 |
| yaml | v0.5.0 / `6129a83eeec7d6070b1c0567ec7ce3509ead607c`, `D/tree-sitter-yaml-6129a83eeec7d6070b1c0567ec7ce3509ead607c/` | absent | `grammars/yaml/` (LICENSE, grammar.json, node-types.json, scanner.json only); `D/tree-sitter-yaml-6129a83eeec7d6070b1c0567ec7ce3509ead607c/` full recursive `find -name '*.scm'` returns 0 |

`ta-rc81.9` remains open on these three gaps plus owner ceiling approval and
engine admission, settled separately. No provenance appendix is duplicated here.

Superseded on 2026-12-16 for the three packs: see "Closing the gap" below.

## Issue #8 query-pack audit (2026-12-15)

Issue #8 listed ten missing packs: `tags.scm` for css, hcl, html, json and
tsx_v0_20_3, `highlights.scm` for hcl, kotlin, perl, tsx_v0_20_3 and
yaml_v0_5_0. Each pinned source was re-read at its exact commit: the recipe's
crate and npm tarballs (SHA-256 checked against the recipe line) and the full
recursive Git tree of the commit (`truncated=false`), whose `src/grammar.json`
blob was confirmed equal to the shipped `grammar.json`.

`tsx/v0.20.3/queries/` now carries the two packs the upstream `source.tsx`
scope of `tree-sitter/tree-sitter-typescript` v0.20.3 takes from its own
package (`package.json` `tree-sitter` entry: `highlights` and `tags` list
`queries/highlights.scm` and `queries/tags.scm`; its `locals` is the
JavaScript dependency's only, so `queries/locals.scm` is not copied). The
tree-sitter-javascript packs that scope composes in come from another pin
(`tree-sitter-javascript#f772967`) and are not included, as for
`typescript/v0.20.3`. Origin URL
`https://raw.githubusercontent.com/tree-sitter/tree-sitter-typescript/c604297f8197b468026f2ea32119935887e01c67/queries/<name>.scm`;
both files are byte-identical to the crate 0.20.3 and npm 0.20.3 members and
to the `typescript/v0.20.3/queries/` copies. MIT notice: the existing
`typescript/v0.20.3/LICENSE` (Copyright (c) 2017 GitHub), the recipe's licence input.

| Landed file under grammars/ | Git blob | SHA-256 | Physical lines |
|---|---|---|---:|
| `tsx/v0.20.3/queries/highlights.scm` | `c758b516b9345f1ee7f98507bf38d4515b541bce` | `e0c35adb819127bfd4f853fac5419e7d8ba44760246201d04a4a5ce0228a10c5` | 35 |
| `tsx/v0.20.3/queries/tags.scm` | `ccae934e715937a053ec317b133a1e57237de5ae` | `b391288bcc71b513a5df7c9bb232d8bc7418d7e274b125aa0aa4bdd6121a0338` | 23 |

The other eight packs are `class=absent` at their pins. The audit invented,
substituted, or borrowed no `.scm` file; the owner-approved fill that followed
is recorded below.

| Row | Missing | Pinned commit (repository) | `*.scm` at the pin (Git tree; tarballs) |
|---|---|---|---|
| css | tags | `98c7b3dceb24f1ee17f1322f3947e55638251c37` (tree-sitter/tree-sitter-css v0.20.0) | `queries/highlights.scm` only; crate 0.20.0 and npm 0.20.0 the same |
| html | tags | `74cab04e10b71811a32dfdde10fd0162d55c54cc` (tree-sitter/tree-sitter-html v0.20.1) | `queries/highlights.scm`, `queries/injections.scm`; npm 0.20.1 and crate 0.20.3 the same |
| json | tags | `c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2` (tree-sitter/tree-sitter-json v0.20.2) | `queries/highlights.scm` only; crate 0.20.2 and npm 0.20.2 the same |
| hcl | tags, highlights | `009def4ae38ec30e5b40beeae26efe93484ab286` (tree-sitter-grammars/tree-sitter-hcl, the crate 1.1.0 VCS commit; tag `v1.1.0` is `636dbe70`, whose `src/grammar.json` differs) | none at either commit; crate 1.1.0 none, its `tree-sitter.json` lists no query |
| kotlin | highlights | `77dd60ea0a9003ce062c9728a513ffe1aaff8c82` (tree-sitter-grammars/tree-sitter-kotlin v1.1.0) | none; crate tree-sitter-kotlin-ng 1.1.0 and npm 1.1.0 none |
| perl | highlights | `883ab51150f32583e4f6877a6bf16e9f83b8935f` (ganezdragon/tree-sitter-perl, the crate 1.1.2 VCS commit) | none; crate 1.1.2 none |
| yaml_v0_5_0 | highlights | `6129a83eeec7d6070b1c0567ec7ce3509ead607c` (ikatyang/tree-sitter-yaml v0.5.0) | none; npm 0.5.0 and crate 0.0.1 none |

The perl crate 1.1.2 is published from `ganezdragon/tree-sitter-perl`
(`Cargo.toml` `repository`, `.cargo_vcs_info.json`); commit `883ab511` does
not exist in `tree-sitter-perl/tree-sitter-perl`, a different grammar whose
`v1.1.2` tag ships `queries/highlights.scm` against another `grammar.json`.
The perl recipe's `source git` line now names `ganezdragon/tree-sitter-perl`.

### Closing the gap (2026-12-16, owner-approved)

Since no pinned source ships the eight packs, the owner approved filling them
as follows. Every pack below compiles with the reference runtime
(tree-sitter 0.27.1 `Query::new` on the pinned grammar), and its observations
are frozen from that reference (`corpora/engine-tags-v1`,
`corpora/engine-query-v1/packs.tsv`).

- `yaml/v0.5.0/queries/highlights.scm` is byte-identical to
  `yaml/queries/highlights.scm`, upstream `queries/highlights.scm` of
  tree-sitter-grammars/tree-sitter-yaml v0.7.2
  (`https://github.com/tree-sitter-grammars/tree-sitter-yaml/blob/v0.7.2/queries/highlights.scm`,
  the crate 0.7.2 member pinned by `recipes/yaml.recipe`), MIT. Every named
  node, field and anonymous token it uses exists in `yaml/v0.5.0/grammar.json`
  and it compiles against v0.5.0, so it is unedited; 2 of its 15 patterns match
  nothing in the v0.5.0 tree corpus. Its copyright holders (2024
  tree-sitter-grammars contributors, 2019-2021 Ika) differ from v0.5.0's, so
  `yaml/v0.5.0/LICENSE` is now the v0.5.0 `LICENSE` (SHA-256 `b727eee9…`), an
  empty line, then the v0.7.2 `LICENSE` (`2d181298…`), and the recipe pins that
  combined text as its licence input (`@LICENSE`).
- `hcl/queries/highlights.scm`, `kotlin/queries/highlights.scm` and
  `perl/queries/highlights.scm` are authored by TensorAST from each grammar's
  own vocabulary, with capture names already used by shipped highlights
  packs. Every visible keyword, operator and punctuation token and every named
  leaf of `grammar.json` is highlighted, either directly or through a
  highlighted parent (string and regex delimiters, sigils, modifier words);
  the rest are containers whose children carry the captures. A pattern need
  not match the clean corpus; the `focus/hcl` files and the inline hcl, kotlin
  and perl sources in `engine-query-v1/packs.tsv` reach what the corpora lack,
  so every pattern of the three packs matches at least once.
- `hcl/queries/tags.scm` (labelled blocks define their last label; traversal
  roots, variable operands and function calls are references) and
  `css/queries/tags.scm` (custom property declarations, `@property` rules,
  `@keyframes` names and `@namespace` prefixes define; `var(--x)`, `animation-name`
  identifiers (including `linear`), unambiguous `animation` names and `ns|tag`
  prefixes refer) are authored by TensorAST and use only `#match?` and
  `#not-any-of?`.
- `html` and `json` get no `tags.scm`: neither language has definitions or
  references in the tags sense, and no upstream grammar ships one. They are
  the `TAGS_NOT_APPLICABLE` languages of `scripts/update_readme_graphics.py`,
  so the tags meter counts every other shipped language.

| Landed file under grammars/ | SHA-256 | Physical lines |
|---|---|---:|
| `yaml/v0.5.0/queries/highlights.scm` | `2fbfbbd5ca0928d0a7e09e59f8f2964b14a328a7ee0ce799270d9013dcce49a0` | 79 |
| `yaml/v0.5.0/LICENSE` | `ff216334f31d1de66cb2e59fd02e6605ab757dd73d7c36b79780944f30f7126b` | 42 |
| `hcl/queries/highlights.scm` | `518fe59b85bdabf2e3e14bf0968a9376886f68989b659fa382b62f396e8d5de2` | 112 |
| `hcl/queries/tags.scm` | `42908eb1a30821cdbe34fe034f9c58456f0f9396297c5a5755f1f852a5209841` | 48 |
| `kotlin/queries/highlights.scm` | `d470ba195bf9579fe80e3d1e75bd028f0bc88533df7fa6dd3e5f62240e5be7eb` | 275 |
| `perl/queries/highlights.scm` | `fc68b99264835d116b661ff6e9b4b22ebe8e8bf9a2e58d8d88af649a99a9af89` | 272 |
| `css/queries/tags.scm` | `6678dbb8a6c07026a3e0eecffbff48c0abae647b6a5c64e73dc62f492d4d1513` | 58 |

## MoonBit mbtp query data (ta-rc81.9)

`moonbit/mbtp/queries/` carries the four query files shipped by the mbtp
extra mode at commit b63ce9169bcd831157f3b79ef8ff9219d305f9d0 in
`moonbitlang/tree-sitter-moonbit`, copied byte-identical from
`D/tree-sitter-moonbit-b63ce9169bcd831157f3b79ef8ff9219d305f9d0/grammars/mbtp/queries/`.
No `parser.c`, `scanner.c`, bindings, corpus, or package.json was vendored.
The quotation extra mode ships no `queries/` directory (`class=absent`;
recursive `find -name '*.scm'` under its pin returns 0); no quotation `.scm`
was invented, substituted, or borrowed. Both modes' `grammar.json` and
`node-types.json` exceed the 1500-line per-file ceiling and are
ceiling-blocked (owner decision, not an inferred exception); only counts are
recorded here, no JSON was copied. The 2026-11-16 upstream-data exemption in
`AGENTS.md` lifts the ceiling block; vendoring them is a separate admission.

| File below `moonbit/mbtp/` | SHA-256 | Physical lines |
|---|---|---:|
| `queries/folds.scm` | `2abfee1d688e69d58a1a4ed382edca4d478d32845ededfa5793863748ba9764d` | 7 |
| `queries/highlights.scm` | `92db8f2feb77086aa1892ee0431fa587e5c53a560678085eadfb32258a5eaba4` | 95 |
| `queries/locals.scm` | `118dd133ceb7e7714ebd90d647a18a9667551734b9363b06e324801d6128a3fe` | 25 |
| `queries/tags.scm` | `7ba3bd21c16cba1293134128153670f4b9ef432648e6e41a216a3b90f3169288` | 25 |

| Mode | JSON | Physical lines | class |
|---|---|---:|---|
| mbtp | `src/grammar.json` | 4318 | ceiling-blocked |
| mbtp | `src/node-types.json` | 2616 | ceiling-blocked |
| quotation | `src/grammar.json` | 13476 | ceiling-blocked |
| quotation | `src/node-types.json` | 8749 | ceiling-blocked |



## W1 additions: HCL, and YAML re-pointed to 0.7.2

| Language file | Grammar data | Upstream pin | Oracle |
|---|---|---|---|
| `hcl` | `grammars/hcl` | tree-sitter-hcl 1.1.0 (crate `5a7b2cc3…c012`) | `ta-oracle-new --library libhcl110.dylib` |
| `yaml` | `grammars/yaml` | tree-sitter-yaml 0.7.2 (crate `53c223db…7c97`) | `ta-oracle-new --library libyaml072.dylib` |
| `yaml_v0_5_0` | `grammars/yaml/v0.5.0` | ikatyang/tree-sitter-yaml v0.5.0 / `6129a83e…607c` | `ta-oracle-old` |

The plain name is the current upstream release and older pins get a `_vX_Y_Z`
suffix, matching `go`/`go_v0_20_0`, `python`/`python_v0_20_4` and the rest. The
0.5.0 pin keeps the bytes it was frozen against, so nothing that depended on that
grammar loses its evidence.

The two newer pins are not linked into either bundled oracle binary. Each was
built from the published crate's `src/` and loaded by the oracle's existing
`--library` path, which takes the same parser/scanner C files the crate's own
Rust binding compiles:

```sh
cc -dynamiclib -O1 -fPIC -I src src/parser.c src/scanner.c -o libyaml072.dylib   # 0.7.2
cc -dynamiclib -O1 -fPIC -I src src/parser.c src/scanner.c -o libhcl110.dylib   # 1.1.0
$TA_ORACLE_DIR/ta-oracle-new --library ./libyaml072.dylib yaml --dump2 < input.yml
```

`corpora/engine-{hcl,yaml,yaml_v0_5_0}-v1` hold 10/15/15 clean inputs and
`…-malformed-v1` hold 6/6/6 damaged ones; the HCL files are original Apache-2.0
examples, the YAML files are the existing handwritten MIT ones reused
byte-identically for both pins. `crates/tensor-engine/tests/support/freeze_corpora.py`
carries the library pins in its `LIBRARY` table and writes one `--dump2` per
fixture for them (the oracle has no `--batch` mode over a loaded library).

### yaml 0.7.2 scanner data

0.7.2 declares eight externals that 0.5.0 does not, so `grammars/yaml/scanner.json`
gained nine rows and lost none: `_b_flw_seq_end`/`_b_flw_map_end` are the
aligned-position flow closers (data mirroring the existing `_br_`/`_r_` rows), and
`_r_sgl_pln_tms_blk`, `_br_sgl_pln_tms_blk`, `_b_sgl_pln_tms_blk`,
`_r_sgl_pln_tms_flw`, `_br_sgl_pln_tms_flw` and `_err_rec` are `never`.

`_eof` is an `eof_exhausted` row: 0.7.2's scanner reports that token before the
last byte when nothing else lexes at the position and content still follows
(`plugins: [a, b\nmode: read\n` logs `detect_error lookahead:_eof`), while the
0.5.0 pin's `_eof` answers only at the last byte (`lookahead:end`).

`never` there is an observation, not a guess. The reference never emits
`timestamp_scalar` or a `_err_rec` node for this pin: `2020-01-02`,
`2020-01-02T03:04:05Z`, `2001-12-14t21:59:43.10-05:00`, `2001-12-14 21:59:43.10 -5`
and every other YAML 1.1 timestamp spelling observed through
`ta-oracle-new --library libyaml072.dylib yaml --dump2` produce `string_scalar`
inside `plain_scalar`, and `_err_rec` appears only in the external list: no rule
references it. Configuring either as a matching primitive would emit a node the
reference does not.

### hcl scanner data

HCL routes every template boundary through the external scanner, so
`grammars/hcl/scanner.json` is data over the existing primitives only:

* `_template_literal_chunk` is a `pattern` run of content bytes: no whitespace,
  no `"`, no `${`/`%{`; `$$` and `%%` are content pairs, `\x` is a content pair,
  and a lone `$` or `%` is its own one-byte chunk. Its `peek` datum keeps the
  zero-width tail of a body off the terminator's line start.
* `heredoc_identifier` is the shared `heredoc` open/close pair, `indent: space`,
  `end_eof: false`; the unindented and `<<-` forms both accept an indented
  terminator and both accept a column-zero one (oracle-observed).
* `quoted_template_start`/`_end`, `template_interpolation_start`/`_end` and
  `template_directive_start`/`_end` are plain `literal` rows (`"`, `${`, `}`, `%{`,
  `}`). The parser's valid-symbol set separates a start from an end at the same
  byte, and `selection: longest` lets `${`/`%{` outrank the one-byte `$`/`%` chunk.

## Protocol Buffers (`protobuf`, 2026-12-18)

| Language file | Grammar data | Upstream pin | License | `grammar.json` SHA-256 |
|---|---|---|---|---|
| `protobuf` | `grammars/protobuf` | `coder3101/tree-sitter-proto` `0.6.1` (ABI `15`) | MIT (`grammars/protobuf/LICENSE`) | `9b9acf5f00ee231322c76d52f9f6a565e9f4c4b2f13527df2ad119efa7ce03b3` |

Pure data-only addition (no engine code or `scanner.json`). Ships five query packs (`folds.scm`, `highlights.scm`, `indents.scm`, `injections.scm`, `tags.scm`), clean and malformed corpora (`corpora/engine-protobuf-v1`, `corpora/engine-protobuf-malformed-v1`), and tags transcripts (`corpora/engine-tags-v1/protobuf`). See `recipes/protobuf.recipe` and [`THIRD-PARTY-GRAMMARS.md`](../THIRD-PARTY-GRAMMARS.md).
