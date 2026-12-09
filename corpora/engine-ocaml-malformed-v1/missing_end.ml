module Counter = struct
  let count = ref 0

  let incr () =
    count := !count + 1

  let get () = !count

let () =
  for i = 1 to 3 do
    Counter.incr ()
  ;
  Printf.printf "%d\n" (Counter.get ())
