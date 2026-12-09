//! External binding evidence. An adapter may corroborate a structural relation
//! or resolve a structural ambiguity, but it cannot invent syntax: every record
//! must name an existing definition span and an existing reference span.

use crate::evidence::{Channel, Evidence, Grade};
use crate::index::Index;
use crate::orbit::OrbitId;
use crate::relation::{Family, Relation};
use core::ops::Range;

/// One binding claim from an external adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalBinding {
    /// Adapter identity, e.g. `rust-analyzer`.
    pub adapter: Box<str>,
    /// Reference name exactly as the adapter resolved it.
    pub name: Box<str>,
    /// Reference span in the indexed source.
    pub span: Range<usize>,
    /// Declaration span the reference resolves to.
    pub target: Range<usize>,
}

/// Why an external binding was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingRefusal {
    /// The supplied source does not match the index's exact source digest.
    SourceMismatch,
    /// The reference span is outside the source or empty.
    BadReferenceSpan,
    /// The target span is outside the source or empty.
    BadTargetSpan,
    /// The adapter name does not equal the source bytes at the reference span.
    NameMismatch,
    /// No definition orbit contains the target span with the claimed name.
    UnknownDefinition,
    /// More than one definition orbit contains the target span.
    AmbiguousDefinition,
    /// A structural relation at the reference span points at another orbit.
    TargetConflict,
    /// No structural relation or ambiguity points at that definition.
    NoStructuralCandidate,
    /// More than one structural candidate matched; the adapter did not select.
    AmbiguousCandidate,
    /// The record names an adapter different from the batch adapter.
    AdapterMismatch,
}

/// A binding accepted at E3, joined to the structural reference.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Corroboration {
    adapter: Box<str>,
    name: Box<str>,
    span: Range<usize>,
    target: OrbitId,
    family: Option<Family>,
    evidence: Evidence,
}

impl Corroboration {
    /// Rebuild a corroboration from persisted fields. Used by workspace roots.
    #[must_use]
    pub fn new(
        adapter: &str,
        name: &str,
        span: Range<usize>,
        target: OrbitId,
        family: Option<Family>,
    ) -> Self {
        let evidence = Evidence::imported(span.clone());
        Self {
            adapter: adapter.into(),
            name: name.into(),
            span,
            target,
            family,
            evidence,
        }
    }

    /// Adapter that supplied the binding.
    #[must_use]
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// Reference name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reference span.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// Definition orbit.
    #[must_use]
    pub const fn target(&self) -> OrbitId {
        self.target
    }

    /// Family derived from the selected structural relation or, when the
    /// adapter resolved an ambiguity, from the reference role. `None` only
    /// when the family cannot be classified.
    #[must_use]
    pub const fn family(&self) -> Option<Family> {
        self.family
    }

    /// E3 imported evidence.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }
}

/// Result of one adapter batch: accepted corroborations and explicit refusals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingReport {
    corroborated: Vec<Corroboration>,
    refused: Vec<(usize, BindingRefusal)>,
}

impl BindingReport {
    /// Accepted bindings.
    #[must_use]
    pub fn corroborated(&self) -> &[Corroboration] {
        &self.corroborated
    }

    /// Refused record index and reason.
    #[must_use]
    pub fn refused(&self) -> &[(usize, BindingRefusal)] {
        &self.refused
    }
}

impl Index {
    /// Validate adapter records against this index and the exact source bytes.
    /// A record is accepted only when its reference span is a structural
    /// relation span (or an ambiguity span) and its target span contains a
    /// known definition orbit with the claimed name.
    #[must_use]
    pub fn corroborate(
        &self,
        source: &[u8],
        adapter: &str,
        records: &[ExternalBinding],
    ) -> BindingReport {
        let mut corroborated = Vec::new();
        let mut refused = Vec::new();
        if crate::sha256(source) != self.source_digest() {
            return BindingReport {
                corroborated,
                refused: (0..records.len())
                    .map(|index| (index, BindingRefusal::SourceMismatch))
                    .collect(),
            };
        }
        for (index, record) in records.iter().enumerate() {
            match self.validate_binding(source, adapter, record) {
                Ok(binding) => corroborated.push(binding),
                Err(reason) => refused.push((index, reason)),
            }
        }
        BindingReport {
            corroborated,
            refused,
        }
    }

    fn validate_binding(
        &self,
        source: &[u8],
        adapter: &str,
        record: &ExternalBinding,
    ) -> Result<Corroboration, BindingRefusal> {
        if record.adapter.as_ref() != adapter {
            return Err(BindingRefusal::AdapterMismatch);
        }
        let span = record.span.start..record.span.end;
        let name = source
            .get(span.start..span.end)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
            .ok_or(BindingRefusal::BadReferenceSpan)?;
        if name != record.name.as_ref() {
            return Err(BindingRefusal::NameMismatch);
        }
        if record.target.start >= record.target.end || record.target.end > source.len() {
            return Err(BindingRefusal::BadTargetSpan);
        }
        let definitions: Vec<_> = self
            .orbits()
            .iter()
            .filter(|orbit| {
                orbit.name() == record.name.as_ref()
                    && orbit.span().start <= record.target.start
                    && record.target.end <= orbit.span().end
            })
            .collect();
        let [definition] = definitions.as_slice() else {
            return Err(if definitions.is_empty() {
                BindingRefusal::UnknownDefinition
            } else {
                BindingRefusal::AmbiguousDefinition
            });
        };
        let structural: Vec<&Relation> = self
            .relations()
            .iter()
            .filter(|relation| relation.name_span() == span)
            .collect();
        if !structural.is_empty()
            && structural
                .iter()
                .any(|relation| relation.target() != definition.id())
        {
            return Err(BindingRefusal::TargetConflict);
        }
        let families: Vec<Family> = structural
            .iter()
            .filter(|relation| relation.target() == definition.id())
            .map(|relation| relation.family())
            .collect();
        let reference_family = self
            .references()
            .iter()
            .find(|reference| reference.name_span() == span)
            .map(|reference| {
                if reference.kind() == "call" {
                    Family::Invoke
                } else {
                    Family::Bind
                }
            });
        let family = match families.as_slice() {
            [] => reference_family,
            [family] => Some(*family),
            _ => return Err(BindingRefusal::AmbiguousCandidate),
        };
        let structural_candidate = !structural.is_empty()
            || self.ambiguities().iter().any(|ambiguity| {
                ambiguity.span() == span && ambiguity.candidates().contains(&definition.id())
            });
        if !structural_candidate {
            return Err(BindingRefusal::NoStructuralCandidate);
        }
        Ok(Corroboration {
            adapter: adapter.into(),
            name: record.name.as_ref().into(),
            span: span.start..span.end,
            target: definition.id(),
            family,
            evidence: Evidence::new(Grade::E3, Channel::Imported, span),
        })
    }
}
