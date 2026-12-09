type 'a t constraint 'a = [< `A | `B ]
type +'a covariant
type -'a contravariant
type !'a injective
type nonrec t = t list

module type S = sig type t end with type t := int
module N : S with module M = String
