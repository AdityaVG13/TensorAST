//! Universal, optional external evidence over the Language Server Protocol.
//!
//! One client serves every language. [`LspProvider`] supplies process and
//! language identity as data; `TensorAST` supplies structural candidate spans and
//! validates every returned fact before it becomes E3 evidence. A server runs
//! for one collection, or for the lifetime of a caller-owned [`LspSession`]. No
//! parser, type checker, language-specific protocol branch or background daemon
//! lives in this crate.

#![forbid(unsafe_code)]

mod client;
mod protocol;

use client::{Client, RequestOutcome, encode_change, encode_close, encode_open};
use protocol::{
    LineIndex, PositionEncoding, TextDocumentSyncMode, bound, canonical, decode_position, file_uri,
    hover_text, locations, normalize_file_uri, ready_notification, required_text,
    resolve_workspace_file, source_text, uri_path, workspace_path,
};
pub use tensor_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tensor_identity::{ExternalField, FieldReport};
use tensor_index::{ExternalWorkspaceBinding, IngestError, Workspace, WorkspaceBindingReport};

/// Process and language identity for one LSP server, without executable
/// language-specific behavior.
#[derive(Clone, Debug, PartialEq)]
pub struct LspProvider {
    name: Box<str>,
    pub(crate) program: Box<str>,
    pub(crate) arguments: Vec<Box<str>>,
    pub(crate) environment: BTreeMap<Box<str>, Box<str>>,
    pub(crate) language_id: Box<str>,
    pub(crate) workspace_languages: Vec<Box<str>>,
    pub(crate) initialization_options: Option<Value>,
    pub(crate) capabilities: Option<Value>,
    pub(crate) ready_notification: Option<ReadyNotification>,
}

/// A provider-declared readiness notification, expressed without executable
/// language-specific code.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadyNotification {
    /// LSP notification method.
    pub method: Box<str>,
    /// JSON pointer to compare, for example `/params/quiescent`.
    pub value_pointer: Box<str>,
    /// Required JSON value.
    pub expected: Value,
}

impl LspProvider {
    /// A provider using `program` as its evidence-provenance name.
    #[must_use]
    pub fn new(program: impl Into<Box<str>>, language_id: impl Into<Box<str>>) -> Self {
        let program = program.into();
        Self {
            name: program.clone(),
            program,
            arguments: Vec::new(),
            environment: BTreeMap::new(),
            language_id: language_id.into(),
            workspace_languages: Vec::new(),
            initialization_options: None,
            capabilities: None,
            ready_notification: None,
        }
    }

    /// Parse provider data. Required fields are `program` and `languageId`;
    /// optional fields are `name`, `arguments`, `environment`,
    /// `workspaceLanguages`, `initializationOptions`, `capabilities` and
    /// `readyNotification`.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON, missing or empty identities, or
    /// arguments, workspace languages, and environment values that are not
    /// strings.
    pub fn from_json(input: &str) -> Result<Self, AdapterError> {
        let value: Value = tensor_json::from_str(input)
            .map_err(|error| AdapterError::new(format!("provider JSON: {error}")))?;
        let object = value
            .as_object()
            .ok_or_else(|| AdapterError::new("provider must be an object"))?;
        let program = required_text(object.get("program"), "program")?;
        let language_id = required_text(object.get("languageId"), "languageId")?;
        let name = object.get("name").map_or(Ok(program.clone()), |value| {
            required_text(Some(value), "name")
        })?;
        let arguments = object.get("arguments").map_or(Ok(Vec::new()), |value| {
            value
                .as_array()
                .ok_or_else(|| AdapterError::new("provider arguments must be an array"))?
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(Into::into)
                        .ok_or_else(|| AdapterError::new("provider argument must be a string"))
                })
                .collect()
        })?;
        let mut environment = BTreeMap::new();
        if let Some(value) = object.get("environment") {
            for (key, value) in value
                .as_object()
                .ok_or_else(|| AdapterError::new("provider environment must be an object"))?
            {
                environment.insert(
                    key.as_str().into(),
                    value
                        .as_str()
                        .ok_or_else(|| AdapterError::new("environment value must be a string"))?
                        .into(),
                );
            }
        }
        let workspace_languages = object
            .get("workspaceLanguages")
            .map_or(Ok(Vec::new()), |value| {
                value
                    .as_array()
                    .ok_or_else(|| {
                        AdapterError::new("provider workspaceLanguages must be an array")
                    })?
                    .iter()
                    .map(|value| required_text(Some(value), "workspaceLanguages entry"))
                    .collect()
            })?;
        let ready_notification = object
            .get("readyNotification")
            .map(ready_notification)
            .transpose()?;
        Ok(Self {
            name,
            program,
            arguments,
            environment,
            language_id,
            workspace_languages,
            initialization_options: object.get("initializationOptions").cloned(),
            capabilities: object.get("capabilities").cloned(),
            ready_notification,
        })
    }

    /// Stable provenance name attached to evidence records.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Replace server arguments.
    #[must_use]
    pub fn with_arguments<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<Box<str>>,
    {
        self.arguments = arguments.into_iter().map(Into::into).collect();
        self
    }

    /// Add one explicit server environment variable.
    #[must_use]
    pub fn with_environment(
        mut self,
        key: impl Into<Box<str>>,
        value: impl Into<Box<str>>,
    ) -> Self {
        self.environment.insert(key.into(), value.into());
        self
    }

    /// Supply the standard LSP `initializationOptions` value.
    #[must_use]
    pub fn with_initialization_options(mut self, options: Value) -> Self {
        self.initialization_options = Some(options);
        self
    }

    /// Declare additional client capabilities merged into the standard set.
    #[must_use]
    pub fn with_capabilities(mut self, capabilities: Value) -> Self {
        self.capabilities = Some(capabilities);
        self
    }

    /// Declare the notification that indicates initial semantic readiness.
    /// No provider is required to have one.
    #[must_use]
    pub fn with_ready_notification(
        mut self,
        method: impl Into<Box<str>>,
        value_pointer: impl Into<Box<str>>,
        expected: Value,
    ) -> Self {
        self.ready_notification = Some(ReadyNotification {
            method: method.into(),
            value_pointer: value_pointer.into(),
            expected,
        });
        self
    }

    /// Restrict reusable [`LspSession`] synchronization to workspace files
    /// whose `File::language()` matches one of `languages`.
    ///
    /// When empty (the default), every file in the workspace is synced to the
    /// server stamped with `languageId`.
    #[must_use]
    pub fn with_workspace_languages<I, S>(mut self, languages: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<Box<str>>,
    {
        self.workspace_languages = languages.into_iter().map(Into::into).collect();
        self
    }

    pub(crate) fn matches_workspace_language(&self, language: &str) -> bool {
        self.workspace_languages.is_empty()
            || self
                .workspace_languages
                .iter()
                .any(|allowed| allowed.as_ref() == language)
    }

    fn validate(&self) -> Result<(), AdapterError> {
        if self.name.is_empty() || self.program.is_empty() || self.language_id.is_empty() {
            return Err(AdapterError::new(
                "provider name, program and languageId must be nonempty",
            ));
        }
        if self
            .workspace_languages
            .iter()
            .any(|language| language.is_empty())
        {
            return Err(AdapterError::new(
                "provider workspaceLanguages entries must be nonempty",
            ));
        }
        Ok(())
    }
}

/// Resource bounds for one complete evidence call, including server startup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdapterLimits {
    /// Wall-clock deadline shared by every request in the call.
    pub timeout: Duration,
    /// Largest accepted LSP message body.
    pub max_message_bytes: usize,
}

impl Default for AdapterLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_message_bytes: 1024 * 1024,
        }
    }
}

/// One configured universal evidence adapter.
#[derive(Clone, Debug)]
pub struct LspAdapter {
    provider: LspProvider,
    limits: AdapterLimits,
}

impl LspAdapter {
    /// Create an adapter with default call and message bounds.
    #[must_use]
    pub const fn new(provider: LspProvider) -> Self {
        Self {
            provider,
            limits: AdapterLimits {
                timeout: Duration::from_secs(30),
                max_message_bytes: 1024 * 1024,
            },
        }
    }

    /// Replace resource bounds.
    #[must_use]
    pub const fn with_limits(mut self, limits: AdapterLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Provider configuration used by this adapter.
    #[must_use]
    pub const fn provider(&self) -> &LspProvider {
        &self.provider
    }

    /// Collect definitions for structural references and signatures for
    /// structural definitions in one workspace file.
    ///
    /// Cross-file positions are decoded against the workspace's exact source,
    /// not against files that may have changed on disk. A result outside the
    /// workspace is omitted and counted, never attached to a guessed target.
    /// The workspace is not modified. No server is spawned without candidates.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid provider data or limits, an unknown path,
    /// process/protocol failures, timeout, or an oversized response.
    pub fn collect(
        &self,
        workspace: &Workspace,
        project: &Path,
        path: &str,
    ) -> Result<EvidenceBatch, AdapterError> {
        self.provider.validate()?;
        if self.limits.timeout.is_zero() || self.limits.max_message_bytes == 0 {
            return Err(AdapterError::new("adapter limits must be nonzero"));
        }
        let file = workspace
            .file(path)
            .ok_or_else(|| AdapterError::new(format!("workspace path is absent: {path}")))?;
        let source = file.source();
        let references: Vec<Range<usize>> = file
            .index()
            .references()
            .iter()
            .map(tensor_identity::Reference::name_span)
            .collect();
        let targets: Vec<Range<usize>> = file
            .index()
            .orbits()
            .iter()
            .map(tensor_identity::Orbit::name_span)
            .collect();
        let project = canonical(project)?;
        let document_path = canonical(&project.join(path))?;
        let mut evidence = EvidenceBatch {
            provider: self.provider.name.clone(),
            frontier: workspace.fingerprint(),
            source: path.into(),
            bindings: Vec::new(),
            fields: Vec::new(),
            omitted: 0,
        };
        if references.is_empty() && targets.is_empty() {
            return Ok(evidence);
        }
        verify_disk_sync(workspace, &project)?;
        let mut client = Client::spawn(&self.provider, &project, self.limits)?;
        let (encoding, _) = client.initialize(&project, false)?;
        let document_uri = file_uri(&document_path)?;
        client.open(&document_uri, source)?;
        client.wait_ready()?;
        let ctx = CollectionContext {
            workspace,
            project: &project,
            path,
            source,
            lines: LineIndex::new(source),
            document_uri: &document_uri,
            encoding,
            provider_name: &self.provider.name,
            uri_to_path: None,
            excluded_paths: None,
            excluded_baseline: None,
        };
        collect_definitions(&mut client, &ctx, &references, &mut evidence)?;
        collect_signatures(&mut client, &ctx, &targets, &mut evidence)?;
        Ok(evidence)
    }

    /// Collect and validate one file's evidence, then ingest only accepted
    /// records into the workspace.
    ///
    /// # Errors
    ///
    /// Returns collection errors without modifying the workspace, or an
    /// ingestion error if the source file disappeared before validation.
    pub fn ingest(
        &self,
        workspace: &mut Workspace,
        project: &Path,
        path: &str,
    ) -> Result<EvidenceReport, AdapterError> {
        self.collect(workspace, project, path)?.apply(workspace)
    }

    /// Start one caller-owned reusable LSP session rooted at `project`.
    ///
    /// Unlike one-shot [`LspAdapter::collect`], an [`LspSession`] keeps the
    /// language server process alive across edits, tracks opened document
    /// versions, and sends `textDocument/didOpen`, full-text
    /// `textDocument/didChange`, and `textDocument/didClose` notifications
    /// without rereading every workspace file from disk on each edit.
    ///
    /// The server must advertise `textDocumentSync` support for open/close and
    /// full (`1`) or incremental (`2`) change notifications (explicit
    /// `"openClose": true` is required for the object form); otherwise session
    /// startup fails closed so stale disk state is never mistaken for in-memory
    /// edits.
    ///
    /// Dropping the returned session kills and waits for the server process.
    ///
    /// # Errors
    ///
    /// Returns an error for invalid provider data or limits, project
    /// canonicalization failure, process spawn failure, unsupported server
    /// `textDocumentSync`, or `initialize` protocol/timeout errors.
    pub fn session(&self, project: &Path) -> Result<LspSession, AdapterError> {
        self.provider.validate()?;
        if self.limits.timeout.is_zero() || self.limits.max_message_bytes == 0 {
            return Err(AdapterError::new("adapter limits must be nonzero"));
        }
        let project = canonical(project)?;
        let mut client = Client::spawn(&self.provider, &project, self.limits)?;
        let (encoding, sync_mode) = client.initialize(&project, true)?;
        let sync_mode = sync_mode.ok_or_else(|| {
            AdapterError::new("server does not advertise textDocumentSync capability")
        })?;
        Ok(LspSession {
            provider: self.provider.clone(),
            limits: self.limits,
            project,
            client,
            encoding,
            sync_mode,
            documents: BTreeMap::new(),
            excluded_paths: BTreeMap::new(),
            excluded_baseline: BTreeMap::new(),
            uri_to_path: BTreeMap::new(),
            uncollectable: BTreeMap::new(),
            ready: false,
            poisoned: false,
        })
    }
}

type SourceFingerprint = ([u8; 32], u32);

struct OpenDocument {
    uri: Box<str>,
    version: i32,
    source_digest: [u8; 32],
    source_len: u32,
    end_position: (u32, u32),
}

/// One caller-owned reusable LSP session that synchronizes workspace edits via
/// `didOpen`, full-document `didChange` (unranged for full sync, ranged for
/// incremental sync), and `didClose` without restarting the server.
pub struct LspSession {
    provider: LspProvider,
    limits: AdapterLimits,
    project: PathBuf,
    client: Client,
    encoding: PositionEncoding,
    sync_mode: TextDocumentSyncMode,
    documents: BTreeMap<Box<str>, OpenDocument>,
    excluded_paths: BTreeMap<Box<str>, PathBuf>,
    excluded_baseline: BTreeMap<Box<str>, SourceFingerprint>,
    uri_to_path: BTreeMap<Box<str>, Box<str>>,
    uncollectable: BTreeMap<Box<str>, Box<str>>,
    ready: bool,
    poisoned: bool,
}

impl fmt::Debug for LspSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LspSession")
            .field("provider", &self.provider.name)
            .field("project", &self.project)
            .field("open_documents", &self.documents.len())
            .field("ready", &self.ready)
            .field("poisoned", &self.poisoned)
            .finish_non_exhaustive()
    }
}

impl LspSession {
    /// Provider configuration used by this session.
    #[must_use]
    pub const fn provider(&self) -> &LspProvider {
        &self.provider
    }

    /// Canonical project root used by this session.
    #[must_use]
    pub fn project(&self) -> &Path {
        &self.project
    }

    /// Number of workspace documents currently open on the server.
    #[must_use]
    pub fn open_document_count(&self) -> usize {
        self.documents.len()
    }

    /// Last LSP document version sent for `path`, if currently open.
    #[must_use]
    pub fn document_version(&self, path: &str) -> Option<i32> {
        self.documents.get(path).map(|doc| doc.version)
    }

    /// Whether this session has been poisoned by a prior protocol or transport
    /// error.
    #[must_use]
    pub const fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Synchronize the server's open documents with `workspace` in memory.
    ///
    /// Sends `textDocument/didClose` for removed files, `textDocument/didOpen`
    /// for new files, and full-text `textDocument/didChange` (incremented
    /// version) only for files whose in-memory digest or length changed since
    /// the prior sync. Unchanged files emit no notifications and disk is never
    /// reread. When `workspaceLanguages` is configured on the provider, only
    /// matching files are synchronized; otherwise every workspace file is
    /// synced under `languageId`.
    ///
    /// Incoming server notifications are drained and server-to-client requests
    /// are serviced during synchronization. If the provider declares a
    /// `readyNotification`, initial readiness is observed once on or before
    /// the first non-empty sync.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is poisoned from an earlier protocol
    /// failure, a workspace path is invalid/escapes `project`/collides on
    /// canonical URI, an outbound notification exceeds `max_message_bytes`, a
    /// document version overflows, or the server fails/times out while syncing.
    pub fn sync(&mut self, workspace: &Workspace) -> Result<(), AdapterError> {
        self.ensure_healthy()?;
        let plan = self.plan_sync(workspace)?;
        self.client.reset_deadline(self.limits.timeout)?;
        let result = self.execute_sync(plan);
        if result.is_err() {
            self.poisoned = true;
            self.client.kill_and_reap();
        }
        result
    }

    /// Synchronize `workspace` edits into the running server and collect
    /// definitions and signatures for `path` without restarting the server or
    /// rereading unchanged files from disk.
    ///
    /// Even when `path` has no reference or definition candidates, `path` and
    /// `workspace` are still validated and synchronized before returning an
    /// empty batch without sending `definition` or `hover` requests.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is poisoned, `path` is absent from
    /// `workspace` or excluded by `workspaceLanguages`, a workspace path is
    /// invalid/escapes `project`/collides on canonical URI, or any protocol,
    /// timeout, or message-size failure occurs.
    pub fn collect(
        &mut self,
        workspace: &Workspace,
        path: &str,
    ) -> Result<EvidenceBatch, AdapterError> {
        self.ensure_healthy()?;
        let file = workspace
            .file(path)
            .ok_or_else(|| AdapterError::new(format!("workspace path is absent: {path}")))?;
        if !self.provider.matches_workspace_language(file.language()) {
            return Err(AdapterError::new(format!(
                "workspace file language {} is excluded by provider workspaceLanguages",
                file.language()
            )));
        }
        let source = file.source();
        let references: Vec<Range<usize>> = file
            .index()
            .references()
            .iter()
            .map(tensor_identity::Reference::name_span)
            .collect();
        let targets: Vec<Range<usize>> = file
            .index()
            .orbits()
            .iter()
            .map(tensor_identity::Orbit::name_span)
            .collect();
        let mut evidence = EvidenceBatch {
            provider: self.provider.name.clone(),
            frontier: workspace.fingerprint(),
            source: path.into(),
            bindings: Vec::new(),
            fields: Vec::new(),
            omitted: 0,
        };
        let plan = self.plan_sync(workspace)?;
        if let Some(reason) = plan.uncollectable.get(path) {
            return Err(AdapterError::new(reason.clone()));
        }
        self.client.reset_deadline(self.limits.timeout)?;
        let result = (|| {
            self.execute_sync(plan)?;
            if references.is_empty() && targets.is_empty() {
                return Ok(evidence);
            }
            let document_uri = self
                .documents
                .get(path)
                .ok_or_else(|| AdapterError::new(format!("workspace path is absent: {path}")))?
                .uri
                .clone();
            let ctx = CollectionContext {
                workspace,
                project: &self.project,
                path,
                source,
                lines: LineIndex::new(source),
                document_uri: &document_uri,
                encoding: self.encoding,
                provider_name: &self.provider.name,
                uri_to_path: Some(&self.uri_to_path),
                excluded_paths: Some(&self.excluded_paths),
                excluded_baseline: Some(&self.excluded_baseline),
            };
            collect_definitions(&mut self.client, &ctx, &references, &mut evidence)?;
            collect_signatures(&mut self.client, &ctx, &targets, &mut evidence)?;
            Ok(evidence)
        })();
        if result.is_err() {
            self.poisoned = true;
            self.client.kill_and_reap();
        }
        result
    }

    /// Synchronize `workspace`, collect evidence for `path`, and apply only
    /// accepted records into `workspace`.
    ///
    /// # Errors
    ///
    /// Returns collection errors without modifying `workspace`, or an
    /// ingestion error if applying fails.
    pub fn ingest(
        &mut self,
        workspace: &mut Workspace,
        path: &str,
    ) -> Result<EvidenceReport, AdapterError> {
        self.collect(workspace, path)?.apply(workspace)
    }

    /// Request graceful LSP `shutdown` followed by `exit` and wait up to a
    /// bounded grace period for the child process to exit before dropping.
    /// Dropping the session without calling `shutdown` still kills and waits
    /// for the child process.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is already poisoned or the `shutdown`
    /// handshake fails or times out.
    pub fn shutdown(mut self) -> Result<(), AdapterError> {
        self.ensure_healthy()?;
        self.client.reset_deadline(self.limits.timeout)?;
        self.client.shutdown()
    }

    fn ensure_healthy(&self) -> Result<(), AdapterError> {
        if self.poisoned {
            return Err(AdapterError::new(
                "adapter session is closed or poisoned after a prior error",
            ));
        }
        Ok(())
    }

    fn is_symlink_path(&self, relative: &str) -> bool {
        std::fs::symlink_metadata(self.project.join(relative))
            .is_ok_and(|meta| meta.file_type().is_symlink())
    }

    fn resolve_workspace_entries<'a>(
        &self,
        workspace: &'a Workspace,
    ) -> Result<ResolvedWorkspace<'a>, AdapterError> {
        let mut active: BTreeMap<&'a str, (Box<str>, &'a tensor_index::File)> = BTreeMap::new();
        let mut uri_to_path: BTreeMap<Box<str>, Box<str>> = BTreeMap::new();
        let mut excluded_paths = BTreeMap::new();
        let mut excluded_baseline = Vec::new();
        let mut uncollectable: BTreeMap<Box<str>, Box<str>> = BTreeMap::new();
        for (path, file) in workspace.files() {
            let resolved = resolve_workspace_file(&self.project, path)?;
            let uri: Box<str> = file_uri(&resolved)?.into();
            if let Some(existing_path) = uri_to_path.get(&uri).cloned() {
                let prefer_new = !self.documents.contains_key(existing_path.as_ref())
                    && (self.documents.contains_key(path)
                        || (self.is_symlink_path(existing_path.as_ref())
                            && !self.is_symlink_path(path)));
                if prefer_new {
                    active.remove(existing_path.as_ref());
                    excluded_paths.remove(existing_path.as_ref());
                    uncollectable.insert(
                        existing_path.clone(),
                        format!(
                            "duplicate canonical URI in workspace: {existing_path} collides with {path}"
                        )
                        .into(),
                    );
                    uri_to_path.insert(uri.clone(), path.into());
                } else {
                    uncollectable.insert(
                        path.into(),
                        format!(
                            "duplicate canonical URI in workspace: {path} collides with {existing_path}"
                        )
                        .into(),
                    );
                    continue;
                }
            } else {
                uri_to_path.insert(uri.clone(), path.into());
            }
            if self.provider.matches_workspace_language(file.language()) {
                active.insert(path, (uri, file));
            } else {
                excluded_paths.insert(path.into(), resolved);
                excluded_baseline.push((
                    path.into(),
                    (file.index().source_digest(), file.index().source_len()),
                ));
            }
        }
        Ok(ResolvedWorkspace {
            active,
            uri_to_path,
            excluded_paths,
            excluded_baseline,
            uncollectable,
        })
    }

    fn plan_sync<'a>(&self, workspace: &'a Workspace) -> Result<SyncPlan<'a>, AdapterError> {
        let mut resolved = self.resolve_workspace_entries(workspace)?;
        let mut opened = Vec::new();
        let mut changed = Vec::new();
        let mut oversized_paths = BTreeMap::new();
        for (path, (uri, file)) in &resolved.active {
            let digest = file.index().source_digest();
            let len = file.index().source_len();
            if let Some(doc) = self.documents.get(*path)
                && doc.uri == *uri
            {
                if doc.source_digest != digest || doc.source_len != len {
                    let next_version = doc
                        .version
                        .checked_add(1)
                        .ok_or_else(|| AdapterError::new("document version overflow"))?;
                    let end_position = LineIndex::new(file.source()).end_position(self.encoding)?;
                    match encode_change(
                        &doc.uri,
                        next_version,
                        file.source(),
                        self.sync_mode,
                        doc.end_position,
                        self.limits.max_message_bytes,
                    ) {
                        Ok(payload) => changed.push(ChangePlan {
                            path,
                            version: next_version,
                            source_digest: digest,
                            source_len: len,
                            end_position,
                            payload,
                        }),
                        Err(error) => {
                            resolved.uncollectable.insert((*path).into(), error.0.clone());
                            oversized_paths.insert(*path, error.0);
                        }
                    }
                }
            } else {
                let end_position = LineIndex::new(file.source()).end_position(self.encoding)?;
                match encode_open(
                    uri,
                    &self.provider.language_id,
                    file.source(),
                    self.limits.max_message_bytes,
                ) {
                    Ok(payload) => opened.push(OpenPlan {
                        path,
                        uri: uri.clone(),
                        source_digest: digest,
                        source_len: len,
                        end_position,
                        payload,
                    }),
                    Err(error) => {
                        resolved.uncollectable.insert((*path).into(), error.0.clone());
                        oversized_paths.insert(*path, error.0);
                    }
                }
            }
        }
        let mut removed = Vec::new();
        for (path, doc) in &self.documents {
            let keep = !oversized_paths.contains_key(path.as_ref())
                && resolved
                    .active
                    .get(path.as_ref())
                    .is_some_and(|(new_uri, _)| *new_uri == doc.uri);
            if !keep {
                let payload = encode_close(&doc.uri, self.limits.max_message_bytes)?;
                removed.push(ClosePlan {
                    path: path.clone(),
                    uri: doc.uri.clone(),
                    payload,
                });
            }
        }
        Ok(SyncPlan {
            removed,
            opened,
            changed,
            uri_to_path: resolved.uri_to_path,
            excluded_paths: resolved.excluded_paths,
            excluded_baseline: resolved.excluded_baseline,
            uncollectable: resolved.uncollectable,
        })
    }

    fn execute_sync(&mut self, plan: SyncPlan<'_>) -> Result<(), AdapterError> {
        let mut observed_ready = self.client.drain_pending()?;
        for item in plan.removed {
            self.client.send_raw_bytes(&item.payload)?;
            self.documents.remove(&item.path);
            self.uri_to_path.remove(&item.uri);
            if self.client.drain_pending()? {
                observed_ready = true;
            }
        }
        for item in plan.opened {
            self.client.send_raw_bytes(&item.payload)?;
            let path: Box<str> = item.path.into();
            self.documents.insert(
                path,
                OpenDocument {
                    uri: item.uri,
                    version: 1,
                    source_digest: item.source_digest,
                    source_len: item.source_len,
                    end_position: item.end_position,
                },
            );
            if self.client.drain_pending()? {
                observed_ready = true;
            }
        }
        for item in plan.changed {
            self.client.send_raw_bytes(&item.payload)?;
            if let Some(doc) = self.documents.get_mut(item.path) {
                doc.version = item.version;
                doc.source_digest = item.source_digest;
                doc.source_len = item.source_len;
                doc.end_position = item.end_position;
            }
            if self.client.drain_pending()? {
                observed_ready = true;
            }
        }
        self.uri_to_path = plan.uri_to_path;
        self.excluded_paths = plan.excluded_paths;
        for (path, baseline) in plan.excluded_baseline {
            self.excluded_baseline.entry(path).or_insert(baseline);
        }
        self.uncollectable = plan.uncollectable;
        if observed_ready {
            self.ready = true;
        }
        if !self.ready && !self.documents.is_empty() {
            self.client.wait_ready()?;
            self.ready = true;
        }
        Ok(())
    }
}

struct ClosePlan {
    path: Box<str>,
    uri: Box<str>,
    payload: Vec<u8>,
}

struct OpenPlan<'a> {
    path: &'a str,
    uri: Box<str>,
    source_digest: [u8; 32],
    source_len: u32,
    end_position: (u32, u32),
    payload: Vec<u8>,
}

struct ChangePlan<'a> {
    path: &'a str,
    version: i32,
    source_digest: [u8; 32],
    source_len: u32,
    end_position: (u32, u32),
    payload: Vec<u8>,
}

struct ResolvedWorkspace<'a> {
    active: BTreeMap<&'a str, (Box<str>, &'a tensor_index::File)>,
    uri_to_path: BTreeMap<Box<str>, Box<str>>,
    excluded_paths: BTreeMap<Box<str>, PathBuf>,
    excluded_baseline: Vec<(Box<str>, SourceFingerprint)>,
    uncollectable: BTreeMap<Box<str>, Box<str>>,
}

struct SyncPlan<'a> {
    removed: Vec<ClosePlan>,
    opened: Vec<OpenPlan<'a>>,
    changed: Vec<ChangePlan<'a>>,
    uri_to_path: BTreeMap<Box<str>, Box<str>>,
    excluded_paths: BTreeMap<Box<str>, PathBuf>,
    excluded_baseline: Vec<(Box<str>, SourceFingerprint)>,
    uncollectable: BTreeMap<Box<str>, Box<str>>,
}

fn verify_disk_sync(workspace: &Workspace, project: &Path) -> Result<(), AdapterError> {
    for (path, file) in workspace.files() {
        let disk = std::fs::read(project.join(path)).map_err(|error| {
            AdapterError::new(format!("read workspace disk source {path}: {error}"))
        })?;
        if disk != file.source().as_bytes() {
            return Err(AdapterError::new(format!(
                "workspace disk source differs from in-memory source: {path}"
            )));
        }
    }
    Ok(())
}

struct CollectionContext<'a> {
    workspace: &'a Workspace,
    project: &'a Path,
    path: &'a str,
    source: &'a str,
    lines: LineIndex<'a>,
    document_uri: &'a str,
    encoding: PositionEncoding,
    provider_name: &'a str,
    uri_to_path: Option<&'a BTreeMap<Box<str>, Box<str>>>,
    excluded_paths: Option<&'a BTreeMap<Box<str>, PathBuf>>,
    excluded_baseline: Option<&'a BTreeMap<Box<str>, SourceFingerprint>>,
}

fn collect_definitions(
    client: &mut Client,
    ctx: &CollectionContext<'_>,
    references: &[Range<usize>],
    evidence: &mut EvidenceBatch,
) -> Result<(), AdapterError> {
    let mut excluded_fresh_cache: BTreeMap<Box<str>, bool> = BTreeMap::new();
    for span in references {
        let name = source_text(ctx.source, span, "reference")?;
        let position = ctx.lines.offset_to_position(span.start, ctx.encoding)?;
        let RequestOutcome::Result(result) = client.definition(ctx.document_uri, position)? else {
            evidence.omitted += 1;
            continue;
        };
        let Some(locations) = locations(&result) else {
            evidence.omitted += 1;
            continue;
        };
        let mut resolved = Vec::new();
        for location in locations {
            let Some((target_name, target_span)) =
                decode_location(location, ctx, name, &mut excluded_fresh_cache)
            else {
                continue;
            };
            let proposal = ExternalWorkspaceBinding {
                adapter: ctx.provider_name.into(),
                source: ctx.path.into(),
                name: name.into(),
                span: span.start..span.end,
                target_file: target_name.into(),
                target_span,
            };
            if !resolved.contains(&proposal) {
                resolved.push(proposal);
            }
        }
        if resolved.len() == 1 {
            evidence.bindings.push(resolved.remove(0));
        } else {
            evidence.omitted += 1;
        }
    }
    Ok(())
}

fn collect_signatures(
    client: &mut Client,
    ctx: &CollectionContext<'_>,
    targets: &[Range<usize>],
    evidence: &mut EvidenceBatch,
) -> Result<(), AdapterError> {
    for span in targets {
        let name = source_text(ctx.source, span, "definition")?;
        let position = ctx.lines.offset_to_position(span.start, ctx.encoding)?;
        let RequestOutcome::Result(result) = client.hover(ctx.document_uri, position)? else {
            evidence.omitted += 1;
            continue;
        };
        let text = hover_text(&result).map(|text| bound(&text, 256));
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            evidence.fields.push(ExternalField {
                adapter: ctx.provider_name.into(),
                name: name.into(),
                span: span.start..span.end,
                key: "signature".into(),
                value: text,
            });
        } else {
            evidence.omitted += 1;
        }
    }
    Ok(())
}

fn verify_excluded_disk_file(disk_path: &Path, expected: &str) -> bool {
    let Ok(expected_len) = u64::try_from(expected.len()) else {
        return false;
    };
    let Ok(meta) = std::fs::symlink_metadata(disk_path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.len() != expected_len {
        return false;
    }
    let Ok(file) = std::fs::File::open(disk_path) else {
        return false;
    };
    let Ok(open_meta) = file.metadata() else {
        return false;
    };
    if !open_meta.is_file() {
        return false;
    }
    let mut buf = Vec::with_capacity(expected.len().saturating_add(1));
    if file
        .take(expected_len.saturating_add(1))
        .read_to_end(&mut buf)
        .is_err()
    {
        return false;
    }
    buf.as_slice() == expected.as_bytes()
}

fn decode_location(
    location: &Value,
    ctx: &CollectionContext<'_>,
    name: &str,
    excluded_fresh_cache: &mut BTreeMap<Box<str>, bool>,
) -> Option<(String, Range<usize>)> {
    let target_uri = location
        .get("targetUri")
        .or_else(|| location.get("uri"))?
        .as_str()?;
    let range = location
        .get("targetSelectionRange")
        .or_else(|| location.get("range"))?;
    let target_name = if let Some(map) = ctx.uri_to_path {
        if let Some(name) = map.get(target_uri) {
            name.to_string()
        } else if let Ok(normalized) = normalize_file_uri(target_uri)
            && let Some(name) = map.get(normalized.as_str())
        {
            name.to_string()
        } else {
            return None;
        }
    } else {
        let target_path = uri_path(target_uri).ok()?;
        workspace_path(ctx.project, &target_path)?
    };
    let target_file = ctx.workspace.file(&target_name)?;
    if let Some(excluded) = ctx.excluded_paths
        && let Some(disk_path) = excluded.get(target_name.as_str())
    {
        let fresh = if let Some(&cached) = excluded_fresh_cache.get(target_name.as_str()) {
            cached
        } else {
            let current = (
                target_file.index().source_digest(),
                target_file.index().source_len(),
            );
            let baseline_ok = ctx
                .excluded_baseline
                .and_then(|map| map.get(target_name.as_str()))
                .is_some_and(|baseline| *baseline == current);
            let matches = baseline_ok && verify_excluded_disk_file(disk_path, target_file.source());
            excluded_fresh_cache.insert(target_name.as_str().into(), matches);
            matches
        };
        if !fresh {
            return None;
        }
    }
    let target_source = target_file.source();
    let target_lines = LineIndex::new(target_source);
    let start = range
        .get("start")
        .and_then(decode_position)
        .and_then(|value| target_lines.position_to_offset(value, ctx.encoding))?;
    let end = range
        .get("end")
        .and_then(decode_position)
        .and_then(|value| target_lines.position_to_offset(value, ctx.encoding))?;
    if start >= end || target_source.get(start..end).is_none() {
        return None;
    }
    let mut definitions = target_file.index().orbits().iter().filter(|orbit| {
        orbit.name() == name
            && (orbit.name_span() == (start..end)
                || (orbit.span().start <= start && orbit.span().end >= end))
    });
    let definition = definitions.next()?;
    if definitions.next().is_some() {
        return None;
    }
    Some((target_name, definition.name_span()))
}

/// External evidence proposed for one exact workspace file.
#[derive(Clone, Debug, PartialEq)]
pub struct EvidenceBatch {
    /// Provider provenance.
    pub provider: Box<str>,
    /// Exact workspace content frontier at collection time.
    pub frontier: [u8; 32],
    /// Workspace source path.
    pub source: Box<str>,
    /// Same-file and cross-file definition proposals.
    pub bindings: Vec<ExternalWorkspaceBinding>,
    /// LSP hover text stored as signatures, never language-parsed as types.
    pub fields: Vec<ExternalField>,
    /// Candidate requests with no usable in-workspace answer.
    pub omitted: usize,
}

impl EvidenceBatch {
    /// Validate all proposals against the unchanged workspace frontier and
    /// ingest accepted records. Refusals remain explicit in the reports.
    ///
    /// # Errors
    ///
    /// Returns an error if the source is absent or the workspace has changed
    /// since collection. Stale evidence is never partially applied.
    pub fn apply(self, workspace: &mut Workspace) -> Result<EvidenceReport, AdapterError> {
        if workspace.fingerprint() != self.frontier {
            return Err(AdapterError::new("evidence workspace frontier is stale"));
        }
        let bindings = workspace.ingest_cross_bindings(&self.bindings);
        let fields = workspace
            .ingest_fields(&self.source, &self.provider, &self.fields)
            .map_err(AdapterError::from)?;
        Ok(EvidenceReport {
            omitted: self.omitted,
            bindings,
            fields,
        })
    }
}

/// Validation outcome of applying one evidence batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceReport {
    /// Candidate requests omitted before validation.
    pub omitted: usize,
    /// Accepted and refused binding proposals.
    pub bindings: WorkspaceBindingReport,
    /// Accepted and refused signature proposals.
    pub fields: FieldReport,
}

/// Why an adapter call failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterError(pub(crate) Box<str>);

impl AdapterError {
    pub(crate) fn new(reason: impl Into<Box<str>>) -> Self {
        Self(reason.into())
    }
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AdapterError {}

impl From<IngestError> for AdapterError {
    fn from(error: IngestError) -> Self {
        Self::new(format!("workspace ingestion: {error}"))
    }
}
