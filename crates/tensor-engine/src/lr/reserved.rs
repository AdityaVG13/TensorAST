//! Effective word reservations, observed with true ABI15 scratch libraries
//! `ta-w2d-reserved` and `ta-w2d-reserved-scope/global-first.dylib`.
//! Direct word steps select a context; a named rule boundary does not inherit
//! its caller's annotation. A reduction inherits reservations from the word
//! lookaheads that reach its LR item. Simultaneous shifts intersect their sets.

use super::model::{Model, RawState};
use crate::compile::CompileError;
use crate::grammar::Sym;
use std::collections::BTreeSet;

/// A context is a bit travelling with the ordinary LR(1) word lookahead. Run
/// only for grammars with alternative reservation sets, on the final reachable
/// graph: superseded construction states must not introduce a word origin.
#[allow(clippy::too_many_lines)]
pub(super) fn reduction_words(
    model: &Model<'_>,
    states: &[RawState],
    reachable: &[bool],
) -> Result<Vec<Vec<Sym>>, CompileError> {
    let Some(word) = model.grammar.word.filter(|_| model.reserved.len() > 1) else {
        return Ok(Vec::new());
    };
    let Some(terminal) = model.terminal(word) else {
        return Ok(Vec::new());
    };
    let budget = &model.budget;
    super::storage::<Vec<Sym>>(budget, states.len())?;
    let mut result = vec![Vec::new(); states.len()];
    for (context, words) in model
        .reserved
        .iter()
        .enumerate()
        .filter(|(_, words)| !words.is_empty())
    {
        let suffix = word_suffixes(model, word, context)?;
        super::storage::<Vec<bool>>(budget, states.len())?;
        let mut seen = Vec::with_capacity(states.len());
        for (state, &live) in states.iter().zip(reachable) {
            let len = if live { state.items.len() } else { 0 };
            super::storage::<bool>(budget, len)?;
            seen.push(vec![false; len]);
        }
        let mut queue = Vec::new();
        let locate = |s: usize, id: u32| -> Result<usize, CompileError> {
            let row = &states[s].items;
            budget.work("lr", 1 + (usize::BITS - row.len().leading_zeros()) as usize)?;
            row.binary_search_by_key(&id, |item| item.id)
                .map_err(|_| CompileError::new("lr", "word lookahead lost its dotted item"))
        };
        let push = |s: usize,
                    i: usize,
                    seen: &mut [Vec<bool>],
                    queue: &mut Vec<(usize, usize)>|
         -> Result<bool, CompileError> {
            if seen[s][i] || !states[s].items[i].look.contains(terminal) {
                return Ok(false);
            }
            seen[s][i] = true;
            super::grow(queue, budget)?;
            queue.push((s, i));
            Ok(true)
        };
        let open = |s,
                    variable: usize,
                    seen: &mut [Vec<bool>],
                    queue: &mut Vec<(usize, usize)>|
         -> Result<(), CompileError> {
            for &start in &model.starts[variable] {
                // Starts are broadcast the same lookahead by closure, and cannot
                // be reached by a shift. An earlier broadcast covered them all.
                if !push(s, locate(s, start)?, seen, queue)? {
                    break;
                }
            }
            Ok(())
        };
        for (s, state) in states.iter().enumerate().filter(|(s, _)| reachable[*s]) {
            budget.work("lr", state.items.len())?;
            for (i, item) in state.items.iter().enumerate() {
                let meta = &model.items[item.id as usize];
                if let Some(v) = meta.next.and_then(|n| model.variable(n))
                    && suffix[item.id as usize + 1]
                {
                    open(s, v, &mut seen, &mut queue)?;
                }
                if context == 0 && meta.dot == 0 && model.prods[meta.production].reference.is_none()
                {
                    push(s, i, &mut seen, &mut queue)?;
                }
            }
        }
        super::storage::<bool>(budget, states.len())?;
        let mut contributes = vec![false; states.len()];
        while let Some((s, i)) = queue.pop() {
            budget.work("lr", 1)?;
            let state = &states[s];
            let item = &state.items[i];
            let meta = &model.items[item.id as usize];
            let Some(next) = meta.next else {
                contributes[s] = true;
                continue;
            };
            if meta.tail_nullable
                && let Some(v) = model.variable(next)
            {
                open(s, v, &mut seen, &mut queue)?;
            }
            for symbol in model.equivalents(next).into_iter().flatten() {
                budget.work(
                    "lr",
                    1 + (usize::BITS - state.transitions.len().leading_zeros()) as usize,
                )?;
                let edge = state
                    .transitions
                    .binary_search_by_key(&symbol, |e| e.0)
                    .map_err(|_| CompileError::new("lr", "word lookahead lost its transition"))?;
                let target = state.transitions[edge].1;
                push(target, locate(target, item.id + 1)?, &mut seen, &mut queue)?;
            }
        }
        for (set, yes) in result.iter_mut().zip(contributes) {
            if yes {
                super::reserve(set, words.len(), budget)?;
                set.extend_from_slice(words);
            }
        }
    }
    for set in &mut result {
        super::sort_work(budget, set.len())?;
        set.sort_unstable();
        set.dedup();
    }
    Ok(result)
}

/// FIRST of a nonterminal carries the context of its own leading word step.
/// A bare terminal in a production suffix contributes the default set instead:
/// a RESERVED annotation at that step affects its shift, not a prior reduction.
fn word_suffixes(model: &Model<'_>, word: Sym, context: usize) -> Result<Vec<bool>, CompileError> {
    let budget = &model.budget;
    super::storage::<bool>(budget, model.starts.len())?;
    let mut first = vec![false; model.starts.len()];
    loop {
        let mut changed = false;
        for (p, prod) in model.prods.iter().enumerate() {
            budget.work("lr", 1)?;
            let Some(lhs) = model.variable(prod.lhs) else {
                continue;
            };
            if first[lhs] {
                continue;
            }
            for (dot, &n) in prod.symbols.iter().enumerate() {
                budget.work("lr", 1)?;
                if model.equivalents(n).contains(&Some(word))
                    && model.reserved_context(p, dot).unwrap_or(0) == context
                    || model.variable(n).is_some_and(|v| first[v])
                {
                    first[lhs] = true;
                    changed = true;
                    break;
                }
                if !model.is_nullable(n) {
                    break;
                }
            }
        }
        if !changed {
            break;
        }
    }
    super::storage::<bool>(budget, model.items.len())?;
    let mut suffix = vec![false; model.items.len()];
    for prod in &model.prods {
        budget.work("lr", prod.symbols.len() + 1)?;
        for (dot, &n) in prod.symbols.iter().enumerate().rev() {
            let i = prod.first as usize + dot;
            suffix[i] = context == 0 && model.equivalents(n).contains(&Some(word))
                || model.variable(n).is_some_and(|v| first[v])
                || model.is_nullable(n) && suffix[i + 1];
        }
    }
    Ok(suffix)
}

pub(super) fn keywords(
    model: &Model<'_>,
    state: &RawState,
    reductions: Option<&[Sym]>,
) -> Result<Vec<Sym>, CompileError> {
    let budget = &model.budget;
    budget.work("lr", 1)?;
    let Some(word) = model.grammar.word else {
        return Ok(Vec::new());
    };
    let Some(terminal) = model.terminal(word) else {
        return Ok(Vec::new());
    };
    let mut contexts = BTreeSet::new();
    let mut reduces = false;
    for item in &state.items {
        budget.work("lr", 1)?;
        let meta = &model.items[item.id as usize];
        if meta
            .next
            .is_some_and(|s| model.equivalents(s).contains(&Some(word)))
        {
            super::storage::<u16>(budget, 1)?;
            contexts.insert(
                model
                    .reserved_context(meta.production, meta.dot)
                    .unwrap_or(0),
            );
        } else if meta.next.is_none() && item.look.contains(terminal) {
            super::storage::<u16>(budget, 1)?;
            reduces = true;
        }
    }
    // Sets are sorted once per grammar (`Model::reserved`): the first context
    // is copied and each further one intersected in a single merge pass.
    let mut result: Option<Vec<Sym>> = None;
    let fallback_set = reductions.or_else(|| model.reserved.first().map(Vec::as_slice));
    for set in contexts
        .into_iter()
        .filter_map(|c| model.reserved.get(c).map(Vec::as_slice))
        .chain(fallback_set.filter(|_| reduces))
    {
        budget.work("lr", 1)?;
        match &mut result {
            None => {
                super::storage::<Sym>(budget, set.len())?;
                result = Some(set.to_vec());
            }
            Some(result) => {
                budget.work("lr", result.len() + set.len())?;
                let mut other = set.iter().peekable();
                result.retain(|symbol| {
                    while other.next_if(|candidate| *candidate < symbol).is_some() {}
                    other.peek() == Some(&symbol)
                });
            }
        }
    }
    let count = result.as_ref().map_or(0, Vec::len);
    budget.cells("lr", count)?;
    Ok(result.unwrap_or_default())
}
