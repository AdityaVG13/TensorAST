//! Stable orbit identities, identity events and worldlines.

use crate::evidence::Evidence;
use core::fmt;
use core::ops::Range;
use std::sync::Arc;

/// Identity independent of a name, a span or a file path. Birth derives it
/// from a structural key; continuity carries an existing id to the next epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrbitId(u128);

impl OrbitId {
    /// Raw bits.
    #[must_use]
    pub const fn bits(self) -> u128 {
        self.0
    }

    /// Rebuild from raw bits (snapshot decode only).
    #[must_use]
    pub const fn from_bits(bits: u128) -> Self {
        Self(bits)
    }

    /// Deterministic structural birth id. The key is built from grammar roles
    /// and scope positions, never from file contents or a bare name.
    #[must_use]
    pub fn birth(parts: &[&str]) -> Self {
        const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
        const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
        let mut hash = OFFSET;
        for part in parts {
            for byte in part.as_bytes() {
                hash ^= u128::from(*byte);
                hash = hash.wrapping_mul(PRIME);
            }
            hash ^= 0xff;
            hash = hash.wrapping_mul(PRIME);
        }
        Self(hash)
    }
}

impl fmt::Display for OrbitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// An identity event. Split and merge are explicit mediated edits; clone/translate/
/// resurrect remain reserved. This crate emits only events it can prove.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    /// The orbit first appeared.
    Birth,
    /// The same structural key continued unchanged.
    Continue,
    /// The same definition survived with a different name.
    Rename,
    /// The same definition survived at a different position or scope.
    Move,
    /// A deliberately split identity; the first target continues, additional
    /// targets receive fresh births and are recorded by the split record.
    Split,
    /// A deliberately merged identity. The surviving target carries this
    /// event; merged-away identities carry `Merge` then `Retire`.
    Merge,
    /// The old definition had no unambiguous successor.
    Retire,
    /// More than one successor matched; no identity was assigned by guess.
    Ambiguous,
}

impl Event {
    /// Canonical wire tag (`0..=7`).
    #[must_use]
    pub const fn to_byte(self) -> u8 {
        match self {
            Self::Birth => 0,
            Self::Continue => 1,
            Self::Rename => 2,
            Self::Move => 3,
            Self::Split => 4,
            Self::Merge => 5,
            Self::Retire => 6,
            Self::Ambiguous => 7,
        }
    }

    /// Decode canonical wire tag.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Birth),
            1 => Some(Self::Continue),
            2 => Some(Self::Rename),
            3 => Some(Self::Move),
            4 => Some(Self::Split),
            5 => Some(Self::Merge),
            6 => Some(Self::Retire),
            7 => Some(Self::Ambiguous),
            _ => None,
        }
    }
}

/// One definition identity in the current snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Orbit {
    id: OrbitId,
    kind: Arc<str>,
    name: Arc<str>,
    scope: Arc<str>,
    slot: Arc<str>,
    name_span: Range<usize>,
    span: Range<usize>,
    evidence: Evidence,
}

impl Orbit {
    pub(crate) fn new(
        id: OrbitId,
        kind: Arc<str>,
        name: Arc<str>,
        scope: Arc<str>,
        slot: Arc<str>,
        spans: (Range<usize>, Range<usize>),
        evidence: Evidence,
    ) -> Self {
        let (name_span, span) = spans;
        Self {
            id,
            kind,
            name,
            scope,
            slot,
            name_span,
            span,
            evidence,
        }
    }

    /// Identity.
    #[must_use]
    pub const fn id(&self) -> OrbitId {
        self.id
    }

    pub(crate) const fn with_id(mut self, id: OrbitId) -> Self {
        self.id = id;
        self
    }

    /// Grammar role suffix from the tags pack, e.g. `function`.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Name bytes from the source.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Structural scope key (role/position path, no names).
    #[must_use]
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// This definition's own structural position under its scope.
    #[must_use]
    pub fn slot(&self) -> &str {
        &self.slot
    }

    /// Exact definition-name span used by external semantic providers.
    #[must_use]
    pub fn name_span(&self) -> Range<usize> {
        self.name_span.clone()
    }

    /// Definition span.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// Structural evidence for the definition.
    #[must_use]
    pub const fn evidence(&self) -> &Evidence {
        &self.evidence
    }
}

/// The receipted event sequence for one orbit across epochs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worldline {
    id: OrbitId,
    events: Vec<Event>,
}

impl Worldline {
    pub(crate) fn new(id: OrbitId, events: Vec<Event>) -> Self {
        Self { id, events }
    }

    /// Identity.
    #[must_use]
    pub const fn id(&self) -> OrbitId {
        self.id
    }

    /// Events in epoch order.
    #[must_use]
    pub fn events(&self) -> &[Event] {
        &self.events
    }
}

/// A name that matched more than one successor or target. The index records
/// it and assigns no identity or relation; ambiguity is a reported cost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ambiguity {
    name: Arc<str>,
    scope: Arc<str>,
    span: Range<usize>,
    candidates: Vec<OrbitId>,
}

impl Ambiguity {
    pub(crate) fn new(
        name: Arc<str>,
        scope: Arc<str>,
        span: Range<usize>,
        candidates: Vec<OrbitId>,
    ) -> Self {
        Self {
            name,
            scope,
            span,
            candidates,
        }
    }

    /// Ambiguous name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Structural scope in which it was ambiguous.
    #[must_use]
    pub fn scope(&self) -> &str {
        &self.scope
    }

    /// Span of the unresolved definition or reference.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }

    /// The candidates that tied. Never guessed between.
    #[must_use]
    pub fn candidates(&self) -> &[OrbitId] {
        &self.candidates
    }
}
