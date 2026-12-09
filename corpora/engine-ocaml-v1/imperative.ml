let counter = ref 0

let incr_counter () =
  counter := !counter + 1;
  !counter

let sum_array arr =
  let total = ref 0 in
  for i = 0 to Array.length arr - 1 do
    total := !total + arr.(i)
  done;
  !total

let reverse_in_place arr =
  let n = Array.length arr in
  for i = 0 to (n / 2) - 1 do
    let tmp = arr.(i) in
    arr.(i) <- arr.(n - 1 - i);
    arr.(n - 1 - i) <- tmp
  done

let countdown n =
  let i = ref n in
  while !i > 0 do
    Printf.printf "%d..." !i;
    decr i
  done;
  print_endline "liftoff"

let bytes_demo () =
  let b = Bytes.create 5 in
  Bytes.fill b 0 5 'x';
  Bytes.set b 0 'H';
  let s = "hello" in
  Printf.printf "%c %s\n" s.[1] (Bytes.to_string b)

let table () =
  let h = Hashtbl.create 16 in
  Hashtbl.replace h "one" 1;
  Hashtbl.replace h "two" 2;
  for i = 10 downto 8 do
    Hashtbl.add h (string_of_int i) i
  done;
  Hashtbl.length h

let () =
  ignore (incr_counter ());
  let a = [| 1; 2; 3; 4; 5 |] in
  reverse_in_place a;
  Printf.printf "sum=%d first=%d\n" (sum_array a) a.(0);
  countdown 3;
  bytes_demo ();
  Printf.printf "table=%d\n" (table ())
