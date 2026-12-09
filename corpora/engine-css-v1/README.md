# css engine parity corpus v1

Pin: tree-sitter-css v0.20.0 / 98c7b3dceb24f1ee17f1322f3947e55638251c37; `ta-oracle-old`, runtime 0.27.1.
Grammar SHA-256: `f62b6b06922668bb8449806bb529f1c372dcf02c55f73940eafaece69c929fbe` (vendored `grammars/css/grammar.json`).

38 valid inputs; 0 empty or oracle-error candidates excluded.
Input sections from upstream `tree-sitter-css` (`98c7b3dceb24f1ee17f1322f3947e55638251c37`) `test/corpus` plus realistic handwritten files.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs
retain the MIT notice in `../../grammars/css/LICENSE`.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-old css --batch2 corpora/engine-css-v1 css
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
