; Authored by TensorAST, not upstream (see grammars/NOTICE).

; packages and imports

(package_header
  (qualified_identifier) @name) @definition.module

(import
  (qualified_identifier) @name) @reference.import

; classes, interfaces, objects

(class_declaration
  "class"
  name: (identifier) @name) @definition.class

(class_declaration
  "interface"
  name: (identifier) @name) @definition.interface

(object_declaration
  name: (identifier) @name) @definition.class

(companion_object
  name: (identifier) @name) @definition.class

(type_alias
  type: (identifier) @name) @definition.type

; method definitions

(class_body
  (function_declaration
    name: (identifier) @name) @definition.method)

; function definitions

(function_declaration
  name: (identifier) @name) @definition.function

; references

(call_expression
  .
  (identifier) @name) @reference.call

(call_expression
  .
  (navigation_expression
    (identifier) @name
    .)) @reference.call

(delegation_specifier
  (constructor_invocation
    (user_type
      (identifier) @name))) @reference.implementation

(delegation_specifier
  (user_type
    (identifier) @name)) @reference.implementation
