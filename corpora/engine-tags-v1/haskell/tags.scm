; Authored by TensorAST, not upstream (see grammars/NOTICE).

; modules and imports

(header
  module: (module) @name) @definition.module

(import
  module: (module) @name) @reference.import

; types and classes

(data_type
  name: (name) @name) @definition.class

(newtype
  name: (name) @name) @definition.class

(type_synonym
  name: (name) @name) @definition.type

(type_family
  name: (name) @name) @definition.type

(data_family
  name: (name) @name) @definition.type

(class
  name: (name) @name) @definition.interface

(class_declarations
  (signature
    name: (variable) @name) @definition.method)

(instance
  name: (name) @name) @reference.implementation

(instance_declarations
  [
    (function
      name: (variable) @name)
    (bind
      name: (variable) @name)
  ] @definition.method)

; top-level functions (one tag per equation)

(declarations
  [
    (function
      name: (variable) @name)
    (bind
      name: (variable) @name)
  ] @definition.function)

; references

(apply
  function: (variable) @name) @reference.call

(apply
  function: (qualified
    id: (variable) @name)) @reference.call
