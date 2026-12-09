int add(int a, int b) => a + b;

int sumAll(List<int> xs, [int start = 0]) {
  var total = start;
  for (final x in xs) total += x;
  return total;
}

String format(String text, {String prefix = '', required int width}) =>
    (prefix + text).padLeft(width);

Function makeAdder(int n) => (int x) => x + n;

int Function(int) compose(int Function(int) f, int Function(int) g) {
  return (x) => f(g(x));
}

void forEachIndexed<T>(Iterable<T> items, void Function(int index, T item) action) {
  var i = 0;
  for (final item in items) {
    action(i++, item);
  }
}

class Memo<K, V> {
  final V Function(K) _compute;
  final Map<K, V> _cache = {};
  Memo(this._compute);
  V call(K key) => _cache.putIfAbsent(key, () => _compute(key));
}

void main() {
  print(add(2, 3));
  print(sumAll([1, 2, 3]));
  print(sumAll([1, 2, 3], 10));
  print(format('x', width: 5, prefix: '>'));

  final add5 = makeAdder(5);
  print(add5(10));

  final inc = (int x) => x + 1;
  int dbl(int x) => x * 2;
  print(compose(inc, dbl)(4));

  var counter = 0;
  void bump() {
    counter++;
  }

  bump();
  bump();
  print('counter: $counter');

  forEachIndexed(['a', 'b'], (i, s) => print('$i:$s'));

  final slowSquare = Memo<int, int>((n) {
    print('computing $n');
    return n * n;
  });
  print(slowSquare(4));
  print(slowSquare(4));

  final ops = <String, int Function(int, int)>{
    '+': (a, b) => a + b,
    '-': (a, b) => a - b,
    '*': (a, b) => a * b,
  };
  ops.forEach((name, op) => print('$name ${op(6, 3)}'));
  print(Function.apply(add, [1, 2]));
  print([3, 1, 2]..sort(Comparable.compare));
}
