//! Evidence grades and channels. Nothing in this crate claims above structural
//! grade: a tags capture proves the grammar's shape and a name, not a type,
//! binding resolution or effect.

use core::ops::Range;

/// Monotone evidence grade. Higher grades include everything the lower ones
/// proved; joining two observations takes the maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Grade {
    /// Exact bytes or observed event.
    E0,
    /// Lexical token and name.
    E1,
    /// Structural role and scope.
    E2,
    /// Binding, type or effect from an independent adapter.
    E3,
    /// Corroborated by more than one independent channel.
    E4,
    /// Engine-mediated invariant with a receipt.
    E5,
}

impl Grade {
    /// Stable short label.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::E0 => "E0",
            Self::E1 => "E1",
            Self::E2 => "E2",
            Self::E3 => "E3",
            Self::E4 => "E4",
            Self::E5 => "E5",
        }
    }

    /// Evidence is monotone: `join` never lowers a grade.
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        if self as u8 >= other as u8 { self } else { other }
    }

    /// Canonical wire tag (`0..=5`).
    #[must_use]
    pub const fn to_byte(self) -> u8 {
        match self {
            Self::E0 => 0,
            Self::E1 => 1,
            Self::E2 => 2,
            Self::E3 => 3,
            Self::E4 => 4,
            Self::E5 => 5,
        }
    }

    /// Decode canonical wire tag.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::E0),
            1 => Some(Self::E1),
            2 => Some(Self::E2),
            3 => Some(Self::E3),
            4 => Some(Self::E4),
            5 => Some(Self::E5),
            _ => None,
        }
    }
}

/// Where a fact came from. Structural facts derived from the grammar's own
/// query pack are `Derived`; this crate never emits another channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    /// Imported from an external declaration.
    Imported,
    /// Declared by a caller or descriptor.
    Declared,
    /// Derived from the universal syntax result.
    Derived,
    /// Proposed by the engine without external corroboration.
    EngineProposed,
    /// Carried from a foreign representation.
    Transplanted,
    /// Trusted fossil bytes.
    FossilTrusted,
}

impl Channel {
    /// Canonical wire tag (`0..=5`).
    #[must_use]
    pub const fn to_byte(self) -> u8 {
        match self {
            Self::Imported => 0,
            Self::Declared => 1,
            Self::Derived => 2,
            Self::EngineProposed => 3,
            Self::Transplanted => 4,
            Self::FossilTrusted => 5,
        }
    }

    /// Decode canonical wire tag.
    #[must_use]
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Imported),
            1 => Some(Self::Declared),
            2 => Some(Self::Derived),
            3 => Some(Self::EngineProposed),
            4 => Some(Self::Transplanted),
            5 => Some(Self::FossilTrusted),
            _ => None,
        }
    }
}

/// One graded observation over a byte span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    grade: Grade,
    channel: Channel,
    span: Range<usize>,
}

impl Evidence {
    pub(crate) fn new(grade: Grade, channel: Channel, span: Range<usize>) -> Self {
        Self { grade, channel, span }
    }

    /// Rebuild evidence from persisted fields.
    #[must_use]
    pub fn from_parts(grade: Grade, channel: Channel, span: Range<usize>) -> Self {
        Self::new(grade, channel, span)
    }

    /// A structural observation: the tags pack named this role at this span.
    #[must_use]
    pub fn structural(span: Range<usize>) -> Self {
        Self {
            grade: Grade::E1,
            channel: Channel::Derived,
            span,
        }
    }

    /// An externally supplied binding observation.
    #[must_use]
    pub fn imported(span: Range<usize>) -> Self {
        Self {
            grade: Grade::E3,
            channel: Channel::Imported,
            span,
        }
    }

    /// A structural observation placed in a scope and linked to an identity.
    #[must_use]
    pub fn scoped(span: Range<usize>) -> Self {
        Self {
            grade: Grade::E2,
            channel: Channel::Derived,
            span,
        }
    }

    /// Grade.
    #[must_use]
    pub const fn grade(&self) -> Grade {
        self.grade
    }

    /// Provenance channel.
    #[must_use]
    pub const fn channel(&self) -> Channel {
        self.channel
    }

    /// Byte span in the source the index was built from.
    #[must_use]
    pub fn span(&self) -> Range<usize> {
        self.span.clone()
    }
}
