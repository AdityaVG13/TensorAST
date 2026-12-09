val create : ?size:int -> ?name:string -> unit -> t
val iter : f:('a -> unit) -> 'a list -> unit
val fold_left : f:('acc -> 'a -> 'acc) -> init:'acc -> 'a list -> 'acc
val split : on:char -> ?limit:int -> string -> string list
