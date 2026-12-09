//! Grammar-level metadata (extras, conflicts, supertypes, word, precedences,
//! reserved sets) once every rule is lowered, then pruning of unused symbols.

use super::lexical;
use super::{Builder, Expr, ExprId, Result, error, index};
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PrecOrderEntry, PreparedGrammar, Rule, Sym, SymKind, accounting};
use std::collections::HashMap;

impl Builder<'_> {
    fn named(&self, name: &str, property: &str) -> Result<Sym> {
        self.symbols
            .get(name)
            .copied()
            .map(|s| self.external_for.get(&s).copied().unwrap_or(s))
            .ok_or_else(|| error(format!("{property}: undefined symbol {name:?}")))
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn metadata(&mut self) -> Result<()> {
        for extra in &self.input.extras {
            self.budget.work("prepare", 1)?;
            if let Rule::Symbol(name) = extra {
                let symbol = self.named(name, "extras")?;
                self.budget.work("prepare", self.out.extra_symbols.len())?;
                if !self.out.extra_symbols.contains(&symbol) {
                    accounting::storage::<Sym>(self.budget, "prepare", 1)?;
                    self.out.extra_symbols.push(symbol);
                }
            } else if let Some(&symbol) =
                self.anonymous
                    .get(&lexical::key(extra, "extras", self.budget)?)
            {
                // An extra spelled exactly like a grammar (or external) token
                // is that token, shifted as an extra where the state has no
                // ordinary action, never separator padding (haskell `/\n/`).
                // Oracle --log, elixir `Enum.map(list, fn .. end\n  |> Enum.sum()\n  end`:
                // after `)` the newline lexes as `_terminator_token1`,
                // `shift_extra`, then `end` fails and `recover_with_missing
                // symbol:)` puts MISSING `)` at 4:0, after the newline (we
                // skipped it as padding and placed it at 3:17). The token key
                // keeps the immediate flag, so ocaml's `token.immediate(/\s/)`
                // stays distinct from its `/\s/` separator.
                self.budget.work("prepare", self.out.extra_symbols.len())?;
                if !self.out.extra_symbols.contains(&symbol) {
                    accounting::storage::<Sym>(self.budget, "prepare", 1)?;
                    self.out.extra_symbols.push(symbol);
                }
            } else {
                accounting::storage::<Rule>(self.budget, "prepare", 1)?;
                self.out
                    .separators
                    .push(lexical::parts(extra, "extras", self.budget)?.rule);
            }
        }
        for group in &self.input.conflicts {
            accounting::storage::<Vec<Sym>>(self.budget, "prepare", 1)?;
            let mut symbols = Vec::new();
            for name in group {
                self.budget.work("prepare", name.len().max(1))?;
                if let Some(symbol) = self.symbols.get(name).copied() {
                    accounting::storage::<Sym>(self.budget, "prepare", 1)?;
                    symbols.push(self.external_for.get(&symbol).copied().unwrap_or(symbol));
                } else if self.inline.contains(name) {
                    let i =
                        self.rules.get(name).copied().ok_or_else(|| {
                            error(format!("conflicts: undefined symbol {name:?}"))
                        })?;
                    let expression = self.inline_expr(i)?;
                    self.atoms(expression, &mut symbols)?;
                } else {
                    return Err(error(format!("conflicts: undefined symbol {name:?}")));
                }
            }
            self.budget.work(
                "prepare",
                symbols
                    .len()
                    .checked_mul(symbols.len().max(1).ilog2() as usize + 1)
                    .ok_or_else(|| {
                        CompileError::resource("prepare", "conflict sorting arithmetic")
                    })?,
            )?;
            symbols.sort_unstable();
            symbols.dedup();
            self.out.conflicts.push(symbols);
        }
        for name in &self.input.supertypes {
            self.budget.work("prepare", 1)?;
            // An inlined supertype has no symbol (absent from oracle tables:
            // go `_type`, python `_simple_statement`).
            if self.expands_inline(name) {
                continue;
            }
            accounting::storage::<Sym>(self.budget, "prepare", 1)?;
            self.out.supertypes.push(self.named(name, "supertypes")?);
        }

        if let Some(name) = &self.input.word {
            let symbol = self.named(name, "word")?;
            if symbol.kind == SymKind::NonTerminal {
                return Err(error(format!("word: {name:?} must be a terminal")));
            }
            self.out.word = Some(symbol);
        }
        for order in &self.input.precedences {
            for entry in order {
                self.budget.work("prepare", 1)?;
                if let PrecOrderEntry::Symbol(name) = entry
                    && !self.rules.contains_key(name)
                    && !self.symbols.contains_key(name)
                {
                    return Err(error(format!("precedences: undefined symbol {name:?}")));
                }
            }
        }
        let mut token_identities = HashMap::new();
        for (i, token) in self.out.tokens.iter().enumerate() {
            self.budget.alloc("prepare", 1, 128)?;
            token_identities
                .entry(lexical::identity(
                    &token.rule,
                    token.precedence,
                    token.immediate,
                    self.budget,
                )?)
                .or_insert(Sym::terminal(index(i, "tokens")?));
        }
        for (name, rules) in &self.input.reserved {
            self.budget.work("prepare", 1)?;
            let mut symbols = Vec::new();
            for rule in rules {
                self.budget.work("prepare", 1)?;
                let symbol = if let Rule::Symbol(name) = rule {
                    self.named(name, "reserved")?
                } else {
                    token_identities
                        .get(&lexical::key(rule, name, self.budget)?)
                        .copied()
                        .ok_or_else(|| {
                            error(format!("reserved set {name:?}: unused token {rule:?}"))
                        })?
                };
                if symbol.kind == SymKind::NonTerminal {
                    return Err(error(format!(
                        "reserved set {name:?}: expected a terminal, got {rule:?}"
                    )));
                }
                self.budget.work("prepare", symbols.len())?;
                if !symbols.contains(&symbol) {
                    accounting::storage::<Sym>(self.budget, "prepare", 1)?;
                    symbols.push(symbol);
                }
            }
            let encoded = self
                .reserved
                .get(name)
                .copied()
                .ok_or_else(|| error(format!("undefined reserved set {name:?}")))?;
            self.out.reserved_sets[usize::from(encoded - 1)].1 = symbols;
        }
        Ok(())
    }

    fn atoms(&self, id: ExprId, symbols: &mut Vec<Sym>) -> Result<()> {
        self.budget.depth("prepare", self.arena_depth[id])?;
        match &self.arena[id] {
            Expr::Atom(symbol) => {
                accounting::storage::<Sym>(self.budget, "prepare", 1)?;
                symbols.push(*symbol);
            }
            Expr::Seq(members) | Expr::Choice(members) => {
                for id in members {
                    self.atoms(*id, symbols)?;
                }
            }
            Expr::Repeat(id, _) | Expr::Annotate(_, id) => self.atoms(*id, symbols)?,
            Expr::Empty => {}
        }
        Ok(())
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn prune(grammar: &mut PreparedGrammar, budget: &Budget) -> Result<()> {
    accounting::storage::<bool>(budget, "prepare", grammar.variables.len())?;
    accounting::storage::<bool>(budget, "prepare", grammar.tokens.len())?;
    accounting::storage::<Sym>(budget, "prepare", 1)?;
    accounting::storage::<Sym>(budget, "prepare", grammar.extra_symbols.len())?;
    accounting::storage::<Sym>(budget, "prepare", grammar.externals.len())?;
    accounting::storage::<Sym>(budget, "prepare", usize::from(grammar.word.is_some()))?;
    let mut variables = vec![false; grammar.variables.len()];
    let mut tokens = vec![false; grammar.tokens.len()];
    let mut queue = vec![Sym::non_terminal(0)];
    queue.extend(grammar.extra_symbols.iter().copied());
    queue.extend(grammar.externals.iter().filter_map(|e| e.internal));
    queue.extend(grammar.word);

    for (_, set) in &grammar.reserved_sets {
        accounting::storage::<Sym>(budget, "prepare", set.len())?;
        queue.extend(set.iter().copied());
    }
    while let Some(symbol) = queue.pop() {
        budget.work("prepare", 1)?;
        match symbol.kind {
            SymKind::Terminal => tokens[usize::from(symbol.index)] = true,
            SymKind::NonTerminal => {
                let i = usize::from(symbol.index);
                if variables[i] {
                    continue;
                }
                variables[i] = true;
                for production in &grammar.variables[i].productions {
                    accounting::storage::<Sym>(budget, "prepare", production.steps.len())?;
                    queue.extend(production.steps.iter().map(|s| s.symbol));
                }
            }
            SymKind::External | SymKind::End => {}
        }
    }
    let variable_map = remapping(&variables, budget)?;
    let token_map = remapping(&tokens, budget)?;
    let remap = |mut symbol: Sym| -> Option<Sym> {
        symbol.index = match symbol.kind {
            SymKind::Terminal => token_map[usize::from(symbol.index)]?,
            SymKind::NonTerminal => variable_map[usize::from(symbol.index)]?,
            SymKind::External | SymKind::End => symbol.index,
        };
        Some(symbol)
    };
    let mut i = 0;
    budget.work("prepare", grammar.variables.len())?;
    grammar.variables.retain(|_| {
        let keep = variables[i];
        i += 1;
        keep
    });
    i = 0;
    budget.work("prepare", grammar.tokens.len())?;
    grammar.tokens.retain(|_| {
        let keep = tokens[i];
        i += 1;
        keep
    });
    for variable in &mut grammar.variables {
        for production in &mut variable.productions {
            budget.work("prepare", production.steps.len())?;
            for step in &mut production.steps {
                if let Some(symbol) = remap(step.symbol) {
                    step.symbol = symbol;
                }
            }
        }
    }
    for external in &mut grammar.externals {
        budget.work("prepare", 1)?;
        external.internal = external.internal.and_then(remap);
    }
    accounting::storage::<Sym>(budget, "prepare", grammar.extra_symbols.len())?;
    grammar.extra_symbols = grammar
        .extra_symbols
        .iter()
        .copied()
        .filter_map(remap)
        .collect();
    accounting::storage::<Sym>(budget, "prepare", grammar.supertypes.len())?;
    grammar.supertypes = grammar
        .supertypes
        .iter()
        .copied()
        .filter_map(remap)
        .collect();
    grammar.word = grammar.word.and_then(remap);
    accounting::storage::<Vec<Sym>>(budget, "prepare", grammar.conflicts.len())?;
    let mut conflicts = Vec::new();
    for group in &grammar.conflicts {
        accounting::storage::<Sym>(budget, "prepare", group.len())?;
        let mapped: Option<Vec<_>> = group.iter().copied().map(remap).collect();
        if let Some(mapped) = mapped {
            conflicts.push(mapped);
        }
    }
    grammar.conflicts = conflicts;
    for (_, set) in &mut grammar.reserved_sets {
        accounting::storage::<Sym>(budget, "prepare", set.len())?;
        *set = set.iter().copied().filter_map(remap).collect();
    }
    budget.check("prepare")
}

fn remapping(keep: &[bool], budget: &Budget) -> Result<Vec<Option<u16>>> {
    accounting::storage::<Option<u16>>(budget, "prepare", keep.len())?;
    let mut next = 0_u16;
    Ok(keep
        .iter()
        .map(|keep| {
            if *keep {
                let id = next;
                next = next.saturating_add(1);
                Some(id)
            } else {
                None
            }
        })
        .collect())
}


