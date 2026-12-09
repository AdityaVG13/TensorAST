typedef Predicate<T> = bool Function(T value);
typedef void Callback(String message);
typedef JsonMap = Map<String, dynamic>;

mixin Logger {
  final List<String> _log = [];
  void log(String msg) => _log.add('[${runtimeType}] $msg');
  List<String> get entries => List.unmodifiable(_log);
}

mixin Validator<T> on Object {
  bool validate(T value);
}

abstract interface class Repository<K, V> {
  V? find(K key);
  void save(K key, V value);
}

class MemoryRepository<K extends Comparable<K>, V> with Logger
    implements Repository<K, V> {
  final _store = <K, V>{};

  @override
  V? find(K key) {
    log('find $key');
    return _store[key];
  }

  @override
  void save(K key, V value) {
    log('save $key');
    _store[key] = value;
  }

  List<K> sortedKeys() => _store.keys.toList()..sort();
}

class Box<T> {
  T value;
  Box(this.value);
  Box<R> map<R>(R Function(T) f) => Box(f(value));
}

extension StringX on String {
  String get reversed => split('').reversed.join();
  bool isPalindrome() => this == reversed;
}

extension<T> on List<T> {
  T? get secondOrNull => length > 1 ? this[1] : null;
}

T firstWhereOr<T>(Iterable<T> items, Predicate<T> test, T fallback) {
  for (final item in items) {
    if (test(item)) return item;
  }
  return fallback;
}

void main() {
  final repo = MemoryRepository<String, int>();
  repo
    ..save('b', 2)
    ..save('a', 1);
  print(repo.sortedKeys());
  print(repo.entries);
  final box = Box(21).map((v) => v * 2).map<String>((v) => 'v=$v');
  print(box.value);
  print('level'.isPalindrome());
  print([1, 2, 3].secondOrNull);
  print(firstWhereOr<int>([1, 3, 4], (x) => x.isEven, -1));
  Callback cb = (m) => print(m);
  cb('done');
}
