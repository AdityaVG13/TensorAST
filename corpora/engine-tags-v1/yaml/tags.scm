; Authored by TensorAST, not upstream (see grammars/NOTICE).

; `&name` defines an anchor on the node it decorates; `*name` refers to it.

(_
  (anchor
    (anchor_name) @name)) @definition.anchor

(alias
  (alias_name) @name) @reference.alias
