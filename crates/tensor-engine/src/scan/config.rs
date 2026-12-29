//! Versioned scanner data parser. Name resolution happens once, at compilation.
use super::{
    BlockPhase, Context, Delimiter, Entry, Guard, Heredoc, HeredocPhase, HoldAction,
    LayoutAction, LineBoundary, Lookahead, Phase, Position, Primitive, Quotes, Region,
    ScannerConfig, Skip, StackOp, TagAction,
};
use crate::compile::CompileError;
use crate::compile::control::Budget;
use crate::grammar::{PreparedGrammar, Sym};
use crate::vocab::Vocab;
use serde_json::{Map, Value, value::RawValue};

use crate::compile::CompileResult as Result;
type Object = Map<String, Value>;

fn error(path: &str, detail: impl std::fmt::Display) -> CompileError {
    CompileError::new("scan", format!("{path}: {detail}"))
}
fn object<'a>(value: &'a Value, path: &str) -> Result<&'a Object> {
    value
        .as_object()
        .ok_or_else(|| error(path, "expected object"))
}
fn keys(obj: &Object, allowed: &[&str], path: &str) -> Result<()> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(error(path, format!("unknown key {key}")));
        }
    }
    Ok(())
}
fn text<'a>(obj: &'a Object, key: &str, path: &str) -> Result<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| error(path, format!("{key} must be a string")))
}
fn boolean(obj: &Object, key: &str, default: bool, path: &str) -> Result<bool> {
    match obj.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| error(path, format!("{key} must be boolean"))),
    }
}
fn integer(obj: &Object, key: &str, default: u16, path: &str) -> Result<u16> {
    match obj.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(|| error(path, format!("{key} must be an unsigned 16-bit integer"))),
    }
}
fn bytes(obj: &Object, key: &str, default: &str, path: &str) -> Result<super::model::SmallBytes> {
    match obj.get(key) {
        None => Ok(default.as_bytes().into()),
        Some(v) => v
            .as_str()
            .map(|s| s.as_bytes().into())
            .ok_or_else(|| error(path, format!("{key} must be a string"))),
    }
}
fn byte(obj: &Object, key: &str, path: &str) -> Result<Option<u8>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => match v.as_str().map(str::as_bytes) {
            Some([b]) => Ok(Some(*b)),
            _ => Err(error(path, format!("{key} must be one byte"))),
        },
    }
}
fn strings(obj: &Object, key: &str, path: &str) -> Result<Vec<super::model::SmallBytes>> {
    let Some(value) = obj.get(key) else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| error(path, format!("{key} must be a string array")))?;
    values
        .iter()
        .map(|v| {
            v.as_str()
                .map(|s| s.as_bytes().into())
                .ok_or_else(|| error(path, format!("{key} must contain only strings")))
        })
        .collect()
}
/// `obj[key]` spelled as one of `modes` (an empty spelling is not selectable);
/// absent is `default`, or an error without one.
fn choice<T: Copy>(
    obj: &Object,
    key: &str,
    default: Option<T>,
    modes: &[(T, &str)],
    path: &str,
) -> Result<T> {
    let Some(value) = obj.get(key) else {
        return default.ok_or_else(|| error(path, format!("{key} must be a string")));
    };
    let text = value
        .as_str()
        .ok_or_else(|| error(path, format!("{key} must be a string")))?;
    modes
        .iter()
        .find(|(_, name)| !name.is_empty() && *name == text)
        .map(|(mode, _)| *mode)
        .ok_or_else(|| error(path, format!("unknown {key} {text}")))
}
fn phase(obj: &Object, path: &str) -> Result<Phase> {
    match text(obj, "phase", path)? {
        "open" => Ok(Phase::Open),
        "content" => Ok(Phase::Content),
        "close" => Ok(Phase::Close),
        "escape" => Ok(Phase::Escape),
        other => Err(error(path, format!("unknown phase {other}"))),
    }
}

fn external_indices(
    obj: &Object,
    key: &str,
    grammar: &PreparedGrammar,
    path: &str,
) -> Result<Vec<usize>> {
    strings(obj, key, path)?
        .iter()
        .map(|name| {
            grammar
                .externals
                .iter()
                .position(|e| e.name.as_bytes() == &**name)
                .ok_or_else(|| {
                    error(
                        path,
                        format!("{key}: unknown external {}", String::from_utf8_lossy(name)),
                    )
                })
        })
        .collect()
}

fn parse_guard(
    obj: &Object,
    grammar: &PreparedGrammar,
    path: &str,
    budget: &Budget,
) -> Result<Guard> {
    let Some(value) = obj.get("guard") else {
        return Ok(Guard::default());
    };
    let obj = object(value, path)?;
    keys(
        obj,
        &[
            "not_followed_by",
            "followed_by",
            "except_followed_by",
            "adjacent_if_valid",
            "not_valid",
            "if_valid",
            "lookahead",
            "no_indented_continuation",
        ],
        path,
    )?;
    let mut guard = Guard {
        reject: strings(obj, "not_followed_by", path)?,
        allow: strings(obj, "except_followed_by", path)?,
        follow: strings(obj, "followed_by", path)?,
        adjacent: external_indices(obj, "adjacent_if_valid", grammar, path)?,
        absent: external_indices(obj, "not_valid", grammar, path)?,
        present: external_indices(obj, "if_valid", grammar, path)?,
        lookahead: None,
        line_boundary: None,
        index: super::guard::Index::default(),
    };
    if let Some(value) = obj.get("no_indented_continuation") {
        let boundary = object(value, path)?;
        keys(boundary, &["tab", "comment"], path)?;
        let tab = integer(boundary, "tab", 8, path)?;
        let comment = bytes(boundary, "comment", "", path)?;
        if tab == 0 || comment.iter().any(|byte| matches!(byte, b'\r' | b'\n')) {
            return Err(error(path, "invalid indentation guard"));
        }
        guard.line_boundary = Some(LineBoundary { tab, comment });
    }
    if let Some(value) = obj.get("lookahead") {
        let obj = object(value, path)?;
        keys(
            obj,
            &[
                "when",
                "unless",
                "stops",
                "accept",
                "eof",
                "nest",
                "indent",
                "stop_prefixes",
                "accept_prefixes",
            ],
            path,
        )?;
        let stops = bytes(obj, "stops", "", path)?;
        let accept = bytes(obj, "accept", "", path)?;
        let nest = bytes(obj, "nest", "", path)?;
        budget.work(
            "scan",
            (stops.len() + nest.len()).saturating_mul(accept.len() + nest.len()),
        )?;
        if stops.is_empty() || accept.iter().any(|b| !stops.contains(b)) {
            return Err(error(
                path,
                "lookahead requires stops and accept must be a subset",
            ));
        }
        let look = Lookahead {
            when: bytes(obj, "when", "", path)?,
            unless: strings(obj, "unless", path)?,
            stops,
            accept,
            eof: boolean(obj, "eof", false, path)?,
            nest,
            indent: integer(obj, "indent", 0, path)?,
            stop_prefixes: strings(obj, "stop_prefixes", path)?,
            accept_prefixes: strings(obj, "accept_prefixes", path)?,
        };
        if !look.nest_valid() {
            return Err(error(
                path,
                "lookahead nest must be opener/closer pairs of distinct non-stop bytes",
            ));
        }
        guard.lookahead = Some(look);
    }
    Ok(guard)
}

fn comment_pairs(obj: &Object, key: &str, path: &str) -> Result<Vec<super::CommentPair>> {
    let Some(value) = obj.get(key) else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| error(path, "comments must be an array"))?;
    values
        .iter()
        .map(|value| {
            let pair = value
                .as_array()
                .ok_or_else(|| error(path, "comment must be [open, close]"))?;
            let [open, close] = pair.as_slice() else {
                return Err(error(path, "comment must be [open, close]"));
            };
            let (Some(open), Some(close)) = (open.as_str(), close.as_str()) else {
                return Err(error(path, "comment delimiters must be strings"));
            };
            if open.is_empty() || close.is_empty() {
                return Err(error(path, "comment delimiters cannot be empty"));
            }
            Ok((open.as_bytes().into(), close.as_bytes().into()))
        })
        .collect()
}

struct TokenCtx<'a> {
    grammar: &'a PreparedGrammar,
    vocab: &'a Vocab,
    budget: &'a Budget,
}

fn optional_automaton(
    obj: &Object,
    key: &str,
    budget: &Budget,
    path: &str,
) -> Result<Option<(crate::lexer::LexTables, u32)>> {
    match obj.get(key) {
        None => Ok(None),
        Some(_) => automaton(text(obj, key, path)?, budget, path).map(Some),
    }
}

fn parse_root_config(root: &Object) -> Result<ScannerConfig> {
    keys(
        root,
        &[
            "version",
            "selection",
            "neutral_checkpoint",
            "missing_stateless",
            "tokens",
            "delimiters",
            "regions",
            "heredocs",
            "quotes",
            "tags",
            "tab",
            "layout_comment",
            "layout_continuation",
        ],
        "scanner.json",
    )?;
    if integer(root, "version", 0, "scanner.json")? != 1 {
        return Err(error("scanner.json.version", "expected 1"));
    }
    let longest = choice(
        root,
        "selection",
        Some(false),
        &[(false, "first"), (true, "longest")],
        "scanner.json",
    )?;
    let config = ScannerConfig {
        longest,
        neutral_checkpoint: boolean(root, "neutral_checkpoint", false, "scanner.json")?,
        missing_stateless: boolean(root, "missing_stateless", false, "scanner.json")?,
        tab: integer(root, "tab", 8, "scanner.json")?,
        layout_comment: bytes(root, "layout_comment", "", "scanner.json")?,
        layout_continuation: byte(root, "layout_continuation", "scanner.json")?.unwrap_or(0),
        ..ScannerConfig::default()
    };
    if config.tab == 0 {
        return Err(error("scanner.json.tab", "must be positive"));
    }
    Ok(config)
}

fn parse_delimiter(
    index: usize,
    value: &Value,
    group_count: usize,
    budget: &Budget,
) -> Result<Delimiter> {
    let path = format!("scanner.json.delimiters[{index}]");
    let obj = object(value, &path)?;
    keys(
        obj,
        &[
            "prefixes",
            "tails",
            "marker",
            "pairs",
            "capture",
            "capture_max",
            "empty_content",
            "escape",
            "nested",
            "eof",
            "max",
            "skips",
            "bare",
            "peek_tail",
            "layout_comment",
            "lead",
            "word",
            "escape_unit",
        ],
        &path,
    )?;
    // An empty prefix is allowed: the opener is then the captured name
    // (OCaml `id|`) or the pair byte alone (a `".."` span to skip).
    let prefixes = strings(obj, "prefixes", &path)?;
    let tails = strings(obj, "tails", &path)?;
    if prefixes.is_empty() || prefixes.len() != tails.len() {
        return Err(error(&path, "prefixes and one tail per prefix required"));
    }
    let mut pairs = Vec::new();
    for pair in strings(obj, "pairs", &path)? {
        match &*pair {
            [a, b] => pairs.push((*a, *b)),
            _ => return Err(error(&path, "pairs must be two-byte strings")),
        }
    }
    if pairs.is_empty() {
        return Err(error(&path, "at least one pair required"));
    }
    let marker = byte(obj, "marker", &path)?;
    let capture = match obj.get("capture") {
        None => super::model::SmallBytes::default(),
        Some(_) => byte_class(text(obj, "capture", &path)?, budget, &path)?,
    };
    if marker.is_some() && !capture.is_empty() {
        return Err(error(&path, "marker and capture are exclusive"));
    }
    let skips = match obj.get("skips") {
        None => Some(Vec::new()),
        Some(v) => v.as_array().and_then(|a| {
            a.iter()
                .map(|n| n.as_u64().and_then(|n| u16::try_from(n).ok()))
                .map(|n| n.filter(|n| usize::from(*n) < group_count))
                .collect::<Option<Vec<u16>>>()
        }),
    }
    .ok_or_else(|| error(&path, "skips must list delimiter group indices"))?;
    Ok(Delimiter {
        prefixes,
        tails,
        marker,
        pairs,
        capture,
        capture_max: integer(obj, "capture_max", u16::MAX, &path)?,
        empty: boolean(obj, "empty_content", false, &path)?,
        escape: byte(obj, "escape", &path)?,
        nested: boolean(obj, "nested", false, &path)?,
        eof: boolean(obj, "eof", false, &path)?,
        max: integer(obj, "max", u16::MAX, &path)?,
        skips,
        bare: boolean(obj, "bare", false, &path)?,
        peek: boolean(obj, "peek_tail", false, &path)?,
        layout_comment: boolean(obj, "layout_comment", false, &path)?,
        lead: optional_automaton(obj, "lead", budget, &path)?,
        word: optional_automaton(obj, "word", budget, &path)?,
        escape_unit: optional_automaton(obj, "escape_unit", budget, &path)?,
    })
}

fn parse_delimiters(root: &Object, config: &mut ScannerConfig, budget: &Budget) -> Result<()> {
    let Some(value) = root.get("delimiters") else {
        return Ok(());
    };
    let groups = value
        .as_array()
        .ok_or_else(|| error("scanner.json.delimiters", "expected array"))?;
    if groups.len() > usize::from(u16::MAX) {
        return Err(error("scanner.json.delimiters", "too many groups"));
    }
    for (index, value) in groups.iter().enumerate() {
        config
            .delimiters
            .push(parse_delimiter(index, value, groups.len(), budget)?);
    }
    Ok(())
}

fn parse_quotes(root: &Object, config: &mut ScannerConfig) -> Result<()> {
    let Some(value) = root.get("quotes") else {
        return Ok(());
    };
    let path = "scanner.json.quotes";
    let obj = object(value, path)?;
    keys(
        obj,
        &[
            "prefixes",
            "raw",
            "interpolate",
            "quotes",
            "triple",
            "escape",
            "braces",
            "bytes",
            "bytes_plain",
        ],
        path,
    )?;
    let prefixes = strings(obj, "prefixes", path)?;
    if prefixes.is_empty() {
        return Err(error(
            path,
            "prefixes must include at least one string (empty is allowed)",
        ));
    }
    let quotes = bytes(obj, "quotes", "\"'", path)?;
    if quotes.is_empty() {
        return Err(error(path, "quotes cannot be empty"));
    }
    // `triple`: boolean (every quote byte or none) or the tripling bytes.
    let triple = match obj.get("triple") {
        Some(Value::String(_)) => bytes(obj, "triple", "", path)?,
        _ if boolean(obj, "triple", false, path)? => quotes.clone(),
        _ => super::model::SmallBytes::default(),
    };
    if triple.iter().any(|b| !quotes.contains(b)) {
        return Err(error(path, "triple bytes must be quotes"));
    }
    config.quotes = Quotes {
        prefixes,
        quotes,
        raw: bytes(obj, "raw", "", path)?,
        interpolate: bytes(obj, "interpolate", "", path)?,
        triple,
        escape: byte(obj, "escape", path)?,
        braces: bytes(obj, "braces", "{}", path)?,
        bytes: bytes(obj, "bytes", "", path)?,
        bytes_plain: bytes(obj, "bytes_plain", "", path)?,
    };
    Ok(())
}

fn parse_tags(tags: Option<&RawValue>, config: &mut ScannerConfig) -> Result<()> {
    let Some(raw) = tags else {
        return Ok(());
    };
    let path = "scanner.json.tags";
    let (fields, [implicit, children]) =
        crate::compile::split_json_object(raw.get(), ["implicit", "children"])
            .map_err(|e| error(path, e))?;
    let obj = &fields;
    keys(
        obj,
        &[
            "void",
            "implicit",
            "children",
            "open",
            "close",
            "self_close",
            "name",
        ],
        path,
    )?;
    for (key, field) in [
        ("open", &mut config.tags.open),
        ("close", &mut config.tags.close),
        ("self_close", &mut config.tags.self_close),
    ] {
        *field = text(obj, key, path)?.as_bytes().into();
        if field.is_empty() {
            return Err(error(path, format!("{key} cannot be empty")));
        }
    }
    config.tags.name = bytes(obj, "name", "", path)?;
    config.tags.void = strings(obj, "void", path)?;
    for (raw, table, path) in [
        (
            implicit,
            &mut config.tags.implicit,
            "scanner.json.tags.implicit",
        ),
        (
            children,
            &mut config.tags.children,
            "scanner.json.tags.children",
        ),
    ] {
        let Some(raw) = raw else { continue };
        for (name, value) in crate::compile::ordered_members(raw).map_err(|e| error(path, e))? {
            let map = Map::from_iter([("next".to_owned(), value)]);
            table.push((name.as_bytes().into(), strings(&map, "next", path)?));
        }
    }
    Ok(())
}

fn parse_pattern_primitive(
    ctx: &TokenCtx<'_>,
    kind: &str,
    obj: &Object,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    allowed.push("pattern");
    let (tables, start) = automaton(text(obj, "pattern", path)?, ctx.budget, path)?;
    if kind != "indented" {
        return Ok(Primitive::Pattern { tables, start });
    }
    allowed.push("repeat_boundary");
    let repeat_boundary = byte(obj, "repeat_boundary", path)?;
    if repeat_boundary.is_some_and(|byte| byte.is_ascii_whitespace()) {
        return Err(error(path, "repeat_boundary must be a nonblank byte"));
    }
    Ok(Primitive::Indented {
        tables,
        start,
        repeat_boundary,
    })
}

fn parse_balanced_primitive(
    obj: &Object,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    allowed.extend(["prefixes", "pairs", "stops", "escape", "trim"]);
    let prefixes = strings(obj, "prefixes", path)?;
    let pairs = bytes(obj, "pairs", "", path)?;
    if prefixes.is_empty() || pairs.len() % 2 != 0 {
        return Err(error(path, "prefixes and paired delimiters required"));
    }
    let trim = match obj.get("trim") {
        None => None,
        Some(_) => Some(bytes(obj, "trim", "", path)?),
    };
    Ok(Primitive::Balanced {
        prefixes,
        pairs,
        stops: bytes(obj, "stops", "", path)?,
        escape: byte(obj, "escape", path)?,
        trim,
    })
}

fn parse_until_primitive(
    ctx: &TokenCtx<'_>,
    obj: &Object,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    allowed.extend([
        "prefix",
        "prefixes",
        "stops",
        "escape",
        "empty",
        "newline_requires_content",
        "require_stop",
        "eof_external",
    ]);
    let stops = strings(obj, "stops", path)?;
    if stops.is_empty() || stops.iter().any(|s| s.is_empty()) {
        return Err(error(path, "nonempty stops required"));
    }
    if obj.contains_key("prefix") && obj.contains_key("prefixes") {
        return Err(error(path, "prefix and prefixes are exclusive"));
    }
    let prefixes = if obj.contains_key("prefixes") {
        strings(obj, "prefixes", path)?
    } else {
        vec![bytes(obj, "prefix", "", path)?]
    };
    if prefixes.is_empty() {
        return Err(error(
            path,
            "at least one prefix required (empty is allowed)",
        ));
    }
    let eof = if obj.contains_key("eof_external") {
        let name = text(obj, "eof_external", path)?;
        let index = ctx
            .grammar
            .externals
            .iter()
            .position(|e| &*e.name == name)
            .ok_or_else(|| error(path, "eof_external: unknown external"))?;
        let id = u16::try_from(index).map_err(|e| error(path, e))?;
        let symbol = ctx
            .vocab
            .id(Sym::external(id))
            .ok_or_else(|| error(path, "external missing public vocabulary id"))?;
        Some((index, symbol))
    } else {
        None
    };
    let require_stop = boolean(obj, "require_stop", false, path)?;
    if require_stop && eof.is_some() {
        return Err(error(path, "require_stop and eof_external are exclusive"));
    }
    Ok(Primitive::Until {
        mask: super::lexical::first_bytes(&stops),
        prefixes,
        stops,
        escape: byte(obj, "escape", path)?,
        empty: boolean(obj, "empty", false, path)?,
        newline_content: boolean(obj, "newline_requires_content", false, path)?,
        require_stop,
        eof,
    })
}

fn parse_terminator_primitive(
    obj: &Object,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    allowed.extend([
        "closers",
        "continuation",
        "continuation_prefixes",
        "continuation_words",
        "newline_exceptions",
        "comments",
        "same_line_comments",
        "comment_newline_ends",
        "hold_comments",
    ]);
    Ok(Primitive::Terminator {
        closers: bytes(obj, "closers", "", path)?,
        continuation: bytes(obj, "continuation", "", path)?,
        prefixes: strings(obj, "continuation_prefixes", path)?,
        words: strings(obj, "continuation_words", path)?,
        exceptions: strings(obj, "newline_exceptions", path)?,
        comments: comment_pairs(obj, "comments", path)?,
        same_line: comment_pairs(obj, "same_line_comments", path)?,
        interior_newline: boolean(obj, "comment_newline_ends", false, path)?,
        hold_comments: comment_pairs(obj, "hold_comments", path)?,
    })
}

fn parse_scoped_primitive(
    kind: &str,
    obj: &Object,
    config: &ScannerConfig,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    match kind {
        "region" => {
            allowed.extend(["group", "phase"]);
            let group = integer(obj, "group", 0, path)?;
            if usize::from(group) >= config.regions.len() {
                return Err(error(path, "unknown region"));
            }
            Ok(Primitive::Region {
                group,
                phase: match text(obj, "phase", path)? {
                    "empty_open" => Phase::EmptyOpen,
                    "empty_boundary" => Phase::EmptyBoundary,
                    _ => phase(obj, path)?,
                },
            })
        }
        "heredoc" => {
            allowed.extend(["group", "phase"]);
            let group = integer(obj, "group", 0, path)?;
            if usize::from(group) >= config.heredocs.len() {
                return Err(error(path, "unknown heredoc group"));
            }
            let phase = choice(obj, "phase", None, HeredocPhase::ALL, path)?;
            Ok(Primitive::Heredoc { group, phase })
        }
        "block" => {
            allowed.extend(["phase", "markers", "indicators"]);
            let phase = choice(obj, "phase", None, BlockPhase::ALL, path)?;
            if (phase == BlockPhase::Open) != obj.contains_key("indicators") {
                return Err(error(
                    path,
                    "indicators belong to (and are required by) phase open",
                ));
            }
            Ok(Primitive::Block {
                phase,
                indicators: bytes(obj, "indicators", "", path)?,
                markers: bytes(obj, "markers", "", path)?,
            })
        }
        "delimiter" => {
            allowed.extend(["group", "phase"]);
            let group = integer(obj, "group", 0, path)?;
            if usize::from(group) >= config.delimiters.len() {
                return Err(error(path, "unknown delimiter group"));
            }
            let phase = match text(obj, "phase", path)? {
                "whole" => Phase::Whole,
                _ => phase(obj, path)?,
            };
            if phase == Phase::Escape {
                return Err(error(path, "delimiter has no escape phase"));
            }
            Ok(Primitive::Delimiter { group, phase })
        }
        "quoted" => {
            allowed.push("phase");
            if config.quotes.prefixes.is_empty() {
                return Err(error(path, "quotes configuration required"));
            }
            Ok(Primitive::Quoted {
                phase: phase(obj, path)?,
            })
        }
        "layout" => {
            allowed.extend(["action", "same_column"]);
            let action = choice(obj, "action", None, LayoutAction::ALL, path)?;
            let same_column = boolean(obj, "same_column", false, path)?;
            if same_column && !matches!(action, LayoutAction::Dedent | LayoutAction::DedentEof) {
                return Err(error(path, "same_column needs a dedent action"));
            }
            Ok(Primitive::Layout {
                action,
                same_column,
            })
        }
        "tag" => {
            allowed.extend(["action", "names"]);
            if config.tags.open.is_empty() {
                return Err(error(path, "tags configuration required"));
            }
            Ok(Primitive::Tag {
                action: choice(obj, "action", None, TagAction::ALL, path)?,
                names: strings(obj, "names", path)?,
            })
        }
        other => Err(error(path, format!("unknown primitive {other}"))),
    }
}

fn parse_lexical_primitive(
    kind: &str,
    obj: &Object,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    match kind {
        "literal" => {
            allowed.extend(["text", "word", "stack", "suppress_newline", "cross_newline"]);
            let text: super::model::SmallBytes = text(obj, "text", path)?.as_bytes().into();
            if text.is_empty() {
                return Err(error(path, "literal cannot be empty; use start"));
            }
            Ok(Primitive::Literal {
                text,
                stack: choice(obj, "stack", Some(StackOp::None), StackOp::ALL, path)?,
                word: boolean(obj, "word", false, path)?,
                suppress: boolean(obj, "suppress_newline", true, path)?,
                newline: boolean(obj, "cross_newline", true, path)?,
            })
        }
        "line_end" => {
            allowed.extend(["eof", "suppress", "join", "consume"]);
            Ok(Primitive::LineEnd {
                eof: boolean(obj, "eof", false, path)?,
                consume: boolean(obj, "consume", true, path)?,
                suppress: boolean(obj, "suppress", false, path)?,
                join: bytes(obj, "join", "", path)?,
            })
        }
        "boundary" => {
            allowed.extend(["following", "unicode"]);
            Ok(Primitive::Boundary {
                following: bytes(obj, "following", "", path)?,
                unicode: boolean(obj, "unicode", true, path)?,
            })
        }
        "quote_run" => {
            allowed.extend(["quote", "length", "end", "extra"]);
            let quote = byte(obj, "quote", path)?.ok_or_else(|| error(path, "quote required"))?;
            let length =
                u8::try_from(integer(obj, "length", 3, path)?).map_err(|e| error(path, e))?;
            if length == 0 {
                return Err(error(path, "length must be positive"));
            }
            Ok(Primitive::QuoteRun {
                quote,
                length,
                end: boolean(obj, "end", false, path)?,
                extra: u8::try_from(integer(obj, "extra", 0, path)?).map_err(|e| error(path, e))?,
            })
        }
        other => Err(error(path, format!("unknown primitive {other}"))),
    }
}

fn parse_primitive(
    ctx: &TokenCtx<'_>,
    external: usize,
    kind: &str,
    obj: &Object,
    config: &mut ScannerConfig,
    allowed: &mut Vec<&'static str>,
    path: &str,
) -> Result<Primitive> {
    match kind {
        "never" => {
            allowed.push("sentinel");
            if boolean(obj, "sentinel", false, path)? && config.sentinel.replace(external).is_some()
            {
                return Err(error(path, "multiple error sentinels"));
            }
            Ok(Primitive::Never)
        }
        "internal" => {
            if ctx.grammar.externals[external].internal.is_none() {
                return Err(error(
                    path,
                    "internal fallback requires a grammar token rule",
                ));
            }
            // Overlapping internal rules already specify this token's lexer.
            // This external remains a valid-token context flag, not a stub.
            Ok(Primitive::Never)
        }
        "pattern" | "indented" => parse_pattern_primitive(ctx, kind, obj, allowed, path),
        "balanced" => parse_balanced_primitive(obj, allowed, path),
        "eof" => Ok(Primitive::Eof),
        "eof_exhausted" => Ok(Primitive::EofExhausted),
        "adjacent" => Ok(Primitive::Adjacent),
        "start" => Ok(Primitive::Start),
        "region" | "heredoc" | "block" | "delimiter" | "quoted" | "layout" | "tag" => {
            parse_scoped_primitive(kind, obj, config, allowed, path)
        }
        "literal" | "line_end" | "boundary" | "quote_run" => {
            parse_lexical_primitive(kind, obj, allowed, path)
        }
        "until" => parse_until_primitive(ctx, obj, allowed, path),
        "terminator" => parse_terminator_primitive(obj, allowed, path),
        other => Err(error(path, format!("unknown primitive {other}"))),
    }
}

fn parse_token_entry(
    ctx: &TokenCtx<'_>,
    index: usize,
    value: &Value,
    config: &mut ScannerConfig,
) -> Result<usize> {
    ctx.budget.work("scan", ctx.grammar.externals.len() + 1)?;
    let path = format!("scanner.json.tokens[{index}]");
    let obj = object(value, &path)?;
    let name = text(obj, "external", &path)?;
    let path = format!("{path} ({name})");
    let external = ctx
        .grammar
        .externals
        .iter()
        .position(|e| &*e.name == name)
        .ok_or_else(|| error(&path, "unknown external"))?;
    let sym_index = u16::try_from(external).map_err(|e| error(&path, e))?;
    let symbol = ctx
        .vocab
        .id(Sym::external(sym_index))
        .ok_or_else(|| error(&path, "external missing public vocabulary id"))?;
    let skip = choice(
        obj,
        "skip",
        Some(Skip::None),
        &[
            (Skip::None, "none"),
            (Skip::Horizontal, "horizontal"),
            (Skip::Space, "space"),
            (Skip::Joined, "joined"),
        ],
        &path,
    )?;
    let kind = text(obj, "primitive", &path)?;
    let mut allowed = vec![
        "external",
        "primitive",
        "skip",
        "guard",
        "context",
        "recovery",
        "lead",
        "refuse",
        "hold",
        "clear_hold",
        "trim_break",
        "peek",
    ];
    let lead = optional_automaton(obj, "lead", ctx.budget, &path)?;
    let refuse = optional_automaton(obj, "refuse", ctx.budget, &path)?;
    let primitive = parse_primitive(ctx, external, kind, obj, config, &mut allowed, &path)?;
    keys(obj, &allowed, &path)?;
    let peek = boolean(obj, "peek", false, &path)?;
    if peek && lead.is_some() {
        return Err(error(
            &path,
            "peek cannot combine with lead: the lead consumes bytes before the token",
        ));
    }
    let context = parse_context(obj, &path)?;
    let recovery = boolean(obj, "recovery", false, &path)?;
    let guard = parse_guard(obj, ctx.grammar, &path, ctx.budget)?;
    if context.recovery_from_caller && (!recovery || guard.present.is_empty()) {
        return Err(error(
            &path,
            "caller recovery requires recovery and if_valid",
        ));
    }
    config.unconditional |= context.unconditional;
    config.receiver_recovery |= context.recovery_from_caller;
    let arm_hold = boolean(obj, "hold", false, &path)?;
    let clear_hold = boolean(obj, "clear_hold", false, &path)?;
    if arm_hold && clear_hold {
        return Err(error(&path, "hold cannot combine with clear_hold"));
    }
    let hold = if arm_hold {
        HoldAction::Arm
    } else if clear_hold {
        HoldAction::Clear
    } else {
        HoldAction::Keep
    };
    config.entries.push(Entry {
        external,
        symbol,
        skip,
        guard,
        context,
        primitive,
        recovery,
        lead,
        refuse,
        hold,
        trim_break: boolean(obj, "trim_break", false, &path)?,
        // The row's skip only looks ahead (see `borrow`).
        peek,
    });
    Ok(external)
}

fn parse_tokens(
    root: &Object,
    grammar: &PreparedGrammar,
    vocab: &Vocab,
    config: &mut ScannerConfig,
    budget: &Budget,
) -> Result<()> {
    let tokens = root
        .get("tokens")
        .and_then(Value::as_array)
        .ok_or_else(|| error("scanner.json.tokens", "expected array"))?;
    budget.alloc("scan", grammar.externals.len(), 1)?;
    budget.cells("scan", tokens.len())?;
    let mut covered = vec![false; grammar.externals.len()];
    let ctx = TokenCtx {
        grammar,
        vocab,
        budget,
    };
    for (index, value) in tokens.iter().enumerate() {
        // Repeated rows for one external are alternative recognizers, tried
        // in order like every other row (bash `regex` stops differ by context).
        let external = parse_token_entry(&ctx, index, value, config)?;
        covered[external] = true;
    }
    for (i, external) in grammar.externals.iter().enumerate() {
        if !covered[i] {
            return Err(error(
                "scanner.json",
                format!("external {} has no configured primitive", external.name),
            ));
        }
    }
    Ok(())
}

pub(super) fn configure(
    grammar: &PreparedGrammar,
    vocab: &Vocab,
    data: Option<&str>,
    budget: &Budget,
) -> Result<ScannerConfig> {
    budget.work("scan", 1)?;
    let Some(data) = data else {
        if let Some(external) = grammar.externals.first() {
            return Err(error(
                "scanner.json",
                format!("external {} has no configured primitive", external.name),
            ));
        }
        return Ok(ScannerConfig::default());
    };
    budget.input("scan", data.len())?;
    budget.json_depth("scan", data)?;
    // This linear envelope includes JSON metadata, scanner values, owned byte
    // strings and bounded schema-helper scans; regex tables pay separately.
    budget.alloc("scan", data.len(), 64)?;
    budget.work(
        "scan",
        data.len()
            .saturating_mul(grammar.externals.len().saturating_add(64)),
    )?;
    let (fields, [tags]) =
        crate::compile::split_json_object(data, ["tags"]).map_err(|e| error("scanner.json", e))?;
    budget.check("scan")?;
    let root = &fields;
    let mut config = parse_root_config(root)?;
    parse_delimiters(root, &mut config, budget)?;
    parse_families(root, &mut config, budget)?;
    budget.check("scan")?;
    parse_quotes(root, &mut config)?;
    parse_tags(tags, &mut config)?;
    parse_tokens(root, grammar, vocab, &mut config, budget)?;
    budget.check("scan")?;
    Ok(config)
}

/// The cursor-anchored automaton for `source`; a resource refusal keeps its kind.
fn anchored(source: &str, budget: &Budget, path: &str) -> Result<crate::lexer::regex::Regex> {
    let source = format!("\\A(?:{source})");
    let result = crate::lexgen::regex::compile_with_budget(&source, budget, true);
    budget.check("scan")?;
    result.map_err(|e| CompileError {
        kind: e.kind,
        ..error(path, e.detail)
    })
}

/// The cursor-anchored tables and start state for `source`.
fn automaton(source: &str, budget: &Budget, path: &str) -> Result<(crate::lexer::LexTables, u32)> {
    let regex = anchored(source, budget, path)?;
    let start = regex
        .branches
        .first()
        .ok_or_else(|| error(path, "empty pattern automaton"))?
        .start;
    Ok((regex.tables, start))
}

/// Bytes a one-byte pattern accepts, as a 32-byte membership bitmap.
fn byte_class(pattern: &str, budget: &Budget, path: &str) -> Result<super::model::SmallBytes> {
    let regex = anchored(pattern, budget, path)?;
    let start = regex
        .branches
        .first()
        .ok_or_else(|| error(path, "empty capture class"))?
        .start;
    let tables = &regex.tables;
    let mut set = vec![0u8; 32];
    for b in 0..=255u8 {
        let class = tables.byte_class(b);
        let node = tables.transition(start, class).0;
        if node != crate::lexer::DEAD && tables.accept(node).is_some() {
            set[usize::from(b >> 3)] |= 1 << (b & 7);
        }
    }
    Ok(set.into())
}

fn parse_context(obj: &Object, path: &str) -> Result<Context> {
    let Some(value) = obj.get("context") else {
        return Ok(Context::default());
    };
    let obj = object(value, path)?;
    keys(
        obj,
        &[
            "position",
            "stack",
            "separator",
            "terminator",
            "pending_heredoc",
            "unconditional",
            "recovery_from_caller",
        ],
        path,
    )?;
    let default_position = if !obj.is_empty()
        && obj
            .keys()
            .all(|key| matches!(key.as_str(), "pending_heredoc" | "recovery_from_caller"))
    {
        Position::Unchecked
    } else {
        Position::Any
    };
    Ok(Context {
        position: choice(obj, "position", Some(default_position), Position::ALL, path)?,
        stack: choice(
            obj,
            "stack",
            Some(StackOp::None),
            &[
                (StackOp::None, "none"),
                (StackOp::Push, "push"),
                (StackOp::Pop, "pop"),
            ],
            path,
        )?,
        separator: boolean(obj, "separator", false, path)?,
        terminator: boolean(obj, "terminator", false, path)?,
        unconditional: boolean(obj, "unconditional", false, path)?,
        recovery_from_caller: boolean(obj, "recovery_from_caller", false, path)?,
        pending_heredoc: obj
            .contains_key("pending_heredoc")
            .then(|| boolean(obj, "pending_heredoc", false, path))
            .transpose()?,
    })
}
/// `root[key]` as objects, each with its `scanner.json.key[index]` path.
fn rows<'a>(root: &'a Object, key: &str) -> Result<Vec<(String, &'a Object)>> {
    let Some(value) = root.get(key) else {
        return Ok(Vec::new());
    };
    let path = format!("scanner.json.{key}");
    value
        .as_array()
        .ok_or_else(|| error(&path, "expected array"))?
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let path = format!("{path}[{index}]");
            object(value, &path).map(|obj| (path, obj))
        })
        .collect()
}

#[allow(clippy::too_many_lines)]
fn parse_families(root: &Object, config: &mut ScannerConfig, budget: &Budget) -> Result<()> {
    for (path, obj) in rows(root, "regions")? {
        let path = path.as_str();
        keys(
            obj,
            &[
                "prefixes",
                "quotes",
                "pairs",
                "raw",
                "words",
                "stops",
                "escape",
                "suffix",
                "reject",
                "eof_fails",
            ],
            path,
        )?;
        let prefixes = strings(obj, "prefixes", path)?;
        if prefixes.is_empty() {
            return Err(error(path, "prefixes required"));
        }
        let pairs = bytes(obj, "pairs", "", path)?;
        if pairs.len() % 2 != 0 {
            return Err(error(path, "pairs must have even length"));
        }
        config.regions.push(Region {
            prefixes,
            pairs,
            quotes: bytes(obj, "quotes", "", path)?,
            raw: bytes(obj, "raw", "", path)?,
            words: bytes(obj, "words", "", path)?,
            stops: strings(obj, "stops", path)?,
            escape: byte(obj, "escape", path)?,
            suffix: bytes(obj, "suffix", "", path)?,
            reject: bytes(obj, "reject", "", path)?,
            eof_fails: boolean(obj, "eof_fails", false, path)?,
        });
    }
    for (path, obj) in rows(root, "heredocs")? {
        let path = path.as_str();
        keys(
            obj,
            &[
                "prefixes",
                "quotes",
                "raw_quotes",
                "modifiers",
                "indent",
                "stops",
                "escape",
                "skip_break",
                "trim_break",
                "end_follow",
                "end_at_label",
                "end_eof",
                "name_class",
                "empty_name",
                "end_owns_indent",
                "escape_in_content",
                "literal_indent_stops",
                "content_at_eof",
            ],
            path,
        )?;
        let prefixes = strings(obj, "prefixes", path)?;
        if prefixes.is_empty() {
            return Err(error(path, "prefixes required"));
        }
        let indent = choice(
            obj,
            "indent",
            Some(0),
            &[
                (0, "none"),
                (1, "tabs"),
                (2, "space"),
                (3, "posix_space_no_lf"),
            ],
            path,
        )?;
        let modifiers = bytes(obj, "modifiers", "", path)?;
        if modifiers.len() % 2 != 0
            || modifiers
                .as_chunks::<2>()
                .0
                .iter()
                .any(|p| !matches!(p[1], b'0'..=b'3'))
        {
            return Err(error(
                path,
                "modifiers must pair a byte with indentation policy 0/1/2/3",
            ));
        }
        config.heredocs.push(Heredoc {
            prefixes,
            indent,
            quotes: bytes(obj, "quotes", "", path)?,
            raw_quotes: bytes(obj, "raw_quotes", "", path)?,
            empty_name: boolean(obj, "empty_name", false, path)?,
            name_class: if obj.contains_key("name_class") {
                byte_class(text(obj, "name_class", path)?, budget, path)?
            } else {
                super::model::SmallBytes::default()
            },
            modifiers,
            stops: strings(obj, "stops", path)?,
            escape: byte(obj, "escape", path)?,
            skip_break: boolean(obj, "skip_break", false, path)?,
            trim_break: boolean(obj, "trim_break", false, path)?,
            end_follow: bytes(obj, "end_follow", "\r\n", path)?,
            end_at_label: boolean(obj, "end_at_label", false, path)?,
            end_eof: boolean(obj, "end_eof", true, path)?,
            end_indent: boolean(obj, "end_owns_indent", false, path)?,
            escape_text: boolean(obj, "escape_in_content", false, path)?,
            literal_indent_stops: boolean(obj, "literal_indent_stops", false, path)?,
            content_at_eof: boolean(obj, "content_at_eof", false, path)?,
        });
    }
    Ok(())
}
