# cpp malformed editor corpus v1

Pin: tree-sitter-cpp 0.23.4; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/cpp/grammar.json`; SHA-256 `c0a93751d708440bb2c1929d738a5b03c4b835f61e5aeb580d0af269faf68f8d`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new cpp --batch2 corpora/engine-cpp-malformed-v1 cpp` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
