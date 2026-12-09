///|
fn greet(name : String) -> String {
  let msg = "hello, \{name}
  msg + "!"
}

///|
fn ch() -> Char {
  'x
}

///|
fn banner() -> String {
  let s =
    #|first line
    $|value \{1 + 2
  s
}

///|
test "strings" {
  inspect(greet("bob"), content="hello, bob!")
}
