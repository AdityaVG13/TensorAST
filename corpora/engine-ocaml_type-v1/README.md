# ocaml_type engine parity corpus v1

Pin: tree-sitter-ocaml e3c9cf368f68bffd2f81188229aefa7b434eda65 (`grammars/type`); `target-old/release/ta-query-observer ocaml_type`.
Grammar SHA-256: `c7d53b1de88964351731b1cf9d618a4d05673004e09e1b17a7a46e9a7a0b5fc9` (vendored `grammars/ocaml/ocaml_type/grammar.json`, byte-identical to the pin's `src/grammar.json`).
Oracle binary SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

The grammar's start rule is a single type expression and it declares no file type, so the
inputs use the corpus-only suffix `.typ` (one type expression per file, newline-terminated).
16 independently handwritten MIT-licensed inputs: type variable, constructed, multi-argument,
qualified, function, labelled, higher-order, tuple, polymorphic variant (plain and bounded),
object, package, alias, parenthesized, class type and result-ref types.
Every oracle root has hasError=false. `'a. 'a -> 'a` was excluded (the oracle reports an error).
`MANIFEST.tsv` records stem, origin and input SHA-256.

Frozen command (from repository root, per input):
```sh
$TA_ORACLE_DIR/ta-oracle/target-old/release/ta-query-observer ocaml_type --dump2 < FILE.typ > FILE.ts2
```
Every dump was observed twice and compared byte-for-byte.
Rust tests consume frozen bytes only; no oracle invocation or regeneration.
