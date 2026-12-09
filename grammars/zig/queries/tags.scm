; Authored by TensorAST, not upstream (see grammars/NOTICE).

; container definitions: `const Name = struct/enum/union/opaque { ... };`

(variable_declaration
  (identifier) @name
  [
    (struct_declaration)
    (enum_declaration)
    (union_declaration)
    (opaque_declaration)
  ]) @definition.class

(variable_declaration
  (identifier) @name
  (error_set_declaration)) @definition.type

; function definitions

(function_declaration
  name: (identifier) @name) @definition.function

(test_declaration
  [
    (string
      (string_content) @name)
    (identifier) @name
  ]) @definition.test

; references

(call_expression
  function: (identifier) @name) @reference.call

(call_expression
  function: (field_expression
    member: (identifier) @name)) @reference.call

(builtin_function
  (builtin_identifier) @ignore
  (arguments
    (string
      (string_content) @name))
  (#eq? @ignore "@import")) @reference.import
