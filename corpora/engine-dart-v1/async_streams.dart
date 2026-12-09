import 'dart:async';

Future<int> fetchValue(int id) async {
  await Future.delayed(const Duration(milliseconds: 10));
  if (id < 0) {
    throw StateError('negative id: $id');
  }
  return id * 10;
}

Stream<int> countTo(int n) async* {
  for (var i = 1; i <= n; i++) {
    yield i;
  }
}

Iterable<int> evens(int limit) sync* {
  var i = 0;
  while (i < limit) {
    yield i;
    i += 2;
  }
  yield* [100, 200];
}

Future<void> processAll(List<int> ids) async {
  final results = await Future.wait(ids.map(fetchValue));
  print('results: $results');

  try {
    await fetchValue(-1);
  } on StateError catch (e, stack) {
    print('caught ${e.message}');
    print(stack.toString().split('\n').first);
  } catch (e) {
    rethrow;
  } finally {
    print('done');
  }
}

Future<void> main() async {
  await processAll([1, 2, 3]);

  await for (final value in countTo(3)) {
    print('stream value $value');
  }

  final controller = StreamController<String>.broadcast();
  final sub = controller.stream
      .where((s) => s.isNotEmpty)
      .map((s) => s.toUpperCase())
      .listen(print, onDone: () => print('closed'));
  controller
    ..add('a')
    ..add('')
    ..add('b');
  await controller.close();
  await sub.cancel();

  final completer = Completer<int>();
  Timer(const Duration(milliseconds: 5), () => completer.complete(42));
  print(await completer.future);
  print(evens(7).toList());
}
