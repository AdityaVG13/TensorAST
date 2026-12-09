(* A simple functional stack with a module signature. *)

module type STACK = sig
  type 'a t
  exception Empty
  val empty : 'a t
  val is_empty : 'a t -> bool
  val push : 'a -> 'a t -> 'a t
  val pop : 'a t -> 'a * 'a t
  val size : 'a t -> int
end

module Stack : STACK = struct
  type 'a t = 'a list
  exception Empty

  let empty = []
  let is_empty s = s = []
  let push x s = x :: s

  let pop = function
    | [] -> raise Empty
    | x :: rest -> (x, rest)

  let size = List.length
end

let () =
  let s = Stack.(push 3 (push 2 (push 1 empty))) in
  let top, rest = Stack.pop s in
  Printf.printf "top=%d size=%d\n" top (Stack.size rest)
