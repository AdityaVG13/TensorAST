//! SHA-256 test vectors, block-padding boundaries, streaming chunks, and hex formatting.

use tensor_digest::{Hasher, hex, sha256};

#[test]
fn standard_vectors_and_streaming_chunks() {
    assert_eq!(
        hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(&sha256(&[b'a'; 64])),
        "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
    );
    assert_eq!(
        hex(&sha256(&[b'a'; 1000])),
        "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
    );
    let digits: Vec<u8> = (0..=255).collect();
    assert_eq!(
        hex(&sha256(&digits)),
        "40aff2e9d2d8922e47afd4648e6967497158785fbd1da870e7110266bf944880"
    );

    let multi = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    let expected = "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
    assert_eq!(hex(&sha256(multi)), expected);
    for step in [1, 3, 7, 16, 63, 64, 65] {
        let mut hasher = Hasher::default();
        hasher.update(b"");
        for chunk in multi.chunks(step) {
            hasher.update(chunk);
            hasher.update(b"");
        }
        assert_eq!(hex(&hasher.finish()), expected);
    }

    // Exercise the 55-vs-56 byte boundary where FIPS 180-4 padding spills into a second block.
    for len in [55_usize, 56, 63, 64, 119, 120] {
        let input = vec![b'x'; len];
        let mut streamed = Hasher::new();
        streamed.update(&input[..len / 2]);
        streamed.update(&input[len / 2..]);
        assert_eq!(streamed.finish(), sha256(&input));
    }
}

#[test]
fn hex_formats_empty_and_all_byte_values_in_lowercase() {
    assert_eq!(hex(&[]), "");
    assert_eq!(hex(&[0x00, 0x09, 0x0a, 0x10, 0x9f, 0xff]), "00090a109fff");

    let all_bytes: Vec<u8> = (0..=u8::MAX).collect();
    let encoded = hex(&all_bytes);
    assert_eq!(encoded.len(), 512);
    for (&byte, pair) in all_bytes.iter().zip(encoded.as_bytes().as_chunks::<2>().0) {
        let text = std::str::from_utf8(pair).unwrap_or("");
        assert_eq!(u8::from_str_radix(text, 16), Ok(byte));
        assert!(pair.iter().all(|ch| !ch.is_ascii_uppercase()));
    }
}
