type expr =
  | Num of int
  | Var of string
  | Add of expr * expr
  | Mul of expr * expr
  | Let of string * expr * expr

type color = [ `Red | `Green | `Blue | `Rgb of int * int * int ]

let rec eval env = function
  | Num n -> n
  | Var x -> (try List.assoc x env with Not_found -> failwith ("unbound " ^ x))
  | Add (a, b) -> eval env a + eval env b
  | Mul (a, b) -> eval env a * eval env b
  | Let (x, e, body) -> eval ((x, eval env e) :: env) body

let rec show = function
  | Num n -> string_of_int n
  | Var x -> x
  | Add (a, b) -> "(" ^ show a ^ " + " ^ show b ^ ")"
  | Mul (a, b) -> show a ^ " * " ^ show b
  | Let (x, e, b) -> "let " ^ x ^ " = " ^ show e ^ " in " ^ show b

let to_hex : color -> string = function
  | `Red -> "#ff0000"
  | `Green -> "#00ff00"
  | `Blue -> "#0000ff"
  | `Rgb (r, g, b) -> Printf.sprintf "#%02x%02x%02x" r g b

let classify n =
  match n with
  | 0 -> "zero"
  | n when n < 0 -> "negative"
  | 1 | 2 | 3 -> "small"
  | _ -> "large"

let () =
  let e = Let ("x", Num 5, Add (Var "x", Mul (Num 2, Num 3))) in
  Printf.printf "%s = %d\n" (show e) (eval [] e);
  print_endline (to_hex (`Rgb (16, 32, 255)));
  print_endline (classify (-4))
