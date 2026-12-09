//! Query and scanner regular expressions reuse the token compiler's UTF-8 NFA and DFA.
//! Only boundary assertions require predicate-specific handling: unlike tokens,
//! queries search substrings and can require a capture boundary or line edge.
use super::dfa::{Config, Dfa};
use super::nfa::Nfa;
use crate::compile::{CompileError, CompileLimits, control::Budget};
use crate::lexer::regex::{Assertion, Regex, RegexBranch};
use crate::lexer::{Accept, LexTables};
use regex_syntax::hir::{Hir, HirKind, Look, Repetition};

fn syntax(error: impl std::fmt::Display) -> CompileError {
    CompileError::new("scan", error.to_string())
}

pub(crate) fn compile(source: &str) -> Result<Regex, CompileError> {
    // The public query parser keeps its existing regex-syntax nesting envelope.
    let limits = CompileLimits {
        max_depth: 512,
        ..CompileLimits::default()
    };
    compile_with_budget(source, &Budget::new(limits), false)
}

pub(crate) fn compile_with_budget(
    source: &str,
    budget: &Budget,
    decoded_atoms: bool,
) -> Result<Regex, CompileError> {
    budget.work("scan", source.len().saturating_add(1))?;
    budget.alloc("scan", source.len(), 64)?;
    // Query predicates use the Rust regex dialect, not grammar.json's JavaScript
    // escape normalization. Both dialects lower to the exact same HIR/NFA/DFA.
    let hir = regex_syntax::Parser::new().parse(source).map_err(syntax)?;
    let hir = if decoded_atoms {
        super::pattern::with_invalid_atoms(source, "", hir, budget, "scan")?
    } else {
        hir
    };
    budget.check("scan")?;
    preflight(&hir, budget, 0)?;
    let hir = uncapture(&hir);
    budget.work("scan", 8)?;
    budget.alloc("scan", 8, 64)?;
    let prefix = regex_syntax::Parser::new()
        .parse("(?s:.)*")
        .map_err(syntax)?;
    let mut alternatives = Vec::new();
    split(&hir, &mut alternatives);
    let mut nfa = Nfa::new(budget, "scan");
    let mut fragments = Vec::new();
    for alternative in alternatives {
        preflight(&prefix, budget, 0)?;
        budget.work("scan", 1)?;
        budget.alloc("scan", 1, size_of::<(usize, Assertion, Assertion)>())?;
        let (hir, begin, end) = boundaries(alternative);
        let hir = if begin == Assertion::Any {
            Hir::concat(vec![prefix.clone(), hir])
        } else {
            hir
        };
        let fragment = nfa.hir(&hir)?;
        nfa.nodes[fragment.end].accept = Some(Accept {
            symbol: 1,
            precedence: 0,
            order: 0,
            from_string: false,
        });
        fragments.push((fragment.start, begin, end));
    }
    let mut dfa = Dfa::new(nfa)?;
    let mut roots = Vec::new();
    for &(node, _, _) in &fragments {
        budget.alloc("scan", 1, size_of::<Config>() + size_of::<u32>())?;
        roots.push(dfa.start(vec![Config {
            node,
            token: 1,
            preference: 0,
            keyword: false,
            separator: None,
            nonempty: false,
            restart: false,
        }])?);
    }
    dfa.finish()?;
    dfa.compact(&mut roots)?;
    budget.alloc("scan", fragments.len(), size_of::<RegexBranch>())?;
    budget.work(
        "scan",
        dfa.rows.len().saturating_mul(dfa.width).saturating_mul(2),
    )?;
    budget.alloc(
        "scan",
        dfa.rows.len().saturating_mul(dfa.width),
        size_of::<u32>() + size_of::<bool>(),
    )?;
    let branches = fragments
        .into_iter()
        .zip(roots)
        .map(|((_, begin, end), start)| RegexBranch { start, begin, end })
        .collect();
    Ok(Regex {
        tables: LexTables {
            byte_classes: dfa.classes,
            class_count: dfa.width,
            transitions: dfa.rows.into_iter().flatten().collect(),
            skips: dfa.skips.into_iter().flatten().collect(),
            accepts: dfa.accepts,
            ..LexTables::default()
        },
        branches,
    })
}

// Reserve the owned HIR rewrites (uncapture, branch extraction and boundary
// stripping) before any recursive copy. regex-syntax itself is a bulk boundary.
fn preflight(hir: &Hir, budget: &Budget, depth: usize) -> Result<(), CompileError> {
    budget.depth("scan", depth)?;
    budget.alloc("scan", 4, size_of::<Hir>() + size_of::<&Hir>())?;
    match hir.kind() {
        HirKind::Capture(capture) => preflight(&capture.sub, budget, depth + 1)?,
        HirKind::Repetition(repeat) => preflight(&repeat.sub, budget, depth + 1)?,
        HirKind::Concat(parts) | HirKind::Alternation(parts) => {
            for part in parts {
                preflight(part, budget, depth + 1)?;
            }
        }
        HirKind::Literal(literal) => {
            budget.work("scan", literal.0.len())?;
            budget.alloc("scan", literal.0.len(), 4)?;
        }
        HirKind::Class(class) => {
            let count = match class {
                regex_syntax::hir::Class::Bytes(class) => class.ranges().len(),
                regex_syntax::hir::Class::Unicode(class) => class.ranges().len(),
            };
            budget.work("scan", count)?;
            budget.alloc(
                "scan",
                count,
                4 * size_of::<regex_syntax::hir::ClassUnicodeRange>(),
            )?;
        }
        _ => {}
    }
    Ok(())
}

fn uncapture(hir: &Hir) -> Hir {
    match hir.kind() {
        HirKind::Capture(capture) => uncapture(&capture.sub),
        HirKind::Concat(parts) => Hir::concat(parts.iter().map(uncapture).collect()),
        HirKind::Alternation(parts) => Hir::alternation(parts.iter().map(uncapture).collect()),
        HirKind::Repetition(repetition) => Hir::repetition(Repetition {
            min: repetition.min,
            max: repetition.max,
            greedy: repetition.greedy,
            sub: Box::new(uncapture(&repetition.sub)),
        }),
        _ => hir.clone(),
    }
}
fn split<'a>(hir: &'a Hir, alternatives: &mut Vec<&'a Hir>) {
    if let HirKind::Alternation(parts) = hir.kind() {
        for part in parts {
            split(part, alternatives);
        }
    } else {
        alternatives.push(hir);
    }
}
fn boundaries(hir: &Hir) -> (Hir, Assertion, Assertion) {
    let mut parts = match hir.kind() {
        HirKind::Concat(parts) => parts.clone(),
        _ => vec![hir.clone()],
    };
    let mut begin = Assertion::Any;
    let mut end = Assertion::Any;
    if let Some(HirKind::Look(look)) = parts.first().map(Hir::kind) {
        begin = match look {
            Look::Start => Assertion::Text,
            Look::StartLF => Assertion::Line,
            Look::StartCRLF => Assertion::LineCRLF,
            _ => Assertion::Any,
        };
        if begin != Assertion::Any {
            parts.remove(0);
        }
    }
    if let Some(HirKind::Look(look)) = parts.last().map(Hir::kind) {
        end = match look {
            Look::End => Assertion::Text,
            Look::EndLF => Assertion::Line,
            Look::EndCRLF => Assertion::LineCRLF,
            _ => Assertion::Any,
        };
        if end != Assertion::Any {
            parts.pop();
        }
    }
    // Nfa::hir names every unsupported interior assertion; it must never silently
    // erase one. Backreferences and lookaround are rejected by regex-syntax.
    (Hir::concat(parts), begin, end)
}
