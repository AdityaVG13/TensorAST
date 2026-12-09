#!/usr/bin/env ocaml
# 1 "directives.ml"
(* Toplevel script with line directives and polymorphic comparison. *)

let numbers = [ 3.5; -1.25; 1e3; 0x1F |> float_of_int; 0o17 |> float_of_int; 0b101 |> float_of_int ]

let big = 1_000_000
let neg = -42
let chr = Char.code 'z'
let i64 = 12L
let i32 = 7l
let native = 3n

# 20 "generated.ml"
let lazy_value = lazy (print_endline "forced"; 10)

let force_it () = Lazy.force lazy_value + 1

let tuple = (1, "two", 3.0)
let (a, _, c) = tuple

let unit_fn () = ()

let ops x y = (x land y, x lor y, x lxor y, x lsl 2, x asr 1, not (x = y), x <> y, x == y, x != y)

let () =
  List.iter (Printf.printf "%g ") numbers;
  Printf.printf "\n%d %d %d %Ld %ld %nd\n" big neg chr i64 i32 native;
  Printf.printf "%d %d %f\n" (force_it ()) a c;
  unit_fn ();
  ignore (ops 6 3)
