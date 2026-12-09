(** Module documentation.
    Spans several lines. *)

val deprecated_fn : unit -> unit
[@@deprecated "use new_fn instead"]

val new_fn : unit -> unit
(** The replacement. *)

type t = private int [@@immediate]

[@@@warning "-32"]
val unused : int
