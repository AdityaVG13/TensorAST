sealed class Expr {}

class Num extends Expr {
  final int value;
  Num(this.value);
}

class Add extends Expr {
  final Expr left, right;
  Add(this.left, this.right);
}

class Mul extends Expr {
  final Expr left, right;
  Mul(this.left, this.right);
}

int eval(Expr e) => switch (e) {
      Num(value: final v) => v,
      Add(:final left, :final right) => eval(left) + eval(right),
      Mul(left: var l, right: var r) => eval(l) * eval(r),
    };

(int, String) pair() => (1, 'one');

({int x, int y}) origin() => (x: 0, y: 0);

String describe(Object? value) {
  switch (value) {
    case null:
      return 'null';
    case int n when n < 0:
      return 'negative';
    case int() || double():
      return 'number';
    case [var a, var b]:
      return 'pair $a $b';
    case {'kind': String kind}:
      return 'kind $kind';
    case (var a, var b):
      return 'record $a $b';
    default:
      return 'other';
  }
}

void main() {
  final (n, s) = pair();
  final (:x, :y) = origin();
  var [head, ...tail] = [1, 2, 3];
  print('$n $s $x $y $head $tail');
  print(eval(Add(Num(2), Mul(Num(3), Num(4)))));
  for (final v in [null, -1, 2.5, [1, 2], {'kind': 'k'}, (1, 2), 'x']) {
    print(describe(v));
  }
  if (pair() case (1, final word)) {
    print('matched $word');
  }
}
