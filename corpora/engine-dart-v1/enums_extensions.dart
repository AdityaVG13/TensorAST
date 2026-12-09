enum Color { red, green, blue }

enum Planet implements Comparable<Planet> {
  mercury(mass: 3.303e+23, radius: 2.4397e6),
  venus(mass: 4.869e+24, radius: 6.0518e6),
  earth(mass: 5.976e+24, radius: 6.37814e6);

  const Planet({required this.mass, required this.radius});

  final double mass;
  final double radius;

  static const double G = 6.67300E-11;

  double get surfaceGravity => G * mass / (radius * radius);

  @override
  int compareTo(Planet other) => mass.compareTo(other.mass);
}

enum Status {
  active('A'),
  inactive('I');

  final String code;
  const Status(this.code);

  static Status fromCode(String code) =>
      values.firstWhere((s) => s.code == code, orElse: () => inactive);
}

extension ColorName on Color {
  String get label {
    switch (this) {
      case Color.red:
        return 'Red';
      case Color.green:
        return 'Green';
      case Color.blue:
        return 'Blue';
    }
  }

  Color get next => Color.values[(index + 1) % Color.values.length];
}

extension type UserId(int id) {
  bool get isValid => id > 0;
}

void main() {
  for (final c in Color.values) {
    print('${c.name} -> ${c.label} -> ${c.next.label}');
  }
  final sorted = [...Planet.values]..sort();
  print(sorted.map((p) => p.surfaceGravity.toStringAsFixed(2)));
  print(Status.fromCode('A'));
  print(Color.values.byName('green'));
  const id = UserId(5);
  print(id.isValid);
}
