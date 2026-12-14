//! Last-resort root when no accepting ancestor survives bounded recovery.
//! The caller has already retained the complete suffix in error-mode tokens.

use super::builder::{Builder, Edge};
use super::input::permit;
use crate::control::{Control, Phase};
use crate::language::{ChildInfo, ERROR, Language};
use crate::tree::{FLAG_EXTRA, FLAG_HAS_ERROR, Tree};

pub(super) fn finish_with_control<'l>(
    language: &'l Language,
    source: &[u8],
    mut builder: Builder,
    prefix: impl Iterator<Item = u32>,
    (consumed, final_at): (u32, u32),
    end: u32,
    control: Option<&dyn Control>,
) -> Option<Tree<'l>> {
    let mut nodes = Vec::new();
    for node in prefix {
        if !permit(control, Phase::Recover, builder.node(node).start, 1) {
            return None;
        }
        nodes.push(node);
    }
    let mut prefix = flatten_error_wrappers(&builder, nodes);
    // Nothing recognized: the root ERROR still holds the unlexable run as one
    // ERROR leaf (never a childless root), from its first to its last
    // non-separator byte; the root keeps the trailing separators. Oracle, CLI
    // 0.25.10 `source: $ => 'x'`: `y` -> ERROR(ERROR 0-1), ` y` -> ERROR 1-2
    // (ERROR 1-2), `y y` -> ERROR 0-3 (ERROR 0-3), `y ` -> ERROR 0-2 (ERROR 0-1).
    if prefix.is_empty() {
        let lexer = &language.lexer;
        let first = crate::lexer::separator_end(lexer, source, 0).min(end);
        let (mut pos, mut last) = (first, first);
        while pos < end {
            if !permit(control, Phase::Recover, pos, 1) {
                return None;
            }
            let skipped = crate::lexer::separator_end(lexer, source, pos).min(end);
            if skipped > pos {
                pos = skipped;
            } else {
                pos += 1;
                last = pos;
            }
        }
        if last > first {
            prefix.push(builder.leaf(ERROR, first, last, false));
        }
    }
    let mut start = prefix.first().map_or(end, |&node| builder.node(node).start);
    let mut last = 0;
    let mut last_symbol = ERROR;
    // The root covers its trailing extra children too. YAML oracle
    // `%YAML 1.3 # c\n   # c\n` -> ERROR 0-54 holding both comments.
    let mut extra_end = 0;
    for &node in &prefix {
        let body = builder.node(node);
        start = start.min(body.start);
        if body.flags & FLAG_EXTRA != 0 {
            extra_end = extra_end.max(body.end);
            continue;
        }
        // Invisible terminals consume source too. Public projection can omit
        // their nodes, but cannot erase their extent from the enclosing ERROR.
        if body.end >= last {
            last = body.end;
            last_symbol = body.symbol;
        }
    }
    let end = if prefix.is_empty() {
        end
    } else if language.recovery_facts().is_opener(last_symbol)
        && crate::lexer::separator_end_with_control(&language.lexer, source, last, control) >= end
    {
        end.max(extra_end)
    } else if opener_leaf(language, last_symbol) {
        clip_error_end(source, last, end).max(extra_end)
    } else {
        // Recovery can consume invisible lexical content without inventing
        // a public ERROR child. A fatal root still owns those consumed bytes.
        let clipped = last
            .max(consumed.min(end))
            .max(extra_end)
            .min(end.max(extra_end));
        crate::lexer::separator_end(&language.lexer, source, clipped)
            .min(end)
            .max(clipped)
    };
    let root = builder.branch_with_control(
        ERROR,
        start,
        end,
        prefix.into_iter().map(|node| Edge {
            node,
            info: ChildInfo::default(),
        }),
        control,
    )?;
    builder.finish_with_control(language, root, source, final_at, control)
}

/// Cover leftover extra bytes (Lua `\\s` trailing newline) without swallowing
/// a significant next-line token (YAML newlines are not extras). An opener
/// leaf still uses [`clip_error_end`] so JSON unterminated strings keep the
/// same-line leftover without the following line.
fn opener_leaf(language: &Language, symbol: crate::language::SymbolId) -> bool {
    let facts = language.recovery_facts();
    facts.is_opener(symbol) || facts.is_quote(symbol)
}

fn flatten_error_wrappers(builder: &Builder, nodes: Vec<u32>) -> Vec<u32> {
    let covering = nodes.iter().copied().find(|&id| {
        let node = builder.node(id);
        node.symbol != ERROR
            && node.flags & FLAG_HAS_ERROR != 0
            && node.child_count > 0
            && nodes.iter().all(|&other| {
                let other = builder.node(other);
                other.start >= node.start && other.end <= node.end
            })
    });
    let roots = covering.map_or(nodes, |id| builder.child_ids(id).collect());
    let mut out = Vec::new();
    for id in roots {
        // Only the unfinished island is absorbed into the final root. Earlier
        // ERROR regions and completed subtrees retain their full structure.
        if builder.is_open_error(id) {
            out.extend(builder.child_ids(id));
        } else {
            out.push(id);
        }
    }
    // A lone ERROR is the accepted root itself, never wrapped in a second
    // one. Oracle yaml `%YAML `: `recover_eof`, ERROR 0-5 with no ERROR child.
    if let [only] = out[..]
        && builder.node(only).symbol == ERROR
        && builder.node(only).child_count > 0
    {
        out = builder.child_ids(only).collect();
    }
    while let Some(&last) = out.last() {
        let trailing = builder.node(last);
        // Only an empty recovery placeholder can disappear. A raw ERROR leaf
        // with positive width owns source bytes, even at the end of the root.
        if !(trailing.symbol == ERROR
            && trailing.child_count == 0
            && trailing.start == trailing.end)
        {
            break;
        }
        let Some(&previous) = out.get(out.len().saturating_sub(2)) else {
            break;
        };
        if builder.node(previous).end > trailing.start {
            break;
        }
        out.pop();
    }
    out
}

fn clip_error_end(source: &[u8], last_child_end: u32, fallback_end: u32) -> u32 {
    let source = &source[..source.len().min(fallback_end as usize)];
    let mut end = last_child_end;
    while (end as usize) < source.len() && source[end as usize] != b'\n' {
        end += 1;
    }
    if end > last_child_end
        && (end as usize) < source.len()
        && source[end as usize] == b'\n'
        && end as usize + 1 == source.len()
    {
        end += 1;
    }
    end.min(u32::try_from(source.len()).unwrap_or(u32::MAX))
}
