module type SHOW = sig
  type t
  val show : t -> string
end

val show_with : (module SHOW with type t = 'a) -> 'a -> string
val packed : (module SHOW) list

module rec A : sig type t = Leaf | Node of B.t end
and B : sig type t = A.t list end
