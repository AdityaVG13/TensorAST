external length : string -> int = "%string_length"
external unsafe_get : bytes -> int -> char = "%bytes_unsafe_get"
external time : unit -> float = "caml_sys_time" "caml_sys_time_unboxed" [@@noalloc]
val now : unit -> float
