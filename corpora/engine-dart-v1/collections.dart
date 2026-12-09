void main() {
  final list = <int>[1, 2, 3, 4, 5];
  final set = {'a', 'b', 'c'};
  final map = <String, int>{'one': 1, 'two': 2};
  final empty = <String, List<int>>{};

  final doubled = [for (final x in list) x * 2];
  final filtered = [
    for (final x in list)
      if (x.isOdd) x else -x,
  ];
  final spread = [0, ...list, ...?null, 6];
  final conditional = {
    'always': true,
    if (list.length > 3) 'long': true,
    for (final k in map.keys) k: map[k]! > 1,
  };

  final squares = list.map((x) => x * x).where((x) => x > 4).toList();
  final total = list.fold<int>(0, (sum, x) => sum + x);
  final byParity = <bool, List<int>>{};
  for (final x in list) {
    byParity.putIfAbsent(x.isEven, () => []).add(x);
  }

  list
    ..add(6)
    ..removeWhere((x) => x == 1)
    ..sort((a, b) => b.compareTo(a));

  final first = list.isNotEmpty ? list.first : null;
  final last = list.lastOrNull ?? 0;
  map['three'] ??= 3;
  empty.update('x', (v) => v..add(1), ifAbsent: () => [1]);

  final matrix = List.generate(3, (i) => List.filled(3, i));
  matrix[1][2] = 9;

  print('$doubled $filtered $spread $conditional');
  print('$squares $total $byParity $first $last');
  print(matrix.expand((row) => row).join(','));
  print(set.union({'d'}).difference({'a'}));
}
