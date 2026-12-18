# Editor-typical performance and full-tree parity corpus v1

93 genuine source/configuration/document files across 31 pinned grammar variants
(every pinned grammar except `ocaml_type`, whose start rule is a single type expression).
The 02k/10k/40k tier names are **nominal**; actual byte counts are authoritative in
`MANIFEST.tsv`. Inputs are whole original files, byte-identical including whitespace,
comments, encoding and final newlines. No repetition, concatenation, trimming,
rewriting, newline normalization or minification was performed.

The checksums cover checkout bytes. `.gitattributes` restores CRLF for the
three C inputs and `bash/perf_10k.sh`; the Git blobs use LF.

| Pin | 02k bytes | 10k bytes | 40k bytes | Oracle classes |
|---|---:|---:|---:|---|
| json | 1986 | 9898 | 39907 | clean |
| lua | 1002 | 9081 | 33951 | clean / malformed / malformed |
| toml | 1999 | 10058 | 32647 | clean |
| css | 1966 | 9659 | 23428 | clean |
| html | 2046 | 9944 | 35717 | clean / clean / malformed |
| r | 2066 | 9953 | 38144 | clean |
| go | 1999 | 10002 | 40011 | clean |
| python | 2000 | 10000 | 40002 | clean |
| javascript | 2004 | 9921 | 39825 | clean |
| c | 1962 | 9851 | 39600 | clean / malformed / malformed |
| rust | 2000 | 10001 | 36268 | clean / clean / malformed |
| typescript | 1825 | 10053 | 40283 | clean / clean / malformed |
| tsx | 2000 | 9980 | 37182 | clean |
| bash | 2183 | 8479 | 39998 | clean / clean / malformed |
| java | 1998 | 9897 | 39571 | clean |
| ruby | 2000 | 8984 | 29584 | clean |
| php | 2072 | 9857 | 34800 | clean |
| cpp | 2000 | 9999 | 39996 | malformed / clean / malformed |
| yaml | 1998 | 9631 | 27777 | clean |
| zig | 2000 | 9977 | 39947 | clean |
| kotlin | 1995 | 10092 | 38170 | clean |
| swift | 1997 | 10088 | 45433 | clean |
| dart | 1965 | 10163 | 32199 | clean |
| moonbit | 2008 | 10098 | 41782 | clean |
| scala | 2319 | 10210 | 24644 | clean |
| haskell | 2382 | 14920 | 30166 | clean |
| elixir | 2056 | 9951 | 39804 | clean |
| julia | 2373 | 10083 | 31408 | clean |
| perl | 2170 | 8591 | 39214 | clean / malformed / malformed |
| ocaml | 2016 | 10270 | 42801 | clean |
| ocaml_interface | 1953 | 12766 | 23465 | clean |
| ocaml_type | **absent** | **absent** | **absent** | - |

81 clean and 12 malformed oracle roots. Classification comes **only** from the pinned
oracle root's hasError bit. A genuine project file may use syntax, extensions or
preprocessor arrangements that its pinned parser marks malformed; it is retained
unchanged rather than repaired. Parity and speed still exercise that actual buffer.
Bash's 40k tier, formerly absent (`tj/n` v9.2.3 `bin/n` is 1713 lines and was
never trimmed), is now Homebrew's BSD-2-Clause `Library/Homebrew/cmd/update.sh`
from the local `/opt/homebrew` checkout (commit d462cb3f, file unmodified).
`ocaml_type` has three explicit `class=absent` manifest rows and no index row: its
grammar parses one type expression and declares no file type, so no whole editor
file exists for it, and excerpts would violate the no-trimming rule.
The 31KB CSS candidate (1555 lines) and 38KB Ruby candidate (1663 lines) were also
rejected; their smaller, genuine alternatives above respect the line ceiling.

## Provenance and licenses

The 16 TSV columns are: `lang stem tier bytes lines class origin license sha256
 dump_sha256 dump_bytes dump_lines oracle_sha256 grammar_sha256 archive_url
 archive_sha256` (one tab between columns; no leading spaces in the file).
`sha256` hashes the input's exact bytes; `dump_sha256` hashes every TSDUMP/2 byte.
`license` identifies the byte-copied notice in `licenses/<license>.txt`.
Minitest distributes its notice at the end of README.rdoc; that complete original
file is retained as its notice. Boost's BSL-1.0 notice came alone from the identical
license text at `boostorg/boost` tag `boost-1.88.0` / `LICENSE_1_0.txt`; original author
notices remain in the unmodified Boost 1.92.0 headers.

Source package categories: permissively licensed Cargo crates (`index.crates.io`), Homebrew packages, Ghidra `12.1.4_PUBLIC`, Python wheels, and npm packages (such as `pi-coding-agent` dependencies).
Only permissively licensed dependency/distribution files were selected, never a
private project's own source. Dplyr v1.1.4 used the exact-tag archive recorded in
the manifest; Ant Design 5.22.0 and Guzzle 7.9.2 used the exact raw-file URLs there.
Network fallback was limited to missing local languages over direct HTTPS fetches.
The 2026-11-05 additions used ForwardDiff 1.3.3,
aws-lc-sys 0.46.0 (Cargo registry; Apache-2.0 perlasm files) and Homebrew; the
other languages had no permissive local files at these sizes, so whole exact-tag
archives were fetched once (square/okio parent-3.18.2, apple/swift-argument-parser
1.8.2, dart-lang/collection v1.19.0, moonbitlang/core commit 538a2473, com-lihaoyi/os-lib
0.11.10, Hackage mtl-2.3.1 and async-2.2.5, elixir-lang/elixir v1.20.5, janestreet/base
v0.17.3); each row records the archive URL and SHA-256 and the notice is the
archive's own LICENSE file. These rows were frozen by an equivalent create-only
script (`/tmp/ta-kw/perf_freeze.py`, same columns and rules as `freeze.rs real`). No implementation of
tree-sitter was opened or used as an input.

## Frozen observations and the line ceiling

Every dump was produced by the pinned external `ta-oracle-{old,new} LANG --dump2`
with the source on stdin, never copied from upstream expected trees. Pin selection
and grammar versions are in `../../grammars/README.md`; binary and grammar hashes
are repeated in every manifest row. The outside-repo helper was
`$TA_ORACLE_DIR/ta-oracle/src/bin/freeze.rs` (`real REPO SOURCES.tsv`).

Every checked-in input, notice, manifest and dump is at most 1500 physical lines.
Dumps up to that ceiling are `<lang>/<stem>.ts2`. Larger dumps are represented by
`<lang>/<stem>.ts2.sha256`, one line with four tab-separated fields:
`TSDUMP/2-SHA256 <64 lowercase hex digits> <dump byte count> <clean|malformed>`.
Full dump bytes live outside the repository at
`/private/tmp/ta-engine-oracle/engine-perf-v1/<lang>/<stem>.ts2` (override the base
with `TA_ENGINE_ORACLE_DIR`). Their lengths and SHA-256 are checked before use.
Tests compare the entire engine dump's SHA-256 and byte count even when those
optional full oracle bytes are unavailable; tests never run an oracle.
`TA_ENGINE_PARITY_OUT=DIR` exports mismatch engine/oracle sidecars and an unabridged
row diff under `DIR/<lang>/` when the full oracle is available.
