//! Budgeted task-shaped views over evidenced workspace facts.
//!
//! Each view carries its dependency frontier, receipt, fidelity grade, residue
//! and hologram summary. Node/token budgets bound materialization; capsules add
//! explicit intent, fuel and a lease without granting implicit mutation authority.

#![forbid(unsafe_code)]

mod materialize;
mod types;

pub use types::{
    Budget, Capsule, Edge, Field, Fuel, Hologram, Intent, Lease, Lens, LensError, Mode, Module,
    Node, Plan, View,
};

use tensor_index::Workspace;

impl Lens {
    /// Materialize this lens under an explicit node budget.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if `name` has no definition or exceeds `node_budget`.
    pub fn materialize(
        self,
        workspace: &Workspace,
        name: &str,
        node_budget: usize,
    ) -> Result<View, LensError> {
        self.materialize_with(workspace, name, node_budget, Mode::Exact)
    }

    /// Materialize under an explicit node and token budget.
    ///
    /// The token check uses the plan's exact estimate before any nodes are
    /// built, so a refused request never pays for materialization.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if `name` is missing or the node/token budget is exceeded.
    pub fn materialize_budgeted(
        self,
        workspace: &Workspace,
        name: &str,
        budget: Budget,
        mode: Mode,
    ) -> Result<View, LensError> {
        materialize::materialize_lens(self, workspace, name, budget.nodes, Some(budget.tokens), mode)
    }

    /// Report the exact requirement for one request without building a view.
    ///
    /// This is the sufficiency predicate: `minimum_budget` is the definition
    /// count, `edges` is the exact direct-call count, and `sufficient` says
    /// whether the caller's budget covers the exact view.
    ///
    /// # Errors
    ///
    /// Returns [`LensError::MissingName`] if `name` has no definition in `workspace`.
    pub fn plan(self, workspace: &Workspace, name: &str, budget: usize) -> Result<Plan, LensError> {
        materialize::plan_lens(self, workspace, name, budget)
    }

    /// Materialize under an explicit budget, refusing or degrading as asked.
    ///
    /// Degrading never truncates silently: the receipt residue names how many
    /// definitions the budget omitted, and the view keeps the first `budget`
    /// definitions in workspace order.
    ///
    /// # Errors
    ///
    /// Returns [`LensError`] if `name` is missing or `mode` is [`Mode::Exact`]
    /// and `node_budget` is insufficient.
    pub fn materialize_with(
        self,
        workspace: &Workspace,
        name: &str,
        node_budget: usize,
        mode: Mode,
    ) -> Result<View, LensError> {
        materialize::materialize_lens(self, workspace, name, node_budget, None, mode)
    }
}
