// Entry point for a small command-line tool.
import 'dart:io';
import 'dart:convert' show jsonDecode, jsonEncode;
import 'package:args/args.dart' as args;

const String appName = 'greeter';
final int defaultCount = 3;

/// Prints a greeting [count] times.
void greet(String name, {int count = 1, bool shout = false}) {
  for (var i = 0; i < count; i++) {
    final message = 'Hello, $name! (#${i + 1})';
    print(shout ? message.toUpperCase() : message);
  }
}

int parseCount(String? raw) {
  if (raw == null) return defaultCount;
  final value = int.tryParse(raw);
  if (value == null || value < 0) {
    stderr.writeln('invalid count: "$raw"');
    exit(64);
  }
  return value;
}

Future<void> main(List<String> argv) async {
  final parser = args.ArgParser()
    ..addOption('count', abbr: 'c')
    ..addFlag('shout', negatable: false);
  final results = parser.parse(argv);
  final names = results.rest.isEmpty ? ['world'] : results.rest;
  for (final name in names) {
    greet(name, count: parseCount(results['count'] as String?), shout: results['shout'] == true);
  }
  final summary = jsonEncode({'app': appName, 'names': names});
  stdout.writeln(summary);
  final decoded = jsonDecode(summary) as Map<String, dynamic>;
  assert(decoded['app'] == appName, 'round trip failed');
  await stdout.flush();
}
