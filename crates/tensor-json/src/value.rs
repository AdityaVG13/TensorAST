//! Core JSON value, number, order-preserving object map, and indexing traits.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::{self, Write as _};
use std::ops;

const MAP_INDEX_THRESHOLD: usize = 16;

#[derive(Clone, Copy, Debug)]
enum NumRepr {
    PosInt(u64),
    NegInt(i64),
    Float(f64),
}

/// Finite RFC 8259 numeric value.
#[derive(Clone, Copy)]
pub struct Number(NumRepr);

impl Number {
    /// Construct a number from an unsigned 64-bit integer.
    #[must_use]
    pub const fn from_u64(value: u64) -> Self {
        Self(NumRepr::PosInt(value))
    }

    /// Construct a number from a signed 64-bit integer.
    #[must_use]
    pub const fn from_i64(value: i64) -> Self {
        if value >= 0 {
            Self(NumRepr::PosInt(value.cast_unsigned()))
        } else {
            Self(NumRepr::NegInt(value))
        }
    }

    /// Construct a number from a finite `f64`; returns `None` for `NaN` or infinity.
    #[must_use]
    pub const fn from_f64(value: f64) -> Option<Self> {
        if value.is_finite() {
            Some(Self(NumRepr::Float(value)))
        } else {
            None
        }
    }

    /// Return the value if it is a non-negative integer representable as `u64`.
    #[must_use]
    pub const fn as_u64(self) -> Option<u64> {
        match self.0 {
            NumRepr::PosInt(value) => Some(value),
            NumRepr::NegInt(_) | NumRepr::Float(_) => None,
        }
    }

    /// Return the value if it is an integer representable as `i64`.
    #[must_use]
    pub const fn as_i64(self) -> Option<i64> {
        match self.0 {
            NumRepr::PosInt(value) => {
                if value <= i64::MAX.cast_unsigned() {
                    Some(value.cast_signed())
                } else {
                    None
                }
            }
            NumRepr::NegInt(value) => Some(value),
            NumRepr::Float(_) => None,
        }
    }

    /// Return the value as `f64`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub const fn as_f64(self) -> f64 {
        match self.0 {
            NumRepr::PosInt(value) => value as f64,
            NumRepr::NegInt(value) => value as f64,
            NumRepr::Float(value) => value,
        }
    }

    pub(crate) const fn is_float(self) -> bool {
        matches!(self.0, NumRepr::Float(_))
    }

    pub(crate) fn write_fmt(self, out: &mut (impl fmt::Write + ?Sized)) -> fmt::Result {
        match self.0 {
            NumRepr::PosInt(value) => write!(out, "{value}"),
            NumRepr::NegInt(value) => write!(out, "{value}"),
            NumRepr::Float(value) => {
                let abs = value.abs();
                if abs >= 1e21 || (value != 0.0 && abs < 1e-6) {
                    write!(out, "{value:e}")
                } else {
                    let mut sink = FloatFmt {
                        out,
                        has_dot_or_exp: false,
                    };
                    write!(sink, "{value}")?;
                    if !sink.has_dot_or_exp {
                        sink.out.write_str(".0")?;
                    }
                    Ok(())
                }
            }
        }
    }
}

struct FloatFmt<'a, W: ?Sized> {
    out: &'a mut W,
    has_dot_or_exp: bool,
}

impl<W: fmt::Write + ?Sized> fmt::Write for FloatFmt<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if !self.has_dot_or_exp && s.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
            self.has_dot_or_exp = true;
        }
        self.out.write_str(s)
    }
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        match (self.0, other.0) {
            (NumRepr::PosInt(a), NumRepr::PosInt(b)) => a == b,
            (NumRepr::NegInt(a), NumRepr::NegInt(b)) => a == b,
            (NumRepr::Float(a), NumRepr::Float(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Number {}

impl fmt::Debug for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Number({self})")
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_fmt(f)
    }
}

/// Order-preserving JSON object.
///
/// Small objects (`<= 16` entries) scan linearly with zero hash-map allocation;
/// larger objects build an index lazily for O(1) lookup and in-place duplicate
/// key replacement. Equality is order-independent per RFC 8259.
#[derive(Default)]
pub struct Map {
    entries: Vec<(String, Value)>,
    // Boxed so that small objects, and every `Value`, stay compact.
    #[allow(clippy::box_collection)]
    index: Option<Box<HashMap<String, usize>>>,
}

impl Map {
    /// Create an empty map.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: None,
        }
    }

    /// Create an empty map with room for at least `capacity` entries.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let index =
            (capacity > MAP_INDEX_THRESHOLD).then(|| Box::new(HashMap::with_capacity(capacity)));
        Self {
            entries: Vec::with_capacity(capacity),
            index,
        }
    }

    /// Number of entries in the map.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map contains no entries.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove all entries.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.index = None;
    }

    pub(crate) fn get_or_insert_null(&mut self, key: &str) -> &mut Value {
        if let Some(pos) = self.position(key) {
            return &mut self.entries[pos].1;
        }
        let pos = self.entries.len();
        self.entries.push((key.to_owned(), Value::Null));
        if let Some(index) = &mut self.index {
            index.insert(self.entries[pos].0.clone(), pos);
        } else {
            self.ensure_index();
        }
        &mut self.entries[pos].1
    }

    pub(crate) fn drain_nested_into(&mut self, stack: &mut Vec<Value>) {
        self.index = None;
        for (_, value) in self.entries.drain(..) {
            push_if_nonempty_container(value, stack);
        }
    }

    fn position(&self, key: &str) -> Option<usize> {
        if let Some(index) = &self.index {
            index.get(key).copied()
        } else {
            self.entries.iter().position(|(k, _)| k == key)
        }
    }

    fn ensure_index(&mut self) {
        if self.index.is_none() && self.entries.len() > MAP_INDEX_THRESHOLD {
            let mut index = HashMap::with_capacity(self.entries.len().saturating_mul(2));
            for (pos, (key, _)) in self.entries.iter().enumerate() {
                index.insert(key.clone(), pos);
            }
            self.index = Some(Box::new(index));
        }
    }

    /// Look up a value by key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.position(key).map(|pos| &self.entries[pos].1)
    }

    /// Look up a mutable value by key.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        let pos = self.position(key)?;
        Some(&mut self.entries[pos].1)
    }

    /// Whether the map contains `key`.
    #[must_use]
    pub fn contains_key(&self, key: &str) -> bool {
        self.position(key).is_some()
    }

    /// Insert `key` and `value`. Duplicate keys replace their value in place at
    /// the first-seen position, preserving source order.
    pub fn insert(&mut self, key: String, value: Value) -> Option<Value> {
        if let Some(pos) = self.position(&key) {
            return Some(std::mem::replace(&mut self.entries[pos].1, value));
        }
        let pos = self.entries.len();
        self.entries.push((key, value));
        if let Some(index) = &mut self.index {
            index.insert(self.entries[pos].0.clone(), pos);
        } else {
            self.ensure_index();
        }
        None
    }

    /// Remove `key` while preserving the relative order of all other entries.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let pos = self.position(key)?;
        let (_, value) = self.entries.remove(pos);
        if let Some(index) = &mut self.index {
            index.remove(key);
            for slot in index.values_mut() {
                if *slot > pos {
                    *slot -= 1;
                }
            }
        }
        Some(value)
    }

    /// Iterate over `(key, value)` pairs in insertion order.
    #[must_use]
    pub fn iter(&self) -> MapIter<'_> {
        MapIter(self.entries.iter())
    }

    /// Mutably iterate over `(key, value)` pairs in insertion order.
    pub fn iter_mut(&mut self) -> MapIterMut<'_> {
        MapIterMut(self.entries.iter_mut())
    }

    /// Iterate over keys in insertion order.
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &String> + ExactSizeIterator {
        self.entries.iter().map(|(k, _)| k)
    }

    /// Iterate over values in insertion order.
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &Value> + ExactSizeIterator {
        self.entries.iter().map(|(_, v)| v)
    }

    /// Mutably iterate over values in insertion order.
    pub fn values_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut Value> + ExactSizeIterator {
        self.entries.iter_mut().map(|(_, v)| v)
    }
}

impl PartialEq for Map {
    fn eq(&self, other: &Self) -> bool {
        if self.entries.len() != other.entries.len() {
            return false;
        }
        let mut stack = Vec::new();
        if !maps_eq_push(self, other, &mut stack) {
            return false;
        }
        while let Some((left, right)) = stack.pop() {
            if !eq_step(left, right, &mut stack) {
                return false;
            }
        }
        true
    }
}

fn maps_eq_push<'a>(left: &'a Map, right: &'a Map, stack: &mut Vec<(&'a Value, &'a Value)>) -> bool {
    if left.entries.len() != right.entries.len() {
        return false;
    }
    for (key, value) in &left.entries {
        let Some(other_value) = right.get(key.as_str()) else {
            return false;
        };
        if matches!(
            value,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
        ) || matches!(
            other_value,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
        ) {
            if !scalar_eq(value, other_value) {
                return false;
            }
        } else {
            stack.push((value, other_value));
        }
    }
    true
}

fn scalar_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        _ => false,
    }
}

fn eq_step<'a>(left: &'a Value, right: &'a Value, stack: &mut Vec<(&'a Value, &'a Value)>) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                return false;
            }
            for (av, bv) in a.iter().zip(b.iter()).rev() {
                if matches!(
                    av,
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
                ) || matches!(
                    bv,
                    Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
                ) {
                    if !scalar_eq(av, bv) {
                        return false;
                    }
                } else {
                    stack.push((av, bv));
                }
            }
            true
        }
        (Value::Object(a), Value::Object(b)) => maps_eq_push(a, b, stack),
        _ => false,
    }
}

fn push_if_nonempty_container(value: Value, stack: &mut Vec<Value>) {
    match value {
        Value::Array(ref items) if !items.is_empty() => stack.push(value),
        Value::Object(ref map) if !map.is_empty() => stack.push(value),
        _ => {}
    }
}

enum CloneFrame<'a> {
    Array {
        out: Vec<Value>,
        iter: std::slice::Iter<'a, Value>,
    },
    Object {
        out: Map,
        key: &'a str,
        iter: MapIter<'a>,
    },
}

fn clone_scalar_or_empty(value: &Value) -> Option<Value> {
    match value {
        Value::Null => Some(Value::Null),
        Value::Bool(b) => Some(Value::Bool(*b)),
        Value::Number(n) => Some(Value::Number(*n)),
        Value::String(s) => Some(Value::String(s.clone())),
        Value::Array(items) if items.is_empty() => Some(Value::Array(Vec::new())),
        Value::Object(map) if map.is_empty() => Some(Value::Object(Map::new())),
        _ => None,
    }
}

fn clone_with_frames<'a>(mut current: &'a Value, mut frames: Vec<CloneFrame<'a>>) -> Value {
    loop {
        let Some(mut built) = clone_scalar_or_empty(current) else {
            match current {
                Value::Array(items) => {
                    let mut iter = items.iter();
                    let Some(first) = iter.next() else {
                        unreachable!("empty array handled above");
                    };
                    frames.push(CloneFrame::Array {
                        out: Vec::with_capacity(items.len()),
                        iter,
                    });
                    current = first;
                    continue;
                }
                Value::Object(map) => {
                    let mut iter = map.iter();
                    let Some((key, first)) = iter.next() else {
                        unreachable!("empty map handled above");
                    };
                    frames.push(CloneFrame::Object {
                        out: Map::with_capacity(map.len()),
                        key: key.as_str(),
                        iter,
                    });
                    current = first;
                    continue;
                }
                _ => unreachable!("scalar handled above"),
            }
        };
        loop {
            match frames.last_mut() {
                Some(CloneFrame::Array { out, iter }) => {
                    out.push(built);
                    if let Some(next) = iter.next() {
                        current = next;
                        break;
                    }
                    let Some(CloneFrame::Array { out, .. }) = frames.pop() else {
                        unreachable!("frame matched as Array");
                    };
                    built = Value::Array(out);
                }
                Some(CloneFrame::Object { out, key, iter }) => {
                    let finished_key = *key;
                    out.insert(finished_key.to_owned(), built);
                    if let Some((next_key, next_val)) = iter.next() {
                        *key = next_key.as_str();
                        current = next_val;
                        break;
                    }
                    let Some(CloneFrame::Object { out, .. }) = frames.pop() else {
                        unreachable!("frame matched as Object");
                    };
                    built = Value::Object(out);
                }
                None => return built,
            }
        }
    }
}

enum DebugFrame<'a> {
    Array(std::slice::Iter<'a, Value>),
    Object { iter: MapIter<'a>, wrapped: bool },
}

fn fmt_debug_with_frames<'a>(
    mut current: &'a Value,
    mut frames: Vec<DebugFrame<'a>>,
    f: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    loop {
        match current {
            Value::Null => f.write_str("Null")?,
            Value::Bool(value) => write!(f, "Bool({value})")?,
            Value::Number(value) => write!(f, "Number({value})")?,
            Value::String(value) => write!(f, "String({value:?})")?,
            Value::Array(items) => {
                let mut iter = items.iter();
                if let Some(first) = iter.next() {
                    f.write_str("Array([")?;
                    frames.push(DebugFrame::Array(iter));
                    current = first;
                    continue;
                }
                f.write_str("Array([])")?;
            }
            Value::Object(map) => {
                let mut iter = map.iter();
                if let Some((key, first)) = iter.next() {
                    f.write_str("Object({")?;
                    write!(f, "{key:?}: ")?;
                    frames.push(DebugFrame::Object {
                        iter,
                        wrapped: true,
                    });
                    current = first;
                    continue;
                }
                f.write_str("Object({})")?;
            }
        }
        if let Some(next) = unwind_debug_frames(&mut frames, f)? {
            current = next;
        } else {
            return Ok(());
        }
    }
}

fn unwind_debug_frames<'a>(
    frames: &mut Vec<DebugFrame<'a>>,
    f: &mut fmt::Formatter<'_>,
) -> Result<Option<&'a Value>, fmt::Error> {
    loop {
        match frames.last_mut() {
            Some(DebugFrame::Array(iter)) => {
                if let Some(next) = iter.next() {
                    f.write_str(", ")?;
                    return Ok(Some(next));
                }
                f.write_str("])")?;
                frames.pop();
            }
            Some(DebugFrame::Object { iter, wrapped }) => {
                if let Some((key, next)) = iter.next() {
                    f.write_str(", ")?;
                    write!(f, "{key:?}: ")?;
                    return Ok(Some(next));
                }
                if *wrapped {
                    f.write_str("})")?;
                } else {
                    f.write_str("}")?;
                }
                frames.pop();
            }
            None => return Ok(None),
        }
    }
}

impl Clone for Map {
    fn clone(&self) -> Self {
        let mut iter = self.iter();
        let Some((key, first)) = iter.next() else {
            return Self::new();
        };
        let frames = vec![CloneFrame::Object {
            out: Self::with_capacity(self.len()),
            key: key.as_str(),
            iter,
        }];
        match &mut clone_with_frames(first, frames) {
            Value::Object(map) => std::mem::take(map),
            _ => unreachable!("root object clone returns Object"),
        }
    }
}

impl Eq for Map {}

impl fmt::Debug for Map {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut iter = self.iter();
        let Some((key, first)) = iter.next() else {
            return f.write_str("{}");
        };
        f.write_str("{")?;
        write!(f, "{key:?}: ")?;
        fmt_debug_with_frames(
            first,
            vec![DebugFrame::Object {
                iter,
                wrapped: false,
            }],
            f,
        )
    }
}

impl IntoIterator for Map {
    type Item = (String, Value);
    type IntoIter = std::vec::IntoIter<(String, Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a String, &'a Value);
    type IntoIter = MapIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        MapIter(self.entries.iter())
    }
}

impl<'a> IntoIterator for &'a mut Map {
    type Item = (&'a String, &'a mut Value);
    type IntoIter = MapIterMut<'a>;

    fn into_iter(self) -> Self::IntoIter {
        MapIterMut(self.entries.iter_mut())
    }
}

/// Borrowing iterator over a [`Map`] in insertion order.
pub struct MapIter<'a>(std::slice::Iter<'a, (String, Value)>);

impl<'a> Iterator for MapIter<'a> {
    type Item = (&'a String, &'a Value);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (k, v))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for MapIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(k, v)| (k, v))
    }
}

impl ExactSizeIterator for MapIter<'_> {}

/// Mutably borrowing iterator over a [`Map`] in insertion order.
pub struct MapIterMut<'a>(std::slice::IterMut<'a, (String, Value)>);

impl<'a> Iterator for MapIterMut<'a> {
    type Item = (&'a String, &'a mut Value);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|(k, v)| (&*k, v))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for MapIterMut<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.0.next_back().map(|(k, v)| (&*k, v))
    }
}

impl ExactSizeIterator for MapIterMut<'_> {}

impl FromIterator<(String, Value)> for Map {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(iter: I) -> Self {
        let iter = iter.into_iter();
        let (lower, _) = iter.size_hint();
        let mut map = Self::with_capacity(lower);
        for (k, v) in iter {
            map.insert(k, v);
        }
        map
    }
}

impl Extend<(String, Value)> for Map {
    fn extend<I: IntoIterator<Item = (String, Value)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

/// Any valid RFC 8259 JSON value.
#[derive(Default, Eq)]
pub enum Value {
    /// JSON `null`.
    #[default]
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON finite number.
    Number(Number),
    /// JSON UTF-8 string.
    String(String),
    /// JSON array.
    Array(Vec<Value>),
    /// Order-preserving JSON object.
    Object(Map),
}

impl Value {
    /// True if `self` is `Value::Null`.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// True if `self` is `Value::Bool`.
    #[must_use]
    pub const fn is_boolean(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    /// True if `self` is `Value::Number`.
    #[must_use]
    pub const fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }

    /// True if `self` is `Value::String`.
    #[must_use]
    pub const fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    /// True if `self` is `Value::Array`.
    #[must_use]
    pub const fn is_array(&self) -> bool {
        matches!(self, Self::Array(_))
    }

    /// True if `self` is `Value::Object`.
    #[must_use]
    pub const fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    /// Return `Some(())` if `self` is `Null`.
    #[must_use]
    pub const fn as_null(&self) -> Option<()> {
        match self {
            Self::Null => Some(()),
            _ => None,
        }
    }

    /// Return the boolean if `self` is `Bool`.
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    /// Return the integer as `i64` if representable.
    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(number) => number.as_i64(),
            _ => None,
        }
    }

    /// Return the integer as `u64` if representable.
    #[must_use]
    pub const fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(number) => number.as_u64(),
            _ => None,
        }
    }

    /// Return the number as `f64`.
    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(number.as_f64()),
            _ => None,
        }
    }

    /// Return the string slice if `self` is `String`.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text.as_str()),
            _ => None,
        }
    }

    /// Return the array storage if `self` is `Array`.
    #[must_use]
    pub const fn as_array(&self) -> Option<&Vec<Self>> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Return mutable array storage if `self` is `Array`.
    pub const fn as_array_mut(&mut self) -> Option<&mut Vec<Self>> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// Return the object map if `self` is `Object`.
    #[must_use]
    pub const fn as_object(&self) -> Option<&Map> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Return mutable object storage if `self` is `Object`.
    pub const fn as_object_mut(&mut self) -> Option<&mut Map> {
        match self {
            Self::Object(map) => Some(map),
            _ => None,
        }
    }

    /// Index into an object or array without panicking.
    #[must_use]
    pub fn get<I: Index>(&self, index: I) -> Option<&Self> {
        index.index_into(self)
    }

    /// Mutably index into an object or array without panicking.
    pub fn get_mut<I: Index>(&mut self, index: I) -> Option<&mut Self> {
        index.index_into_mut(self)
    }

    /// Replace `self` with `Value::Null`, returning the previous value.
    #[must_use]
    pub fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    /// Resolve an RFC 6901 JSON Pointer.
    #[must_use]
    pub fn pointer(&self, pointer: &str) -> Option<&Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        let rest = pointer.strip_prefix('/')?;
        let mut target = self;
        for raw_token in rest.split('/') {
            let token = unescape_pointer_token(raw_token)?;
            target = match target {
                Self::Object(map) => map.get(&token)?,
                Self::Array(items) => items.get(parse_array_index(&token, items.len())?)?,
                _ => return None,
            };
        }
        Some(target)
    }

    /// Mutably resolve an RFC 6901 JSON Pointer.
    pub fn pointer_mut(&mut self, pointer: &str) -> Option<&mut Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        let rest = pointer.strip_prefix('/')?;
        let mut target = self;
        for raw_token in rest.split('/') {
            let token = unescape_pointer_token(raw_token)?;
            target = match target {
                Self::Object(map) => map.get_mut(&token)?,
                Self::Array(items) => {
                    let len = items.len();
                    items.get_mut(parse_array_index(&token, len)?)?
                }
                _ => return None,
            };
        }
        Some(target)
    }
}

fn unescape_pointer_token(raw: &str) -> Option<Cow<'_, str>> {
    if !raw.contains('~') {
        return Some(Cow::Borrowed(raw));
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '~' {
            match chars.next()? {
                '0' => out.push('~'),
                '1' => out.push('/'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    Some(Cow::Owned(out))
}

fn parse_array_index(token: &str, len: usize) -> Option<usize> {
    if token.is_empty() || (token.starts_with('0') && token.len() > 1) {
        return None;
    }
    if !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let idx = token.parse::<usize>().ok()?;
    (idx < len).then_some(idx)
}

impl Clone for Value {
    fn clone(&self) -> Self {
        clone_scalar_or_empty(self).unwrap_or_else(|| clone_with_frames(self, Vec::new()))
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_debug_with_frames(self, Vec::new(), f)
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        let mut stack = Vec::new();
        if !eq_step(self, other, &mut stack) {
            return false;
        }
        while let Some((left, right)) = stack.pop() {
            if !eq_step(left, right, &mut stack) {
                return false;
            }
        }
        true
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        let mut stack = Vec::new();
        match self {
            Self::Array(items) if !items.is_empty() => {
                for item in items.drain(..) {
                    push_if_nonempty_container(item, &mut stack);
                }
            }
            Self::Object(map) if !map.is_empty() => {
                map.drain_nested_into(&mut stack);
            }
            _ => return,
        }
        while let Some(mut node) = stack.pop() {
            match &mut node {
                Self::Array(items) => {
                    for item in items.drain(..) {
                        push_if_nonempty_container(item, &mut stack);
                    }
                }
                Self::Object(map) => {
                    map.drain_nested_into(&mut stack);
                }
                _ => {}
            }
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::write::write_fmt(self, f)
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for usize {}
    impl Sealed for str {}
    impl Sealed for String {}
    impl<T: ?Sized + Sealed> Sealed for &T {}
}

/// Types that can index into a [`Value`].
pub trait Index: sealed::Sealed {
    #[doc(hidden)]
    fn index_into<'v>(&self, value: &'v Value) -> Option<&'v Value>;
    #[doc(hidden)]
    fn index_into_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value>;
    #[doc(hidden)]
    fn index_or_insert<'v>(&self, value: &'v mut Value) -> &'v mut Value;
}

impl Index for usize {
    fn index_into<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        match value {
            Value::Array(items) => items.get(*self),
            _ => None,
        }
    }

    fn index_into_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        match value {
            Value::Array(items) => items.get_mut(*self),
            _ => None,
        }
    }

    fn index_or_insert<'v>(&self, value: &'v mut Value) -> &'v mut Value {
        match value {
            Value::Array(items) => {
                let len = items.len();
                items
                    .get_mut(*self)
                    .unwrap_or_else(|| panic!("cannot access index {self} of JSON array of length {len}"))
            }
            _ => panic!("cannot access index {self} of non-array JSON value"),
        }
    }
}

impl Index for str {
    fn index_into<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        match value {
            Value::Object(map) => map.get(self),
            _ => None,
        }
    }

    fn index_into_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        match value {
            Value::Object(map) => map.get_mut(self),
            _ => None,
        }
    }

    fn index_or_insert<'v>(&self, value: &'v mut Value) -> &'v mut Value {
        if value.is_null() {
            *value = Value::Object(Map::new());
        }
        match value {
            Value::Object(map) => map.get_or_insert_null(self),
            _ => panic!("cannot index non-object JSON value with key {self:?}"),
        }
    }
}

impl Index for String {
    fn index_into<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        self.as_str().index_into(value)
    }

    fn index_into_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        self.as_str().index_into_mut(value)
    }

    fn index_or_insert<'v>(&self, value: &'v mut Value) -> &'v mut Value {
        self.as_str().index_or_insert(value)
    }
}

impl<T: ?Sized + Index> Index for &T {
    fn index_into<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        (**self).index_into(value)
    }

    fn index_into_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        (**self).index_into_mut(value)
    }

    fn index_or_insert<'v>(&self, value: &'v mut Value) -> &'v mut Value {
        (**self).index_or_insert(value)
    }
}

impl<I: Index> ops::Index<I> for Value {
    type Output = Self;

    fn index(&self, index: I) -> &Self {
        static NULL: Value = Value::Null;
        index.index_into(self).unwrap_or(&NULL)
    }
}

impl<I: Index> ops::IndexMut<I> for Value {
    fn index_mut(&mut self, index: I) -> &mut Self {
        index.index_or_insert(self)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<Number> for Value {
    fn from(value: Number) -> Self {
        Self::Number(value)
    }
}

impl From<Map> for Value {
    fn from(value: Map) -> Self {
        Self::Object(value)
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<Box<str>> for Value {
    fn from(value: Box<str>) -> Self {
        Self::String(value.into_string())
    }
}

impl From<Cow<'_, str>> for Value {
    fn from(value: Cow<'_, str>) -> Self {
        Self::String(value.into_owned())
    }
}

impl From<&Self> for Value {
    fn from(value: &Self) -> Self {
        value.clone()
    }
}

impl<T: Into<Self>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

impl<T: Into<Self>> From<Vec<T>> for Value {
    fn from(value: Vec<T>) -> Self {
        Self::Array(value.into_iter().map(Into::into).collect())
    }
}

impl<T: Clone + Into<Self>> From<&[T]> for Value {
    fn from(value: &[T]) -> Self {
        Self::Array(value.iter().cloned().map(Into::into).collect())
    }
}

impl<T: Into<Self>, const N: usize> From<[T; N]> for Value {
    fn from(value: [T; N]) -> Self {
        Self::Array(value.into_iter().map(Into::into).collect())
    }
}

macro_rules! impl_from_unsigned {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl From<$ty> for Value {
                fn from(value: $ty) -> Self {
                    Self::Number(Number::from_u64(u64::from(value)))
                }
            }
        )+
    };
}

macro_rules! impl_from_signed {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl From<$ty> for Value {
                fn from(value: $ty) -> Self {
                    Self::Number(Number::from_i64(i64::from(value)))
                }
            }
        )+
    };
}

impl_from_unsigned!(u8, u16, u32, u64);
impl_from_signed!(i8, i16, i32, i64);

impl From<usize> for Value {
    fn from(value: usize) -> Self {
        Self::Number(Number::from_u64(value as u64))
    }
}

impl From<isize> for Value {
    fn from(value: isize) -> Self {
        Self::Number(Number::from_i64(value as i64))
    }
}

impl From<f32> for Value {
    fn from(value: f32) -> Self {
        Number::from_f64(f64::from(value)).map_or(Self::Null, Self::Number)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Number::from_f64(value).map_or(Self::Null, Self::Number)
    }
}

macro_rules! impl_eq_ref {
    ($ty:ty, $fn:expr) => {
        impl PartialEq<$ty> for Value {
            fn eq(&self, other: &$ty) -> bool {
                $fn(self, other)
            }
        }
        impl PartialEq<$ty> for &Value {
            fn eq(&self, other: &$ty) -> bool {
                $fn(*self, other)
            }
        }
        impl PartialEq<$ty> for &mut Value {
            fn eq(&self, other: &$ty) -> bool {
                $fn(*self, other)
            }
        }
    };
}

impl_eq_ref!(bool, |v: &Value, o: &bool| v.as_bool() == Some(*o));
impl_eq_ref!(str, |v: &Value, o: &str| v.as_str() == Some(o));
impl PartialEq<&str> for Value {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == Some(*other)
    }
}
impl_eq_ref!(String, |v: &Value, o: &String| v.as_str() == Some(o.as_str()));

macro_rules! impl_eq_unsigned {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl_eq_ref!($ty, |v: &Value, o: &$ty| v.as_u64() == Some(u64::from(*o)));
        )+
    };
}

macro_rules! impl_eq_signed {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl_eq_ref!($ty, |v: &Value, o: &$ty| v.as_i64() == Some(i64::from(*o)));
        )+
    };
}

impl_eq_unsigned!(u8, u16, u32, u64);
impl_eq_signed!(i8, i16, i32, i64);
impl_eq_ref!(usize, |v: &Value, o: &usize| v.as_u64() == Some(*o as u64));
impl_eq_ref!(isize, |v: &Value, o: &isize| v.as_i64() == Some(*o as i64));

impl_eq_ref!(f32, |v: &Value, o: &f32| {
    matches!(v, Value::Number(n) if n.is_float() && n.as_f64() == f64::from(*o))
});
impl_eq_ref!(f64, |v: &Value, o: &f64| {
    matches!(v, Value::Number(n) if n.is_float() && n.as_f64() == *o)
});

/// Borrowing conversion used by [`crate::json!`] so values can be reused across fields.
#[doc(hidden)]
pub trait ToValue {
    /// Convert a shared reference to a [`Value`] without moving `self`.
    fn to_value(&self) -> Value;
}

impl ToValue for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl ToValue for Map {
    fn to_value(&self) -> Value {
        Value::Object(self.clone())
    }
}

impl ToValue for Number {
    fn to_value(&self) -> Value {
        Value::Number(*self)
    }
}

impl ToValue for bool {
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
}

impl ToValue for str {
    fn to_value(&self) -> Value {
        Value::String(self.to_owned())
    }
}

impl ToValue for String {
    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }
}

impl ToValue for Box<str> {
    fn to_value(&self) -> Value {
        Value::String(self.as_ref().to_owned())
    }
}

impl ToValue for Cow<'_, str> {
    fn to_value(&self) -> Value {
        Value::String(self.as_ref().to_owned())
    }
}

impl<T: ToValue> ToValue for Option<T> {
    fn to_value(&self) -> Value {
        self.as_ref().map_or(Value::Null, ToValue::to_value)
    }
}

impl<T: ToValue> ToValue for Vec<T> {
    fn to_value(&self) -> Value {
        Value::Array(self.iter().map(ToValue::to_value).collect())
    }
}

impl<T: ToValue> ToValue for [T] {
    fn to_value(&self) -> Value {
        Value::Array(self.iter().map(ToValue::to_value).collect())
    }
}

impl<T: ToValue, const N: usize> ToValue for [T; N] {
    fn to_value(&self) -> Value {
        Value::Array(self.iter().map(ToValue::to_value).collect())
    }
}

impl<T: ?Sized + ToValue> ToValue for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ?Sized + ToValue> ToValue for &mut T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

macro_rules! impl_to_value_unsigned {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl ToValue for $ty {
                fn to_value(&self) -> Value {
                    Value::Number(Number::from_u64(u64::from(*self)))
                }
            }
        )+
    };
}

macro_rules! impl_to_value_signed {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl ToValue for $ty {
                fn to_value(&self) -> Value {
                    Value::Number(Number::from_i64(i64::from(*self)))
                }
            }
        )+
    };
}

impl_to_value_unsigned!(u8, u16, u32, u64);
impl_to_value_signed!(i8, i16, i32, i64);

impl ToValue for usize {
    fn to_value(&self) -> Value {
        Value::Number(Number::from_u64(*self as u64))
    }
}

impl ToValue for isize {
    fn to_value(&self) -> Value {
        Value::Number(Number::from_i64(*self as i64))
    }
}

impl ToValue for f32 {
    fn to_value(&self) -> Value {
        Number::from_f64(f64::from(*self)).map_or(Value::Null, Value::Number)
    }
}

impl ToValue for f64 {
    fn to_value(&self) -> Value {
        Number::from_f64(*self).map_or(Value::Null, Value::Number)
    }
}
