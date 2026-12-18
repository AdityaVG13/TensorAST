//! Generated lookup index over `crates/tensor-syntax/catalog.tsv`.
//!
//! `build.rs` emits `SPECS_BY_NAME`, `spec_by_name`, and `has_cargo_feature`
//! from `catalog.tsv` so name lookup stays O(log N) and tier checks match the
//! single source of truth.

include!(concat!(env!("OUT_DIR"), "/catalog_index.rs"));
