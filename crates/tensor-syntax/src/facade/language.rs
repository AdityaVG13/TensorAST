//! Language handles: grammar metadata and file, both read on first use.
use super::langfiles;
use super::parser::ParseFailure;
use super::roster::{self as spec, LanguageSpec};
use super::tags::{self, TagsConfiguration};
use super::tree::Tree;
use super::types::{CapabilityRequirement, LanguageDescriptor, NamedSpan, Surface};
use super::{LanguageBundle, Query};
use crate::digest::ArtifactDigest;
use std::borrow::Cow;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};
use tensor_engine::Language as EngineLanguage;

/// One language the public parser can extract.
#[derive(Clone)]
pub struct Language {
    inner: Inner,
    artifact_digest: ArtifactDigest,
}

/// A language borrowed from a retained tree or node. Cloning through `Deref`
/// produces an owning handle; this view itself acquires no grammar owner.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct LanguageRef<'a>(pub(super) &'a Language);

impl std::ops::Deref for LanguageRef<'_> {
    type Target = Language;
    fn deref(&self) -> &Language {
        self.0
    }
}

impl From<LanguageRef<'_>> for Language {
    fn from(language: LanguageRef<'_>) -> Self {
        language.0.clone()
    }
}

impl From<&LanguageRef<'_>> for Language {
    fn from(language: &LanguageRef<'_>) -> Self {
        language.0.clone()
    }
}

impl PartialEq<Language> for LanguageRef<'_> {
    fn eq(&self, other: &Language) -> bool {
        self.0 == other
    }
}

impl PartialEq<LanguageRef<'_>> for Language {
    fn eq(&self, other: &LanguageRef<'_>) -> bool {
        self == other.0
    }
}

#[derive(Clone)]
enum Inner {
    Spec(&'static LanguageSpec),
    Engine {
        engine: Arc<EngineLanguage>,
        spec: Option<&'static LanguageSpec>,
        descriptor: Option<Arc<LanguageDescriptor>>,
    },
}

/// Error selecting a language through the pinned safe parser API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanguageError {
    /// The grammar ABI is outside the supported range.
    Version(usize),
    /// The handle cannot supply a parseable language.
    NotParseable,
}

impl std::fmt::Display for LanguageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Version(version) => write!(
                f,
                "Incompatible language version {version}. Expected minimum {}, maximum {}",
                crate::MIN_COMPATIBLE_LANGUAGE_VERSION,
                crate::LANGUAGE_VERSION
            ),
            Self::NotParseable => f.write_str("Language cannot be used for parsing."),
        }
    }
}
impl std::error::Error for LanguageError {}

/// A native activation failure retaining the language-file diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanguageActivationError {
    /// The loader's refusal of the shipped language file as (byte offset,
    /// reason); `None` when no language file ships under the handle's name.
    pub refusal: Option<(usize, &'static str)>,
    /// The roster language whose `lang-<name>` feature is off in this build,
    /// so its file is not embedded.
    pub not_embedded: Option<&'static str>,
}

impl LanguageActivationError {
    pub(super) const MISSING: Self = Self {
        refusal: None,
        not_embedded: None,
    };

    pub(super) const fn not_embedded(name: &'static str) -> Self {
        Self {
            refusal: None,
            not_embedded: Some(name),
        }
    }
}

impl From<tensor_engine::LangFileError> for LanguageActivationError {
    fn from(error: tensor_engine::LangFileError) -> Self {
        Self {
            refusal: Some((error.offset, error.reason)),
            not_embedded: None,
        }
    }
}

/// The actionable refusal for a roster language this build does not embed.
fn write_not_embedded(f: &mut std::fmt::Formatter<'_>, name: &str) -> std::fmt::Result {
    if super::catalog::has_cargo_feature(name) {
        write!(
            f,
            "language {name:?} is not embedded in this build: enable the tensor-syntax cargo \
             feature `lang-{name}` (or `all-languages`), or install it with \
             `tensorast add {name}` and load it with `Language::load_installed({name:?})`"
        )
    } else {
        write!(
            f,
            "language {name:?} is not embedded in this build: install it with \
             `tensorast add {name}` and load it with `Language::load_installed({name:?})`, \
             or rebuild with `TENSORAST_EMBED_LANGUAGES={name}`"
        )
    }
}

/// Load failure for a supplied artifact or descriptor.
#[derive(Clone, Debug)]
pub enum LanguageLoadError {
    /// Malformed metadata; the field and cheapest repair are explicit.
    Descriptor {
        /// Offending field.
        field: &'static str,
        /// Cheapest repair.
        cause: &'static str,
    },
    /// A required shared ABI is unavailable.
    UnsupportedCapability(CapabilityRequirement),
    /// The language file loader refused the supplied bytes.
    Artifact(tensor_engine::LangFileError),
    /// A roster language whose `lang-<name>` feature is off in this build.
    NotEmbedded(&'static str),
    /// A query pack failed to compile against this grammar.
    QueryPack {
        /// Pack name.
        pack: &'static str,
        /// Compilation error.
        error: super::QueryError,
    },
}

impl std::fmt::Display for LanguageLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Descriptor { field, cause } => write!(f, "language descriptor {field}: {cause}"),
            Self::UnsupportedCapability(c) => {
                write!(
                    f,
                    "unsupported language capability {} version {}",
                    c.name, c.version
                )
            }
            Self::Artifact(error) => write!(f, "language artifact: {error}"),
            Self::NotEmbedded(name) => write_not_embedded(f, name),
            Self::QueryPack { pack, error } => write!(f, "language query pack {pack}: {error}"),
        }
    }
}
impl std::error::Error for LanguageLoadError {}

impl core::fmt::Debug for Language {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Language")
            .field("name", &self.selection_name())
            .finish()
    }
}

impl PartialEq for Language {
    fn eq(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (Inner::Engine { engine: a, .. }, Inner::Engine { engine: b, .. }) => Arc::ptr_eq(a, b),
            (Inner::Spec(a), Inner::Spec(b)) => core::ptr::eq(*a, *b),
            _ => false,
        }
    }
}
impl Eq for Language {}

impl Hash for Language {
    fn hash<H: Hasher>(&self, state: &mut H) {
        core::mem::discriminant(&self.inner).hash(state);
        match &self.inner {
            Inner::Spec(spec) => core::ptr::hash(*spec, state),
            Inner::Engine { engine, .. } => core::ptr::hash(Arc::as_ptr(engine), state),
        }
    }
}

impl From<&Language> for Language {
    fn from(language: &Language) -> Self {
        language.clone()
    }
}

include!(concat!(env!("OUT_DIR"), "/catalog_constants.rs"));

impl Language {
    const fn from_spec(spec: &'static LanguageSpec) -> Self {
        Self {
            inner: Inner::Spec(spec),
            artifact_digest: ArtifactDigest::Absent,
        }
    }

    /// Handle for a roster entry (or a caller-authored spec with the same keys).
    #[must_use]
    pub const fn build(spec: &'static LanguageSpec) -> Self {
        Self::from_spec(spec)
    }

    /// Load a language file (gzip or raw) without the grammar compiler. Its
    /// [`Self::artifact_digest`] is the SHA-256 of the TALANG payload, computed
    /// on first request rather than on every load.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageLoadError::Artifact`] if `bytes` are not a valid language file.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, LanguageLoadError> {
        let (engine, payload) =
            langfiles::decode_shared(bytes).map_err(LanguageLoadError::Artifact)?;
        Ok(Self::from_engine(Arc::new(engine), None, None, None).with_lazy_digest(payload))
    }

    pub(super) fn with_lazy_digest(mut self, payload: Arc<Vec<u8>>) -> Self {
        self.artifact_digest = ArtifactDigest::LazyShared(Arc::new((payload, OnceLock::new())));
        self
    }

    pub(super) fn with_lazy_static_digest(mut self, payload: &'static [u8]) -> Self {
        self.artifact_digest = ArtifactDigest::LazyStatic(payload, Arc::new(OnceLock::new()));
        self
    }

    /// Load roster language `name` from the machine store
    /// ([`crate::store::root`]) without fetching, compiling or hashing.
    ///
    /// # Errors
    /// Unknown name, no store root, not installed, or a refused file.
    pub fn load_installed(name: &str) -> Result<Self, crate::store::StoreError> {
        let root = crate::store::root().ok_or_else(|| {
            crate::store::StoreError::new(
                crate::store::StoreErrorKind::NoRoot,
                "no store directory: neither TENSORAST_STORE nor a user cache directory is set",
                "set TENSORAST_STORE to the store holding the installed language",
            )
        })?;
        Self::load_installed_from(&root, name)
    }

    /// [`Self::load_installed`] from an explicit store root.
    ///
    /// # Errors
    /// As [`Self::load_installed`].
    pub fn load_installed_from(
        root: &std::path::Path,
        name: &str,
    ) -> Result<Self, crate::store::StoreError> {
        let (artifact_digest, engine) = crate::store::load(root, name)?;
        let spec = super::catalog::spec_by_name(name);
        let mut lang = Self::from_engine(Arc::new(engine), spec, None, None);
        lang.artifact_digest = artifact_digest;
        Ok(lang)
    }

    pub(super) fn from_engine(
        engine: Arc<EngineLanguage>,
        spec: Option<&'static LanguageSpec>,
        descriptor: Option<Arc<LanguageDescriptor>>,
        artifact_digest: Option<[u8; 32]>,
    ) -> Self {
        Self {
            inner: Inner::Engine {
                engine,
                spec,
                descriptor,
            },
            artifact_digest: artifact_digest.map_or(ArtifactDigest::Absent, ArtifactDigest::Known),
        }
    }

    /// Optional static authoring metadata.
    #[must_use]
    pub const fn static_spec(&self) -> Option<&'static LanguageSpec> {
        match self.inner {
            Inner::Spec(spec) => Some(spec),
            Inner::Engine { spec, .. } => spec,
        }
    }

    /// Exact canonical roster name (`"rust"`). An alias, suffix, or opener is
    /// not a name; those stay on [`LanguageBundle`]. The lookup reads the
    /// static roster and does not build the bundle.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        super::catalog::spec_by_name(name).map(Self::build)
    }

    /// Sniff `src` with [`LanguageBundle::from_source`]'s rule over the
    /// roster. Returns `None` rather than guessing.
    #[must_use]
    pub fn from_source(src: &str) -> Option<Self> {
        Self::roster_entry(LanguageBundle::builtins().source_index(src).ok()?)
    }

    /// Detect from a path (`foo.rs` → Rust) with
    /// [`LanguageBundle::from_path`]'s rule over the roster.
    #[must_use]
    pub fn from_path(path: &str) -> Option<Self> {
        Self::roster_entry(LanguageBundle::builtins().path_index(path).ok()?)
    }

    /// Lazy roster handle for builtin bundle entry `index` (entry `i` is `SPECS[i]`).
    fn roster_entry(index: Option<usize>) -> Option<Self> {
        index.map(|index| Self::build(spec::SPECS[index]))
    }

    /// Every shipped language, roster order.
    #[must_use]
    pub fn all() -> &'static [Language] {
        use std::sync::OnceLock;
        static ALL: OnceLock<Vec<Language>> = OnceLock::new();
        ALL.get_or_init(|| spec::SPECS.iter().copied().map(Self::build).collect())
    }

    /// Stable host selection identity, independent of optional grammar metadata.
    #[must_use]
    pub fn selection_name(&self) -> &str {
        match &self.inner {
            Inner::Spec(spec)
            | Inner::Engine {
                spec: Some(spec), ..
            } => spec.name,
            Inner::Engine {
                descriptor: Some(descriptor),
                ..
            } => &descriptor.name,
            Inner::Engine { engine, .. } => &engine.name,
        }
    }

    /// Source grammar name; older grammar ABIs do not expose one.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        let engine = self.engine()?;
        (self.abi_version() >= 15).then_some(&engine.name)
    }

    /// SHA-256 of the exact source grammar bytes, when the loaded language
    /// file carries one. A roster handle answers from its shipped file; `None`
    /// only for a handle with no file or a manually assembled language with no
    /// digest.
    #[must_use]
    pub fn grammar_digest(&self) -> Option<[u8; 32]> {
        self.engine()
            .map(|engine| engine.grammar_digest)
            .filter(|digest| *digest != [0; 32])
    }

    /// Whether this handle can activate a usable language file.
    #[must_use]
    pub fn is_parseable(&self) -> bool {
        self.activated_engine().is_ok()
    }

    /// Source grammar generation ABI, not the engine language-file format.
    #[must_use]
    pub fn abi_version(&self) -> usize {
        self.engine()
            .and_then(|engine| engine.grammar_abi)
            .map_or(crate::LANGUAGE_VERSION, |abi| usize::from(abi.get()))
    }

    /// Source grammar version; selection-descriptor and package versions are separate.
    #[must_use]
    pub fn metadata(&self) -> Option<super::LanguageMetadata> {
        let engine = self.engine()?;
        if self.abi_version() < 15 {
            return None;
        }
        engine.metadata.map(
            |[major_version, minor_version, patch_version]| super::LanguageMetadata {
                major_version,
                minor_version,
                patch_version,
            },
        )
    }

    /// Ordered subtype ids of one id listed by [`Self::supertypes`]; empty for
    /// any other id.
    #[must_use]
    pub fn subtypes_for_supertype(&self, supertype: u16) -> &[u16] {
        self.engine()
            .map_or(&[], |engine| engine.subtypes_for_supertype(supertype))
    }

    /// Declared supertype symbol ids, in the language file's order. Empty for a
    /// language without supertypes, and for grammar ABI 13 and 14, which have
    /// no subtype table in the reference runtime either;
    /// [`Self::node_kind_is_supertype`] still reports each kind's flag there.
    #[must_use]
    pub fn supertypes(&self) -> &[u16] {
        self.engine().map_or(&[], |engine| engine.supertypes())
    }

    /// SHA-256 of the language file's TALANG payload when the handle carries
    /// its artifact; a roster handle answers with its embedded file's digest.
    /// A supplied file is hashed on the first call, not at load.
    #[must_use]
    pub fn artifact_digest(&self) -> Option<[u8; 32]> {
        match (&self.inner, &self.artifact_digest) {
            (_, ArtifactDigest::Known(digest)) => Some(*digest),
            (_, ArtifactDigest::LazyShared(lazy)) => Some(
                *lazy
                    .1
                    .get_or_init(|| tensor_engine::sha256::sha256(&lazy.0)),
            ),
            (_, ArtifactDigest::LazyStatic(bytes, cell)) => {
                Some(*cell.get_or_init(|| tensor_engine::sha256::sha256(bytes)))
            }
            (Inner::Spec(spec), ArtifactDigest::Absent) => langfiles::builtin_digest(spec.name),
            (Inner::Engine { .. }, ArtifactDigest::Absent) => None,
        }
    }

    /// Prepared-behavior identity of the language file.
    #[must_use]
    pub fn prepared_identity(&self) -> Option<[u8; 32]> {
        self.engine().map(EngineLanguage::prepared_identity)
    }

    /// Load the language file for this handle.
    ///
    /// # Errors
    ///
    /// Returns [`LanguageActivationError`] if the language file is missing or invalid.
    pub fn activate(&self) -> Result<Self, LanguageActivationError> {
        match &self.inner {
            Inner::Engine { .. } => Ok(self.clone()),
            Inner::Spec(spec) => {
                let engine = langfiles::builtin(spec.name)?;
                let digest = langfiles::builtin_digest(spec.name);
                Ok(Self::from_engine(engine, Some(*spec), None, digest))
            }
        }
    }

    /// This handle's language file, loading a roster handle's shipped one.
    pub(super) fn activated_engine(&self) -> Result<Arc<EngineLanguage>, LanguageActivationError> {
        self.engine_owner().cloned()
    }

    fn engine_owner(&self) -> Result<&Arc<EngineLanguage>, LanguageActivationError> {
        match &self.inner {
            Inner::Engine { engine, .. } => Ok(engine),
            Inner::Spec(spec) => langfiles::builtin_ref(spec.name),
        }
    }

    fn descriptor_tags(&self) -> Option<&str> {
        if let Inner::Engine { descriptor: Some(descriptor), .. } = &self.inner
            && !descriptor.queries.tags.is_empty()
        {
            Some(&descriptor.queries.tags)
        } else {
            None
        }
    }

    fn builtin_spec(&self) -> Option<&'static LanguageSpec> {
        match &self.inner {
            Inner::Spec(spec) => Some(spec),
            Inner::Engine { engine, spec: Some(spec), .. }
                if langfiles::is_builtin(engine, spec.name) => Some(spec),
            Inner::Engine { .. } => None,
        }
    }

    /// A descriptor's tags query, or the language file's prepared pack.
    pub(super) fn tags(&self) -> Option<Cow<'static, Query>> {
        if let Some(source) = self.descriptor_tags() {
            return Query::new(self, source).ok().map(Cow::Owned);
        }
        if let Some(spec) = self.builtin_spec() {
            return langfiles::builtin_tags(spec.name).map(Cow::Borrowed);
        }
        self.engine()?.query_pack("tags")?.ok().map(|query| Cow::Owned(Query::from_engine(query)))
    }

    pub(super) fn tags_configuration(&self) -> Option<Result<Cow<'static, TagsConfiguration>, tags::Error>> {
        if self.descriptor_tags().is_none() && let Some(spec) = self.builtin_spec() {
            return langfiles::builtin_tags_configuration(spec).map(|config| config.map(Cow::Borrowed));
        }
        let tags = self.tags()?.into_owned();
        let locals = self.query_pack("locals").and_then(Result::ok);
        Some(TagsConfiguration::from_queries(self.clone(), tags, locals).map(Cow::Owned))
    }

    /// The prepared query pack `name` (`highlights`, `tags`, `locals`,
    /// `injections`, ...) this language's file carries, activated without
    /// compiling query text. `None` when the file carries no such pack.
    ///
    /// # Errors
    /// The language file or the pack does not load.
    pub fn query_pack(&self, name: &str) -> Option<Result<Query, LanguageActivationError>> {
        if let Some(spec) = self.builtin_spec()
            && let Some(cached) = langfiles::builtin_pack(spec.name, name)
        {
            return Some(cached.cloned());
        }
        let engine = match self.engine_owner() {
            Ok(engine) => engine,
            Err(error) => return Some(Err(error)),
        };
        let pack = engine.query_pack(name)?;
        Some(
            pack.map(Query::from_engine)
                .map_err(LanguageActivationError::from),
        )
    }

    /// Original `.scm` text of a bundled pack such as `highlights`, without
    /// executing or compiling it. `None` means no pack of that name.
    #[must_use]
    pub fn query_pack_text(&self, name: &str) -> Option<Result<&str, LanguageActivationError>> {
        let engine = match self.engine_owner() {
            Ok(engine) => engine,
            Err(error) => return Some(Err(error)),
        };
        engine
            .query_pack_text(name)
            .map(|text| text.map_err(LanguageActivationError::from))
    }

    /// Names of the prepared query packs this language's file carries, sorted.
    #[must_use]
    pub fn query_pack_names(&self) -> Vec<String> {
        self.engine_owner()
            .map(|engine| engine.queries.names().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// This handle's language file. A roster handle reads its shipped file,
    /// decoded once per process, so grammar metadata answers identically with
    /// or without a prior [`Self::activate`] — there is no activation step in
    /// the reference runtime.
    pub(super) fn engine(&self) -> Option<&EngineLanguage> {
        match &self.inner {
            Inner::Engine { engine, .. } => Some(engine),
            Inner::Spec(spec) => langfiles::builtin_static(spec.name).map(|engine| &**engine),
        }
    }

    /// Parse `src`. Native path — no [`crate::Parser`] object.
    ///
    /// `src` is bytes, as in the reference [`crate::Parser::parse`]: a `&str`,
    /// a `String`, a `&[u8]` and a `Vec<u8>` all parse, and bytes that are not
    /// UTF-8 are recognized the same way the reference recognizes them.
    ///
    /// # Panics
    /// When the language file is refused or the engine refuses `src`; the
    /// message carries the reason.
    #[must_use]
    pub fn parse(&self, src: impl AsRef<[u8]>) -> Tree {
        self.try_parse(src)
            .unwrap_or_else(|failure| panic!("language {}: {failure}", self.selection_name()))
    }

    /// Parse `src` without panicking on activation or engine refusal.
    ///
    /// # Errors
    ///
    /// Returns [`ParseFailure`] when the language file cannot be activated or
    /// the engine refuses `src`.
    pub fn try_parse(&self, src: impl AsRef<[u8]>) -> Result<Tree, ParseFailure> {
        let mut parser = super::Parser::new();
        parser.bind_language(self).map_err(ParseFailure::Language)?;
        parser.parse_bytes(src.as_ref(), None)
    }

    /// Outermost named construct that begins on `line` (1-indexed).
    #[must_use]
    pub fn construct_at_line(&self, src: &str, line: usize) -> Option<super::JobHit> {
        super::construct_at_line(self.clone(), src, line)
    }

    /// Read `path` and parse it as this language.
    ///
    /// The file is read as bytes, so a file that is not UTF-8 parses instead of
    /// failing on decode, exactly as [`Self::parse`] does.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if reading `path` fails.
    pub fn parse_file(&self, path: impl AsRef<std::path::Path>) -> std::io::Result<Tree> {
        let src = std::fs::read(path)?;
        Ok(self.parse(&src))
    }

    /// Detect language from `path` and parse the file.
    ///
    /// # Errors
    ///
    /// Returns an I/O error if reading `path` fails.
    pub fn parse_path(path: impl AsRef<std::path::Path>) -> std::io::Result<Option<Tree>> {
        let path = path.as_ref();
        let key = path.to_string_lossy();
        let Some(lang) = Self::from_path(&key) else {
            return Ok(None);
        };
        Ok(Some(lang.parse_file(path)?))
    }

    /// Declaration names and spans from the complete CST.
    #[must_use]
    pub fn items(&self, src: &str) -> Vec<NamedSpan> {
        self.try_parse(src.as_bytes())
            .map(|tree| tree.items())
            .unwrap_or_default()
    }

    /// Structural surface projected from the complete CST.
    #[must_use]
    pub fn surface(&self, src: &str) -> Surface {
        self.try_parse(src.as_bytes())
            .map(|tree| tree.surface())
            .unwrap_or_default()
    }

    /// Parse one byte window with included ranges. Invalid bounds error.
    ///
    /// # Errors
    ///
    /// Returns [`super::CompileSpanError`] if `[start, end)` is invalid or parsing is refused.
    pub fn compile_span(
        &self,
        src: &str,
        start: usize,
        end: usize,
    ) -> Result<Tree, super::CompileSpanError> {
        super::compile_span(self.clone(), src, start, end)
    }

    /// Number of node kinds (engine symbol-table entries). Zero without a language file.
    #[must_use]
    pub fn node_kind_count(&self) -> usize {
        self.engine().map_or(0, EngineLanguage::symbol_count)
    }

    /// Number of grammar observation states; older artifacts retain engine numbering.
    #[must_use]
    pub fn parse_state_count(&self) -> usize {
        self.engine().map_or(0, |e| {
            if e.public_states.is_empty() {
                e.table.state_count()
            } else {
                e.public_states.len()
            }
        })
    }

    /// Kind name for a symbol id. `None` for unknown ids or a handle with no
    /// language file.
    #[must_use]
    pub fn node_kind_for_id(&self, id: u16) -> Option<&str> {
        let engine = self.engine()?;
        (usize::from(id) < engine.symbol_count() || id == tensor_engine::language::ERROR)
            .then(|| engine.symbol_name(id))
    }

    /// Public symbol id of a kind name; zero when unknown.
    #[must_use]
    pub fn id_for_node_kind(&self, kind: &str, named: bool) -> u16 {
        self.engine()
            .and_then(|e| e.id_for_kind(kind, named))
            .unwrap_or(0)
    }

    /// Whether a symbol is named.
    #[must_use]
    pub fn node_kind_is_named(&self, id: u16) -> bool {
        self.engine().is_some_and(|e| e.is_named(id))
    }

    /// Whether a symbol is visible.
    #[must_use]
    pub fn node_kind_is_visible(&self, id: u16) -> bool {
        self.engine().is_some_and(|e| e.is_visible(id))
    }

    /// Whether a symbol is a declared supertype.
    #[must_use]
    pub fn node_kind_is_supertype(&self, id: u16) -> bool {
        self.engine().is_some_and(|e| e.is_supertype(id))
    }

    /// Number of field names.
    #[must_use]
    pub fn field_count(&self) -> usize {
        self.engine().map_or(0, EngineLanguage::field_count)
    }

    /// Field name for a field id. `None` for zero, unknown ids or a handle
    /// with no language file.
    #[must_use]
    pub fn field_name_for_id(&self, field_id: u16) -> Option<&str> {
        self.engine()?.field_name(field_id)
    }

    /// Field id for a field name.
    #[must_use]
    pub fn field_id_for_name(&self, field_name: impl AsRef<[u8]>) -> Option<std::num::NonZeroU16> {
        let name = core::str::from_utf8(field_name.as_ref()).ok()?;
        self.engine()
            .and_then(|e| e.field_id(name))
            .and_then(std::num::NonZeroU16::new)
    }

    /// Engine state after `id` from `state`: the nonterminal goto, else the
    /// terminal's shift target; zero when neither exists.
    #[must_use]
    pub fn next_state(&self, state: u16, id: u16) -> u16 {
        use tensor_engine::table::Action;
        self.engine()
            .and_then(|e| {
                if !e.public_states.is_empty() {
                    return Some(u32::from(e.public_states.next_state(state, id)));
                }
                let state = u32::from(state);
                e.table.goto(state, id).or_else(|| {
                    e.table
                        .actions(state, id)
                        .iter()
                        .find_map(|action| match action {
                            Action::Shift { state, .. } => Some(*state),
                            _ => None,
                        })
                })
            })
            .and_then(|next| u16::try_from(next).ok())
            .unwrap_or(0)
    }

    /// Iterator over the symbols with a parse action in engine `state`;
    /// `None` when the state does not exist.
    #[must_use]
    pub fn lookahead_iterator(&self, state: u16) -> Option<super::LookaheadIterator> {
        super::LookaheadIterator::new(self, state).ok()
    }
}

impl std::fmt::Display for LanguageActivationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(name) = self.not_embedded {
            return write_not_embedded(f, name);
        }
        match self.refusal {
            None => write!(f, "language has no language file"),
            Some((offset, reason)) => {
                write!(f, "language file refused at byte {offset}: {reason}")
            }
        }
    }
}
impl std::error::Error for LanguageActivationError {}

#[cfg(test)]
mod catalog_tests {
    use super::{Language, spec};

    #[test]
    fn named_lookup_matches_specs_and_constants() {
        for entry in spec::SPECS {
            assert_eq!(
                Language::named(entry.name).map(|lang| lang.selection_name().to_owned()),
                Some(entry.name.to_owned())
            );
        }
        assert!(Language::named("not-a-language").is_none());
        assert_eq!(Language::named("rust"), Some(Language::RUST));
        assert_eq!(Language::named("protobuf"), Some(Language::PROTOBUF));
        assert_eq!(Language::named("go_v0_20_0"), Some(Language::GO_V0_20_0));
    }
}
