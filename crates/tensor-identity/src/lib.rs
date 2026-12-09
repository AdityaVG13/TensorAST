//! Structural identity above the universal syntax engine.
//!
//! The index asks each language's shipped `tags` query pack for definitions
//! and references. It then derives:
//!
//! - a monotone evidence grade (never above E2 here),
//! - a stable [`OrbitId`] from a structural scope key (role and position, not
//!   a name or a content hash),
//! - worldline events across edits, reusing an id only when exactly one
//!   successor matches,
//! - exactly two relation families, [`Family::Bind`] and [`Family::Invoke`].
//!
//! No language name, grammar path or node kind appears in this crate. A
//! language participates by shipping a tags pack; adding one costs no code.
//!
//! What is *not* claimed: binding resolution, types, effects, cross-file
//! links, or split/merge identity. Ambiguous successors and targets are
//! reported in [`Index::ambiguities`] instead of being guessed.

#![forbid(unsafe_code)]

mod binding;
mod codec;
mod evidence;
mod field;
mod index;
mod intern;
mod orbit;
mod reference;
mod relation;
mod root;

pub use binding::{BindingRefusal, BindingReport, Corroboration, ExternalBinding};
pub use field::{CorroboratedField, ExternalField, FieldRefusal, FieldReport};
pub use codec::{DecodeError, wire};
pub use tensor_digest::sha256;
pub use evidence::{Channel, Evidence, Grade};
pub use index::{BuildError, Index, Merge, Rename, Split, language_identity};
pub use orbit::{Ambiguity, Event, Orbit, OrbitId, Worldline};
pub use reference::Reference;
pub use relation::{Family, Relation};
pub use root::{RootError, SavedRoot};
