open Printf
open! Stdlib

module Config = struct
  let verbose = ref false
  let name = "app"

  module Defaults = struct
    let port = 8080
    let host = "localhost"
  end
end

module C = Config
module D = Config.Defaults

include struct
  let version = "1.0.0"
end

let address () = sprintf "%s:%d" D.host D.port

let local_open () =
  let open Config in
  if !verbose then printf "verbose mode for %s\n" name

let short_open () = Config.Defaults.(host ^ ":" ^ string_of_int port)

module type LOGGER = sig
  val log : string -> unit
end

module Console : LOGGER = struct
  let log msg = eprintf "[log] %s\n" msg
end

let logger = (module Console : LOGGER)

let use_logger (module L : LOGGER) msg = L.log msg

module rec Even : sig val check : int -> bool end = struct
  let check n = n = 0 || Odd.check (n - 1)
end
and Odd : sig val check : int -> bool end = struct
  let check n = n <> 0 && Even.check (n - 1)
end

let () =
  C.verbose := true;
  local_open ();
  print_endline (address ());
  print_endline (short_open ());
  use_logger logger version;
  printf "%b\n" (Even.check 10)
