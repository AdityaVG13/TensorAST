//! Structural reference sites, whether or not a local definition exists.

use core::ops::Range;
use std::sync::Arc;

/// One reference the tags pack identified, with its scope and exact name span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    kind: Arc<str>,
    name: Arc<str>,
    scope: Arc<str>,
    span: Range<usize>,
    name_span: Range<usize>,
}

impl Reference {
    pub(crate) fn new(
        kind: Arc<str>,
        name: Arc<str>,
        scope: Arc<str>,
        span: Range<usize>,
        name_span: Range<usize>,
    ) -> Self {
        Self {
            kind,
            name,
            scope,
            span,
            name_span,
        }
    }

    /// Grammar role suffix, e.g. `call`.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Reference name bytes.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Structural scope key the reference sits in.
    #[must_use]
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Role span (role node joined with the name).
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// Exact identifier span an adapter reports.
    #[must_use]
    pub fn name_span(&self) -> Range<usize> {
        self.name_span.clone()
    }
}
