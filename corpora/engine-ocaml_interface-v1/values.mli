(** Basic value specifications. *)

val zero : int
val succ : int -> int
val add : int -> int -> int
val compose : ('b -> 'c) -> ('a -> 'b) -> 'a -> 'c
val ( |> ) : 'a -> ('a -> 'b) -> 'b
val pair : 'a -> 'b -> 'a * 'b
