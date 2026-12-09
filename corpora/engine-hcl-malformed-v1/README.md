# hcl engine parity corpus v1

Pin: tree-sitter-hcl 1.1.0; `ta-oracle-new --library libhcl110.dylib hcl`, runtime 0.27.1.
Grammar SHA-256: `058d12ff07abbbc27ff368e84249254b2aeacdf7d4830a0a7132fb7437f7f7bc` (vendored `grammars/hcl/grammar.json`).

6 inputs; 0 empty or excluded candidates.
6 independently handwritten Apache-2.0 damaged buffers.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
These are handwritten inputs, not upstream corpus sections. The [upstream grammar license](../../grammars/hcl/LICENSE) applies to the grammar; it is not evidence for relicensing fixture bytes.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-new --library libhcl110.dylib hcl --dump2 < corpora/engine-hcl-malformed-v1/unterminated_string.hcl
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
