//! The native gzip/DEFLATE module (`src/facade/gzip.rs`) on its own: round
//! trips through the compressor, every shipped image, and refusal of
//! truncated, mis-coded and mis-framed members.

#[path = "../src/facade/gzip.rs"]
mod gzip;
#[allow(clippy::expect_used)]
#[path = "support/shipped_files.rs"]
mod shipped_files;

use gzip::{compress_gzip, inflate_gzip, is_gzip};
use std::path::Path;

/// Deterministic pseudo-random bytes over `alphabet` symbols, so samples
/// range from incompressible (256) to highly repetitive (2).
fn noise(seed: u64, len: usize, alphabet: u16) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let byte = u16::from(state.to_le_bytes()[7]) % alphabet;
            byte.to_le_bytes()[0]
        })
        .collect()
}

/// A gzip member around a hand-written DEFLATE body, framed with the header
/// and the `CRC32`/`ISIZE` trailer the compressor writes for `payload`.
fn member(deflate: &[u8], payload: &[u8]) -> Vec<u8> {
    let reference = compress_gzip(payload);
    [&reference[..10], deflate, &reference[reference.len() - 8..]].concat()
}

/// An LSB-first DEFLATE bit stream for hand-written blocks.
#[derive(Default)]
struct Stream {
    bytes: Vec<u8>,
    bits: usize,
}

impl Stream {
    fn put(&mut self, value: u32, count: u32) -> &mut Self {
        for bit in 0..count {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> bit) & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 1 << (self.bits % 8);
            }
            self.bits += 1;
        }
        self
    }

    /// A Huffman code, most significant bit first.
    fn code(&mut self, code: u32, length: u32) -> &mut Self {
        for bit in (0..length).rev() {
            self.put((code >> bit) & 1, 1);
        }
        self
    }

    /// A fixed-code literal in `0..=143` (eight-bit codes from `0x30`).
    fn literal(&mut self, byte: u8) -> &mut Self {
        self.code(0x30 + u32::from(byte), 8)
    }

    /// A final dynamic block header that codes the given code-length code
    /// (lengths in symbol order) and then `symbols` of it, each with its
    /// extra-bit value.
    fn dynamic(
        &mut self,
        code_lengths: &[u8; 19],
        litlens: u32,
        distances: u32,
        symbols: &[(usize, u32)],
    ) -> &mut Self {
        const ORDER: [usize; 19] = [
            16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
        ];
        self.put(1, 1).put(2, 2);
        self.put(litlens - 257, 5)
            .put(distances - 1, 5)
            .put(19 - 4, 4);
        for &symbol in &ORDER {
            self.put(u32::from(code_lengths[symbol]), 3);
        }
        let mut codes = [0u32; 19];
        let mut code = 0;
        for length in 1..=7 {
            for (symbol, &used) in code_lengths.iter().enumerate() {
                if used == length {
                    codes[symbol] = code;
                    code += 1;
                }
            }
            code <<= 1;
        }
        for &(symbol, extra) in symbols {
            let extra_bits = match symbol {
                16 => 2,
                17 => 3,
                18 => 7,
                _ => 0,
            };
            self.code(codes[symbol], u32::from(code_lengths[symbol]))
                .put(extra, extra_bits);
        }
        self
    }
}

/// A complete code-length code: symbols 0 to 12 take four bits, 13 to 18 five.
fn complete_code_lengths() -> [u8; 19] {
    let mut lengths = [4u8; 19];
    lengths[13..].fill(5);
    lengths
}

/// Code-length symbols that spell out `lengths` one by one.
fn spelled(lengths: &[u8]) -> Vec<(usize, u32)> {
    lengths
        .iter()
        .map(|&length| (usize::from(length), 0))
        .collect()
}

#[test]
fn crc32_trailer_matches_iso_3309_check_vector() {
    let gz = compress_gzip(b"123456789");
    assert_eq!(gz[gz.len() - 8..gz.len() - 4], 0xcbf4_3926u32.to_le_bytes());
    let empty = compress_gzip(b"");
    assert_eq!(empty[empty.len() - 8..], [0; 8]);
}

#[test]
fn compress_gzip_round_trips_deterministically() {
    let mut samples = vec![
        Vec::new(),
        b"a".to_vec(),
        b"TALANG\0\0hello world".to_vec(),
        b"repeated ".repeat(5),
        vec![7; 100_000],
        (0u8..=255).cycle().take(70_000).collect(),
    ];
    for (seed, alphabet) in [(1, 256), (2, 4), (3, 2), (4, 17)] {
        for len in [1, 2, 3, 257, 65_536, 200_003] {
            samples.push(noise(seed, len, alphabet));
        }
    }
    for sample in &samples {
        let first = compress_gzip(sample);
        assert_eq!(
            first,
            compress_gzip(sample),
            "gzip output must be deterministic"
        );
        assert!(is_gzip(&first));
        let Some(inflated) = inflate_gzip(&first) else {
            panic!("own gzip output of {} bytes must inflate", sample.len());
        };
        assert_eq!(&inflated, sample);
        assert_eq!(inflated.capacity(), sample.len());
    }
}

#[test]
fn inflate_gzip_allocates_the_declared_size_and_refuses_a_lying_trailer() {
    let sample = b"TALANG\0\0".repeat(4096);
    let gz = compress_gzip(&sample);
    let Some(inflated) = inflate_gzip(&gz) else {
        panic!("own gzip output must inflate");
    };
    assert_eq!(inflated, sample);
    assert_eq!(inflated.capacity(), sample.len());
    let size_at = gz.len() - 4;
    for declared in [0u32, 1, 32767, 32769, u32::MAX] {
        let mut lying = gz.clone();
        lying[size_at..].copy_from_slice(&declared.to_le_bytes());
        assert!(inflate_gzip(&lying).is_none(), "ISIZE {declared}");
    }
    let mut truncated = gz.clone();
    truncated.remove(size_at - 6);
    assert!(inflate_gzip(&truncated).is_none());
}

#[test]
fn every_truncation_and_dropped_byte_is_refused() {
    let sample = [b"TALANG\0\0".repeat(64), noise(5, 600, 8)].concat();
    let gz = compress_gzip(&sample);
    assert_eq!(inflate_gzip(&gz).as_deref(), Some(&sample[..]));
    for cut in 0..gz.len() {
        assert!(inflate_gzip(&gz[..cut]).is_none(), "truncated to {cut}");
    }
    for at in 10..gz.len() - 8 {
        let mut short = gz.clone();
        short.remove(at);
        assert!(inflate_gzip(&short).is_none(), "dropped byte {at}");
    }
}

#[test]
fn wrong_trailers_and_trailing_bytes_are_refused() {
    let sample = noise(6, 5000, 16);
    let gz = compress_gzip(&sample);
    for at in gz.len() - 8..gz.len() {
        for flip in [0x01, 0x80] {
            let mut wrong = gz.clone();
            wrong[at] ^= flip;
            assert!(inflate_gzip(&wrong).is_none(), "trailer byte {at} ^ {flip}");
        }
    }
    let mut between = gz.clone();
    between.insert(gz.len() - 8, 0);
    assert!(inflate_gzip(&between).is_none(), "byte before the trailer");
    let mut after = gz.clone();
    after.push(0);
    assert!(inflate_gzip(&after).is_none(), "byte after the trailer");
    assert!(
        inflate_gzip(&[gz.clone(), gz].concat()).is_none(),
        "second member"
    );
}

#[test]
fn gzip_headers_are_checked() {
    let payload = b"header fields";
    let gz = compress_gzip(payload);
    let framed = |header: &[u8]| [header, &gz[10..]].concat();
    let mut header = vec![0x1f, 0x8b, 8, 2 | 4 | 8 | 16, 0, 0, 0, 0, 0, 3];
    header.extend_from_slice(&[3, 0, b'x', b'y', b'z']);
    header.extend_from_slice(b"name\0comment\0");
    let check = compress_gzip(&header);
    header.extend_from_slice(&check[check.len() - 8..check.len() - 6]);
    assert_eq!(
        inflate_gzip(&framed(&header)).as_deref(),
        Some(&payload[..])
    );
    let mut wrong_check = header.clone();
    let last = wrong_check.len() - 1;
    wrong_check[last] ^= 1;
    assert!(inflate_gzip(&framed(&wrong_check)).is_none(), "header CRC");
    for (at, value) in [(0, 0x1e), (1, 0x8c), (2, 7), (3, 0x20), (3, 0x80)] {
        let mut wrong = gz.clone();
        wrong[at] = value;
        assert!(
            inflate_gzip(&wrong).is_none(),
            "header byte {at} = {value:#x}"
        );
    }
    let overlong_extra = [0x1f, 0x8b, 8, 4, 0, 0, 0, 0, 0, 3, 0xff, 0xff];
    assert!(
        inflate_gzip(&framed(&overlong_extra)).is_none(),
        "FEXTRA past the end"
    );
}

#[test]
fn stored_and_fixed_blocks_refuse_bad_lengths_symbols_and_distances() {
    let stored = |nlen: u16| {
        let mut block = Stream::default().put(1, 1).put(0, 2).bytes.clone();
        block.extend_from_slice(&5u16.to_le_bytes());
        block.extend_from_slice(&nlen.to_le_bytes());
        block.extend_from_slice(b"hello");
        member(&block, b"hello")
    };
    assert_eq!(inflate_gzip(&stored(!5)).as_deref(), Some(&b"hello"[..]));
    assert!(
        inflate_gzip(&stored(5)).is_none(),
        "NLEN is not the complement of LEN"
    );

    let repeat = |distance_code: u32| {
        let mut stream = Stream::default();
        stream.put(1, 1).put(1, 2).literal(b'a').literal(b'b');
        stream.code(2, 7).code(distance_code, 5).code(0, 7);
        stream.bytes
    };
    assert_eq!(
        inflate_gzip(&member(&repeat(1), b"ababab")).as_deref(),
        Some(&b"ababab"[..])
    );
    assert!(
        inflate_gzip(&member(&repeat(1), b"abab")).is_none(),
        "match overruns ISIZE"
    );
    assert!(
        inflate_gzip(&member(&repeat(2), b"ababab")).is_none(),
        "distance 3 of 2 bytes"
    );
    assert!(
        inflate_gzip(&member(&repeat(30), b"ababab")).is_none(),
        "distance symbol 30"
    );
    assert!(
        inflate_gzip(&member(&repeat(31), b"ababab")).is_none(),
        "distance symbol 31"
    );

    let mut length_286 = Stream::default();
    length_286
        .put(1, 1)
        .put(1, 2)
        .literal(b'a')
        .code(0xc6, 8)
        .code(0, 7);
    assert!(
        inflate_gzip(&member(&length_286.bytes, b"a")).is_none(),
        "length symbol 286"
    );

    let mut reserved = Stream::default();
    reserved.put(1, 1).put(3, 2).put(0, 13);
    assert!(
        inflate_gzip(&member(&reserved.bytes, b"")).is_none(),
        "block type 3"
    );

    let mut not_final = Stream::default();
    not_final.put(0, 1).put(1, 2).code(0, 7);
    assert!(
        inflate_gzip(&member(&not_final.bytes, b"")).is_none(),
        "no final block"
    );
}

#[test]
fn dynamic_blocks_refuse_bad_code_lengths() {
    let complete = complete_code_lengths();
    let mut end_only = vec![0u8; 257];
    end_only[256] = 1;
    let block =
        |code_lengths: &[u8; 19], litlens: u32, distances: u32, symbols: &[(usize, u32)]| {
            let mut stream = Stream::default();
            stream.dynamic(code_lengths, litlens, distances, symbols);
            stream.code(0, 1);
            member(&stream.bytes, b"")
        };
    let end_symbols = [spelled(&end_only), vec![(0, 0)]].concat();
    assert_eq!(
        inflate_gzip(&block(&complete, 257, 1, &end_symbols)).as_deref(),
        Some(&b""[..]),
        "a lone one-bit end-of-block code and no distance codes"
    );
    let runs = [(18, 127), (18, 107), (1, 0), (0, 0)];
    assert_eq!(
        inflate_gzip(&block(&complete, 257, 1, &runs)).as_deref(),
        Some(&b""[..]),
        "zero runs spell the same lengths"
    );

    assert!(
        inflate_gzip(&block(&[1; 19], 257, 1, &end_symbols)).is_none(),
        "over-subscribed code-length code"
    );
    let mut incomplete = complete;
    incomplete[13..].fill(0);
    assert!(
        inflate_gzip(&block(&incomplete, 257, 1, &end_symbols)).is_none(),
        "incomplete code-length code"
    );

    let mut two_bit_incomplete = vec![0u8; 257];
    two_bit_incomplete[65] = 2;
    two_bit_incomplete[256] = 2;
    let symbols = [spelled(&two_bit_incomplete), vec![(0, 0)]].concat();
    assert!(
        inflate_gzip(&block(&complete, 257, 1, &symbols)).is_none(),
        "incomplete literal/length code"
    );

    let symbols = [spelled(&[8; 286]), vec![(0, 0)]].concat();
    assert!(
        inflate_gzip(&block(&complete, 286, 1, &symbols)).is_none(),
        "over-subscribed literal/length code"
    );

    let mut no_end = vec![8u8; 257];
    no_end[256] = 0;
    let symbols = [spelled(&no_end), vec![(0, 0)]].concat();
    assert!(
        inflate_gzip(&block(&complete, 257, 1, &symbols)).is_none(),
        "no end-of-block code"
    );

    let mut too_many = vec![0u8; 287];
    too_many[256] = 1;
    let symbols = [spelled(&too_many), vec![(0, 0)]].concat();
    assert!(
        inflate_gzip(&block(&complete, 287, 1, &symbols)).is_none(),
        "287 literal/length codes"
    );
    for count in [31u32, 32] {
        let mut lengths = vec![0; 257 + count as usize];
        lengths[65] = 1;
        lengths[256..259].fill(1);
        let mut valid = Stream::default();
        valid.dynamic(&complete, 257, count, &spelled(&lengths));
        valid.code(0, 1).code(1, 1);
        assert_eq!(
            inflate_gzip(&member(&valid.bytes, b"A")).as_deref(),
            Some(&b"A"[..])
        );

        lengths[256..258].fill(2);
        lengths.push(1);
        let mut invalid = Stream::default();
        invalid.dynamic(&complete, 258, count, &spelled(&lengths));
        invalid.code(0, 1).code(3, 2).code(1, 1).code(2, 2);
        assert!(
            inflate_gzip(&member(&invalid.bytes, b"AAAA")).is_none(),
            "reserved distance symbol {}",
            count - 1
        );
    }

    let leading_repeat = [(16, 0), (18, 127), (18, 104), (1, 0), (0, 0)];
    assert!(
        inflate_gzip(&block(&complete, 257, 1, &leading_repeat)).is_none(),
        "repeat with no previous length"
    );
    let overflowing = [(18, 127), (18, 127)];
    assert!(
        inflate_gzip(&block(&complete, 257, 1, &overflowing)).is_none(),
        "zero run past the declared count"
    );
}

#[test]
fn a_lone_distance_code_takes_exactly_one_bit() {
    let mut litlen = vec![0u8; 258];
    litlen[usize::from(b'a')] = 1;
    litlen[256] = 2;
    litlen[257] = 2;
    let block = |distance_length: u8| {
        let symbols = [spelled(&litlen), spelled(&[distance_length])].concat();
        let mut stream = Stream::default();
        stream.dynamic(&complete_code_lengths(), 258, 1, &symbols);
        stream
            .code(0, 1)
            .code(0b11, 2)
            .code(0, u32::from(distance_length))
            .code(0b10, 2);
        member(&stream.bytes, b"aaaa")
    };
    assert_eq!(
        inflate_gzip(&block(1)).as_deref(),
        Some(&b"aaaa"[..]),
        "one distance code of one bit, used by a match"
    );
    for length in [2, 3, 4] {
        assert!(
            inflate_gzip(&block(length)).is_none(),
            "a lone {length}-bit distance code"
        );
    }
}

#[test]
fn a_final_block_followed_by_unread_bytes_is_refused() {
    let mut stream = Stream::default();
    stream.put(1, 1).put(1, 2).literal(b'a').code(0, 7);
    assert_eq!(
        inflate_gzip(&member(&stream.bytes, b"a")).as_deref(),
        Some(&b"a"[..])
    );
    let padded = [stream.bytes.clone(), vec![0; 64]].concat();
    assert!(
        inflate_gzip(&member(&padded, b"a")).is_none(),
        "64 zero bytes after the final block"
    );
    stream.put(1, 1).put(1, 2);
    for &byte in b"unread block" {
        stream.literal(byte);
    }
    stream.code(0, 7);
    for payload in [&b"a"[..], b"aunread block"] {
        assert!(
            inflate_gzip(&member(&stream.bytes, payload)).is_none(),
            "a block after the final one, declared {payload:?}"
        );
    }
}

#[test]
fn every_shipped_image_inflates_and_round_trips() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let count = |dir: &Path, suffix: &str| {
        let Ok(entries) = std::fs::read_dir(dir) else {
            panic!("{} must list", dir.display());
        };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.to_string_lossy().ends_with(suffix))
            .collect();
        paths.sort();
        paths
    };
    if crate_dir.join("recipes").is_dir() && !crate_dir.join("src/languages").exists() {
        let recipes = tensor_syntax::store::recipes();
        assert_ne!(recipes.len(), 0);
        assert_eq!(recipes.len(), count(&crate_dir.join("recipes"), ".recipe").len());
        for recipe in recipes {
            let raw = shipped_files::shipped_file_bytes(&recipe.name, None);
            assert!(raw.starts_with(b"TALANG\0\0"), "{}", recipe.name);
            assert_eq!(
                inflate_gzip(&compress_gzip(&raw)),
                Some(raw),
                "{}",
                recipe.name
            );
        }
        return;
    }
    let images = count(&crate_dir.join("src/languages"), ".tlang.gz");
    assert_eq!(
        images.len(),
        count(&crate_dir.join("../../recipes"), ".recipe").len()
    );
    for path in images {
        let Ok(packed) = std::fs::read(&path) else {
            panic!("{} must read", path.display());
        };
        let Some(raw) = inflate_gzip(&packed) else {
            panic!("{} must inflate", path.display());
        };
        assert!(raw.starts_with(b"TALANG\0\0"), "{}", path.display());
        assert_eq!(
            inflate_gzip(&compress_gzip(&raw)),
            Some(raw),
            "{}",
            path.display()
        );
    }
}

#[test]
fn length_symbol_284_refuses_its_unlisted_length_258() {
    let mut stream = Stream::default();
    stream.put(3, 3).literal(b'A').code(0xc4, 8).put(31, 5).code(0, 5).code(0, 7);
    assert!(inflate_gzip(&member(&stream.bytes, &[b'A'; 259])).is_none());
}

#[test]
fn incompressible_input_never_costs_more_than_a_stored_block() {
    let raw: Vec<u8> = (144..=204).step_by(2).collect();
    assert!(compress_gzip(&raw).len() <= 18 + 5 + raw.len());
}
