; Authored by TensorAST, not upstream (see grammars/NOTICE).

(comment) @comment

[
  (quoted_template_start)
  (quoted_template_end)
  (template_literal)
] @string

[
  (heredoc_start)
  (heredoc_identifier)
] @punctuation.delimiter

[
  (numeric_lit)
  (legacy_index)
] @number

(bool_lit) @boolean

(null_lit) @constant.builtin

[
  (template_interpolation_start)
  (template_interpolation_end)
  (template_directive_start)
  (template_directive_end)
  (strip_marker)
] @punctuation.special

[
  "for"
  "endfor"
  "in"
] @keyword.repeat

[
  "if"
  "else"
  "endif"
] @keyword.conditional

(function_call
  (identifier) @function.call)

(block
  .
  (identifier) @type)

(attribute
  (identifier) @property)

(object_elem
  key: (expression
    (variable_expr
      (identifier) @property)))

(get_attr
  (identifier) @variable.member)

(for_intro
  (identifier) @variable)

(variable_expr
  (identifier) @variable)

[
  "!"
  "*"
  "/"
  "%"
  "+"
  "-"
  "=="
  "!="
  "<"
  "<="
  ">"
  ">="
  "&&"
  "||"
  "?"
  "=>"
  "="
] @operator

[
  (block_start)
  (block_end)
  (object_start)
  (object_end)
  (tuple_start)
  (tuple_end)
  "("
  ")"
  "["
  "]"
] @punctuation.bracket

[
  ","
  "."
  ":"
] @punctuation.delimiter

[
  "[*]"
  ".*"
  (ellipsis)
] @punctuation.special
