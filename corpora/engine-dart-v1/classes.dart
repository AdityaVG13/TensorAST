import 'dart:math' as math;

abstract class Shape {
  const Shape();

  double get area;
  double get perimeter;

  @override
  String toString() => '$runtimeType(area: ${area.toStringAsFixed(2)})';
}

class Circle extends Shape {
  final double radius;

  const Circle(this.radius) : assert(radius >= 0);

  @override
  double get area => math.pi * radius * radius;

  @override
  double get perimeter => 2 * math.pi * radius;
}

class Rectangle extends Shape implements Comparable<Rectangle> {
  final double width, height;

  Rectangle(this.width, this.height);

  Rectangle.square(double side) : this(side, side);

  factory Rectangle.fromMap(Map<String, num> map) {
    return Rectangle(map['w']!.toDouble(), map['h']!.toDouble());
  }

  @override
  double get area => width * height;

  @override
  double get perimeter => 2 * (width + height);

  @override
  int compareTo(Rectangle other) => area.compareTo(other.area);

  Rectangle operator +(Rectangle other) =>
      Rectangle(width + other.width, height + other.height);

  @override
  bool operator ==(Object other) =>
      other is Rectangle && other.width == width && other.height == height;

  @override
  int get hashCode => Object.hash(width, height);
}

class Counter {
  int _value = 0;
  static int instances = 0;

  Counter() {
    instances++;
  }

  int get value => _value;
  set value(int v) {
    if (v < 0) throw ArgumentError.value(v, 'v', 'must be non-negative');
    _value = v;
  }

  void increment([int by = 1]) => _value += by;
}

void main() {
  final shapes = <Shape>[const Circle(1.5), Rectangle(2, 3), Rectangle.square(4)];
  shapes.sort((a, b) => a.area.compareTo(b.area));
  for (final s in shapes) {
    print(s);
  }
  final c = Counter()..increment()..increment(5);
  print('counter=${c.value}, instances=${Counter.instances}');
}
