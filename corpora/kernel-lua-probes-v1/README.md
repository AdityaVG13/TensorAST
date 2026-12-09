# Lua 0.5.0 admission observations

76 inputs: ordinary source literals from the existing `lua_stratum*` pin tests
(`pin_*`) and every input section of the pin's `test/corpus/*.txt` (`up_*`).
Corpus framing blank lines are preserved, intentionally testing leading whitespace.
`MANIFEST.tsv` records source location and SHA-256 of each extracted input.
`RESIDUE.tsv` freezes the 61 remaining divergences after the data-only fixes;
reasons identify the first differing payload, not an exhaustive diagnosis.

The crates.io package excludes upstream tests. Upstream inputs came from:
https://codeload.github.com/tree-sitter-grammars/tree-sitter-lua/tar.gz/refs/tags/v0.5.0
Archive SHA-256: cf01b93f4b61b96a6d27942cf28eeda4cbce7d503c3bef773a8930b3d778a2d9.
The tag's `src/grammar.json` is byte-identical (`cmp`) to the oracle crate's.
Extraction reads only lines after the second `===` heading delimiter and before
`---`, never the expected trees; pin source literals decode Rust string escapes.

Frozen reference command (outside-repo binary, tree-sitter 0.27.1):
```
$TA_ORACLE_DIR/ta-oracle-new lua --batch2 corpora/kernel-lua-probes-v1 lua
```
Initial exact parity: 1/76; after data changes: 15/76. Additional real heldouts
are in `corpora/transpiled-heldout/lua/` (0/13). All comparisons use the public
loaded artifact and complete TSDUMP/2, not the named-node projection.
