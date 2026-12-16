//! Per-language public-facade contracts: trees, query packs, tags,
//! incremental edits, and frozen malformed recovery shapes.
use tensor_syntax::{InputEdit, Language, Parser, Point, QueryCursor, StreamingIterator, Tree};

use super::{custom_decoding::Latin1, lanes, parser_for, preorder::preorder_nodes};

fn reparse_insert(tree: &Tree, source: &str, at: usize) -> (String, Tree) {
    let point = super::point_at(source, at);
    let mut old = tree.clone();
    old.edit(&InputEdit {
        start_byte: at,
        old_end_byte: at,
        new_end_byte: at + 1,
        start_position: point,
        old_end_position: point,
        new_end_position: Point::new(point.row, point.column + 1),
    });
    let edited = format!("{}x{}", &source[..at], &source[at..]);
    let reparsed = old.reparse(&edited);
    (edited, reparsed)
}

fn assert_utf16(parser: &mut Parser, source: &str, expected: &Tree) -> Tree {
    let units: Vec<u16> = source.encode_utf16().collect();
    let wide = parser.parse_utf16_le(&units, None).expect("utf16 parse");
    assert_eq!(wide.root_node().to_sexp(), expected.root_node().to_sexp());
    assert_eq!(wide.root_node().end_byte(), units.len() * 2);
    wide
}

enum EditTarget {
    Field {
        container: &'static str,
        field: &'static str,
        expected: &'static str,
    },
    Token {
        kind: &'static str,
        before: &'static str,
        expected: &'static str,
    },
}

enum DamagedShape {
    Root(&'static str),
    ErrorChild(&'static str, &'static str),
}

struct ContractRow {
    name: &'static str,
    language: fn() -> Language,
    source: &'static str,
    root_kind: &'static str,
    exact_kinds: &'static [(&'static str, usize)],
    calls_at_least: Option<(usize, &'static [&'static str])>,
    min_kinds: &'static [(&'static str, usize)],
    packs: &'static [&'static str],
    no_highlights: bool,
    def_tags: &'static [&'static [&'static str]],
    require_ref_tag: bool,
    edit: EditTarget,
    damaged: &'static str,
    damaged_shape: DamagedShape,
}

const ROWS: &[ContractRow] = &[
    ContractRow {
        name: "dart",
        language: || Language::DART,
        source: "import 'dart:math';\n\nclass Greeter {\n  final String name;\n\n  Greeter(this.name);\n\n  String greet() {\n    return 'hello $name';\n  }\n}\n\nvoid main() {\n  final greeter = Greeter('world');\n  print(greeter.greet());\n}\n",
        root_kind: "source_file",
        exact_kinds: &[("import_or_export", 1), ("class_declaration", 1)],
        calls_at_least: None,
        min_kinds: &[("call_expression", 2), ("string_literal", 1)],
        packs: &["highlights", "locals", "tags"],
        no_highlights: false,
        def_tags: &[&["class"], &["method", "function"]],
        require_ref_tag: true,
        edit: EditTarget::Field { container: "class_declaration", field: "name", expected: "Greeterx" },
        damaged: "class Stack<T> {\n  final _items = <T>[];\n\n  void push(T item) {\n    _items.add(item);\n\n  T pop() {\n    if (_items.isEmpty) {\n      throw StateError('empty');\n    }\n    return _items.removeLast();\n  }\n}\n\nvoid main() {\n  final s = Stack<int>()..push(1);\n  print(s.pop());\n}\n",
        damaged_shape: DamagedShape::ErrorChild("source_file", "class_declaration"),
    },
    ContractRow {
        name: "elixir",
        language: || Language::ELIXIR,
        source: "defmodule Greeter do\n  def greet(name) do\n    \"hello #{name}\"\n  end\nend\n\nGreeter.greet(\"world\") |> IO.puts()\n",
        root_kind: "source",
        exact_kinds: &[],
        calls_at_least: None,
        min_kinds: &[("call", 2), ("identifier", 1), ("do_block", 1)],
        packs: &["highlights", "injections", "tags"],
        no_highlights: false,
        def_tags: &[&["module"], &["function"]],
        require_ref_tag: false,
        edit: EditTarget::Token { kind: "identifier", before: "greet", expected: "greetx" },
        damaged: "defmodule Broken.Call do\n  def pipeline(data) do\n    data\n    |> Enum.filter(\n    |> Enum.map(&(&1 + 1))\n  end\n\n  def heredoc do\n",
        damaged_shape: DamagedShape::Root("source"),
    },
    ContractRow {
        name: "haskell",
        language: || Language::HASKELL,
        source: "module Main where\n\ndouble :: Int -> Int\ndouble x = x * 2\n\nmain :: IO ()\nmain = print (double 21)\n",
        root_kind: "haskell",
        exact_kinds: &[("header", 1), ("signature", 2)],
        calls_at_least: None,
        min_kinds: &[("function", 2), ("apply", 1)],
        packs: &["highlights", "injections", "locals", "tags"],
        no_highlights: false,
        def_tags: &[&["function"]],
        require_ref_tag: true,
        edit: EditTarget::Token { kind: "variable", before: "double", expected: "doublex" },
        damaged: "module Broken where\n\nmain :: IO ()\nmain = do\n  putStrLn \"start\"\n  mapM_ print (filter even\n  putStrLn \"end\"\n",
        damaged_shape: DamagedShape::Root("haskell"),
    },
    ContractRow {
        name: "julia",
        language: || Language::JULIA,
        source: "function greet(name)\n    return \"hello $name\"\nend\n\nprintln(greet(\"world\"))\n",
        root_kind: "source_file",
        exact_kinds: &[("function_definition", 1)],
        calls_at_least: None,
        min_kinds: &[("call_expression", 2), ("string_literal", 2)],
        packs: &["highlights", "tags"],
        no_highlights: false,
        def_tags: &[&["function"]],
        require_ref_tag: false,
        edit: EditTarget::Token { kind: "identifier", before: "greet", expected: "greetx" },
        damaged: "function process(items)\n    total = 0\n    for item in items\n        if item > 0\n            total += item\n        end\n    # missing end for the for loop\n    return total\nend\n\nstruct Pair2\n    a::Int\n    b::Int\n\nprintln(process([1, -2, 3]))\n",
        damaged_shape: DamagedShape::Root("ERROR"),
    },
    ContractRow {
        name: "kotlin",
        language: || Language::KOTLIN,
        source: "package demo\n\nclass Greeter(val name: String) {\n    fun greet(): String {\n        return \"hello $name\"\n    }\n}\n\nfun main() {\n    println(Greeter(\"world\").greet())\n}\n",
        root_kind: "source_file",
        exact_kinds: &[("package_header", 1), ("class_declaration", 1), ("function_declaration", 2)],
        calls_at_least: None,
        min_kinds: &[("call_expression", 2), ("navigation_expression", 1)],
        packs: &["highlights", "tags"],
        no_highlights: false,
        def_tags: &[&["class"], &["function", "method"]],
        require_ref_tag: true,
        edit: EditTarget::Token { kind: "identifier", before: "main", expected: "mainx" },
        damaged: "package demo\n\nclass Widget(val name: String) {\n    fun render(): String {\n        if (name.isEmpty()) {\n            return \"empty\"\n        return \"<$name>\"\n    }\n\n    fun size() = name.length\n}\n",
        damaged_shape: DamagedShape::ErrorChild("source_file", "class_declaration"),
    },
    ContractRow {
        name: "moonbit",
        language: || Language::MOONBIT,
        source: "///|\npub fn greet(name : String) -> String {\n  \"hello \" + name\n}\n\nfn main {\n  let greeter = greet(\"world\")\n  println(greeter)\n}\n",
        root_kind: "structure",
        exact_kinds: &[("function_definition", 2), ("binary_expression", 1)],
        calls_at_least: None,
        min_kinds: &[("apply_expression", 2)],
        packs: &["folds", "highlights", "indents", "injections", "locals", "tags", "textobjects"],
        no_highlights: false,
        def_tags: &[&["function"]],
        require_ref_tag: true,
        edit: EditTarget::Token { kind: "lowercase_identifier", before: "main", expected: "mainx" },
        damaged: "///|\npub struct Config {\n  name : String\n  level : Int\n\n\n///|\nfn Config::describe(self : Config) -> String {\n  if self.level > 3 {\n    \"high: \\{self.name}\"\n  } else {\n    \"low\"\n}\n\n///|\nfn main_loop(cfg : Config) -> Unit {\n  for i in 0..<cfg.level {\n    match i {\n      0 => println(\"start\")\n      _ => println(cfg.describe())\n  }\n}\n",
        damaged_shape: DamagedShape::Root("structure"),
    },
    ContractRow {
        name: "perl",
        language: || Language::PERL,
        source: "use strict;\nuse warnings;\n\nsub greet {\n    my ($who) = @_;\n    return \"hello $who\";\n}\n\nprint greet(\"world\");\n",
        root_kind: "source_file",
        exact_kinds: &[("function_definition", 1)],
        calls_at_least: Some((1, &[
            "call_expression_with_bareword",
            "call_expression_with_args_with_brackets",
        ])),
        min_kinds: &[("variable_declaration", 1)],
        packs: &["highlights", "tags"],
        no_highlights: false,
        def_tags: &[&["function"]],
        require_ref_tag: false,
        edit: EditTarget::Field { container: "function_definition", field: "name", expected: "greetx" },
        damaged: "use strict;\nuse warnings;\n\nsub greet {\n    my ($who, $greeting) = @_;\n    return \"$greeting, $who!\";\n}\n\nmy $msg = greet('Ann',\nmy $other = greet('Bob', 'Hi');\n\nprint $msg, \"\\n\";\nprint $other->\n",
        damaged_shape: DamagedShape::Root("source_file"),
    },
    ContractRow {
        name: "php",
        language: || Language::PHP,
        source: "<?php\nnamespace Demo;\n\nclass Greeter {\n    public function greet(string $name): string {\n        return \"hello $name\";\n    }\n}\n\n$greeter = new Greeter();\necho $greeter->greet(\"world\");\n",
        root_kind: "program",
        exact_kinds: &[
            ("php_tag", 1),
            ("namespace_definition", 1),
            ("class_declaration", 1),
            ("method_declaration", 1),
            ("object_creation_expression", 1),
            ("member_call_expression", 1),
            ("encapsed_string", 2),
        ],
        calls_at_least: None,
        min_kinds: &[],
        packs: &["highlights", "injections", "injections-text", "tags"],
        no_highlights: false,
        def_tags: &[&["class"], &["function"]],
        require_ref_tag: true,
        edit: EditTarget::Field { container: "method_declaration", field: "name", expected: "greetx" },
        damaged: "<?php\nfunction add(int $left, int $right): int {\n    return $left + $right;\n",
        damaged_shape: DamagedShape::Root("ERROR"),
    },
    ContractRow {
        name: "scala",
        language: || Language::SCALA,
        source: "package demo\n\nclass Greeter(val name: String) {\n  def greet(): String = s\"hello $name\"\n}\n\nobject Main {\n  def main(args: Array[String]): Unit = {\n    val greeter = new Greeter(\"world\")\n    println(greeter.greet())\n  }\n}\n",
        root_kind: "compilation_unit",
        exact_kinds: &[
            ("package_clause", 1),
            ("class_definition", 1),
            ("object_definition", 1),
            ("function_definition", 2),
        ],
        calls_at_least: None,
        min_kinds: &[("call_expression", 1)],
        packs: &["highlights", "indents", "locals", "tags"],
        no_highlights: false,
        def_tags: &[&["class"], &["function"]],
        require_ref_tag: true,
        edit: EditTarget::Field { container: "class_definition", field: "name", expected: "Greeterx" },
        damaged: "class Account(owner: String) {\n  private var balance = 0\n  def deposit(n: Int): Unit = {\n    balance += n\n  def report(): String = s\"$owner: $balance\"\n}\n",
        damaged_shape: DamagedShape::ErrorChild("compilation_unit", "class_definition"),
    },
    ContractRow {
        name: "swift",
        language: || Language::SWIFT,
        source: "import Foundation\n\nclass Greeter {\n    let name: String\n\n    init(name: String) {\n        self.name = name\n    }\n\n    func greet() -> String {\n        return \"hello \\(name)\"\n    }\n}\n\nlet greeter = Greeter(name: \"world\")\nprint(greeter.greet())\n",
        root_kind: "source_file",
        exact_kinds: &[
            ("import_declaration", 1),
            ("class_declaration", 1),
            ("function_declaration", 1),
            ("property_declaration", 2),
        ],
        calls_at_least: None,
        min_kinds: &[("call_expression", 3), ("interpolated_expression", 1)],
        packs: &["folds", "highlights", "indents", "injections", "locals", "outline", "tags", "textobjects"],
        no_highlights: false,
        def_tags: &[&["class"], &["function", "method"]],
        require_ref_tag: false,
        edit: EditTarget::Field { container: "function_declaration", field: "name", expected: "greetx" },
        damaged: "class Parser {\n    var tokens: [String] = []\n\n    func parse() -> Int {\n        var count = 0\n        for token in tokens {\n            if token == \"(\" {\n                count += 1\n            } else if token == \")\" {\n                count -= 1\n        }\n        return count\n    }\n\n    func reset() {\n        tokens.removeAll()\n    }\n\nlet p = Parser()\nprint(p.parse())\n",
        damaged_shape: DamagedShape::Root("ERROR"),
    },
];

#[test]
fn language_family_public_contracts() {
    let (_, failures) = lanes::run(ROWS, |row| row.name.to_owned(), check_language_contract);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn check_language_contract(row: &ContractRow) -> lanes::Lane {
    let label = row.name;
    let language = (row.language)()
        .activate()
        .unwrap_or_else(|e| panic!("{label}: {e}"));
    let mut parser = parser_for(&language);
    let tree = parser.parse(row.source, None).expect(label);
    assert_clean_tree(row, &tree);
    assert_packs_and_tags(row, &language, &tree);
    assert_reparsed_edit(row, &tree);
    let damaged = parser.parse(row.damaged, None).expect(label);
    assert_damaged_tree(row, &damaged);
    if label == "moonbit" {
        for mode in ["lib/app.mbt", "lib/app.mbti", "lib/app.mbtx"] {
            let selected = Language::from_path(mode).expect(mode);
            assert_eq!(selected.name(), Some("moonbit"));
            assert_eq!(
                selected.parse(row.source).root_node().to_sexp(),
                tree.root_node().to_sexp()
            );
        }
    }
    lanes::Lane::default()
}

fn assert_clean_tree(row: &ContractRow, tree: &Tree) {
    let label = row.name;
    assert!(!tree.has_error(), "{label}: {}", tree.root_node().to_sexp());
    assert_eq!(tree.root_node().kind(), row.root_kind, "{label}");
    for &(kind, want) in row.exact_kinds {
        assert_eq!(tree.nodes_of_kind(kind).len(), want, "{label} {kind}");
    }
    for &(kind, floor) in row.min_kinds {
        assert!(tree.nodes_of_kind(kind).len() >= floor, "{label} {kind}");
    }
    if let Some((minimum, kinds)) = row.calls_at_least {
        let calls: usize = kinds
            .iter()
            .map(|kind| tree.nodes_of_kind(kind).len())
            .sum();
        assert!(calls >= minimum, "{label} calls");
    }
}

fn assert_packs_and_tags(row: &ContractRow, language: &Language, tree: &Tree) {
    let label = row.name;
    if row.no_highlights {
        assert!(
            language.query_pack("highlights").is_none(),
            "{label} has no highlights"
        );
    }
    for &pack in row.packs {
        let query = language
            .query_pack(pack)
            .unwrap_or_else(|| panic!("{label} {pack} pack"))
            .unwrap_or_else(|e| panic!("{label} {pack} compile: {e}"));
        if pack == "highlights" || (row.no_highlights && pack == "tags") {
            assert!(
                QueryCursor::new()
                    .matches(&query, tree.root_node(), row.source)
                    .count()
                    > 0,
                "{label} {pack} matches"
            );
        }
    }
    let tags = tree
        .tags()
        .unwrap_or_else(|e| panic!("{label} tags: {e:?}"));
    for &group in row.def_tags {
        assert!(
            tags.iter()
                .any(|t| t.is_definition && group.contains(&&*t.syntax_type)),
            "{label} def tag {group:?}"
        );
    }
    if row.require_ref_tag {
        assert!(tags.iter().any(|t| !t.is_definition), "{label} ref tag");
    }
}

fn assert_reparsed_edit(row: &ContractRow, tree: &Tree) {
    let label = row.name;
    match row.edit {
        EditTarget::Field {
            container,
            field,
            expected,
        } => {
            let target = tree.nodes_of_kind(container)[0]
                .child_by_field_name(field)
                .unwrap();
            let (edited, reparsed) = reparse_insert(tree, row.source, target.end_byte());
            let renamed = reparsed.nodes_of_kind(container)[0]
                .child_by_field_name(field)
                .unwrap();
            assert_eq!(
                renamed.utf8_text(edited.as_bytes()).unwrap(),
                expected,
                "{label}"
            );
        }
        EditTarget::Token {
            kind,
            before,
            expected,
        } => {
            let target = tree
                .nodes_of_kind(kind)
                .into_iter()
                .find(|n| n.utf8_text(row.source.as_bytes()) == Ok(before))
                .unwrap();
            let (edited, reparsed) = reparse_insert(tree, row.source, target.end_byte());
            assert!(
                reparsed
                    .nodes_of_kind(kind)
                    .iter()
                    .any(|n| n.utf8_text(edited.as_bytes()) == Ok(expected)),
                "{label}"
            );
        }
    }
}

fn assert_damaged_tree(row: &ContractRow, damaged: &Tree) {
    let label = row.name;
    assert!(damaged.has_error(), "{label}");
    assert_eq!(damaged.root_node().end_byte(), row.damaged.len(), "{label}");
    match row.damaged_shape {
        DamagedShape::Root(kind) => {
            assert_eq!(damaged.root_node().kind(), kind, "{label}");
            if label == "moonbit" {
                assert!(!damaged.nodes_of_kind("ERROR").is_empty());
            }
        }
        DamagedShape::ErrorChild(root_kind, child_kind) => {
            assert_eq!(damaged.root_node().kind(), root_kind, "{label}");
            assert!(damaged.nodes_of_kind(child_kind)[0].has_error(), "{label}");
        }
    }
}

#[test]
fn bash_heredoc_decoding_and_missing_fi_contract() {
    let bash_src = "greet() {\n  local name=\"$1\"\n  echo \"hello $name\"\n  cat <<EOF\nline $name\nEOF\n}\ngreet world\n";
    let bash = Language::BASH.activate().unwrap();
    let mut parser = parser_for(&bash);
    let tree = parser.parse(bash_src, None).unwrap();
    assert!(!tree.has_error());
    assert_eq!(tree.root_node().kind(), "program");
    for (kind, count) in [
        ("function_definition", 1),
        ("heredoc_body", 1),
        ("command_substitution", 0),
        ("local", 1),
    ] {
        assert_eq!(tree.nodes_of_kind(kind).len(), count);
    }
    let highlights = bash.query_pack("highlights").unwrap().unwrap();
    assert!(
        QueryCursor::new()
            .matches(&highlights, tree.root_node(), bash_src)
            .count()
            > 0
    );
    let tags = tree.tags().unwrap();
    assert!(tags
        .iter()
        .any(|t| t.is_definition && &*t.syntax_type == "function"));
    assert!(tags
        .iter()
        .any(|t| !t.is_definition && &*t.syntax_type == "call"));
    let body = tree.nodes_of_kind("heredoc_body")[0];
    assert_eq!(body.byte_range(), 61..72);
    assert_eq!(body.utf8_text(bash_src.as_bytes()).unwrap(), "line $name\n");
    let (edited, reparsed) = reparse_insert(&tree, bash_src, body.start_byte());
    assert_eq!(
        reparsed.nodes_of_kind("heredoc_body")[0]
            .utf8_text(edited.as_bytes())
            .unwrap(),
        "xline $name\n"
    );
    let bash_damaged = "if [[ -d \"$root\" ]]; then\n    echo \"ready\"\n";
    let damaged = parser.parse(bash_damaged, None).unwrap();
    assert!(damaged.has_error());
    assert!(preorder_nodes(damaged.root_node()).any(|node| node.kind() == "if_statement"));
    assert!(
        preorder_nodes(damaged.root_node()).any(|node| node.kind() == "fi"
            && node.is_missing()
            && node.start_byte() == bash_damaged.len())
    );
    let latin: &[u8] = b"# caf\xe9\n";
    let mut read = |offset: usize, _: Point| &latin[offset.min(latin.len())..];
    let decoded = parser
        .parse_custom_encoding::<Latin1, _, _>(&mut read, None, None)
        .unwrap();
    assert_eq!(decoded.source(), "# café\n");
    assert_eq!(decoded.nodes_of_kind("comment")[0].byte_range(), 0..6);
    assert_eq!(
        Language::from_path("deploy.sh").map(|l| l.selection_name().to_owned()),
        Some("bash".to_owned())
    );
    let wide = assert_utf16(&mut parser, bash_src, &tree);
    assert_eq!(wide.nodes_of_kind("heredoc_body")[0].byte_range(), 122..144);
}

#[test]
fn ruby_class_keyword_and_leading_error_contract() {
    let ruby_src = "class Config\n  def initialize(name)\n    @name = name\n  end\n\n  def ready?\n    @name == \"ok\"\n  end\nend\n\nconfig = Config.new(\"ok\")\nputs config.ready?\n";
    let ruby = Language::RUBY.activate().unwrap();
    let mut parser = parser_for(&ruby);
    let tree = parser.parse(ruby_src, None).unwrap();
    assert!(!tree.has_error());
    assert_eq!(tree.root_node().kind(), "program");
    assert_eq!(
        tree.nodes_of_kind("class")
            .iter()
            .filter(|n| n.is_named())
            .count(),
        1
    );
    assert_eq!(tree.nodes_of_kind("method").len(), 2);
    assert!(tree.nodes_of_kind("call").len() >= 2);
    for pack in ["highlights", "locals", "tags"] {
        let query = ruby.query_pack(pack).unwrap().unwrap();
        assert!(
            QueryCursor::new()
                .matches(&query, tree.root_node(), ruby_src)
                .count()
                > 0
        );
    }
    let tags = tree.tags().unwrap();
    assert!(tags
        .iter()
        .any(|t| t.is_definition && &*t.syntax_type == "class"));
    assert!(tags
        .iter()
        .any(|t| t.is_definition && &*t.syntax_type == "method"));
    assert!(tags.iter().any(|t| !t.is_definition));
    let string = tree.nodes_of_kind("string")[0];
    let (edited, reparsed) = reparse_insert(&tree, ruby_src, string.end_byte() - 1);
    assert_eq!(
        reparsed.nodes_of_kind("string")[0]
            .utf8_text(edited.as_bytes())
            .unwrap(),
        "\"okx\""
    );
    let ruby_damaged = "class Config\n  def ready?\n    true\n  end\n";
    let damaged = parser.parse(ruby_damaged, None).unwrap();
    assert!(damaged.has_error());
    assert!(preorder_nodes(damaged.root_node())
        .any(|node| node.kind() == "ERROR" && node.start_byte() == 0));
    assert_eq!(
        Language::from_path("Gemfile.rb").map(|l| l.selection_name().to_owned()),
        Some("ruby".to_owned())
    );
    assert_utf16(&mut parser, ruby_src, &tree);
}

#[test]
fn ocaml_three_modes_share_one_pack_set_contract() {
    let ocaml_src =
        "let greet name = \"hello \" ^ name\nlet () = print_endline (greet \"world\")\n";
    let ocaml = Language::OCAML.activate().unwrap();
    let mut parser = parser_for(&ocaml);
    let tree = parser.parse(ocaml_src, None).unwrap();
    assert!(!tree.has_error());
    assert_eq!(tree.root_node().kind(), "compilation_unit");
    assert!(tree.nodes_of_kind("let_binding").len() >= 2);
    assert!(!tree.nodes_of_kind("application_expression").is_empty());
    assert!(!tree.nodes_of_kind("infix_expression").is_empty());
    assert!(tree
        .tags()
        .unwrap()
        .iter()
        .any(|t| t.is_definition && &*t.syntax_type == "function"));
    let greet = tree
        .nodes_of_kind("value_name")
        .into_iter()
        .find(|n| n.utf8_text(ocaml_src.as_bytes()) == Ok("greet"))
        .unwrap();
    let (edited, reparsed) = reparse_insert(&tree, ocaml_src, greet.end_byte());
    assert!(reparsed
        .nodes_of_kind("value_name")
        .iter()
        .any(|n| n.utf8_text(edited.as_bytes()) == Ok("greetx")));

    for (spec, src, root, kind) in [
        (
            &Language::OCAML_INTERFACE,
            "val greet : string -> string\n",
            "compilation_unit",
            "value_specification",
        ),
        (
            &Language::OCAML_TYPE,
            "'a list as 'self\n",
            "type",
            "aliased_type",
        ),
    ] {
        let mode = spec.activate().unwrap();
        parser.set_language(&mode).unwrap();
        let mode_tree = parser.parse(src, None).unwrap();
        assert!(!mode_tree.has_error());
        assert_eq!(mode_tree.root_node().kind(), root);
        assert_eq!(mode_tree.nodes_of_kind(kind).len(), 1);
    }

    parser.set_language(&ocaml).unwrap();
    let ocaml_damaged = "module Counter = struct\n  let count = ref 0\n\n  let incr () =\n    count := !count + 1\n\n  let get () = !count\n\nlet () =\n  for i = 1 to 3 do\n    Counter.incr ()\n  ;\n  Printf.printf \"%d\\n\" (Counter.get ())\n";
    let damaged = parser.parse(ocaml_damaged, None).unwrap();
    assert!(damaged.has_error());
    assert_eq!(damaged.root_node().kind(), "ERROR");
    assert_eq!(damaged.root_node().end_byte(), ocaml_damaged.len());
    assert_eq!(
        Language::from_path("lib/a.ml").map(|l| l.selection_name().to_owned()),
        Some("ocaml".to_owned())
    );
    assert_eq!(
        Language::from_path("lib/a.mli").map(|l| l.selection_name().to_owned()),
        Some("ocaml_interface".to_owned())
    );
    assert_utf16(&mut parser, ocaml_src, &tree);
}
