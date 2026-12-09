# yaml_v0_5_0 engine parity corpus v1

Pin: tree-sitter-yaml_v0_5_0 v0.5.0 / 6129a83eeec7d6070b1c0567ec7ce3509ead607c; `ta-oracle-old`, runtime 0.27.1.
Grammar SHA-256: `6746b39a47439ebb0411c1e70da326a608fe34e9d11d783cf6a404cd75c5e651` (vendored `grammars/yaml/v0.5.0/grammar.json`).

6 inputs; 0 empty or excluded candidates.
6 independently handwritten MIT-licensed damaged buffers; inputs reused byte-identically from the 0.7.2 corpus.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs
retain the MIT notice in `../../grammars/yaml/v0.5.0/LICENSE`.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-old yaml --batch2 corpora/engine-yaml_v0_5_0-malformed-v1 yaml
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
