exception Not_ready
exception Parse_error of string * int
exception Timeout of { seconds : float }

val raise_if : bool -> exn -> unit
val protect : finally:(unit -> unit) -> (unit -> 'a) -> 'a
