# go_v0_20_0 malformed corpus v1 (B pin)

Pin: tree-sitter-go v0.20.0 (older-schema roster pin); `ta-oracle-old`, runtime 0.27.1.
Grammar: `../../grammars/go/v0.20.0/grammar.json`; SHA-256 `55d50cbdb1447c5fda1f99834ecd17db7109810514f7ff5e3ffb95dbcc76e9a3`.
Oracle binary (`ta-oracle/target-old/release/ta-query-observer`) SHA-256: `71c454d27140039844efe7372d2d850d2bdfca2c77935a9628e55df7894ab694`.

7 inputs copied byte-for-byte from existing corpora (the 7th,
`hex_escape_count.go`, is a later counted-repetition probe; the B oracle builds
`ta-oracle-old` and `ta-query-observer` SHA-256 `46f3822e...` agree on it) (origins and licenses as
recorded there; `MANIFEST.tsv` names each origin). Every oracle root has
hasError=true. Selection: first inputs in directory order
(corpora/engine-go-malformed-v1) of at most 6000 bytes whose B-oracle root has the
required error flag; no input was edited.

Frozen with `ta-query-observer go --dump2 < FILE` from the B (`--features old`) oracle
build; each dump was observed twice and compared byte-for-byte.
Compare the original bytes in [MANIFEST.tsv](MANIFEST.tsv) and the complete `.ts2` using this older pin. A passing result on the default grammar does not qualify this schema.
