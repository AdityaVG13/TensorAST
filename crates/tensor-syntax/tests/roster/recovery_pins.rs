//! Recovery witnesses for scanner state, repaired tokens, and word contexts.
use tensor_syntax::{Language, Parser, SPECS};

use super::{
    checkout_root, parser::try_parser_for, shipped_files::shipped_file_bytes, tsdump::dump2,
};

#[cfg(feature = "engine-compiler")]
#[path = "recovery_pins/external.rs"]
mod external;
#[path = "recovery_pins/go.rs"]
mod go;
#[path = "recovery_pins/sexps.rs"]
mod sexps;

fn recovery_parser(name: &str) -> Parser {
    let spec = SPECS
        .iter()
        .find(|spec| spec.name == name)
        .expect("roster entry");
    try_parser_for(&Language::build(spec)).expect("shipped language file loads")
}

#[test]
fn repeated_public_parses_preserve_recovery_tokens() {
    let source = std::fs::read(checkout_root().join("corpora/engine-perf-v1/cpp/perf_40k.cpp"))
        .expect("frozen recovery input");
    let manifest =
        std::fs::read_to_string(checkout_root().join("corpora/engine-perf-v1/MANIFEST.tsv"))
            .expect("frozen oracle manifest");
    let expected = manifest
        .lines()
        .skip(1)
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .find(|fields| fields[0] == "cpp" && fields[1] == "perf_40k")
        .expect("recovery witness is frozen")[9];
    let language = Language::named("cpp").expect("shipped language");
    let mut parser = try_parser_for(&language).expect("language loads");
    let mut edited = source.clone();
    edited.push(b' ');
    for cycle in 0..4 {
        let tree = parser
            .parse(&source, None)
            .expect("damaged input produces a tree");
        let actual = tensor_syntax::store::recipe::hex(&tensor_engine::sha256::sha256(
            dump2(&tree).as_bytes(),
        ));
        assert_eq!(
            actual, expected,
            "cycle {cycle}: complete tree must match the frozen oracle"
        );
        assert_eq!(tree.root_node().end_byte(), source.len());
        let end = tree.root_node().end_position();
        let mut old = tree.clone();
        old.edit(&tensor_syntax::InputEdit {
            start_byte: source.len(),
            old_end_byte: source.len(),
            new_end_byte: source.len() + 1,
            start_position: end,
            old_end_position: end,
            new_end_position: tensor_syntax::Point {
                row: end.row,
                column: end.column + 1,
            },
        });
        let incremental = parser
            .parse(&edited, Some(&old))
            .expect("edited input reparses");
        let fresh = parser
            .parse(&edited, None)
            .expect("edited input parses fresh");
        assert_eq!(
            dump2(&incremental),
            dump2(&fresh),
            "cycle {cycle}: edited and fresh parses must agree"
        );
    }
}

#[test]
fn repeated_joined_proofs_fit_a_fixed_recovery_budget() {
    let corpus = std::fs::read(checkout_root().join("corpora/engine-perf-v1/moonbit/perf_40k.mbt"))
        .expect("frozen recovery input");
    let mut source = corpus[..12_486].to_vec();
    source.insert(8_356, b')');
    let shipped = shipped_file_bytes("moonbit", None);
    let image = if shipped.starts_with(&[0x1f, 0x8b]) {
        miniz_oxide::inflate::decompress_to_vec(&shipped[10..shipped.len() - 8])
            .expect("inflate shipped moonbit.tlang.gz")
    } else {
        shipped
    };
    let language =
        tensor_engine::Language::from_bytes(&image).expect("shipped language file loads");
    let tree = tensor_engine::parse::parse_with_control(
        &language,
        &source,
        &[],
        None,
        &tensor_engine::control::Invocation::new(4_600_000),
    )
    .expect("repeated top-level joined proofs reuse one answer within the budget");
    assert_eq!(
        tensor_syntax::store::recipe::hex(&tensor_engine::sha256::sha256(
            tensor_engine::dump::dump2(&tree).as_bytes(),
        )),
        "7d16831bf6639ccc5df1618dfe135aa8c50e77e940b67218e07d5167fe4fe705",
        "budgeted tree must match the reference parser"
    );
}

#[test]
fn shipped_recovery_matches_frozen_malformed_fixtures() {
    for (name, fixture, extension) in [
        ("dart", "broken_multiline_string", "dart"),
        ("python", "missing_colon", "py"),
        ("python_v0_20_4", "missing_colon", "py"),
        ("julia", "unterminated_string", "jl"),
        ("julia", "half_call", "jl"),
        ("kotlin", "stray_token", "kt"),
    ] {
        let mut parser = recovery_parser(name);
        let stem = checkout_root().join(format!("corpora/engine-{name}-malformed-v1/{fixture}"));
        let source = std::fs::read(stem.with_extension(extension)).expect("frozen source");
        let oracle = std::fs::read_to_string(stem.with_extension("ts2")).expect("frozen oracle");
        let tree = parser
            .parse(&source, None)
            .expect("malformed syntax produces a tree");
        assert_eq!(dump2(&tree), oracle, "{name}/{fixture}");
    }
}

#[test]
fn shipped_recovery_preserves_c_declarations() {
    let mut parser = recovery_parser("c");
    for (source, extent) in [
        ("struct T { S() {} S(float x) : x(x) {} };", 13..30),
        ("struct T { S() {}\n// c\nS(float x) : x(x) {} };", 13..17),
    ] {
        let tree = parser.parse(source, None).unwrap();
        let island = tree
            .root_node()
            .named_descendant_for_byte_range(13, 17)
            .unwrap();
        assert_eq!((island.kind(), island.byte_range()), ("ERROR", extent));
    }
    // The shifted extra stays on the recovered caller while two qualifier
    // reductions share the next identifier. Neither can rename its peer's `&`.
    let tree = parser
        .parse("struct T { R() {}\n// c\nR(const A& a) {} };", None)
        .unwrap();
    let parameter = tree
        .root_node()
        .named_descendant_for_byte_range(25, 35)
        .unwrap();
    assert_eq!(
        (parameter.kind(), parameter.byte_range()),
        ("parameter_declaration", 25..35)
    );
    let source = format!(
        "struct{{F()\n\n\t//{}\n\tF()ez=c3;\n\t}}\n\n\t//{}\n\tvoid",
        "a".repeat(36),
        "b".repeat(16)
    );
    let tree = parser.parse(source, None).unwrap();
    let field = tree
        .root_node()
        .named_descendant_for_byte_range(7, 62)
        .unwrap();
    assert_eq!(
        (field.kind(), field.byte_range()),
        ("field_declaration", 7..62)
    );
    let tree = parser.parse("F(}F(x)G(T&x)", None).unwrap();
    let repaired = tree
        .root_node()
        .named_descendant_for_byte_range(7, 13)
        .unwrap();
    assert_eq!(
        (repaired.kind(), repaired.byte_range()),
        ("type_descriptor", 7..13)
    );
    for (tail, expected) in [("y.x=0;", None), ("y.x=0;y.x=0;", Some(19..36))] {
        let source = format!("(struct{{F(F(T&){{\nex.x=0;{tail}y");
        let tree = parser.parse(source, None).unwrap();
        let dot = tree.root_node().descendant_for_byte_range(19, 20).unwrap();
        let owner = dot.parent().unwrap();
        assert_eq!(
            owner
                .is_error()
                .then(|| owner.byte_range())
                .filter(|r| r.start == 19),
            expected
        );
    }
    let tree = parser.parse("x -() const {} void op", None).unwrap();
    let token = tree
        .root_node()
        .named_descendant_for_byte_range(15, 19)
        .unwrap();
    assert_eq!(
        (token.kind(), token.byte_range()),
        ("primitive_type", 15..19)
    );
}

#[test]
fn shipped_recovery_preserves_python_type_parameters() {
    let mut parser = recovery_parser("python");
    let tree = parser
        .parse("def f[T: int = int, **P = int, *Ts = int](): pass", None)
        .unwrap();
    // Independent errors follow each completed type, rather than changing its span.
    for range in [13..18, 24..29, 35..40] {
        let error = tree
            .root_node()
            .named_descendant_for_byte_range(range.start, range.end)
            .unwrap();
        assert_eq!((error.kind(), error.byte_range()), ("ERROR", range));
    }
    for (source, owner) in [
        ("print(a,*x())", "call"),
        ("print(*x())", "list_splat"),
        ("f(a,*x())", "list_splat"),
    ] {
        let start = source.find('*').unwrap();
        let tree = parser.parse(source, None).unwrap();
        let node = tree
            .root_node()
            .named_descendant_for_byte_range(start, start + 4)
            .unwrap();
        assert_eq!(node.kind(), owner, "{source}");
    }
}

#[test]
fn shipped_recovery_preserves_python_format_specifiers() {
    for name in ["python", "python_v0_20_4"] {
        let mut parser = recovery_parser(name);
        let tree = parser.parse("f\"{x: }\"", None).unwrap();
        let node = tree
            .root_node()
            .named_descendant_for_byte_range(4, 6)
            .unwrap();
        assert_eq!(
            (node.kind(), node.byte_range()),
            ("format_specifier", 4..6),
            "{name}"
        );
    }
}

#[test]
fn shipped_recovery_preserves_ecmascript_scanner_contexts() {
    for name in ["javascript", "typescript", "tsx"] {
        let mut parser = recovery_parser(name);
        let tree = parser.parse("'<!--x'; /<!--/;\n<!--y\nz;", None).unwrap();
        assert_eq!(
            tree.root_node().to_sexp(),
            concat!(
                "(program (expression_statement (string (string_fragment))) ",
                "(expression_statement (regex pattern: (regex_pattern))) (html_comment) ",
                "(expression_statement (identifier)))"
            ),
            "{name}"
        );
    }
}
