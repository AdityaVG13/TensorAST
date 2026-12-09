///|
/// Pipelines, closures and method chains spread across lines.
fn square(x : Int) -> Int {
  x * x
}

///|
fn add(x : Int, y : Int) -> Int {
  x + y
}

///|
pub fn process(xs : Array[Int]) -> Int {
  xs
  .filter(fn(x) { x % 2 == 0 })
  .map(square)
  .fold(init=0, add)
}

///|
pub fn piped(n : Int) -> Int {
  n
  |> square
  |> add(1)
  |> fn(v) { v * 2 }
}

///|
fn compose(f : (Int) -> Int, g : (Int) -> Int) -> (Int) -> Int {
  fn(x) { g(f(x)) }
}

///|
fn make_counter() -> () -> Int {
  let mut count = 0
  fn() {
    count += 1
    count
  }
}

///|
fn apply_twice(f : (Int) -> Int, x : Int) -> Int {
  f(f(x))
}

///|
fn arrows(xs : Array[Int]) -> Array[Int] {
  xs.map(x => x + 1).filter(x => x > 2)
}

///|
fn builder() -> String {
  let sb = StringBuilder::new()
  sb
  ..write_string("a")
  ..write_string("b")
  ..write_char('c')
  sb.to_string()
}

///|
test "pipeline" {
  assert_eq(process([1, 2, 3, 4]), 20)
  assert_eq(piped(3), 20)
  let inc_then_sq = compose(fn(x) { x + 1 }, square)
  assert_eq(inc_then_sq(2), 9)
  let c = make_counter()
  let _ = c()
  assert_eq(c(), 2)
  assert_eq(apply_twice(square, 3), 81)
  assert_eq(arrows([1, 2, 3]), [3, 4])
  inspect(builder(), content="abc")
  let total = [1, 2, 3]
    .iter()
    .map(fn { x => x * 10 })
    .fold(init=0, fn(a, b) { a + b })
  assert_eq(total, 60)
}
