///|
/// A simple 2D point with arithmetic helpers.
pub(all) struct Point {
  x : Double
  y : Double
} derive(Show, Eq)

///|
pub fn Point::new(x : Double, y : Double) -> Point {
  { x, y }
}

///|
pub fn Point::origin() -> Point {
  { x: 0.0, y: 0.0 }
}

///|
pub fn Point::add(self : Point, other : Point) -> Point {
  { x: self.x + other.x, y: self.y + other.y }
}

///|
pub fn Point::scale(self : Point, k : Double) -> Point {
  Point::new(self.x * k, self.y * k)
}

///|
pub fn Point::dist(self : Point, other : Point) -> Double {
  let dx = self.x - other.x
  let dy = self.y - other.y
  (dx * dx + dy * dy).sqrt()
}

///|
impl Add for Point with op_add(self, other) {
  self.add(other)
}

///|
pub fn centroid(points : Array[Point]) -> Point? {
  if points.is_empty() {
    return None
  }
  let mut sx = 0.0
  let mut sy = 0.0
  for p in points {
    sx += p.x
    sy += p.y
  }
  let n = points.length().to_double()
  Some(Point::new(sx / n, sy / n))
}

///|
test "point arithmetic" {
  let a = Point::new(1.0, 2.0)
  let b = Point::new(3.5, -1.25)
  let c = a + b
  assert_eq(c.x, 4.5)
  assert_eq(c.y, 0.75)
  inspect(Point::origin(), content="{x: 0, y: 0}")
}

///|
test "centroid" {
  let pts = [Point::new(0.0, 0.0), Point::new(2.0, 0.0), Point::new(1.0, 3.0)]
  match centroid(pts) {
    Some(p) => assert_eq(p.x, 1.0)
    None => fail("expected a centroid")
  }
  assert_eq(centroid([]), None)
}
