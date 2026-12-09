type event = ..
type event += Click of int * int
type event += Key of char | Resize of { w : int; h : int }

type 'a handler = event -> 'a option
val register : 'a handler -> unit
