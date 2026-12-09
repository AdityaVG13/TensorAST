# ocaml_interface malformed editor corpus v1

Pin: tree-sitter-ocaml e3c9cf368f68bffd2f81188229aefa7b434eda65 (`grammars/interface`); `target-old/release/ta-query-observer ocaml_interface`.
Grammar: `../../grammars/ocaml/ocaml-interface/grammar.json`; SHA-256 `4b1cfea493807d51dea4280cb8668a068368ab1e431b09b1376162fd3e5cfacb`.
Oracle binary SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

6 independently handwritten MIT-licensed `.mli` buffers (unfinished signature, half value,
half record, missing paren, stray token, unterminated string). Every oracle root has
hasError=true (ERROR or MISSING recovery). An unterminated doc comment was excluded: the
oracle parses it without error. `MANIFEST.tsv` records stem, origin and input SHA-256.

Frozen command (from repository root, per input):
```sh
$TA_ORACLE_DIR/ta-oracle/target-old/release/ta-query-observer ocaml_interface --dump2 < FILE.mli > FILE.ts2
```
Every dump was observed twice and compared byte-for-byte.
Rust tests consume frozen bytes only; no oracle invocation or regeneration.
