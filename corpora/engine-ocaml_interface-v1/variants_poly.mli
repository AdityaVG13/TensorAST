type json =
  [ `Null
  | `Bool of bool
  | `Number of float
  | `String of string
  | `List of json list
  | `Assoc of (string * json) list ]

val to_string : [< json ] -> string
val parse : string -> [> `Null | `Bool of bool ]
