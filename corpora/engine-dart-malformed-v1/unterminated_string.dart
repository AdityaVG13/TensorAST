void main() {
  final name = 'world;
  print('hello $name');
  final other = "second ${name.length} part;
  print(other);
  /* unterminated block comment at the end
  print('never');
}
