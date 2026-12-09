# json engine parity corpus v1

Pin: tree-sitter-json v0.20.2 / c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2; `ta-oracle-old`, runtime 0.27.1.
Grammar SHA-256: `fd9dc11a4c1a232267afb6227b5ca1e07c1c7f85ef0c5b37f7e9fa47f7e01624` (vendored `grammars/json/grammar.json`).

9 valid inputs; 0 empty or oracle-error candidates excluded.
Input sections from upstream `tree-sitter-json` (`c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2`) `test/corpus` plus realistic handwritten files.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs
retain the MIT notice in `../../grammars/json/LICENSE`.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-old json --batch2 corpora/engine-json-v1 json
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
