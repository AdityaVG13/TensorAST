//! Workspace ingestion, queries, continuity edits, fingerprints, rendering,
//! transplant, and delta forecasting.

use crate::model::{
    AmbiguityView, Definition, Differential, ExternalWorkspaceBinding, File, Foam, Forecast,
    IngestError, RelationView, Workspace, WorkspaceBindingRefusal, WorkspaceBindingReport,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;
use tensor_identity::{
    BindingReport, CorroboratedField, Corroboration, Event, ExternalBinding, ExternalField,
    Family, FieldReport, Index, Merge, Orbit, OrbitId, Relation, Rename, Split, Worldline,
};
use tensor_syntax::Language;

fn add_fields(file: &mut File, batch: Vec<CorroboratedField>) {
    for field in batch {
        file.fields.retain(|existing| {
            !(existing.adapter() == field.adapter()
                && existing.target() == field.target()
                && existing.key() == field.key())
        });
        file.fields.push(field);
    }
    file.fields.sort_by(|a, b| {
        (a.adapter(), a.target(), a.key(), a.value()).cmp(&(
            b.adapter(),
            b.target(),
            b.key(),
            b.value(),
        ))
    });
}

fn add_bindings(file: &mut File, batch: Vec<Corroboration>) {
    for binding in batch {
        file.bindings.retain(|existing| {
            !(existing.adapter() == binding.adapter()
                && existing.span() == binding.span()
                && existing.target() == binding.target())
        });
        file.bindings.push(binding);
    }
    file.bindings.sort_by(|a, b| {
        (
            a.adapter(),
            a.span().start,
            a.span().end,
            a.target(),
            a.name(),
        )
            .cmp(&(
                b.adapter(),
                b.span().start,
                b.span().end,
                b.target(),
                b.name(),
            ))
    });
}

fn new_file(index: Index) -> File {
    File {
        language: index.language().into(),
        index,
        bindings: Vec::new(),
        fields: Vec::new(),
        digest: OnceLock::new(),
    }
}

impl Workspace {
    /// Parse and index one new file.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if `path` already exists or tag indexing fails.
    pub fn ingest(
        &mut self,
        path: &str,
        language: &Language,
        source: &str,
    ) -> Result<(), IngestError> {
        if self.files.contains_key(path) {
            return Err(IngestError::DuplicatePath);
        }
        let tree = language.parse(source);
        let index = Index::build(path, &tree, source.as_bytes())?;
        self.files.insert(path.into(), new_file(index));
        self.invalidate();
        Ok(())
    }

    fn prune_bindings(&mut self, retired: &BTreeSet<OrbitId>) {
        for other in self.files.values_mut() {
            other
                .bindings
                .retain(|binding| !retired.contains(&binding.target()));
        }
    }

    /// Remove one file, its structural identities and inbound cross-file
    /// bindings.
    ///
    /// The file's own definitions, bindings and fields disappear with it. A
    /// cross-file binding in another file that targeted one of its orbits is
    /// dropped so a saved workspace cannot name a target that no longer exists.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError::MissingPath`] if `path` is not in the workspace.
    pub fn remove(&mut self, path: &str) -> Result<(), IngestError> {
        let Some(file) = self.files.remove(path) else {
            return Err(IngestError::MissingPath);
        };
        let retired: BTreeSet<OrbitId> = file
            .index
            .orbits()
            .iter()
            .map(Orbit::id)
            .chain(file.index.retired().iter().copied())
            .collect();
        self.prune_bindings(&retired);
        self.invalidate();
        Ok(())
    }

    /// Re-ingest one file from structural evidence alone. A pure rename is
    /// reported as ambiguous by the identity layer; use
    /// [`Self::update_with_renames`] when the caller owns the edit.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if `path` is missing, the language changed, or continuity fails.
    pub fn update(
        &mut self,
        path: &str,
        language: &Language,
        source: &str,
    ) -> Result<(), IngestError> {
        self.update_with_renames(path, language, source, &[])
    }

    /// Re-ingest one file with explicit engine-mediated renames.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if `path` is missing, the language changed, or a rename is invalid.
    pub fn update_with_renames(
        &mut self,
        path: &str,
        language: &Language,
        source: &str,
        renames: &[Rename],
    ) -> Result<(), IngestError> {
        self.update_with_edits(path, language, source, renames, &[], &[])
    }

    /// Re-ingest one file with explicit renames, splits and merges. The
    /// identity layer applies every record before structural matching. External
    /// bindings and fields belong to the previous epoch and are dropped; the
    /// caller re-ingests them against the new bytes. Cross-file bindings in
    /// other files that targeted an identity this edit retired are dropped too,
    /// so a saved workspace can always reopen.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if `path` is missing, the language changed, or any edit record is invalid.
    pub fn update_with_edits(
        &mut self,
        path: &str,
        language: &Language,
        source: &str,
        renames: &[Rename],
        splits: &[Split],
        merges: &[Merge],
    ) -> Result<(), IngestError> {
        let previous = self.files.get(path).ok_or(IngestError::MissingPath)?;
        if previous.language.as_ref() != language.selection_name() {
            return Err(IngestError::LanguageChanged);
        }
        let tree = language.parse(source);
        let digest = tensor_identity::language_identity(&tree.language());
        if previous.index.language_digest() != digest {
            return Err(IngestError::LanguageChanged);
        }
        let index = Index::continue_with_edits(
            &previous.index,
            path,
            &tree,
            source.as_bytes(),
            renames,
            splits,
            merges,
        )?;
        let live: BTreeSet<OrbitId> = index.orbits().iter().map(Orbit::id).collect();
        let retired: BTreeSet<OrbitId> = previous
            .index
            .orbits()
            .iter()
            .map(Orbit::id)
            .chain(previous.index.retired().iter().copied())
            .filter(|id| !live.contains(id))
            .collect();
        self.files.insert(path.into(), new_file(index));
        self.prune_bindings(&retired);
        self.invalidate();
        Ok(())
    }

    /// Ingest an external adapter batch for one file. Accepted E3 records are
    /// deduplicated by (adapter, source span, target) and unioned with earlier
    /// batches; refusals are returned and stored nowhere. Bindings belong to one
    /// epoch and are dropped on update.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError::MissingPath`] if `path` is not in the workspace.
    pub fn ingest_bindings(
        &mut self,
        path: &str,
        adapter: &str,
        records: &[ExternalBinding],
    ) -> Result<BindingReport, IngestError> {
        let file = self.files.get_mut(path).ok_or(IngestError::MissingPath)?;
        let report = file
            .index
            .corroborate(file.source().as_bytes(), adapter, records);
        let batch = report.corroborated().to_vec();
        add_bindings(file, batch);
        self.invalidate();
        Ok(report)
    }

    /// Ingest external semantic field records for one file.
    ///
    /// Accepted records are E3 fields on a known definition orbit, deduplicated
    /// by (adapter, orbit, key); refusals are returned and stored nowhere.
    /// Fields belong to one epoch and are dropped on update.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError::MissingPath`] if `path` is not in the workspace.
    pub fn ingest_fields(
        &mut self,
        path: &str,
        adapter: &str,
        records: &[ExternalField],
    ) -> Result<FieldReport, IngestError> {
        let file = self.files.get_mut(path).ok_or(IngestError::MissingPath)?;
        let report = file
            .index
            .corroborate_fields(file.source().as_bytes(), adapter, records);
        let batch = report.accepted().to_vec();
        add_fields(file, batch);
        self.invalidate();
        Ok(report)
    }

    /// Ingest bindings that may cross files. Each record is checked against the
    /// source file's structural reference and the target file's definition
    /// orbit; accepted E3 records are deduplicated by (adapter, source span,
    /// target) and unioned with earlier batches. Refusals are returned and
    /// stored nowhere.
    pub fn ingest_cross_bindings(
        &mut self,
        records: &[ExternalWorkspaceBinding],
    ) -> WorkspaceBindingReport {
        let mut corroborated = Vec::new();
        let mut refused = Vec::new();
        let mut accepted: BTreeMap<&str, Vec<Corroboration>> = BTreeMap::new();
        for (index, record) in records.iter().enumerate() {
            match self.validate_cross_binding(record) {
                Ok(binding) => {
                    corroborated.push(binding.clone());
                    accepted
                        .entry(record.source.as_ref())
                        .or_default()
                        .push(binding);
                }
                Err(reason) => refused.push((index, reason)),
            }
        }
        for (path, batch) in accepted {
            if let Some(file) = self.files.get_mut(path) {
                add_bindings(file, batch);
            }
        }
        self.invalidate();
        WorkspaceBindingReport {
            corroborated,
            refused,
        }
    }

    fn validate_cross_binding(
        &self,
        record: &ExternalWorkspaceBinding,
    ) -> Result<Corroboration, WorkspaceBindingRefusal> {
        let source = self
            .files
            .get(&record.source)
            .ok_or(WorkspaceBindingRefusal::MissingSource)?;
        let target = self
            .files
            .get(&record.target_file)
            .ok_or(WorkspaceBindingRefusal::MissingTarget)?;
        let name = source
            .source()
            .as_bytes()
            .get(record.span.start..record.span.end)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .ok_or(WorkspaceBindingRefusal::BadReferenceSpan)?;
        if name != record.name.as_ref() {
            return Err(WorkspaceBindingRefusal::NameMismatch);
        }
        if record.target_span.start >= record.target_span.end
            || record.target_span.end > target.source().len()
        {
            return Err(WorkspaceBindingRefusal::BadTargetSpan);
        }
        let mut definitions = target.index.orbits().iter().filter(|orbit| {
            orbit.name() == record.name.as_ref()
                && orbit.span().start <= record.target_span.start
                && record.target_span.end <= orbit.span().end
        });
        let definition = definitions
            .next()
            .ok_or(WorkspaceBindingRefusal::UnknownDefinition)?;
        if definitions.next().is_some() {
            return Err(WorkspaceBindingRefusal::AmbiguousTarget);
        }
        let local: Vec<&Relation> = source
            .index
            .relations()
            .iter()
            .filter(|relation| relation.name_span() == record.span)
            .collect();
        let reference = source
            .index
            .references()
            .iter()
            .find(|reference| reference.name_span() == record.span);
        let conflicts = if record.target_file == record.source {
            local
                .iter()
                .any(|relation| relation.target() != definition.id())
        } else {
            reference.is_some_and(|reference| {
                source.index.orbits().iter().any(|orbit| {
                    orbit.name_span() == reference.name_span()
                        && orbit.span() == reference.span()
                        && orbit.id() != definition.id()
                })
            })
        };
        if conflicts {
            return Err(WorkspaceBindingRefusal::TargetConflict);
        }
        let reference = reference.ok_or(WorkspaceBindingRefusal::NoStructuralCandidate)?;
        let families: Vec<Family> = local
            .iter()
            .filter(|relation| relation.target() == definition.id())
            .map(|relation| relation.family())
            .collect();
        let family = match families.as_slice() {
            [family] => Some(*family),
            [] if reference.kind() == "call" => Some(Family::Invoke),
            [] => Some(Family::Bind),
            _ => return Err(WorkspaceBindingRefusal::TargetConflict),
        };
        Ok(Corroboration::new(
            &record.adapter,
            &record.name,
            record.span.start..record.span.end,
            definition.id(),
            family,
        ))
    }

    /// E3 bindings with this name, path order.
    #[must_use]
    pub fn bindings_named(&self, name: &str) -> Vec<(&str, &Corroboration)> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for binding in &file.bindings {
                if binding.name() == name {
                    out.push((path.as_ref(), binding));
                }
            }
        }
        out
    }

    /// E3 bindings targeting one orbit, path order.
    #[must_use]
    pub fn bindings_to(&self, target: OrbitId) -> Vec<(&str, &Corroboration)> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for binding in &file.bindings {
                if binding.target() == target {
                    out.push((path.as_ref(), binding));
                }
            }
        }
        out
    }

    /// Causal fingerprint: one digest over each file's path and content digest.
    ///
    /// Unlike the full-byte digest, this folds per-file digests, so an unchanged
    /// file contributes the same bytes across updates.
    #[must_use]
    pub fn fingerprint(&self) -> [u8; 32] {
        *self.fingerprint.get_or_init(|| {
            let mut hasher = tensor_digest::Hasher::new();
            hasher.update(b"tensor-index-fingerprint/1");
            for (path, file) in &self.files {
                hasher.update(&u32::try_from(path.len()).unwrap_or(u32::MAX).to_le_bytes());
                hasher.update(path.as_bytes());
                hasher.update(&file.digest());
            }
            hasher.finish()
        })
    }

    /// Fingerprint of one dependency set: sorted path and per-file digest pairs.
    ///
    /// Missing paths are ignored; a caller that names a file it did not read
    /// cannot borrow another file's validity.
    #[must_use]
    pub fn fingerprint_of<'a>(&self, paths: impl IntoIterator<Item = &'a str>) -> [u8; 32] {
        let mut first: Option<(&str, [u8; 32])> = None;
        let mut rest: Vec<(&str, [u8; 32])> = Vec::new();
        for path in paths {
            let Some(file) = self.files.get(path) else {
                continue;
            };
            match first {
                None => first = Some((path, file.digest())),
                Some((first_path, _)) if first_path == path && rest.is_empty() => {}
                Some(first_entry) => {
                    if rest.is_empty() {
                        rest.push(first_entry);
                    }
                    rest.push((path, file.digest()));
                }
            }
        }
        let mut hasher = tensor_digest::Hasher::new();
        hasher.update(b"tensor-index-dependencies/1");
        if rest.is_empty() {
            if let Some((path, digest)) = first {
                hasher.update(&u32::try_from(path.len()).unwrap_or(u32::MAX).to_le_bytes());
                hasher.update(path.as_bytes());
                hasher.update(&digest);
            }
        } else {
            rest.sort_unstable_by(|a, b| a.0.cmp(b.0));
            rest.dedup_by(|a, b| a.0 == b.0);
            for (path, digest) in rest {
                hasher.update(&u32::try_from(path.len()).unwrap_or(u32::MAX).to_le_bytes());
                hasher.update(path.as_bytes());
                hasher.update(&digest);
            }
        }
        hasher.finish()
    }

    /// Paths whose content differs between two workspaces, added or removed.
    ///
    /// The comparison is per file digest, so a one-file update reports one path
    /// instead of invalidating the whole workspace.
    #[must_use]
    pub fn changed_files(&self, other: &Self) -> Vec<Box<str>> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            if other
                .files
                .get(path)
                .is_none_or(|other| other.digest() != file.digest())
            {
                out.push(path.clone());
            }
        }
        for path in other.files.keys() {
            if !self.files.contains_key(path) {
                out.push(path.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Definitions with this exact name, path order then source order.
    #[must_use]
    pub fn definitions(&self, name: &str) -> Vec<Definition<'_>> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for orbit in file.index.orbits() {
                if orbit.name() == name {
                    out.push(Definition { path, orbit });
                }
            }
        }
        out
    }

    /// Relations with this exact reference name, path order then source order.
    #[must_use]
    pub fn relations_named(&self, name: &str) -> Vec<RelationView<'_>> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for relation in file.index.relations() {
                if relation.name() == name {
                    out.push(RelationView { path, relation });
                }
            }
        }
        out
    }

    /// Relations whose target is `target`, optionally restricted by family.
    #[must_use]
    pub fn relations_to(&self, target: OrbitId, family: Option<Family>) -> Vec<RelationView<'_>> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for relation in file.index.relations() {
                if relation.target() == target
                    && family.is_none_or(|wanted| wanted == relation.family())
                {
                    out.push(RelationView { path, relation });
                }
            }
        }
        out
    }

    /// A worldline by identity, across all files.
    #[must_use]
    pub fn worldline(&self, id: OrbitId) -> Option<(&str, &Worldline)> {
        for (path, file) in &self.files {
            if let Some(line) = file.index.worldlines().iter().find(|line| line.id() == id) {
                return Some((path, line));
            }
        }
        None
    }

    /// Ambiguities in path order.
    #[must_use]
    pub fn ambiguities(&self) -> Vec<AmbiguityView<'_>> {
        let mut out = Vec::new();
        for (path, file) in &self.files {
            for ambiguity in file.index.ambiguities() {
                out.push(AmbiguityView { path, ambiguity });
            }
        }
        out
    }

    /// Whether any file records this event for `id`.
    #[must_use]
    pub fn saw(&self, id: OrbitId, event: Event) -> bool {
        self.worldline(id)
            .is_some_and(|(_, line)| line.events().contains(&event))
    }

    /// Render one file with a byte-range replacement.
    ///
    /// Untouched bytes are copied exactly; only `[start, end)` is replaced.
    /// Returns `None` for an unknown path or an out-of-range span.
    #[must_use]
    pub fn render(
        &self,
        path: &str,
        start: usize,
        end: usize,
        replacement: &str,
    ) -> Option<String> {
        let source = self.files.get(path)?.source();
        if start > end || end > source.len() {
            return None;
        }
        let mut out = String::with_capacity(source.len() - (end - start) + replacement.len());
        out.push_str(source.get(..start)?);
        out.push_str(replacement);
        out.push_str(source.get(end..)?);
        Some(out)
    }

    /// Transplant one definition's identity from `from` to `to`, continuing the
    /// same orbit. `from_source` must drop the definition and `to_source` must
    /// add it; both files must use the target's language.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if either path is missing, languages disagree,
    /// or the transplanted orbit does not move cleanly.
    pub fn transplant(
        &mut self,
        from: &str,
        orbit: OrbitId,
        from_source: &str,
        to: &str,
        to_source: &str,
    ) -> Result<OrbitId, IngestError> {
        let target = self.files.get(to).ok_or(IngestError::MissingPath)?;
        let language = Language::named(target.language()).ok_or(IngestError::LanguageChanged)?;
        let previous = self.files.get(from).ok_or(IngestError::MissingPath)?;
        let tree = language.parse(to_source);
        let next = Index::continue_from(&previous.index, to, &tree, to_source.as_bytes())?;
        if !next
            .orbits()
            .iter()
            .any(|candidate| candidate.id() == orbit)
        {
            return Err(IngestError::MissingPath);
        }
        let from_tree = language.parse(from_source);
        let source_index =
            Index::continue_from(&previous.index, from, &from_tree, from_source.as_bytes())?;
        if source_index
            .orbits()
            .iter()
            .any(|candidate| candidate.id() == orbit)
        {
            return Err(IngestError::InvalidEdit);
        }
        self.files.insert(from.into(), new_file(source_index));
        self.files.insert(to.into(), new_file(next));
        self.invalidate();
        Ok(orbit)
    }

    /// Measured Branch Foam delta against another workspace.
    ///
    /// `changed` is the sorted set of files whose bytes differ, `preserved` the
    /// files whose bytes are identical, and `cone` the structural relations in
    /// this workspace whose source or target orbit lives in a changed file.
    /// Locality cost is `changed.len() + cone`.
    #[must_use]
    pub fn foam(&self, other: &Self) -> Foam {
        let changed = self.changed_files(other);
        let preserved = self
            .files
            .iter()
            .filter(|(path, file)| {
                other
                    .files
                    .get(*path)
                    .is_some_and(|other| other.digest() == file.digest())
            })
            .count();
        let mut changed_orbits: BTreeSet<OrbitId> = BTreeSet::new();
        for path in &changed {
            for file in [self.files.get(path), other.files.get(path)]
                .into_iter()
                .flatten()
            {
                changed_orbits.extend(file.index().orbits().iter().map(Orbit::id));
            }
        }
        let mut cone = 0;
        for file in self.files.values() {
            for relation in file.index().relations() {
                if changed_orbits.contains(&relation.target())
                    || relation
                        .source()
                        .is_some_and(|source| changed_orbits.contains(&source))
                {
                    cone += 1;
                }
            }
        }
        let cost = changed.len() + cone;
        Foam {
            changed,
            preserved,
            cone,
            cost,
        }
    }

    /// Fact-level delta against another workspace.
    #[must_use]
    pub fn differential(&self, other: &Self) -> Differential {
        fn collect_fields(workspace: &Workspace) -> BTreeSet<(OrbitId, &str, &str)> {
            workspace
                .files
                .values()
                .flat_map(|file| {
                    file.fields()
                        .iter()
                        .map(|field| (field.target(), field.key(), field.value()))
                })
                .collect()
        }
        let orbits = |workspace: &Self| -> BTreeSet<OrbitId> {
            workspace
                .files
                .values()
                .flat_map(|file| file.index().orbits().iter().map(Orbit::id))
                .collect()
        };
        let relations = |workspace: &Self| -> BTreeSet<(Option<OrbitId>, OrbitId, u8)> {
            workspace
                .files
                .values()
                .flat_map(|file| {
                    file.index().relations().iter().map(|relation| {
                        (
                            relation.source(),
                            relation.target(),
                            match relation.family() {
                                Family::Bind => 0,
                                Family::Invoke => 1,
                            },
                        )
                    })
                })
                .collect()
        };
        let before = orbits(self);
        let after = orbits(other);
        let before_relations = relations(self);
        let after_relations = relations(other);
        let before_fields = collect_fields(self);
        let after_fields = collect_fields(other);
        Differential {
            born: after.difference(&before).count(),
            continued: after.intersection(&before).count(),
            retired: before.difference(&after).count(),
            relations_added: after_relations.difference(&before_relations).count(),
            relations_removed: before_relations.difference(&after_relations).count(),
            fields_added: after_fields.difference(&before_fields).count(),
            fields_removed: before_fields.difference(&after_fields).count(),
        }
    }

    /// Predicted Branch Foam plus the actual fact delta.
    #[must_use]
    pub fn forecast(&self, other: &Self) -> Forecast {
        Forecast {
            predicted: self.foam(other),
            actual: self.differential(other),
        }
    }
}
