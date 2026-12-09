# python malformed editor corpus v1

Pin: tree-sitter-python 0.25.0; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/python/grammar.json`; SHA-256 `2adc15e78f4dae293e85de1517c45bcee2f8b075fa30a083c658925b944afec4`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new python --batch2 corpora/engine-python-malformed-v1 py` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
