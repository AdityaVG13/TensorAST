//! External field evidence. An adapter may supply a semantic value for a known
//! definition; the identity layer checks the definition name span and stores
//! the value at E3. It never invents a definition or a span.

use crate::evidence::{Channel, Evidence, Grade};
use crate::index::Index;
use crate::orbit::OrbitId;
use core::ops::Range;

/// One semantic field claim from an external adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalField {
    /// Adapter identity, e.g. `rust-analyzer`.
    pub adapter: Box<str>,
    /// Definition name exactly as the adapter read it.
    pub name: Box<str>,
    /// Definition name span in the indexed source.
    pub span: Range<usize>,
    /// Field key, e.g. `type` or `effect`.
    pub key: Box<str>,
    /// Field value as the adapter reported it.
    pub value: Box<str>,
}

/// Why an external field was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldRefusal {
    /// The supplied source does not match the index's exact source digest.
    SourceMismatch,
    /// The name span is outside the source or empty.
    BadSpan,
    /// The source bytes at the span do not equal the claimed name.
    NameMismatch,
    /// No definition orbit contains the span with the claimed name.
    UnknownDefinition,
    /// More than one definition orbit contains the span.
    AmbiguousDefinition,
    /// The key is empty or too long.
    BadKey,
    /// The value is empty or too long.
    BadValue,
    /// A structural key (`name`, `kind`, `scope`, `file`) disagrees with the
    /// indexed value; an adapter may corroborate it, not rewrite it.
    StructuralConflict,
    /// The record names an adapter different from the batch adapter.
    AdapterMismatch,
}

/// An accepted field at E3, joined to the definition orbit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorroboratedField {
    adapter: Box<str>,
    name: Box<str>,
    span: Range<usize>,
    target: OrbitId,
    key: Box<str>,
    value: Box<str>,
    evidence: Evidence,
}

impl CorroboratedField {
    /// Rebuild a field from persisted components.
    #[must_use]
    pub fn new(
        adapter: &str,
        name: &str,
        span: Range<usize>,
        target: OrbitId,
        key: &str,
        value: &str,
    ) -> Self {
        Self {
            adapter: adapter.into(),
            name: name.into(),
            span: span.clone(),
            target,
            key: key.into(),
            value: value.into(),
            evidence: Evidence::imported(span),
        }
    }

    /// Adapter that supplied the field.
    #[must_use]
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// Definition name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Definition name span.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// Definition orbit.
    #[must_use]
    pub const fn target(&self) -> OrbitId {
        self.target
    }

    /// Field key.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Field value.
    #[must_use]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// E3 imported evidence.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }
}

/// Result of one adapter field batch: accepted fields and explicit refusals.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldReport {
    accepted: Vec<CorroboratedField>,
    refused: Vec<(usize, FieldRefusal)>,
}

impl FieldReport {
    /// Accepted fields.
    #[must_use]
    pub fn accepted(&self) -> &[CorroboratedField] {
        &self.accepted
    }

    /// Refused record index and reason.
    #[must_use]
    pub fn refused(&self) -> &[(usize, FieldRefusal)] {
        &self.refused
    }
}

impl Index {
    /// Validate adapter field records against this index and its exact source.
    ///
    /// A record is accepted only when its name span lies inside exactly one
    /// definition orbit with the claimed name and the key and value are
    /// bounded and non-empty. The accepted field is E3, channel `Imported`.
    #[must_use]
    pub fn corroborate_fields(
        &self,
        source: &[u8],
        adapter: &str,
        records: &[ExternalField],
    ) -> FieldReport {
        let mut accepted = Vec::new();
        let mut refused = Vec::new();
        if crate::sha256(source) != self.source_digest() {
            return FieldReport {
                accepted,
                refused: (0..records.len())
                    .map(|index| (index, FieldRefusal::SourceMismatch))
                    .collect(),
            };
        }
        for (index, record) in records.iter().enumerate() {
            match self.validate_field(source, adapter, record) {
                Ok(field) => accepted.push(field),
                Err(reason) => refused.push((index, reason)),
            }
        }
        FieldReport { accepted, refused }
    }

    fn validate_field(
        &self,
        source: &[u8],
        adapter: &str,
        record: &ExternalField,
    ) -> Result<CorroboratedField, FieldRefusal> {
        if record.adapter.as_ref() != adapter {
            return Err(FieldRefusal::AdapterMismatch);
        }
        let span = record.span.start..record.span.end;
        if span.start >= span.end || span.end > source.len() {
            return Err(FieldRefusal::BadSpan);
        }
        let name = source
            .get(span.start..span.end)
            .and_then(|bytes| core::str::from_utf8(bytes).ok());
        if name != Some(record.name.as_ref()) {
            return Err(FieldRefusal::NameMismatch);
        }
        if record.key.is_empty() || record.key.len() > 64 {
            return Err(FieldRefusal::BadKey);
        }
        if record.value.is_empty() || record.value.len() > 256 {
            return Err(FieldRefusal::BadValue);
        }
        let mut definitions = self.orbits().iter().filter(|orbit| {
            orbit.name() == record.name.as_ref()
                && orbit.span().start <= span.start
                && span.end <= orbit.span().end
        });
        let definition = definitions.next().ok_or(FieldRefusal::UnknownDefinition)?;
        if definitions.next().is_some() {
            return Err(FieldRefusal::AmbiguousDefinition);
        }
        let expected = match record.key.as_ref() {
            "name" => Some(definition.name()),
            "kind" => Some(definition.kind()),
            "scope" => Some(definition.scope()),
            "file" => Some(self.file()),
            _ => None,
        };
        if expected.is_some_and(|expected| expected != record.value.as_ref()) {
            return Err(FieldRefusal::StructuralConflict);
        }
        Ok(CorroboratedField {
            adapter: record.adapter.as_ref().into(),
            name: record.name.as_ref().into(),
            span: span.start..span.end,
            target: definition.id(),
            key: record.key.as_ref().into(),
            value: record.value.as_ref().into(),
            evidence: Evidence::new(Grade::E3, Channel::Imported, span),
        })
    }
}
