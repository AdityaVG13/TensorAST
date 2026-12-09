class Stack<T> {
  final _items = <T>[];

  void push(T item) {
    _items.add(item);

  T pop() {
    if (_items.isEmpty) {
      throw StateError('empty');
    }
    return _items.removeLast();
  }
}

void main() {
  final s = Stack<int>()..push(1);
  print(s.pop());
}
