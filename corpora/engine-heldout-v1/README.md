# Additional exact-pin held-out inputs v1

120 clean input sections: 20 each for Go, Python, JavaScript, C, Rust and TypeScript.
These are additional to every existing fixture, not replacements. Selection checked
exact byte equality against all preexisting `.ts2`-backed corpus inputs and against
other selections. The longest remaining eligible clean sections were preferred;
input size is not a cleanliness heuristic. Every selected root has hasError=false.

Sources are `test/corpus` in the exact release-tag packages already used by the
pinned oracle: Go/Python/JavaScript v0.25.0, C/Rust v0.24.2 and TypeScript v0.23.2.
The package crates omit their corpora, so exact-tag upstream fixture data was used.
All six extracted grammar.json SHA-256 values were checked equal to the vendored
`grammars/<lang>/grammar.json` pins. No grammar, old input or old dump was changed.

`MANIFEST.tsv` has the same 16 columns as `../engine-perf-v1/MANIFEST.tsv`:
`lang stem tier bytes lines class origin license sha256 dump_sha256 dump_bytes
 dump_lines oracle_sha256 grammar_sha256 archive_url archive_sha256`.
Origins include the upstream path and exact half-open byte interval in its corpus
file. Only that input interval, including its original framing whitespace, was
copied. No upstream expected s-expression was retained or used as an oracle.
The matching package's complete MIT notice is byte-copied into `licenses/`.
Archive URLs/tags and hashes are recorded per row; these six archives were fetched
with curl's default User-Agent before the orchestrator's later UA rule arrived.

Dumps were produced by the pinned `ta-oracle-new LANG --dump2` with each source on
stdin. The binary SHA-256 and corresponding grammar SHA-256 are recorded per row.
The outside-repo create-only helper was
`$TA_ORACLE_DIR/ta-oracle/src/bin/freeze.rs` (`heldout REPO SOURCES.tsv`).
It reads specification data, license notices, and corpus inputs, never tree-sitter
runtime, generator or scanner implementations.

All checked-in inputs/dumps/notices are below 1500 physical lines. Full outside-repo
copies also live at `/private/tmp/ta-engine-oracle/engine-heldout-v1/<lang>/<stem>.ts2`.
The common harness also supports larger future dumps through a one-line
`.ts2.sha256` reference; see `../engine-perf-v1/README.md` for the exact protocol.

Rows `<lang>-heldout` in `../../grammars/parity-corpora.tsv` score these independently
from small fixtures and malformed sets. Their floors start at zero until the
orchestrator measures and ratchets parity. No claim is made that the engine can
compile these grammars or matches these observations. Tests consume frozen bytes
only; they never run the oracle or regenerate expectations.
