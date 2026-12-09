; Authored by TensorAST, not upstream (see grammars/NOTICE).

; `[table]` and `[[array.of.tables]]` headers define named sections.

(table
  .
  [
    (bare_key)
    (dotted_key)
    (quoted_key)
  ] @name) @definition.table

(table_array_element
  .
  [
    (bare_key)
    (dotted_key)
    (quoted_key)
  ] @name) @definition.table
