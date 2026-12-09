exception Parse_error of string * int
exception Timeout

let parse_int s =
  match int_of_string_opt s with
  | Some n -> n
  | None -> raise (Parse_error (s, String.length s))

let safe_div a b =
  try Ok (a / b) with
  | Division_by_zero -> Error "division by zero"

let with_file path f =
  let ic = open_in path in
  Fun.protect ~finally:(fun () -> close_in ic) (fun () -> f ic)

let read_lines path =
  with_file path (fun ic ->
      let rec loop acc =
        match input_line ic with
        | line -> loop (line :: acc)
        | exception End_of_file -> List.rev acc
      in
      loop [])

let retry ~attempts f =
  let rec go n =
    try f () with
    | Timeout when n > 1 -> go (n - 1)
    | Timeout -> failwith "gave up"
  in
  go attempts

let () =
  (try ignore (parse_int "12x") with
   | Parse_error (s, len) -> Printf.eprintf "bad %S (%d)\n" s len);
  (match safe_div 10 0 with
   | Ok v -> Printf.printf "%d\n" v
   | Error msg -> prerr_endline msg);
  assert (retry ~attempts:3 (fun () -> 7) = 7)
