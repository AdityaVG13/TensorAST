//! The public DSL literal and the decoder's invalid atom are distinct
//! (verified against independent runtime 0.27.1 observations).

use crate::parse::compile_grammar_json;
use tensor_engine::control::Invocation;
use tensor_engine::parse::{parse, Decode, Parser};
use tensor_engine::tree::Range;
use tensor_engine::dump::dump2;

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
    use tensor_engine::parse::{parse_utf16_with_control, Endian};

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
    use tensor_engine::parse::{parse_with_control, Parser};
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
    let wired =
        parse_with_control(language, straddled.as_bytes(), &[], None, &invocation).unwrap();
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
