(** Documentation comment for the module.
    It spans several lines and mentions [code] and {b bold} text. *)

(* A regular comment. *)

(* Nested (* comments (* are *) allowed *) in OCaml. *)

(* Comments may contain strings: "this *) is not the end" *)

(* And character literals like '"' are fine too. *)

(**)

(***)

(** [add a b] returns the sum of [a] and [b]. *)
let add a b = a + b (* trailing comment *)

let mul (* inline *) a b = a * b

(*
 * Block style
 * comment with stars
 *)
let sub a b =
  (* subtract *)
  a - b

let it's_fine = 1 (* it's a comment with an apostrophe *)

(** @deprecated use [add] instead *)
let plus = add

(* TODO: handle overflow; see issue #42 *)
let () = Printf.printf "%d %d %d %d\n" (add 1 2) (mul 3 4) (sub 9 5) (plus it's_fine 1)
