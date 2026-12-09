///|
/// String utilities: escapes, interpolation and multiline literals.
let greeting : String = "Hello, \"world\"!\n"

///|
let tab_sep = "a\tb\tc"

///|
let unicode = "\u{1F600} and \u4E2D"

///|
pub fn banner(name : String, width : Int) -> String {
  let line = "=".repeat(width)
  let body =
    #|+----------------+
    #| welcome aboard
    #|+----------------+
  $|\{line}
  $|  hello \{name}, you are #\{width} wide
  $|\{line}
  body + "\n" + line
}

///|
fn shout(s : String) -> String {
  s.to_upper() + "!"
}

///|
fn quote(c : Char) -> String {
  match c {
    '\'' => "single"
    '"' => "double"
    '\\' => "backslash"
    '\n' => "newline"
    _ => "other: \{c}"
  }
}

///|
pub fn join_words(words : Array[String], sep~ : String = " ") -> String {
  let buf = StringBuilder::new()
  for i = 0; i < words.length(); i = i + 1 {
    if i != 0 {
      buf.write_string(sep)
    }
    buf.write_string(words[i])
  }
  buf.to_string()
}

///|
fn count_vowels(s : String) -> Int {
  let mut n = 0
  for ch in s {
    if "aeiouAEIOU".contains_char(ch) {
      n = n + 1
    }
  }
  n
}

///|
test "strings" {
  inspect(shout("hi"), content="HI!")
  inspect(quote('\''), content="single")
  assert_eq(join_words(["a", "b", "c"], sep=","), "a,b,c")
  assert_eq(join_words(["x", "y"]), "x y")
  assert_eq(count_vowels("MoonBit language"), 6)
  let bytes = b"raw\x00bytes"
  assert_eq(bytes.length(), 9)
  let doc =
    #|line one
    #|line two
  assert_true(doc.contains("two"))
}
