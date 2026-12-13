# TensorAST Architecture Documentation

TensorAST is a universal, zero-per-language syntax and structural workspace stack written in Rust (active channel pinned in [`rust-toolchain.toml`](../../rust-toolchain.toml), MSRV floor `1.95` enforced in [`Cargo.toml`](../../Cargo.toml), `edition = 2024`, `#![forbid(unsafe_code)]` across the engine, identity, index, adapter, and storage crates). One budgeted grammar compiler builds validated binary language images (`.tlang`), one std-only single-stack runtime parses every language without GLR or language-specific branches, and layers `L7..L13` build content-addressed semantic identity, workspaces, graded relations, receipts, lenses, causal caches, and host bindings strictly above the syntax facade.

## System Laws

1. **Zero-Per-Language Engine:** Adding a language changes data (`grammars/`, `recipes/`, one `catalog.rs` row) only, never parser, lexer, recovery, or semantic code. Enforced mechanically by [`scripts/check_invariants.py`](../../scripts/check_invariants.py).
2. **One Pass, Bounded Fuel, Zero GLR:** Normal parsing maintains one shift/reduce stack (`Vec<Entry>`) and builds one reduction rope before linear public-view projection. Declared LR conflicts use compiled `DecisionPlan`s; syntax errors explore tree-free symbolic summaries over `Work` fuel.
3. **Zero `tree-sitter` Dependencies:** No C library, generated parser crate, or runtime symbol from `tree-sitter` exists in workspace manifests or lockfiles. External oracle binaries are strictly black-box differential test fixtures.
4. **Runtime Packaging Discipline:** Runtime parsing (`default-features = false`) contains zero compiler, `serde_json`, or `regex-syntax` payloads. External scanner behaviors use reusable primitives configured per language as data.
5. **Sub-1ms Latency Law (Post-Alpha):** Sub-1ms universal end-to-end latency is the explicit Post-Alpha optimization phase once Alpha qualification and parity converge.

## Architecture Document Map

| Document | Scope | Key Focus |
|---|---|---|
| [Workspace Layers & Boundaries](layers.md) | `Cargo.toml`, `crates/*` (`L0..L13`, `L99`) | Dependency DAG, crate file inventory, and sanctioned intra-engine seams |
| [Storage, Facade, Semantic & Host Stack](stack.md) | `L0`, `L6..L13`, `L99`, SDK packaging | Content-addressed storage, `.tlang` distribution, semantic identity/relations/lenses, CodeMode, Node N-API |
| [Universal Compiler Pipeline](compiler.md) | `tensor-engine` (`feature = "compiler"`) | Eight-stage budgeted grammar lowering, LR(1) provenance, conflict resolution, and assembly |
| [Byte Lexer & Unified Masked DFA](lexer.md) | `lexgen/`, `lexer/`, `parse/input/receiver.rs` | Mode interning, closer/pattern loans, `UnifiedDfa`, external arbitration, layout fallback |
| [Universal Runtime Driver](runtime.md) | `parse/`, `scan/`, `tree/`, `query/` | Single-stack shift/reduce loop, transactional scanner primitives, incremental reuse, `QueryWalk` |
| [Bounded Symbolic Recovery](recovery.md) | `parse/recovery/`, `compile/assemble/end_cells.rs` | Acyclic recovery DAG (`facts -> publish`), `EndBorrowClass`, `RecoveryDag`, session/EOF arbitration |
| [Recovery for 100 More Languages](recovery-plan.md) | Return admission and future recipe qualification | Damage estimates, pilot results, and rollout criteria |
| [Language File Wire Format Specification](wire-format.md) | `langfile/`, `scan/langfile.rs` | 184B header, 7 aligned sections, `wire::Budget`, lazy proof bitsets, format upgrades, `prepared_identity()` |
| [Architecture Diagram (Interactive HTML)](tensorast-architecture.html) | Full workspace (`262` source files, `14` families; [live on GitHub Pages](https://adityavg13.github.io/TensorAST/)) | Visual pipeline, contracts, verification status, static reference inventory |
| [Benchmarks & Verification Ledger](../BENCHMARKS.md) | Parity, runtime latency, compile envelope, test audit | Grounded measurements and exact pass/fail status for the Alpha checkpoint |
| [Known Issues & Open Work](../KNOWN_ISSUES.md) | Engine, compiler, API, packaging, L0 and L7-L13 | Contributor task checklists, remaining recovery diffs, and disproved approaches |
| [Roadmap](../ROADMAP.md) | Fluid parallel workstreams | Zero-dependency native rewrites, speed, recovery, languages, bindings, token-efficient workspaces, and formal verification |
| [Contributing Guide](../../CONTRIBUTING.md) | Issue templates and PR standard | Project invariants, testing expectations, and plain-English PR explanations |

## Primary Crate Contracts

Every workspace crate carries a checked-in `CONTRACT.md` defining its exact public surface, refusal model, and dependency boundary:

- **Primitives (`L0`):** [tensor-digest](../../crates/tensor-digest/CONTRACT.md), [tensor-vault](../../crates/tensor-vault/CONTRACT.md), [tensor-epoch](../../crates/tensor-epoch/CONTRACT.md)
- **Syntax Core (`L1`, `L6`):** [tensor-engine](../../crates/tensor-engine/CONTRACT.md) (+ [scanner inventory](../../crates/tensor-engine/src/scan/INVENTORY.md)), [tensor-syntax](../../crates/tensor-syntax/CONTRACT.md)
- **Semantic Stack (`L7..L12`):** [tensor-identity](../../crates/tensor-identity/CONTRACT.md), [tensor-index](../../crates/tensor-index/CONTRACT.md), [tensor-adapter](../../crates/tensor-adapter/CONTRACT.md), [tensor-relation](../../crates/tensor-relation/CONTRACT.md), [tensor-receipt](../../crates/tensor-receipt/CONTRACT.md), [tensor-lens](../../crates/tensor-lens/CONTRACT.md), [tensor-cache](../../crates/tensor-cache/CONTRACT.md)
- **Host & Harness (`L13`, `L99`):** [tensor-codemode](../../crates/tensor-codemode/CONTRACT.md), [tensor-node](../../crates/tensor-node/CONTRACT.md), [tensor-measure](../../crates/tensor-measure/CONTRACT.md)
