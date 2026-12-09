// String literal forms and interpolation.
void main() {
  var name = 'Dart';
  var version = 3;
  var single = 'It\'s $name $version';
  var double = "Say \"hi\" to ${name.toLowerCase()}";
  var mixed = 'quote " inside single';
  var mixed2 = "apostrophe ' inside double";
  var escapes = 'tab\tnewline\nunicode \u{1F600} hex \x41 \u0041';
  var dollar = 'price: \$5 and $ alone';
  var expr = 'sum: ${1 + 2 * version} and ${[1, 2, 3].length}';
  var nested = 'outer ${'inner ${name}'} done';

  var multi = '''
Line one with $name
  Line two with 'quotes' and "double quotes"
Line three ${version + 1}
''';

  var multiDouble = """
<html>
  <body class="main">$name</body>
</html>
""";

  var raw = r'C:\Users\dart\$HOME';
  var rawDouble = r"regex: \d+\.\d* and 'quoted'";
  var rawMulti = r'''
raw \n stays $literal
and 'single' quotes
''';
  var rawMultiDouble = r"""
raw "double" \t block
""";

  var adjacent = 'first ' 'second '
      "third";
  var empty = '';
  var emptyDouble = "";

  print([single, double, mixed, mixed2, escapes, dollar, expr, nested]);
  print([multi, multiDouble, raw, rawDouble, rawMulti, rawMultiDouble]);
  print('$adjacent|$empty|$emptyDouble');
  print('${name}s and $name.length');
}
