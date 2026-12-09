# TOML v0.5.1 admission observations

154 inputs: ordinary source literals in the `toml_stratum*` pin tests (`pin_*`),
all input sections from `corpus/{custom,issues,spec}.txt` (`up_*`), every TOML
fenced block in `toml-spec/spec.md` (`spec_*`), and `examples/toml-lang.toml`.
The source pin is tree-sitter-toml commit
474fbbec27e27d76b45aeaf9191e8acb13a699e2 under `$TA_ORACLE_DIR/`.
Extraction uses only text between the second `===` delimiter and `---`, never
expected trees. Framing blank lines remain part of the source. Pin literals
are decoded from ordinary Rust strings. `MANIFEST.tsv` records origin/SHA-256.

Frozen reference command (outside-repo binary, tree-sitter 0.27.1):
```
$TA_ORACLE_DIR/ta-oracle-old toml --batch2 corpora/kernel-toml-probes-v1 toml
```
Initial exact parity: 0/154; removing invented name/value fields yields 41/154.
`RESIDUE.tsv` freezes the remaining 113 divergences with one-line first-payload
reasons; later payload differences may also exist. Additional real heldouts
are in `corpora/transpiled-heldout/toml/` (1/20).

No zero-divergence claim. Known missing expressivity includes silent ordinary
quoted content (the pin only publishes escapes), width-specific quote token
identities, and newline/trailing-comment ownership. Recovery, quoted-key
construction and array/trailing-separator grammar data also need expansion.
