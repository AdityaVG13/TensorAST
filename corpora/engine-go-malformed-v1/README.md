# go malformed editor corpus v1

Pin: tree-sitter-go 0.25.0; `ta-oracle-new`, runtime 0.27.1.
Grammar: `../../grammars/go/grammar.json`; SHA-256 `0dcc665aa521a1b73a200be13b4e376780cca037d764a165f12864babfe28000`.
Oracle binary SHA-256: `a29d1592faaf3037f8a49f309a805066f2baa55b12475cc7f750a02f1579c777`.

6 independently handwritten MIT-licensed files, plus `hex_escape_count.go`
(a handwritten counted-repetition probe frozen with `ta-oracle-new go --dump2`). Every oracle root has hasError=true (ERROR or MISSING recovery).
[MANIFEST.tsv](MANIFEST.tsv) identifies the original input bytes, authorship, parser pin and observer. Match those bytes, including any final newline, before comparing the complete tree.

The freeze used `$TA_ORACLE_DIR/ta-oracle-new go --batch2 corpora/engine-go-malformed-v1 go` from the repository root, cross-checked against individual `--dump2` observations. To investigate a mismatch, capture stdout separately and compare it with the matching `.ts2`; Rust tests read the frozen result.
