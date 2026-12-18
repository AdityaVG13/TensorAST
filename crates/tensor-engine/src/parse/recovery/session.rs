//! Tree-free lockstep frontier scheduler and deferred-conflict session driver.
//! Layer 6 in `facts -> machine -> frontier -> eof -> nominate -> session -> publish`.
//! Never imports `Builder` or materializes syntax trees; imports strictly from
//! `super::{facts, machine, frontier, eof, nominate}`.
//!
//! Acyclic submodule DAG inside `session/`:
//! - `context`, `plans` (Layer 0 leaves)
//! - `pressure`, `observation`, `padding` (Layer 1 -> `context`)
//! - `advance` (Layer 2 -> `context`, `pressure`)
//! - `returns` (Layer 2 -> `context`, `observation`, `padding`)
//! - `error_step` (Layer 3 -> `context`, `returns`)
//! - `paused` (Layer 4 -> `context`, `error_step`, `plans`)
//! - `driver` (Layer 5 -> `context`, `advance`, `error_step`, `observation`, `paused`)
//! - `seeds` (Layer 6 -> `plans`, `driver`)

mod advance;
mod context;
mod driver;
mod error_step;
mod observation;
mod padding;
mod paused;
mod plans;
mod pressure;
mod returns;
mod seeds;

pub(super) use driver::run;
#[cfg(all(test, feature = "compiler"))]
pub(super) use driver::run_seeds;
pub(in crate::parse) use plans::PreparedPlan;
pub(in crate::parse) use seeds::{rejected, rejected_joined};
