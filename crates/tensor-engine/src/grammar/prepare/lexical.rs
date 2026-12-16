//! Lexical classification is deliberately not a recursive "all leaves lexical"
//! test: choice("a", "b") is syntax, token(choice("a", "b")) is one token.

use crate::compile::{CompileError, control::Budget};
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

fn declaration(rule: &Rule) -> &Rule {
    match rule {
        Rule::Token {
            immediate: false,
            content,
        } if !matches!(**content, Rule::Prec { .. }) => content,
        _ => rule,
    }
}

pub(super) fn key(rule: &Rule, budget: &Budget) -> Result<Rule, CompileError> {
    let rule = declaration(rule);
    accounting::rule(budget, rule)?;
    Ok(rule.clone())
}

/// Metadata between token wrappers does not expose the inner token as a literal.
pub(super) fn wraps_token(rule: &Rule, budget: &Budget) -> Result<bool, CompileError> {
    let Rule::Token { content, .. } = rule else {
        return Ok(false);
    };
    let mut child = content.as_ref();
    while let Rule::Field { content, .. }
    | Rule::Alias { content, .. }
    | Rule::Prec { content, .. }
    | Rule::DynamicPrec { content, .. } = child
    {
        budget.work("prepare", 1)?;
        child = content;
    }
    Ok(matches!(child, Rule::Token { .. }))
}

/// A token rule reduced to its lexical leaf and the facts stated around it.
pub(super) struct Token {
    pub(super) rule: Rule,
    pub(super) precedence: i32,
    pub(super) immediate: bool,
    /// Lowered from a STRING (wins equal-length ties against patterns).
    pub(super) from_string: bool,
}

pub(super) fn parts(rule: &Rule, owner: &str, budget: &Budget) -> Result<Token, CompileError> {
    accounting::rule(budget, rule)?;
    let declared = declaration(rule);
    let immediate = matches!(
        declared,
        Rule::Token {
            immediate: true,
            ..
        }
    );
    let rule = clean(declared, owner, budget)?;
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

fn clean(rule: &Rule, owner: &str, budget: &Budget) -> Result<Rule, CompileError> {
    budget.work("prepare", 1)?;
    Ok(match rule {
        Rule::Blank | Rule::String(_) | Rule::Pattern { .. } => rule.clone(),
        Rule::Seq(members) | Rule::Choice(members) => {
            let members = members
                .iter()
                .map(|r| clean(r, owner, budget))
                .collect::<Result<Vec<_>, _>>()?;
            if matches!(rule, Rule::Seq(_)) {
                Rule::Seq(members)
            } else {
                Rule::Choice(members)
            }
        }
        Rule::Repeat(content) => Rule::Repeat(Box::new(clean(content, owner, budget)?)),
        Rule::Repeat1(content) => Rule::Repeat1(Box::new(clean(content, owner, budget)?)),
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
                content: Box::new(clean(content, owner, budget)?),
            }
        }
        Rule::Symbol(name) => {
            return Err(CompileError::new(
                "prepare",
                format!("rule {owner:?}: symbol {name:?} is not allowed inside a token"),
            ));
        }
        Rule::Token { content, .. }
        | Rule::Field { content, .. }
        | Rule::Alias { content, .. }
        | Rule::DynamicPrec { content, .. } => clean(content, owner, budget)?,
        Rule::Reserved { .. } => {
            return Err(CompileError::new(
                "prepare",
                format!("rule {owner:?}: non-lexical expression inside a token: {rule:?}"),
            ));
        }
    })
}
