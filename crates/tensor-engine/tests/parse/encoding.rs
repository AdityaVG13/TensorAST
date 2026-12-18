//! The public DSL literal and the decoder's invalid atom are distinct
//! (verified against independent runtime 0.27.1 observations).

use crate::parse::compile_grammar_json;
use crate::parse::recovery_selection::terminated_mark;
use tensor_engine::control::Invocation;
use tensor_engine::dump::dump2;
use tensor_engine::parse::{Decode, Parser, parse};
use tensor_engine::tree::Range;

/// Answers `(SCALAR, WIDTH)` for the 0xfe byte and Latin-1 otherwise.
struct Protocol<const SCALAR: i64, const WIDTH: u32>;

impl<const SCALAR: i64, const WIDTH: u32> Decode for Protocol<SCALAR, WIDTH> {
    #[allow(clippy::cast_possible_truncation)]
    fn decode(bytes: &[u8]) -> (i32, u32) {
        bytes.first().map_or((-1, 0), |&byte| {
            if byte == 0xfe {
                (SCALAR as i32, WIDTH)
            } else {
                (i32::from(byte), 1)
            }
        })
    }
}

/// One byte before 0xfe and three after it, so declared widths up to three fit.
const PROTOCOL_SOURCE: &[u8] = b"a\xfeaaa";

fn decode_with<'l, D: Decode>(
    parser: &Parser<'l>,
    source: &[u8],
) -> Result<tensor_engine::tree::Tree<'l>, tensor_engine::control::Refusal> {
    let invocation = Invocation::unlimited();
    parser.parse_with_decoder_and_control::<D, _>(
        |offset, _| &source[offset as usize..],
        None,
        &invocation,
    )
}

fn publishes<D: Decode>(parser: &Parser<'_>, label: &str) {
    let source = PROTOCOL_SOURCE;
    let tree = decode_with::<D>(parser, source)
        .unwrap_or_else(|_| panic!("{label}: a decodable answer must publish a tree"));
    assert_eq!(
        tree.root().end_byte(),
        u32::try_from(source.len()).unwrap(),
        "{label}: published coordinates stay inside the input"
    );
    assert!(
        tree.root().has_error(),
        "{label}: unexpected scalar is ERROR"
    );
}

fn refuses<D: Decode>(parser: &Parser<'_>, label: &str) {
    assert!(
        decode_with::<D>(parser, PROTOCOL_SOURCE).is_err(),
        "{label}: a protocol-violating answer must refuse instead of publishing"
    );
}

fn assert_codec_tree(parser: &Parser<'_>, source: &[u8], expected_error: bool, label: &str) {
    let tree = decode_with::<Codec>(parser, source).expect("codec input publishes a complete tree");
    assert_eq!(tree.root().has_error(), expected_error, "{label}");
    assert_eq!(tree.root().start_byte(), 0, "{label}");
    assert_eq!(
        tree.root().end_byte(),
        u32::try_from(source.len()).unwrap(),
        "{label}"
    );
}

struct Codec;
impl Decode for Codec {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        bytes.first().map_or((-1, 0), |&byte| {
            (
                match byte {
                    0xfe => -1,
                    0xfd => 0xfffd,
                    _ => i32::from(byte),
                },
                1,
            )
        })
    }
}

#[test]
fn custom_invalid_scalar_cannot_match_a_literal_replacement_character() {
    let language = compile_grammar_json(
        r#"{"name":"scalar_literal","rules":{"source_file":{"type":"STRING","value":"�"}}}"#,
        None,
    )
    .unwrap();
    let parser = Parser::new(&language);
    for (byte, expected_error) in [(0xfd, false), (0xfe, true)] {
        assert_codec_tree(
            &parser,
            &[byte],
            expected_error,
            &format!("decoder input {byte:#x} must retain its lexical identity"),
        );
    }
}

/// Runtime 0.27.1 answers verified against external reference observations.
///
/// A negative scalar is the decoder's "need more input" signal and stays an
/// INVALID lexical atom. A positive scalar the runtime cannot represent, a
/// positive scalar with zero width, and a width the host never supplies are
/// decoder protocol violations: the runtime crashes or publishes coordinates
/// past the input, so this engine refuses explicitly instead.
#[test]
fn malformed_decoder_answers_are_explicit_and_bounded() {
    let language = compile_grammar_json(
        r#"{"name":"protocol","rules":{"source_file":{"type":"STRING","value":"a"}}}"#,
        None,
    )
    .unwrap();
    let parser = Parser::new(&language);
    publishes::<Protocol<-1, 0>>(&parser, "negative zero width");
    publishes::<Protocol<-1, 1>>(&parser, "negative one width");
    publishes::<Protocol<-1, 3>>(&parser, "negative three width");
    publishes::<Protocol<0x0, 1>>(&parser, "nul scalar");
    publishes::<Protocol<0xFFFD, 3>>(&parser, "replacement scalar three");
    refuses::<Protocol<0x41, 0>>(&parser, "positive zero width");
    refuses::<Protocol<0x41, 1000>>(&parser, "width past the input");
    refuses::<Protocol<0x11_0000, 1>>(&parser, "scalar past Unicode");
    refuses::<Protocol<0xD800, 2>>(&parser, "surrogate scalar");
}

#[test]
fn custom_invalid_atoms_obey_class_algebra_in_compiled_and_loaded_tables() {
    let (compiled, loaded) = crate::parse::compile_pair(include_str!("scalar-classes.json"), None);
    for language in [&compiled, &loaded] {
        let parser = Parser::new(language);
        for (prefix, invalid_error, replacement_error) in [
            (b'p', true, false),
            (b'n', false, true),
            (b'a', false, false),
            (b's', false, false),
            (b'i', false, true),
        ] {
            for (byte, expected) in [(0xfe, invalid_error), (0xfd, replacement_error)] {
                assert_codec_tree(
                    &parser,
                    &[prefix, b':', byte],
                    expected,
                    &format!("{prefix:#x}:{byte:#x}"),
                );
            }
        }
    }
}

/// Answers `(SCALAR, WIDTH)` for every Latin-1 byte: one original byte each.
struct Latin1;
impl Decode for Latin1 {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        bytes.first().map_or((-1, 0), |&byte| (i32::from(byte), 1))
    }
}

fn assert_string_child_span(
    tree: &tensor_engine::tree::Tree<'_>,
    start: u32,
    end: u32,
    label: &str,
) {
    let mut cursor = tree.walk();
    assert!(cursor.goto_first_child());
    assert!(cursor.goto_first_child());
    assert!(cursor.goto_next_sibling());
    let string = cursor.node();
    assert_eq!(string.kind(), "string", "{label}");
    assert_eq!(string.start_byte(), start, "{label}");
    assert_eq!(string.end_byte(), end, "{label}");
}

/// Included windows are caller original-encoding byte offsets, never offsets
/// into the decoded UTF-8 view. A window that splits one scalar is an invalid
/// window, not a silently shifted one.
#[test]
#[allow(clippy::too_many_lines)]
fn included_windows_project_original_encoding_bytes_across_decoders() {
    use tensor_engine::control::RefusalKind;
    use tensor_engine::parse::{Endian, parse_utf16_with_control};

    let language = crate::parse::cached_language(crate::parse::Grammar::Json);
    let text = "zz[\r\n  \"μ🙂\", 7\r\n]zz";
    let units: Vec<u16> = text.encode_utf16().collect();
    let at = |ch: char| u32::try_from(text[..text.find(ch).unwrap()].encode_utf16().count()).unwrap();
    let (open, close) = (at('[') * 2, (at(']') + 1) * 2);
    let window = Range {
        start_byte: open,
        end_byte: close,
        start_point: (0, open),
        end_point: (0, close),
    };
    for endian in [Endian::Little, Endian::Big] {
        let units: Vec<u16> = units
            .iter()
            .map(|&u| match endian {
                Endian::Little => u.to_le(),
                Endian::Big => u.to_be(),
            })
            .collect();
        let tree = parse_utf16_with_control(
            language,
            &units,
            endian,
            &[window],
            None,
            &Invocation::unlimited(),
        )
        .expect("a scalar-aligned original-byte window must parse");
        assert!(!tree.root().has_error(), "{endian:?}");
        assert_eq!(tree.root().start_byte(), open, "{endian:?}");
        assert_eq!(tree.root().end_byte(), close, "{endian:?}");
        assert_eq!(
            tree.root().to_sexp(),
            "(document (array (string (string_content)) (number)))",
            "{endian:?}"
        );
        // The string node keeps original UTF-16 bytes: `"μ🙂"` is 10 bytes here.
        assert_string_child_span(&tree, open + 10, open + 20, &format!("{endian:?}"));
        // A window that begins inside the surrogate pair cannot be projected.
        let pair = at('🙂') * 2;
        for split in [pair + 1, pair + 2, pair + 3] {
            let refusal = parse_utf16_with_control(
                language,
                &units,
                endian,
                &[Range {
                    start_byte: split,
                    end_byte: close,
                    start_point: (0, split),
                    end_point: (0, close),
                }],
                None,
                &Invocation::unlimited(),
            )
            .expect_err("a window inside one scalar must refuse");
            assert_eq!(refusal.kind, RefusalKind::Range, "{endian:?} {split}");
        }
        // Windows are ordered and non-overlapping: the parse entry refuses an
        // unordered or overlapping set at the offending window's start byte.
        let earlier = Range {
            start_byte: 0,
            end_byte: open,
            start_point: (0, 0),
            end_point: (0, open),
        };
        let overlap = Range {
            start_byte: close - 2,
            end_byte: close,
            start_point: (0, close - 2),
            end_point: (0, close),
        };
        for (ranges, byte) in [
            (vec![window, earlier], 0),
            (vec![window, overlap], close - 2),
        ] {
            let refusal = parse_utf16_with_control(
                language,
                &units,
                endian,
                &ranges,
                None,
                &Invocation::unlimited(),
            )
            .expect_err("unordered or overlapping windows must refuse");
            assert_eq!(refusal.kind, RefusalKind::Range, "{endian:?} {byte}");
            assert_eq!(refusal.byte, byte, "{endian:?}");
        }
    }
    // The same contract for a caller decoder whose original widths differ from
    // the decoded UTF-8 widths: `0xe9` is one original byte and two UTF-8 bytes.
    let latin = b"zz[\"\xe9\", 7]zz";
    let (from, to) = (
        u32::try_from(latin.iter().position(|&b| b == b'[').unwrap()).unwrap(),
        u32::try_from(latin.iter().position(|&b| b == b']').unwrap()).unwrap() + 1,
    );
    let invocation = Invocation::unlimited();
    let mut parser = Parser::new(language);
    parser
        .set_included_ranges(&[Range {
            start_byte: from,
            end_byte: to,
            start_point: (0, from),
            end_point: (0, to),
        }])
        .unwrap();
    let tree = parser
        .parse_with_decoder_and_control::<Latin1, _>(
            |offset, _| &latin[offset as usize..],
            None,
            &invocation,
        )
        .expect("a decoded-source window is projected to original bytes");
    assert_eq!(tree.root().start_byte(), from);
    assert_eq!(tree.root().end_byte(), to);
    assert_eq!(
        tree.root().to_sexp(),
        "(document (array (string (string_content)) (number)))"
    );
    // Original byte columns are the caller's, not the decoded text's: `é` is
    // one original byte at `from + 2` and two decoded bytes.
    assert_string_child_span(&tree, from + 1, from + 4, "latin1");
}

/// Ill-formed UTF-8 is input, not a refusal: the reference lexes bytes, so one
/// invalid byte is one atom that only a negated class accepts. Oracle
/// (`ta-oracle-new rust --dump2`, frozen in the doc comments below):
/// `// \xff\xfe` stays one `line_comment`; a bare `\xff` is a one-byte ERROR
/// leaf; `"\xc3\x28"` stays one `string_content`. Mutants: refuse the decode;
/// stop the atom stream at 0xff; widen the invalid atom past one byte.
#[test]
fn ill_formed_utf8_is_input_on_every_entry_point() {
    use tensor_engine::{dump::dump2, parse::parse};
    let language = crate::parse::cached_language(crate::parse::Grammar::Rust);
    let cases: [(&[u8], &str); 3] = [
        (
            b"// \xff\xfe\nfn main() {}\n",
            concat!(
                "TSDUMP/2\n",
                "0\tsource_file\t0\t19\t0\t0\t2\t0\t-\tn\t-\t-\t-\t-\t2\n",
                "0.0\tline_comment\t0\t5\t0\t0\t0\t5\t-\tn\t+\t-\t-\t-\t1\n",
                "0.0.0\t//\t0\t2\t0\t0\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
                "0.1\tfunction_item\t6\t18\t1\t0\t1\t12\t-\tn\t-\t-\t-\t-\t4\n",
                "0.1.0\tfn\t6\t8\t1\t0\t1\t2\t-\ta\t-\t-\t-\t-\t0\n",
                "0.1.1\tidentifier\t9\t13\t1\t3\t1\t7\tname\tn\t-\t-\t-\t-\t0\n",
                "0.1.2\tparameters\t13\t15\t1\t7\t1\t9\tparameters\tn\t-\t-\t-\t-\t2\n",
                "0.1.2.0\t(\t13\t14\t1\t7\t1\t8\t-\ta\t-\t-\t-\t-\t0\n",
                "0.1.2.1\t)\t14\t15\t1\t8\t1\t9\t-\ta\t-\t-\t-\t-\t0\n",
                "0.1.3\tblock\t16\t18\t1\t10\t1\t12\tbody\tn\t-\t-\t-\t-\t2\n",
                "0.1.3.0\t{\t16\t17\t1\t10\t1\t11\t-\ta\t-\t-\t-\t-\t0\n",
                "0.1.3.1\t}\t17\t18\t1\t11\t1\t12\t-\ta\t-\t-\t-\t-\t0\n",
            ),
        ),
        (
            b"\xffab\n",
            concat!(
                "TSDUMP/2\n",
                "0\tsource_file\t0\t4\t0\t0\t1\t0\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\tERROR\t0\t3\t0\t0\t0\t3\t-\tn\t+\t-\t+\t+\t2\n",
                "0.0.0\tERROR\t0\t1\t0\t0\t0\t1\t-\tn\t-\t-\t+\t-\t0\n",
                "0.0.1\tidentifier\t1\t3\t0\t1\t0\t3\t-\tn\t-\t-\t-\t-\t0\n",
            ),
        ),
        (
            b"let x = \"\xc3\x28\";\n",
            concat!(
                "TSDUMP/2\n",
                "0\tsource_file\t0\t14\t0\t0\t1\t0\t-\tn\t-\t-\t-\t-\t1\n",
                "0.0\tlet_declaration\t0\t13\t0\t0\t0\t13\t-\tn\t-\t-\t-\t-\t5\n",
                "0.0.0\tlet\t0\t3\t0\t0\t0\t3\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\tidentifier\t4\t5\t0\t4\t0\t5\tpattern\tn\t-\t-\t-\t-\t0\n",
                "0.0.2\t=\t6\t7\t0\t6\t0\t7\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.3\tstring_literal\t8\t12\t0\t8\t0\t12\tvalue\tn\t-\t-\t-\t-\t3\n",
                "0.0.3.0\t\"\t8\t9\t0\t8\t0\t9\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.3.1\tstring_content\t9\t11\t0\t9\t0\t11\t-\tn\t-\t-\t-\t-\t0\n",
                "0.0.3.2\t\"\t11\t12\t0\t11\t0\t12\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.4\t;\t12\t13\t0\t12\t0\t13\t-\ta\t-\t-\t-\t-\t0\n",
            ),
        ),
    ];
    let invocation = Invocation::unlimited();
    for (source, expected) in cases {
        assert_eq!(dump2(&parse(language, source)), expected, "uncontrolled");
        let controlled =
            tensor_engine::parse::parse_with_control(language, source, &[], None, &invocation)
                .expect("control path publishes ill-formed bytes");
        assert_eq!(dump2(&controlled), expected, "controlled");
        let reader = |offset: u32, _: tensor_engine::tree::Point| {
            let at = offset as usize;
            &source[at..(at + 2).min(source.len())]
        };
        let chunked = tensor_engine::parse::parse_with_reader_and_control(
            language,
            reader,
            &[],
            None,
            &invocation,
        )
        .expect("reader path publishes ill-formed bytes");
        assert_eq!(dump2(&chunked), expected, "reader");
    }
}

#[test]
fn ill_formed_utf8_parses_as_error_leaves_and_valid_damage_still_recovers() {
    // Bytes are lexed as themselves: one ill-formed byte is one atom that only
    // a negated class accepts, and an unmatchable run is one ERROR leaf over
    // exactly those bytes. Oracle (`ta-oracle json --dump2`, 0.27.1 build)
    // prints the dumps pinned below. Mutants: refuse the decode; report
    // canonical instead of original coordinates; widen the leaf past its run.
    use tensor_engine::control::{Invocation, RefusalKind};
    use tensor_engine::parse::{Parser, parse_with_control};
    let language = crate::parse::cached_language(crate::parse::Grammar::Json);
    let parser = Parser::new(language);
    let old = parser.parse(b"[1,true]", None).unwrap();
    let frozen = dump2(&old);
    for (source, expected) in [
        (
            b"[\xff".as_slice(),
            concat!(
                "TSDUMP/2\n",
                "0\tdocument\t0\t2\t0\t0\t0\t2\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\tERROR\t0\t2\t0\t0\t0\t2\t-\tn\t+\t-\t+\t+\t2\n",
                "0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\tERROR\t1\t2\t0\t1\t0\t2\t-\tn\t-\t-\t+\t-\t0\n",
            ),
        ),
        (
            b"[\xc0\x80]",
            concat!(
                "TSDUMP/2\n",
                "0\tdocument\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\tarray\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t+\t3\n",
                "0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\tERROR\t1\t3\t0\t1\t0\t3\t-\tn\t+\t-\t+\t+\t1\n",
                "0.0.1.0\tERROR\t1\t3\t0\t1\t0\t3\t-\tn\t-\t-\t+\t-\t0\n",
                "0.0.2\t]\t3\t4\t0\t3\t0\t4\t-\ta\t-\t-\t-\t-\t0\n",
            ),
        ),
        (
            b"[\xed\xa0\x80]",
            concat!(
                "TSDUMP/2\n",
                "0\tdocument\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\tarray\t0\t5\t0\t0\t0\t5\t-\tn\t-\t-\t-\t+\t3\n",
                "0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\tERROR\t1\t4\t0\t1\t0\t4\t-\tn\t+\t-\t+\t+\t1\n",
                "0.0.1.0\tERROR\t1\t4\t0\t1\t0\t4\t-\tn\t-\t-\t+\t-\t0\n",
                "0.0.2\t]\t4\t5\t0\t4\t0\t5\t-\ta\t-\t-\t-\t-\t0\n",
            ),
        ),
        (
            b"[\xf0\x9f\x99",
            concat!(
                "TSDUMP/2\n",
                "0\tdocument\t0\t4\t0\t0\t0\t4\t-\tn\t-\t-\t-\t+\t1\n",
                "0.0\tERROR\t0\t4\t0\t0\t0\t4\t-\tn\t+\t-\t+\t+\t2\n",
                "0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
                "0.0.1\tERROR\t1\t4\t0\t1\t0\t4\t-\tn\t-\t-\t+\t-\t0\n",
            ),
        ),
    ] {
        let invocation = Invocation::unlimited();
        let tree = parse_with_control(language, source, &[], Some(&old), &invocation)
            .expect("ill-formed bytes are input, not a refusal");
        assert_eq!(dump2(&tree), expected, "{source:?}");
    }
    for source in [
        vec![0xd800],
        vec![0xdc00],
        vec![u16::from(b'['), 0xd800, u16::from(b']')],
    ] {
        for big_endian in [false, true] {
            let units: Vec<_> = source
                .iter()
                .map(|&u| if big_endian { u.to_be() } else { u.to_le() })
                .collect();
            let result = if big_endian {
                parser.parse_utf16_be(&units, Some(&old))
            } else {
                parser.parse_utf16_le(&units, Some(&old))
            };
            assert_eq!(
                result.expect_err("surrogate refusal is private").kind,
                RefusalKind::Encoding
            );
        }
    }
    let damaged = "[\"μ🙂\",]";
    let canonical = parse(language, damaged.as_bytes());
    assert!(canonical.root().has_error());
    let recovered = parser.parse(damaged.as_bytes(), Some(&old)).unwrap();
    assert_eq!(dump2(&recovered), dump2(&canonical));
    assert_eq!(dump2(&old), frozen);
}

struct Utf8Scalar;
impl Decode for Utf8Scalar {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        for width in 1..=bytes.len().min(4) {
            if let Ok(text) = std::str::from_utf8(&bytes[..width]) {
                let scalar = text.chars().next().unwrap();
                return (scalar as i32, u32::try_from(width).unwrap());
            }
        }
        (-1, 1)
    }
}

fn utf8_entries<'l>(
    parser: &Parser<'l>,
    source: &[u8],
) -> [Result<tensor_engine::tree::Tree<'l>, tensor_engine::control::Refusal>; 4] {
    [
        parser.parse(source, None),
        parser.parse_with_control(source, None, &Invocation::unlimited()),
        parser.parse_with_reader_and_control(
            |offset, _| {
                let at = offset as usize;
                &source[at..(at + 1).min(source.len())]
            },
            None,
            &Invocation::unlimited(),
        ),
        decode_with::<Utf8Scalar>(parser, source),
    ]
}

fn assert_utf8_entries(parser: &Parser<'_>, source: &[u8], expected: &str) {
    let trees = utf8_entries(parser, source).map(Result::unwrap);
    let ordinary = dump2(&trees[0]);
    for tree in trees {
        assert_eq!(tree.canonical_source(), Some(expected));
        assert_eq!(tree.source_len(), source.len());
        assert!(!tree.root().has_error(), "{}", tree.root().to_sexp());
        assert_eq!(dump2(&tree), ordinary);
    }
}

const FULL_INPUT: Range = Range {
    start_byte: 0,
    end_byte: u32::MAX,
    start_point: (0, 0),
    end_point: (u32::MAX, u32::MAX),
};

fn utf16_entries<'l>(
    parser: &Parser<'l>,
    text: &str,
    endian: tensor_engine::parse::Endian,
) -> [tensor_engine::tree::Tree<'l>; 2] {
    use tensor_engine::parse::Endian;

    let units: Vec<_> = text
        .encode_utf16()
        .map(|unit| match endian {
            Endian::Little => unit.to_le(),
            Endian::Big => unit.to_be(),
        })
        .collect();
    [
        parser.parse_utf16_with_control(&units, endian, None, &Invocation::unlimited()),
        parser.parse_utf16_with_reader_and_control(
            |offset, _| {
                let at = offset as usize / 2;
                &units[at..(at + 1).min(units.len())]
            },
            endian,
            None,
            &Invocation::unlimited(),
        ),
    ]
    .map(Result::unwrap)
}

#[test]
fn explicit_whole_input_matches_default_after_malformed_utf8() {
    let default = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let mut explicit = default.clone();
    explicit.set_included_ranges(&[FULL_INPUT]).unwrap();
    for source in [b"\xff", b"1"] {
        let expected = default.parse(source, None).unwrap();
        for tree in utf8_entries(&explicit, source).map(Result::unwrap) {
            assert_eq!(tree.included_ranges(), [FULL_INPUT]);
            assert_eq!(tree.canonical_source(), expected.canonical_source());
            assert_eq!(tree.source_len(), 1);
            assert_eq!(dump2(&tree), dump2(&expected));
        }
    }
}

#[test]
fn explicit_whole_input_matches_default_across_utf16_widths() {
    use tensor_engine::parse::Endian;

    let default = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let mut explicit = default.clone();
    explicit.set_included_ranges(&[FULL_INPUT]).unwrap();
    for text in ["\"水水水\"", "\"水水\"", "\"水\""] {
        for endian in [Endian::Little, Endian::Big] {
            let [expected, _] = utf16_entries(&default, text, endian);
            for tree in utf16_entries(&explicit, text, endian) {
                assert_eq!(tree.included_ranges(), [FULL_INPUT]);
                assert_eq!(tree.canonical_source(), Some(text));
                assert_eq!(tree.source_len(), text.encode_utf16().count() * 2);
                assert!(!tree.root().has_error());
                assert_eq!(dump2(&tree), dump2(&expected));
            }
        }
    }
}

#[test]
fn recovery_word_uses_the_included_bytes_and_reports_original_positions() {
    let grammar = r#"{
        "name":"probe", "word":"word",
        "rules":{
            "root":{"type":"SEQ","members":[
                {"type":"STRING","value":"!"},
                {"type":"SYMBOL","name":"word"},
                {"type":"STRING","value":";"}]},
            "word":{"type":"PATTERN","value":"[a-z]+"}
        },
        "extras":[{"type":"PATTERN","value":" +"}]
    }"#;
    let (compiled, loaded) = crate::parse::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        let mut parser = Parser::new(language);
        for prefix in [0, 1, 2] {
            let window = Range {
                start_byte: prefix,
                end_byte: prefix + 2,
                start_point: (0, 0),
                end_point: (0, 2),
            };
            parser.set_included_ranges(&[window]).unwrap();
            let source = &b"~~?a"[2 - prefix as usize..];
            for tree in utf8_entries(&parser, source).map(Result::unwrap) {
                let root = tree.root();
                assert_eq!((root.kind(), root.child_count()), ("ERROR", 2));
                let bad = root.child(0).unwrap();
                let word = root.child(1).unwrap();
                assert_eq!(bad.kind(), "ERROR");
                assert_eq!(bad.byte_range(), prefix..prefix + 1);
                assert_eq!(word.kind(), "word");
                assert_eq!(word.byte_range(), prefix + 1..prefix + 2);
                assert_eq!((bad.start_point(), word.start_point()), ((0, 0), (0, 1)));
            }
        }
    }
}

#[test]
fn an_open_ended_window_preserves_its_declared_origin_after_an_invalid_byte() {
    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let window = Range {
        start_byte: 1,
        start_point: (5, 6),
        ..FULL_INPUT
    };
    parser.set_included_ranges(&[window]).unwrap();
    for source in [b"x1", b"\xff1"] {
        for tree in utf8_entries(&parser, source).map(Result::unwrap) {
            assert_eq!(tree.included_ranges(), [window]);
            assert!(!tree.root().has_error());
            assert_eq!(tree.root().byte_range(), 1..2);
            assert_eq!(tree.root().start_point(), (5, 6));
            assert_eq!(tree.root().end_point(), (5, 7));
        }
    }
}

#[test]
fn decoded_windows_keep_declared_origins_across_excluded_bytes() {
    use tensor_engine::parse::Endian;

    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    for width in [1, 2] {
        let windows = [
            Range {
                start_byte: 0,
                end_byte: width,
                start_point: (5, 6),
                end_point: (5, 6 + width),
            },
            Range {
                start_byte: 2 * width,
                end_byte: 3 * width,
                start_point: (7, 0),
                end_point: (7, width),
            },
        ];
        parser.set_included_ranges(&windows).unwrap();
        let check = |tree: tensor_engine::tree::Tree<'_>| {
            let expected = Range {
                start_byte: 0,
                end_byte: 3 * width,
                start_point: (5, 6),
                end_point: (7, width),
            };
            assert_eq!(tree.included_ranges(), windows);
            assert_eq!(tree.root().range(), expected);
            let number = tree.root().named_child(0).unwrap();
            assert_eq!(number.kind(), "number");
            assert_eq!(number.range(), expected);
        };
        if width == 1 {
            for source in [b"1\xff2", b"1x2"] {
                for tree in utf8_entries(&parser, source).map(Result::unwrap) {
                    check(tree);
                }
            }
        } else {
            for endian in [Endian::Little, Endian::Big] {
                for tree in utf16_entries(&parser, "1x2", endian) {
                    check(tree);
                }
            }
        }
    }
}

fn window(start_byte: u32, end_byte: u32) -> Range {
    Range {
        start_byte,
        end_byte,
        start_point: (0, start_byte),
        end_point: (0, end_byte),
    }
}

#[test]
fn an_error_root_includes_hidden_nodes_even_at_byte_zero() {
    let (compiled, loaded) = terminated_mark("_comment");
    for language in [&compiled, &loaded] {
        let parser = Parser::new(language);
        for (source, start) in [("##!", 0), (" ##!", 1), ("  !", 2)] {
            for tree in utf8_entries(&parser, source.as_bytes()).map(Result::unwrap) {
                let root = tree.root();
                assert_eq!((root.kind(), root.child_count()), ("ERROR", 1));
                assert_eq!(root.start_byte(), start, "{source:?}");
                let mark = root.child(0).unwrap();
                assert_eq!(mark.kind(), "!");
                assert_eq!(mark.end_byte(), root.end_byte());
                assert_eq!(mark.start_byte() + 1, mark.end_byte());
            }
        }
    }
}

#[test]
fn trailing_comments_leave_only_the_unfinished_error_open() {
    let (compiled, loaded) = terminated_mark("comment");
    for language in [&compiled, &loaded] {
        let parser = Parser::new(language);
        for (source, wrapped) in [("@!@ # #", false), ("@!@ # #;", true)] {
            for tree in utf8_entries(&parser, source.as_bytes()).map(Result::unwrap) {
                let root = tree.root();
                assert_eq!(root.kind(), if wrapped { "root" } else { "ERROR" });
                let earlier = root.child(0).unwrap();
                assert_eq!((earlier.kind(), earlier.child_count()), ("ERROR", 1));
                let error = root.child(2).unwrap();
                assert_eq!(error.kind(), "ERROR");
                assert_eq!(error.range(), window(2, 3));
                assert_eq!(error.child_count(), u32::from(wrapped), "{source:?}");
                for index in [3, 4] {
                    assert_eq!(root.child(index).unwrap().kind(), "comment");
                }
            }
        }
    }
}

#[test]
fn eof_repair_counts_leading_nodes_but_not_unparsed_padding() {
    let (compiled, loaded) = terminated_mark("comment");
    for language in [&compiled, &loaded] {
        let mut parser = Parser::new(language);
        for (source, ranges, missing) in [
            ("         !", &[][..], false),
            ("########!", &[], false),
            ("#########!", &[], true),
            ("@       !", &[], false),
            ("@        !", &[], true),
            ("@\n!", &[], true),
            ("@~~~~~~~!", &[window(0, 1), window(8, 9)], false),
            ("@~~~~~~~~!", &[window(0, 1), window(9, 10)], true),
        ] {
            parser.set_included_ranges(ranges).unwrap();
            for tree in utf8_entries(&parser, source.as_bytes()).map(Result::unwrap) {
                let root = tree.root();
                assert_eq!(
                    root.kind(),
                    if missing { "root" } else { "ERROR" },
                    "{source:?}"
                );
                let last = root.child(root.child_count() - 1).unwrap();
                assert_eq!(last.kind(), if missing { ";" } else { "!" });
                assert_eq!(last.is_missing(), missing);
                assert_eq!(last.end_byte() as usize, source.len());
            }
        }
    }
}

#[test]
fn an_unknown_run_distinguishes_an_excluded_gap_from_consumed_padding() {
    let grammar = r#"{"name":"probe","rules":{
        "root":{"type":"SEQ","members":[
            {"type":"STRING","value":"!"},{"type":"SYMBOL","name":"word"},{"type":"STRING","value":";"}]},
        "word":{"type":"PATTERN","value":"[a-z]+"}},
        "extras":[{"type":"PATTERN","value":" +"}]}"#;
    let (compiled, loaded) = crate::parse::compile_pair(grammar, None);
    for language in [&compiled, &loaded] {
        let mut parser = Parser::new(language);
        for (source, ranges, expected) in [
            (b"!~+".as_slice(), [window(0, 1), window(2, 3)], 1..3),
            (b"!~ +".as_slice(), [window(0, 1), window(2, 4)], 3..4),
            (b"! ~+".as_slice(), [window(0, 2), window(3, 4)], 2..4),
        ] {
            parser.set_included_ranges(&ranges).unwrap();
            for tree in utf8_entries(&parser, source).map(Result::unwrap) {
                let bad = tree.root().child(1).unwrap();
                assert_eq!(bad.kind(), "ERROR");
                assert_eq!(bad.range(), window(expected.start, expected.end));
            }
        }
    }
}

#[test]
fn a_marker_inside_a_token_or_its_padding_does_not_end_the_token() {
    use tensor_engine::parse::Endian;

    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    for (source, split) in [("[123]", 2), ("[ 12]", 2), ("[12 ]", 4)] {
        for width in [1, 2] {
            let boundary = split * width;
            let end = 5 * width;
            let marker = Range {
                start_byte: boundary,
                end_byte: boundary,
                start_point: (4, 1),
                end_point: (4, 1),
            };
            let first = Range {
                start_byte: 0,
                start_point: (0, 0),
                ..marker
            };
            let last = Range {
                start_byte: boundary,
                start_point: (0, boundary),
                end_byte: end,
                end_point: (0, end),
            };
            for ranges in [&[first, marker, last][..], &[first, last][..]] {
                parser.set_included_ranges(ranges).unwrap();
                let check = |tree: tensor_engine::tree::Tree<'_>| {
                    assert_eq!(tree.included_ranges(), ranges);
                    assert_eq!(tree.root().end_point(), (0, end), "{source}");
                };
                if width == 1 {
                    for tree in utf8_entries(&parser, source.as_bytes()).map(Result::unwrap) {
                        check(tree);
                    }
                } else {
                    for tree in utf16_entries(&parser, source, Endian::Little) {
                        check(tree);
                    }
                }
            }
        }
    }
}

#[test]
fn a_later_empty_marker_carries_through_contiguous_windows() {
    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let windows = [
        (0, 1, 0, 0),
        (1, 2, 1, 0),
        (2, 2, 8, 9),
        (2, 3, 3, 0),
        (3, 4, 5, 0),
        (4, 5, 7, 0),
    ]
    .map(|(start_byte, end_byte, row, column)| Range {
        start_byte,
        end_byte,
        start_point: (row, column),
        end_point: (row, column + end_byte - start_byte),
    });
    parser.set_included_ranges(&windows).unwrap();
    for source in [b"[1,2]x", b"[1,2]\xff"] {
        for tree in utf8_entries(&parser, source).map(Result::unwrap) {
            assert_eq!(tree.included_ranges(), windows);
            let array = tree.root().named_child(0).unwrap();
            assert_eq!(array.named_child(0).unwrap().end_point(), (8, 9));
            assert_eq!(array.child(2).unwrap().start_point(), (8, 9));
            assert_eq!(array.child(2).unwrap().end_point(), (8, 10));
            assert_eq!(array.named_child(1).unwrap().start_point(), (8, 10));
            assert_eq!(array.end_point(), (8, 12));
        }
    }
}

#[test]
fn empty_windows_between_two_tokens_preserve_the_last_declared_row() {
    use tensor_engine::parse::Endian;

    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    for width in [1, 2] {
        let empty = Range {
            start_byte: width,
            end_byte: width,
            start_point: (99, 99),
            end_point: (99, 99),
        };
        let windows = [
            Range {
                start_byte: 0,
                end_byte: width,
                start_point: (5, 6),
                end_point: (0, 0),
            },
            empty,
            empty,
            Range {
                start_byte: width,
                end_byte: 3 * width,
                start_point: (7, 4),
                end_point: (0, 0),
            },
        ];
        parser.set_included_ranges(&windows).unwrap();
        let check = |tree: tensor_engine::tree::Tree<'_>| {
            assert_eq!(tree.included_ranges(), windows);
            let array = tree.root().named_child(0).unwrap();
            assert_eq!(array.child(0).unwrap().end_point(), (99, 99));
            assert_eq!(array.named_child(0).unwrap().start_point(), (99, 99));
            assert_eq!(array.end_point(), (99, 99 + 2 * width));
        };
        if width == 1 {
            for source in [b"[1]x", b"[1]\xff"] {
                for tree in utf8_entries(&parser, source).map(Result::unwrap) {
                    check(tree);
                }
            }
        } else {
            for tree in utf16_entries(&parser, "[1]x", Endian::Little) {
                check(tree);
            }
        }
    }
}

#[test]
fn decoded_adjacent_windows_keep_both_sides_of_a_shared_boundary() {
    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let windows = [
        Range {
            start_byte: 0,
            end_byte: 1,
            start_point: (5, 6),
            end_point: (0, 0),
        },
        Range {
            start_byte: 1,
            end_byte: 4,
            start_point: (7, 4),
            end_point: (0, 0),
        },
    ];
    parser.set_included_ranges(&windows).unwrap();
    for source in [b"[1\n]x", b"[1\n]\xff"] {
        for tree in utf8_entries(&parser, source).map(Result::unwrap) {
            assert_eq!(tree.included_ranges(), windows);
            let array = tree.root().named_child(0).unwrap();
            assert_eq!(array.child(0).unwrap().end_point(), (5, 7));
            assert_eq!(array.named_child(0).unwrap().start_point(), (7, 4));
            assert_eq!(array.end_point(), (8, 1));
        }
    }
}

#[test]
fn utf8_windows_preserve_source_and_syntax_across_decoders() {
    let parser = Parser::new(crate::parse::cached_language(
        crate::parse::Grammar::PythonV0_20_4,
    ));
    for (padding, tail) in [
        (254, "β=1\n"),
        (255, "β=1\n"),
        (256, "β=1\n"),
        (254, "水=1\n"),
        (255, "水=1\n"),
        (252, "\"🧩\""),
        (253, "\"🧩\""),
        (254, "\"🧩\""),
        (510, "\"🧩\""),
    ] {
        let source = format!("{}{tail}", " ".repeat(padding));
        assert_utf8_entries(&parser, source.as_bytes(), &source);
    }
}

#[test]
fn utf8_windows_replace_each_invalid_byte_but_not_its_neighbor() {
    let parser = Parser::new(crate::parse::cached_language(
        crate::parse::Grammar::PythonV0_20_4,
    ));
    for padding in [252, 254] {
        let prefix = format!("\"{}β", "a".repeat(padding));
        let mut malformed = prefix.as_bytes().to_vec();
        malformed.extend_from_slice(b"\xf0\x9f\"");
        assert_utf8_entries(&parser, &malformed, &format!("{prefix}��\""));
    }
}

#[test]
fn utf8_windows_reject_both_range_endpoints_inside_a_scalar() {
    use tensor_engine::control::{Phase, RefusalKind};

    let mut parser = Parser::new(crate::parse::cached_language(
        crate::parse::Grammar::PythonV0_20_4,
    ));
    let source = format!("{}β=1\n", " ".repeat(255));
    let end = u32::try_from(source.len()).unwrap();
    for (start_byte, end_byte) in [(256, end), (0, 256), (255, end)] {
        parser
            .set_included_ranges(&[Range {
                start_byte,
                end_byte,
                start_point: (0, start_byte),
                end_point: if end_byte == end {
                    (1, 0)
                } else {
                    (0, end_byte)
                },
            }])
            .unwrap();
        if start_byte == 255 {
            assert_utf8_entries(&parser, source.as_bytes(), &source);
            continue;
        }
        for result in utf8_entries(&parser, source.as_bytes()) {
            let Err(err) = result else {
                panic!("byte 256 is inside β");
            };
            assert_eq!((err.kind, err.phase), (RefusalKind::Range, Phase::Ranges));
            assert_eq!((err.byte, err.point), (start_byte, (0, start_byte)));
        }
    }
}

#[test]
fn malformed_prefix_does_not_turn_a_split_scalar_into_two_atoms() {
    use tensor_engine::control::{Phase, RefusalKind};

    let mut parser = Parser::new(crate::parse::cached_language(
        crate::parse::Grammar::PythonV0_20_4,
    ));
    for padding in [254, 255, 256] {
        let mut source = vec![0xff];
        source.resize(1 + padding, b' ');
        let start = u32::try_from(source.len()).unwrap();
        source.extend_from_slice("β".as_bytes());
        for (start_byte, end_byte) in [
            (start, start + 2),
            (start, start + 1),
            (start + 1, start + 2),
        ] {
            parser
                .set_included_ranges(&[Range {
                    start_byte,
                    end_byte,
                    start_point: (0, start_byte),
                    end_point: (0, end_byte),
                }])
                .unwrap();
            if end_byte - start_byte == 2 {
                assert_utf8_entries(&parser, &source, &format!("�{}β", " ".repeat(padding)));
            } else {
                for result in utf8_entries(&parser, &source) {
                    let err = result.expect_err("both partial β windows must refuse");
                    assert_eq!((err.kind, err.phase), (RefusalKind::Range, Phase::Ranges));
                    assert_eq!((err.byte, err.point), (start_byte, (0, start_byte)));
                }
            }
        }
    }
}

#[test]
fn whole_input_sentinel_does_not_bypass_malformed_reader_cancellation() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tensor_engine::control::{Phase, RefusalKind};

    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    parser.set_included_ranges(&[FULL_INPUT]).unwrap();
    for stop in [0, 1] {
        let flag = AtomicUsize::new(0);
        let control = Invocation::unlimited().with_cancellation(&flag);
        let err = parser
            .parse_with_reader_and_control(
                |at, _| {
                    if at == stop {
                        flag.store(1, Ordering::Relaxed);
                    }
                    &b"\xff"[at as usize..]
                },
                None,
                &control,
            )
            .expect_err("reader cancellation precedes range projection, even at EOF");
        assert_eq!(
            (err.kind, err.phase),
            (RefusalKind::Cancelled, Phase::Input)
        );
        assert_eq!((err.byte, err.point), (stop, (0, stop)));
        assert_eq!(control.failure(), Some(err));

        flag.store(0, Ordering::Relaxed);
        let retry = Invocation::unlimited().with_cancellation(&flag);
        let tree = parser
            .parse_with_reader_and_control(
                |at, _| &b"\xff"[at as usize..],
                None,
                &retry,
            )
            .unwrap();
        assert_eq!(tree.canonical_source(), Some("�"));
        assert_eq!(tree.included_ranges(), [FULL_INPUT]);
    }
}

#[test]
fn utf8_windows_cancel_at_the_split_scalar_and_retry_an_edit() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tensor_engine::control::{Phase, Progress, RefusalKind};
    use tensor_engine::tree::InputEdit;

    let parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let before = format!("\n\"{}{}\"", "a".repeat(250), "🧩".repeat(130));
    let mut old = parser.parse(before.as_bytes(), None).unwrap();
    let mut after = before;
    after.insert(252, 'a');
    old.edit(&InputEdit {
        start_byte: 252,
        old_end_byte: 252,
        new_end_byte: 253,
        start_position: (1, 251),
        old_end_position: (1, 251),
        new_end_position: (1, 252),
    });
    let frozen = dump2(&old);
    let flag = AtomicUsize::new(0);
    let cancel = |event: &Progress| {
        if event.phase == Phase::Decode && event.byte > 0 {
            flag.store(1, Ordering::Relaxed);
        }
    };
    let control = Invocation::unlimited()
        .with_cancellation(&flag)
        .with_logger(&cancel);
    let err = parser
        .parse_with_control(after.as_bytes(), Some(&old), &control)
        .expect_err("cancelled decoding must not publish a tree");
    assert_eq!(
        (err.kind, err.phase),
        (RefusalKind::Cancelled, Phase::Decode)
    );
    assert_eq!((err.byte, err.point), (253, (1, 252)));
    assert_eq!(control.failure(), Some(err));
    let retry = parser
        .parse_with_control(after.as_bytes(), Some(&old), &Invocation::unlimited())
        .unwrap();
    assert_eq!(retry.canonical_source(), Some(after.as_str()));
    assert_eq!(
        dump2(&retry),
        dump2(&parser.parse(after.as_bytes(), None).unwrap())
    );
    assert_eq!(dump2(&old), frozen);
}

fn padded_invalid_json(tail: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(302 + tail.len());
    bytes.extend_from_slice("[\"é".as_bytes());
    bytes.resize(bytes.len() + 298, b'a');
    bytes.extend_from_slice(tail);
    bytes
}

#[test]
fn utf8_decode_windows_keep_split_scalars_and_deep_malformation_coordinates() {
    // The bounded decoder validates 256-byte slices: multi-byte scalars may
    // straddle a slice edge and malformations may sit far past the first
    // window. Valid straddlers decode byte-exactly; a deep ill-formed byte is
    // still one atom, and every published coordinate is the caller's byte.
    use tensor_engine::control::Invocation;
    use tensor_engine::parse::parse_with_control;
    let language = crate::parse::cached_language(crate::parse::Grammar::Json);
    // `é` occupies bytes 255..257, straddling the first 256-byte window edge.
    let straddled = format!("[\"{}é\"]", "a".repeat(253));
    let direct = parse(language, straddled.as_bytes());
    assert!(!direct.root().has_error());
    let invocation = Invocation::unlimited();
    let wired = parse_with_control(language, straddled.as_bytes(), &[], None, &invocation).unwrap();
    assert_eq!(wired.canonical_source(), Some(straddled.as_str()));
    assert_eq!(dump2(&wired), dump2(&direct));
    // 0xFF at original byte 302 inside string content: `[` `"` `é`(2..4) + 298
    // `a` (4..302). Byte columns (0,302) differ from char columns (0,301), so
    // `"` closes at column 303. Oracle (`ta-oracle json --dump2`) prints this dump.
    let invalid = padded_invalid_json(b"\xff\"]");
    let tree = parse_with_control(language, &invalid, &[], None, &Invocation::unlimited())
        .expect("a deep ill-formed byte is input");
    assert_eq!(
        dump2(&tree),
        concat!(
            "TSDUMP/2\n",
            "0\tdocument\t0\t305\t0\t0\t0\t305\t-\tn\t-\t-\t-\t-\t1\n",
            "0.0\tarray\t0\t305\t0\t0\t0\t305\t-\tn\t-\t-\t-\t-\t3\n",
            "0.0.0\t[\t0\t1\t0\t0\t0\t1\t-\ta\t-\t-\t-\t-\t0\n",
            "0.0.1\tstring\t1\t304\t0\t1\t0\t304\t-\tn\t-\t-\t-\t-\t3\n",
            "0.0.1.0\t\"\t1\t2\t0\t1\t0\t2\t-\ta\t-\t-\t-\t-\t0\n",
            "0.0.1.1\tstring_content\t2\t303\t0\t2\t0\t303\t-\tn\t-\t-\t-\t-\t0\n",
            "0.0.1.2\t\"\t303\t304\t0\t303\t0\t304\t-\ta\t-\t-\t-\t-\t0\n",
            "0.0.2\t]\t304\t305\t0\t304\t0\t305\t-\ta\t-\t-\t-\t-\t0\n",
        )
    );
    // Truncated scalar at EOF: lead bytes F0 9F with no continuation. The
    // reference publishes the unfinished array as one ERROR region.
    let truncated = padded_invalid_json(&[0xf0, 0x9f]);
    let tree = parse_with_control(language, &truncated, &[], None, &Invocation::unlimited())
        .expect("a truncated tail scalar is input");
    // Coordinates and the error region are this case's claim; whether the
    // unfinished array is the root ERROR region itself or a document holding
    // it is recovery shape, pinned by the corpus floors, not by decoding.
    assert_eq!((tree.root().start_byte(), tree.root().end_byte()), (0, 304));
    assert!(tree.root().has_error());
    // Oracle (`--dump2`): the unfinished array is the root ERROR region with
    // its `[` and opening quote as children, no document wrapper.
    assert_eq!(tree.root().kind(), "ERROR");
    assert!(
        tree.root().to_sexp().starts_with("(ERROR"),
        "{}",
        tree.root().to_sexp()
    );
}

#[test]
fn range_progress_stays_in_source() {
    use tensor_engine::control::{Phase, Progress};
    use tensor_engine::parse::Endian;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    let windows: Vec<_> = (0..2048).step_by(2).map(|i| Range {
        start_byte: i, end_byte: i+2, start_point: (0,i), end_point: (0,i+2),
    }).collect();
    parser.set_included_ranges(&windows).unwrap();
    let mut units = vec![32_u16.to_le(); 1024];
    units[1023] = 49_u16.to_le();
    let flag = AtomicUsize::new(0);
    let log = |p: &Progress| {
        if p.phase == Phase::Ranges && p.byte > 2048 { flag.store(1, Ordering::Relaxed); }
    };
    let c = Invocation::unlimited().with_cancellation(&flag).with_logger(&log);
    parser.parse_utf16_with_control(&units, Endian::Little, None, &c).unwrap();
}

#[test]
fn whole_input_entry_equivalence() {
    use tensor_engine::parse::{parse_with_control, parse_with_ranges};
    let lang = crate::parse::cached_language(crate::parse::Grammar::Json);
    let full = &[FULL_INPUT];
    let raw = |ranges: &[Range]| parse_with_ranges(lang, b"\xff", ranges).unwrap();
    assert_eq!(raw(full).canonical_source(), raw(&[]).canonical_source());
    let probe = Invocation::unlimited();
    let normal = parse_with_control(lang, b"1", &[], None, &probe).unwrap();
    let exact = Invocation::new(probe.work());
    let same = parse_with_control(lang, b"1", full, None, &exact).unwrap();
    assert_eq!(dump2(&same), dump2(&normal));
}

#[test]
fn touching_windows_keep_the_last_consumed_position() {
    let mut parser = Parser::new(crate::parse::cached_language(crate::parse::Grammar::Json));
    for (src, split) in [(&b"12"[..], 1), (&b"[ 1]"[..], 2), (&b" [1]"[..], 1)] {
        let end = u32::try_from(src.len()).unwrap();
        parser.set_included_ranges(&[
            Range { start_byte: 0, end_byte: split, start_point: (5,0), end_point: (5,split) },
            Range { start_byte: split, end_byte: end, start_point: (0,0), end_point: (0,end-split) },
        ]).unwrap();
        for tree in utf8_entries(&parser, src).map(Result::unwrap) {
            let n = tree.root().named_child(0).unwrap();
            assert_eq!(n.range(), n.with_offset(0,(0,0)).range());
            if src == b"12" { assert_eq!(n.end_point(), (5,2)); }
            else if split == 2 { assert_eq!(n.named_child(0).unwrap().start_point(), (5,1)); }
            else { assert_eq!(n.start_point(), (0,0)); }
        }
    }
}
