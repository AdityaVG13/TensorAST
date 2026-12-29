//! Name-matching stack with data-driven implicit-close relations. Names are
//! compared case-insensitively against their original bytes (no hash collisions).
//! Tag spellings (openers, self-close, name bytes) come from `Tags` data.
use super::{
    DEPTH, Effect, Matched, Primitive, ScanState, ScannerConfig, Span, TagAction, Tags, Work,
};
use std::ops::Range;

fn name_end(tags: &Tags, src: &[u8], mut pos: usize, work: Work<'_>) -> Option<usize> {
    // `0xff` is the lexical sentinel for an invalid atom, never a name byte:
    // the shared word predicate already excludes it, and no implicit
    // high-byte rule may turn undecodable input into a tag name.
    while src
        .get(pos)
        .is_some_and(|b| super::word(*b) || tags.name.contains(b))
    {
        work.tick(pos)?;
        pos += 1;
    }
    Some(pos)
}
fn span_text(src: &[u8], span: Span) -> Option<&[u8]> {
    src.get(span.start as usize..span.end as usize)
}
fn member(names: &[super::model::SmallBytes], text: &[u8], pos: usize, work: Work<'_>) -> bool {
    work.rows(names, pos)
        .any(|name| work.equal(text, name, pos, true))
}
fn top<'a>(state: &ScanState, src: &'a [u8]) -> Option<&'a [u8]> {
    span_text(src, *state.tags.last()?)
}

#[allow(clippy::too_many_lines)]
pub(super) fn tag(
    config: &ScannerConfig,
    state: &ScanState,
    action: TagAction,
    names: &[super::model::SmallBytes],
    src: &[u8],
    padding: Range<usize>,
    work: Work<'_>,
) -> Option<Matched> {
    let tags = &config.tags;
    let pos = padding.end;
    match action {
        TagAction::Open => {
            let delimiter = padding.start.checked_sub(tags.open.len())?;
            if !work.starts(src, delimiter, &tags.open) {
                return None;
            }
            if state.tags.len() == DEPTH {
                return None;
            }
            let end = name_end(tags, src, pos, work)?;
            if end == pos {
                return None;
            }
            let name = &src[pos..end];
            if !names.is_empty() && !member(names, name, pos, work) {
                return None;
            }
            if names.is_empty()
                && work
                    .rows(&config.entries, pos)
                    .any(|entry| match &entry.primitive {
                        Primitive::Tag {
                            action: TagAction::Open,
                            names,
                        } => !names.is_empty() && member(names, name, pos, work),
                        _ => false,
                    })
            {
                return None;
            }
            Some(Matched {
                start: pos,
                end,
                effect: Effect::TagPush(Span {
                    start: u32::try_from(pos).ok()?,
                    end: u32::try_from(end).ok()?,
                }),
            })
        }
        TagAction::Close | TagAction::Error => {
            // A mismatched closer is a scanner token only within an open
            // region. Oracle HTML </x> at document level is raw ERROR text.
            if state.tags.len() == 0 {
                return None;
            }
            if action == TagAction::Error {
                // Recovery admits rows outside the parser's valid set. Anchor
                // the name before its padding so bare text cannot become a closer.
                let delimiter = padding.start.checked_sub(tags.close.len())?;
                if !work.starts(src, delimiter, &tags.close) {
                    return None;
                }
            }
            let end = name_end(tags, src, pos, work)?;
            if end == pos {
                return None;
            }
            let matches =
                top(state, src).is_some_and(|name| work.equal(&src[pos..end], name, pos, true));
            if (action == TagAction::Close) != matches {
                return None;
            }
            Some(Matched {
                start: pos,
                end,
                effect: if matches {
                    Effect::TagPop
                } else {
                    Effect::None
                },
            })
        }
        TagAction::SelfClose => (state.tags.len() > 0 && work.starts(src, pos, &tags.self_close))
            .then_some(Matched {
                start: pos,
                end: pos + tags.self_close.len(),
                effect: Effect::TagPop,
            }),
        TagAction::Implicit => {
            let current = top(state, src)?;
            let current_pos = state.tags[state.tags.len() - 1].start as usize;
            let opens = |text: &[u8]| src.get(pos..).is_some_and(|s| s.starts_with(text));
            if pos != src.len() && !opens(&tags.open) && !opens(&tags.close) {
                return None;
            }
            let implicit = if work.starts(src, pos, &tags.close) {
                let at = pos + tags.close.len();
                let end = name_end(tags, src, at, work)?;
                let name = &src[at..end];
                // Exact names close explicitly. An implicit close can reach
                // an ancestor by exact name or by a shared class for names
                // outside the scanner row's declared vocabulary.
                if work.equal(name, current, at, true) {
                    return None;
                }
                let ancestors = &state.tags.as_slice()[..state.tags.len() - 1];
                work.rows(ancestors, pos)
                    .filter_map(|span| span_text(src, *span))
                    .any(|ancestor| work.equal(name, ancestor, at, true))
                    || (!names.is_empty()
                        && !name.is_empty()
                        && !member(names, name, at, work)
                        && work
                            .rows(state.tags.as_slice(), pos)
                            .filter_map(|span| span_text(src, *span))
                            .any(|open| !member(names, open, pos, work)))
            } else if member(&tags.void, current, current_pos, work) {
                true
            } else if work.starts(src, pos, &tags.open) {
                let at = pos + tags.open.len();
                let end = name_end(tags, src, at, work)?;
                let name = &src[at..end];
                work.rows(&tags.implicit, pos).any(|(open, next)| {
                    work.equal(current, open, current_pos, true) && member(next, name, at, work)
                }) || (!name.is_empty()
                    && work.rows(&tags.children, pos).any(|(open, children)| {
                        work.equal(current, open, current_pos, true)
                            && !member(children, name, at, work)
                    }))
            } else {
                false
            };
            implicit.then_some(Matched {
                start: pos,
                end: pos,
                effect: Effect::TagPop,
            })
        }
        TagAction::Raw => {
            let name = top(state, src)?;
            let mut end = pos;
            while end < src.len() {
                work.tick(end)?;
                let close = tags.close.len().min(src.len() - end);
                if work.starts(src, end, &tags.close[..close]) {
                    let after = end + close;
                    let name_len = name.len().min(src.len() - after);
                    if work.equal(
                        &src[after..after + name_len],
                        &name[..name_len],
                        after,
                        true,
                    ) {
                        break;
                    }
                }
                end += 1;
            }
            Some(Matched::plain(pos, end))
        }
    }
}
