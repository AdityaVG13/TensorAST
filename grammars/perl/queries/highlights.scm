; Authored by TensorAST, not upstream (see grammars/NOTICE).

(comments) @comment

(pod_statement) @comment.documentation

(data_not_for_compiler) @comment

[
  (string_single_quoted)
  (string_double_quoted)
  (string_q_quoted)
  (string_qq_quoted)
  (word_list_qw)
  (backtick_quoted)
  (command_qx_quoted)
  (heredoc_body_statement)
] @string

[
  (heredoc_start_identifier)
  (heredoc_end_identifier)
] @string.special

(escape_sequence) @string.escape

[
  (pattern_matcher)
  (pattern_matcher_m)
  (regex_pattern_qr)
  (substitution_pattern_s)
  (transliteration_tr_or_y)
] @string.regexp

(integer) @number

(floating_point) @number.float

(special_literal) @constant.builtin

"use" @keyword.import

"package" @keyword

"sub" @keyword.function

(scope) @keyword.modifier

[
  "if"
  "elsif"
  "else"
  "unless"
] @keyword.conditional

[
  "while"
  "until"
  "for"
  "foreach"
] @keyword.repeat

(loop_control_keyword) @keyword.repeat

"return" @keyword.return

[
  "or"
  "eq"
  "cmp"
] @keyword.operator

(package_statement
  (package_name) @module)

(use_no_statement
  package_name: (_) @module)

(use_parent_statement
  "parent" @module)

(use_constant_statement
  "constant" @module)

(use_constant_statement
  constant: (identifier) @constant)

(function_definition
  name: (identifier) @function)

(call_expression_with_bareword
  function_name: (identifier) @function.call)

(method_invocation
  function_name: (identifier) @function.method.call)

(method_invocation
  package_name: (_) @type)

(bless) @function.builtin

[
  (scalar_variable)
  (array_variable)
  (hash_variable)
] @variable

(special_scalar_variable) @variable.builtin

(label) @label

[
  "="
  "+="
  "=="
  "<"
  ">"
  "<=>"
  "=~"
  "!~"
  "+"
  "-"
  "*"
  "/"
  "%"
  "**"
  "."
  "++"
  "--"
  "&&"
  "||"
  "//"
  "?"
  ":"
  ".."
  (arrow_operator)
  (fat_comma)
] @operator

[
  "("
  ")"
  "["
  "]"
  "{"
  "}"
] @punctuation.bracket

[
  ","
  ";"
  "::"
] @punctuation.delimiter
