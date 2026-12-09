//! Public value types of the facade: coordinates, descriptors, projections.

/// One edit, expressed in coordinates before and after the replacement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputEdit {
    /// Replacement starts here in both revisions.
    pub start_byte: usize,
    /// Replacement ends here in the old revision.
    pub old_end_byte: usize,
    /// Replacement ends here in the new revision.
    pub new_end_byte: usize,
    /// Replacement's start point.
    pub start_position: Point,
    /// Old replacement end point.
    pub old_end_position: Point,
    /// New replacement end point.
    pub new_end_position: Point,
}

type ProgressCallback<'a, S> = &'a mut dyn FnMut(&S) -> std::ops::ControlFlow<()>;

/// Invocation-local progress permission shared by parse and query options.
pub struct ProgressOptions<'a, S> {
    /// Returning Break refuses the current execution.
    pub progress_callback: Option<ProgressCallback<'a, S>>,
}

impl<S> Default for ProgressOptions<'_, S> {
    fn default() -> Self {
        Self {
            progress_callback: None,
        }
    }
}

impl<'a, S> ProgressOptions<'a, S> {
    /// Options without a callback.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Retain one progress callback for this invocation.
    #[must_use]
    pub fn progress_callback<F: FnMut(&S) -> std::ops::ControlFlow<()>>(
        mut self,
        callback: &'a mut F,
    ) -> Self {
        self.progress_callback = Some(callback);
        self
    }

    /// Reborrow the callback for another execution.
    pub fn reborrow(&mut self) -> ProgressOptions<'_, S> {
        let progress_callback = self.progress_callback.as_mut().map(|callback| {
            let callback: &mut dyn FnMut(&S) -> std::ops::ControlFlow<()> = &mut **callback;
            callback
        });
        ProgressOptions { progress_callback }
    }
}

/// A zero-based (row, byte-column) source position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Point {
    /// Zero-based line; only LF advances it.
    pub row: usize,
    /// Zero-based column in bytes.
    pub column: usize,
}

/// An included or changed byte range with its points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Range {
    /// Inclusive start byte.
    pub start_byte: usize,
    /// Exclusive end byte.
    pub end_byte: usize,
    /// Start position.
    pub start_point: Point,
    /// End position.
    pub end_point: Point,
}

/// Language version metadata supplied by a grammar package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageMetadata {
    /// Major version.
    pub major_version: u8,
    /// Minor version.
    pub minor_version: u8,
    /// Patch version.
    pub patch_version: u8,
}

/// Lossy UTF-8 conversion for arbitrary source bytes.
pub struct LossyUtf8<'a> {
    bytes: &'a [u8],
}

impl<'a> LossyUtf8<'a> {
    /// Construct a lossless-or-replacing reader.
    #[must_use]
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }
}

impl<'a> Iterator for LossyUtf8<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<Self::Item> {
        if self.bytes.is_empty() {
            return None;
        }
        match core::str::from_utf8(self.bytes) {
            Ok(text) => {
                self.bytes = &[];
                Some(text)
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if valid != 0 {
                    let (text, rest) = self.bytes.split_at(valid);
                    self.bytes = rest;
                    return core::str::from_utf8(text).ok();
                }
                let length = error.error_len().unwrap_or(self.bytes.len());
                self.bytes = &self.bytes[length..];
                Some("\u{fffd}")
            }
        }
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}, {})", self.row, self.column)
    }
}

impl Point {
    /// Point at `row`, `column`.
    #[must_use]
    pub const fn new(row: usize, column: usize) -> Self {
        Self { row, column }
    }

    pub(crate) const fn from_engine((row, column): tensor_engine::tree::Point) -> Self {
        Self {
            row: row as usize,
            column: column as usize,
        }
    }

    pub(crate) fn to_engine(self) -> tensor_engine::tree::Point {
        (abi_u32(self.row), abi_u32(self.column))
    }
}

/// Narrow a coordinate exactly as the pinned uint32 API does.
#[expect(
    clippy::cast_possible_truncation,
    reason = "Modulo 2^32 narrowing is observable in the pinned API."
)]
pub(crate) fn abi_u32(value: usize) -> u32 {
    value as u32
}

pub(crate) fn abi_byte_range(range: std::ops::Range<usize>) -> std::ops::Range<usize> {
    abi_u32(range.start) as usize..abi_u32(range.end) as usize
}

pub(crate) fn abi_point_range(range: std::ops::Range<Point>) -> std::ops::Range<Point> {
    Point::from_engine(range.start.to_engine())..Point::from_engine(range.end.to_engine())
}

impl InputEdit {
    pub(crate) fn to_engine(self) -> tensor_engine::tree::InputEdit {
        tensor_engine::tree::InputEdit {
            start_byte: abi_u32(self.start_byte),
            old_end_byte: abi_u32(self.old_end_byte),
            new_end_byte: abi_u32(self.new_end_byte),
            start_position: self.start_position.to_engine(),
            old_end_position: self.old_end_position.to_engine(),
            new_end_position: self.new_end_position.to_engine(),
        }
    }

    /// Relocate one point and byte offset by this edit.
    pub fn edit_point(&self, point: &mut Point, byte: &mut usize) {
        let mut engine_point = point.to_engine();
        let mut engine_byte = abi_u32(*byte);
        self.to_engine()
            .edit_point(&mut engine_point, &mut engine_byte);
        *byte = engine_byte as usize;
        *point = Point::from_engine(engine_point);
    }

    /// Relocate both endpoints of a range by this edit.
    pub fn edit_range(&self, range: &mut Range) {
        self.edit_point(&mut range.start_point, &mut range.start_byte);
        self.edit_point(&mut range.end_point, &mut range.end_byte);
    }
}

impl Range {
    /// Engine range; `None` when a byte offset does not fit `u32`.
    pub(crate) fn to_engine(self) -> Option<tensor_engine::tree::Range> {
        Some(tensor_engine::tree::Range {
            start_byte: u32::try_from(self.start_byte).ok()?,
            end_byte: u32::try_from(self.end_byte).ok()?,
            start_point: self.start_point.to_engine(),
            end_point: self.end_point.to_engine(),
        })
    }

    pub(crate) fn from_engine(range: tensor_engine::tree::Range) -> Self {
        Self {
            start_byte: range.start_byte as usize,
            end_byte: range.end_byte as usize,
            start_point: Point::from_engine(range.start_point),
            end_point: Point::from_engine(range.end_point),
        }
    }
}

/// Versioned shared ABI required by a descriptor; never a language-name hook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapabilityRequirement {
    /// Shared capability identity.
    pub name: String,
    /// Exact required version.
    pub version: u32,
}

/// The caller/engine ABI this crate implements.
pub const SUPPORTED_CAPABILITIES: &[(&str, u32)] = &[("tensor-syntax.engine", 1)];

/// Authored query text compiled against the grammar before first use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryPacks {
    /// Highlight captures.
    pub highlights: String,
    /// Local binding captures.
    pub locals: String,
    /// Symbol/navigation captures.
    pub tags: String,
    /// Embedded-language captures.
    pub injections: String,
}

/// Selection metadata for a bundle entry. Names never authorize syntax: the
/// entry's language file alone decides how source parses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LanguageDescriptor {
    /// Canonical selection label.
    pub name: String,
    /// Additional exact selection labels.
    pub aliases: Vec<String>,
    /// File suffixes without the leading dot.
    pub extensions: Vec<String>,
    /// Exact basenames, case-sensitive.
    pub filenames: Vec<String>,
    /// Interpreter names recognized on a `#!` line.
    pub interpreters: Vec<String>,
    /// Leading text (after whitespace) that selects this entry when the
    /// source has no `#!` line.
    pub openers: Vec<String>,
    /// Required shared ABI identities/versions.
    pub required_capabilities: Vec<CapabilityRequirement>,
    /// Query text compiled against this grammar before publication.
    pub queries: QueryPacks,
    /// Package semantic version, when known.
    pub metadata: Option<LanguageMetadata>,
}

impl LanguageDescriptor {
    /// Descriptor with a canonical name and no other keys.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// A definition-, call-, import- or implementation-shaped node and its name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct NamedSpan {
    /// Node start byte.
    pub start: usize,
    /// Node end byte (exclusive).
    pub end: usize,
    /// Grammar kind (`function_item`, `class_declaration`, ...).
    pub kind: String,
    /// Name start byte; equals `start` with `name_end` when unnamed.
    pub name_start: usize,
    /// Name end byte (exclusive).
    pub name_end: usize,
}

/// A call site: the invocation span and the end of its callee path.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CallSite {
    /// Callee start byte.
    pub start: usize,
    /// Invocation end byte (exclusive).
    pub end: usize,
    /// Exclusive end of the callee path `src[start..path_end]`.
    pub path_end: usize,
}

/// Syntactic job category of a [`JobSpan`]; not binding or type evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum StructuralJob {
    /// A named declaration.
    Definition,
    /// An invocation and its syntactic target.
    Call,
}

/// One structural job with its owner span.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct JobSpan {
    /// Owner kind and extents; leads `Ord` so order is source-first.
    pub span: NamedSpan,
    /// Category.
    pub role: StructuralJob,
}

/// Structural surface of one file, projected from the complete CST.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Surface {
    /// Definition-shaped items in source order.
    pub items: Vec<NamedSpan>,
    /// Call sites in source order.
    pub calls: Vec<CallSite>,
    /// Definitions and calls as jobs, source order.
    pub jobs: Vec<JobSpan>,
}

/// Byte offset of every line start; line 0 starts at 0.
pub(super) fn line_starts(src: &[u8]) -> Vec<usize> {
    let mut starts = vec![0];
    for (at, byte) in src.iter().enumerate() {
        if *byte == b'\n' {
            starts.push(at + 1);
        }
    }
    starts
}
