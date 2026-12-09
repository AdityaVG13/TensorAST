//! Candidate mutations and branches over a borrowed workspace.

use crate::model::{Foam, IngestError, Workspace};
use tensor_identity::{Merge, Rename, Split};
use tensor_syntax::Language;

/// One semantic mutation applied to a base workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mutation {
    /// Replace one file's source.
    Replace {
        /// File to replace.
        path: Box<str>,
        /// Complete new source.
        source: Box<str>,
    },
    /// Replace one file's source with explicit engine-mediated renames.
    Rename {
        /// File to replace.
        path: Box<str>,
        /// Complete new source.
        source: Box<str>,
        /// Explicit identity continuity records.
        renames: Vec<Rename>,
    },
    /// Replace one file's source with explicit splits and merges.
    Structural {
        /// File to replace.
        path: Box<str>,
        /// Complete new source.
        source: Box<str>,
        /// Explicit split records.
        splits: Vec<Split>,
        /// Explicit merge records.
        merges: Vec<Merge>,
    },
}

impl Mutation {
    /// Apply to a clone of `base`; the base is never mutated.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if applying the mutation to the cloned workspace fails.
    pub fn apply(&self, base: &Workspace, language: &Language) -> Result<Workspace, IngestError> {
        let mut branch = base.clone();
        match self {
            Self::Replace { path, source } => branch.update(path, language, source)?,
            Self::Rename {
                path,
                source,
                renames,
            } => branch.update_with_renames(path, language, source, renames)?,
            Self::Structural {
                path,
                source,
                splits,
                merges,
            } => branch.update_with_edits(path, language, source, &[], splits, merges)?,
        }
        Ok(branch)
    }
}

/// A candidate branch: one borrowed base plus the mutations tried on it.
#[derive(Clone, Debug)]
pub struct Branch<'a> {
    base: &'a Workspace,
    mutations: Vec<Mutation>,
}

impl<'a> Branch<'a> {
    /// Start a branch that shares the base without copying it.
    #[must_use]
    pub fn new(base: &'a Workspace) -> Self {
        Self {
            base,
            mutations: Vec::new(),
        }
    }

    /// Add one mutation to the candidate.
    pub fn push(&mut self, mutation: Mutation) {
        self.mutations.push(mutation);
    }

    /// Materialize the candidate by replaying the mutations on the base.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if any queued mutation fails.
    pub fn materialize(&self, language: &Language) -> Result<Workspace, IngestError> {
        let mut current = self.base.clone();
        for mutation in &self.mutations {
            current = mutation.apply(&current, language)?;
        }
        Ok(current)
    }

    /// Measured Branch Foam against the base.
    ///
    /// # Errors
    ///
    /// Returns [`IngestError`] if materializing the candidate branch fails.
    pub fn foam(&self, language: &Language) -> Result<Foam, IngestError> {
        Ok(self.base.foam(&self.materialize(language)?))
    }
}
