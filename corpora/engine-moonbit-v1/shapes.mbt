///|
pub(all) enum Shape {
  Circle(Double)
  Rect(width~ : Double, height~ : Double)
  Triangle(Double, Double, Double)
  Empty
} derive(Show)

///|
pub fn area(s : Shape) -> Double {
  match s {
    Circle(r) => 3.14159 * r * r
    Rect(width~, height~) => width * height
    Triangle(a, b, c) => {
      let p = (a + b + c) / 2.0
      (p * (p - a) * (p - b) * (p - c)).sqrt()
    }
    Empty => 0.0
  }
}

///|
pub fn perimeter(s : Shape) -> Double {
  match s {
    Circle(r) => 2.0 * 3.14159 * r
    Rect(width~, height~) => 2.0 * (width + height)
    Triangle(a, b, c) => a + b + c
    _ => 0.
  }
}

///|
fn describe(s : Shape) -> String {
  let kind = match s {
    Circle(_) => "circle"
    Rect(..) => "rectangle"
    Triangle(_, _, _) => "triangle"
    Empty => "nothing"
  }
  "a \{kind} with area \{area(s)}"
}

///|
pub fn largest(shapes : Array[Shape]) -> Shape {
  let mut best = Empty
  let mut best_area = -1.0
  for s in shapes {
    let a = area(s)
    if a > best_area {
      best = s
      best_area = a
    }
  }
  best
}

///|
fn is_round(s : Shape) -> Bool {
  s is Circle(_)
}

///|
test "areas" {
  let shapes = [
    Circle(1.0),
    Rect(width=2.0, height=3.0),
    Triangle(3.0, 4.0, 5.0),
  ]
  assert_eq(area(shapes[1]), 6.0)
  assert_eq(area(shapes[2]), 6.0)
  assert_true(is_round(shapes[0]))
  assert_false(is_round(Empty))
  inspect(describe(Empty), content="a nothing with area 0")
  let big = largest(shapes)
  guard big is Rect(..) else { fail("wrong shape") }
}
