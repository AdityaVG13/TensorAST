//! Prepared queries retain source-level metadata and compiler-built regex DFAs.
//! Activation uses the existing query parser with a consuming regex provider;
//! execution uses the existing byte lexer, including Unicode and line anchors.
//! Counts are bounded by actual wire bytes before allocation; the embedded
//! source is bounded by the query parser's own byte/depth budget.
use super::text::{Assertion, Regex, RegexBranch};
use super::types::Query;
#[cfg(feature = "compiler")]
use super::types::QueryPredicateArg;
#[cfg(feature = "compiler")]
use crate::langfile::wire::Writer;
use crate::langfile::wire::{Budget, Reader};
use crate::lexer::{Accept, LexTables, DEAD};
use crate::LangFileError;
use crate::Language;

const MAGIC: &[u8; 8] = b"TAQUERY\0";
const VERSION: u32 = 1;
const MAX_BYTES: usize = crate::langfile::MAX_LANGFILE_MATERIALIZATION_BYTES;

const MAX_STATES: usize = 131_072;
pub(super) const MAX_CELLS: usize = 16_777_216;

use crate::langfile::Result;

#[cfg(feature = "compiler")]
pub(super) fn encode(query: &Query) -> Vec<u8> {
    let mut w = Writer::new();
    w.raw(MAGIC);
    w.u32(VERSION);
    w.u32(0);
    w.raw(&query.grammar_digest);
    w.bytes(query.source.as_bytes());
    w.list(&query.patterns, |w, p| w.bool(p.disabled));
    w.list(&query.disabled_captures, |w, &disabled| w.bool(disabled));
    let regexes: Vec<_> = query
        .patterns
        .iter()
        .flat_map(|p| {
            p.predicates
                .iter()
                .zip(&p.regexes)
                .filter_map(|(predicate, regex)| {
                    let regex = regex.as_ref()?;
                    let QueryPredicateArg::String(source) = &predicate.args[1] else {
                        unreachable!("compiled regex source");
                    };
                    Some((source, regex))
                })
        })
        .collect();
    w.list(&regexes, |w, (source, regex)| {
        w.bytes(source.as_bytes());
        w.list(&regex.branches, |w, branch| {
            w.u32(branch.start);
            w.u8(assertion_tag(branch.begin));
            w.u8(assertion_tag(branch.end));
            w.u16(0);
        });
        w.u32(u32::try_from(regex.tables.class_count).unwrap_or(u32::MAX));
        w.u32(u32::try_from(regex.tables.accepts.len()).unwrap_or(u32::MAX));
        w.raw(&regex.tables.byte_classes);
        w.list(&regex.tables.transitions, |w, &state| w.u32(state));
        w.list(&regex.tables.accepts, |w, accept| w.bool(accept.is_some()));
    });
    w.finish()
}

fn header_text<'a>(language: &Language, r: &mut Reader<'a>) -> Result<&'a str> {
    let magic = r.take(8)?;
    r.check(magic == MAGIC, "bad query file magic")?;
    let version = r.u32()?;
    r.check(version == VERSION, "unsupported query file version")?;
    r.zero32()?;
    let digest = r.take(32)?;
    r.check(
        digest == language.grammar_digest,
        "query grammar provenance mismatch",
    )?;
    text(r)
}

pub(super) fn pack_text<'a>(language: &Language, bytes: &'a [u8]) -> Result<&'a str> {
    let mut r = Reader::with_budget(bytes, 0, None);
    r.check(bytes.len() <= MAX_BYTES, "query file exceeds size limit")?;
    header_text(language, &mut r)
}

pub(super) fn decode(language: &Language, bytes: &[u8]) -> Result<Query> {
    decode_with_limit::<MAX_BYTES>(language, bytes)
}

fn decode_with_limit<const LIMIT: usize>(language: &Language, bytes: &[u8]) -> Result<Query> {
    let budget = Budget::new(LIMIT);
    let mut r = Reader::with_budget(bytes, 0, Some(&budget));
    r.charge(bytes.len())?;
    let source = header_text(language, &mut r)?;
    let disabled_patterns = r.list(1, Reader::bool)?;
    let disabled_captures = r.list(1, Reader::bool)?;
    let regexes = r.list(8, read_regex)?;
    r.finish()?;
    let mut regexes = regexes.into_iter();
    let mut query = super::compile::compile_with(language, source, &mut |pattern| {
        let (expected, regex) = regexes.next().ok_or("missing prepared regex program")?;
        if expected != pattern {
            return Err("prepared regex source mismatch".into());
        }
        Ok(regex)
    })
    .map_err(|e| LangFileError {
        offset: e.offset,
        reason: "invalid prepared query source or predicate program",
    })?;
    if regexes.next().is_some() {
        return Err(LangFileError {
            offset: 0,
            reason: "unused prepared regex program",
        });
    }
    if disabled_patterns.len() != query.patterns.len()
        || disabled_captures.len() != query.capture_names.len()
    {
        return Err(LangFileError {
            offset: 0,
            reason: "query disable bitmap length mismatch",
        });
    }
    for (pattern, disabled) in query.patterns.iter_mut().zip(disabled_patterns) {
        pattern.disabled = disabled;
    }
    query.disabled_captures = disabled_captures;
    Ok(query)
}

fn text<'a>(r: &mut Reader<'a>) -> Result<&'a str> {
    std::str::from_utf8(r.bytes()?).map_err(|_| r.error("invalid query file UTF-8"))
}

#[cfg(feature = "compiler")]
fn assertion_tag(assertion: Assertion) -> u8 {
    match assertion {
        Assertion::Any => 0,
        Assertion::Text => 1,
        Assertion::Line => 2,
        Assertion::LineCRLF => 3,
    }
}
fn assertion(r: &mut Reader<'_>) -> Result<Assertion> {
    match r.u8()? {
        0 => Ok(Assertion::Any),
        1 => Ok(Assertion::Text),
        2 => Ok(Assertion::Line),
        3 => Ok(Assertion::LineCRLF),
        _ => Err(r.error("invalid regex boundary assertion")),
    }
}

fn read_regex<'a>(r: &mut Reader<'a>) -> Result<(&'a str, Regex)> {
    let source = text(r)?;
    let branches = r.list(8, |r| {
        let start = r.u32()?;
        let begin = assertion(r)?;
        let end = assertion(r)?;
        r.zero16()?;
        Ok(RegexBranch { start, begin, end })
    })?;
    let width = r.u32()? as usize;
    let states = r.u32()? as usize;
    r.check((1..=256).contains(&width), "invalid regex byte class count")?;
    r.check(
        (1..=MAX_STATES).contains(&states),
        "regex state budget exceeded",
    )?;
    let cells = states
        .checked_mul(width)
        .ok_or_else(|| r.error("regex cell count overflow"))?;
    r.check(cells <= MAX_CELLS, "regex cell budget exceeded")?;
    let mut classes = [0; 256];
    classes.copy_from_slice(r.take(256)?);
    r.check(
        classes.iter().all(|&c| usize::from(c) < width),
        "invalid regex byte class",
    )?;
    let count = r.count(4)?;
    r.check(count == cells, "regex transition dimensions disagree")?;
    r.charge(cells)?;
    let mut transitions = Vec::new();
    transitions
        .try_reserve_exact(cells)
        .map_err(|_| r.error("regex allocation failed"))?;
    for _ in 0..cells {
        let to = r.u32()?;
        r.check(
            to == DEAD || (to as usize) < states,
            "regex transition out of range",
        )?;
        transitions.push(to);
    }
    r.align()?;
    let count = r.count(1)?;
    r.check(count == states, "regex accept dimensions disagree")?;
    let mut accepts = Vec::new();
    accepts
        .try_reserve_exact(states)
        .map_err(|_| r.error("regex allocation failed"))?;
    for _ in 0..states {
        accepts.push(r.bool()?.then_some(Accept {
            symbol: 1,
            precedence: 0,
            order: 0,
            from_string: false,
        }));
    }
    r.align()?;
    r.check(!branches.is_empty(), "missing regex entry states")?;
    r.check(
        branches.iter().all(|b| (b.start as usize) < states),
        "regex entry out of range",
    )?;
    Ok((
        source,
        Regex {
            tables: LexTables {
                byte_classes: classes,
                class_count: width,
                transitions,
                // Query automata have no separator edges or token-mode restarts.
                skips: vec![false; cells],
                accepts,
                ..LexTables::default()
            },
            branches,
        },
    ))
}

#[cfg(test)]
#[path = "../../tests/query/small_query_budget.rs"]
mod budget_tests;
