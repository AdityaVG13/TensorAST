[@@@warning "-32"]

type user = {
  id : int;
  name : string; [@default "anonymous"]
  email : string option;
}
[@@deriving show, eq]

let unused_helper x = x + 1 [@@inline]

let fast_path x = (x * 2) [@inlined]

external c_sqrt : float -> float = "caml_sqrt_float" [@@noalloc]

let[@warning "-27"] ignore_arg x y = x

let log fmt = Printf.ksprintf (fun s -> prerr_endline s) fmt [@@ocaml.deprecated "use Logs"]

let%test "addition" = 1 + 1 = 2

let query = [%sql "SELECT * FROM t"]

let quoted = {%html|<b>hi</b>|}

module M = struct
  let value = 42 [@@ocaml.doc "the answer"]
end
[@@ocaml.warning "-60"]

let () =
  let u = { id = 1; name = "x"; email = None } in
  Printf.printf "%d %s %f %d\n" u.id u.name (c_sqrt 2.0) (fast_path M.value)
