# Tree API black-box fixtures, version 1

Reference: tree-sitter 0.27.1, external test-only `ta-oracle` harness. Pinned
JSON/TOML/CSS/HTML are the B grammars in `grammars/README.md`; Lua 0.5.0 and
R 1.3.0 are the A pins. No implementation source was consulted.

Public specification:
- https://tree-sitter.github.io/tree-sitter/using-parsers/2-basic-parsing.html
- https://tree-sitter.github.io/tree-sitter/using-parsers/3-advanced-parsing.html
- https://tree-sitter.github.io/tree-sitter/using-parsers/4-walking-trees.html

Our independent harness additions are outside the product repository:
`$TA_ORACLE_DIR/ta-oracle/src/tree_api.rs`, dispatched as `LANG
--tree-api`, `LANG --tree-edit START OLD_END REPLACEMENT`, or `LANG
--tree-ranges START END SR SC ER EC ...`. Each accepts `--output FILE`.
Scratch libraries support the same modes after `--library DYLIB NAME`.

## Frozen observations

`{json,lua,toml,css,html,r}.source` each have a complete `.api` observation.
`missing`, `raw`, `prefix`, `unicode-error`, and `invalid-utf8` have the same
format and pin zero-width/error details. The last uses the two bytes `5b ff`
(the Rust test input `b"[\xff"`), and its s-expression says `UNEXPECTED INVALID`. The API output contains:

- `S`: root s-expression; `T`: each node's s-expression.
- `N`: path, kind/id, grammar name/id, bytes, points, named/extra/error/missing/
  has-error/has-changes bits, child/named-child counts, parent, previous/next
  sibling, previous/next named sibling, cursor field name/id, depth, preorder
  descendant index. Parse state numbers are intentionally engine-owned.
- `F`: field name for every child; `J`: named child lookups including out of bounds;
  `G`: field-name/id lookup and all children for each field, including an unknown id.
- `Q`/`P`: byte/point descendant queries at boundaries and outside the receiver;
  `B`: root empty/one-byte descendant queries at every byte through EOF+1.
- `L`: first child/named child and cursor first-child-for-byte results at each byte.
- `D`: goto-descendant at every preorder index and one invalid index.

`fields.grammar.json` is the scratch grammar `w3g_fields`, generated/built with
CLI 0.25.10 and observed through the same 0.27.1 harness. Input `abcdefgfghi`
gives `fields-super.api`; removing its supertypes gives `fields-hidden.api`.
Replacing the repeated `_decl` with one `_decl`, on input `abcdefghi`, gives
`fields-direct.api`. Removing only the alias on the first `_hidden` gives
`fields-overridden.api`. These are the four grammar transformations in
`tests/tree.rs`, not engine snapshots.

Their `G` rows distinguish single-field lookup from the cursor projection:
lookup crosses an alias-visible grammar-hidden child, repeated supertypes
delegate rather than return the cursor-labeled child, and direct outer fields
survive deeper cursor-field overrides. Without the first alias, `outer` returns
`a` but its all-children iterator is empty; both `a` and `b` have cursor field
`inner`. Direct paths choose the first exposed child, not the last one.

Edit fixtures use `edit.source` (`[1, 22]` plus LF):

| fixture | start | old end | replacement |
|---|---:|---:|---|
| insert-start | 1 | 1 | `9` |
| insert-end | 2 | 2 | `0` |
| replace-kind | 4 | 6 | `true` |
| replace-text | 4 | 6 | `7` |
| delete-digit | 4 | 5 | empty |
| replace-all | 0 | 8 | `[true]` |
| multiline | 3 | 4 | LF and two spaces |
| append-newline | 8 | 8 | LF |
| insert-comma | 6 | 6 | `,3` |

Each `.edit` contains the edited *old* tree API, a new incremental reference
parse in TSDUMP/2, and changed ranges. Number-text changes alone give no
changed range; inserting a comma inside the edited old number gives just the
comma's range, not the following number. Insertion at a token boundary edits
the token on the left and shifts the token on the right. Padding changes mark
the following token even if its own text is unchanged. Collapsed zero-width
nodes remain cursor-visible but are skipped by forward sibling lookups.

Range fixtures and exact arguments are in `tests/tree.rs`. They pin token
concatenation across excluded gaps, inter-range extras, source coordinates,
independent point origins, ignored declared end points, accepted empty and
past-EOF ranges, an empty list restoring the full input, and the first invalid
range index. `extras` uses `ranges.source`; `gaps` uses `gaps.source`; all other
range fixtures use `edit.source`.

Example regeneration (outside product builds):

```sh
O=/private/tmp/ta-tree-oracle-old/debug/ta-oracle
D="$PWD/corpora/engine-tree-v1"
"$O" json --tree-api --output "$D/json.api" < "$D/json.source"
"$O" json --tree-edit 1 1 9 --output "$D/insert-start.edit" < "$D/edit.source"
"$O" json --tree-ranges 1 2 5 6 5 7 4 6 7 0 7 2 --output "$D/joined.ranges" < "$D/edit.source"
```

The oracle harness was built and executed outside TensorAST. The engine tests
have not been compiled or run by this lane, per the wave's no-build rule.
