let rec length = function [] -> 0 | _ :: tl -> 1 + length tl

let rec map f = function
  | [] -> []
  | x :: xs -> f x :: map f xs

let rec take n l =
  match (n, l) with
  | 0, _ | _, [] -> []
  | n, x :: xs -> x :: take (n - 1) xs

let range a b = List.init (b - a) (fun i -> a + i)

let partition p l =
  List.fold_right (fun x (yes, no) -> if p x then (x :: yes, no) else (yes, x :: no)) l ([], [])

let rec quicksort = function
  | [] -> []
  | pivot :: rest ->
    let smaller, larger = partition (fun x -> x < pivot) rest in
    quicksort smaller @ [ pivot ] @ quicksort larger

let zip_with f a b = List.map2 f a b

let flatten ll = List.concat ll

let seq_demo () =
  Seq.ints 1
  |> Seq.filter (fun x -> x mod 3 = 0)
  |> Seq.take 4
  |> List.of_seq

let arrays () =
  let m = Array.make_matrix 3 3 0 in
  m.(1).(1) <- 5;
  Array.to_list (Array.map Array.length m)

let () =
  let l = [ 5; 3; 8; 1; 9; 2 ] in
  List.iter (Printf.printf "%d ") (quicksort l);
  print_newline ();
  Printf.printf "%d %d\n" (length (take 3 l)) (List.length (range 0 10));
  ignore (map succ l, zip_with ( + ) [ 1 ] [ 2 ], flatten [ [ 1 ]; [ 2; 3 ] ]);
  ignore (seq_demo (), arrays ())
