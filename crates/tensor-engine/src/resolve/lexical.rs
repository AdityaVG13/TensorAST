//! Token nullability: whether a terminal may match the empty string. A token
//! that consumes input cannot loop a decision without progress.

use crate::compile::{CompileError, control::Budget};
use crate::grammar::{PreparedGrammar, Rule, Sym, SymKind};
use regex_syntax::hir::{Hir, HirKind};

const STAGE: &str = "resolve";

/// Per lexical token, whether it may match the empty string.
pub(super) struct Nullable(Vec<bool>);

impl Nullable {
    pub(super) fn new(grammar: &PreparedGrammar, budget: &Budget) -> Result<Self, CompileError> {
        budget.work(STAGE, 1)?;
        if u16::try_from(grammar.tokens.len().saturating_sub(1)).is_err() {
            return Err(CompileError::new(STAGE, "too many lexical tokens"));
        }
        budget.alloc(STAGE, grammar.tokens.len(), 1)?;
        let mut nullable = Vec::with_capacity(grammar.tokens.len());
        for token in &grammar.tokens {
            nullable.push(rule(&token.rule, budget, 0)?);
        }
        Ok(Self(nullable))
    }

    /// A terminal that always consumes input; externals never qualify.
    pub(super) fn nonempty(&self, symbol: Sym) -> bool {
        symbol.kind == SymKind::Terminal && self.0.get(usize::from(symbol.index)) == Some(&false)
    }
}

fn pattern(value: &str, flags: &str, budget: &Budget) -> Result<Option<Hir>, CompileError> {
    // Only normalize the documented identity escape here; any dialect feature
    // not understood by regex-syntax simply loses this sufficient proof.
    budget.work(STAGE, value.len().saturating_add(flags.len()))?;
    budget.alloc(STAGE, value.len(), 64)?;
    let parsed = regex_syntax::ParserBuilder::new()
        .case_insensitive(flags.contains('i'))
        .build()
        .parse(&value.replace("\\/", "/"))
        .ok();
    budget.check(STAGE)?;
    Ok(parsed)
}

fn hir(hir_: &Hir, budget: &Budget, depth: usize) -> Result<bool, CompileError> {
    budget.depth(STAGE, depth)?;
    Ok(match hir_.kind() {
        HirKind::Empty | HirKind::Look(_) => true,
        HirKind::Literal(literal) => literal.0.is_empty(),
        HirKind::Class(_) => false,
        HirKind::Capture(capture) => hir(&capture.sub, budget, depth + 1)?,
        HirKind::Repetition(repeat) => hir(&repeat.sub, budget, depth + 1)? || repeat.min == 0,
        HirKind::Concat(parts) => {
            for part in parts {
                budget.work(STAGE, 256)?;
                if !hir(part, budget, depth + 1)? {
                    return Ok(false);
                }
            }
            true
        }
        HirKind::Alternation(parts) => {
            let mut out = false;
            for part in parts {
                budget.work(STAGE, 256)?;
                out |= hir(part, budget, depth + 1)?;
            }
            out
        }
    })
}

fn rule(rule_: &Rule, budget: &Budget, depth: usize) -> Result<bool, CompileError> {
    budget.depth(STAGE, depth)?;
    Ok(match rule_ {
        Rule::Blank | Rule::Symbol(_) => true,
        Rule::String(text) => text.is_empty(),
        Rule::Pattern { value, flags } => match pattern(value, flags, budget)? {
            Some(parsed) => hir(&parsed, budget, depth + 1)?,
            None => true,
        },
        Rule::Seq(parts) => {
            for part in parts {
                budget.work(STAGE, 256)?;
                if !rule(part, budget, depth + 1)? {
                    return Ok(false);
                }
            }
            true
        }
        Rule::Choice(parts) => {
            let mut out = false;
            for part in parts {
                budget.work(STAGE, 256)?;
                out |= rule(part, budget, depth + 1)?;
            }
            out
        }
        Rule::Repeat(content) => {
            rule(content, budget, depth + 1)?;
            true
        }
        Rule::Repeat1(content)
        | Rule::Field { content, .. }
        | Rule::Alias { content, .. }
        | Rule::Prec { content, .. }
        | Rule::DynamicPrec { content, .. }
        | Rule::Token { content, .. }
        | Rule::Reserved { content, .. } => rule(content, budget, depth + 1)?,
    })
}

/// Sufficient proof for observing disjoint singleton-byte modes with one probe.
/// A word is safe only when its complete language is one unshadowed atom;
/// no scanner or tree-bearing extra may reinterpret a token's absence.
pub(super) fn atomic_modes(
    grammar: &PreparedGrammar,
    budget: &Budget,
) -> Result<bool, CompileError> {
    if !grammar.externals.is_empty() || !grammar.extra_symbols.is_empty() {
        return Ok(false);
    }
    let mut atoms = [false; 128];
    for token in &grammar.tokens {
        budget.work(STAGE, 1)?;
        let byte = match &token.rule {
            Rule::String(text) if text.len() == 1 => text.as_bytes()[0],
            Rule::Pattern { value, flags } => {
                let Some(parsed) = pattern(value, flags, budget)? else {
                    return Ok(false);
                };
                let HirKind::Literal(literal) = parsed.kind() else {
                    return Ok(false);
                };
                let [byte] = &literal.0[..] else {
                    return Ok(false);
                };
                *byte
            }
            _ => return Ok(false),
        };
        if byte >= 128 || atoms[usize::from(byte)] {
            return Ok(false);
        }
        atoms[usize::from(byte)] = true;
    }
    for separator in &grammar.separators {
        if !disjoint(separator, &atoms, budget, 0)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn disjoint(
    rule_: &Rule,
    atoms: &[bool; 128],
    budget: &Budget,
    depth: usize,
) -> Result<bool, CompileError> {
    budget.depth(STAGE, depth)?;
    Ok(match rule_ {
        Rule::String(text) => {
            budget.work(STAGE, text.len())?;
            text.bytes().all(|b| b >= 128 || !atoms[usize::from(b)])
        }
        Rule::Pattern { value, flags } => match pattern(value, flags, budget)? {
            Some(parsed) => disjoint_hir(&parsed, atoms, budget, depth + 1)?,
            None => false,
        },
        Rule::Seq(parts) | Rule::Choice(parts) => {
            let mut yes = true;
            for part in parts {
                yes &= disjoint(part, atoms, budget, depth + 1)?;
            }
            yes
        }
        Rule::Repeat(content) | Rule::Repeat1(content) | Rule::Prec { content, .. } => {
            disjoint(content, atoms, budget, depth + 1)?
        }
        _ => false,
    })
}

fn disjoint_hir(
    hir_: &Hir,
    atoms: &[bool; 128],
    budget: &Budget,
    depth: usize,
) -> Result<bool, CompileError> {
    budget.depth(STAGE, depth)?;
    budget.work(STAGE, 128)?;
    Ok(match hir_.kind() {
        HirKind::Empty | HirKind::Look(_) => true,
        HirKind::Literal(literal) => literal
            .0
            .iter()
            .all(|b| *b >= 128 || !atoms[usize::from(*b)]),
        HirKind::Class(class) => {
            let ranges = match class {
                regex_syntax::hir::Class::Unicode(c) => c.ranges().len(),
                regex_syntax::hir::Class::Bytes(c) => c.ranges().len(),
            };
            budget.work(STAGE, ranges.saturating_mul(128))?;
            !(0u8..128)
                .filter(|b| atoms[usize::from(*b)])
                .any(|b| match class {
                    regex_syntax::hir::Class::Unicode(c) => c
                        .ranges()
                        .iter()
                        .any(|r| r.start() <= char::from(b) && char::from(b) <= r.end()),
                    regex_syntax::hir::Class::Bytes(c) => {
                        c.ranges().iter().any(|r| r.start() <= b && b <= r.end())
                    }
                })
        }
        HirKind::Capture(capture) => disjoint_hir(&capture.sub, atoms, budget, depth + 1)?,
        HirKind::Repetition(repeat) => disjoint_hir(&repeat.sub, atoms, budget, depth + 1)?,
        HirKind::Concat(parts) | HirKind::Alternation(parts) => {
            let mut yes = true;
            for part in parts {
                yes &= disjoint_hir(part, atoms, budget, depth + 1)?;
            }
            yes
        }
    })
}
