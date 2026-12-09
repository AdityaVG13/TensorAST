//! Public `tensor_syntax::{Language, Parser}` types over tensor-engine.
//!
//! These names are the product seam: they load language files.

#[macro_use]
mod catalog;
mod bundle;
mod langfiles;
mod language;
mod parser;
mod projection;
pub mod query;
mod roster;
mod strip;
pub mod tags;
mod tree;
mod types;

pub use bundle::{LanguageArtifact, LanguageBundle, LanguageBundleEntry, LanguageBundleError};
pub(crate) use langfiles::notices;
pub use language::{
    Language, LanguageActivationError, LanguageError, LanguageLoadError, LanguageRef,
};
pub use parser::{
    Decode, IncludedRangesError, LogType, Logger, LookaheadIterator, ParseFailure, ParseOptions,
    ParseState, Parser,
};
pub use projection::{
    CompileSpanCause, CompileSpanError, JobHit, compile_span, construct_at_line,
};
pub use query::{
    CaptureQuantifier, OwnedQueryMatch, Query, QueryCapture, QueryCaptures, QueryCursor,
    QueryCursorOptions, QueryCursorState, QueryError, QueryErrorKind, QueryMatch, QueryMatches,
    QueryPredicate, QueryPredicateArg, QueryProperty, TextProvider,
};
pub use roster::{LanguageSpec, SPECS};
pub use tags::{NamedCapture, Tag, TagsConfiguration, TagsContext, TagsError};
pub use tree::{Node, Tree, TreeCursor, format_sexp};
pub use types::InputEdit;
pub use types::{
    CallSite, CapabilityRequirement, JobSpan, LanguageDescriptor, LanguageMetadata, LossyUtf8,
    NamedSpan, Point, QueryPacks, Range, SUPPORTED_CAPABILITIES, StructuralJob, Surface,
};
