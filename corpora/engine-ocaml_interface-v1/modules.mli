module type ORDERED = sig
  type t
  val compare : t -> t -> int
end

module Int_order : ORDERED with type t = int

module Make (O : ORDERED) : sig
  type elt = O.t
  type set
  val empty : set
  val add : elt -> set -> set
  val mem : elt -> set -> bool
end
