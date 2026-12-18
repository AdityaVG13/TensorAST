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

((identifier) @keyword.repeat
  (#any-of? @keyword.repeat "break" "continue"))

[
  (this_expression)
  (super_expression)
  "this"
  "super"
] @variable.builtin

"dynamic" @type.builtin

(use_site_target
  [
    "field"
    "property"
    "get"
    "set"
    "receiver"
    "param"
    "setparam"
    "delegate"
  ] @attribute)

(file_annotation
  [
    "@"
    "file"
  ] @attribute)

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

[
  "return"
  "return@"
] @keyword.return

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
  (platform_modifier)
  (reification_modifier)
  "suspend"
] @keyword.modifier

(variance_modifier
  [
    "in"
    "out"
  ] @keyword.modifier)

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

(file_annotation
  (user_type
    (identifier) @attribute))

(file_annotation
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

(type_parameter
  (identifier) @type)

(user_type
  (identifier) @type)

(navigation_expression
  (identifier) @variable.member
  .)

(parameter
  (identifier) @variable.parameter)

(class_parameter
  (identifier) @variable.parameter
  .
  ":")

(lambda_parameters
  (variable_declaration
    (identifier) @variable.parameter))

(variable_declaration
  (identifier) @variable)

(identifier) @variable

[
  "="
  "+="
  "-="
  "*="
  "/="
  "%="
  "=="
  "!="
  "==="
  "!=="
  "<"
  ">"
  "<="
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
  "?"
  "&"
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
