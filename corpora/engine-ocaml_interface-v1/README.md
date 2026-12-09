# ocaml_interface engine parity corpus v1

Pin: tree-sitter-ocaml e3c9cf368f68bffd2f81188229aefa7b434eda65 (`grammars/interface`); `target-old/release/ta-query-observer ocaml_interface`.
Grammar SHA-256: `4b1cfea493807d51dea4280cb8668a068368ab1e431b09b1376162fd3e5cfacb` (vendored `grammars/ocaml/ocaml-interface/grammar.json`, byte-identical to the pin's `src/grammar.json`).
Oracle binary SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

16 independently handwritten MIT-licensed `.mli` files covering value, type, module, functor,
class, exception, external, labelled, polymorphic-variant, GADT, extensible, object,
first-class-module, constraint and attribute/doc-comment specifications.
Every oracle root has hasError=false. `MANIFEST.tsv` records stem, origin and input SHA-256.

Frozen command (from repository root, per input):
```sh
$TA_ORACLE_DIR/ta-oracle/target-old/release/ta-query-observer ocaml_interface --dump2 < FILE.mli > FILE.ts2
```
Every dump was observed twice and compared byte-for-byte.
Rust tests consume frozen bytes only; no oracle invocation or regeneration.
