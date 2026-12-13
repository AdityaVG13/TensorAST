use super::paired_closing_literals;
use crate::compile::control::Budget;
use crate::grammar::{load, prepare, Sym};
use crate::lexgen::TokenFacts;
use crate::vocab;

#[test]
fn a_closer_needs_both_an_empty_and_a_populated_pair() -> Result<(), Box<dyn std::error::Error>> {
    let json = r#"{
        "name":"pairs",
        "rules":{"root":{"type":"CHOICE","members":[
            {"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"STRING","value":")"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"("},{"type":"STRING","value":"x"},{"type":"STRING","value":")"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"["},{"type":"STRING","value":"]"}]},
            {"type":"SEQ","members":[{"type":"STRING","value":"{"},{"type":"STRING","value":"x"},{"type":"STRING","value":"}"}]}
        ]}}
    }"#;
    let budget = Budget::default();
    let grammar = prepare::prepare(&load::from_json(json, &budget)?, &budget)?;
    let vocab = vocab::number(&grammar, &budget)?;
    let facts = TokenFacts::new(
        &grammar,
        &budget,
        "lexgen",
        |index| {
            vocab
                .id(Sym::terminal(
                    u16::try_from(index).map_err(|_| crate::lexgen::error("terminal overflow"))?,
                ))
                .ok_or_else(|| crate::lexgen::error("missing terminal"))
        },
        vocab.id(Sym::END).ok_or("missing end")?,
    )?;
    let literals: Vec<_> = grammar
        .tokens
        .iter()
        .map(|token| token.from_string)
        .collect();
    let closers = paired_closing_literals(&grammar, &literals, &facts, &budget)?;
    let names: Vec<&str> = grammar
        .tokens
        .iter()
        .zip(closers)
        .filter_map(|(token, closes)| closes.then_some(token.name.as_ref()))
        .collect();
    assert_eq!(names, [")"]);
    Ok(())
}
