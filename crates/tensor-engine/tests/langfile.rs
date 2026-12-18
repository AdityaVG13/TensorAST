//! Language-file conformance, not compiler-output snapshots. The independent
//! literal fixtures run with --no-default-features; compiled-language tests
//! live in `engine::langfile_live` and full corpus roundtrips in `engine::soak`.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]
use tensor_engine::{LangFileError, Language, dump::dump2, parse::parse};

#[cfg(not(feature = "compiler"))]
#[path = "query.rs"]
mod query;

#[path = "support/wire.rs"]
mod wire;

#[path = "langfile/fixture.rs"]
mod fixture;
#[path = "langfile/aggregate_budget.rs"]
mod aggregate_budget;

const VERSION: u32 = tensor_engine::langfile::VERSION;

#[path = "langfile/activation.rs"]
mod activation;
#[path = "langfile/packed_tables.rs"]
mod packed_tables;
#[path = "langfile/budgets.rs"]
mod budgets;
#[path = "langfile/deferred.rs"]
mod deferred;
#[path = "crucible.rs"]
mod crucible;
#[path = "kernel.rs"]
mod kernel;

fn replace_section(original: &[u8], index: usize, replacement: Vec<u8>) -> Vec<u8> {
    let mut sections: Vec<_> = (0..7)
        .map(|i| {
            let end = if i == 6 {
                original.len()
            } else {
                wire::section(original, i + 1)
            };
            original[wire::section(original, i)..end].to_vec()
        })
        .collect();
    sections[index] = replacement;
    fixture::assemble(&original[..72], sections)
}
