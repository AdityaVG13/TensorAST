# bash malformed editor corpus v1

Pin: tree-sitter-bash 0.25.1; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/bash/grammar.json`; SHA-256 `6c14f325170826cbc6c523ff5c2aeaa46f24bbff3a6e5eadb4533d9838fe3d81`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

7 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new bash --batch2 corpora/engine-bash-malformed-v1 sh` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.

`quoted_parameter_prefix.sh` separately pins whole-candidate rejection when a
quote follows a special-character parameter-word prefix. It was observed with
the same pinned binary using `--dump2` before the scanner correction; the six
original dumps are unchanged.
