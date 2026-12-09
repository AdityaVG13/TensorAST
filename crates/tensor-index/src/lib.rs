//! Multi-file ingest and deterministic structural queries.
//!
//! One engine parse per file, one [`tensor_identity::Index`] per file, and a stable path order.
//! Ingest never guesses a language; the caller supplies the roster handle.
//! Update reuses the previous index to carry identities; a path's epoch rises
//! only when continuity ran. Duplicate names across files stay separate.
//!
//! This crate does not resolve imports. It accepts external E3 cross-file
//! bindings only when an adapter names a real structural reference and a unique
//! same-name definition. Queries return the structural facts the identity layer
//! proved, with their evidence grades and ambiguity candidate sets.

#![forbid(unsafe_code)]

mod branch;
mod fossil;
mod model;
mod persistence;
mod workspace;

pub use branch::{Branch, Mutation};
pub use fossil::{Fossil, fossil, rebirth};
pub use model::{
    AmbiguityView, Definition, Differential, ExternalWorkspaceBinding, File, Foam, Forecast,
    IngestError, RelationView, Workspace, WorkspaceBindingRefusal, WorkspaceBindingReport,
};
pub use persistence::{OpenError, SavedWorkspace};
