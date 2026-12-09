//! Lexical classification is deliberately not a recursive "all leaves lexical"
//! test: choice("a", "b") is syntax, token(choice("a", "b")) is one token.

use crate::compile::{control::Budget, CompileError};
use crate::grammar::accounting;
use crate::grammar::{Prec, Rule, Visibility};

pub(super) fn visibility(name: &str) -> Visibility {
    if name.starts_with('_') {
        Visibility::Hidden
    } else {
        Visibility::Named
    }
}

pub(super) fn whole_token(rule: &Rule) -> bool {
    matches!(
        rule,
        Rule::String(_) | Rule::Pattern { .. } | Rule::Token { .. }
    )
}

/// Token identity: equal leaf rule, root precedence and immediacy share one token.
pub(super) type TokenKey = (Rule, i32, bool);

/// A token rule reduced to its lexical leaf and the facts stated around it.
pub(super) struct Token {
    pub(super) rule: Rule,
    pub(super) precedence: i32,
    pub(super) immediate: bool,
    /// Lowered from a STRING (wins equal-length ties against patterns).
    pub(super) from_string: bool,
}

impl Token {
    pub(super) fn key(&self, budget: &Budget) -> Result<TokenKey, CompileError> {
        identity(&self.rule, self.precedence, self.immediate, budget)
    }
}

pub(super) fn identity(
    rule: &Rule,
    precedence: i32,
    immediate: bool,
    budget: &Budget,
) -> Result<TokenKey, CompileError> {
    accounting::rule(budget, rule)?;
    Ok((rule.clone(), precedence, immediate))
}

/// The identity of the token `rule` states.
pub(super) fn key(rule: &Rule, owner: &str, budget: &Budget) -> Result<TokenKey, CompileError> {
    let token = parts(rule, owner, budget)?;
    Ok((token.rule, token.precedence, token.immediate))
}

pub(super) fn parts(rule: &Rule, owner: &str, budget: &Budget) -> Result<Token, CompileError> {
    accounting::rule(budget, rule)?;
    let mut immediate = false;
    let rule = clean(rule, owner, &mut immediate, budget)?;
    // CLI observation: only the outermost lexical root PREC applies;
    // nested combinator annotations do not compete with it.
    let precedence = match &rule {
        Rule::Prec {
            value: Prec::Int(value),
            ..
        } => *value,
        _ => 0,
    };
    let mut leaf = &rule;
    while let Rule::Prec { content, .. } = leaf {
        budget.work("prepare", 1)?;
        leaf = content;
    }
    accounting::rule(budget, leaf)?;
    Ok(Token {
        rule: leaf.clone(),
        precedence,
        immediate,
        from_string: matches!(leaf, Rule::String(_)),
    })
}

fn clean(
    rule: &Rule,
    owner: &str,
    immediate: &mut bool,
    budget: &Budget,
) -> Result<Rule, CompileError> {
    budget.work("prepare", 1)?;
    Ok(match rule {
        Rule::Blank | Rule::String(_) | Rule::Pattern { .. } => rule.clone(),
        Rule::Token {
            immediate: is_immediate,
            content,
        } => {
            *immediate |= *is_immediate;
            let mut nested_immediate = false;
            clean(content, owner, &mut nested_immediate, budget)?
        }
        Rule::Seq(members) | Rule::Choice(members) => {
            let members = members
                .iter()
                .map(|r| clean(r, owner, immediate, budget))
                .collect::<Result<Vec<_>, _>>()?;
            if matches!(rule, Rule::Seq(_)) {
                Rule::Seq(members)
            } else {
                Rule::Choice(members)
            }
        }
        Rule::Repeat(content) => Rule::Repeat(Box::new(clean(content, owner, immediate, budget)?)),
        Rule::Repeat1(content) => {
            Rule::Repeat1(Box::new(clean(content, owner, immediate, budget)?))
        }
        Rule::Prec { value, content, .. } => {
            if !matches!(value, Prec::Int(_) | Prec::None) {
                return Err(CompileError::new(
                    "prepare",
                    format!("rule {owner:?}: lexical precedence must be an integer, got {value:?}"),
                ));
            }
            Rule::Prec {
                assoc: None,
                value: value.clone(),
                content: Box::new(clean(content, owner, immediate, budget)?),
            }
        }
        Rule::Symbol(name) => {
            return Err(CompileError::new(
                "prepare",
                format!("rule {owner:?}: symbol {name:?} is not allowed inside a token"),
            ));
        }
        Rule::Field { .. }
        | Rule::Alias { .. }
        | Rule::DynamicPrec { .. }
        | Rule::Reserved { .. } => {
            return Err(CompileError::new(
                "prepare",
                format!("rule {owner:?}: non-lexical expression inside a token: {rule:?}"),
            ));
        }
    })
}
