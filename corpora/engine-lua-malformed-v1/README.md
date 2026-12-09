# lua malformed editor corpus v1

Pin: tree-sitter-lua 0.5.0; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/lua/grammar.json`; SHA-256 `016172714e10e7b5a3b25433cfd2a9626c983c6ede228fcc8301537da516e462`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new lua --batch2 corpora/engine-lua-malformed-v1 lua` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
