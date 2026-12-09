//! Preflight owned copies without recursively cloning an untrusted rule tree.

use super::{InputGrammar, Prec, PrecOrderEntry, Production, Rule, Step};
use crate::compile::control::Budget;

use crate::compile::CompileResult as Result;

pub(super) fn storage<T>(budget: &Budget, stage: &'static str, count: usize) -> Result<()> {
    budget.work(stage, count)?;
    budget.alloc(stage, count, std::mem::size_of::<T>())
}

pub(super) fn text(budget: &Budget, value: &str) -> Result<()> {
    budget.work("prepare", value.len())?;
    budget.alloc("prepare", value.len(), 1)
}

pub(super) fn prec(budget: &Budget, value: &Prec) -> Result<()> {
    if let Prec::Name(value) = value {
        text(budget, value)?;
    }
    Ok(())
}

pub(super) fn rule(budget: &Budget, rule: &Rule) -> Result<()> {
    storage::<(&Rule, usize)>(budget, "prepare", 1)?;
    let mut pending = vec![(rule, 1_usize)];
    while let Some((rule, depth)) = pending.pop() {
        budget.depth("prepare", depth)?;
        budget.alloc("prepare", 1, std::mem::size_of::<Rule>())?;
        match rule {
            Rule::String(value)
            | Rule::Symbol(value)
            | Rule::Field { name: value, .. }
            | Rule::Alias { value, .. }
            | Rule::Prec {
                value: Prec::Name(value),
                ..
            }
            | Rule::Reserved { context: value, .. } => text(budget, value)?,
            Rule::Pattern { value, flags } => {
                text(budget, value)?;
                text(budget, flags)?;
            }
            Rule::Prec {
                value: Prec::None | Prec::Int(_),
                ..
            }
            | Rule::Blank
            | Rule::Seq(_)
            | Rule::Choice(_)
            | Rule::Repeat(_)
            | Rule::Repeat1(_)
            | Rule::DynamicPrec { .. }
            | Rule::Token { .. } => {}
        }
        let children = rule.children();
        storage::<(&Rule, usize)>(budget, "prepare", children.len())?;
        pending.extend(children.iter().map(|child| (child, depth + 1)));
    }
    Ok(())
}

pub(super) fn input(budget: &Budget, input: &InputGrammar) -> Result<()> {
    storage::<InputGrammar>(budget, "prepare", 1)?;
    storage::<(Box<str>, Rule)>(budget, "prepare", input.rules.len())?;
    storage::<Rule>(budget, "prepare", input.extras.len())?;
    storage::<Rule>(budget, "prepare", input.externals.len())?;
    storage::<Vec<Box<str>>>(budget, "prepare", input.conflicts.len())?;
    storage::<(Box<str>, Vec<Rule>)>(budget, "prepare", input.reserved.len())?;
    text(budget, &input.name)?;
    for (name, body) in &input.rules {
        text(budget, name)?;
        rule(budget, body)?;
    }
    for body in input.extras.iter().chain(&input.externals) {
        rule(budget, body)?;
    }
    for names in input
        .conflicts
        .iter()
        .chain(std::iter::once(&input.inline))
        .chain(std::iter::once(&input.supertypes))
    {
        storage::<Box<str>>(budget, "prepare", names.len())?;
        for name in names {
            text(budget, name)?;
        }
    }
    storage::<Vec<PrecOrderEntry>>(budget, "prepare", input.precedences.len())?;
    for order in &input.precedences {
        storage::<PrecOrderEntry>(budget, "prepare", order.len())?;
        for entry in order {
            let (PrecOrderEntry::Name(name) | PrecOrderEntry::Symbol(name)) = entry;
            text(budget, name)?;
        }
    }
    if let Some(name) = &input.word {
        text(budget, name)?;
    }
    for (name, rules) in &input.reserved {
        storage::<Rule>(budget, "prepare", rules.len())?;
        text(budget, name)?;
        for body in rules {
            rule(budget, body)?;
        }
    }
    Ok(())
}

pub(super) fn step(budget: &Budget, step: &Step) -> Result<()> {
    storage::<Step>(budget, "prepare", 1)?;
    prec(budget, &step.prec)?;
    prec(budget, &step.shift_prec)?;
    if let Some(alias) = &step.alias {
        text(budget, &alias.value)?;
    }
    if let Some(field) = &step.field {
        text(budget, field)?;
    }
    Ok(())
}

pub(super) fn productions(budget: &Budget, productions: &[Production]) -> Result<()> {
    storage::<Production>(budget, "prepare", productions.len())?;
    for production in productions {
        for row in &production.steps {
            step(budget, row)?;
        }
    }
    Ok(())
}
