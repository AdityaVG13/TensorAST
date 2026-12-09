# ruby malformed editor corpus v1

Pin: tree-sitter-ruby 0.23.1; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/ruby/grammar.json`; SHA-256 `ff0a0ab48788daea51cb418d9cfc14086dfcad50ac10e4981776be8b4d9296ab`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files. Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new ruby --batch2 corpora/engine-ruby-malformed-v1 rb` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
