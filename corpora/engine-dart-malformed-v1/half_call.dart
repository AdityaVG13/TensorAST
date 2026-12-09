import 'dart:io';

@Deprecated(
class Legacy {}

Future<void> save(String path, String data) async {
  final file = File(path);
  await file.writeAsString(data,
}

void main() {
  save('out.txt', 'hello');
  stdout.writeln(
}
