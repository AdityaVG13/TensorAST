///|
fn fib(n : Int) -> Int {
  let mut a = 0
  let mut b = 1
  for i = 0; i < n; i = i + 1 {
    let t = a + b
    a = b
    b = t
  }
  a
}

///|
fn fib_functional(n : Int) -> Int {
  for i = 0, a = 0, b = 1; i < n; i = i + 1, a = b, b = a + b {

  } else {
    a
  }
}

///|
fn sum_to(n : Int) -> Int {
  let mut total = 0
  let mut i = 1
  while i <= n {
    total += i
    i += 1
  }
  total
}

///|
fn find_first(xs : Array[Int], pred : (Int) -> Bool) -> Int? {
  for x in xs {
    if pred(x) {
      break Some(x)
    }
  } nobreak {
    None
  }
}

///|
fn gcd(a : Int, b : Int) -> Int {
  loop a, b {
    x, 0 => x
    x, y => continue y, x % y
  }
}

///|
fn ranges() -> Int {
  let mut acc = 0
  for i in 0..<10 {
    acc += i
  }
  for j in 1..=3 {
    acc -= j
  }
  for k, v in [10, 20, 30] {
    acc += k * v
  }
  acc
}

///|
fn nested() -> Array[(Int, Int)] {
  let out = []
  outer~: for i in 0..<4 {
    for j in 0..<4 {
      if j > i {
        continue outer~
      }
      if i == 3 {
        break outer~
      }
      out.push((i, j))
    }
  }
  out
}

///|
test "loops" {
  assert_eq(fib(10), 55)
  assert_eq(fib_functional(10), 55)
  assert_eq(sum_to(100), 5050)
  assert_eq(find_first([1, 4, 9], fn(x) { x > 3 }), Some(4))
  assert_eq(gcd(48, 18), 6)
  assert_eq(ranges(), 74)
  assert_eq(nested().length(), 6)
}
