type obj = < name : string; age : int >
type 'a open_obj = < name : string; .. > as 'a
val greet : < name : string; .. > -> string
val make : string -> < get : string; set : string -> unit >
val poly : < m : 'a. 'a -> 'a >
