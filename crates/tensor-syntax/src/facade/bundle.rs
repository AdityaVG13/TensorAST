//! Immutable descriptor/artifact index over language files.
use super::langfiles;
use super::roster::{self, LanguageSpec};
use super::types::{LanguageDescriptor, SUPPORTED_CAPABILITIES};
use super::{Language, LanguageLoadError, Query, QueryError};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use tensor_engine::Language as EngineLanguage;

/// Artifact data retained by an index entry.
#[derive(Clone)]
pub enum LanguageArtifact {
    /// Shipped immutable bytes.
    Embedded(&'static [u8]),
    /// Caller-owned bytes retained independently of the input buffer.
    Owned(Arc<[u8]>),
    /// Explicit already activated engine language; allocation identity is retained.
    Activated(Arc<EngineLanguage>),
}

impl std::fmt::Debug for LanguageArtifact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Embedded(bytes) => f.debug_tuple("Embedded").field(&bytes.len()).finish(),
            Self::Owned(bytes) => f.debug_tuple("Owned").field(&bytes.len()).finish(),
            Self::Activated(language) => f.debug_tuple("Activated").field(&language.name).finish(),
        }
    }
}

/// Complete data for one index slot.
#[derive(Debug)]
pub struct LanguageBundleEntry {
    descriptor: Arc<LanguageDescriptor>,
    /// `None` for a roster row whose `lang-<name>` feature is off.
    artifact: Option<LanguageArtifact>,
    /// The roster row of a builtin entry (its shipped tags pack).
    spec: Option<&'static LanguageSpec>,
    loaded: OnceLock<Result<Language, LanguageLoadError>>,
}

impl LanguageBundleEntry {
    /// Author an entry. Syntax and query-pack validation run on first selection.
    #[must_use]
    pub fn new(descriptor: impl Into<Arc<LanguageDescriptor>>, artifact: LanguageArtifact) -> Self {
        Self {
            descriptor: descriptor.into(),
            artifact: Some(artifact),
            spec: None,
            loaded: OnceLock::new(),
        }
    }

    /// Inspect metadata without activating syntax.
    #[must_use]
    pub fn descriptor(&self) -> &LanguageDescriptor {
        &self.descriptor
    }

    fn load(&self) -> Result<&Language, LanguageLoadError> {
        self.loaded
            .get_or_init(|| {
                let Some(artifact) = &self.artifact else {
                    let name = self.spec.map_or("", |spec| spec.name);
                    return Err(LanguageLoadError::NotEmbedded(name));
                };
                let mut payload = None;
                let mut borrowed = None;
                let (engine, digest) = match artifact {
                    LanguageArtifact::Embedded(bytes) => {
                        if let Some(digest) = self
                            .spec
                            .and_then(|spec| langfiles::builtin_digest(spec.name))
                        {
                            (langfiles::decode_static(bytes).map(Arc::new), Some(digest))
                        } else if crate::gzip::is_gzip(bytes) {
                            (
                                langfiles::decode_shared(bytes).map(|(engine, shared)| {
                                    payload = Some(shared);
                                    Arc::new(engine)
                                }),
                                None,
                            )
                        } else {
                            borrowed = Some(*bytes);
                            (langfiles::decode_static(bytes).map(Arc::new), None)
                        }
                    }
                    LanguageArtifact::Owned(bytes) => (
                        langfiles::decode_shared(bytes).map(|(engine, shared)| {
                            payload = Some(shared);
                            Arc::new(engine)
                        }),
                        None,
                    ),
                    LanguageArtifact::Activated(engine) => (Ok(Arc::clone(engine)), None),
                };
                let engine = engine.map_err(LanguageLoadError::Artifact)?;
                let language = bind_descriptor(&self.descriptor, self.spec, engine, digest)?;
                Ok(match (payload, borrowed) {
                    (Some(payload), _) => language.with_lazy_digest(payload),
                    (None, Some(bytes)) => language.with_lazy_static_digest(bytes),
                    (None, None) => language,
                })
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

/// Explicit selection/load errors.
#[derive(Clone, Debug)]
pub enum LanguageBundleError {
    /// Canonical names and aliases are unique within an index.
    DuplicateName(String),
    /// Multiple descriptors claim the selected filename or suffix.
    Ambiguous {
        /// Selector that matched more than one entry.
        selector: String,
        /// Matching canonical names.
        candidates: Vec<String>,
    },
    /// A numerical entry reference is outside this immutable index.
    InvalidReference {
        /// Requested index.
        index: usize,
        /// Bundle length.
        length: usize,
    },
    /// Metadata validation or activation failed for the selected entry.
    Load {
        /// Entry index.
        index: usize,
        /// Load failure.
        error: LanguageLoadError,
    },
}

impl std::fmt::Display for LanguageBundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateName(name) => write!(
                f,
                "duplicate language selection label {name:?}: use unique canonical names and aliases"
            ),
            Self::Ambiguous {
                selector,
                candidates,
            } => write!(
                f,
                "ambiguous language selector {selector:?}: choose an explicit name from {candidates:?}"
            ),
            Self::InvalidReference { index, length } => {
                write!(f, "language index {index} is outside 0..{length}")
            }
            Self::Load { index, error } => write!(f, "language bundle entry {index}: {error}"),
        }
    }
}
impl std::error::Error for LanguageBundleError {}

/// A generic data index, independent of the built-in language roster.
#[derive(Clone, Debug)]
pub struct LanguageBundle {
    entries: Arc<[LanguageBundleEntry]>,
    names: Arc<BTreeMap<String, usize>>,
}

impl LanguageBundle {
    /// Shipped descriptors and complete language files, in [`crate::SPECS`]
    /// order (entry `i` is `SPECS[i]`).
    #[must_use]
    pub fn builtins() -> &'static Self {
        static BUNDLE: OnceLock<LanguageBundle> = OnceLock::new();
        BUNDLE.get_or_init(|| {
            let keys = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
            let mut names = BTreeMap::new();
            let entries: Vec<LanguageBundleEntry> = roster::SPECS
                .iter()
                .enumerate()
                .map(|(index, spec)| {
                    names.insert(spec.name.to_owned(), index);
                    let artifact =
                        langfiles::builtin_bytes(spec.name).map(LanguageArtifact::Embedded);
                    let mut descriptor = LanguageDescriptor::new(spec.name);
                    descriptor.extensions = keys(spec.extensions);
                    descriptor.filenames = keys(spec.filenames);
                    descriptor.interpreters = keys(spec.interpreters);
                    descriptor.openers = keys(spec.openers);
                    LanguageBundleEntry {
                        descriptor: descriptor.into(),
                        artifact,
                        spec: Some(spec),
                        loaded: OnceLock::new(),
                    }
                })
                .collect();
            Self {
                entries: entries.into(),
                names: Arc::new(names),
            }
        })
    }

    /// Validate keys without activating every grammar.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageBundleError`] if a descriptor is invalid or names collide.
    pub fn new(entries: Vec<LanguageBundleEntry>) -> Result<Self, LanguageBundleError> {
        let mut names = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate() {
            validate_descriptor(&entry.descriptor)
                .map_err(|error| LanguageBundleError::Load { index, error })?;
            for name in std::iter::once(&entry.descriptor.name).chain(&entry.descriptor.aliases) {
                if names.contains_key(name) {
                    return Err(LanguageBundleError::DuplicateName(name.clone()));
                }
                names.insert(name.clone(), index);
            }
        }
        Ok(Self {
            entries: entries.into(),
            names: Arc::new(names),
        })
    }

    /// Metadata only.
    pub fn descriptors(&self) -> impl ExactSizeIterator<Item = &LanguageDescriptor> {
        self.entries.iter().map(LanguageBundleEntry::descriptor)
    }

    /// Select an exact canonical label or alias.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageBundleError::Load`] if activating the matched entry fails.
    pub fn named(&self, name: &str) -> Result<Option<Language>, LanguageBundleError> {
        self.load_selected(self.name_index(name))
    }

    /// Select an exact suffix without a leading dot.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageBundleError`] if the extension is ambiguous or activation fails.
    pub fn from_extension(&self, extension: &str) -> Result<Option<Language>, LanguageBundleError> {
        let index = self.select(extension, |d| {
            d.extensions.iter().any(|ext| ext == extension)
        })?;
        self.load_selected(index)
    }

    /// Exact basename keys take precedence over suffixes.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageBundleError`] if selection is ambiguous or activation fails.
    pub fn from_path(&self, path: &str) -> Result<Option<Language>, LanguageBundleError> {
        let index = self.path_index(path)?;
        self.load_selected(index)
    }

    /// Select from evidence in the text only: a `#!` interpreter, else a
    /// leading opener. `None` rather than a guess.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageBundleError`] if selection is ambiguous or activation fails.
    pub fn from_source(&self, src: &str) -> Result<Option<Language>, LanguageBundleError> {
        let index = self.source_index(src)?;
        self.load_selected(index)
    }

    fn name_index(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }

    pub(super) fn path_index(&self, path: &str) -> Result<Option<usize>, LanguageBundleError> {
        let filename = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let exact = self.select(filename, |d| {
            d.filenames.iter().any(|name| name == filename)
        })?;
        if exact.is_some() {
            return Ok(exact);
        }
        self.select(filename, |d| {
            d.extensions.iter().any(|ext| {
                filename
                    .strip_suffix(ext.as_str())
                    .is_some_and(|prefix| prefix.ends_with('.'))
            })
        })
    }

    pub(super) fn source_index(&self, src: &str) -> Result<Option<usize>, LanguageBundleError> {
        let text = src.trim_start();
        let Some(rest) = text.strip_prefix("#!") else {
            let head: String = text.chars().take(16).collect();
            return self.select(&head, |d| {
                d.openers
                    .iter()
                    .any(|opener| text.starts_with(opener.as_str()))
            });
        };
        let mut words = rest.lines().next().unwrap_or("").split_whitespace();
        let program = words.next().unwrap_or("");
        let program = if program.ends_with("/env") {
            words.find(|w| !w.starts_with('-')).unwrap_or("")
        } else {
            program
        };
        let base = program.rsplit('/').next().unwrap_or(program);
        self.select(base, |d| d.interpreters.iter().any(|name| name == base))
    }

    fn load_selected(&self, index: Option<usize>) -> Result<Option<Language>, LanguageBundleError> {
        index.map(|index| self.get(index)).transpose()
    }

    /// Resolve a stable index reference or reject it explicitly.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageBundleError`] if `index` is out of bounds or activation fails.
    pub fn get(&self, index: usize) -> Result<Language, LanguageBundleError> {
        let entry = self
            .entries
            .get(index)
            .ok_or(LanguageBundleError::InvalidReference {
                index,
                length: self.entries.len(),
            })?;
        entry
            .load()
            .cloned()
            .map_err(|error| LanguageBundleError::Load { index, error })
    }

    fn select(
        &self,
        selector: &str,
        accepts: impl Fn(&LanguageDescriptor) -> bool,
    ) -> Result<Option<usize>, LanguageBundleError> {
        let mut selected = None;
        for (index, entry) in self.entries.iter().enumerate() {
            if accepts(&entry.descriptor) {
                if selected.is_some() {
                    let candidates = self
                        .entries
                        .iter()
                        .filter(|e| accepts(&e.descriptor))
                        .map(|e| e.descriptor.name.clone())
                        .collect();
                    return Err(LanguageBundleError::Ambiguous {
                        selector: selector.to_owned(),
                        candidates,
                    });
                }
                selected = Some(index);
            }
        }
        Ok(selected)
    }
}

fn validate_descriptor(descriptor: &LanguageDescriptor) -> Result<(), LanguageLoadError> {
    if descriptor.name.is_empty() || descriptor.name.trim() != descriptor.name {
        return Err(LanguageLoadError::Descriptor {
            field: "name",
            cause: "supply a nonempty exact label without surrounding whitespace",
        });
    }
    for (field, values) in [
        ("aliases", &descriptor.aliases),
        ("extensions", &descriptor.extensions),
        ("filenames", &descriptor.filenames),
        ("interpreters", &descriptor.interpreters),
        ("openers", &descriptor.openers),
    ] {
        if values.iter().any(String::is_empty) {
            return Err(LanguageLoadError::Descriptor {
                field,
                cause: "empty selection keys are not allowed",
            });
        }
    }
    for capability in &descriptor.required_capabilities {
        if !SUPPORTED_CAPABILITIES
            .iter()
            .any(|&(name, version)| capability.name == name && capability.version == version)
        {
            return Err(LanguageLoadError::UnsupportedCapability(capability.clone()));
        }
    }
    Ok(())
}

fn bind_descriptor(
    descriptor: &Arc<LanguageDescriptor>,
    spec: Option<&'static LanguageSpec>,
    engine: Arc<EngineLanguage>,
    artifact_digest: Option<[u8; 32]>,
) -> Result<Language, LanguageLoadError> {
    let language =
        Language::from_engine(engine, spec, Some(Arc::clone(descriptor)), artifact_digest);
    for (pack, source) in [
        ("highlights", descriptor.queries.highlights.as_str()),
        ("locals", descriptor.queries.locals.as_str()),
        ("tags", descriptor.queries.tags.as_str()),
        ("injections", descriptor.queries.injections.as_str()),
    ] {
        if source.is_empty() {
            continue;
        }
        Query::new(&language, source)
            .map_err(|error: QueryError| LanguageLoadError::QueryPack { pack, error })?;
    }
    Ok(language)
}
