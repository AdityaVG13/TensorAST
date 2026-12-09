//! Shared scanner atom invariants: the invalid-atom sentinel is never a word.
use tensor_syntax::{Decode, Language, Point};

struct BadByte;
impl Decode for BadByte {
    fn decode(bytes: &[u8]) -> (i32, u32) {
        bytes.first().map_or((-1, 0), |&byte| {
            if byte == 0xfe {
                (-1, 1)
            } else {
                (i32::from(byte), 1)
            }
        })
    }
}

#[test]
fn invalid_atom_is_not_a_tag_name_byte() {
    let mut parser = super::parser_for(&Language::HTML);
    let source: &[u8] = b"<a\xfe>";
    let mut read = |offset: usize, _: Point| &source[offset.min(source.len())..];
    let tree = parser
        .parse_custom_encoding::<BadByte, _, _>(&mut read, None, None)
        .expect("html with an invalid atom");
    let names = tree.nodes_of_kind("tag_name");
    assert_eq!(names.len(), 1, "{}", tree.root_node().to_sexp());
    assert_eq!(
        names[0].byte_range(),
        1..2,
        "the invalid atom must not extend the tag name: {}",
        tree.root_node().to_sexp()
    );
    assert!(tree.has_error(), "the invalid atom is input, not a name");
}
