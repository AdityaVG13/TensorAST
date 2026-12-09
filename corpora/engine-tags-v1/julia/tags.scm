; Authored by TensorAST, not upstream (see grammars/NOTICE).

; modules

(module_definition
  name: (identifier) @name) @definition.module

; functions and macros: `function f(...)`, `function M.f(...)`, `f(x)::T`, `f(x) where T`

(function_definition
  (signature
    [
      (call_expression
        .
        [
          (identifier) @name
          (field_expression
            (identifier) @name
            .)
        ])
      (typed_expression
        .
        (call_expression
          .
          (identifier) @name))
      (where_expression
        .
        (call_expression
          .
          (identifier) @name))
    ])) @definition.function

; short form: `f(x) = ...`

(assignment
  .
  (call_expression
    .
    (identifier) @name)) @definition.function

(macro_definition
  (signature
    (call_expression
      .
      (identifier) @name))) @definition.macro

; types

(struct_definition
  (type_head
    [
      (identifier) @name
      (parametrized_type_expression
        .
        (identifier) @name)
      (binary_expression
        .
        [
          (identifier) @name
          (parametrized_type_expression
            .
            (identifier) @name)
        ])
    ])) @definition.class

(abstract_definition
  (type_head
    [
      (identifier) @name
      (parametrized_type_expression
        .
        (identifier) @name)
      (binary_expression
        .
        [
          (identifier) @name
          (parametrized_type_expression
            .
            (identifier) @name)
        ])
    ])) @definition.interface

(primitive_definition
  (type_head
    [
      (identifier) @name
      (binary_expression
        .
        (identifier) @name)
    ])) @definition.type

(const_statement
  (assignment
    .
    (identifier) @name)) @definition.constant

; references

(call_expression
  .
  [
    (identifier) @name
    (field_expression
      (identifier) @name
      .)
  ]) @reference.call

(broadcast_call_expression
  .
  [
    (identifier) @name
    (field_expression
      (identifier) @name
      .)
  ]) @reference.call

(macrocall_expression
  (macro_identifier
    (identifier) @name)) @reference.call

; imports: `using A`, `import A.B`, `using A: x`, `import A as B`

(using_statement
  [
    (identifier)
    (scoped_identifier)
    (import_path)
  ] @name) @reference.import

(import_statement
  [
    (identifier)
    (scoped_identifier)
    (import_path)
  ] @name) @reference.import

(using_statement
  (selected_import
    .
    (_) @name)) @reference.import

(import_statement
  (selected_import
    .
    (_) @name)) @reference.import

(import_statement
  (import_alias
    .
    (_) @name)) @reference.import
