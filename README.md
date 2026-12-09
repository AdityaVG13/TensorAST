<div align="center">

<h1>TensorAST</h1>

<p><em><strong>T</strong>able-<strong>E</strong>ncoded <strong>N</strong>ative <strong>S</strong>tack &amp; <strong>O</strong>ffline <strong>R</strong>untime for <strong>A</strong>bstract <strong>S</strong>yntax <strong>T</strong>rees</em></p>

<p><strong>One Rust parser and code-intelligence runtime for programming languages.</strong><br/>Languages compile to <code>.tlang</code> data, not per-language code.</p>

<p>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/Rust-Edition%202024-d97706?style=flat-square&labelColor=1f2328" alt="Rust Edition 2024" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2328" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/engine-unsafe%20forbidden-16a34a?style=flat-square&labelColor=1f2328" alt="engine: unsafe forbidden" />
  <img src="https://img.shields.io/badge/Status-Alpha-6b7280?style=flat-square&labelColor=1f2328" alt="Status: Alpha" />
</p>

<p>
  <a href="docs/architecture/README.md">Architecture</a> &middot;
  <a href="docs/BENCHMARKS.md">Benchmarks</a> &middot;
  <a href="docs/ROADMAP.md">Roadmap</a> &middot;
  <a href="docs/KNOWN_ISSUES.md">Known Issues</a> &middot;
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

</div>

Most code tools split into two heavy worlds: bundling per-language generated C parsers (native toolchains, GLR spikes, C FFI) or running heavyweight per-language daemons just to inspect structure.

TensorAST treats **languages as data**. Grammars, declarative scanner rules, and query packs compile ahead of time into portable `.tlang` files executed by one `std`-only Rust engine with `#![forbid(unsafe_code)]`, zero GLR, and deterministic fuel bounds.

Because every language flows through the same structural substrate, everything built above the parser works identically across languages: incremental reparsing, S-expression queries, persistent symbol identity across edits, multi-file relation graphs, declarative LSP corroboration, offline-verifiable receipts, and token-budgeted views for IDEs and coding agents.

## What TensorAST Provides

### Universal syntax engine (`tensor-engine`, `tensor-syntax`)

Compiles grammar descriptions, declarative external scanner primitives, and `.scm` query packs into `.tlang` files. Parsing runs in a single-pass LR runtime with fuel-bounded symbolic recovery (`ERROR` and `MISSING` nodes on damaged source, zero GLR). Consumer builds are compiler-free and load verified or caller-supplied `.tlang` files offline (`Language::from_bytes`) behind a safe Rust `Parser`, `Tree`, `Node`, `TreeCursor`, `InputEdit`, `Query`, and `tags` (`TagsConfiguration`) API.

### Content-addressed workspace and persistent identity (`tensor-digest`, `tensor-vault`, `tensor-epoch`, `tensor-identity`, `tensor-index`)

Stores immutable SHA-256 blobs and atomic, journaled epoch snapshots with fork detection and zero background daemons. Across edits, symbols retain persistent identities (`Orbit` and `Worldline`: birth, rename, move, split, merge, retire) inside multi-file workspaces that support private branch mutations, change localization (`Foam`), and structural diffs.

### Graded relations and declarative LSP corroboration (`tensor-relation`, `tensor-adapter`)

Projects workspaces into a unified binary relation graph (`BIND`, `INVOKE`, field planes) with semiring contractions and explicit completeness scopes so a missing edge is never mistaken for proof of absence. Every fact carries an explicit evidence grade (`E0`..`E5`) and provenance channel. `tensor-adapter` bridges any language server over JSON-RPC using config data (`program`, `languageId`, readiness rules) instead of per-language adapter code (available as a Rust library today; wiring into the JSON and Node hosts is tracked on the roadmap).

### Bounded lenses, receipts, and host surfaces (`tensor-receipt`, `tensor-lens`, `tensor-cache`, `tensor-codemode`, `tensor-node`)

Eight task-shaped lenses (`Definitions`, `Calls`, `Dataflow`, and `Architecture` computed directly from parsed source; `Fields`, `Effect`, `Security`, and cross-language `Polyglot` built over caller-supplied external fields and bindings) answer structural questions under explicit node and token budgets (`Exact` matching or graceful `Degrade` with `Hologram` totals). Every view emits an offline-verifiable `Receipt` binding the result digest, source frontier, rule set, evidence grade, and omitted residue. Horizon-aware caching recomputes only invalidated views, exposed through `tensor-codemode` (stateful `CoreSession`, scoped `Capsule` renames, stdio line-JSON CLI) and `tensor-node` (synchronous Node.js N-API module).

## Architecture

```text
Compile-Time        grammar data + declarative scanner + queries --> .tlang
---------------------------------------------------------------------------
Host Surfaces       tensor-codemode · tensor-node                            (L13)
Views & Cache       tensor-receipt · tensor-lens · tensor-cache              (L10-L12)
Semantic & LSP      tensor-identity · index · adapter · relation             (L7-L9)
Public Syntax API   tensor-syntax  (Parser, Tree, Query, tags, store)        (L6)
Universal Engine    tensor-engine  (std-only DFA, LR/Recovery, Query)        (L1-L5)
Storage Primitives  tensor-digest · tensor-vault · tensor-epoch              (L0)
```

- **Zero per-language engine code:** Adding a language adds grammar data in [`recipes/`](recipes/) and one catalog entry in [`catalog.rs`](crates/tensor-syntax/src/facade/catalog.rs), never a `<lang>.rs` parser module.
- **Explicit ownership, zero daemons:** No ambient threads, background watchers, or hidden caches; hosts control every parse, fuel limit, cache, and epoch commit.
- **Compiler-free runtime consumption:** Applications loading `.tlang` files never pull grammar-compiler or regex-compilation dependencies.
- **Zero `tree-sitter` code:** No `tree-sitter` crates, C sources, or vendored parsers anywhere in the workspace; differential verification uses an external black-box oracle.

See [`docs/architecture/README.md`](docs/architecture/README.md) and the interactive [`docs/architecture/tensorast-architecture.html`](docs/architecture/tensorast-architecture.html) diagram for the full system model.

## Quickstart

Check [`rust-toolchain.toml`](rust-toolchain.toml) for the active workspace toolchain. Language features are opt-in; none is embedded by default.

**Rust (`tensor-syntax`)**

```toml
[dependencies]
tensor-syntax = { path = "crates/tensor-syntax", features = ["lang-rust"] }
```

```rust
use tensor_syntax::Language;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let src = "fn add(a: i32) -> i32 { a + 1 }";
    let tree = Language::RUST.parse(src);

    assert_eq!(tree.root_node().kind(), "source_file");
    let names: Vec<_> = tree
        .query("(function_item name: (identifier) @name)")?
        .iter()
        .filter_map(|m| m.get("name")?.utf8_text(src.as_bytes()).ok())
        .collect();
    assert_eq!(names, ["add"]);
    Ok(())
}
```

For stateful parsing, incremental `InputEdit` reparsing, UTF-16 and custom decoders, timeouts, cancellation flags, and loading `.tlang` files at runtime (`Language::from_bytes`), see [`crates/tensor-syntax/CONTRACT.md`](crates/tensor-syntax/CONTRACT.md).

**Coding agents and multi-host calls (`tensor-codemode` / `tensor-node`)**

```json
{"op":"lens","language":"rust","source":"fn add() {}","lens":"definitions","name":"add","budget":8,"mode":"exact","tokens":256}
```

Stateful `core.*` workspace transactions, scoped `Capsule` renames, and synchronous Node.js N-API exports (`parseSexp`, `queryTexts`, `lensView`, `capsuleView`, `coreExecute`) are documented in [`crates/tensor-codemode/CONTRACT.md`](crates/tensor-codemode/CONTRACT.md) and [`crates/tensor-node/CONTRACT.md`](crates/tensor-node/CONTRACT.md).

## Current State

| Metric | Current Alpha state |
|---|---|
| **Shipped languages today** | `40` pinned recipes across programming, config, and markup languages; catalog expands through data-only recipes |
| **Differential parity** | `100%` clean parity and `0` parse errors across `6,115` rows (`99.16%` live non-holdout; `90.05%` aggregate blind holdout) |
| **Zero-dependency progress** | `10 / 15` crates link zero external libraries across all features (`11 / 15` including compiler-free `tensor-engine`) |
| **Host surfaces** | Safe Rust crate (`tensor-syntax`), stdio JSON agent runtime (`tensor-codemode`), Node.js N-API module (`tensor-node`) |
| **Alpha release target** | Downloadable pre-release built from macOS `aarch64` (qualified) and Linux SDK archives, with Windows qualification tracked on the roadmap and sub-millisecond universal parsing following next ([Roadmap](docs/ROADMAP.md)) |

## Drop-In Replacement Status (vs tree-sitter Crates)

<div align="center">
  <a href="docs/known-issues/api-packaging-and-stack.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/dropin-dark.svg" />
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/dropin-light.svg" />
      <img src="docs/assets/dropin-dark.svg" alt="TensorAST live drop-in replacement readiness progress meter" width="900" />
    </picture>
  </a>
</div>

<p align="center"><sub>Overall <strong>75.0%</strong> equal-weight readiness across clean parsing, error recovery, query packs, safe Rust API parity, and platform/registry availability. Syncs live from repository metrics and checklists via <a href="scripts/update_readme_graphics.py"><code>scripts/update_readme_graphics.py</code></a>.</sub></p>

### What works if you drop it in today

- **Safe Rust parsing, trees, edits, and queries:** Core `Language`, `Parser`, `Tree`, `Node`, `TreeCursor`, `InputEdit` / `Tree::reparse`, UTF-8 / UTF-16 / custom `Decode` inputs, `included_ranges`, fuel/timeout/cancellation controls, `Query` / `QueryCursor`, and `tags` (`TagsConfiguration`, `TagsContext`, `#strip!`) mirror the safe Rust surface across all `40` shipped recipes ([Syntax Contract](crates/tensor-syntax/CONTRACT.md)).
- **Clean code and tag extraction:** Valid source across the entire differential corpus matches at `100%` with zero parse errors, and all `35` languages carrying `tags.scm` match reference `tags` output cleanly ([Benchmarks](docs/BENCHMARKS.md)).
- **Zero C toolchain or C FFI needed:** Pure Rust crates with offline `.tlang` files and compiler-free runtime loading (`Language::from_bytes`).

### What you will miss if you drop it in right now

| Missing or unfinished area | What happens today | Where it is tracked |
|---|---|---|
| **No `crates.io` or `npm` release yet** | Cargo projects must depend on a Git checkout or extracted Alpha SDK archive (`TensorAST-sdk-alpha.tar.gz`) instead of adding `crates.io` versions; `crates/tensor-node` needs a `package.json`, `.d.ts` types, and npm publish | [API & packaging](docs/known-issues/api-packaging-and-stack.md#drop-in-platform-and-registry-readiness) |
| **Platform & language binding gaps** | Qualified on macOS `aarch64` (`node_core.js` + full SDK run) and Linux `x86_64` (`node_core.js` + workspace tests; SDK refresh pending). **Windows**, **WebAssembly (`wasm32`)**, **Python**, **Go**, and **C** bindings are not shipped yet | [Roadmap](docs/ROADMAP.md#bindings-and-platforms) |
| **Five safe-API behavioral differences** | `Language::subtypes_for_supertype` can return subsets vs declared supertypes; `Tree::changed_ranges` missed `38 / 489` reference edit sweeps; directive-only queries skip cursor start bounds (`emit_directives`); public parser state IDs and lookahead order differ; `bash` heredoc children and tiny-input progress cadence diverge on edge probes | [API gaps](docs/known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps) |
| **Incomplete query packs & no HTML highlighter crate** | `35 / 40` recipes ship `tags.scm` (missing `css`, `hcl`, `html`, `json`, `tsx_v0_20_3`) and `35 / 40` ship `highlights.scm` (missing `hcl`, `kotlin`, `perl`, `tsx_v0_20_3`, `yaml_v0_5_0`); there is no separate `tree-sitter-highlight` HTML/theme renderer crate | [API & packaging](docs/known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification) |
| **Malformed-code error recovery tail** | Broken syntax still produces different `ERROR` / `MISSING` recovery trees on `45` fixable non-holdout cases (`99.16%` live parity; `90.05%` blind holdout) because single-stack symbolic recovery differs from GLR tiebreaks | [Recovery & parity](docs/known-issues/recovery-and-parity.md) |
| **Cold load & large-file speed targets** | Multi-megabyte `.tlang` cold activation (`1.10 ms` to `1.25 ms`) and outlier `cpp` / `perl` / `dart` / `moonbit` files are above the Post-Alpha `<1 ms` target (`17 / 31` 2 KB files meet `<1 ms` cold today) | [Performance & compiler](docs/known-issues/performance-and-compiler.md) |
| **No raw C ABI (`TSParser*` / `c_lib`)** | Intentionally omitted: C extensions, `extern "C"` parser symbols, and runtime C FFI hooks are not mirrored or compiled | [Syntax Contract](crates/tensor-syntax/CONTRACT.md#status-and-limits) |

## Languages and Offline Distribution

Each recipe in [`recipes/`](recipes/) pins upstream grammar sources, digests, and attribution. Cargo builds verify and embed only enabled language features, compiled `.tlang` files run offline, and uncataloged `.tlang` files load directly at runtime. Request or contribute new languages via [`.github/ISSUE_TEMPLATE/add-language.yml`](.github/ISSUE_TEMPLATE/add-language.yml).

```sh
sh scripts/verify-sdk.sh --check .
sh scripts/verify-sdk.sh --run .
```

Use `tensorast add --all --from <mirror>` to pre-seed an offline store, and run [`crates/tensor-syntax/examples/consumer.rs`](crates/tensor-syntax/examples/consumer.rs) to exercise queries, edits, and artifact refusal end to end. Extracted SDK archives carry only `LICENSE`, `NOTICE.md`, `THIRD-PARTY-GRAMMARS.md`, `README.md`, `rust-toolchain.toml`, `scripts/verify-sdk.sh`, `mini.tlang`, and `packages/`; repository `docs/` links resolve in a checkout.

## Roadmap and Known Issues

<div align="center">
  <a href="docs/ROADMAP.md">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/roadmap-dark.svg" />
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/roadmap-light.svg" />
      <img src="docs/assets/roadmap-dark.svg" alt="TensorAST live roadmap and known issues progress tracker" width="900" />
    </picture>
  </a>
</div>

| Track | Active roadmap and open issues |
|---|---|
| **Zero-dependency native Rust** | Replace remaining external crates (`serde_json`, `regex-syntax`, `miniz_oxide`, `bumpalo`, `indexmap`, `streaming-iterator`, and OS glue) so every runtime and workspace layer builds dependency-free ([Roadmap](docs/ROADMAP.md), [API & packaging](docs/known-issues/api-packaging-and-stack.md)) |
| **Recovery and lexer convergence** | Close remaining malformed-input GLR tiebreak tails (`45` fixable diffs) through unified lexical lending and monotone return ordering ([Recovery & parity](docs/known-issues/recovery-and-parity.md), [Dead ends](docs/known-issues/dead-ends.md)) |
| **Sub-millisecond engine speed** | Bring cold `.tlang` activation and large-file parses under 1 ms, shrink compiler table-cell peaks, and fix workspace test latency ([Performance & compiler](docs/known-issues/performance-and-compiler.md)) |
| **Expanding languages and bindings** | Grow far beyond the initial shipped catalog through data-only recipes and add Python, Go, C ABI, and WebAssembly bindings alongside Linux, macOS, and Windows support ([Roadmap](docs/ROADMAP.md)) |
| **Agent and workspace efficiency** | Ultra-compact CLI projections, exact token accounting, incremental LSP `didChange` sessions, and causal caching for coding agents ([Known Issues](docs/KNOWN_ISSUES.md), [Roadmap](docs/ROADMAP.md)) |
| **Formal verification (TLA+ & Lean)** | Model-check epoch crash-safety, fuel-bounded recovery termination, and cache invalidation in TLA+; prove `.tlang` validator soundness, incremental reuse equivalence, and semantic relation/receipt laws in Lean ([Roadmap](docs/ROADMAP.md#formal-verification-tla-and-lean)) |

The graphic above syncs directly from [`docs/ROADMAP.md`](docs/ROADMAP.md), [`docs/known-issues/`](docs/KNOWN_ISSUES.md), [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md), [`recipes/`](recipes/), and [`Cargo.toml`](Cargo.toml) via [`scripts/update_readme_graphics.py`](scripts/update_readme_graphics.py).

## Documentation

| Document | Scope |
|---|---|
| [Architecture](docs/architecture/README.md) · [Interactive Diagram](docs/architecture/tensorast-architecture.html) | System laws, workspace layers (`L0-L13`), compiler pipeline, lexer, runtime, recovery, `.tlang` layout |
| [Benchmarks & Verification](docs/BENCHMARKS.md) | Parity ledger (`6,115` rows), runtime latency, compile envelope, test audit |
| [Roadmap](docs/ROADMAP.md) | Parallel tracks for zero-dep Rust, speed, recovery, languages, bindings, semantics, and formal verification |
| [Known Issues](docs/KNOWN_ISSUES.md) | Open parity diffs, latency gaps, packaging tasks, and closed dead ends |
| [Syntax Contract](crates/tensor-syntax/CONTRACT.md) · [Engine Contract](crates/tensor-engine/CONTRACT.md) | Public Rust API, offline store, feature flags, compilation, and determinism |
| [CodeMode Contract](crates/tensor-codemode/CONTRACT.md) · [Node Contract](crates/tensor-node/CONTRACT.md) | JSON agent runtime, `core.*` workspace transactions, and synchronous N-API surface |
| [Contributing](CONTRIBUTING.md) | Issue filing, adding languages, invariant checks, and PR standards |
| [License](LICENSE) · [Notice](NOTICE.md) · [Third-Party Grammars](THIRD-PARTY-GRAMMARS.md) | MIT license and per-grammar upstream attribution |
