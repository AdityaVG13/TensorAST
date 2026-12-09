//! Reachability precedes lexical promotion: an unused duplicate rule must not
//! stop the used rule from becoming a named terminal.

use super::{Result, accounting};
use crate::compile::control::Budget;
use crate::grammar::{InputGrammar, Rule};
use std::collections::HashMap;

pub(super) fn rules(
    input: &InputGrammar,
    names: &HashMap<Box<str>, usize>,
    budget: &Budget,
) -> Result<Vec<bool>> {
    accounting::storage::<bool>(budget, "prepare", input.rules.len())?;
    let mut reachable = vec![false; input.rules.len()];
    accounting::storage::<&str>(budget, "prepare", 1)?;
    let mut pending = vec![input.rules[0].0.as_ref()];
    accounting::storage::<&str>(budget, "prepare", input.word.iter().len())?;
    pending.extend(input.word.iter().map(AsRef::as_ref));
    for rule in input.extras.iter().chain(&input.externals) {
        references(rule, &mut pending, budget)?;
    }
    for (_, rules) in &input.reserved {
        for rule in rules {
            references(rule, &mut pending, budget)?;
        }
    }
    // Conflicts constrain reachable states; they do not root unused rules.
    while let Some(name) = pending.pop() {
        budget.work("prepare", name.len().max(1))?;
        if let Some(i) = names.get(name).copied()
            && !reachable[i]
        {
            reachable[i] = true;
            references(&input.rules[i].1, &mut pending, budget)?;
        }
    }
    Ok(reachable)
}

fn references<'a>(rule: &'a Rule, pending: &mut Vec<&'a str>, budget: &Budget) -> Result<()> {
    budget.work("prepare", 1)?;
    if let Rule::Symbol(name) = rule {
        accounting::storage::<&str>(budget, "prepare", 1)?;
        pending.push(name);
    }
    for child in rule.children() {
        references(child, pending, budget)?;
    }
    Ok(())
}
