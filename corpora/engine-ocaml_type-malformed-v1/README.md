# ocaml_type malformed editor corpus v1

Pin: tree-sitter-ocaml e3c9cf368f68bffd2f81188229aefa7b434eda65 (`grammars/type`); `target-old/release/ta-query-observer ocaml_type`.
Grammar: `../../grammars/ocaml/ocaml_type/grammar.json`; SHA-256 `c7d53b1de88964351731b1cf9d618a4d05673004e09e1b17a7a46e9a7a0b5fc9`.
Oracle binary SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

6 independently handwritten MIT-licensed `.typ` buffers (dangling arrow, double star,
missing paren, open polymorphic variant, half package constraint, stray token). Every oracle
root has hasError=true. `< name : string; age >` was excluded: the oracle accepts it.
`MANIFEST.tsv` records stem, origin and input SHA-256.

Frozen command (from repository root, per input):
```sh
$TA_ORACLE_DIR/ta-oracle/target-old/release/ta-query-observer ocaml_type --dump2 < FILE.typ > FILE.ts2
```
Every dump was observed twice and compared byte-for-byte.
Rust tests consume frozen bytes only; no oracle invocation or regeneration.
