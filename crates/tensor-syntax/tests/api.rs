//! The public facade API, language-agnostic: selection, bundles, artifact
//! refusal, queries, edits and reparse, included ranges, spans, encodings and
//! caller-supplied language files.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::assert_is_empty
)]
// Spans are compared as lists (one-element lists are intended), reversed byte
// windows and node hashing are reference behaviour under test, and type
// assertions spell out reference signatures in full.
#![allow(
    clippy::single_range_in_vec_init,
    clippy::reversed_empty_ranges,
    clippy::mutable_key_type,
    clippy::type_complexity
)]

use tensor_syntax::{Language, Parser, Point};

#[path = "../src/facade/gzip.rs"]
mod gzip;
#[path = "support/lanes.rs"]
mod lanes;
#[path = "support/parser.rs"]
mod parser;
#[path = "support/shipped_files.rs"]
mod shipped_files;

#[path = "api/custom_decoding.rs"]
mod custom_decoding;
#[path = "api/encodings.rs"]
mod encodings;
#[path = "api/family_matrix.rs"]
mod family_matrix;
#[path = "api/language_contracts.rs"]
mod language_contracts;
#[path = "api/node_edit.rs"]
mod node_edit;
#[path = "api/parser_controls.rs"]
mod parser_controls;
#[path = "api/preorder.rs"]
mod preorder;
#[path = "api/query_domains.rs"]
mod query_domains;
#[path = "api/reference_surface.rs"]
mod reference_surface;
#[path = "api/safe_api.rs"]
mod safe_api;
#[path = "api/scanner_atoms.rs"]
mod scanner_atoms;
#[path = "api/supplied_language.rs"]
mod supplied_language;
#[path = "api/tags_dropin.rs"]
mod tags_dropin;
#[path = "api/tree_queries.rs"]
mod tree_queries;

pub(crate) fn parser_for(language: &Language) -> Parser {
    parser::try_parser_for(language).expect("set language")
}

pub(crate) fn point_at(source: &str, at: usize) -> Point {
    let before = &source.as_bytes()[..at];
    let row = before.split(|&byte| byte == b'\n').count() - 1;
    let column = at
        - before
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |i| i + 1);
    Point::new(row, column)
}
