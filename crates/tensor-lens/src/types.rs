//! Public structural lens, budget, receipted view, and capsule-lease types.

use std::fmt;
use tensor_identity::{Grade, OrbitId};
use tensor_index::Workspace;
use tensor_receipt::Receipt;

/// The requested structural lens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Lens {
    /// Definitions with one exact name.
    Definitions,
    /// Direct INVOKE sites originating at definitions with one exact name.
    Calls,
    /// Direct BIND edges originating at definitions with one exact name.
    Dataflow,
    /// Field-plane values for definitions with one exact name.
    Fields,
    /// `effect` field values for definitions with one exact name.
    Effect,
    /// `trust` field values for definitions with one exact name.
    Security,
    /// Definitions grouped by file and language.
    Architecture,
    /// Cross-language direct calls between definitions with one exact name.
    Polyglot,
}

/// One definition in a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// Workspace path.
    pub path: Box<str>,
    /// Definition name.
    pub name: Box<str>,
    /// Grammar role suffix.
    pub kind: Box<str>,
    /// File language name.
    pub language: Box<str>,
    /// Definition span.
    pub span: core::ops::Range<usize>,
    /// Identity.
    pub orbit: OrbitId,
}

/// One direct call edge in a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    /// Source file.
    pub path: Box<str>,
    /// Reference name.
    pub name: Box<str>,
    /// Source language name.
    pub language: Box<str>,
    /// Target language name.
    pub target_language: Box<str>,
    /// Target identity.
    pub target: OrbitId,
    /// Reference span.
    pub span: core::ops::Range<usize>,
    /// Whether an E3 adapter record corroborates this reference.
    pub corroborated: bool,
}

/// One evidenced field value in a view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// Definition identity.
    pub orbit: OrbitId,
    /// Field key.
    pub key: Box<str>,
    /// Field value.
    pub value: Box<str>,
    /// Evidence grade.
    pub grade: Grade,
}

/// One file module in an architecture view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    /// Workspace path.
    pub path: Box<str>,
    /// File language name.
    pub language: Box<str>,
    /// Definitions from this file in the view.
    pub definitions: usize,
}

/// Coarse summary of a view, including what the node budget omitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hologram {
    /// Definitions in the request, before the node budget.
    pub definitions: usize,
    /// Edges in the request, before the node budget.
    pub edges: usize,
    /// Definitions included in the view.
    pub included: usize,
    /// Edges included in the view.
    pub included_edges: usize,
    /// Field values in the request.
    pub fields: usize,
    /// Field values included in the view.
    pub included_fields: usize,
    /// Estimated result bytes at the exact view.
    pub estimated_bytes: usize,
    /// Estimated tokens (`bytes / 4`).
    pub estimated_tokens: usize,
    /// Evidence grade.
    pub grade: Grade,
}

/// Canonical structural result plus its receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// Requested lens.
    pub lens: Lens,
    /// Definitions.
    pub nodes: Vec<Node>,
    /// Direct calls.
    pub edges: Vec<Edge>,
    /// Field-plane values.
    pub fields: Vec<Field>,
    /// File/language modules, filled by the architecture and polyglot lenses.
    pub modules: Vec<Module>,
    /// Verification-bearing receipt.
    pub receipt: Receipt,
    /// Coarse summary, including omitted definitions and edges.
    pub hologram: Hologram,
}

impl View {
    /// Files this view read, sorted and deduplicated.
    #[must_use]
    pub fn dependencies(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .nodes
            .iter()
            .map(|node| node.path.as_ref())
            .chain(self.edges.iter().map(|edge| edge.path.as_ref()))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// What a lens does when the exact node set exceeds the budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    /// Refuse the request with [`LensError::BudgetExceeded`].
    Exact,
    /// Keep the first `budget` definitions and name the omission in residue.
    Degrade,
}

/// Exact requirement for one request, computed before materialization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Requested lens.
    pub lens: Lens,
    /// Definitions with the requested name.
    pub definitions: usize,
    /// Definition orbit names the exact view would return.
    pub nodes: Vec<Box<str>>,
    /// Direct call edges the lens would return.
    pub edges: usize,
    /// Field values the lens would return.
    pub fields: usize,
    /// Node budget the exact view needs.
    pub minimum_budget: usize,
    /// Whether the caller's budget covers the exact view.
    pub sufficient: bool,
    /// Evidence grade the exact view would carry.
    pub grade: Grade,
    /// Estimated canonical result bytes at the exact view.
    pub estimated_bytes: usize,
    /// Estimated tokens (`estimated_bytes / 4`) at the exact view.
    pub estimated_tokens: usize,
}

/// Caller limits for one lens request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Budget {
    /// Maximum definitions.
    pub nodes: usize,
    /// Maximum estimated tokens.
    pub tokens: usize,
}

/// Why a lens could not be materialized.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LensError {
    /// No definition with the requested name exists.
    MissingName,
    /// The view exceeded the caller's explicit node limit.
    BudgetExceeded,
    /// The view exceeded the caller's explicit token limit.
    TokenBudgetExceeded,
}

impl fmt::Display for LensError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingName => f.write_str("lens target name is absent"),
            Self::BudgetExceeded => f.write_str("lens node budget exceeded"),
            Self::TokenBudgetExceeded => f.write_str("lens token budget exceeded"),
        }
    }
}

impl std::error::Error for LensError {}

/// A view published under a lease.
///
/// The lease binds the view to the workspace frontier it was built from and an
/// epoch. A capsule is valid only while both still hold; an unrelated file
/// change moves the frontier and an expired epoch invalidates it even when the
/// files are unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capsule {
    /// Published view.
    pub view: View,
    /// Validity lease.
    pub lease: Lease,
    /// What the request asked for.
    pub intent: Intent,
    /// Fuel this capsule may spend on one turn.
    pub fuel: Fuel,
    /// Ambiguity sets the caller must resolve before mutating.
    pub ambiguities: usize,
}

/// What one capsule request asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Intent {
    /// Requested lens.
    pub lens: Lens,
    /// Target name.
    pub name: Box<str>,
    /// Node budget.
    pub budget: usize,
    /// Optional token budget.
    pub tokens: Option<usize>,
}

/// Fuel a capsule authority may spend on one turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fuel {
    /// Maximum definitions.
    pub nodes: usize,
    /// Maximum estimated tokens.
    pub tokens: usize,
}

/// Validity window of a capsule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lease {
    /// Workspace dependency frontier the view was built from.
    pub frontier: [u8; 32],
    /// Last epoch at which the capsule may be reused.
    pub expires_epoch: u64,
}

impl Capsule {
    /// Publish a view with its intent, fuel and ambiguity count.
    #[must_use]
    pub fn new(
        view: View,
        expires_epoch: u64,
        intent: Intent,
        fuel: Fuel,
        ambiguities: usize,
    ) -> Self {
        let frontier = view.receipt.frontier();
        Self {
            view,
            lease: Lease {
                frontier,
                expires_epoch,
            },
            intent,
            fuel,
            ambiguities,
        }
    }

    /// Whether the capsule is reusable for `workspace` at `epoch`.
    #[must_use]
    pub fn valid(&self, workspace: &Workspace, epoch: u64) -> bool {
        epoch <= self.lease.expires_epoch
            && workspace.fingerprint_of(self.view.dependencies()) == self.lease.frontier
    }

    /// Whether the capsule may spend one more turn's `requested` fuel.
    #[must_use]
    pub fn authorize(&self, requested: Fuel) -> bool {
        requested.nodes <= self.fuel.nodes && requested.tokens <= self.fuel.tokens
    }

    /// Whether the caller must resolve ambiguities before mutating.
    #[must_use]
    pub const fn ambiguous(&self) -> bool {
        self.ambiguities > 0
    }

    /// Spend one turn's `requested` fuel, refusing when it exceeds the grant.
    pub fn spend(&mut self, requested: Fuel) -> bool {
        if !self.authorize(requested) {
            return false;
        }
        self.fuel.nodes -= requested.nodes;
        self.fuel.tokens -= requested.tokens;
        true
    }

    /// Fuel still available on this capsule.
    #[must_use]
    pub const fn remaining(&self) -> Fuel {
        self.fuel
    }
}
