module type ORDERED = sig
  type t
  val compare : t -> t -> int
end

module type SET = sig
  type elt
  type t
  val empty : t
  val add : elt -> t -> t
  val mem : elt -> t -> bool
  val elements : t -> elt list
end

module MakeSet (Ord : ORDERED) : SET with type elt = Ord.t = struct
  type elt = Ord.t
  type t = Leaf | Node of t * elt * t

  let empty = Leaf

  let rec add x = function
    | Leaf -> Node (Leaf, x, Leaf)
    | Node (l, v, r) as n ->
      let c = Ord.compare x v in
      if c = 0 then n
      else if c < 0 then Node (add x l, v, r)
      else Node (l, v, add x r)

  let rec mem x = function
    | Leaf -> false
    | Node (l, v, r) ->
      let c = Ord.compare x v in
      c = 0 || (if c < 0 then mem x l else mem x r)

  let elements t =
    let rec go acc = function
      | Leaf -> acc
      | Node (l, v, r) -> go (v :: go acc r) l
    in
    go [] t
end

module IntSet = MakeSet (struct
  type t = int
  let compare = compare
end)

module StringMap = Map.Make (String)

let () =
  let s = List.fold_left (fun acc x -> IntSet.add x acc) IntSet.empty [5; 1; 3; 1] in
  List.iter (Printf.printf "%d ") (IntSet.elements s);
  let m = StringMap.(empty |> add "a" 1 |> add "b" 2) in
  StringMap.iter (fun k v -> Printf.printf "%s=%d\n" k v) m
