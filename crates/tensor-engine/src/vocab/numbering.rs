//! Public numbering rules observed through the reference Language API.
//!
//! CLI 0.25.10 scratch grammars `/private/tmp/ta-e5-{simple,alias,vocab,super}`:
//! end, lexical tokens, external-only tokens, original syntax variables, repeat
//! helpers, then non-simple aliases sorted by (name, named). Hidden/helper and
//! supertype symbols are not named or visible. A uniformly applied alias replaces
//! its underlying symbol's metadata, not its id. Unused rules and lexical
//! coalescing are removed by preparation, before this numbering pass.

use super::Vocab;
use crate::compile::control::Budget;
use crate::compile::CompileError;
use crate::grammar::{Alias, PreparedGrammar, Sym, SymKind, Visibility};
use crate::language::{SymbolId, SymbolInfo, SymbolRole, ERROR, MAX_IDS};
use std::collections::{BTreeMap, BTreeSet, HashMap};

struct CollectedUses {
    uses: HashMap<Sym, Uses>,
    aliases: BTreeSet<(Box<str>, bool)>,
    fields: BTreeSet<Box<str>>,
}

/// Assign deterministic caller-observable symbol and field ids, canonical
/// public ids and grammar visibility, under the surrounding compiler call's
/// permission.
///
/// # Errors
/// An invalid prepared symbol, an id space exceeding the public u16 format, or
/// exhausted compilation permission.
pub fn number(prepared: &PreparedGrammar, budget: &Budget) -> Result<Vocab, CompileError> {
    budget.work("vocab", 1)?;
    budget.alloc("vocab", 2, size_of::<SymbolInfo>() + 64)?;
    budget.cells("vocab", 1)?;
    let mut vocab = Vocab::default();
    vocab.symbols.push(SymbolInfo {
        name: "end".into(),
        named: false,
        visible: false,
        supertype: false,
        role: SymbolRole::End,
    });
    vocab.grammar_visible.push(false);
    vocab.ids.insert(Sym::END, 0);
    let collected = collect_uses(prepared, budget)?;
    number_tokens_and_externals(&mut vocab, prepared, &collected.uses, budget)?;
    let kept = number_variables(&mut vocab, prepared, &collected.uses, budget)?;
    number_internal_externals(&mut vocab, prepared, budget)?;
    number_aliases_and_fields(&mut vocab, collected.aliases, collected.fields, budget)?;
    (vocab.public_symbols, vocab.lookup_symbols) = public_ids(prepared, &vocab, &kept, budget)?;
    Ok(vocab)
}

fn collect_uses(prepared: &PreparedGrammar, budget: &Budget) -> Result<CollectedUses, CompileError> {
    let mut uses: HashMap<Sym, Uses> = HashMap::new();
    let mut aliases = BTreeSet::new();
    let mut fields = BTreeSet::new();
    // A root and an extra have an unaliased use outside any production.
    if !prepared.variables.is_empty() {
        record(&mut uses, Sym::non_terminal(0), None, budget)?;
    }
    for &sym in &prepared.extra_symbols {
        record(&mut uses, canonical(prepared, sym, budget)?, None, budget)?;
    }
    if let Some(declarations) = &prepared.declared_alias_uses {
        for usage in declarations {
            record(
                &mut uses,
                canonical(prepared, usage.symbol, budget)?,
                usage.alias.as_ref(),
                budget,
            )?;
        }
    }
    for variable in &prepared.variables {
        budget.work("vocab", 1)?;
        for production in &variable.productions {
            budget.work("vocab", 1)?;
            for step in &production.steps {
                if prepared.declared_alias_uses.is_none() {
                    record(
                        &mut uses,
                        canonical(prepared, step.symbol, budget)?,
                        step.alias.as_ref(),
                        budget,
                    )?;
                }
                if let Some(alias) = &step.alias {
                    budget.alloc("vocab", 2, alias.value.len() + 64)?;
                    aliases.insert((alias.value.clone(), alias.named));
                }
                if let Some(field) = &step.field {
                    budget.alloc("vocab", 2, field.len() + 64)?;
                    fields.insert(field.clone());
                }
            }
        }
    }
    Ok(CollectedUses {
        uses,
        aliases,
        fields,
    })
}

fn number_tokens_and_externals(
    vocab: &mut Vocab,
    prepared: &PreparedGrammar,
    uses: &HashMap<Sym, Uses>,
    budget: &Budget,
) -> Result<(), CompileError> {
    // The `word` token takes the first lexical id (oracle: id 1 in every
    // pinned grammar declaring `word`); other tokens keep extraction order.
    let word = prepared
        .word
        .filter(|w| w.kind == SymKind::Terminal)
        .map(|w| usize::from(w.index));
    let order = word
        .into_iter()
        .chain((0..prepared.tokens.len()).filter(|&i| Some(i) != word));
    for i in order {
        let token = &prepared.tokens[i];
        add(
            vocab,
            prepared,
            uses,
            Sym::terminal(index(i)?),
            &token.name,
            token.visibility,
            SymbolRole::Terminal,
            budget,
        )?;
    }
    for (i, external) in prepared.externals.iter().enumerate() {
        if external.internal.is_none() {
            add(
                vocab,
                prepared,
                uses,
                Sym::external(index(i)?),
                &external.name,
                external.visibility,
                SymbolRole::External,
                budget,
            )?;
        }
    }
    Ok(())
}

fn number_variables(
    vocab: &mut Vocab,
    prepared: &PreparedGrammar,
    uses: &HashMap<Sym, Uses>,
    budget: &Budget,
) -> Result<Vec<usize>, CompileError> {
    // Factoring/repeat helpers never interleave the original rule declarations.
    let mut kept = Vec::new();
    for auxiliary in [false, true] {
        budget.alloc(
            "vocab",
            prepared.variables.len(),
            size_of::<(usize, &crate::grammar::Variable)>(),
        )?;
        let mut variables: Vec<_> = prepared
            .variables
            .iter()
            .enumerate()
            .filter(|(_, variable)| (variable.visibility == Visibility::Auxiliary) == auxiliary)
            .collect();
        if auxiliary {
            let levels = (usize::BITS - variables.len().leading_zeros()) as usize;
            budget.work("vocab", variables.len().saturating_mul(levels.max(1)))?;
            variables.sort_by_key(|(slot, variable)| {
                variable
                    .helper_origin
                    .map_or((usize::MAX, *slot), |origin| {
                        (origin.rule, origin.occurrence)
                    })
            });
        }
        for (i, variable) in variables {
            let id = add(
                vocab,
                prepared,
                uses,
                Sym::non_terminal(index(i)?),
                &variable.name,
                variable.visibility,
                if auxiliary {
                    SymbolRole::Auxiliary
                } else {
                    SymbolRole::NonTerminal
                },
                budget,
            )?;
            // An originally named rule retains its identity when its spelling
            // is unchanged. A default alias replacing that spelling still uses
            // the canonical alias map.
            let id = usize::from(id);
            if variable.visibility == Visibility::Named
                && vocab.grammar_visible[id]
                && vocab.symbols[id].name == variable.name
            {
                kept.push(id);
            }
        }
    }
    Ok(kept)
}

fn number_internal_externals(
    vocab: &mut Vocab,
    prepared: &PreparedGrammar,
    budget: &Budget,
) -> Result<(), CompileError> {
    // An external can scan a symbol that also has an internal lexical rule.
    // Its declaration still occupies a scanner slot, but not a second public id.
    for (i, external) in prepared.externals.iter().enumerate() {
        if let Some(internal) = external.internal {
            let internal = canonical(prepared, internal, budget)?;
            let id = vocab.id(internal).ok_or_else(|| {
                CompileError::new(
                    "vocab",
                    format!(
                        "external {} refers to absent internal {internal:?}",
                        external.name
                    ),
                )
            })?;
            budget.alloc("vocab", 2, size_of::<(Sym, SymbolId)>() + 32)?;
            vocab.ids.insert(Sym::external(index(i)?), id);
        }
    }
    Ok(())
}

fn number_aliases_and_fields(
    vocab: &mut Vocab,
    aliases: BTreeSet<(Box<str>, bool)>,
    fields: BTreeSet<Box<str>>,
    budget: &Budget,
) -> Result<(), CompileError> {
    for (name, named) in aliases {
        budget.work("vocab", vocab.symbols.len() + name.len())?;
        budget.alloc("vocab", 2, name.len() + 64)?;
        let existing = vocab
            .symbols
            .iter()
            .position(|s| s.visible && s.name == name && s.named == named);
        let id = if let Some(i) = existing {
            index(i)?
        } else {
            push(
                vocab,
                SymbolInfo {
                    name: name.clone(),
                    named,
                    visible: true,
                    supertype: false,
                    role: SymbolRole::Alias,
                },
                true,
                budget,
            )?
        };
        vocab.alias_ids.insert((name, named), id);
    }
    vocab.fields.push("".into());
    for field in fields {
        budget.work("vocab", 1)?;
        budget.cells("vocab", 1)?;
        budget.alloc("vocab", 2, size_of::<Box<str>>())?;
        let _ = index(vocab.fields.len())?;
        vocab.fields.push(field);
    }
    Ok(())
}

fn original_ids<'a>(
    prepared: &PreparedGrammar,
    vocab: &'a Vocab,
    budget: &Budget,
) -> Result<BTreeMap<(&'a str, bool), SymbolId>, CompileError> {
    let mut originals = BTreeMap::new();
    for (&symbol, &id) in &vocab.ids {
        budget.work("vocab", 1)?;
        let (name, visibility) = match symbol.kind {
            SymKind::Terminal => {
                let token = &prepared.tokens[usize::from(symbol.index)];
                (&*token.name, token.visibility)
            }
            SymKind::NonTerminal => {
                let variable = &prepared.variables[usize::from(symbol.index)];
                (&*variable.name, variable.visibility)
            }
            SymKind::External => {
                let external = &prepared.externals[usize::from(symbol.index)];
                (&*external.name, external.visibility)
            }
            SymKind::End => continue,
        };
        let info = &vocab.symbols[usize::from(id)];
        budget.work("vocab", name.len().saturating_add(info.name.len()))?;
        let name = name.split('\0').next().unwrap_or("");
        if matches!(visibility, Visibility::Named | Visibility::Anonymous)
            && info.visible
            && info.named == (visibility == Visibility::Named)
            && &*info.name == name
        {
            budget.alloc("vocab", 1, 64)?;
            originals
                .entry((&*info.name, info.named))
                .and_modify(|known: &mut u16| *known = (*known).min(id))
                .or_insert(id);
        }
    }
    Ok(originals)
}
fn public_ids(
    prepared: &PreparedGrammar,
    vocab: &Vocab,
    kept: &[usize],
    budget: &Budget,
) -> Result<(Vec<SymbolId>, Vec<SymbolId>), CompileError> {
    budget.work("vocab", vocab.symbols.len() + prepared.externals.len())?;
    budget.alloc("vocab", vocab.symbols.len(), 3 * size_of::<SymbolId>() + 64)?;
    let originals = original_ids(prepared, vocab, budget)?;
    let external_ids = (0..prepared.externals.len())
        .map(|i| {
            vocab
                .id(Sym::external(index(i)?))
                .ok_or_else(|| CompileError::new("vocab", "missing external identity"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let ordinary_ids = (0..vocab.symbols.len())
        .map(index)
        .collect::<Result<Vec<_>, _>>()?;
    let mut canonical = BTreeMap::new();
    let order = external_ids
        .iter()
        .copied()
        .filter(|&id| vocab.symbols[usize::from(id)].named)
        .chain(originals.values().copied())
        .chain(external_ids.iter().copied())
        .chain(ordinary_ids);
    for id in order {
        let info = &vocab.symbols[usize::from(id)];
        if info.visible {
            canonical.entry((&*info.name, info.named)).or_insert(id);
        }
    }
    let mut public = Vec::with_capacity(vocab.symbols.len());
    let mut lookup = Vec::with_capacity(vocab.symbols.len());
    for (i, info) in vocab.symbols.iter().enumerate() {
        let id = index(i)?;
        let key = (&*info.name, info.named);
        let target = if info.visible {
            canonical.get(&key).copied().unwrap_or(id)
        } else {
            id
        };
        public.push(target);
        lookup.push(if info.visible {
            originals.get(&key).copied().unwrap_or(target)
        } else {
            id
        });
    }
    for &id in kept {
        public[id] = index(id)?;
    }
    Ok((public, lookup))
}

fn index(index: usize) -> Result<u16, CompileError> {
    u16::try_from(index)
        .map_err(|_| CompileError::new("vocab", format!("public id space exceeds {MAX_IDS} ids")))
}

fn push(
    vocab: &mut Vocab,
    mut info: SymbolInfo,
    grammar_visible: bool,
    budget: &Budget,
) -> Result<SymbolId, CompileError> {
    budget.work("vocab", info.name.len() + 1)?;
    budget.cells("vocab", 1)?;
    budget.alloc("vocab", 2, size_of::<SymbolInfo>())?;
    // Public names are C strings: NUL ends them (oracle: go's "\0" token is "").
    if let Some(end) = info.name.find('\0') {
        info.name = info.name[..end].into();
    }
    let id = index(vocab.symbols.len())?;
    if id == ERROR {
        return Err(CompileError::new(
            "vocab",
            "symbol id 65535 is reserved for ERROR",
        ));
    }
    vocab.symbols.push(info);
    vocab.grammar_visible.push(grammar_visible);
    Ok(id)
}

/// How a symbol is used across all flattened productions.
#[derive(Default)]
struct Uses {
    unaliased: bool,
    /// Distinct aliases in first-occurrence order, with occurrence counts.
    aliases: Vec<(Alias, usize)>,
}

impl Uses {
    /// A symbol never used unaliased takes its most frequent alias; ties go to
    /// the first occurrence. CLI probes `/private/tmp/ta-int-e1p{1..5}`: counts
    /// (3 vs 1) beat both order and spelling; equal counts keep first use.
    fn default_alias(&self) -> Option<&Alias> {
        if self.unaliased {
            return None;
        }
        let mut best: Option<&(Alias, usize)> = None;
        for entry in &self.aliases {
            if best.is_none_or(|b| entry.1 > b.1) {
                best = Some(entry);
            }
        }
        best.map(|entry| &entry.0)
    }
}

fn record(
    uses: &mut HashMap<Sym, Uses>,
    sym: Sym,
    alias: Option<&Alias>,
    budget: &Budget,
) -> Result<(), CompileError> {
    budget.work("vocab", 1)?;
    budget.alloc("vocab", 2, size_of::<(Sym, Uses)>() + 32)?;
    let entry = uses.entry(sym).or_default();
    match alias {
        None => entry.unaliased = true,
        Some(alias) => {
            budget.work("vocab", entry.aliases.len() + alias.value.len())?;
            if let Some(seen) = entry.aliases.iter_mut().find(|seen| &seen.0 == alias) {
                seen.1 += 1;
            } else {
                budget.alloc("vocab", 2, alias.value.len() + size_of::<(Alias, usize)>())?;
                entry.aliases.push((alias.clone(), 1));
            }
        }
    }
    Ok(())
}

fn canonical(
    prepared: &PreparedGrammar,
    mut sym: Sym,
    budget: &Budget,
) -> Result<Sym, CompileError> {
    for _ in 0..=prepared.externals.len() {
        budget.work("vocab", 1)?;
        if sym.kind != SymKind::External {
            return Ok(sym);
        }
        let external = prepared
            .externals
            .get(usize::from(sym.index))
            .ok_or_else(|| CompileError::new("vocab", format!("absent external {sym:?}")))?;
        match external.internal {
            Some(internal) => sym = internal,
            None => return Ok(sym),
        }
    }
    Err(CompileError::new(
        "vocab",
        "cyclic external/internal identity",
    ))
}

#[allow(clippy::too_many_arguments)]
fn add(
    vocab: &mut Vocab,
    prepared: &PreparedGrammar,
    uses: &HashMap<Sym, Uses>,
    sym: Sym,
    name: &str,
    visibility: Visibility,
    role: SymbolRole,
    budget: &Budget,
) -> Result<SymbolId, CompileError> {
    budget.work(
        "vocab",
        prepared.supertypes.len()
            + uses.get(&sym).map_or(0, |entry| entry.aliases.len())
            + name.len()
            + 1,
    )?;
    budget.alloc("vocab", 2, name.len() + 64)?;
    let alias = uses.get(&sym).and_then(Uses::default_alias);
    let listed = prepared.supertypes.contains(&sym);
    // A default alias replaces all metadata, including supertype status.
    // CLI probe: alias($.expression, $.expr_alias), expression a supertype.
    let supertype = alias.is_none() && listed;
    // Grammar visibility ignores aliases; a declared supertype rule is not
    // visible in the grammar either.
    let grammar_visible = visibility.visible() && !(listed && sym.kind == SymKind::NonTerminal);
    let (name, named, visible) = if let Some(alias) = alias {
        (alias.value.clone(), alias.named, true)
    } else {
        (
            name.into(),
            visibility == Visibility::Named,
            visibility.visible(),
        )
    };
    let id = push(
        vocab,
        SymbolInfo {
            name,
            named: named && !supertype,
            visible: visible && !supertype,
            supertype,
            role,
        },
        grammar_visible,
        budget,
    )?;
    vocab.ids.insert(sym, id);
    Ok(id)
}
