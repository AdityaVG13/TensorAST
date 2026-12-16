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
; function call are references.

(expression
  (variable_expr
    (identifier) @name) @reference.variable
  .
  [
    (get_attr)
    (index)
    (splat)
  ])

(function_call
  (identifier) @name) @reference.call
