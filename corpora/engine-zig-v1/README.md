# zig clean editor corpus v1

Pin: tree-sitter-zig 1.1.2; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/zig/grammar.json`; SHA-256 `83b0b4f6a58d5803aa4be2fdc4eeeecab8cbd5724543239e23ad06fc9abfafde`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

15 independently handwritten MIT-licensed files, plus `hex_escape_count.zig`
(a handwritten counted-repetition probe frozen with `ta-oracle-new zig --dump2`). Every oracle root has hasError=false.
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new zig --batch2 corpora/engine-zig-v1 zig` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
