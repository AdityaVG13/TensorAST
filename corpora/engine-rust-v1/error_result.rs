use std::{fs, io, path::Path};
pub fn read_limit(path: &Path) -> io::Result<usize> {
    let text = fs::read_to_string(path)?;
    let value = text.trim().parse().map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(value)
}
