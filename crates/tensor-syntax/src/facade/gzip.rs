//! Single-member gzip (RFC 1952) unwrapping around a raw DEFLATE stream.
//! Shared by the runtime loader and the build script (`#[path]`), so shipped
//! and caller-supplied language files inflate identically.

/// Whether `bytes` start with the gzip magic.
pub(crate) fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// DEFLATE cannot expand beyond this ratio, so a larger declared size is malformed.
const MAX_DEFLATE_RATIO: usize = 1032;

/// Inflate a gzip member into exactly its trailer-declared size (one
/// allocation, no growth slack); `None` for anything malformed, including a
/// stream that disagrees with its `ISIZE` trailer.
pub(crate) fn inflate_gzip(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 18 || !is_gzip(bytes) || bytes[2] != 8 {
        return None;
    }
    let flags = bytes[3];
    let mut i = 10usize;
    if flags & 4 != 0 {
        let xlen = u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?) as usize;
        i = i.checked_add(2)?.checked_add(xlen)?;
    }
    if flags & 8 != 0 {
        while *bytes.get(i)? != 0 {
            i += 1;
        }
        i += 1;
    }
    if flags & 16 != 0 {
        while *bytes.get(i)? != 0 {
            i += 1;
        }
        i += 1;
    }
    if flags & 2 != 0 {
        i = i.checked_add(2)?;
    }
    let end = bytes.len().checked_sub(8)?;
    if i > end {
        return None;
    }
    let body = &bytes[i..end];
    let declared = u32::from_le_bytes(bytes[end + 4..].try_into().ok()?);
    let size = usize::try_from(declared).ok()?;
    if size > body.len().saturating_mul(MAX_DEFLATE_RATIO) {
        return None;
    }
    let mut payload = vec![0u8; size];
    let written = miniz_oxide::inflate::decompress_slice_iter_to_slice(
        &mut payload,
        std::iter::once(body),
        false,
        true,
    )
    .ok()?;
    (written == size).then_some(payload)
}

/// Standard ISO 3309 / IEEE 802.3 CRC-32 lookup table (reflected polynomial `0xedb8_8320`).
#[allow(dead_code)]
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0u8;
    loop {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i as usize] = crc;
        if i == u8::MAX {
            break;
        }
        i += 1;
    }
    table
};

/// Compute the IEEE 802.3 CRC-32 checksum used by RFC 1952 gzip trailers.
#[allow(dead_code)]
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &byte in bytes {
        let index = usize::from(crc.to_le_bytes()[0] ^ byte);
        crc = CRC32_TABLE[index] ^ (crc >> 8);
    }
    !crc
}

/// Compress `payload` into a deterministic single-member RFC 1952 gzip stream
/// (`MTIME = 0`, `OS = Unix`). Used by `build.rs` when `embed-compressed`
/// resolves an uncompressed `.tlang` file from a store or directory.
#[allow(dead_code)]
pub(crate) fn compress_gzip(payload: &[u8]) -> Vec<u8> {
    let deflated = miniz_oxide::deflate::compress_to_vec(payload, 6);
    let mut out = Vec::with_capacity(10 + deflated.len() + 8);
    // RFC 1952 header: ID1, ID2, CM=deflate, FLG=0, MTIME=0 (deterministic), XFL=0, OS=Unix.
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0x03]);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&crc32(payload).to_le_bytes());
    let isize_mod32 = u32::try_from(payload.len() & 0xffff_ffff).unwrap_or(0);
    out.extend_from_slice(&isize_mod32.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::{compress_gzip, crc32, inflate_gzip, is_gzip};

    #[test]
    fn crc32_matches_iso_3309_check_vector() {
        assert_eq!(crc32(b""), 0x0000_0000);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn compress_gzip_round_trips_deterministically() {
        for sample in [
            &b""[..],
            &b"TALANG\0\0hello world"[..],
            &b"repeated repeated repeated repeated repeated"[..],
        ] {
            let first = compress_gzip(sample);
            let second = compress_gzip(sample);
            assert_eq!(first, second, "gzip output must be deterministic");
            assert!(is_gzip(&first));
            assert_eq!(inflate_gzip(&first).as_deref(), Some(sample));
        }
        assert!(inflate_gzip(&[0x1f, 0x8b, 0x08]).is_none());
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
}
