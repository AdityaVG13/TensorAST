class Address {
  final String? street;
  final String city;
  Address(this.city, [this.street]);
}

class Person {
  final String name;
  final Address? address;
  late final int age;
  Person(this.name, {this.address});
}

String streetOf(Person? p) => p?.address?.street ?? 'unknown street';

int lengthOrZero(String? s) {
  if (s == null) {
    return 0;
  }
  return s.length;
}

void requireName(String? name) {
  final n = name ?? (throw ArgumentError.notNull('name'));
  print(n.trim());
}

void main() {
  Person? nobody;
  final alice = Person('Alice', address: Address('Paris', 'Rue 1'));
  final bob = Person('Bob');
  bob.age = 30;

  print(streetOf(nobody));
  print(streetOf(alice));
  print(streetOf(bob));
  print(lengthOrZero(null) + lengthOrZero('abc'));

  String? maybe = DateTime.now().second.isEven ? 'even' : null;
  print(maybe!.length);
  print(maybe?.toUpperCase());

  List<int?> values = [1, null, 3];
  final nonNull = values.whereType<int>().toList();
  final sum = values.fold<int>(0, (acc, v) => acc + (v ?? 0));
  print('$nonNull $sum');

  Map<String, int>? counts;
  counts ??= {};
  counts['a'] = (counts['a'] ?? 0) + 1;
  print(counts?['a']);
  final list = values?..add(4);
  print(list?.length);
  requireName('  carol ');
}
