<div align="center">

<h1>TensorAST</h1>

<p><em><strong>T</strong>able-<strong>E</strong>ncoded <strong>N</strong>ative <strong>S</strong>tack &amp; <strong>O</strong>ffline <strong>R</strong>untime for <strong>A</strong>bstract <strong>S</strong>yntax <strong>T</strong>rees</em></p>

<p><strong>One Rust parser and code-intelligence runtime for programming languages.</strong><br/>Languages compile to <code>.tlang</code> data, not per-language code.</p>

<p>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-1.95%2B%20(Edition%202024)-d97706?style=flat-square&labelColor=1f2328" alt="Rust 1.95+ (Edition 2024)" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-2563eb?style=flat-square&labelColor=1f2328" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/engine-unsafe%20forbidden-16a34a?style=flat-square&labelColor=1f2328" alt="engine: unsafe forbidden" />
  <a href="https://github.com/AdityaVG13/TensorAST/releases"><img src="https://img.shields.io/badge/Release-v0.1.1%20(Alpha)-6b7280?style=flat-square&labelColor=1f2328" alt="Release: v0.1.1 (Alpha)" /></a>
</p>

<p>
  <a href="https://adityavg13.github.io/TensorAST/">Live Architecture</a> &middot;
  <a href="docs/architecture/README.md">Architecture Docs</a> &middot;
  <a href="docs/BENCHMARKS.md">Benchmarks</a> &middot;
  <a href="docs/ROADMAP.md">Roadmap</a> &middot;
  <a href="docs/KNOWN_ISSUES.md">Known Issues</a> &middot;
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

</div>

Most code tools split into two heavy worlds: bundling one generated C parser per language (native toolchains, slow backtracking on broken files, C FFI) or running a separate background daemon per language just to inspect code structure.

TensorAST treats **languages as data**. Grammars, declarative scanner rules, and query packs compile ahead of time into portable `.tlang` files executed by one `std`-only Rust engine with `#![forbid(unsafe_code)]`, zero GLR tree cloning, and explicit work limits on every parse.

Because every language runs through the same engine, incremental reparsing on edits, pattern queries, symbol tracking across renames and moves, optional language-server checks, hash-checked result proofs, and token-budgeted code summaries work the same way across all 41 languages.

## Architecture

<div align="center">
  <a href="https://adityavg13.github.io/TensorAST/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/architecture-dark.svg" />
      <source media="(prefers-color-scheme: light)" srcset="docs/assets/architecture-light.svg" />
      <img src="docs/assets/architecture-dark.svg" alt="TensorAST System Architecture across compile plane, wire v12 storage, runtime driver, recovery zone, and semantic stack" width="900" />
    </picture>
  </a>
</div>

<p align="center"><sub>Click the diagram to open the <a href="https://adityavg13.github.io/TensorAST/">live interactive architecture explorer</a> (279 source files across 17 crates, layer contracts, and verification status), or read <a href="docs/architecture/README.md"><code>docs/architecture/README.md</code></a>.</sub></p>

- **Zero per-language engine code:** Adding a language adds grammar data in [`recipes/`](recipes/) and one catalog row in [`catalog.tsv`](crates/tensor-syntax/catalog.tsv), never a `<lang>.rs` parser module.
- **Explicit ownership, zero daemons:** No ambient threads, background watchers, or hidden caches; callers own every parse, fuel limit, cache, and epoch commit.
- **Compiler-free runtime consumption:** Applications loading `.tlang` files (`default-features = false`) never pull grammar-compiler or regex-compilation dependencies.
- **Zero `tree-sitter` code in the workspace:** No `tree-sitter` crates, C sources, or vendored parsers appear in workspace manifests or lockfiles; differential tests run against an external black-box oracle (enforced across manifests, lockfiles, recipes, origins, store code, and fetch scripts by [`scripts/check_invariants.py`](scripts/check_invariants.py)).

## What TensorAST Provides

| Layer | Crates | What it gives you |
|---|---|---|
| **Universal syntax & queries** (`L1`, `L6`) | `tensor-engine`, `tensor-syntax` | Single-stack LR parser with bounded error recovery (`ERROR` / `MISSING`, no tree cloning), offline `.tlang` loading (`Language::from_bytes`), opt-in gzip embedding (`embed-compressed`), `Parser`, `Tree`, `Node`, `TreeCursor`, `InputEdit`, `Query`, and `tags`. |
| **Content-addressed storage & identity** (`L0`, `L7`) | `tensor-digest`, `tensor-vault`, `tensor-epoch`, `tensor-identity` | Immutable SHA-256 blob storage and atomic journaled snapshots (`EpochStore`) with fork detection. Tracks persistent symbol identity across edits, renames, moves, splits, merges, and deletions (`Orbit` and `Worldline`). |
| **Workspace graph & LSP bridge** (`L8`, `L9`) | `tensor-index`, `tensor-adapter`, `tensor-relation` | Multi-file workspaces with private edit branches and narrow change tracking (`Foam`), unified call/binding relation graphs (`BIND`, `INVOKE`, field planes) with confidence grades (`E0..E5`) separating syntax guesses from language-server-verified facts, and a data-driven LSP bridge (Rust library today). |
| **Bounded lenses, receipts & hosts** (`L10..L13`) | `tensor-receipt`, `tensor-lens`, `tensor-cache`, `tensor-codemode`, `tensor-node`, `tensor-ffi`, `bindings/go` | Eight token-budgeted code views (`Definitions`, `Calls`, `Dataflow`, `Architecture`, `Fields`, `Effect`, `Security`, `Polyglot`), offline-verifiable hash proofs (`Receipt`), invalidation-aware caching, stdio JSON CLI (`tensor-codemode`), Node.js N-API addon (`tensor-node`), C99 ABI (`tensor-ffi`), and Go bindings (`bindings/go`). |

## Quickstart

Requires Rust `1.95+` (Edition 2024; active workspace channel pinned in [`rust-toolchain.toml`](rust-toolchain.toml)). Language features are opt-in and none are embedded by default.

**Rust (`tensor-syntax`)**

```toml
[dependencies]
# Note: tag `v0.1.1` is the Alpha source checkpoint. Newer features (`protobuf`,
# native gzip, C99/Go bindings, stale-image receipts, Windows CI) live on `main`.
# Fast zero-copy static tables (compiler-free runtime: default-features = false)
tensor-syntax = { git = "https://github.com/AdityaVG13/TensorAST", tag = "v0.1.1", default-features = false, features = ["lang-rust"] }

# Or shrink embedded language tables ~4x to 6.4x with opt-in gzip compression:
# tensor-syntax = { git = "https://github.com/AdityaVG13/TensorAST", tag = "v0.1.1", default-features = false, features = ["embed-compressed", "lang-rust"] }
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

**Go (`bindings/go`) and C99 FFI (`tensor-ffi`)**

```sh
cargo build --profile release-ffi -p tensor-ffi
cd bindings/go && go test -v -race ./...
```

Always build the FFI library with `--profile release-ffi` (which keeps `panic = "unwind"` so Rust panics convert cleanly into `TA_ERR_PANIC` / `ErrPanic`). Tested in Linux `x86_64` CI; see [`bindings/go/README.md`](bindings/go/README.md) and [`crates/tensor-ffi/CONTRACT.md`](crates/tensor-ffi/CONTRACT.md).

## Current State

| Metric | Current state on `main` (post-`v0.1.1`) |
|---|---|
| **Shipped languages today** | `41` pinned recipes across programming, config, and markup languages; catalog expands through data-only recipes |
| **Differential parity (Alpha checkpoint)** | `100%` clean parity and `0` parse errors across `6,115` rows (`99.16%` live non-holdout; `90.05%` aggregate blind holdout) |
| **Zero-dependency progress** | `15 / 17` crates have no direct external build or runtime dependencies across all features (`16 / 17` including compiler-free `tensor-engine`) |
| **Integrity & formal checks** | Build-time version-independent `receipts.tsv` checks all `41 / 41` shipped images (`284` rows); bounded TLC-checked TLA+ models in [`formal/`](formal/README.md) pass `12 / 12` checks for epoch safety and parser fuel |
| **Toolchain & binary size** | Rust `1.95+` floor enforced in CI; Alpha `all-languages` compressed from `125 MiB` to `19 MiB` (macOS arm64) with `embed-compressed` |
| **Releases & hosts** | Prebuilt SDK + macOS/Linux `.node` binaries on [`alpha`](https://github.com/AdityaVG13/TensorAST/releases/tag/alpha); Cargo source checkpoint on [`v0.1.1`](https://github.com/AdityaVG13/TensorAST/releases/tag/v0.1.1); Windows CI builds/tests/Node smoke verified (SDK/release artifacts tracked on [Roadmap](docs/ROADMAP.md)) |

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

<p align="center"><sub>Overall equal-weight readiness across clean parsing, error recovery, query packs, safe Rust API parity, and platform/registry availability. Generated from repository metrics, the open checklists and the closed counts in <a href="docs/progress.toml"><code>docs/progress.toml</code></a> via <a href="scripts/update_readme_graphics.py"><code>scripts/update_readme_graphics.py</code></a>.</sub></p>

### What works if you drop it in today

- **Safe Rust parsing, trees, edits, and queries:** Core `Language`, `Parser`, `Tree`, `Node`, `TreeCursor`, `InputEdit` / `Tree::reparse`, UTF-8 / UTF-16 / custom `Decode` inputs, `included_ranges`, fuel/timeout/cancellation controls, `Query` / `QueryCursor`, and `tags` (`TagsConfiguration`, `TagsContext`, `#strip!`) mirror the safe Rust surface across all `41` shipped recipes ([Syntax Contract](crates/tensor-syntax/CONTRACT.md)).
- **Clean code and tag extraction:** Valid source across the entire differential corpus matches at `100%` with zero parse errors, and all `39` languages carrying `tags.scm` match reference `tags` output cleanly ([Benchmarks](docs/BENCHMARKS.md)).
- **Zero C toolchain needed for the Rust core:** Pure Rust crates with offline `.tlang` files, compiler-free runtime loading (`Language::from_bytes`), and optional gzip embedding (`embed-compressed`). For non-Rust hosts, [`crates/tensor-ffi`](crates/tensor-ffi/CONTRACT.md) provides an optional C99 ABI (`--profile release-ffi`) backing first-party [Go bindings](bindings/go/README.md).

### What you will miss if you drop it in right now

| Missing or unfinished area | What happens today | Where it is tracked |
|---|---|---|
| **No `crates.io` or `npm` release yet** | Cargo projects pin Git tag `v0.1.1` or extract `TensorAST-sdk-alpha.tar.gz`; `crates/tensor-node` has its `package.json`, `.d.ts` types and loader but is not published to npm | [API & packaging](docs/known-issues/api-packaging-and-stack.md#drop-in-platform-and-registry-readiness) |
| **Platform & language binding gaps** | Qualified on macOS `aarch64` (`node_core.js` + full SDK run), Linux `x86_64` (`node_core.js` + workspace tests + Go/C99 FFI CI; SDK refresh pending), and Windows `x86_64-pc-windows-msvc` CI (workspace tests + `node_core.js`; SDK extraction and live bootstrap pending). **Go** and **C99 ABI** bindings are shipped in [`bindings/go`](bindings/go/README.md) and [`crates/tensor-ffi`](crates/tensor-ffi/CONTRACT.md) (Linux CI qualified; macOS/Windows Go CI pending); **WebAssembly (`wasm32`)** and **Python** bindings are not shipped yet | [Roadmap](docs/ROADMAP.md#bindings-and-platforms) |
| **Safe-API behavioral differences** | Parser state numbering and lookahead order, `Node::field_name_for_child` under hidden non-terminal extras, and two capture-pair predicates still differ from the reference | [API gaps](docs/known-issues/api-packaging-and-stack.md#public-syntax-query-and-edit-api-gaps) |
| **No HTML highlighter crate** | Every recipe ships `highlights.scm` (`41 / 41`) and every language with definitions or references ships `tags.scm` (`39 / 39`; `html` and `json` have none in the tags sense, see [grammars/README.md](grammars/README.md#issue-8-query-pack-audit-2026-12-15)), but there is no separate `tree-sitter-highlight` HTML/theme renderer crate | [API & packaging](docs/known-issues/api-packaging-and-stack.md#packaging-and-platform-qualification) |
| **Malformed-code error recovery tail** | The [shared repair replay](docs/architecture/recovery-plan.md#shared-repair-replay) leaves one of the post-pilot cases unresolved (`perl 663`). The historical score also counts a stale Go pin (`3804`) and three quarantined HCL rows. Some [external-grammar edits](docs/architecture/recovery-plan.md#one-hundred-external-specifications) still produce different trees. | [Recovery & parity](docs/known-issues/recovery-and-parity.md) |
| **Cold load & large-file speed targets** | Multi-megabyte `.tlang` cold activation (`1.10 ms` to `1.25 ms`) and the slowest per-byte parses sit above the Post-Alpha `<1 ms` target (`17 / 31` 2 KB files meet `<1 ms` cold today) | [Performance & compiler](docs/known-issues/performance-and-compiler.md) |
| **No tree-sitter raw C ABI (`TSParser*` / `c_lib`)** | Intentionally omitted in `tensor-syntax`: tree-sitter's `TSParser*` / `c_lib` symbols are not mirrored (TensorAST ships its own C99 ABI in [`crates/tensor-ffi`](crates/tensor-ffi/CONTRACT.md)) | [Syntax Contract](crates/tensor-syntax/CONTRACT.md#status-and-limits) · [FFI Contract](crates/tensor-ffi/CONTRACT.md) |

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
| **Zero-dependency native Rust** | Replace or isolate the remaining external dependencies (`regex-syntax`, `napi`, `napi-derive`, and `napi-build`) so every runtime and workspace layer builds dependency-free ([Roadmap](docs/ROADMAP.md), [API & packaging](docs/known-issues/api-packaging-and-stack.md)) |
| **Recovery and lexer convergence** | Simplify return ordering and measure recovery on fresh, isolated inputs ([Recovery & parity](docs/known-issues/recovery-and-parity.md), [Dead ends](docs/known-issues/dead-ends.md)) |
| **Sub-millisecond engine speed** | Bring cold `.tlang` activation and large-file parses under 1 ms, shrink compiler table-cell peaks, and fix workspace test latency ([Performance & compiler](docs/known-issues/performance-and-compiler.md)) |
| **Expanding languages and bindings** | Grow beyond the initial 41-language catalog through data-only recipes and expand beyond C99 FFI / Go / Node.js to Python and WebAssembly bindings alongside Linux, macOS, and Windows support ([Roadmap](docs/ROADMAP.md)) |
| **Agent and workspace efficiency** | Ultra-compact CLI projections, exact token accounting, broader LSP evidence, and views that persist across sessions for coding agents ([Known Issues](docs/KNOWN_ISSUES.md), [Roadmap](docs/ROADMAP.md)) |
| **Formal verification (TLA+ & Lean)** | Model-check epoch crash-safety, fuel-bounded recovery termination, and cache invalidation in TLA+; prove `.tlang` validator soundness, incremental reuse equivalence, and semantic relation/receipt laws in Lean ([Roadmap](docs/ROADMAP.md#formal-verification-tla-and-lean)) |

The graphic above syncs directly from [`docs/ROADMAP.md`](docs/ROADMAP.md), [`docs/known-issues/`](docs/KNOWN_ISSUES.md), [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md), [`recipes/`](recipes/), and [`Cargo.toml`](Cargo.toml) via [`scripts/update_readme_graphics.py`](scripts/update_readme_graphics.py).

## Documentation

| Document | Scope |
|---|---|
| [Live Architecture](https://adityavg13.github.io/TensorAST/) · [Architecture Docs](docs/architecture/README.md) | Interactive workspace explorer, system laws, layers (`L0-L13`), compiler pipeline, lexer, runtime, recovery, `.tlang` layout |
| [Benchmarks & Verification](docs/BENCHMARKS.md) | Parity ledger (`6,115` rows), runtime latency, compile envelope, test audit |
| [Roadmap](docs/ROADMAP.md) & [GitHub Issues](https://github.com/AdityaVG13/TensorAST/issues) | Parallel tracks and curated contributor issues across `area:*` labels |
| [Known Issues](docs/KNOWN_ISSUES.md) | Open parity diffs, latency gaps, packaging tasks, and closed dead ends |
| [Syntax Contract](crates/tensor-syntax/CONTRACT.md) · [Engine Contract](crates/tensor-engine/CONTRACT.md) | Public Rust API, offline store, feature flags, compilation, and determinism |
| [CodeMode Contract](crates/tensor-codemode/CONTRACT.md) · [Node Contract](crates/tensor-node/CONTRACT.md) · [FFI Contract](crates/tensor-ffi/CONTRACT.md) | JSON agent runtime, `core.*` workspace transactions, synchronous N-API surface, and C99 FFI / [Go bindings](bindings/go/README.md) |
| [Formal Models](formal/README.md) | Bounded TLA+ models and mutant checks for epoch publication and parser fuel accounting |
| [Contributing](CONTRIBUTING.md) | Issue filing, adding languages, invariant checks, and PR standards |
| [License](LICENSE) · [Notice](NOTICE.md) · [Third-Party Grammars](THIRD-PARTY-GRAMMARS.md) | MIT license and per-grammar upstream attribution |
