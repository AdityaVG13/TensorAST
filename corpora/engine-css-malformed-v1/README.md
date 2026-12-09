# css malformed editor corpus v1

Pin: tree-sitter-css v0.20.0 / 98c7b3dceb24f1ee17f1322f3947e55638251c37; `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/css/grammar.json`; SHA-256 `f62b6b06922668bb8449806bb529f1c372dcf02c55f73940eafaece69c929fbe`.
Oracle binary SHA-256: `065dd3d48adf6f6146f3d046e055b6862a16e5a02ba186f0e39a7800b3e19415`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-old css --batch2 corpora/engine-css-malformed-v1 css` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
