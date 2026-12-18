# tensor-measure contract

## Purpose and layer

`tensor-measure` is a development-only workspace member (Layer L99). It measures named operations and records their inputs and execution conditions. The SDK excludes it; no product crate depends on the harness, and a measurement on one host does not qualify another.

The crate exists so performance work can name what was measured: operation,
corpus, host, allocation calls and bytes, and wall time through the real public
entry points. It owns no product behavior and no second implementation of any
product mechanism.

Who calls it: a developer or an external benchmark harness, explicitly (see [`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md) for current verified measurement runs).

Cargo dependencies are the product crates it measures: `tensor-syntax`,
`tensor-engine`, `tensor-identity`, `tensor-index`, `tensor-relation`,
`tensor-lens`, `tensor-cache` and `tensor-receipt`. There are no third-party
dependencies.

## Module map

| File | Responsibility |
|---|---|
| `src/main.rs` | `Counting` global allocator override (`#[allow(unsafe_code)]`), `Measured<T>`, default end-to-end diagnostic pipeline over `corpora/engine-perf-v1`, `--complete` dispatch |
| `src/complete.rs` | mixed-language `--complete MODE CASES.tsv REPEATS` runner (`parse`, `walk`, `query`, `edit`, `dump`, `work`), per-phase nanosecond breakdown, observer checksum comparison, `MeasureError` |

## Public surface

The crate has no library API. `src/main.rs` is a binary with a private
`Counting` global allocator, a private `Measured<T> { value, allocs, bytes,
nanos }` record and a private `measure(fn) -> Measured<T>`. `src/complete.rs`
is a private module of the same binary (`mod complete;`).

Command lines:

- `tensor-measure`: run the default diagnostic pipeline over the frozen
  corpus. Extra arguments other than `--complete` are ignored.
- `tensor-measure --complete MODE CASES.tsv REPEATS`: complete public-call
  lane. `MODE` is one of `parse`, `walk`, `query`, `edit`, `dump`, `work`;
  `REPEATS` is 1..=10000. `work` additionally requires a fourth argument, the
  language-file directory containing `<language>.tlang` artifacts.
- `TENSOR_MEASURE_COUNT=0`: disables allocation counting for a comparison run.
  Any other value (including unset) leaves counting enabled.

Default pipeline sections (tab-separated, in order):

| Section | What is printed |
|---|---|
| `# host`, `# corpus files=…` | OS, architecture, CPU model (from `/proc/cpuinfo`; `unknown` elsewhere), corpus file and language counts |
| `# sizes` | `size_of` for the public tree, identity, relation, lens and receipt types |
| `# activate` | per-language first activation time, allocation calls, requested bytes |
| `# parse warm` | one warm parse per corpus file: bytes, node count, time, allocs, bytes |
| `# parse repeat` | five repeated parses of the largest corpus file |
| `# facade` | `tree.defs()`, `tree.calls()`, `tree.tags()` per file |
| `# tags split` / `# tags repeat` | query-pack compile versus execute, and repeated `tags`/`defs` calls |
| `# identity` | `Index::build` per file with orbit/reference/relation counts |
| `# workspace` | `Workspace::ingest` over the whole corpus with totals |
| `# fingerprint` | cold and warm `fingerprint`, `changed_files(self)`, one-file `update` then fingerprint/changed timing |
| `# relation`, `# join`, `# edges_to` | `RelationStore::from_workspace`, five join pairs, and `edges_to` over all orbits |
| `# lens`, `# cache` | `Calls` lens over up to 50 names at budget 64, then a second pass through `Cache` |
| `# snapshot`, `# relation snapshot` | `Index` encode/decode round trip; `RelationStore::save`/`open`; the temporary directory it creates is removed |

Complete lane: one retained `Parser` and the built-in language registry are
reused across mixed-language cases; `first_language` marks the first case for
a language in the process, not a cold process or untouched caches. The header
row is
`cycle position language path mode first_language bytes activate_ns parse_ns
edit_ns reparse_ns query_ns consume_ns cleanup_ns total_ns nodes named errors
missing captures ranges checksum parity allocs alloc_bytes frees`.

Phase boundaries, in execution order. Case sources are read before timing;
`first`, the edited buffer and the edit's end point are prepared before the
interval. The allocation counters are sampled, `begin` starts the interval,
then `Language::named` runs, then `set_language`. `activate_ns` therefore
covers public lookup plus activation and the replacement of the retained
parser's previous language binding. Exact-name lookup reads the static
roster and does not build `LanguageBundle::builtins()`; path and source
selection still do. `parse_ns` covers the parse. `edit_ns`
covers the clone, edit, reparse, `changed_ranges` and the two tree drops, and
contains `reparse_ns`; do not add them. `query_ns` covers query compilation,
execution and match drop. `consume_ns` covers the observer walk, or three root
accessors in `parse` mode. `cleanup_ns` covers `drop(tree)` and the call's
`Language` handle. `total_ns` is `finished - begin`, one wall-clock interval,
not a sum of phases. The counters are sampled again after `finished`, so
`allocs`/`alloc_bytes`/`frees` span slightly more than the timed interval.

The retained parser's binding is not cleared per call: the next
`set_language` replaces it inside that call's `activate_ns`, and the final
parser drop is reported separately on stderr as `retained_parser_drop_ns=…`,
outside every row. `edit` is a two-parse journey, so its `total_ns` is not
single-call latency. `dump` prints complete `TSDUMP/2` records for independent
byte comparison and has no timer; `work` prints fuel and phase-checkpoint
diagnostics and has no timer. Neither is a latency sample. `parity` compares
the observer checksum of the tree: `match`, `mismatch`, or `not-checked` when
the case checksum is `-` or the mode is `parse`/`edit`. A `match` does not
establish query captures or edit output, which have no checksum path.

`work` mode loads the caller's `.tlang` bytes with `tensor-engine`'s
`Language::from_owned_bytes`, attaches the existing progress logger, parses
with trace and prints driver steps, lexer probes, charged work, node count and
per-phase checkpoint units. Charged work is fuel accounting, not CPU time;
phase attribution is by polling checkpoint and may include work since the
previous checkpoint.

Case files are tab-separated: language, source path, expected observer
checksum in hex or `-`. Blank lines and `#` comments are skipped; a row must
have exactly three cells and the source file must be readable UTF-8.

## Invariants

- Measurements call the real public or layer entry point; no copied
  implementation and no product branch on measurement mode.
- Corpus discovery sorts language directories and files; the order is
  deterministic. `.ts2` and `.sha256` sidecars are skipped.
- Allocation counts are calls to allocate/reallocate and requested layout
  bytes. They are not peak RSS, retained memory or allocator overhead.
- The harness never changes product behavior or product outputs to make a
  number look better.
- A report names host and corpus context; a timing belongs only to the build,
  machine, profile, corpus and operation recorded with it.
- The default corpus is fixed at
  `crates/tensor-measure/../../corpora/engine-perf-v1` via
  `CARGO_MANIFEST_DIR`; there is no corpus argument in the default lane.

## Error model

The default path returns `std::io::Result` and fails on unreadable or non-UTF-8
corpus input; no partial sample is silently treated as a measurement.

The complete lane uses `MeasureError`: `Input(&'static str)`, `Io`, `Number`,
`Language`, `Query`, `Artifact` (`tensor-engine::LangFileError`) and `Refused`
(`tensor-engine::control::Refusal`), preserving sources. `main` prints
`COMPLETE-REFUSED: {error}` to stderr and exits with status 2. There is no
stable machine-readable error API because this is not a shipped library.

## Determinism

Input selection, ordering and cycle order are deterministic. Wall-clock time,
allocation implementation details, CPU model detection and process state are
observations, never deterministic outputs. Reproducing a number requires the
same source, artifacts, profile, environment and corpus identity.

## Fuel, cancellation and call boundary

Runs only when invoked and exits after its declared work; it installs no
service, timer, watcher or loop that outlives the process. Individual
operations inherit their layer controls. A repeated or profiling run needs an
external bound (the repository examples carry their own watchdog; this binary
does not), and must not be left running after a timeout.

The default lane creates `ta-measure-<pid>` under the system temp directory for
the relation snapshot section and removes that directory at the end of the
section.

## Unsafe boundary

This crate overrides the workspace lint with `[lints.rust] unsafe_code =
"allow"`. The single unsafe site is the dev-only `Counting` `GlobalAlloc`: it
increments atomic counters and delegates `alloc`, `alloc_zeroed`, `dealloc` and
`realloc` to `System` without changing layout or ownership. It is an explicit
exception to the product's unsafe prohibition, must never enter a shipped
dependency graph, and is never used by product code.

## Feature flags

- `embed-compressed` (off by default): enables `tensor-syntax/embed-compressed`,
  so the `# activate` rows time the first activation of gzip-embedded language
  files (one inflate each) instead of raw ones.

## Tests

The crate has no `tests/` directory and no test targets of its own. Its output
is instrumentation, not proof: any measured claim must be paired with the
existing parity, output-identity and correctness lanes, and raw samples must be
kept. A/A runs are needed before judging small differences.

## Status and limits

- Requested allocation bytes are not peak RSS, retained memory, page faults or
  allocator overhead.
- The default pipeline has no timeouts, freeze digest, oracle comparison,
  process-memory reporting or A/A machinery. Those belong to the out-of-repo
  driver scripts (`sbuild`, `sbench`, `sperfsame`, `sprof3`, …) and are not
  part of this contract.
- CPU model detection reads `/proc/cpuinfo`; on hosts without it the model is
  `unknown`.
- `--complete` reads every case source file before timing but does not read
  artifacts for `work` mode until it loads each `.tlang`.
- A warm median from this binary is not the complete public-call latency gate,
  and no single run establishes alpha qualification, cross-platform behavior
  or semantic correctness.
- Architecture context: [`docs/architecture/layers.md`](../../docs/architecture/layers.md), [`docs/architecture/stack.md`](../../docs/architecture/stack.md), and [`docs/BENCHMARKS.md`](../../docs/BENCHMARKS.md).
