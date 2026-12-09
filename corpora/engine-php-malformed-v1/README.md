# php malformed editor corpus v1

Pin: tree-sitter-php 0.25.1; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/php/grammar.json`; SHA-256 `605061f232135ae8622a64abdd716b67df2c36a50f52089e46fccb2c0af82736`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new php --batch2 corpora/engine-php-malformed-v1 php` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
