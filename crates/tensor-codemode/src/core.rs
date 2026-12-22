//! Caller-owned core sessions over the existing storage, syntax and semantic
//! layers. Every operation is an ordinary call; the caller owns the cache and
//! chooses when to commit. No watcher, background worker or ambient state.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};
use tensor_cache::{Cache, Stats};
use tensor_epoch::{Catalog, EpochId, EpochRoot, EpochStore, RootError};
use tensor_identity::{OrbitId, Rename};
use tensor_index::{IngestError, Mutation, Workspace};
use tensor_lens::{Capsule, Fuel, Intent, Lens, View};
use tensor_syntax::Language;

/// A semantic edit's observable outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameResult {
    /// Stable definition identity, unchanged by the rename.
    pub orbit: OrbitId,
    /// Definition and reference name spans rewritten together.
    pub replacements: usize,
    /// Byte-preserving rendered source, including untouched bytes.
    pub source: Box<str>,
}

/// A structured core-call refusal.
#[derive(Debug)]
pub enum CoreError {
    /// Storage or immutable-root failure.
    Storage(RootError),
    /// Workspace ingest, update or render failure.
    Workspace(IngestError),
    /// Lens budget, target or evidence failure.
    Lens(tensor_lens::LensError),
    /// An edit requires a valid capsule for the current workspace.
    StaleCapsule,
    /// The caller did not grant enough node/token fuel.
    FuelDenied,
    /// A capsule containing ambiguities cannot authorize a semantic edit.
    Ambiguous,
    /// The name or path identifies no unique definition.
    UnknownDefinition,
    /// A name is empty or contains whitespace, making identifier rewriting
    /// ambiguous without a language-specific tokenizer.
    InvalidName,
    /// An exact source span is not valid UTF-8 or is otherwise invalid.
    InvalidSpan,
    /// No replacement was necessary.
    NoChange,
    /// The requested language is not in the shipped roster.
    UnknownLanguage,
    /// The rendered source cannot be parsed without errors.
    InvalidSyntax,
    /// The requested edit does not match the capsule's target.
    CapsuleTarget,
    /// The expected published parent changed; no state was overwritten.
    CommitConflict,
    /// The caller supplied a malformed numeric value.
    InvalidNumber,
    /// The caller supplied an unknown session handle.
    UnknownSession,
    /// The caller supplied an unknown operation or field.
    InvalidRequest(&'static str),
    /// A required text field is missing or has a different JSON type.
    InvalidField(&'static str),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => write!(f, "{error}"),
            Self::Workspace(error) => write!(f, "{error}"),
            Self::Lens(error) => write!(f, "{error}"),
            Self::StaleCapsule => f.write_str("capsule is stale for this workspace"),
            Self::FuelDenied => f.write_str("capsule fuel denied"),
            Self::Ambiguous => f.write_str("ambiguity must be resolved before mutation"),
            Self::UnknownDefinition => f.write_str("definition is missing or not unique"),
            Self::InvalidName => f.write_str("name must be nonempty and contain no whitespace"),
            Self::InvalidSpan => f.write_str("source span is invalid"),
            Self::NoChange => f.write_str("edit makes no change"),
            Self::UnknownLanguage => f.write_str("unknown language"),
            Self::InvalidSyntax => f.write_str("rendered source has syntax errors"),
            Self::CapsuleTarget => f.write_str("edit does not match capsule target"),
            Self::CommitConflict => f.write_str("published parent changed; commit refused"),
            Self::InvalidNumber => f.write_str("numeric request field is out of range"),
            Self::UnknownSession => f.write_str("unknown session handle"),
            Self::InvalidRequest(reason) => f.write_str(reason),
            Self::InvalidField(field) => write!(f, "request field {field} must be a string"),
        }
    }
}
impl std::error::Error for CoreError {}
impl From<RootError> for CoreError {
    fn from(error: RootError) -> Self {
        Self::Storage(error)
    }
}
impl From<IngestError> for CoreError {
    fn from(error: IngestError) -> Self {
        Self::Workspace(error)
    }
}
impl From<tensor_lens::LensError> for CoreError {
    fn from(error: tensor_lens::LensError) -> Self {
        Self::Lens(error)
    }
}
impl From<std::io::Error> for CoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Storage(RootError::Io(error))
    }
}

/// One caller-owned core session.
#[derive(Debug)]
pub struct CoreSession {
    store: EpochStore,
    workspace: Workspace,
    cache: Cache,
    languages: std::collections::BTreeMap<Box<str>, Language>,
    parent: Option<EpochId>,
    dirty: bool,
    epoch: u64,
}

impl CoreSession {
    /// Open the newest publication without rewriting the pointer.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Storage`] if the store cannot be initialized or
    /// the newest publication is damaged. An older root is never opened in its
    /// place: [`Self::open_at`] reads one, and [`EpochStore::repair`] goes back.
    pub fn open(directory: impl AsRef<Path>) -> Result<Self, CoreError> {
        let store = EpochStore::new(directory)?;
        match store.head()? {
            Some(id) => {
                let root = store.load(id)?;
                Self::from_root(store, id, &root)
            }
            None => Ok(Self::empty(store)),
        }
    }

    /// Open one immutable historical root without changing the published pointer.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Storage`] if the store or root `id` cannot be
    /// loaded or decoded.
    pub fn open_at(directory: impl AsRef<Path>, id: EpochId) -> Result<Self, CoreError> {
        let store = EpochStore::new(directory)?;
        let root = store.load(id)?;
        Self::from_root(store, id, &root)
    }

    /// Reload the committed workspace without rewinding this session's lease clock.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Storage`] if the committed root cannot be reopened.
    pub fn reopen(&mut self) -> Result<(), CoreError> {
        let mut replacement = Self::open(self.store_path())?;
        replacement.epoch = self.epoch.saturating_add(1);
        replacement.languages = self.languages.clone();
        replacement.languages.retain(|path, language| {
            replacement
                .workspace
                .file(path)
                .is_some_and(|file| matches_file(file, language))
        });
        *self = replacement;
        Ok(())
    }

    fn empty(store: EpochStore) -> Self {
        Self {
            store,
            workspace: Workspace::new(),
            cache: Cache::new(),
            languages: BTreeMap::new(),
            parent: None,
            dirty: false,
            epoch: 0,
        }
    }

    fn from_root(store: EpochStore, id: EpochId, root: &EpochRoot) -> Result<Self, CoreError> {
        let bytes = store.vault().get(root.vault_root())?;
        let workspace = Workspace::decode(&bytes).map_err(|error| {
            RootError::Decode(match error {
                tensor_index::OpenError::Io(_) => "workspace root io failure",
                tensor_index::OpenError::DigestMismatch => "workspace digest mismatch",
                tensor_index::OpenError::Decode(reason) => reason,
            })
        })?;
        Ok(Self {
            store,
            workspace,
            cache: Cache::new(),
            languages: BTreeMap::new(),
            parent: Some(id),
            dirty: false,
            epoch: 1,
        })
    }

    /// Supply the grammar for an indexed file after opening a fresh session.
    /// Its name and recorded artifact identity must match; facts do not change.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::UnknownLanguage`], [`IngestError::MissingPath`], or
    /// [`IngestError::LanguageChanged`] if `path` is missing or mismatches.
    pub fn provide_language(&mut self, path: &str, language: &Language) -> Result<(), CoreError> {
        let language = language
            .activate()
            .map_err(|_| CoreError::UnknownLanguage)?;
        let file = self.workspace.file(path).ok_or(IngestError::MissingPath)?;
        if !matches_file(file, &language) {
            return Err(CoreError::Workspace(IngestError::LanguageChanged));
        }
        self.languages.insert(path.into(), language);
        Ok(())
    }

    fn language_for(&self, path: &str) -> Result<Language, CoreError> {
        let file = self.workspace.file(path).ok_or(IngestError::MissingPath)?;
        let language = self
            .languages
            .get(path)
            .cloned()
            .or_else(|| Language::named(file.language()))
            .ok_or(CoreError::UnknownLanguage)?
            .activate()
            .map_err(|_| CoreError::UnknownLanguage)?;
        if !matches_file(file, &language) {
            return Err(CoreError::Workspace(IngestError::LanguageChanged));
        }
        Ok(language)
    }

    /// Current workspace facts.
    #[must_use]
    pub const fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// Published root this session expects as its next parent.
    #[must_use]
    pub const fn current(&self) -> Option<EpochId> {
        self.parent
    }

    /// Store path, useful for external package/process calls.
    #[must_use]
    pub fn store_path(&self) -> PathBuf {
        self.store
            .vault()
            .root()
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    }

    /// Parse and index one new file.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::UnknownLanguage`], [`CoreError::InvalidSyntax`], or
    /// [`CoreError::Workspace`] if ingestion is refused.
    pub fn ingest(
        &mut self,
        path: &str,
        language: &Language,
        source: &str,
    ) -> Result<(), CoreError> {
        let (language, _) = parse_clean(language, source)?;
        self.workspace.ingest(path, &language, source)?;
        self.languages.insert(path.into(), language);
        self.dirty = true;
        self.epoch = self.epoch.saturating_add(1);
        Ok(())
    }

    /// Attach externally validated cross-file evidence and invalidate old views.
    ///
    /// # Errors
    ///
    /// Currently infallible; returns `Result` for uniform session-call handling.
    pub fn ingest_cross_bindings(
        &mut self,
        records: &[tensor_index::ExternalWorkspaceBinding],
    ) -> Result<tensor_index::WorkspaceBindingReport, CoreError> {
        let report = self.workspace.ingest_cross_bindings(records);
        self.cache.invalidate(self.workspace.fingerprint());
        self.dirty = true;
        self.epoch = self.epoch.saturating_add(1);
        Ok(report)
    }

    /// Materialize one lens through this session's call-scoped causal cache.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Lens`] if the target is absent or exceeds `budget`.
    pub fn lens(&mut self, lens: Lens, name: &str, budget: usize) -> Result<View, CoreError> {
        Ok(self
            .cache
            .get_or_materialize(&self.workspace, lens, name, budget)?)
    }

    pub(crate) fn check_token_budget(
        &self,
        lens: Lens,
        name: &str,
        budget: usize,
        tokens: Option<usize>,
    ) -> Result<(), CoreError> {
        if let Some(tokens) = tokens
            && lens.plan(&self.workspace, name, budget)?.estimated_tokens > tokens
        {
            return Err(CoreError::Lens(tensor_lens::LensError::TokenBudgetExceeded));
        }
        Ok(())
    }

    /// Publish a lens view with explicit fuel and an epoch lease.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::Lens`] if the target is absent or exceeds `budget`
    /// or `tokens`.
    pub fn capsule(
        &mut self,
        lens: Lens,
        name: &str,
        budget: usize,
        tokens: Option<usize>,
        expires_epoch: u64,
    ) -> Result<Capsule, CoreError> {
        self.check_token_budget(lens, name, budget, tokens)?;
        let tokens = tokens.unwrap_or(usize::MAX);
        let view = self.lens(lens, name, budget)?;
        let fuel = Fuel {
            nodes: budget,
            tokens,
        };
        Ok(Capsule::new(
            view,
            expires_epoch,
            Intent {
                lens,
                name: name.into(),
                budget,
                tokens: Some(tokens),
            },
            fuel,
            self.workspace.ambiguities().len(),
        ))
    }

    /// Rename one unique definition and its bound reference name spans.
    /// The private candidate preserves each file's grammar and untouched bytes.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError`] if the capsule is stale/unauthorized, the name is
    /// invalid, references are ambiguous, or any rendered file fails syntax
    /// validation.
    pub fn rename(
        &mut self,
        mut capsule: Capsule,
        path: &str,
        old: &str,
        new: &str,
    ) -> Result<RenameResult, CoreError> {
        self.authorize(&mut capsule, path, old)?;
        if new.is_empty() || new.chars().any(char::is_whitespace) {
            return Err(CoreError::InvalidName);
        }
        let definitions: Vec<_> = self
            .workspace
            .definitions(old)
            .into_iter()
            .filter(|definition| definition.path == path)
            .collect();
        let [definition] = definitions.as_slice() else {
            return Err(CoreError::UnknownDefinition);
        };
        let orbit = definition.orbit.id();
        let target_name = definition.orbit.name_span();
        let target_start = target_name.start;
        let edits = self.collect_rename_edits(path, orbit, target_name)?;
        let mut candidate = self.workspace.clone();
        let mut replacements = 0;
        let mut rendered_source = None;
        for group in edits.chunk_by(|a, b| a.0 == b.0) {
            let edit_path = &group[0].0;
            let (count, target_source) = self.apply_rename_group(
                &mut candidate,
                edit_path,
                group,
                RenameContext {
                    target_path: path,
                    orbit,
                    target_start,
                    old,
                    new,
                },
            )?;
            replacements += count;
            if let Some(source) = target_source {
                rendered_source = Some(source);
            }
        }
        let source = rendered_source.ok_or(CoreError::CapsuleTarget)?;
        self.install(candidate);
        Ok(RenameResult {
            orbit,
            replacements,
            source,
        })
    }

    fn collect_rename_edits(
        &self,
        path: &str,
        orbit: OrbitId,
        target_name: Range<usize>,
    ) -> Result<Vec<RenameEdit>, CoreError> {
        let mut edits = vec![(Box::from(path), target_name)];
        for (reference_path, reference_file) in self.workspace.files() {
            let external: Vec<_> = reference_file
                .bindings()
                .iter()
                .filter(|binding| binding.target() == orbit)
                .map(tensor_identity::Corroboration::span)
                .collect();
            let other: BTreeSet<_> = reference_file
                .bindings()
                .iter()
                .filter(|binding| binding.target() != orbit)
                .map(|binding| {
                    let span = binding.span();
                    (span.start, span.end)
                })
                .collect();
            if external
                .iter()
                .any(|span| other.contains(&(span.start, span.end)))
            {
                return Err(CoreError::Ambiguous);
            }
            if !external.is_empty() {
                edits.extend(
                    external
                        .into_iter()
                        .map(|span| (Box::from(reference_path), span)),
                );
                continue;
            }
            edits.extend(
                reference_file
                    .index()
                    .relations()
                    .iter()
                    .filter(|relation| relation.target() == orbit)
                    .filter(|relation| {
                        let span = relation.name_span();
                        !other.contains(&(span.start, span.end))
                    })
                    .map(tensor_identity::Relation::name_span)
                    .map(|span| (Box::from(reference_path), span)),
            );
        }
        edits.sort_unstable_by(|a, b| (&a.0, a.1.start, a.1.end).cmp(&(&b.0, b.1.start, b.1.end)));
        edits.dedup();
        Ok(edits)
    }

    fn apply_rename_group(
        &self,
        candidate: &mut Workspace,
        edit_path: &str,
        group: &[(Box<str>, Range<usize>)],
        ctx: RenameContext<'_>,
    ) -> Result<(usize, Option<Box<str>>), CoreError> {
        let file = self
            .workspace
            .file(edit_path)
            .ok_or(IngestError::MissingPath)?;
        let language = self.language_for(edit_path)?;
        let rendered = render_replacements(file.source(), ctx.old, ctx.new, group)?;
        if rendered == file.source() {
            return Err(CoreError::NoChange);
        }
        let (language, tree) = parse_clean(&language, &rendered)?;
        let mut target_source = None;
        let mutation = if edit_path == ctx.target_path {
            let target_start = group
                .iter()
                .take_while(|(_, span)| span.end <= ctx.target_start)
                .try_fold(ctx.target_start, |byte, (_, span)| {
                    byte.checked_sub(span.len())
                        .and_then(|byte| byte.checked_add(ctx.new.len()))
                        .ok_or(CoreError::InvalidSpan)
                })?;
            let probe = tensor_identity::Index::build(ctx.target_path, &tree, rendered.as_bytes())
                .map_err(IngestError::from)?;
            let new_orbits: Vec<_> = probe
                .orbits()
                .iter()
                .filter(|candidate| {
                    candidate.name() == ctx.new && candidate.name_span().start == target_start
                })
                .collect();
            let [new_orbit] = new_orbits.as_slice() else {
                return Err(CoreError::UnknownDefinition);
            };
            let source: Box<str> = rendered.into();
            target_source = Some(source.clone());
            Mutation::Rename {
                path: ctx.target_path.into(),
                source,
                renames: vec![Rename {
                    from: ctx.orbit,
                    to: new_orbit.span(),
                }],
            }
        } else {
            Mutation::Replace {
                path: edit_path.into(),
                source: rendered.into(),
            }
        };
        *candidate = mutation.apply(candidate, &language)?;
        Ok((group.len(), target_source))
    }

    /// Apply an explicitly supplied full-file replacement as a private branch.
    /// A new epoch must still be committed explicitly.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::UnknownLanguage`], [`CoreError::InvalidSyntax`], or
    /// [`CoreError::Workspace`] if replacement fails.
    pub fn replace(
        &mut self,
        path: &str,
        language: &Language,
        source: &str,
    ) -> Result<(), CoreError> {
        let (language, _) = parse_clean(language, source)?;
        let mut branch = tensor_index::Branch::new(&self.workspace);
        branch.push(Mutation::Replace {
            path: path.into(),
            source: source.into(),
        });
        let candidate = branch.materialize(&language)?;
        self.languages.insert(path.into(), language);
        self.install(candidate);
        Ok(())
    }

    fn authorize(&self, capsule: &mut Capsule, path: &str, old: &str) -> Result<(), CoreError> {
        if !capsule.valid(&self.workspace, self.epoch) {
            return Err(CoreError::StaleCapsule);
        }
        if capsule.ambiguous() {
            return Err(CoreError::Ambiguous);
        }
        let orbit = capsule
            .view
            .nodes
            .iter()
            .find(|node| node.name.as_ref() == old && node.path.as_ref() == path)
            .map(|node| node.orbit)
            .ok_or(CoreError::CapsuleTarget)?;
        if capsule.intent.name.as_ref() != old || capsule.intent.lens != Lens::Definitions {
            return Err(CoreError::CapsuleTarget);
        }
        let requested = Fuel {
            nodes: 1,
            tokens: old.len(),
        };
        if !capsule.spend(requested) {
            return Err(CoreError::FuelDenied);
        }
        let file = self.workspace.file(path).ok_or(IngestError::MissingPath)?;
        if file
            .index()
            .ambiguities()
            .iter()
            .any(|ambiguity| ambiguity.name() == old && ambiguity.candidates().contains(&orbit))
        {
            return Err(CoreError::Ambiguous);
        }
        Ok(())
    }

    fn install(&mut self, candidate: Workspace) {
        self.cache.invalidate(self.workspace.fingerprint());
        self.workspace = candidate;
        self.dirty = true;
        self.epoch = self.epoch.saturating_add(1);
    }

    /// Commit the current candidate as a complete immutable workspace segment.
    /// The previous pointer remains authoritative if staging or publication fails.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::InvalidRequest`] if nothing is committed or dirty,
    /// [`CoreError::CommitConflict`] if the published parent changed, or
    /// [`CoreError::Storage`] on vault/epoch failure.
    pub fn commit(&mut self) -> Result<EpochId, CoreError> {
        if !self.dirty {
            return self
                .parent
                .ok_or(CoreError::InvalidRequest("empty session has no root"));
        }
        let bytes = self.workspace.bytes();
        let segment = self.store.vault().put(&bytes)?;
        let receipt = self.store.vault().put(&self.workspace.digest())?;
        let root = self.store.root(
            self.parent,
            segment,
            &Catalog::new(vec![segment])?,
            &Catalog::new(Vec::new())?,
            receipt,
        )?;
        match self.store.commit_recovered(&root, self.parent) {
            Ok(id) => {
                self.parent = Some(id);
                self.dirty = false;
                Ok(id)
            }
            Err(RootError::Conflict) => Err(CoreError::CommitConflict),
            Err(error) => Err(CoreError::Storage(error)),
        }
    }

    /// Cache accounting for the current caller-owned session.
    #[must_use]
    pub const fn cache_stats(&self) -> Stats {
        self.cache.stats()
    }

    /// Current call-scoped epoch counter.
    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }
}

type RenameEdit = (Box<str>, Range<usize>);

fn matches_file(file: &tensor_index::File, language: &Language) -> bool {
    file.language() == language.selection_name()
        && file.index().language_digest() == tensor_identity::language_identity(language)
}

fn parse_clean(language: &Language, source: &str) -> Result<(Language, tensor_syntax::Tree), CoreError> {
    let language = language
        .activate()
        .map_err(|_| CoreError::UnknownLanguage)?;
    let tree = language
        .try_parse(source)
        .map_err(|_| CoreError::InvalidSyntax)?;
    if tree.has_error() {
        return Err(CoreError::InvalidSyntax);
    }
    Ok((language, tree))
}

#[derive(Clone, Copy)]
struct RenameContext<'a> {
    target_path: &'a str,
    orbit: OrbitId,
    target_start: usize,
    old: &'a str,
    new: &'a str,
}

fn render_replacements(
    source: &str,
    old: &str,
    new: &str,
    edits: &[(Box<str>, Range<usize>)],
) -> Result<String, CoreError> {
    let mut rendered = String::with_capacity(source.len());
    let mut cursor = 0;
    for (_, span) in edits {
        let text = source
            .get(span.start..span.end)
            .ok_or(CoreError::InvalidSpan)?;
        if text != old {
            return Err(CoreError::InvalidSpan);
        }
        rendered.push_str(
            source
                .get(cursor..span.start)
                .ok_or(CoreError::InvalidSpan)?,
        );
        rendered.push_str(new);
        cursor = span.end;
    }
    rendered.push_str(source.get(cursor..).ok_or(CoreError::InvalidSpan)?);
    Ok(rendered)
}
