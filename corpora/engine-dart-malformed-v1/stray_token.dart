import 'dart:math';

class Point {
  final double x, y;
  const Point(this.x, this.y);
  double distanceTo(Point o) => sqrt(pow(x - o.x, 2) + pow(y - o.y, 2));
}

void main() {
  const a = Point(0, 0);
  const b = Point(3, 4) ];
  print(a.distanceTo(b));
  final list = [a, b] # extra;
  print(list.length);
}
