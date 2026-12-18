// The crate documentation is the contract, so every code block is a doc-test.
#![doc = include_str!("../CONTRACT.md")]
// The two `unsafe` blocks of query capture storage sit in `arena.rs` under their own allows.
#[deny(unsafe_code)]
mod arena;
mod capture_names;
#[forbid(unsafe_code)]
mod digest;
#[forbid(unsafe_code)]
mod facade;
#[forbid(unsafe_code)]
#[path = "facade/gzip.rs"]
mod gzip;
// The one `unsafe` call (feature `mmap`) sits in `store/map.rs` under its own allow.
#[deny(unsafe_code)]
pub mod store;
#[forbid(unsafe_code)]
pub mod streaming_iterator;
pub use facade::{
    CallSite, CapabilityRequirement, CaptureQuantifier, CompileSpanCause, CompileSpanError, Decode,
    IncludedRangesError, InputEdit, JobHit, JobSpan, Language, LanguageActivationError,
    LanguageArtifact, LanguageBundle, LanguageBundleEntry, LanguageBundleError, LanguageDescriptor,
    LanguageError, LanguageLoadError, LanguageMetadata, LanguageRef, LanguageSpec, LogType, Logger,
    LookaheadIterator, LossyUtf8, NamedCapture, NamedSpan, Node, OwnedQueryMatch, ParseFailure,
    ParseOptions, ParseState, Parser, Point, Query, QueryCapture, QueryCaptures, QueryCursor,
    QueryCursorOptions, QueryCursorState, QueryError, QueryErrorKind, QueryMatch, QueryMatches,
    QueryPacks, QueryPredicate, QueryPredicateArg, QueryProperty, Range, SPECS,
    SUPPORTED_CAPABILITIES, StructuralJob, Surface, Tag, TagsConfiguration, TagsContext, TagsError,
    TextProvider, Tree, TreeCursor, compile_span, construct_at_line, format_sexp,
};
pub use facade::tags;
pub use streaming_iterator::{StreamingIterator, StreamingIteratorMut};

/// `(language, licence text)` for every language embedded in this build, sorted
/// by name: the upstream LICENSE each recipe pins. A language resolved from a
/// `TENSORAST_LANG_DIR` that holds no `<name>.LICENSE` or `<sha256>.LICENSE`
/// (and none in the store) has no entry; only perl pins no licence file.
#[must_use]
pub fn third_party_notices() -> &'static [(&'static str, &'static str)] {
    facade::notices()
}

/// Latest grammar ABI accepted by this compatibility surface.
pub const LANGUAGE_VERSION: usize = 15;
/// Oldest grammar ABI accepted by this compatibility surface.
pub const MIN_COMPATIBLE_LANGUAGE_VERSION: usize = 13;

// Logger storage promises an auto-trait, not shared callback invocation.
mod logger {
    #[forbid(unsafe_code)]
    #[derive(Default)]
    pub(crate) struct LoggerSlot<'a>(Option<crate::Logger<'a>>);

    #[forbid(unsafe_code)]
    impl<'a> LoggerSlot<'a> {
        pub(crate) fn set(&mut self, logger: Option<crate::Logger<'a>>) {
            self.0 = logger;
        }

        pub(crate) fn as_ref(&self) -> Option<&crate::Logger<'a>> {
            self.0.as_ref()
        }

        pub(crate) fn as_mut(&mut self) -> Option<&mut crate::Logger<'a>> {
            self.0.as_mut()
        }
    }

    // SAFETY: shared access exposes only an opaque FnMut trait object, never
    // its concrete captures. Calling or replacing it requires an exclusive
    // mutable borrow of this slot. The object is Send, so moving exclusive
    // ownership between threads is valid. No callback runs through &self.
    // Do not generalize this holder to concrete callback types or add shared
    // invocation: either would invalidate this encapsulation argument.
    #[allow(unsafe_code)]
    unsafe impl Sync for LoggerSlot<'_> {}
}
