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

; `@property --gap { ... }` registers `--gap`.

((at_rule
  (at_keyword)
  .
  (keyword_query) @name) @definition.variable
  (#match? @definition.variable "^@property[ \t\r\n]")
  (#match? @name "^--"))

; The longhand accepts names like "linear" and "reverse". Those words are
; timing and direction keywords in the shorthand, not reserved names here.

(keyframes_statement
  (keyframes_name) @name) @definition.keyframes

((declaration
  (property_name)
  (plain_value) @name) @reference.keyframes
  (#match? @reference.keyframes "^(-[a-z]+-)?animation-name[ \t\r\n]*:")
  (#not-any-of? @name
    "none" "initial" "inherit" "unset" "revert" "revert-layer" "default"))

; Keep the shorthand conservative when the same word has another meaning.
((declaration
  (property_name)
  (plain_value) @name) @reference.keyframes
  (#match? @reference.keyframes "^(-[a-z]+-)?animation[ \t\r\n]*:")
  (#not-any-of? @name
    "none" "initial" "inherit" "unset" "revert" "revert-layer" "default"
    "linear" "ease" "ease-in" "ease-out" "ease-in-out" "step-start" "step-end"
    "infinite" "normal" "reverse" "alternate" "alternate-reverse"
    "forwards" "backwards" "both" "running" "paused"))

; `@namespace svg url(...)` defines the prefix `svg`; `svg|circle` refers to it.

(namespace_statement
  (namespace_name) @name) @definition.namespace

(namespace_selector
  .
  (tag_name) @name) @reference.namespace
