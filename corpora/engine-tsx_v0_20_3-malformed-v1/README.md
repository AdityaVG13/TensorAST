# tsx_v0_20_3 malformed corpus v1 (B pin)

Pin: tree-sitter-tsx v0.20.3 (older-schema roster pin); `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/tsx/v0.20.3/grammar.json`; SHA-256 `f8465bb3a1ab48ed5420cf3fe44539fa23fa85900ace7e1865ae323f90f2806c`.
Oracle binary (`ta-oracle/target-old/release/ta-query-observer`) SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

6 inputs copied byte-for-byte from existing corpora (origins and licenses as
recorded there; `MANIFEST.tsv` names each origin). Every oracle root has
hasError=true. Selection: first inputs in directory order
(corpora/engine-tsx-malformed-v1, corpora/engine-javascript-malformed-v1) of at most 6000 bytes whose B-oracle root has the
required error flag; no input was edited.

Frozen with `ta-query-observer tsx --dump2 < FILE` from the B (`--features old`) oracle
build; each dump was observed twice and compared byte-for-byte.
Compare the original bytes in [MANIFEST.tsv](MANIFEST.tsv) and the complete `.ts2` using this older pin. A passing result on the default grammar does not qualify this schema.
