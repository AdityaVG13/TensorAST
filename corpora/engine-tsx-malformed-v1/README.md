# tsx malformed editor corpus v1

Pin: tree-sitter-tsx 0.23.2; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/tsx/grammar.json`; SHA-256 `f98a7830b67be266c9e9effb673a5fc154ad6aa26f87f7c6d4a9191e09d8b357`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new tsx --batch2 corpora/engine-tsx-malformed-v1 tsx` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
