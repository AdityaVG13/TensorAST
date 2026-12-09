import 'package:test/test.dart';

import '../lib/calculator.dart';

void main() {
  late Calculator calc;

  setUp(() {
    calc = Calculator();
  });

  tearDown(() => calc.reset());

  group('Calculator', () {
    test('adds two numbers', () {
      expect(calc.add(2, 3), equals(5));
    });

    test('subtracts', () {
      expect(calc.subtract(5, 3), 2);
    });

    test('divides by zero throws', () {
      expect(() => calc.divide(1, 0), throwsA(isA<ArgumentError>()));
    });

    test('memory accumulates', () {
      calc
        ..memoryAdd(3)
        ..memoryAdd(4);
      expect(calc.memory, 7, reason: 'memory should be 3 + 4');
    });

    group('parsing', () {
      const cases = {
        '1+1': 2,
        '2*3': 6,
        '10/4': 2.5,
        r'1 \ 2': null,
      };

      cases.forEach((input, expected) {
        test('parses "$input"', () {
          if (expected == null) {
            expect(() => calc.evaluate(input), throwsFormatException);
          } else {
            expect(calc.evaluate(input), closeTo(expected, 1e-9));
          }
        });
      });
    });
  }, tags: ['unit']);

  test('async result', () async {
    final value = await calc.slowAdd(1, 2);
    expect(value, 3);
  }, timeout: const Timeout(Duration(seconds: 2)));

  test('skipped', () {}, skip: 'not implemented yet');
}
