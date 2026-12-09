# yaml engine parity corpus v1

Pin: tree-sitter-yaml 0.7.2; `ta-oracle-new --library libyaml072.dylib yaml`, runtime 0.27.1.
Grammar SHA-256: `a2c03fcc9bd9b7843780854f5e8264c9d465a34172b530d9511d6e89c5d2630e` (vendored `grammars/yaml/grammar.json`).

15 inputs; 0 empty or excluded candidates.
15 independently handwritten MIT-licensed files. Every oracle root has hasError=false.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs
retain the MIT notice in `../../grammars/yaml/LICENSE`.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-new --library libyaml072.dylib yaml --dump2 < corpora/engine-yaml-v1/anchors_merge.yaml
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
