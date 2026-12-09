//! Independent language-file wire readers for conformance tests: section
//! directory offsets, counted arrays and width-tagged number arrays, plus a
//! poison check through every public load path.
#![allow(dead_code, clippy::expect_used, clippy::unwrap_used, clippy::panic)]
use tensor_engine::{LangFileError, Language, dump::dump2, parse::parse};

/// Start offset of directory section `n`.
pub fn section(bytes: &[u8], n: usize) -> usize {
    usize::try_from(u64::from_le_bytes(
        bytes[72 + n * 16..80 + n * 16]
            .try_into()
            .expect("directory"),
    ))
    .expect("section offset fits usize")
}

pub fn u64_at(bytes: &[u8], offset: usize) -> usize {
    usize::try_from(u64::from_le_bytes(
        bytes[offset..offset + 8].try_into().expect("fixture u64"),
    ))
    .expect("fixture count fits usize")
}

/// Skip one aligned counted array of `width`-byte items: (start, count).
pub fn array(bytes: &[u8], pos: &mut usize, width: usize) -> (usize, usize) {
    *pos = (*pos + 7) & !7;
    let count = u64_at(bytes, *pos);
    let start = *pos + 8;
    *pos = (start + count * width + 7) & !7;
    (start, count)
}

/// Skip one width-tagged number array: (start, count, width).
pub fn numbers(bytes: &[u8], pos: &mut usize) -> (usize, usize, usize) {
    let width =
        u32::from_le_bytes(bytes[*pos..*pos + 4].try_into().expect("fixture width")) as usize;
    *pos += 8;
    let (start, count) = array(bytes, pos, width);
    (start, count, width)
}

/// Copy `bytes` with `value` written in `width` little-endian bytes at `offset`.
pub fn patch(bytes: &[u8], offset: usize, value: u64, width: usize) -> Vec<u8> {
    let mut bad = bytes.to_vec();
    bad[offset..offset + width].copy_from_slice(&value.to_le_bytes()[..width]);
    bad
}

/// Attempt to load `bytes` through borrowed, owned, and static entrypoints.
pub fn load_all(bytes: &[u8]) -> [Result<Language, LangFileError>; 3] {
    [
        Language::from_bytes(bytes),
        Language::from_owned_bytes(bytes.to_vec()),
        Language::from_static_bytes(Box::leak(bytes.to_vec().into_boxed_slice())),
    ]
}

/// Writing `value` at `offset` must be refused by borrowed, owned and static loads.
pub fn rejects_poison(bytes: &[u8], offset: usize, value: u64, width: usize) {
    let bad = patch(bytes, offset, value, width);
    for (path, result) in ["borrowed", "owned", "static"].into_iter().zip(load_all(&bad)) {
        assert!(result.is_err(), "{path} poison at {offset}: {value}");
    }
}

/// Poison in a lexer DFA cell loads through every path and parses safely without panics.
pub fn accepts_lexer_poison(
    bytes: &[u8],
    offset: usize,
    value: u64,
    width: usize,
    inputs: &[&[u8]],
) {
    let bad = patch(bytes, offset, value, width);
    for result in load_all(&bad) {
        let language = result.unwrap_or_else(|e| panic!("lexer poison at {offset} refused: {e}"));
        for input in inputs {
            let _ = dump2(&parse(&language, input));
        }
    }
}
