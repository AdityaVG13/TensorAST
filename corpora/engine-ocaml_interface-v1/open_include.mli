open Stdlib
open! Printf

include Map.OrderedType
include module type of struct include List end

module M : sig
  include Set.S with type elt = string
  val of_list : string list -> t
end
