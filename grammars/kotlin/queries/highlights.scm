; Authored by TensorAST, not upstream (see grammars/NOTICE).

[
  (line_comment)
  (block_comment)
] @comment

(shebang) @keyword.directive

[
  (string_literal)
  (multiline_string_literal)
] @string

(character_literal) @character

(escape_sequence) @string.escape

(interpolation
  [
    "$"
    "${"
    "}"
  ] @punctuation.special)

(number_literal) @number

(float_literal) @number.float

((identifier) @boolean
  (#any-of? @boolean "true" "false"))

((identifier) @constant.builtin
  (#eq? @constant.builtin "null"))

[
  (this_expression)
  (super_expression)
] @variable.builtin

[
  "package"
  "import"
] @keyword.import

"fun" @keyword.function

[
  "class"
  "interface"
  "object"
  "typealias"
] @keyword.type

[
  "val"
  "var"
  "constructor"
  "init"
  "companion"
  "by"
  "get"
  "set"
  "where"
] @keyword

[
  "if"
  "else"
  "when"
] @keyword.conditional

[
  "for"
  "while"
  "do"
] @keyword.repeat

"return" @keyword.return

[
  "try"
  "catch"
  "finally"
  "throw"
] @keyword.exception

[
  (visibility_modifier)
  (inheritance_modifier)
  (class_modifier)
  (member_modifier)
  (function_modifier)
  (property_modifier)
  (parameter_modifier)
] @keyword.modifier

[
  "in"
  "!in"
  "is"
  "!is"
  "as"
  "as?"
] @keyword.operator

(annotation
  "@" @attribute)

(annotation
  (user_type
    (identifier) @attribute))

(annotation
  (constructor_invocation
    (user_type
      (identifier) @attribute)))

(label) @label

(package_header
  (qualified_identifier) @module)

(import
  (qualified_identifier) @module)

(function_declaration
  name: (identifier) @function)

(call_expression
  .
  (identifier) @function.call)

(call_expression
  .
  (navigation_expression
    (identifier) @function.method.call
    .))

(class_declaration
  name: (identifier) @type)

(object_declaration
  name: (identifier) @type)

(type_alias
  type: (identifier) @type.definition)

(enum_entry
  (identifier) @constant)

(user_type
  (identifier) @type)

(navigation_expression
  (identifier) @variable.member
  .)

(parameter
  (identifier) @variable.parameter)

(class_parameter
  (identifier) @variable.parameter)

(lambda_parameters
  (variable_declaration
    (identifier) @variable.parameter))

(variable_declaration
  (identifier) @variable)

(identifier) @variable

[
  "="
  "+="
  "=="
  "!="
  "<"
  ">"
  ">="
  "+"
  "-"
  "*"
  "/"
  "%"
  "++"
  "--"
  "!"
  "!!"
  "&&"
  "||"
  "?:"
  ".."
  "..<"
  "->"
  "?."
  "::"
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
  "."
  ":"
  ";"
] @punctuation.delimiter
