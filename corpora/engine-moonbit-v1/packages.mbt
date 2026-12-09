// Package-qualified calls, maps, options and comments.

/* A block comment
   spanning several lines */

///|
fn lookup(table : Map[String, Int], key : String) -> Int {
  match table.get(key) {
    Some(v) => v
    None => 0 // missing keys count as zero
  }
}

///|
fn word_freq(text : String) -> Map[String, Int] {
  let freq : Map[String, Int] = {}
  for w in text.split(" ") {
    let w = w.to_string()
    if w == "" {
      continue
    }
    freq[w] = lookup(freq, w) + 1
  }
  freq
}

///|
fn first_or(xs : Array[Int], default : Int) -> Int {
  xs.get(0).unwrap_or(default)
}

///|
fn maybe_len(s : String?) -> Int {
  match s {
    Some(str) => str.length()
    None => -1
  }
}

///|
fn chained(o : Int?) -> Int {
  o.map(fn(x) { x + 1 }).filter(fn(x) { x > 1 }).or(0)
}

///|
fn use_packages() -> Unit {
  let r = @math.sqrt(16.0)
  let s = @strconv.parse_int("10") catch { _ => 0 }
  let q = @immut/list.of([1, 2, 3])
  println(r)
  println(s)
  println(q)
}

///|
fn let_destructure() -> Int {
  let (a, b) = (1, 2)
  let { x, y } = { x: 3, y: 4 }
  let [first, second, ..] = [5, 6, 7]
  a + b + x + y + first + second
}

///|
test "maps" {
  let f = word_freq("a b a c b a")
  assert_eq(f["a"], 3)
  assert_eq(lookup(f, "z"), 0)
  assert_eq(first_or([], 9), 9)
  assert_eq(maybe_len(Some("abc")), 3)
  assert_eq(maybe_len(None), -1)
  assert_eq(chained(Some(1)), 2)
  assert_eq(let_destructure(), 21)
}
