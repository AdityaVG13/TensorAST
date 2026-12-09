//! Heat death and rebirth. A fossil is a factorized workspace snapshot with a
//! dormancy epoch and the workspace fingerprint it claims. Rebirth reproduces
//! the exact fingerprint or fails closed.

use crate::model::Workspace;
use tensor_syntax::Language;

/// A factorized workspace snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fossil {
    /// (path, language, source) in path order.
    pub files: Vec<(Box<str>, Box<str>, Box<str>)>,
    /// Workspace fingerprint the fossil claims.
    pub digest: [u8; 32],
    /// Dormancy epoch.
    pub epoch: u64,
}

/// Factorize one workspace into a fossil at `epoch`.
#[must_use]
pub fn fossil(workspace: &Workspace, epoch: u64) -> Fossil {
    Fossil {
        files: workspace
            .files()
            .map(|(path, file)| (path.into(), file.language().into(), file.source().into()))
            .collect(),
        digest: workspace.fingerprint(),
        epoch,
    }
}

/// Rebuild a workspace from a fossil. Returns `None` when a file cannot be
/// re-ingested or when the rebuilt fingerprint differs from the claimed one.
#[must_use]
pub fn rebirth(fossil: &Fossil) -> Option<Workspace> {
    let mut workspace = Workspace::new();
    for (path, language, source) in &fossil.files {
        let language = Language::named(language)?;
        workspace.ingest(path, &language, source).ok()?;
    }
    (workspace.fingerprint() == fossil.digest).then_some(workspace)
}
