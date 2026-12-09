let make_window ~title ?(width = 800) ?(height = 600) ?border () =
  let border = match border with Some b -> b | None -> 1 in
  Printf.sprintf "%s: %dx%d (border %d)" title width height border

let w1 = make_window ~title:"Main" ()
let w2 = make_window ~title:"Small" ~width:320 ~height:240 ~border:0 ()

let apply_twice ~f x = f (f x)

let scale ?(factor = 2) n = n * factor

let pipeline =
  [ 1; 2; 3; 4 ]
  |> List.map (fun x -> x * x)
  |> List.filter (fun x -> x mod 2 = 0)
  |> List.fold_left ( + ) 0

let compose f g x = f (g x)
let ( >> ) f g = compose g f
let ( let* ) o f = Option.bind o f

let lookup_both a b env =
  let* x = List.assoc_opt a env in
  let* y = List.assoc_opt b env in
  Some (x + y)

let curried = fun a -> fun b -> a - b
let partial = curried 10
let anon = function x -> x + 1

let () =
  print_endline w1;
  print_endline w2;
  Printf.printf "%d %d %d\n" (apply_twice ~f:(scale ~factor:3) 1) pipeline (partial 4);
  let inc_then_double = anon >> scale in
  Printf.printf "%d\n" (inc_then_double 5);
  match lookup_both "a" "b" [ ("a", 1); ("b", 2) ] with
  | Some v -> Printf.printf "sum %d\n" v
  | None -> ()
