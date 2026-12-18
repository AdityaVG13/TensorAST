; Authored by TensorAST, not upstream (see grammars/NOTICE).

(comments) @comment

(pod_statement) @comment.documentation

(data_not_for_compiler) @comment

(keywords_in_hash_key
  [
    "sub"
    "state"
    "for"
  ] @property)

[
  (module_name)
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

[
  (integer)
  (hexadecimal)
  (octal)
  (version)
] @number

[
  (floating_point)
  (scientific_notation)
] @number.float

[
  (true)
  (false)
] @boolean

[
  (special_literal)
  "__SUB__"
] @constant.builtin

[
  "use"
  "no"
  "require"
] @keyword.import

[
  "package"
  "goto"
  "BEGIN"
  "UNITCHECK"
  "CHECK"
  "INIT"
  "END"
] @keyword

[
  "sub"
  "method"
  "func"
] @keyword.function

(scope) @keyword.modifier

[
  "if"
  "elsif"
  "else"
  "unless"
  "when"
] @keyword.conditional

[
  "while"
  "until"
  "for"
  "foreach"
  "continue"
] @keyword.repeat

(loop_control_keyword) @keyword.repeat

"return" @keyword.return

[
  "and"
  "or"
  "xor"
  "not"
  "isa"
  "eq"
  "ne"
  "lt"
  "gt"
  "le"
  "ge"
  "cmp"
] @keyword.operator

(package_statement
  (package_name) @module)

(use_no_statement
  package_name: (_) @module)

(require_statement
  package_name: (_) @module)

[
  "feature"
  "subs"
] @module

(super) @module.builtin

[
  (no_require)
  "prototype"
] @attribute

(prototype) @punctuation.special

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

(bareword_import
  module: (identifier) @type)

"import" @function.method.call

"bless" @function.builtin

[
  (scalar_variable)
  (array_variable)
  (hash_variable)
  (typeglob)
] @variable

[
  (special_scalar_variable)
  (standard_input)
  (file_handle)
] @variable.builtin

(label) @label

(scalar_dereference
  "$" @operator)

(to_reference
  "\\" @operator)

(for_statement_2
  "\\" @operator)

[
  "="
  "+="
  "-="
  "*="
  "/="
  ".="
  "%="
  "**="
  "X="
  "&="
  "|="
  "^="
  "&.="
  "|.="
  "^.="
  "<<="
  ">>="
  "&&="
  "||="
  "//="
  "=="
  "!="
  "<"
  ">"
  "<="
  ">="
  "<=>"
  "~~"
  "=~"
  "!~"
  "!"
  "~"
  "+"
  "-"
  "*"
  "/"
  "%"
  "**"
  "."
  "<<"
  ">>"
  "|"
  "^"
  "++"
  "--"
  "&&"
  "||"
  "//"
  "?"
  ":"
  ".."
  "..."
  "->"
  "@"
  "$#"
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
