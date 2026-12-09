//! Single-member gzip (RFC 1952) unwrapping around a raw DEFLATE stream.
//! Shared by the runtime loader and the build script (`#[path]`), so shipped
//! and caller-supplied language files inflate identically.

/// Whether `bytes` start with the gzip magic.
pub(crate) fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b])
}

/// Inflate a gzip member; `None` for anything malformed.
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
    miniz_oxide::inflate::decompress_to_vec(&bytes[i..end]).ok()
}
