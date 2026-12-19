//! Black-box reference: CLI v0.25.10 `generate src/grammar.json`, then
//! `parse --xml --debug=normal *.txt` in /private/tmp/ta-e2-{oracle,keywords,
//! inline-key,dialect,prec}. No generated implementation source was read.
//! Each test compiles grammar data through the public pipeline, then calls the
//! public lexer using the assembled parse state's lexical mode.

#![cfg(feature = "compiler")]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic, clippy::assert_is_empty, clippy::needless_pass_by_value)]

use tensor_json::{json, Map, Value};
use tensor_engine::{Language, lexer::next_token, table::Action};
use crate::support::lang_cache;
pub(crate) use lang_cache::compile_grammar_json;
#[path = "lexer/receiver.rs"]
mod receiver;
#[path = "lexer/compounds.rs"]
mod compounds;
#[path = "lexer/unified_masked_dfa.rs"]
mod unified_masked_dfa;
use compounds::{cached_language_pair, expect_dump_digests};

#[path = "support/lexer_cases/keywords.rs"]
mod keywords;
#[path = "support/lexer_cases/precedence_and_recovery.rs"]
mod precedence_and_recovery;
#[path = "support/lexer_cases/separators.rs"]
mod separators;
#[path = "support/lexer_cases/token_forms.rs"]
mod token_forms;

fn pattern(value: &str) -> Value {
    json!({"type":"PATTERN", "value":value})
}

fn string(value: &str) -> Value {
    json!({"type":"STRING", "value":value})
}

fn symbol(name: &str) -> Value {
    json!({"type":"SYMBOL", "name":name})
}

fn seq(members: Vec<Value>) -> Value {
    json!({"type":"SEQ", "members":members})
}
fn choice(members: Vec<Value>) -> Value {
    json!({"type":"CHOICE", "members":members})
}
fn precedence(value: i32, rule: Value) -> Value {
    json!({"type":"TOKEN", "content":{"type":"PREC", "value":value, "content":rule}})
}
fn immediate(content: Value) -> Value {
    json!({"type":"IMMEDIATE_TOKEN", "content":content})
}
fn compile(rules: Vec<(&str, Value)>, word: Option<&str>, extras: Vec<Value>) -> Language {
    let mut ordered = Map::new();
    for (name, rule) in rules {
        ordered.insert(name.to_owned(), rule);
    }
    let mut grammar = json!({"name":"lexer_probe", "extras":extras, "rules":ordered});
    if let Some(word) = word {
        grammar["word"] = json!(word);
    }
    compile_grammar_json(&grammar.to_string(), None).expect("small oracle grammar compiles")
}

fn initial(language: &Language) -> u16 {
    language.table.modes(language.table.start()).unwrap().0
}

/// Shift `count` tokens from the start state and report the state and cursor.
fn advance(language: &Language, source: &[u8], count: usize) -> (u32, u32) {
    let mut state = language.table.start();
    let mut pos = 0;
    for _ in 0..count {
        let (mode, _) = language.table.modes(state).expect("state has a mode");
        let token = next_token(&language.lexer, mode, source, pos).expect("token");
        pos = token.end;
        state = language
            .table
            .actions(state, token.symbol)
            .iter()
            .find_map(|action| match action {
                Action::Shift { state, .. } => Some(*state),
                _ => None,
            })
            .expect("prefix shifts without a reduction");
    }
    (state, pos)
}

fn after_prefix(language: &Language, source: &[u8]) -> (u16, u32) {
    let (state, pos) = advance(language, source, 1);
    (language.table.modes(state).unwrap().0, pos)
}

fn assert_token(
    language: &Language,
    mode: u16,
    source: &[u8],
    pos: u32,
    name: &str,
    span: (u32, u32),
) {
    let token = next_token(&language.lexer, mode, source, pos).expect("expected token");
    assert_eq!(language.symbol_name(token.symbol), name);
    assert_eq!((token.start, token.end), span);
    assert!(
        language.symbol(token.symbol).is_some(),
        "accept ids must be public ids"
    );
}
