# toml malformed editor corpus v1

Pin: tree-sitter-toml v0.5.1 / 474fbbec27e27d76b45aeaf9191e8acb13a699e2; `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/toml/grammar.json`; SHA-256 `e88dd504146ca9726644f9bfe34d68d9a47b4d2ad54358670ca349dbf46958e1`.
Oracle binary SHA-256: `065dd3d48adf6f6146f3d046e055b6862a16e5a02ba186f0e39a7800b3e19415`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-old toml --batch2 corpora/engine-toml-malformed-v1 toml` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
