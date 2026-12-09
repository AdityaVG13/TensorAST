; Authored by TensorAST, not upstream (see grammars/NOTICE).

(package_statement
  (package_name) @name) @definition.module

(function_definition
  name: (identifier) @name) @definition.function

; references

(call_expression_with_bareword
  function_name: (identifier) @name) @reference.call

(method_invocation
  function_name: (identifier) @name) @reference.call

(use_no_statement
  package_name: (_) @name) @reference.import

(require_statement
  package_name: (package_name) @name) @reference.import
