///|
/// A small tokenizer for arithmetic expressions.
pub enum Token {
  Num(Int)
  Ident(String)
  Op(Char)
  LParen
  RParen
} derive(Show, Eq)

///|
fn is_digit(c : Char) -> Bool {
  c >= '0' && c <= '9'
}

///|
fn is_alpha(c : Char) -> Bool {
  (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_'
}

///|
pub fn tokenize(src : String) -> Array[Token] {
  let tokens = []
  let chars = src.to_array()
  let mut i = 0
  while i < chars.length() {
    let c = chars[i]
    if c == ' ' || c == '\t' {
      i += 1
      continue
    }
    if is_digit(c) {
      let mut n = 0
      while i < chars.length() && is_digit(chars[i]) {
        n = n * 10 + (chars[i].to_int() - 48)
        i += 1
      }
      tokens.push(Num(n))
    } else if is_alpha(c) {
      let start = i
      while i < chars.length() && (is_alpha(chars[i]) || is_digit(chars[i])) {
        i += 1
      }
      tokens.push(Ident(src.substring(start~, end=i)))
    } else {
      let tok = match c {
        '(' => LParen
        ')' => RParen
        '+' | '-' | '*' | '/' => Op(c)
        _ => abort("unexpected \{c}")
      }
      tokens.push(tok)
      i += 1
    }
  }
  tokens
}

///|
fn precedence(op : Char) -> Int {
  match op {
    '+' | '-' => 1
    '*' | '/' => 2
    _ => 0
  }
}

///|
test "tokenize" {
  let toks = tokenize("x1 + 42 * (y - 3)")
  assert_eq(toks.length(), 9)
  assert_eq(toks[0], Ident("x1"))
  assert_eq(toks[2], Num(42))
  assert_eq(toks[4], LParen)
  assert_eq(precedence('*'), 2)
}
