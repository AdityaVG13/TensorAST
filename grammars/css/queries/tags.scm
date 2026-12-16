; Authored by TensorAST, not upstream (see grammars/NOTICE).

; A custom property declaration `--gap: 1rem` defines `--gap`; `var(--gap)`
; refers to it.

(declaration
  (property_name) @name
  (#match? @name "^--")) @definition.variable

((call_expression
  (function_name)
  (arguments
    .
    (plain_value) @name)) @reference.variable
  (#match? @reference.variable "^var[(]")
  (#match? @name "^--"))

; `@keyframes fade` defines `fade`; `animation-name` and `animation` values
; that are not animation keywords refer to it.

(keyframes_statement
  (keyframes_name) @name) @definition.keyframes

((declaration
  (property_name)
  (plain_value) @name) @reference.keyframes
  (#match? @reference.keyframes "^animation(-name)?[ \t\r\n]*:")
  (#not-any-of? @name
    "none" "initial" "inherit" "unset" "revert" "revert-layer"
    "linear" "ease" "ease-in" "ease-out" "ease-in-out" "step-start" "step-end"
    "infinite" "normal" "reverse" "alternate" "alternate-reverse"
    "forwards" "backwards" "both" "running" "paused"))
