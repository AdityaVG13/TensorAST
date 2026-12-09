//! The grammar dialect is JavaScript-flavoured, but its Unicode tables are
//! supplied by regex-syntax, not by the runtime or a language-specific table.

use crate::compile::CompileError;
use crate::compile::control::Budget;
use regex_syntax::hir::Hir;
use std::fmt::Write as _;

pub(super) fn error(detail: impl Into<String>) -> CompileError {
    CompileError::new("lexgen", detail)
}

pub(super) fn parse(
    source: &str,
    flags: &str,
    budget: &Budget,
    stage: &'static str,
) -> Result<Hir, CompileError> {
    budget.work(stage, flags.len())?;
    let source = normalize(source, budget, stage)?;
    // regex-syntax is a cooperative bulk boundary, not an allocator quota.
    budget.work(stage, source.len())?;
    budget.alloc(stage, source.len(), 64)?;
    let mut builder = regex_syntax::ParserBuilder::new();
    builder.nest_limit(512);
    for flag in flags.chars() {
        match flag {
            'i' => {
                builder.case_insensitive(true);
            }
            'm' => {
                builder.multi_line(true);
            }
            's' => {
                builder.dot_matches_new_line(true);
            }
            // Unicode is always on: these flags describe syntax, not a byte
            // alphabet. UTF-8 lowering happens after Unicode HIR construction.
            'u' | 'v' => {}
            _ => return Err(error(format!("unsupported pattern flag {flag:?}"))),
        }
    }
    let result = builder
        .build()
        .parse(&source)
        .map_err(|e| error(format!("pattern {source:?}: {e}")))?;
    let result = with_invalid_atoms(&source, flags, result, budget, stage)?;
    budget.check(stage)?;
    Ok(result)
}

/// Preserve complement membership before Unicode HIR normalization erases it.
/// FF is not a UTF-8 byte: only a governed decoder atom can supply it at runtime.
pub(super) fn with_invalid_atoms(
    source: &str,
    flags: &str,
    original: Hir,
    budget: &Budget,
    stage: &'static str,
) -> Result<Hir, CompileError> {
    use regex_syntax::{ast, hir::translate::TranslatorBuilder};
    budget.work(stage, source.len())?;
    budget.alloc(stage, source.len(), 128)?;
    let mut tree = ast::parse::ParserBuilder::new()
        .nest_limit(512)
        .build()
        .parse(source)
        .map_err(|e| error(e.to_string()))?;
    let invalid = ast::parse::Parser::new()
        .parse(r"(?-u:\xFF)")
        .map_err(|e| error(e.to_string()))?;
    if !extend_atoms(&mut tree, &invalid, budget, stage, 0)? {
        return Ok(original);
    }
    let mut builder = TranslatorBuilder::new();
    builder.utf8(false);
    builder.case_insensitive(flags.contains('i'));
    builder.multi_line(flags.contains('m'));
    builder.dot_matches_new_line(flags.contains('s'));
    let result = builder
        .build()
        .translate(source, &tree)
        .map_err(|e| error(e.to_string()));
    budget.check(stage)?;
    result
}

fn extend_atoms(
    tree: &mut regex_syntax::ast::Ast,
    invalid: &regex_syntax::ast::Ast,
    budget: &Budget,
    stage: &'static str,
    depth: usize,
) -> Result<bool, CompileError> {
    use regex_syntax::ast::{Alternation, Ast};
    budget.depth(stage, depth)?;
    budget.work(stage, 1)?;
    let mut changed = false;
    let member = match tree {
        Ast::Dot(_) => true,
        Ast::ClassUnicode(class) => class.is_negated(),
        Ast::ClassPerl(class) => class.negated,
        Ast::ClassBracketed(class) => {
            class.negated ^ invalid_set(&class.kind, budget, stage, depth + 1)?
        }
        Ast::Repetition(rep) => {
            changed = extend_atoms(&mut rep.ast, invalid, budget, stage, depth + 1)?;
            false
        }
        Ast::Group(group) => {
            changed = extend_atoms(&mut group.ast, invalid, budget, stage, depth + 1)?;
            false
        }
        Ast::Alternation(alt) => {
            for child in &mut alt.asts {
                changed |= extend_atoms(child, invalid, budget, stage, depth + 1)?;
            }
            false
        }
        Ast::Concat(seq) => {
            for child in &mut seq.asts {
                changed |= extend_atoms(child, invalid, budget, stage, depth + 1)?;
            }
            false
        }
        _ => false,
    };
    if member {
        budget.alloc(stage, 8, size_of::<Ast>() + 32)?;
        let span = *tree.span();
        let previous = std::mem::replace(tree, Ast::Empty(Box::new(span)));
        *tree = Ast::Alternation(Box::new(Alternation {
            span,
            asts: vec![previous, invalid.clone()],
        }));
        changed = true;
    }
    Ok(changed)
}

fn invalid_set(
    set: &regex_syntax::ast::ClassSet,
    budget: &Budget,
    stage: &'static str,
    depth: usize,
) -> Result<bool, CompileError> {
    use regex_syntax::ast::{ClassSet, ClassSetBinaryOpKind};
    budget.depth(stage, depth)?;
    budget.work(stage, 1)?;
    match set {
        ClassSet::Item(item) => invalid_item(item, budget, stage, depth + 1),
        ClassSet::BinaryOp(op) => {
            let left = invalid_set(&op.lhs, budget, stage, depth + 1)?;
            let right = invalid_set(&op.rhs, budget, stage, depth + 1)?;
            Ok(match op.kind {
                ClassSetBinaryOpKind::Intersection => left && right,
                ClassSetBinaryOpKind::Difference => left && !right,
                ClassSetBinaryOpKind::SymmetricDifference => left ^ right,
            })
        }
    }
}

fn invalid_item(
    item: &regex_syntax::ast::ClassSetItem,
    budget: &Budget,
    stage: &'static str,
    depth: usize,
) -> Result<bool, CompileError> {
    use regex_syntax::ast::ClassSetItem;
    budget.depth(stage, depth)?;
    budget.work(stage, 1)?;
    Ok(match item {
        ClassSetItem::Ascii(class) => class.negated,
        ClassSetItem::Unicode(class) => class.is_negated(),
        ClassSetItem::Perl(class) => class.negated,
        ClassSetItem::Bracketed(class) => {
            class.negated ^ invalid_set(&class.kind, budget, stage, depth + 1)?
        }
        ClassSetItem::Union(union) => {
            let mut member = false;
            for child in &union.items {
                member |= invalid_item(child, budget, stage, depth + 1)?;
            }
            member
        }
        _ => false,
    })
}

/// A counted repetition whose `{` was just consumed.
struct Count {
    /// Characters through the closing `}`.
    len: usize,
    /// Digits of n when the count is open (`n,}`) with n >= 1.
    open_from: Option<usize>,
}

/// `chars` (just after a `{`) is `n}`, `n,}` or `n,m}` with decimal n, m.
fn counted_repetition(chars: &[char]) -> Option<Count> {
    let digits = |from: usize| {
        chars[from..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let first = digits(0);
    if first == 0 {
        return None;
    }
    let mut at = first;
    let mut open = false;
    if chars.get(at) == Some(&',') {
        at += 1;
        let upper = digits(at);
        open = upper == 0;
        at += upper;
    }
    (chars.get(at) == Some(&'}')).then(|| Count {
        len: at + 1,
        open_from: (open && chars[..first].iter().any(|&c| c != '0')).then_some(first),
    })
}

fn hex4(chars: &[char]) -> Option<u32> {
    if chars.len() < 4 {
        return None;
    }
    chars[..4]
        .iter()
        .try_fold(0, |value, c| c.to_digit(16).map(|n| value * 16 + n))
}

#[allow(clippy::too_many_lines)]
fn normalize(source: &str, budget: &Budget, stage: &'static str) -> Result<String, CompileError> {
    budget.work(stage, source.len())?;
    budget.alloc(stage, source.len(), size_of::<char>() + 16)?;
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    // Class depth: like the reference generator (CLI 0.25.10 scratch grammars),
    // classes nest and `&&`/`--`/`~~` are set operations (`[a-z&&[^x]]`
    // excludes x), a single `&`/`~` is literal, and `[[]` is refused.
    let mut depth = 0usize;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        let in_class = depth > 0;
        if c == '[' && in_class {
            depth += 1;
            out.push(c);
            continue;
        }
        if c == '[' && !in_class {
            if chars.get(i) == Some(&']') {
                out.push_str("[^\\s\\S]");
                i += 1;
            } else if chars.get(i) == Some(&'^') && chars.get(i + 1) == Some(&']') {
                out.push_str("(?s:.)");
                i += 2;
            } else {
                out.push(c);
                depth = 1;
            }
            continue;
        }
        if c == ']' && in_class {
            depth -= 1;
            out.push(c);
            continue;
        }
        // A `{` outside a class that does not open a counted repetition
        // (`{n}`, `{n,}`, `{n,m}`) is a literal brace (JavaScript Annex B).
        // Evidence: B javascript v0.20.1 declares `u{[0-9a-fA-F]+}`; the old
        // oracle parses `"\u{1f}x"` with escape_sequence 5..11. Patterns that
        // compiled before only had counted `{`, so they are unchanged.
        if c == '{' && !in_class {
            let Some(count) = counted_repetition(&chars[i..]) else {
                out.push_str("\\{");
                continue;
            };
            // The reference reads an open count `{n,}` with n >= 1 as exactly
            // n, for every atom (literal, class, dot, escape, group); `{0,}`
            // stays `*` and `{n,m}` is bounded. Evidence: go v0.25.0 and
            // v0.20.0 and zig 1.1.2 oracles lex `x[0-9a-fA-F]{2,}` on `\x41BC`
            // and `\x414243` as `\x41`; the javascript v0.20.1 oracle closes a
            // `<template>` whose content token is `.{1,}`; CLI 0.20.8 and
            // 0.24.7 scratch grammars agree on every form. CLI 0.25.10 reads
            // only `{1,}` as `+`; no shipped grammar has that combination.
            if let Some(digits) = count.open_from {
                out.push('{');
                out.extend(&chars[i..i + digits]);
                out.push('}');
                i += count.len;
                continue;
            }
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(&escaped) = chars.get(i) else {
            return Err(error("pattern ends in an incomplete escape"));
        };
        i += 1;
        // The CLI's shorthands are ASCII even though explicit Unicode
        // properties and case folding are Unicode. POSIX class tables come
        // from regex-syntax at compile time; no table enters the runtime.
        let shorthand = match escaped {
            'd' => Some(if in_class { "[:digit:]" } else { "[[:digit:]]" }),
            'D' => Some("[^[:digit:]]"),
            'w' => Some(if in_class { "[:word:]" } else { "[[:word:]]" }),
            'W' => Some("[^[:word:]]"),
            's' => Some(if in_class { "[:space:]" } else { "[[:space:]]" }),
            'S' => Some("[^[:space:]]"),
            _ => None,
        };
        if let Some(shorthand) = shorthand {
            out.push_str(shorthand);
            continue;
        }
        match escaped {
            'b' if in_class => out.push_str("\\x08"),
            '0' if !chars.get(i).is_some_and(char::is_ascii_digit) => out.push_str("\\x00"),
            'c' if chars.get(i).is_some_and(char::is_ascii_alphabetic) => {
                let value = u32::from(chars[i].to_ascii_uppercase()) & 31;
                let _ = write!(out, "\\x{value:02x}");
                i += 1;
            }
            'u' if chars.get(i) != Some(&'{') => {
                let Some(mut value) = hex4(&chars[i..]) else {
                    return Err(error("pattern has an incomplete \\u escape"));
                };
                i += 4;
                if (0xd800..=0xdbff).contains(&value)
                    && chars.get(i) == Some(&'\\')
                    && chars.get(i + 1) == Some(&'u')
                    && let Some(low) = hex4(&chars[i + 2..])
                        && (0xdc00..=0xdfff).contains(&low) {
                            value = 0x10000 + ((value - 0xd800) << 10) + low - 0xdc00;
                            i += 6;
                        }
                if char::from_u32(value).is_none() {
                    return Err(error("pattern contains a lone Unicode surrogate"));
                }
                let _ = write!(out, "\\u{{{value:x}}}");
            }
            // Keep supported syntax escapes. Backreferences remain errors,
            // rather than silently turning into a different token language.
            'p'
            | 'P'
            | 'x'
            | 'u'
            | 'n'
            | 'r'
            | 't'
            | 'f'
            | 'v'
            | 'b'
            | 'B'
            | '1'..='9'
            | '\\'
            | '.'
            | '^'
            | '$'
            | '|'
            | '?'
            | '*'
            | '+'
            | '('
            | ')'
            | '['
            | ']'
            | '{'
            | '}'
            | '-' => {
                out.push('\\');
                out.push(escaped);
                // `\p{..}`, `\x{..}`, `\u{..}` braces belong to the escape.
                if matches!(escaped, 'p' | 'P' | 'x' | 'u') && chars.get(i) == Some(&'{') {
                    while let Some(&b) = chars.get(i) {
                        out.push(b);
                        i += 1;
                        if b == '}' {
                            break;
                        }
                    }
                }
            }
            // Identity escapes (including \/, \!, \#, \", \') are common in
            // serialized JavaScript patterns and rejected by regex-syntax.
            _ => out.push(escaped),
        }
    }
    Ok(out)
}
