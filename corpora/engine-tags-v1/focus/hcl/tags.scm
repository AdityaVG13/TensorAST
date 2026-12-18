; Authored by TensorAST, not upstream (see grammars/NOTICE).

; A labelled block defines its last label: `resource "aws_instance" "web" {}`
; defines `web`.

(block
  .
  (identifier)
  (string_lit
    (template_literal) @name)
  .
  (block_start)) @definition.block

(block
  .
  (identifier)
  (identifier) @name
  .
  (block_start)) @definition.block

; The root of a traversal (`var.region`, `aws_instance.web.id`) and a
; function call are references. A bare identifier outside an operation is
; skipped: it can be an object key or a type keyword (`type = string`).

(expression
  (variable_expr
    (identifier) @name) @reference.variable
  .
  [
    (get_attr)
    (index)
    (splat)
  ])

; An operand is always evaluated, and the grammar can attach its traversal
; operations away (`a || !var.ok` parses `.ok` after the outer operation), so
; every variable operand is a reference.

(binary_operation
  (variable_expr
    (identifier) @name) @reference.variable)

(unary_operation
  (variable_expr
    (identifier) @name) @reference.variable)

(function_call
  (identifier) @name) @reference.call
