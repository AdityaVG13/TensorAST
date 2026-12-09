# csharp malformed editor corpus v1

Pin: tree-sitter-c-sharp 0.23.5; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/c_sharp/grammar.json`; SHA-256 `143aeac9b44ab76868c59b601d0d67a475dddd77ab782fa7db79ce30372ecd14`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed unfinished buffers. Every oracle root has hasError=true.
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new c_sharp --batch2 corpora/engine-csharp-malformed-v1 cs` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
