//! Oracle commands: ta-oracle-{new,old} LANG --dump2 < INPUT.
//! Real-language inputs and dumps were observed on the pinned grammars, not
//! generated from this engine. Independent scanner contracts are labelled.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

#[path = "support/scan_cases/regions.rs"]
mod regions;
#[path = "support/scan_cases/layout.rs"]
mod layout;
#[path = "support/scan_cases/boundaries.rs"]
mod boundaries;
#[path = "support/scan_cases/transactions.rs"]
mod transactions;
