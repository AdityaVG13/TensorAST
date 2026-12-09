type point = { x : float; y : float }

type shape =
  | Circle of { center : point; radius : float }
  | Rect of point * point
  | Polygon of point list

let origin = { x = 0.0; y = 0.0 }

let translate dx dy p = { p with x = p.x +. dx; y = p.y +. dy }

let area = function
  | Circle { radius; _ } -> Float.pi *. radius *. radius
  | Rect (a, b) -> abs_float ((b.x -. a.x) *. (b.y -. a.y))
  | Polygon pts ->
    let rec loop acc = function
      | a :: (b :: _ as rest) -> loop (acc +. (a.x *. b.y) -. (b.x *. a.y)) rest
      | _ -> acc
    in
    abs_float (loop 0.0 pts) /. 2.0

type mutable_counter = { mutable count : int; label : string }

let bump c = c.count <- c.count + 1

let describe s =
  match s with
  | Circle _ -> "circle"
  | Rect _ -> "rectangle"
  | Polygon [] -> "empty polygon"
  | Polygon _ -> "polygon"

let () =
  let c = { count = 0; label = "clicks" } in
  bump c;
  bump c;
  Printf.printf "%s: %d\n" c.label c.count;
  print_endline (describe (Rect (origin, translate 2.0 3.0 origin)))
