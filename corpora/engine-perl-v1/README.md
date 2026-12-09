# perl editor corpus v1

Pin: tree-sitter-perl 1.1.2 (ganezdragon); oracle `ta-query-observer perl --dump2`
(`$TA_ORACLE_DIR/ta-oracle/target-new/release/ta-query-observer`,
SHA-256 `0b096be177b203baac33e3ba0968108d6eb0af5ffc7bf0ab5f066dd80f2b8432`).
Grammar: `../../grammars/perl/grammar.json`; SHA-256 `5629a7b8e5d759cdc89752b87696affc7a8f1bc8b5467888103e84f2cfba3f06`.

18 handwritten, MIT-licensed `.pl`/`.pm` files covering packages and OOP,
q/qq/qw/qx quoting, interpolation and escapes, m//, qr//, s///, tr///,
heredocs (plain, quoted, raw and `<<~`), POD, `__END__`/`__DATA__`, closures,
control flow, file I/O and error handling. Every oracle root has hasError=false.
`FILE-stem.ts2` holds the exact oracle `--dump2` bytes, produced by the oracle and never written by hand.
