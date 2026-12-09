# r engine parity corpus v1

Pin: tree-sitter-r 1.3.0; `ta-oracle-new`, runtime 0.27.1.
Grammar SHA-256: `90a92dc73949699d60c0dc29add88c8158411d36a11c0fadada07d96764a30b1` (vendored `grammars/r/grammar.json`).

15 valid inputs; 0 empty or oracle-error candidates excluded.
Operator/namespace/repeat/raw-string/lambda/literals/calls/subset/unary files
were added for public family admission beyond the original 6/6 demonstration set.
The local pinned package has no `test/corpus`; all inputs are realistic handwritten files.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs
retain the MIT notice in `../../grammars/r/LICENSE`.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-new r --batch2 corpora/engine-r-v1 r
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
