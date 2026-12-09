//! Public default aliases are inferred before inline expansion duplicates uses.
use crate::compile::control::Budget;
use crate::compile::CompileError;
use crate::grammar::{AliasUse, PreparedGrammar, SubtypeMember, Sym, SymKind};

fn index(value: usize) -> Result<u16, CompileError> {
    u16::try_from(value).map_err(|_| CompileError::new("prepare", "alias metadata symbol space"))
}

#[allow(clippy::too_many_lines)]
pub(super) fn collect(
    source: &PreparedGrammar,
    target: &mut PreparedGrammar,
    budget: &Budget,
) -> Result<Vec<AliasUse>, CompileError> {
    budget.alloc(
        "prepare",
        source.tokens.len() + source.variables.len() + source.externals.len(),
        size_of::<Option<u16>>(),
    )?;
    let mut tokens = Vec::new();
    for token in &source.tokens {
        budget.work("prepare", target.tokens.len() + 1)?;
        tokens.push(
            target
                .tokens
                .iter()
                .position(|other| other == token)
                .map(index)
                .transpose()?,
        );
    }
    let mut variables = Vec::new();
    for variable in &source.variables {
        budget.work("prepare", target.variables.len() + 1)?;
        variables.push(
            target
                .variables
                .iter()
                .position(|other| other.name == variable.name)
                .map(index)
                .transpose()?,
        );
    }
    let mut externals = Vec::new();
    for external in &source.externals {
        budget.work("prepare", target.externals.len() + 1)?;
        externals.push(
            target
                .externals
                .iter()
                .position(|other| other.name == external.name)
                .map(index)
                .transpose()?,
        );
    }
    for token in &target.tokens {
        budget.work("prepare", source.tokens.len() + 1)?;
        if !source.tokens.iter().any(|other| other == token) {
            return Err(CompileError::new(
                "prepare",
                format!(
                    "inline token {:?} lost its declaration metadata",
                    token.name
                ),
            ));
        }
    }
    let mut generated = Vec::new();
    for (slot, variable) in target.variables.iter().enumerate() {
        budget.work("prepare", source.variables.len() + 1)?;
        if !source
            .variables
            .iter()
            .any(|other| other.name == variable.name)
        {
            if variable.visibility != crate::grammar::Visibility::Auxiliary {
                return Err(CompileError::new(
                    "prepare",
                    format!(
                        "inline variable {:?} lost its declaration metadata",
                        variable.name
                    ),
                ));
            }
            budget.alloc("prepare", 1, size_of::<u16>())?;
            generated.push(index(slot)?);
        }
    }
    let remap = |s: Sym| {
        let slots = match s.kind {
            SymKind::Terminal => &tokens,
            SymKind::NonTerminal => &variables,
            SymKind::External => &externals,
            SymKind::End => return None,
        };
        Some(Sym {
            index: slots.get(usize::from(s.index)).copied().flatten()?,
            ..s
        })
    };
    target.subtype_members = direct_members(source, remap, budget)?;
    let mut uses = Vec::new();
    for variable in &source.variables {
        for production in &variable.productions {
            for step in &production.steps {
                budget.work("prepare", 1)?;
                if step.symbol.kind == SymKind::End {
                    return Err(CompileError::new(
                        "prepare",
                        "END inside a declared production",
                    ));
                }
                let Some(symbol) = remap(step.symbol) else {
                    continue;
                };
                budget.alloc(
                    "prepare",
                    1,
                    size_of::<AliasUse>()
                        + step.alias.as_ref().map_or(0, |alias| alias.value.len()),
                )?;

                uses.push(AliasUse {
                    symbol,
                    alias: step.alias.clone(),
                });
            }
        }
    }
    // An auxiliary introduced by expansion has no pre-inline declaration.
    for variable in &target.variables {
        for production in &variable.productions {
            for step in &production.steps {
                budget.work("prepare", generated.len() + 1)?;
                if step.symbol.kind == SymKind::NonTerminal
                    && generated.contains(&step.symbol.index)
                {
                    budget.alloc(
                        "prepare",
                        1,
                        size_of::<AliasUse>()
                            + step.alias.as_ref().map_or(0, |alias| alias.value.len()),
                    )?;
                    uses.push(AliasUse {
                        symbol: step.symbol,
                        alias: step.alias.clone(),
                    });
                }
            }
        }
    }
    Ok(uses)
}

/// Inlining erases symbol IDs, not declaration boundaries. A nested supertype
/// contributes its own ID when retained and no member when it was inlined.
pub(super) fn direct_members(
    source: &PreparedGrammar,
    remap: impl Fn(Sym) -> Option<Sym>,
    budget: &Budget,
) -> Result<Vec<(Sym, Vec<SubtypeMember>)>, CompileError> {
    use std::collections::BTreeSet;
    budget.alloc("prepare", source.supertypes.len(), 64)?;
    let supers: BTreeSet<_> = source.supertypes.iter().copied().collect();
    let mut result = Vec::new();
    for &root in &supers {
        let Some(retained) = remap(root) else {
            continue;
        };
        let mut members = Vec::new();
        let mut visited = BTreeSet::new();
        let mut pending = vec![root];
        while let Some(sym) = pending.pop() {
            budget.work("prepare", 1)?;
            if sym.kind != SymKind::NonTerminal || !visited.insert(sym) {
                continue;
            }
            budget.alloc("prepare", 1, 48)?;
            for prod in &source.variables[usize::from(sym.index)].productions {
                budget.work("prepare", 1 + prod.steps.len())?;
                for step in &prod.steps {
                    let s = step.symbol;
                    if let Some(a) = &step.alias {
                        budget.alloc("prepare", 1, size_of::<SubtypeMember>() + a.value.len())?;
                        members.push(SubtypeMember::Alias(a.clone()));
                    } else if supers.contains(&s) {
                        if let Some(id) = remap(s) {
                            budget.alloc("prepare", 1, size_of::<SubtypeMember>())?;
                            members.push(SubtypeMember::Symbol(id));
                        }
                    } else {
                        let i = usize::from(s.index);
                        let visible = match s.kind {
                            SymKind::Terminal => source.tokens[i].visibility.visible(),
                            SymKind::External => source.externals[i].visibility.visible(),
                            SymKind::NonTerminal => source.variables[i].visibility.visible(),
                            SymKind::End => false,
                        };
                        match (visible, remap(s)) {
                            (true, Some(id)) => {
                                budget.alloc("prepare", 1, size_of::<SubtypeMember>())?;
                                members.push(SubtypeMember::Symbol(id));
                            }
                            _ if s.kind == SymKind::NonTerminal => {
                                budget.alloc("prepare", 1, size_of::<Sym>())?;
                                pending.push(s);
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        result.push((retained, members));
    }
    Ok(result)
}
