# rust malformed editor corpus v1

Pin: tree-sitter-rust 0.24.2; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/rust/grammar.json`; SHA-256 `b0f58f41f5461fa141bb98d81fe8abece3056cff979c4068a2e6cddee5aa0663`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new rust --batch2 corpora/engine-rust-malformed-v1 rs` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
