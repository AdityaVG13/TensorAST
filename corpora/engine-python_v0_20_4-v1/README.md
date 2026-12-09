# python_v0_20_4 clean corpus v1 (B pin)

Pin: tree-sitter-python v0.20.4 (older-schema roster pin); `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/python/v0.20.4/grammar.json`; SHA-256 `be819972686a29af258d7cee2f0028b7e44fc9a6dba7d14dc7940496b6ee97ed`.
Oracle binary (`ta-oracle/target-old/release/ta-query-observer`) SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

15 inputs copied byte-for-byte from existing corpora (origins and licenses as
recorded there; `MANIFEST.tsv` names each origin). Every oracle root has
hasError=false. Selection: first inputs in directory order
(corpora/engine-heldout-v1/python, corpora/kernel-python-heldout-v1) of at most 6000 bytes whose B-oracle root has the
required error flag; no input was edited.

Frozen with `ta-query-observer python --dump2 < FILE` from the B (`--features old`) oracle
build; each dump was observed twice and compared byte-for-byte.
Compare the original bytes in [MANIFEST.tsv](MANIFEST.tsv) and the complete `.ts2` using this older pin. A passing result on the default grammar does not qualify this schema.
