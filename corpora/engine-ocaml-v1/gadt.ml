type _ term =
  | Int : int -> int term
  | Bool : bool -> bool term
  | If : bool term * 'a term * 'a term -> 'a term
  | Pair : 'a term * 'b term -> ('a * 'b) term
  | Fst : ('a * 'b) term -> 'a term

let rec eval : type a. a term -> a = function
  | Int n -> n
  | Bool b -> b
  | If (c, t, e) -> if eval c then eval t else eval e
  | Pair (a, b) -> (eval a, eval b)
  | Fst p -> fst (eval p)

type 'a tree = Leaf | Node of 'a tree * 'a * 'a tree

let rec depth : 'a. 'a tree -> int = function
  | Leaf -> 0
  | Node (l, _, r) -> 1 + max (depth l) (depth r)

type ('k, 'v) assoc = ('k * 'v) list

let find (type k) (module E : Map.OrderedType with type t = k) (key : k) (l : (k, 'v) assoc) =
  List.find_opt (fun (k', _) -> E.compare k' key = 0) l

type poly = { f : 'a. 'a -> 'a }

let id_rec = { f = (fun x -> x) }

let () =
  let t = If (Bool true, Pair (Int 1, Int 2), Pair (Int 3, Int 4)) in
  let a, b = eval t in
  Printf.printf "%d %d %d\n" a b (depth (Node (Leaf, 1, Node (Leaf, 2, Leaf))));
  ignore (id_rec.f 3, find (module Int) 2 [ (1, "a"); (2, "b") ])
