//! A minimal reader for the tarballs recipes name (crates.io `.crate`, npm
//! `.tgz`): ustar headers with their `prefix`, GNU long names (`L`) and pax
//! `path` records (`x`). Only regular files are returned; their bytes are
//! verified against the recipe by the caller, so this reader does not check
//! header checksums.

/// Every regular file in an uncompressed tar archive as `(path, bytes)`.
///
/// # Errors
/// A header or size that runs past the archive.
pub(super) fn members(archive: &[u8]) -> Result<Vec<(String, &[u8])>, &'static str> {
    let mut out = Vec::new();
    let mut at = 0usize;
    let mut long_name: Option<String> = None;
    while at + 512 <= archive.len() {
        let header = &archive[at..at + 512];
        if header.iter().all(|&b| b == 0) {
            break;
        }
        let size = octal(&header[124..136]).ok_or("tar: malformed size field")?;
        let start = at + 512;
        let end = start.checked_add(size).ok_or("tar: size overflow")?;
        let data = archive.get(start..end).ok_or("tar: member runs past the archive")?;
        let typeflag = header[156];
        match typeflag {
            b'L' => long_name = Some(text(data)),
            b'x' => long_name = pax_path(data).or(long_name),
            b'0' | 0 => {
                let name = long_name.take().unwrap_or_else(|| ustar_name(header));
                out.push((name, data));
            }
            _ => long_name = None,
        }
        at = start + size.div_ceil(512) * 512;
    }
    Ok(out)
}

fn ustar_name(header: &[u8]) -> String {
    let name = text(&header[..100]);
    let prefix = if &header[257..262] == b"ustar" {
        text(&header[345..500])
    } else {
        String::new()
    };
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

fn octal(field: &[u8]) -> Option<usize> {
    if field[0] & 0x80 != 0 {
        // GNU base-256 for sizes past 8 GiB; recipe tarballs never need it.
        return None;
    }
    let digits = text(field);
    let digits = digits.trim_matches(|c: char| c == ' ' || c == '\0');
    if digits.is_empty() {
        return Some(0);
    }
    usize::from_str_radix(digits, 8).ok()
}

/// The `path` value of pax extended-header records `"<len> path=<value>\n"`.
fn pax_path(data: &[u8]) -> Option<String> {
    let mut rest = data;
    let mut path = None;
    while !rest.is_empty() {
        let space = rest.iter().position(|&b| b == b' ')?;
        let len: usize = std::str::from_utf8(&rest[..space]).ok()?.parse().ok()?;
        let record = rest.get(space + 1..len)?;
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(value) = record.strip_prefix(b"path=") {
            path = Some(String::from_utf8_lossy(value).into_owned());
        }
        rest = rest.get(len..)?;
    }
    path
}
