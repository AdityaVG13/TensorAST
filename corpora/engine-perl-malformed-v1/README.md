# perl malformed editor corpus v1

Pin: tree-sitter-perl 1.1.2; oracle `ta-query-observer perl --dump2` (SHA-256
`0b096be177b203baac33e3ba0968108d6eb0af5ffc7bf0ab5f066dd80f2b8432`).
Grammar: `../../grammars/perl/grammar.json`; SHA-256 `5629a7b8e5d759cdc89752b87696affc7a8f1bc8b5467888103e84f2cfba3f06`.

7 handwritten, deliberately damaged buffers: half_assignment, missing_brace,
missing_paren, stray_token, unterminated_string, half_call, broken_regex.
Every oracle root has hasError=true. `FILE-stem.ts2` holds the exact oracle `--dump2` bytes.
