module type S = sig
  type key
  type 'a t
  val find : key -> 'a t -> 'a option
end

module type MAKER = functor (K : sig type t val equal : t -> t -> bool end) -> S with type key = K.t

module Hashed (H : Hashtbl.HashedType) : S with type key = H.t
module Alias = Stdlib.List
