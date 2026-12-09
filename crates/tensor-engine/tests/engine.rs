//! Unified compiler and runtime integration test binary for `tensor-engine`.
#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty)]

mod support;

#[path = "compile.rs"]
mod compile;
#[path = "grammar.rs"]
mod grammar;
#[path = "langfile_live.rs"]
mod langfile_live;
#[path = "lexer.rs"]
mod lexer;
#[path = "lr.rs"]
mod lr;
#[path = "parity.rs"]
mod parity;
#[path = "parse.rs"]
mod parse;
#[path = "query.rs"]
mod query;
#[path = "resolve.rs"]
mod resolve;
#[path = "scan.rs"]
mod scan;
#[path = "scan_eof.rs"]
mod scan_eof;
#[path = "scan_heredoc.rs"]
mod scan_heredoc;
#[path = "soak.rs"]
mod soak;
#[path = "tree.rs"]
mod tree;
#[path = "unseen.rs"]
mod unseen;
#[path = "vocab.rs"]
mod vocab;
