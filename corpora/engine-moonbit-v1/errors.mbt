///|
pub suberror ParseError {
  UnexpectedChar(Char, Int)
  UnexpectedEof
  Overflow(String)
} derive(Show)

///|
suberror DivByZero

///|
fn digit_value(c : Char) -> Int raise ParseError {
  if c >= '0' && c <= '9' {
    c.to_int() - '0'.to_int()
  } else {
    raise UnexpectedChar(c, 0)
  }
}

///|
pub fn parse_int(s : String) -> Int raise ParseError {
  if s.is_empty() {
    raise UnexpectedEof
  }
  let mut acc = 0
  for c in s {
    let d = digit_value(c)
    if acc > 214748364 {
      raise Overflow(s)
    }
    acc = acc * 10 + d
  }
  acc
}

///|
fn safe_div(a : Int, b : Int) -> Int raise {
  if b == 0 {
    raise DivByZero
  }
  a / b
}

///|
fn parse_or_default(s : String, default : Int) -> Int {
  try parse_int(s) catch {
    UnexpectedEof => default
    UnexpectedChar(_, _) => default
    Overflow(_) => -1
  } noraise {
    v => v
  }
}

///|
fn to_result(s : String) -> Result[Int, ParseError] {
  try? parse_int(s)
}

///|
fn sum_all(items : Array[String]) -> Int raise ParseError {
  let mut total = 0
  for item in items {
    total += parse_int(item)
  }
  total
}

///|
test "errors" {
  assert_eq(parse_int("123"), 123)
  assert_eq(parse_or_default("", 7), 7)
  assert_eq(parse_or_default("12x", 0), 0)
  let r = to_result("42")
  assert_eq(r, Ok(42))
  let e = try? safe_div(1, 0)
  assert_true(e is Err(_))
  let x = parse_int("9") catch { _ => 0 }
  assert_eq(x, 9)
}
