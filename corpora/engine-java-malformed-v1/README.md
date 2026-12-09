# java malformed editor corpus v1

Pin: tree-sitter-java 0.23.5; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/java/grammar.json`; SHA-256 `47ca521cd7a888d671d9f26301e8697fa686e04912032e959d242b5f25877eb6`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new java --batch2 corpora/engine-java-malformed-v1 java` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
