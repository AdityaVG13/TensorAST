//! Public subtype tables project one grammar edge through hidden productions.
use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PreparedGrammar, Sym, SymKind, Visibility};
use crate::language::SymbolId;
use crate::vocab::Vocab;
use std::collections::{BTreeMap, BTreeSet};

type Tables = (Vec<SymbolId>, Vec<Vec<SymbolId>>);

pub(super) fn build(
    grammar: &PreparedGrammar,
    vocab: &Vocab,
    budget: &Budget,
) -> Result<Tables, CompileError> {
    let id = |sym: Sym| {
        vocab
            .id(sym)
            .ok_or_else(|| CompileError::new("assemble", "missing subtype symbol"))
    };
    let mut supers = Vec::new();
    for &sym in &grammar.supertypes {
        budget.alloc("assemble", 1, size_of::<(SymbolId, Sym)>())?;
        supers.push((id(sym)?, sym));
    }
    if supers.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    budget.work("assemble", supers.len().saturating_mul(16))?;
    supers.sort_unstable_by_key(|&(id, _)| (&vocab.symbols[usize::from(id)].name, id));

    // Explicit aliases that differ from the symbol's default have one public
    // alias ID. For a default-only alias all its spellings remain distinct.
    let mut explicit = BTreeSet::new();
    for var in &grammar.variables {
        for production in &var.productions {
            budget.work("assemble", 1 + production.steps.len())?;
            for step in &production.steps {
                if let Some(alias) = &step.alias {
                    let symbol = &vocab.symbols[usize::from(id(step.symbol)?)];
                    if symbol.name != alias.value || symbol.named != alias.named {
                        budget.alloc("assemble", 1, 48)?;
                        explicit.insert((&*alias.value, alias.named));
                    }
                }
            }
        }
    }
    let mut aliases = BTreeMap::<_, Vec<SymbolId>>::new();
    budget.alloc("assemble", vocab.symbols.len(), 128)?;
    let mut order = Vec::with_capacity(vocab.symbols.len());
    for (index, symbol) in vocab.symbols.iter().enumerate() {
        let id = u16::try_from(index)
            .map_err(|_| CompileError::new("assemble", "subtype id overflow"))?;
        order.push((0, &*symbol.name, id));
        let key = (&*symbol.name, symbol.named);
        if symbol.visible && !explicit.contains(&key) {
            aliases.entry(key).or_default().push(id);
        }
    }
    for ((name, named), &id) in &vocab.alias_ids {
        if explicit.contains(&(&**name, *named)) {
            aliases.insert((name, *named), vec![vocab.lookup_symbols[usize::from(id)]]);
        }
    }
    // The observation order is by original declaration, not by the visible
    // alias: standalone aliases, anonymous spellings, then grammar names.
    for (&sym, &id) in &vocab.ids {
        budget.work("assemble", 1)?;
        let i = usize::from(sym.index);
        let (name, visibility) = match sym.kind {
            SymKind::Terminal => (&grammar.tokens[i].name, grammar.tokens[i].visibility),
            SymKind::External if grammar.externals[i].internal.is_none() => {
                (&grammar.externals[i].name, grammar.externals[i].visibility)
            }
            SymKind::NonTerminal => (&grammar.variables[i].name, grammar.variables[i].visibility),
            _ => continue,
        };
        order[usize::from(id)] = (
            if visibility == Visibility::Anonymous {
                1
            } else {
                2
            },
            name,
            id,
        );
    }

    let mut rows = Vec::with_capacity(supers.len());
    for &(_, root) in &supers {
        let mut members = BTreeSet::new();
        let direct = grammar.subtype_members.iter().find(|(sym, _)| *sym == root);
        if let Some((_, direct)) = direct {
            budget.work("assemble", direct.len())?;
            for member in direct {
                match member {
                    crate::grammar::SubtypeMember::Alias(alias) => {
                        let ids = aliases.get(&(&*alias.value, alias.named)).ok_or_else(|| {
                            CompileError::new("assemble", "missing subtype alias")
                        })?;
                        budget.work("assemble", ids.len())?;
                        budget.alloc("assemble", ids.len(), 32)?;
                        members.extend(ids.iter().copied());
                    }
                    crate::grammar::SubtypeMember::Symbol(sym) => {
                        budget.alloc("assemble", 1, 32)?;
                        members.insert(id(*sym)?);
                    }
                }
            }
        }
        budget.work("assemble", members.len().saturating_mul(16))?;
        let mut row: Vec<_> = members.into_iter().collect();
        row.sort_unstable_by_key(|&id| order[usize::from(id)]);
        rows.push(row);
    }
    Ok((supers.into_iter().map(|(id, _)| id).collect(), rows))
}
