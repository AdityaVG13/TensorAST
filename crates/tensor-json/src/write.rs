//! Compact canonical RFC 8259 JSON serialization preserving object order.

use crate::value::{MapIter, Value};
use std::fmt;

/// Serialize `value` to compact JSON text.
#[must_use]
pub fn to_string(value: &Value) -> String {
    let mut out = String::new();
    let _ = write_fmt(value, &mut out);
    out
}

/// Serialize `value` to compact UTF-8 JSON bytes.
#[must_use]
pub fn to_vec(value: &Value) -> Vec<u8> {
    to_string(value).into_bytes()
}

/// Write `text` as a quoted, RFC 8259 escaped JSON string into `out`.
pub fn write_string(text: &str, out: &mut String) {
    let _ = write_string_fmt(text, out);
}

fn write_string_fmt(text: &str, out: &mut (impl fmt::Write + ?Sized)) -> fmt::Result {
    out.write_char('"')?;
    let bytes = text.as_bytes();
    let mut chunk_start = 0_usize;
    for (idx, &byte) in bytes.iter().enumerate() {
        let escaped = match byte {
            b'"' => Some("\\\""),
            b'\\' => Some("\\\\"),
            b'\x08' => Some("\\b"),
            b'\x0c' => Some("\\f"),
            b'\n' => Some("\\n"),
            b'\r' => Some("\\r"),
            b'\t' => Some("\\t"),
            0x00..=0x1F => None,
            _ => continue,
        };
        out.write_str(&text[chunk_start..idx])?;
        if let Some(seq) = escaped {
            out.write_str(seq)?;
        } else {
            write!(out, "\\u{byte:04x}")?;
        }
        chunk_start = idx + 1;
    }
    out.write_str(&text[chunk_start..])?;
    out.write_char('"')
}

enum WriteFrame<'a> {
    Array(std::slice::Iter<'a, Value>),
    Object(MapIter<'a>),
}

/// Write `value` as compact canonical JSON into any [`fmt::Write`] sink iteratively.
///
/// # Errors
/// Propagates formatting errors returned by `out`.
pub fn write_fmt(value: &Value, out: &mut (impl fmt::Write + ?Sized)) -> fmt::Result {
    let mut stack: Vec<WriteFrame<'_>> = Vec::new();
    let mut current = value;
    loop {
        match current {
            Value::Null => out.write_str("null")?,
            Value::Bool(true) => out.write_str("true")?,
            Value::Bool(false) => out.write_str("false")?,
            Value::Number(number) => number.write_fmt(out)?,
            Value::String(text) => write_string_fmt(text, out)?,
            Value::Array(items) => {
                out.write_char('[')?;
                let mut iter = items.iter();
                if let Some(first) = iter.next() {
                    stack.push(WriteFrame::Array(iter));
                    current = first;
                    continue;
                }
                out.write_char(']')?;
            }
            Value::Object(map) => {
                out.write_char('{')?;
                let mut iter = map.iter();
                if let Some((key, first)) = iter.next() {
                    write_string_fmt(key, out)?;
                    out.write_char(':')?;
                    stack.push(WriteFrame::Object(iter));
                    current = first;
                    continue;
                }
                out.write_char('}')?;
            }
        }
        loop {
            match stack.last_mut() {
                Some(WriteFrame::Array(iter)) => {
                    if let Some(next) = iter.next() {
                        out.write_char(',')?;
                        current = next;
                        break;
                    }
                    out.write_char(']')?;
                    stack.pop();
                }
                Some(WriteFrame::Object(iter)) => {
                    if let Some((key, next)) = iter.next() {
                        out.write_char(',')?;
                        write_string_fmt(key, out)?;
                        out.write_char(':')?;
                        current = next;
                        break;
                    }
                    out.write_char('}')?;
                    stack.pop();
                }
                None => return Ok(()),
            }
        }
    }
}
