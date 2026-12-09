(* String literals, escapes, quoted strings and format strings. *)

let greeting = "Hello, world!\n"
let tab = "a\tb"
let quote = "She said \"hi\""
let backslash = "C:\\temp\\file"
let decimal = "\065\066\067"
let hex = "\x41\x42"
let unicode = "caf\u{e9}"
let multiline = "first line \
                 continued line"
let empty = ""

let html = {|<div class="box">Hello</div>|}
let sql = {sql|SELECT * FROM users WHERE name = 'bob' | 'alice'|sql}
let nested = {x| a {| b |} c |x}

let ch = 'a'
let newline_char = '\n'
let quote_char = '\''
let code_char = '\100'

let fmt name age = Printf.sprintf "%s is %d years old (%.2f%%)" name age 99.5
let padded = Printf.sprintf "[%5d] [%-8s] [%08.3f]" 42 "left" 3.14159
let pp ppf v = Format.fprintf ppf "@[<hov 2>value:@ %d@]" v

let () =
  print_string greeting;
  print_endline quote;
  print_endline html;
  print_endline sql;
  print_endline (fmt "Ann" 31);
  print_endline padded;
  Printf.printf "%c%c\n" ch code_char;
  ignore (tab, backslash, decimal, hex, unicode, multiline, empty, nested,
          newline_char, quote_char, pp)
