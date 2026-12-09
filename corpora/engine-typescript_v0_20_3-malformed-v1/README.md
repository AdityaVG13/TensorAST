# typescript_v0_20_3 malformed corpus v1 (B pin)

Pin: tree-sitter-typescript v0.20.3 (older-schema roster pin); `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/typescript/v0.20.3/grammar.json`; SHA-256 `a4818025e7a617b239f4dc0a756f6a4144c6f402bac80f863dcf514a2ef97171`.
Oracle binary (`ta-oracle/target-old/release/ta-query-observer`) SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

6 inputs copied byte-for-byte from existing corpora (origins and licenses as
recorded there; `MANIFEST.tsv` names each origin). Every oracle root has
hasError=true. Selection: first inputs in directory order
(corpora/engine-typescript-malformed-v1, corpora/engine-javascript-malformed-v1) of at most 6000 bytes whose B-oracle root has the
required error flag; no input was edited.

Frozen with `ta-query-observer typescript --dump2 < FILE` from the B (`--features old`) oracle
build; each dump was observed twice and compared byte-for-byte.
Compare the original bytes in [MANIFEST.tsv](MANIFEST.tsv) and the complete `.ts2` using this older pin. A passing result on the default grammar does not qualify this schema.
