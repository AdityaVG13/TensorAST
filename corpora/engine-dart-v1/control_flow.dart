int fib(int n) {
  if (n < 2) return n;
  var a = 0, b = 1;
  for (var i = 2; i <= n; i++) {
    final t = a + b;
    a = b;
    b = t;
  }
  return b;
}

String classify(int score) {
  if (score >= 90) {
    return 'A';
  } else if (score >= 80) {
    return 'B';
  } else if (score >= 70) {
    return 'C';
  } else {
    return 'F';
  }
}

void loops() {
  var i = 0;
  while (true) {
    if (++i > 5) break;
    if (i.isEven) continue;
    print('odd $i');
  }

  do {
    i--;
  } while (i > 0);

  outer:
  for (var x = 0; x < 3; x++) {
    for (var y = 0; y < 3; y++) {
      if (y == x) continue outer;
      if (x + y > 3) break outer;
      print('$x,$y');
    }
  }

  switch (i) {
    case 0:
    case 1:
      print('small');
      break;
    case 2:
      print('two');
    default:
      print('other');
  }
}

int safeDivide(int a, int b) {
  try {
    return a ~/ b;
  } on IntegerDivisionByZeroException {
    return 0;
  } on UnsupportedError catch (e) {
    print(e);
    return -1;
  }
}

void main() {
  print(List.generate(10, fib));
  print([95, 85, 75, 10].map(classify).join());
  loops();
  print(safeDivide(10, 3));
  print(safeDivide(1, 0));
  var x = 5;
  x <<= 2;
  x |= 1;
  x = x > 10 ? x - 10 : x;
  late final String lazy;
  lazy = 'set';
  print('$x $lazy ${x is int} ${x as num} ${!(x is! int)}');
}
