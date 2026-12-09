# html engine parity corpus v1

Pin: tree-sitter-html v0.20.1 / 74cab04e10b71811a32dfdde10fd0162d55c54cc; `ta-oracle-old`, runtime 0.27.1.
Grammar SHA-256: `aa7365a7632b2a161b2ccecd6ff232069cfd888153f05c37c0fd3cd80849c7c2` (vendored `grammars/html/grammar.json`).

22 valid inputs; 0 empty or oracle-error candidates excluded.
Input sections from upstream `tree-sitter-html` (`74cab04e10b71811a32dfdde10fd0162d55c54cc`) `test/corpus` plus realistic handwritten files.
Input bytes include corpus framing whitespace; expected upstream trees are never retained.
[MANIFEST.tsv](MANIFEST.tsv) binds each stem to its origin and source SHA-256.
Handwritten inputs are original MIT-licensed fixture examples. Upstream inputs
retain the MIT notice in `../../grammars/html/LICENSE`.

Re-observe from the repository root using the recorded pin (stdout is not the fixture):

```sh
$TA_ORACLE_DIR/ta-oracle-old html --batch2 corpora/engine-html-v1 html
```
Regeneration tool: `python3 crates/tensor-engine/tests/support/freeze_corpora.py`.
It uses only grammar data, corpus input sections, and the external oracle;
Rust parity tests never invoke an oracle or regenerate their expectations.
