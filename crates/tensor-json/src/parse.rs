//! Strict RFC 8259 iterative JSON parser with upfront resource bounds.

use crate::value::{Map, Number, Value};
use crate::{Error, ErrorKind, Limits};

/// Parse a JSON document from UTF-8 text using default [`Limits`].
///
/// # Errors
/// Returns [`Error`] on syntax violations or resource-limit refusals.
pub fn from_str(input: &str) -> Result<Value, Error> {
    from_str_with_limits(input, Limits::default())
}

/// Parse a JSON document from UTF-8 text enforcing `limits`.
///
/// # Errors
/// Returns [`Error`] on syntax violations or resource-limit refusals.
pub fn from_str_with_limits(input: &str, limits: Limits) -> Result<Value, Error> {
    if input.len() > limits.max_bytes {
        return Err(Error::raw(
            ErrorKind::MaxBytes,
            limits.max_bytes,
            format!("input exceeds max_bytes limit ({})", limits.max_bytes),
        ));
    }
    let mut parser = Parser {
        input,
        bytes: input.as_bytes(),
        pos: 0,
        values: 0,
        limits,
    };
    parser.skip_ws();
    let value = parser.parse_root()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(parser.err(
            ErrorKind::TrailingCharacters,
            "trailing characters after JSON value",
        ));
    }
    Ok(value)
}

/// Parse a JSON document from bytes using default [`Limits`].
///
/// # Errors
/// Returns [`Error`] if `bytes` exceed limits, are invalid UTF-8, or contain malformed JSON.
pub fn from_slice(bytes: &[u8]) -> Result<Value, Error> {
    from_slice_with_limits(bytes, Limits::default())
}

/// Parse a JSON document from bytes enforcing `limits`.
///
/// # Errors
/// Returns [`Error`] if `bytes` exceed limits, are invalid UTF-8, or contain malformed JSON.
pub fn from_slice_with_limits(bytes: &[u8], limits: Limits) -> Result<Value, Error> {
    if bytes.len() > limits.max_bytes {
        return Err(Error::raw(
            ErrorKind::MaxBytes,
            limits.max_bytes,
            format!("input exceeds max_bytes limit ({})", limits.max_bytes),
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| {
        Error::from_bytes(ErrorKind::InvalidUtf8, bytes, e.valid_up_to(), "invalid UTF-8")
    })?;
    from_str_with_limits(text, limits)
}

enum Frame {
    Array(Vec<Value>),
    Object { map: Map, key: String },
}

struct Parser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    values: usize,
    limits: Limits,
}

impl Parser<'_> {
    fn err(&self, kind: ErrorKind, message: impl Into<Box<str>>) -> Error {
        Error::new(kind, self.input, self.pos, message)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(byte) = self.peek() {
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn charge_value(&mut self) -> Result<(), Error> {
        let next = self.values.saturating_add(1);
        if next > self.limits.max_values {
            return Err(self.err(
                ErrorKind::MaxValues,
                format!("value count exceeds max_values limit ({})", self.limits.max_values),
            ));
        }
        self.values = next;
        Ok(())
    }

    fn enter_container(&self, current_depth: usize) -> Result<(), Error> {
        let next = current_depth.saturating_add(1);
        if next > self.limits.max_depth {
            return Err(self.err(
                ErrorKind::MaxDepth,
                format!("nesting depth exceeds max_depth limit ({})", self.limits.max_depth),
            ));
        }
        Ok(())
    }

    fn expect_literal(&mut self, literal: &[u8], value: Value) -> Result<Value, Error> {
        let rest = &self.bytes[self.pos..];
        if rest.starts_with(literal) {
            self.pos += literal.len();
            Ok(value)
        } else if literal.starts_with(rest) {
            Err(self.err(ErrorKind::UnexpectedEof, "unexpected end of input"))
        } else {
            Err(self.err(ErrorKind::Syntax, "invalid literal"))
        }
    }

    fn parse_object_key(&mut self) -> Result<String, Error> {
        match self.peek() {
            Some(b'"') => {}
            None => return Err(self.err(ErrorKind::UnexpectedEof, "unterminated object")),
            Some(_) => return Err(self.err(ErrorKind::Syntax, "expected string key in object")),
        }
        let key = self.parse_string()?;
        self.skip_ws();
        match self.peek() {
            Some(b':') => {
                self.pos += 1;
                self.skip_ws();
                Ok(key)
            }
            None => Err(self.err(ErrorKind::UnexpectedEof, "expected ':' after object key")),
            Some(_) => Err(self.err(ErrorKind::Syntax, "expected ':' after object key")),
        }
    }

    fn unwind_frames(
        &mut self,
        frames: &mut Vec<Frame>,
        mut completed: Value,
    ) -> Result<Option<Value>, Error> {
        loop {
            match frames.last_mut() {
                Some(Frame::Array(items)) => {
                    items.push(completed);
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => {
                            self.pos += 1;
                            self.skip_ws();
                            return Ok(None);
                        }
                        Some(b']') => {
                            self.pos += 1;
                            let Some(Frame::Array(items)) = frames.pop() else {
                                unreachable!("frame matched as Array");
                            };
                            completed = Value::Array(items);
                        }
                        Some(_) => {
                            return Err(
                                self.err(ErrorKind::Syntax, "expected ',' or ']' in array")
                            );
                        }
                        None => {
                            return Err(
                                self.err(ErrorKind::UnexpectedEof, "unterminated array")
                            );
                        }
                    }
                }
                Some(Frame::Object { map, key }) => {
                    let finished_key = std::mem::take(key);
                    map.insert(finished_key, completed);
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => {
                            self.pos += 1;
                            self.skip_ws();
                            *key = self.parse_object_key()?;
                            return Ok(None);
                        }
                        Some(b'}') => {
                            self.pos += 1;
                            let Some(Frame::Object { map, .. }) = frames.pop() else {
                                unreachable!("frame matched as Object");
                            };
                            completed = Value::Object(map);
                        }
                        Some(_) => {
                            return Err(
                                self.err(ErrorKind::Syntax, "expected ',' or '}' in object")
                            );
                        }
                        None => {
                            return Err(
                                self.err(ErrorKind::UnexpectedEof, "unterminated object")
                            );
                        }
                    }
                }
                None => return Ok(Some(completed)),
            }
        }
    }

    fn parse_root(&mut self) -> Result<Value, Error> {
        let mut frames: Vec<Frame> = Vec::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.err(ErrorKind::UnexpectedEof, "unexpected end of input"));
            };
            self.charge_value()?;
            let completed = match byte {
                b'n' => self.expect_literal(b"null", Value::Null)?,
                b't' => self.expect_literal(b"true", Value::Bool(true))?,
                b'f' => self.expect_literal(b"false", Value::Bool(false))?,
                b'"' => Value::String(self.parse_string()?),
                b'-' | b'0'..=b'9' => Value::Number(self.parse_number()?),
                b'[' => {
                    self.enter_container(frames.len())?;
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        Value::Array(Vec::new())
                    } else {
                        frames.push(Frame::Array(Vec::new()));
                        continue;
                    }
                }
                b'{' => {
                    self.enter_container(frames.len())?;
                    self.pos += 1;
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        Value::Object(Map::new())
                    } else {
                        let key = self.parse_object_key()?;
                        frames.push(Frame::Object {
                            map: Map::new(),
                            key,
                        });
                        continue;
                    }
                }
                _ => {
                    return Err(self.err(ErrorKind::Syntax, format!("unexpected byte 0x{byte:02x}")));
                }
            };
            if let Some(root) = self.unwind_frames(&mut frames, completed)? {
                return Ok(root);
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, Error> {
        self.pos += 1; // opening '"'
        let mut chunk_start = self.pos;
        let mut out: Option<String> = None;
        while let Some(&byte) = self.bytes.get(self.pos) {
            if byte == b'"' {
                let slice = &self.input[chunk_start..self.pos];
                self.pos += 1;
                return Ok(match out {
                    Some(mut buf) => {
                        buf.push_str(slice);
                        buf
                    }
                    None => slice.to_owned(),
                });
            }
            if byte == b'\\' {
                let buf = out.get_or_insert_with(String::new);
                buf.push_str(&self.input[chunk_start..self.pos]);
                self.pos += 1;
                let ch = self.parse_escape()?;
                buf.push(ch);
                chunk_start = self.pos;
                continue;
            }
            if byte < 0x20 {
                return Err(self.err(
                    ErrorKind::Syntax,
                    format!("unescaped control character 0x{byte:02x} in string"),
                ));
            }
            self.pos += 1;
        }
        Err(self.err(ErrorKind::UnexpectedEof, "unterminated string"))
    }

    fn parse_escape(&mut self) -> Result<char, Error> {
        let Some(esc) = self.peek() else {
            return Err(self.err(ErrorKind::UnexpectedEof, "unterminated escape sequence"));
        };
        match esc {
            b'"' => {
                self.pos += 1;
                Ok('"')
            }
            b'\\' => {
                self.pos += 1;
                Ok('\\')
            }
            b'/' => {
                self.pos += 1;
                Ok('/')
            }
            b'b' => {
                self.pos += 1;
                Ok('\u{0008}')
            }
            b'f' => {
                self.pos += 1;
                Ok('\u{000C}')
            }
            b'n' => {
                self.pos += 1;
                Ok('\n')
            }
            b'r' => {
                self.pos += 1;
                Ok('\r')
            }
            b't' => {
                self.pos += 1;
                Ok('\t')
            }
            b'u' => {
                self.pos += 1;
                self.parse_unicode_escape()
            }
            _ => {
                let message = if esc.is_ascii_graphic() {
                    format!("invalid escape '\\{}'", char::from(esc))
                } else {
                    format!("invalid escape byte 0x{esc:02x}")
                };
                Err(self.err(ErrorKind::InvalidEscape, message))
            }
        }
    }

    fn parse_unicode_escape(&mut self) -> Result<char, Error> {
        let unit_pos = self.pos;
        let unit = self.parse_hex4()?;
        if (0xD800..=0xDBFF).contains(&unit) {
            if !self.bytes[self.pos..].starts_with(b"\\u") {
                return Err(self.err(ErrorKind::InvalidEscape, "lone high surrogate in string"));
            }
            self.pos += 2;
            let low_pos = self.pos;
            let low = self.parse_hex4()?;
            if !(0xDC00..=0xDFFF).contains(&low) {
                return Err(Error::new(
                    ErrorKind::InvalidEscape,
                    self.input,
                    low_pos,
                    "invalid low surrogate in string",
                ));
            }
            let code = 0x10000 + ((u32::from(unit - 0xD800)) << 10) + u32::from(low - 0xDC00);
            char::from_u32(code)
                .ok_or_else(|| self.err(ErrorKind::InvalidEscape, "invalid Unicode scalar value"))
        } else if (0xDC00..=0xDFFF).contains(&unit) {
            Err(Error::new(
                ErrorKind::InvalidEscape,
                self.input,
                unit_pos,
                "lone low surrogate in string",
            ))
        } else {
            char::from_u32(u32::from(unit))
                .ok_or_else(|| self.err(ErrorKind::InvalidEscape, "invalid Unicode scalar value"))
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, Error> {
        let Some(slice) = self
            .pos
            .checked_add(4)
            .and_then(|end| self.bytes.get(self.pos..end))
        else {
            return Err(self.err(ErrorKind::InvalidEscape, "truncated \\u escape"));
        };
        let mut value = 0_u16;
        for (i, &byte) in slice.iter().enumerate() {
            let digit = match byte {
                b'0'..=b'9' => u16::from(byte - b'0'),
                b'a'..=b'f' => u16::from(byte - b'a') + 10,
                b'A'..=b'F' => u16::from(byte - b'A') + 10,
                _ => {
                    return Err(Error::new(
                        ErrorKind::InvalidEscape,
                        self.input,
                        self.pos + i,
                        "invalid hex digit in \\u",
                    ));
                }
            };
            value = (value << 4) | digit;
        }
        self.pos += 4;
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<Number, Error> {
        let start = self.pos;
        let negative = self.peek() == Some(b'-');
        if negative {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => {
                self.pos += 1;
                if self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    return Err(self.err(ErrorKind::InvalidNumber, "leading zero in number"));
                }
            }
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.err(ErrorKind::InvalidNumber, "expected digit in number")),
        }

        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(self.err(ErrorKind::InvalidNumber, "expected digit after '.'"));
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return Err(self.err(ErrorKind::InvalidNumber, "expected digit in exponent"));
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }

        let raw = &self.input[start..self.pos];
        if !is_float {
            if negative {
                if raw == "-0" {
                    return Number::from_f64(-0.0)
                        .ok_or_else(|| self.err(ErrorKind::InvalidNumber, "invalid -0"));
                }
                if let Ok(int) = raw.parse::<i64>() {
                    return Ok(Number::from_i64(int));
                }
            } else if let Ok(int) = raw.parse::<u64>() {
                return Ok(Number::from_u64(int));
            }
        }
        let float = raw
            .parse::<f64>()
            .map_err(|_| self.err(ErrorKind::InvalidNumber, "invalid floating-point literal"))?;
        Number::from_f64(float).ok_or_else(|| {
            Error::new(
                ErrorKind::NumberOutOfRange,
                self.input,
                start,
                "number out of f64 range",
            )
        })
    }
}
