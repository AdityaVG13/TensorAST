# Contributing to TensorAST

TensorAST welcomes both issues and pull requests across the whole stack: runtime speed, malformed-input error recovery, lexer and compiler work, replacing remaining third-party crates with native Rust, adding language recipes (`.tlang`), building bindings, and making the semantic workspace faster and cheaper for agents to query.

Before writing code or filing a ticket, four documents give you the layout of the repository:

- [Architecture overview](docs/architecture/README.md): core system laws, subsystem deep dives, and an interactive diagram of the workspace.
- [Roadmap](docs/ROADMAP.md): nine parallel workstreams organized by topic rather than sequential milestones.
- [Known issues](docs/KNOWN_ISSUES.md): active checklists for recovery parity, test and runtime speed, public API compatibility, and packaging.
- [Dead ends log](docs/known-issues/dead-ends.md): experiments and recovery heuristics that were already tested and reverted. Check this before changing `lexgen/`, `parse/recovery/`, or `lr/`.
- Known issues and the roadmap list open items only. Closing an item deletes its line and adds 1 to its group in [`docs/progress.toml`](docs/progress.toml) in the same commit. Then run `python3 scripts/update_readme_graphics.py` and commit the regenerated SVGs. Each item names a shared engine mechanism; case numbers are reproducers, never the scope of a fix.

Every crate in `crates/` also ships a `CONTRACT.md` describing its public surface, error model, module boundaries, and limits.

## Opening an issue

Bug reports, performance profiles, dependency replacements, API requests, and new language proposals are all welcome.

Use [Workstream task or improvement](.github/ISSUE_TEMPLATE/workstream.yml) for general engineering work, matching the issue to one of the `area:*` roadmap labels (`area:zero-deps`, `area:speed`, `area:recovery`, `area:lexer-compiler`, `area:languages`, `area:api`, `area:bindings-platforms`, `area:semantic-workspace`, `area:formal-verification`).

Use [Add a language](.github/ISSUE_TEMPLATE/add-language.yml) when requesting or contributing a grammar. TensorAST ships languages as data (`grammar.json`, optional declarative `scanner.json` and `.scm` query packs, a compiled `.tlang` artifact, and one selection row in [`crates/tensor-syntax/catalog.tsv`](crates/tensor-syntax/catalog.tsv)) rather than per-language Rust parser code.

## Rules every change must keep

1. **Zero per-language engine code:** Parser, lexer, recovery, and semantic logic must never branch on a language name, grammar path, file extension, or grammar-specific node string. Put language behavior into grammar data, declarative scanner configuration, or query packs.
2. **Zero `tree-sitter` dependencies:** TensorAST depends on no `tree-sitter` package. No `tree-sitter` crate, npm package, C source, or generated parser symbol belongs in workspace manifests or lockfiles. Recipes accept only pinned 40-character git commit SHAs (`source git`), with no `crate` or `npm` package sources anywhere in recipes, store code, or fetch scripts. Upstream reference binaries exist strictly as external black-box differential test fixtures.
3. **One pass, single stack, bounded fuel:** Normal parsing keeps one shift/reduce stack without GLR tree cloning. Every loop that scales with input or grammar size charges explicit fuel (`Invocation`, `Work`, or `CompileLimits`), aborts cleanly on refusal, and avoids background threads or daemons.
4. **Safe Rust and strict layering:** Respect `#![forbid(unsafe_code)]` across the engine, identity, index, adapter, relation, receipt, lens, cache, codemode, and L0 storage crates. Dependencies only point downward (`L0 -> L1 -> L6 -> L7-L13`; see [the layers guide](docs/architecture/layers.md)).
5. **Blind holdout isolation:** Never inspect, trace, or publish per-language or per-row parity data for held-out grammars. Evaluate changes using synthetic grammar tests, non-holdout diagnostics, and aggregate counts.

## Opening a pull request

Keep pull requests focused on one clear bug fix, mechanism, optimization, dependency replacement, or language recipe so reviewers can trace every effect cleanly.

### How to explain your pull request

If you are writing a PR description, or if an AI coding agent is reading this repository to prepare or review a PR, write the explanation as if you are defending a PhD thesis at MIT in front of sharp reviewers outside your immediate subfield. Every design choice must stand up to deep technical scrutiny, yet the explanation itself needs to be clear, direct, and easy to follow in plain English with zero unnecessary jargon.

Cover these four points in plain language so a reviewer does not have to reverse-engineer your diff to understand what happened:

1. **The root problem:** Explain what was broken or missing, where it showed up, and why the old code behaved that way.
2. **Why this design works:** Walk through your approach step by step and explain why you chose it over other alternatives you considered or ruled out.
3. **Scope, tradeoffs, and edge cases:** State plainly what this change affects, what assumptions it relies on, and any cases it intentionally does not solve.
4. **How you verified it:** Show the exact checks, synthetic test cases, and measurements you ran after your final edit, including any known limits of those runs.

If an AI agent writes or summarizes a pull request here, vague summaries, filler praise, and hand-waving over failing edge cases are not acceptable. Explain the real mechanism clearly enough that a human engineer can verify every claim against the code.

### Tests and documentation

- For changes inside `crates/tensor-engine/`, include minimal abstract-grammar synthetic unit tests (`<15` tokens) covering positive behavior, negative controls, compiled `Language` vs `Language::from_bytes` agreement, and `Invocation` fuel refusal where applicable.
- When changing public behavior, module boundaries, .tlang format, or build steps, update the affected crate's `CONTRACT.md` and the matching guide under `docs/architecture/`.

## Verification checklist before submitting

Run these checks locally or on your Linux build host after your final edit:

- [ ] `python3 scripts/check_invariants.py --strict-docs && git diff --check` passes with zero violations.
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` (plus `-p tensor-engine --no-default-features` for engine or runtime changes) passes cleanly.
- [ ] `cargo test --workspace --profile test-fast` (and `cargo test -p tensor-syntax --no-default-features --features all-languages --test api` when touching runtime or facade code) passes.
- [ ] Any recovery, lexer, or LR compiler work checks [`docs/known-issues/dead-ends.md`](docs/known-issues/dead-ends.md) and adds regression controls.
- [ ] The PR description explains the problem, design reasoning, alternatives/tradeoffs, and verification in plain, jargon-free detail.
