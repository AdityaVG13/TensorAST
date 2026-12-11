//! Whole-compiler resource refusal and retry through the public compile call.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

use crate::support::lang_cache;
use tensor_engine::Language;

#[path = "support/compile_cases/resource_bounds.rs"]
mod resource_bounds;
#[path = "support/compile_cases/public_graph.rs"]
mod public_graph;
#[path = "support/compile_cases/reductions.rs"]
mod reductions;
#[path = "support/compile_cases/caller_states.rs"]
mod caller_states;
#[path = "support/compile_cases/repo_wire_twin.rs"]
mod repo_wire_twin;

fn compile_pair(grammar: &str) -> [Language; 2] {
    let (compiled, loaded) = lang_cache::compile_pair(grammar, None);
    [compiled, loaded]
}
