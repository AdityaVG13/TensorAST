//! Exactly two structural relation families: BIND and INVOKE.

use crate::evidence::Evidence;
use crate::orbit::OrbitId;
use core::ops::Range;
use std::sync::Arc;

/// Stage 1 admits exactly these two families.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// A non-call reference name resolves to one definition.
    Bind,
    /// A call-role reference resolves to one definition.
    Invoke,
}

/// One structural relation from a reference span to a definition orbit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    family: Family,
    target: OrbitId,
    source: Option<OrbitId>,
    name: Arc<str>,
    span: Range<usize>,
    name_span: Range<usize>,
    evidence: Evidence,
}

impl Relation {
    pub(crate) fn new(
        family: Family,
        target: OrbitId,
        source: Option<OrbitId>,
        name: Arc<str>,
        span: Range<usize>,
        name_span: Range<usize>,
        evidence: Evidence,
    ) -> Self {
        Self {
            family,
            target,
            source,
            name,
            span,
            name_span,
            evidence,
        }
    }

    /// Family.
    #[must_use]
    pub const fn family(&self) -> Family {
        self.family
    }

    /// Definition orbit this reference points at.
    #[must_use]
    pub const fn target(&self) -> OrbitId {
        self.target
    }

    /// Smallest definition orbit containing the reference, when one does.
    #[must_use]
    pub const fn source(&self) -> Option<OrbitId> {
        self.source
    }

    /// Reference name bytes.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reference span (the role node joined with the name).
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// Exact name span an external adapter reports.
    #[must_use]
    pub fn name_span(&self) -> Range<usize> {
        self.name_span.clone()
    }

    /// Structural evidence for this relation.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }
}
