//! LSP wire framing, URI conversion, and UTF-8/16/32 position mapping.

use crate::{AdapterError, ReadyNotification};
use serde_json::Value;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum PositionEncoding {
    Utf8,
    Utf16,
    Utf32,
}

impl PositionEncoding {
    pub(crate) fn negotiate(initialize: &Value) -> Result<Self, AdapterError> {
        match initialize
            .pointer("/capabilities/positionEncoding")
            .and_then(Value::as_str)
        {
            None | Some("utf-16") => Ok(Self::Utf16),
            Some("utf-8") => Ok(Self::Utf8),
            Some("utf-32") => Ok(Self::Utf32),
            Some(other) => Err(AdapterError::new(format!(
                "unsupported position encoding: {other}"
            ))),
        }
    }
}

/// Precomputed line start byte offsets for repeated coordinate conversions in one file.
pub(crate) struct LineIndex<'a> {
    source: &'a str,
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub(crate) fn new(source: &'a str) -> Self {
        let mut starts = vec![0];
        for (index, byte) in source.bytes().enumerate() {
            if byte == b'\n' {
                starts.push(index + 1);
            }
        }
        Self { source, starts }
    }

    pub(crate) fn offset_to_position(
        &self,
        offset: usize,
        encoding: PositionEncoding,
    ) -> Result<(u32, u32), AdapterError> {
        if offset > self.source.len() || !self.source.is_char_boundary(offset) {
            return Err(AdapterError::new(
                "source offset is not a character boundary",
            ));
        }
        let line = self
            .starts
            .partition_point(|start| *start <= offset)
            .saturating_sub(1);
        let prefix = self
            .source
            .get(self.starts[line]..offset)
            .ok_or_else(|| AdapterError::new("source offset is outside its line"))?;
        let character = match encoding {
            PositionEncoding::Utf8 => prefix.len(),
            PositionEncoding::Utf16 => prefix.encode_utf16().count(),
            PositionEncoding::Utf32 => prefix.chars().count(),
        };
        Ok((
            u32::try_from(line).map_err(|_| AdapterError::new("line exceeds LSP coordinates"))?,
            u32::try_from(character)
                .map_err(|_| AdapterError::new("character exceeds LSP coordinates"))?,
        ))
    }

    pub(crate) fn position_to_offset(
        &self,
        position: (u32, u32),
        encoding: PositionEncoding,
    ) -> Option<usize> {
        let line = usize::try_from(position.0).ok()?;
        let start = *self.starts.get(line)?;
        let end = self
            .starts
            .get(line + 1)
            .copied()
            .map_or(self.source.len(), |next| next - 1);
        let text = self.source.get(start..end)?;
        let target_units = usize::try_from(position.1).ok()?;
        let mut units = 0_usize;
        for (index, character) in text.char_indices() {
            if units == target_units {
                return Some(start + index);
            }
            units += match encoding {
                PositionEncoding::Utf8 => character.len_utf8(),
                PositionEncoding::Utf16 => character.len_utf16(),
                PositionEncoding::Utf32 => 1,
            };
        }
        (units == target_units).then_some(start + text.len())
    }
}

pub(crate) fn merge_objects(base: &mut Value, extra: &Value) -> Result<(), AdapterError> {
    let target = base
        .as_object_mut()
        .ok_or_else(|| AdapterError::new("standard capabilities must be an object"))?;
    let extra = extra
        .as_object()
        .ok_or_else(|| AdapterError::new("provider capabilities must be an object"))?;
    for (key, value) in extra {
        if let Some(existing) = target.get_mut(key)
            && existing.is_object()
            && value.is_object()
        {
            merge_objects(existing, value)?;
        } else {
            target.insert(key.clone(), value.clone());
        }
    }
    Ok(())
}

pub(crate) fn ready_notification(value: &Value) -> Result<ReadyNotification, AdapterError> {
    let object = value
        .as_object()
        .ok_or_else(|| AdapterError::new("readyNotification must be an object"))?;
    let pointer = required_text(object.get("valuePointer"), "readyNotification.valuePointer")?;
    if !pointer.is_empty() && !pointer.starts_with('/') {
        return Err(AdapterError::new(
            "readyNotification.valuePointer must be a JSON pointer",
        ));
    }
    Ok(ReadyNotification {
        method: required_text(object.get("method"), "readyNotification.method")?,
        value_pointer: pointer,
        expected: object
            .get("expected")
            .cloned()
            .ok_or_else(|| AdapterError::new("readyNotification.expected is required"))?,
    })
}

pub(crate) fn required_text(
    value: Option<&Value>,
    field: &str,
) -> Result<Box<str>, AdapterError> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(Into::into)
        .ok_or_else(|| AdapterError::new(format!("provider {field} must be a nonempty string")))
}

pub(crate) fn canonical(path: &Path) -> Result<PathBuf, AdapterError> {
    std::fs::canonicalize(path)
        .map_err(|error| AdapterError::new(format!("canonicalize {}: {error}", path.display())))
}

/// Canonicalize `path`, or if its leaf/tail does not yet exist on disk,
/// canonicalize the nearest existing ancestor (detected via `symlink_metadata`
/// so dangling symlinks are never bypassed) and re-append the remaining tail.
fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf, AdapterError> {
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(AdapterError::new("path contains parent traversal"));
    }
    if path.symlink_metadata().is_ok() {
        return canonical(path);
    }
    let mut existing = path;
    let mut tail = Vec::new();
    while existing.symlink_metadata().is_err() {
        let Some(name) = existing.file_name() else {
            return Err(AdapterError::new(format!(
                "path has no existing ancestor: {}",
                path.display()
            )));
        };
        tail.push(name.to_os_string());
        existing = existing.parent().ok_or_else(|| {
            AdapterError::new(format!("path has no existing ancestor: {}", path.display()))
        })?;
    }
    let mut resolved = canonical(existing)?;
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

/// Resolve a workspace-relative path inside canonical `project` without
/// requiring the file to exist on disk (for unsaved in-memory buffers), while
/// rejecting path traversal and symlink escapes outside `project`.
pub(crate) fn resolve_workspace_file(project: &Path, relative: &str) -> Result<PathBuf, AdapterError> {
    if relative.is_empty() {
        return Err(AdapterError::new("workspace path must be nonempty"));
    }
    let mut joined = project.to_path_buf();
    let mut count = 0_usize;
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => {
                joined.push(part);
                count += 1;
            }
            _ => {
                return Err(AdapterError::new(format!(
                    "workspace path must be relative without traversal: {relative}"
                )));
            }
        }
    }
    if count == 0 {
        return Err(AdapterError::new(format!(
            "workspace path must be nonempty: {relative}"
        )));
    }
    let resolved = canonicalize_with_nonexistent_tail(&joined)?;
    if !resolved.starts_with(project) {
        return Err(AdapterError::new(format!(
            "workspace path escapes project root: {relative}"
        )));
    }
    Ok(resolved)
}

pub(crate) fn file_uri(canonical_path: &Path) -> Result<String, AdapterError> {
    let text = canonical_path
        .to_str()
        .ok_or_else(|| AdapterError::new("file URI path is not UTF-8"))?;
    Ok(format_file_uri(text))
}

fn format_file_uri(text: &str) -> String {
    if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        return encode_uri_bytes("file://", unc, false);
    }
    let local = text.strip_prefix(r"\\?\").unwrap_or(text);
    if let Some(unc) = local
        .strip_prefix(r"\\")
        .or_else(|| local.strip_prefix("//"))
    {
        return encode_uri_bytes("file://", unc, false);
    }
    let bytes = local.as_bytes();
    let has_drive = bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || matches!(bytes[2], b'/' | b'\\'));
    let prefix = if local.starts_with('/') {
        "file://"
    } else {
        "file:///"
    };
    encode_uri_bytes(prefix, local, has_drive)
}

fn encode_uri_bytes(prefix: &str, path: &str, preserve_drive_colon: bool) -> String {
    let mut out = String::from(prefix);
    for (index, raw_byte) in path.bytes().enumerate() {
        let byte = if raw_byte == b'\\' { b'/' } else { raw_byte };
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~')
            || (preserve_drive_colon && index == 1 && byte == b':')
        {
            out.push(char::from(byte));
        } else {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    out
}

pub(crate) fn uri_path(uri: &str) -> Result<PathBuf, AdapterError> {
    let path = decode_uri_path(uri)?;
    canonicalize_with_nonexistent_tail(Path::new(&path))
}

pub(crate) fn decode_uri_path(uri: &str) -> Result<String, AdapterError> {
    let encoded = uri
        .strip_prefix("file://")
        .ok_or_else(|| AdapterError::new("definition target is not a file URI"))?;
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = bytes
                .get(index + 1..index + 3)
                .ok_or_else(|| AdapterError::new("truncated file URI escape"))?;
            let hex = std::str::from_utf8(hex)
                .map_err(|_| AdapterError::new("invalid file URI escape"))?;
            decoded.push(
                u8::from_str_radix(hex, 16)
                    .map_err(|_| AdapterError::new("invalid file URI escape"))?,
            );
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    let raw =
        String::from_utf8(decoded).map_err(|_| AdapterError::new("file URI path is not UTF-8"))?;
    let local = raw
        .strip_prefix("localhost")
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(&raw);
    if local.starts_with('/') {
        Ok(strip_drive_leading_slash(local).to_owned())
    } else if local.is_empty() {
        Err(AdapterError::new("file URI path is empty"))
    } else {
        Ok(format!("//{local}"))
    }
}

fn strip_drive_leading_slash(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/')
    {
        &path[1..]
    } else {
        path
    }
}

pub(crate) fn workspace_path(project: &Path, target: &Path) -> Option<String> {
    let relative = target.strip_prefix(project).ok()?.to_str()?;
    Some(relative.replace('\\', "/"))
}

pub(crate) fn source_text<'a>(
    source: &'a str,
    span: &Range<usize>,
    role: &str,
) -> Result<&'a str, AdapterError> {
    if span.start >= span.end {
        return Err(AdapterError::new(format!("{role} span is empty")));
    }
    source
        .get(span.start..span.end)
        .ok_or_else(|| AdapterError::new(format!("{role} span is outside its source")))
}

pub(crate) fn locations(result: &Value) -> Option<&[Value]> {
    match result {
        Value::Array(items) => Some(items.as_slice()),
        Value::Object(_) => Some(std::slice::from_ref(result)),
        _ => None,
    }
}

pub(crate) fn decode_position(value: &Value) -> Option<(u32, u32)> {
    let line = u32::try_from(value.get("line")?.as_u64()?).ok()?;
    let character = u32::try_from(value.get("character")?.as_u64()?).ok()?;
    Some((line, character))
}

pub(crate) fn hover_text(result: &Value) -> Option<String> {
    let contents = result.get("contents")?;
    let texts: Vec<&str> = match contents {
        Value::String(text) => vec![text],
        Value::Object(_) => vec![contents.get("value")?.as_str()?],
        Value::Array(items) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.as_str()),
                Value::Object(_) => item.get("value")?.as_str(),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    Some(texts.join("\n").trim().to_owned())
}

pub(crate) fn bound(text: &str, limit: usize) -> Box<str> {
    if text.len() <= limit {
        return text.into();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unix_and_windows_file_uris() {
        assert_eq!(
            format_file_uri("/work/dev/my proj/lib.rs"),
            "file:///work/dev/my%20proj/lib.rs"
        );
        assert_eq!(
            format_file_uri(r"\\?\C:\work\dev\my proj\src\lib.rs"),
            "file:///C:/work/dev/my%20proj/src/lib.rs"
        );
        assert_eq!(
            format_file_uri(r"\\?\UNC\fileserver\share\src\lib.rs"),
            "file://fileserver/share/src/lib.rs"
        );
    }

    #[test]
    fn decodes_unix_and_windows_file_uris() -> Result<(), AdapterError> {
        assert_eq!(
            decode_uri_path("file:///work/dev/my%20proj/lib.rs")?,
            "/work/dev/my proj/lib.rs"
        );
        assert_eq!(
            decode_uri_path("file:///C:/work/dev/my%20proj/src/lib.rs")?,
            "C:/work/dev/my proj/src/lib.rs"
        );
        assert_eq!(
            decode_uri_path("file:///c%3A/work/dev/lib.rs")?,
            "c:/work/dev/lib.rs"
        );
        assert_eq!(
            decode_uri_path("file://localhost/C:/work/dev/lib.rs")?,
            "C:/work/dev/lib.rs"
        );
        assert_eq!(
            decode_uri_path("file://fileserver/share/src/lib.rs")?,
            "//fileserver/share/src/lib.rs"
        );
        Ok(())
    }

    #[test]
    fn normalizes_workspace_relative_separators() {
        let project = Path::new("repo");
        let target = project.join(r"src\main.rs");
        assert_eq!(workspace_path(project, &target).as_deref(), Some("src/main.rs"));
    }
}
