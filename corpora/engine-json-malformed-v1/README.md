# json malformed editor corpus v1

Pin: tree-sitter-json v0.20.2 / c5a9a9af069de3fe0ef5fa2fa001b6a2e44d75b2; `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/json/grammar.json`; SHA-256 `fd9dc11a4c1a232267afb6227b5ca1e07c1c7f85ef0c5b37f7e9fa47f7e01624`.
Oracle binary SHA-256: `065dd3d48adf6f6146f3d046e055b6862a16e5a02ba186f0e39a7800b3e19415`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-old json --batch2 corpora/engine-json-malformed-v1 json` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
