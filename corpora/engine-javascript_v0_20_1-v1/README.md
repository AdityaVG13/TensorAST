# javascript_v0_20_1 clean corpus v1 (B pin)

Pin: tree-sitter-javascript v0.20.1 (older-schema roster pin); `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/javascript/v0.20.1/grammar.json`; SHA-256 `9bb6f4de847952cc53ff91ffcb5acd68544f3b5725071be428fea32e737dd128`.
Oracle binary (`ta-oracle/target-old/release/ta-query-observer`) SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

15 inputs copied byte-for-byte from existing corpora (origins and licenses as
recorded there; `MANIFEST.tsv` names each origin). Every oracle root has
hasError=false. Selection: first inputs in directory order
(corpora/engine-heldout-v1/javascript, corpora/kernel-js-heldout-v1) of at most 6000 bytes whose B-oracle root has the
required error flag; no input was edited. `glimmer_inline.js` is a later
handwritten counted-repetition probe; the B oracle builds `ta-oracle-old` and
`ta-query-observer` SHA-256 `46f3822e...` agree on it.

Frozen with `ta-query-observer javascript --dump2 < FILE` from the B (`--features old`) oracle
build; each dump was observed twice and compared byte-for-byte.
Compare the original bytes in [MANIFEST.tsv](MANIFEST.tsv) and the complete `.ts2` using this older pin. A passing result on the default grammar does not qualify this schema.
