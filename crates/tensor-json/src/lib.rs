//! Dependency-free, bounded, order-preserving RFC 8259 JSON.
//!
//! Objects preserve source insertion order and overwrite duplicate keys in
//! place at their first-seen position, so grammar declaration tables keep
//! deterministic ordering without `indexmap` or `serde_json`.

#![forbid(unsafe_code)]

mod parse;
mod value;
mod write;

pub use parse::{from_slice, from_slice_with_limits, from_str, from_str_with_limits};
pub use value::{Index, Map, MapIter, MapIterMut, Number, ToValue, Value};
pub use write::{to_string, to_vec, write_fmt, write_string};

use std::fmt;

/// Bounds enforced directly inside parsing before allocating child containers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Maximum accepted input size in bytes.
    pub max_bytes: usize,
    /// Maximum container nesting depth (`[` and `{`).
    pub max_depth: usize,
    /// Maximum total parsed values (scalars, arrays, and objects combined).
    pub max_values: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_depth: 128,
            max_values: 4_000_000,
        }
    }
}

impl Limits {
    /// Limits that effectively disable byte, depth, and value ceilings.
    #[must_use]
    pub const fn unlimited() -> Self {
        Self {
            max_bytes: usize::MAX,
            max_depth: usize::MAX,
            max_values: usize::MAX,
        }
    }
}

/// Classification of a JSON parse failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Input exceeded [`Limits::max_bytes`].
    MaxBytes,
    /// Container nesting exceeded [`Limits::max_depth`].
    MaxDepth,
    /// Value count exceeded [`Limits::max_values`].
    MaxValues,
    /// Input bytes were not valid UTF-8.
    InvalidUtf8,
    /// General RFC 8259 syntax violation.
    Syntax,
    /// Input ended before the value finished.
    UnexpectedEof,
    /// Non-whitespace characters followed the root value.
    TrailingCharacters,
    /// Invalid or lone-surrogate string escape sequence.
    InvalidEscape,
    /// Malformed numeric literal.
    InvalidNumber,
    /// Numeric literal overflowed finite `f64` representation.
    NumberOutOfRange,
}

/// Structured JSON parse error with lazy line/column coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    offset: usize,
    line: usize,
    column: usize,
    message: Box<str>,
}

impl Error {
    pub(crate) fn new(
        kind: ErrorKind,
        input: &str,
        offset: usize,
        message: impl Into<Box<str>>,
    ) -> Self {
        let clamped = offset.min(input.len());
        let mut line = 1_usize;
        let mut column = 1_usize;
        for byte in input.as_bytes().iter().take(clamped) {
            if *byte == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        Self {
            kind,
            offset: clamped,
            line,
            column,
            message: message.into(),
        }
    }

    pub(crate) fn from_bytes(
        kind: ErrorKind,
        bytes: &[u8],
        offset: usize,
        message: impl Into<Box<str>>,
    ) -> Self {
        let clamped = offset.min(bytes.len());
        let mut line = 1_usize;
        let mut column = 1_usize;
        for byte in bytes.iter().take(clamped) {
            if *byte == b'\n' {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        Self {
            kind,
            offset: clamped,
            line,
            column,
            message: message.into(),
        }
    }

    pub(crate) fn raw(kind: ErrorKind, offset: usize, message: impl Into<Box<str>>) -> Self {
        Self {
            kind,
            offset,
            line: 1,
            column: offset.saturating_add(1),
            message: message.into(),
        }
    }

    /// Error classification.
    #[must_use]
    pub const fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Byte offset where parsing stopped.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// 1-based line number of [`Self::offset`].
    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    /// 1-based byte column within [`Self::line`].
    #[must_use]
    pub const fn column(&self) -> usize {
        self.column
    }

    /// Human-readable reason.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} at line {} column {}",
            self.message, self.line, self.column
        )
    }
}

impl std::error::Error for Error {}

/// Construct a [`Value`] from JSON-like syntax without proc-macros.
#[macro_export]
macro_rules! json {
    ($($json:tt)+) => {
        $crate::__json_internal!($($json)+)
    };
}

/// Implementation helper for [`json!`].
#[doc(hidden)]
#[macro_export]
macro_rules! __json_internal {
    (@array [$($elems:expr,)*]) => {
        ::std::vec![$($elems,)*]
    };
    (@array [$($elems:expr),*]) => {
        ::std::vec![$($elems),*]
    };
    (@array [$($elems:expr,)*] null , $($rest:tt)*) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!(null),] $($rest)*)
    };
    (@array [$($elems:expr,)*] null) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!(null)])
    };
    (@array [$($elems:expr,)*] true , $($rest:tt)*) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!(true),] $($rest)*)
    };
    (@array [$($elems:expr,)*] true) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!(true)])
    };
    (@array [$($elems:expr,)*] false , $($rest:tt)*) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!(false),] $($rest)*)
    };
    (@array [$($elems:expr,)*] false) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!(false)])
    };
    (@array [$($elems:expr,)*] [$($array:tt)*] , $($rest:tt)*) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!([$($array)*]),] $($rest)*)
    };
    (@array [$($elems:expr,)*] [$($array:tt)*]) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!([$($array)*])])
    };
    (@array [$($elems:expr,)*] {$($map:tt)*} , $($rest:tt)*) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!({$($map)*}),] $($rest)*)
    };
    (@array [$($elems:expr,)*] {$($map:tt)*}) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!({$($map)*})])
    };
    (@array [$($elems:expr,)*] $next:expr , $($rest:tt)*) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!($next),] $($rest)*)
    };
    (@array [$($elems:expr,)*] $last:expr) => {
        $crate::__json_internal!(@array [$($elems,)* $crate::__json_internal!($last)])
    };
    (@array [$($elems:expr,)*] $unexpected:tt $($rest:tt)*) => {
        ::std::compile_error!("unexpected token in json! array")
    };

    (@object $object:ident () () ()) => {};
    (@object $object:ident [$($key:tt)+] ($value:expr) , $($rest:tt)*) => {
        let _ = $object.insert(($($key)+).into(), $value);
        $crate::__json_internal!(@object $object () ($($rest)*) ($($rest)*));
    };
    (@object $object:ident [$($key:tt)+] ($value:expr)) => {
        let _ = $object.insert(($($key)+).into(), $value);
    };
    (@object $object:ident [$($key:tt)+] (: null , $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!(null)) , $($rest)*);
    };
    (@object $object:ident [$($key:tt)+] (: null) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!(null)));
    };
    (@object $object:ident [$($key:tt)+] (: true , $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!(true)) , $($rest)*);
    };
    (@object $object:ident [$($key:tt)+] (: true) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!(true)));
    };
    (@object $object:ident [$($key:tt)+] (: false , $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!(false)) , $($rest)*);
    };
    (@object $object:ident [$($key:tt)+] (: false) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!(false)));
    };
    (@object $object:ident [$($key:tt)+] (: [$($array:tt)*] , $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!([$($array)*])) , $($rest)*);
    };
    (@object $object:ident [$($key:tt)+] (: [$($array:tt)*]) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!([$($array)*])));
    };
    (@object $object:ident [$($key:tt)+] (: {$($map:tt)*} , $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!({$($map)*})) , $($rest)*);
    };
    (@object $object:ident [$($key:tt)+] (: {$($map:tt)*}) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!({$($map)*})));
    };
    (@object $object:ident [$($key:tt)+] (: $value:expr , $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!($value)) , $($rest)*);
    };
    (@object $object:ident [$($key:tt)+] (: $value:expr) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] ($crate::__json_internal!($value)));
    };
    (@object $object:ident [$($key:tt)+] (:) $copy:tt) => {
        ::std::compile_error!("expected value after ':' in json! object")
    };
    (@object $object:ident [$($key:tt)+] () $copy:tt) => {
        ::std::compile_error!("expected ':' after key in json! object")
    };
    (@object $object:ident () (: $($rest:tt)*) (: $($copy:tt)*)) => {
        ::std::compile_error!("expected key before ':' in json! object")
    };
    (@object $object:ident ($($key:tt)+) (: $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object [$($key)+] (: $($rest)*) (: $($rest)*));
    };
    (@object $object:ident ($($key:tt)+) () $copy:tt) => {
        ::std::compile_error!("expected ':' after key in json! object")
    };
    (@object $object:ident ($($key:tt)*) ($tt:tt $($rest:tt)*) $copy:tt) => {
        $crate::__json_internal!(@object $object ($($key)* $tt) ($($rest)*) ($($rest)*));
    };

    (null) => {
        $crate::Value::Null
    };
    (true) => {
        $crate::Value::Bool(true)
    };
    (false) => {
        $crate::Value::Bool(false)
    };
    ([]) => {
        $crate::Value::Array(::std::vec::Vec::new())
    };
    ([ $($tt:tt)+ ]) => {
        $crate::Value::Array($crate::__json_internal!(@array [] $($tt)+))
    };
    ({}) => {
        $crate::Value::Object($crate::Map::new())
    };
    ({ $($tt:tt)+ }) => {
        $crate::Value::Object({
            let mut object = $crate::Map::new();
            $crate::__json_internal!(@object object () ($($tt)+) ($($tt)+));
            object
        })
    };
    ($other:expr) => {
        $crate::ToValue::to_value(&$other)
    };
}
