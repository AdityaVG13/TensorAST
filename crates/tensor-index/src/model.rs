//! Core workspace, file, report, delta, and error types.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;
use tensor_identity::{
    Ambiguity, BuildError, CorroboratedField, Corroboration, Orbit, Relation,
};
use tensor_syntax::TagsError;

/// One ingested file.
#[derive(Clone, Debug)]
pub struct File {
    pub(crate) language: Box<str>,
    pub(crate) index: tensor_identity::Index,
    pub(crate) bindings: Vec<Corroboration>,
    pub(crate) fields: Vec<CorroboratedField>,
    /// Content digest of the file's canonical bytes, cached after first use.
    pub(crate) digest: OnceLock<[u8; 32]>,
}

impl PartialEq for File {
    fn eq(&self, other: &Self) -> bool {
        self.language == other.language
            && self.index == other.index
            && self.bindings == other.bindings
            && self.fields == other.fields
    }
}

impl Eq for File {}

impl File {
    /// Language name that produced the index.
    #[must_use]
    pub fn language(&self) -> &str {
        &self.language
    }

    /// Exact source text, owned by the index snapshot.
    #[must_use]
    pub fn source(&self) -> &str {
        core::str::from_utf8(self.index.source()).unwrap_or("")
    }

    /// Structural index.
    #[must_use]
    pub const fn index(&self) -> &tensor_identity::Index {
        &self.index
    }

    /// E3 corroborations supplied by external adapters for this epoch.
    #[must_use]
    pub fn bindings(&self) -> &[Corroboration] {
        &self.bindings
    }

    /// E3 semantic field values supplied by external adapters for this epoch.
    #[must_use]
    pub fn fields(&self) -> &[CorroboratedField] {
        &self.fields
    }
}

/// A definition found by name, with the file it lives in.
#[derive(Clone, Copy, Debug)]
pub struct Definition<'a> {
    /// Workspace path.
    pub path: &'a str,
    /// Definition orbit.
    pub orbit: &'a Orbit,
}

/// A relation found by name or target.
#[derive(Clone, Copy, Debug)]
pub struct RelationView<'a> {
    /// Workspace path.
    pub path: &'a str,
    /// The structural relation.
    pub relation: &'a Relation,
}

/// An ambiguity found in one file.
#[derive(Clone, Copy, Debug)]
pub struct AmbiguityView<'a> {
    /// Workspace path.
    pub path: &'a str,
    /// The ambiguity record.
    pub ambiguity: &'a Ambiguity,
}

/// One adapter binding that may target a definition in another file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalWorkspaceBinding {
    /// Adapter identity.
    pub adapter: Box<str>,
    /// Source file containing the reference.
    pub source: Box<str>,
    /// Reference name.
    pub name: Box<str>,
    /// Reference span in the source file.
    pub span: core::ops::Range<usize>,
    /// Target file containing the definition.
    pub target_file: Box<str>,
    /// Declaration span in the target file.
    pub target_span: core::ops::Range<usize>,
}

/// Why a cross-file binding was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceBindingRefusal {
    /// Source path is not ingested.
    MissingSource,
    /// Target path is not ingested.
    MissingTarget,
    /// Reference span is outside the source or empty.
    BadReferenceSpan,
    /// Target span is outside the target source or empty.
    BadTargetSpan,
    /// Adapter name does not equal the source bytes at the reference span.
    NameMismatch,
    /// No definition orbit in the target file contains the target span.
    UnknownDefinition,
    /// More than one target orbit matched.
    AmbiguousTarget,
    /// The reference span is not a structural relation or ambiguity.
    NoStructuralCandidate,
    /// A local structural relation points at another orbit, or its family is
    /// ambiguous.
    TargetConflict,
}

/// Accepted cross-file E3 bindings and explicit refusals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceBindingReport {
    pub(crate) corroborated: Vec<Corroboration>,
    pub(crate) refused: Vec<(usize, WorkspaceBindingRefusal)>,
}

impl WorkspaceBindingReport {
    /// Accepted E3 bindings.
    #[must_use]
    pub fn corroborated(&self) -> &[Corroboration] {
        &self.corroborated
    }

    /// Refused record index and reason.
    #[must_use]
    pub fn refused(&self) -> &[(usize, WorkspaceBindingRefusal)] {
        &self.refused
    }
}

/// Why an ingest or update was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngestError {
    /// The path is already present; use [`Workspace::update`].
    DuplicatePath,
    /// The path is absent; use [`Workspace::ingest`].
    MissingPath,
    /// The language has no usable tags pack.
    Tags(TagsError),
    /// An explicit rename record is invalid or conflicting.
    InvalidRename,
    /// Update cannot change a path's language or grammar.
    LanguageChanged,
    /// An explicit split/merge record is invalid or conflicting.
    InvalidEdit,
}

impl From<BuildError> for IngestError {
    fn from(error: BuildError) -> Self {
        match error {
            BuildError::Tags(error) => Self::Tags(error),
            BuildError::InvalidRename => Self::InvalidRename,
            BuildError::LanguageMismatch => Self::LanguageChanged,
            BuildError::InvalidEdit => Self::InvalidEdit,
        }
    }
}

impl fmt::Display for IngestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePath => f.write_str("path already ingested"),
            Self::MissingPath => f.write_str("path not present"),
            Self::Tags(error) => write!(f, "language has no usable tags pack: {error:?}"),
            Self::InvalidRename => f.write_str("invalid rename record"),
            Self::InvalidEdit => f.write_str("invalid split/merge record"),
            Self::LanguageChanged => {
                f.write_str("language or grammar changed for an existing path")
            }
        }
    }
}

impl std::error::Error for IngestError {}

/// Files keyed by path; iteration is path order, never insertion order.
///
/// The canonical digest is derived from the files and cached after the first
/// request; every mutation drops the cache. Equality compares files only.
#[derive(Clone, Debug, Default)]
pub struct Workspace {
    pub(crate) files: BTreeMap<Box<str>, File>,
    pub(crate) digest: OnceLock<[u8; 32]>,
    pub(crate) fingerprint: OnceLock<[u8; 32]>,
}

impl PartialEq for Workspace {
    fn eq(&self, other: &Self) -> bool {
        self.files == other.files
    }
}

impl Eq for Workspace {}

impl Workspace {
    /// Empty workspace.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn invalidate(&mut self) {
        self.digest = OnceLock::new();
        self.fingerprint = OnceLock::new();
    }

    /// One file by path.
    #[must_use]
    pub fn file(&self, path: &str) -> Option<&File> {
        self.files.get(path)
    }

    /// Content digest of one file, when it exists.
    #[must_use]
    pub fn file_digest(&self, path: &str) -> Option<[u8; 32]> {
        self.files.get(path).map(File::digest)
    }

    /// Files in path order.
    pub fn files(&self) -> impl Iterator<Item = (&str, &File)> {
        self.files.iter().map(|(path, file)| (path.as_ref(), file))
    }

    /// Number of files.
    #[must_use]
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether the workspace is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Branch Foam: the measured delta between a base and a candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Foam {
    /// Files whose bytes differ, sorted.
    pub changed: Vec<Box<str>>,
    /// Files whose bytes are identical in both workspaces.
    pub preserved: usize,
    /// Structural relations touching a changed file's orbits.
    pub cone: usize,
    /// Measured locality cost: changed files plus cone relations.
    pub cost: usize,
}

/// Fact-level delta between two workspaces.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Differential {
    /// Orbits present only in the second workspace.
    pub born: usize,
    /// Orbits present in both.
    pub continued: usize,
    /// Orbits present only in the first.
    pub retired: usize,
    /// Relation edges added.
    pub relations_added: usize,
    /// Relation edges removed.
    pub relations_removed: usize,
    /// Field values added.
    pub fields_added: usize,
    /// Field values removed.
    pub fields_removed: usize,
}

/// Predicted and actual delta for one candidate branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forecast {
    /// Predicted locality from the mutation set.
    pub predicted: Foam,
    /// Actual fact-level delta.
    pub actual: Differential,
}
