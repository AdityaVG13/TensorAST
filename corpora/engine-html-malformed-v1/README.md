# html malformed editor corpus v1

Pin: tree-sitter-html v0.20.1 / 74cab04e10b71811a32dfdde10fd0162d55c54cc; `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/html/grammar.json`; SHA-256 `aa7365a7632b2a161b2ccecd6ff232069cfd888153f05c37c0fd3cd80849c7c2`.
Oracle binary SHA-256: `065dd3d48adf6f6146f3d046e055b6862a16e5a02ba186f0e39a7800b3e19415`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-old html --batch2 corpora/engine-html-malformed-v1 html` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
