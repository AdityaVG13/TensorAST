//! Child of scan/mod.rs: scanner implementation details stay private.
mod context;

use super::{
    BlockPhase, Context, Delimiter, Entry, Guard, Heredoc, HeredocPhase, HoldAction,
    LayoutAction, LineBoundary, Lookahead, Phase, Position, Primitive, Quotes, Region,
    ScannerConfig, Skip, StackOp, TagAction, Tags, model::SmallBytes,
};
#[cfg(feature = "compiler")]
use crate::langfile::wire::Writer;
use crate::langfile::{Result, compact::Bytes, lexer as lex_file, require, wire::Reader};

#[cfg(feature = "compiler")]
fn strings(w: &mut Writer, values: &[SmallBytes]) {
    w.list(values, |w, value| w.bytes(value));
}
fn read_strings(r: &mut Reader<'_>) -> Result<Vec<SmallBytes>> {
    r.list(8, |r| Ok(r.bytes()?.into()))
}
#[cfg(feature = "compiler")]
fn byte(w: &mut Writer, value: Option<u8>) {
    w.u16(value.map_or(256, u16::from));
}
fn read_byte(r: &mut Reader<'_>) -> Result<Option<u8>> {
    match r.u16()? {
        256 => Ok(None),
        n => u8::try_from(n)
            .map(Some)
            .map_err(|_| r.error("invalid optional scanner byte")),
    }
}
#[cfg(feature = "compiler")]
fn phase(w: &mut Writer, value: Phase) {
    w.u8(match value {
        Phase::Open => 0,
        Phase::Content => 1,
        Phase::Close => 2,
        Phase::Escape => 3,
        Phase::Whole => 4,
        Phase::EmptyOpen => 5,
        Phase::EmptyBoundary => 6,
    });
}
fn read_mode<T>(
    r: &mut Reader<'_>,
    from_wire: fn(u8) -> Option<T>,
    what: &'static str,
) -> Result<T> {
    let byte = r.u8()?;
    from_wire(byte).ok_or_else(|| r.error(what))
}
fn read_phase(r: &mut Reader<'_>) -> Result<Phase> {
    read_phase_in(r, false)
}
fn read_phase_in(r: &mut Reader<'_>, region: bool) -> Result<Phase> {
    match r.u8()? {
        0 => Ok(Phase::Open),
        1 => Ok(Phase::Content),
        2 => Ok(Phase::Close),
        3 => Ok(Phase::Escape),
        4 => Ok(Phase::Whole),
        5 if region => Ok(Phase::EmptyOpen),
        6 if region => Ok(Phase::EmptyBoundary),
        _ => Err(r.error("invalid scanner phase")),
    }
}

#[cfg(feature = "compiler")]
#[allow(clippy::too_many_lines)]
pub(crate) fn encode(c: &ScannerConfig) -> Vec<u8> {
    let mut w = Writer::new();
    w.bool(c.longest);
    // Formerly zero padding: files without a continuation byte are unchanged.
    w.u8(c.layout_continuation);
    w.u16(c.tab);
    // Former padding: unknown checkpoint flags are rejected by older readers.
    w.u32(u32::from(c.neutral_checkpoint) | (u32::from(c.missing_stateless) << 1));
    w.u64(c.sentinel.map_or(u64::MAX, |n| n as u64));
    w.bytes(&c.layout_comment);
    w.list(&c.delimiters, |w, d| {
        strings(w, &d.prefixes);
        strings(w, &d.tails);
        byte(w, d.marker);
        w.bytes(&d.capture);
        w.u16(d.capture_max);
        w.bool(d.empty);
        w.list(&d.pairs, |w, &(a, b)| {
            w.u8(a);
            w.u8(b);
        });
        byte(w, d.escape);
        w.u8(delimiter_flags(d));
        w.u16(d.max);
        w.list(&d.skips, |w, &g| w.u16(g));
        // Flag bits 4-6 (clear in older files): lead, word, escape_unit follow.
        for (tables, start) in d.lead.iter().chain(&d.word).chain(&d.escape_unit) {
            write_pattern(w, 13, tables, *start);
        }
    });
    w.list(&c.regions, |w, region| {
        strings(w, &region.prefixes);
        w.bytes(&region.quotes);
        w.bytes(&region.pairs);
        w.bytes(&region.raw);
        w.bytes(&region.words);
        strings(w, &region.stops);
        byte(w, region.escape);
        w.bytes(&region.suffix);
        w.bytes(&region.reject);
        w.bool(region.eof_fails);
    });
    w.list(&c.heredocs, |w, heredoc| {
        strings(w, &heredoc.prefixes);
        w.bytes(&heredoc.quotes);
        w.bytes(&heredoc.raw_quotes);
        w.bytes(&heredoc.modifiers);
        w.u8(heredoc.indent);
        strings(w, &heredoc.stops);
        byte(w, heredoc.escape);
        w.bool(heredoc.skip_break);
        w.bool(heredoc.trim_break);
        w.bytes(&heredoc.end_follow);
        // Bits 1 (`end_indent`) and 2 (`escape_text`) are clear in older files.
        w.u8(u8::from(heredoc.end_eof)
            | u8::from(heredoc.end_indent) << 1
            | u8::from(heredoc.escape_text) << 2
            | u8::from(heredoc.empty_name) << 3
            | u8::from(!heredoc.name_class.is_empty()) << 4
            | u8::from(heredoc.literal_indent_stops) << 5
            | u8::from(heredoc.content_at_eof) << 6
            | u8::from(heredoc.end_at_label) << 7);
        if !heredoc.name_class.is_empty() {
            w.bytes(&heredoc.name_class);
        }
    });
    strings(&mut w, &c.quotes.prefixes);
    w.bytes(&c.quotes.raw);
    w.bytes(&c.quotes.interpolate);
    w.bytes(&c.quotes.quotes);
    // Formerly a bool: bit 0 = some quote triples, bit 1 (clear in older files)
    // = byte-string sets follow, bit 2 (clear in older files) = the tripling
    // bytes follow because they are a strict subset of the quotes.
    let narrow = !c.quotes.bytes.is_empty() || !c.quotes.bytes_plain.is_empty();
    let subset = !c.quotes.triple.is_empty() && c.quotes.triple != c.quotes.quotes;
    w.u8(u8::from(!c.quotes.triple.is_empty()) | u8::from(narrow) << 1 | u8::from(subset) << 2);
    byte(&mut w, c.quotes.escape);
    w.bytes(&c.quotes.braces);
    if narrow {
        w.bytes(&c.quotes.bytes);
        w.bytes(&c.quotes.bytes_plain);
    }
    if subset {
        w.bytes(&c.quotes.triple);
    }
    strings(&mut w, &c.tags.void);
    write_relations(&mut w, &c.tags.implicit);
    write_relations(&mut w, &c.tags.children);
    w.bytes(&c.tags.open);
    w.bytes(&c.tags.close);
    w.bytes(&c.tags.self_close);
    w.bytes(&c.tags.name);
    w.list(&c.entries, |w, e| {
        w.u64(e.external as u64);
        w.u16(e.symbol);
        // Byte 2: skip kind, bit 2 = `Entry::peek`, bit 3 = `HoldAction::Clear`
        // (both clear in older files).
        w.u8(
            match e.skip {
                Skip::None => 0,
                Skip::Horizontal => 1,
                Skip::Space => 2,
                Skip::Joined => 3,
            } | u8::from(e.peek) << 2
                | u8::from(e.hold == HoldAction::Clear) << 3,
        );
        w.u8(entry_flags(e));
        context::write(w, e.context, e.guard.line_boundary.as_ref());
        write_primitive(w, &e.primitive);
        let g = &e.guard;
        strings(w, &g.reject);
        strings(w, &g.allow);
        strings(w, &g.follow);
        w.list(&g.adjacent, |w, &n| w.u64(n as u64));
        w.list(&g.absent, |w, &n| w.u64(n as u64));
        w.bool(g.lookahead.is_some());
        if let Some(a) = &g.lookahead {
            w.bytes(&a.when);
            strings(w, &a.unless);
            w.bytes(&a.stops);
            w.bytes(&a.accept);
            w.bool(a.eof);
            // Flag bit 2 (older files: clear, no nest).
            if !a.nest.is_empty() {
                w.bytes(&a.nest);
            }
            if a.extended() {
                w.u16(a.indent);
                strings(w, &a.stop_prefixes);
                strings(w, &a.accept_prefixes);
            }
        }
        // Lead/refuse are written as pattern primitives; flag bit 3 (older
        // files: clear, no refusal pattern).
        for (tables, start) in e.lead.iter().chain(&e.refuse) {
            write_pattern(w, 13, tables, *start);
        }
        // Flag bit 5 (older files: clear, no `if_valid`).
        if !g.present.is_empty() {
            w.list(&g.present, |w, &n| w.u64(n as u64));
        }
    });
    w.finish()
}

#[cfg(feature = "compiler")]
fn write_relations(w: &mut Writer, rows: &[super::Relation]) {
    w.list(rows, |w, (name, next)| {
        w.bytes(name);
        strings(w, next);
    });
}
fn read_relations(r: &mut Reader<'_>) -> Result<Vec<super::Relation>> {
    r.list(16, |r| Ok((r.bytes()?.into(), read_strings(r)?)))
}

#[cfg(feature = "compiler")]
fn write_pattern(w: &mut Writer, tag: u32, tables: &crate::lexer::LexTables, start: u32) {
    w.u32(tag);
    w.u32(start);
    w.bytes(&lex_file::encode(tables));
}

#[cfg(feature = "compiler")]
#[allow(clippy::too_many_lines)]
fn write_primitive(w: &mut Writer, p: &Primitive) {
    match p {
        Primitive::Pattern { tables, start } => write_pattern(w, 13, tables, *start),
        Primitive::Indented {
            tables,
            start,
            repeat_boundary,
        } => {
            let tag = if repeat_boundary.is_some() { 28 } else { 14 };
            write_pattern(w, tag, tables, *start);
            if let Some(boundary) = repeat_boundary {
                w.u8(*boundary);
            }
        }
        Primitive::Balanced {
            prefixes,
            pairs,
            stops,
            escape,
            trim,
        } => {
            // Tag 27 = counted pairs with a trim set; rows without stay 15.
            w.u32(if trim.is_some() { 27 } else { 15 });
            strings(w, prefixes);
            w.bytes(pairs);
            w.bytes(stops);
            byte(w, *escape);
            if let Some(trim) = trim {
                w.bytes(trim);
            }
        }
        Primitive::Eof => w.u32(16),
        Primitive::EofExhausted => w.u32(18),
        Primitive::Adjacent => w.u32(17),

        Primitive::Region { group, phase: p } => {
            w.u32(20);
            w.u16(*group);
            phase(w, *p);
        }
        Primitive::Heredoc { group, phase } => {
            w.u32(21);
            w.u16(*group);
            w.u8(phase.wire());
        }
        Primitive::Block {
            phase,
            markers,
            indicators,
        } => {
            w.u32(22);
            w.u8(phase.wire());
            w.bytes(markers);
            w.bytes(indicators);
        }
        Primitive::Never => w.u32(0),
        Primitive::Start => w.u32(1),
        Primitive::Literal {
            text,
            word,
            stack,
            suppress,
            newline,
        } => {
            w.u32(2);
            w.bytes(text);
            w.bool(*word);
            w.u8(stack.wire());
            w.bool(*suppress);
            w.bool(*newline);
        }
        Primitive::LineEnd {
            eof,
            suppress,
            join,
            consume,
        } => {
            w.u32(3);
            w.bool(*eof);
            w.bool(*suppress);
            w.bool(*consume);
            w.bytes(join);
        }
        Primitive::Boundary { following, unicode } => {
            w.u32(4);
            w.bytes(following);
            w.bool(*unicode);
        }
        Primitive::QuoteRun {
            quote,
            length,
            end,
            extra,
        } => {
            w.u32(5);
            w.u8(*quote);
            w.u8(*length);
            w.bool(*end);
            w.u8(*extra);
        }
        Primitive::Delimiter { group, phase: p } => {
            w.u32(6);
            w.u16(*group);
            phase(w, *p);
        }
        Primitive::Quoted { phase: p } => {
            w.u32(7);
            phase(w, *p);
        }
        Primitive::Layout {
            action,
            same_column,
        } => {
            w.u32(8);
            w.u8(action.wire());
            w.bool(*same_column);
        }
        Primitive::Tag { action, names } => {
            w.u32(9);
            w.u8(action.wire());
            strings(w, names);
        }

        Primitive::Until {
            prefixes,
            stops,
            escape,
            empty,
            newline_content,
            require_stop,
            eof,
            ..
        } => {
            // Tag 23 is tag 11 plus `require_stop`; tag 24 adds an EOF external.
            // Older language files keep reading.
            w.u32(match (eof, require_stop) {
                (Some(_), _) => 24,
                (None, true) => 23,
                (None, false) => 11,
            });
            strings(w, prefixes);
            strings(w, stops);
            byte(w, *escape);
            w.bool(*empty);
            w.bool(*newline_content);
            if let Some((external, symbol)) = eof {
                w.u64(*external as u64);
                w.u16(*symbol);
            }
        }
        Primitive::Terminator {
            closers,
            continuation,
            prefixes,
            words,
            exceptions,
            comments,
            same_line,
            interior_newline,
            hold_comments,
        } => {
            // Tag 25 is tag 12 plus same-line comments; tag 26 is tag 25 plus
            // hold comments. Older files keep reading.
            let held = !hold_comments.is_empty();
            let extended = held || !same_line.is_empty() || *interior_newline;
            w.u32(match (held, extended) {
                (true, _) => 26,
                (false, true) => 25,
                (false, false) => 12,
            });
            w.bytes(closers);
            w.bytes(continuation);
            strings(w, prefixes);
            strings(w, words);
            strings(w, exceptions);
            w.list(comments, |w, (open, close)| {
                w.bytes(open);
                w.bytes(close);
            });
            if extended {
                w.list(same_line, |w, (open, close)| {
                    w.bytes(open);
                    w.bytes(close);
                });
                w.bool(*interior_newline);
            }
            if held {
                w.list(hold_comments, |w, (open, close)| {
                    w.bytes(open);
                    w.bytes(close);
                });
            }
        }
    }
}

pub(crate) fn decode(mut r: Reader<'_>, storage: &Bytes) -> Result<ScannerConfig> {
    let longest = r.bool()?;
    let layout_continuation = r.u8()?;
    let tab = r.u16()?;
    let flags = r.u32()?;
    r.check(flags & !3 == 0, "invalid scanner checkpoint flags")?;
    let sentinel = match r.u64()? {
        u64::MAX => None,
        n => Some(usize::try_from(n).map_err(|_| r.error("scanner sentinel overflow"))?),
    };
    let layout_comment = r.bytes()?.into();
    let delimiters = decode_delimiters(&mut r, storage)?;
    let regions = decode_regions(&mut r)?;
    let heredocs = decode_heredocs(&mut r)?;
    let quotes = decode_quotes(&mut r)?;
    let tags = decode_tags(&mut r)?;
    let (entries, unconditional) = decode_entries(&mut r, storage)?;
    r.finish()?;
    let config = ScannerConfig {
        receiver_recovery: entries.iter().any(|e| e.context.recovery_from_caller),
        entries,
        delimiters,
        regions,
        heredocs,
        quotes,
        tags,
        longest,
        sentinel,
        tab,
        layout_comment,
        layout_continuation,
        neutral_checkpoint: flags & 1 != 0,
        missing_stateless: flags & 2 != 0,
        unconditional,
        starts: crate::derived::Derived::default(),
        modes: crate::derived::Derived::default(),
    };
    validate(&config)?;
    Ok(config)
}

fn read_opt_pattern(
    r: &mut Reader<'_>,
    storage: &Bytes,
    flags: u8,
    flag: u8,
    err: &'static str,
) -> Result<Option<(crate::lexer::LexTables, u32)>> {
    if flags & flag == 0 {
        return Ok(None);
    }
    match read_primitive(r, storage)? {
        Primitive::Pattern { tables, start } => Ok(Some((tables, start))),
        _ => Err(r.error(err)),
    }
}

fn decode_delimiters(r: &mut Reader<'_>, storage: &Bytes) -> Result<Vec<Delimiter>> {
    r.list(24, |r| {
        let prefixes = read_strings(r)?;
        let tails = read_strings(r)?;
        let marker = read_byte(r)?;
        let capture = r.bytes()?.into();
        let capture_max = r.u16()?;
        let empty = r.bool()?;
        let pairs = r.list(2, |r| Ok((r.u8()?, r.u8()?)))?;
        let escape = read_byte(r)?;
        let flags = r.u8()?;
        let max = r.u16()?;
        let skips = r.list(2, Reader::u16)?;
        let err = "invalid scanner delimiter pattern";
        let lead = read_opt_pattern(r, storage, flags, 16, err)?;
        let word = read_opt_pattern(r, storage, flags, 32, err)?;
        let escape_unit = read_opt_pattern(r, storage, flags, 64, err)?;
        Ok(Delimiter {
            prefixes,
            tails,
            marker,
            capture,
            capture_max,
            empty,
            pairs,
            escape,
            nested: flags & 1 != 0,
            eof: flags & 2 != 0,
            bare: flags & 4 != 0,
            peek: flags & 8 != 0,
            layout_comment: flags & 128 != 0,
            max,
            skips,
            lead,
            word,
            escape_unit,
        })
    })
}

fn decode_regions(r: &mut Reader<'_>) -> Result<Vec<Region>> {
    r.list(72, |r| {
        Ok(Region {
            prefixes: read_strings(r)?,
            quotes: r.bytes()?.into(),
            pairs: r.bytes()?.into(),
            raw: r.bytes()?.into(),
            words: r.bytes()?.into(),
            stops: read_strings(r)?,
            escape: read_byte(r)?,
            suffix: r.bytes()?.into(),
            reject: r.bytes()?.into(),
            eof_fails: r.bool()?,
        })
    })
}

fn decode_heredocs(r: &mut Reader<'_>) -> Result<Vec<Heredoc>> {
    r.list(64, |r| {
        let mut heredoc = Heredoc {
            prefixes: read_strings(r)?,
            quotes: r.bytes()?.into(),
            raw_quotes: r.bytes()?.into(),
            modifiers: r.bytes()?.into(),
            indent: r.u8()?,
            stops: read_strings(r)?,
            escape: read_byte(r)?,
            skip_break: r.bool()?,
            trim_break: r.bool()?,
            end_follow: r.bytes()?.into(),
            end_at_label: false,
            end_eof: false,
            end_indent: false,
            escape_text: false,
            name_class: SmallBytes::default(),
            empty_name: false,
            literal_indent_stops: false,
            content_at_eof: false,
        };
        let flags = r.u8()?;
        heredoc.end_eof = flags & 1 != 0;
        heredoc.end_indent = flags & 2 != 0;
        heredoc.escape_text = flags & 4 != 0;
        heredoc.empty_name = flags & 8 != 0;
        heredoc.literal_indent_stops = flags & 32 != 0;
        heredoc.content_at_eof = flags & 64 != 0;
        heredoc.end_at_label = flags & 128 != 0;
        if flags & 16 != 0 {
            let class = r.bytes()?;
            r.check(class.len() == 32, "invalid heredoc name class")?;
            heredoc.name_class = class.into();
        }
        Ok(heredoc)
    })
}

fn decode_quotes(r: &mut Reader<'_>) -> Result<Quotes> {
    let mut quotes = Quotes {
        prefixes: read_strings(r)?,
        raw: r.bytes()?.into(),
        interpolate: r.bytes()?.into(),
        quotes: r.bytes()?.into(),
        ..Quotes::default()
    };
    let quote_flags = r.u8()?;
    r.check(
        quote_flags & !7 == 0 && (quote_flags & 4 == 0 || quote_flags & 1 != 0),
        "invalid scanner quote flags",
    )?;
    if quote_flags & 1 != 0 {
        quotes.quotes.clone_into(&mut quotes.triple);
    }
    quotes.escape = read_byte(r)?;
    quotes.braces = r.bytes()?.into();
    if quote_flags & 2 != 0 {
        quotes.bytes = r.bytes()?.into();
        quotes.bytes_plain = r.bytes()?.into();
    }
    if quote_flags & 4 != 0 {
        quotes.triple = r.bytes()?.into();
    }
    Ok(quotes)
}

fn decode_tags(r: &mut Reader<'_>) -> Result<Tags> {
    Ok(Tags {
        void: read_strings(r)?,
        implicit: read_relations(r)?,
        children: read_relations(r)?,
        open: r.bytes()?.into(),
        close: r.bytes()?.into(),
        self_close: r.bytes()?.into(),
        name: r.bytes()?.into(),
    })
}

fn decode_entries(r: &mut Reader<'_>, storage: &Bytes) -> Result<(Vec<Entry>, bool)> {
    let mut unconditional = false;
    let entries = r.list(16, |r| {
        let entry = decode_entry(r, storage)?;
        unconditional |= entry.context.unconditional;
        Ok(entry)
    })?;
    Ok((entries, unconditional))
}

fn decode_entry(r: &mut Reader<'_>, storage: &Bytes) -> Result<Entry> {
    let external = r.usize()?;
    let symbol = r.u16()?;
    let byte = r.u8()?;
    r.check(byte & !15 == 0, "invalid scanner skip mode")?;
    let skip = match byte & 3 {
        0 => Skip::None,
        1 => Skip::Horizontal,
        2 => Skip::Space,
        _ => Skip::Joined,
    };
    // Bit 2 declares lookahead-only `peek`, bit 3 clears `ScanState::hold`;
    // older files leave both clear.
    let peek = byte & 4 != 0;
    let clear_hold = byte & 8 != 0;
    let flags = r.u8()?;
    let arm_hold = flags & 16 != 0;
    r.check(
        !(arm_hold && clear_hold),
        "scanner entry cannot both arm and clear hold",
    )?;

    let (context, line_boundary) = context::read(r)?;
    let primitive = read_primitive(r, storage)?;
    let reject = read_strings(r)?;
    let allow = read_strings(r)?;
    let follow = read_strings(r)?;
    let adjacent = r.list(8, Reader::usize)?;
    let absent = r.list(8, Reader::usize)?;
    let lookahead = decode_entry_lookahead(r, flags)?;
    let err = "invalid scanner lead pattern";
    let lead = read_opt_pattern(r, storage, flags, 2, err)?;
    let refuse = read_opt_pattern(r, storage, flags, 8, err)?;
    let present = if flags & 32 != 0 {
        r.list(8, Reader::usize)?
    } else {
        Vec::new()
    };
    Ok(Entry {
        external,
        symbol,
        skip,
        context,
        primitive,
        recovery: flags & 1 != 0,
        lead,
        refuse,
        hold: if arm_hold {
            HoldAction::Arm
        } else if clear_hold {
            HoldAction::Clear
        } else {
            HoldAction::Keep
        },
        trim_break: flags & 64 != 0,
        peek,
        guard: Guard {
            reject,
            allow,
            follow,
            adjacent,
            absent,
            present,
            lookahead,
            line_boundary,
            index: super::guard::Index::default(),
        },
    })
}

fn decode_entry_lookahead(r: &mut Reader<'_>, flags: u8) -> Result<Option<Lookahead>> {
    if !r.bool()? {
        r.check(
            flags & (4 | 128) == 0,
            "scanner lookahead flags without lookahead",
        )?;
        return Ok(None);
    }
    Ok(Some(Lookahead {
        when: r.bytes()?.into(),
        unless: read_strings(r)?,
        stops: r.bytes()?.into(),
        accept: r.bytes()?.into(),
        eof: r.bool()?,
        nest: if flags & 4 != 0 {
            r.bytes()?.into()
        } else {
            SmallBytes::default()
        },
        indent: if flags & 128 != 0 { r.u16()? } else { 0 },
        stop_prefixes: if flags & 128 != 0 {
            read_strings(r)?
        } else {
            Vec::new()
        },
        accept_prefixes: if flags & 128 != 0 {
            read_strings(r)?
        } else {
            Vec::new()
        },
    }))
}

#[allow(clippy::too_many_lines)]
fn read_primitive(r: &mut Reader<'_>, storage: &Bytes) -> Result<Primitive> {
    let tag = r.u32()?;
    Ok(match tag {
        13 | 14 | 28 => {
            let start = r.u32()?;
            let length = r.count(1)?;
            let offset = r.offset();
            let data = r.take(length)?;
            r.align()?;
            let nested = r.nested(data, offset);
            let tables = lex_file::decode_packed(nested, storage.clone())?;
            if tag == 13 {
                Primitive::Pattern { tables, start }
            } else {
                let repeat_boundary = if tag == 28 { Some(r.u8()?) } else { None };
                require(
                    repeat_boundary.is_none_or(|byte| !byte.is_ascii_whitespace()),
                    "invalid indented repeat boundary",
                )?;
                Primitive::Indented {
                    tables,
                    start,
                    repeat_boundary,
                }
            }
        }
        15 | 27 => Primitive::Balanced {
            prefixes: read_strings(r)?,
            pairs: r.bytes()?.into(),
            stops: r.bytes()?.into(),
            escape: read_byte(r)?,
            trim: if tag == 27 {
                Some(r.bytes()?.into())
            } else {
                None
            },
        },
        16 => Primitive::Eof,
        18 => Primitive::EofExhausted,
        17 => Primitive::Adjacent,

        20 => Primitive::Region {
            group: r.u16()?,
            phase: read_phase_in(r, true)?,
        },
        21 => Primitive::Heredoc {
            group: r.u16()?,
            phase: read_mode(r, HeredocPhase::from_wire, "invalid scanner heredoc phase")?,
        },
        22 => Primitive::Block {
            phase: read_mode(r, BlockPhase::from_wire, "invalid scanner block phase")?,
            markers: r.bytes()?.into(),
            indicators: r.bytes()?.into(),
        },
        0 => Primitive::Never,
        1 => Primitive::Start,
        2 => Primitive::Literal {
            text: r.bytes()?.into(),
            word: r.bool()?,
            stack: read_mode(r, StackOp::from_wire, "invalid literal scanner")?,
            suppress: r.bool()?,
            newline: r.bool()?,
        },
        3 => {
            let eof = r.bool()?;
            let suppress = r.bool()?;
            let consume = r.bool()?;
            Primitive::LineEnd {
                eof,
                suppress,
                consume,
                join: r.bytes()?.into(),
            }
        }
        4 => Primitive::Boundary {
            following: r.bytes()?.into(),
            unicode: r.bool()?,
        },
        5 => Primitive::QuoteRun {
            quote: r.u8()?,
            length: r.u8()?,
            end: r.bool()?,
            extra: r.u8()?,
        },
        6 => Primitive::Delimiter {
            group: r.u16()?,
            phase: read_phase(r)?,
        },
        7 => Primitive::Quoted {
            phase: read_phase(r)?,
        },
        8 => Primitive::Layout {
            action: read_mode(r, LayoutAction::from_wire, "invalid layout action")?,
            same_column: r.bool()?,
        },
        9 => Primitive::Tag {
            action: read_mode(r, TagAction::from_wire, "invalid tag action")?,
            names: read_strings(r)?,
        },

        11 | 23 | 24 => {
            let prefixes = read_strings(r)?;
            let stops = read_strings(r)?;
            Primitive::Until {
                mask: super::lexical::first_bytes(&stops),
                prefixes,
                stops,
                escape: read_byte(r)?,
                empty: r.bool()?,
                newline_content: r.bool()?,
                require_stop: tag == 23,
                eof: if tag == 24 {
                    Some((r.usize()?, r.u16()?))
                } else {
                    None
                },
            }
        }
        12 | 25 | 26 => Primitive::Terminator {
            closers: r.bytes()?.into(),
            continuation: r.bytes()?.into(),
            prefixes: read_strings(r)?,
            words: read_strings(r)?,
            exceptions: read_strings(r)?,
            comments: r.list(16, |r| Ok((r.bytes()?.into(), r.bytes()?.into())))?,
            same_line: if tag >= 25 {
                r.list(16, |r| Ok((r.bytes()?.into(), r.bytes()?.into())))?
            } else {
                Vec::new()
            },
            interior_newline: tag >= 25 && r.bool()?,
            hold_comments: if tag == 26 {
                r.list(16, |r| Ok((r.bytes()?.into(), r.bytes()?.into())))?
            } else {
                Vec::new()
            },
        },
        _ => return Err(r.error("invalid scanner primitive tag")),
    })
}

pub(crate) fn feed_identity(c: &ScannerConfig, h: &mut crate::langfile::IdentityHasher) {
    h.flag(c.longest);
    h.u16le(c.tab);
    h.u64le(c.sentinel.map_or(u64::MAX, |n| u64::try_from(n).unwrap_or(u64::MAX)));
    h.blob(&c.layout_comment);
    feed_delimiters(&c.delimiters, h);
    feed_regions(&c.regions, h);
    feed_heredocs(&c.heredocs, h);
    feed_quotes(&c.quotes, h);
    feed_tags(&c.tags, h);
    h.usizele(c.entries.len());
    for e in &c.entries {
        feed_entry(e, h);
    }
    // Configurations without a continuation byte hash exactly as before.
    if c.layout_continuation != 0 {
        h.byte(0xc0);
        h.byte(c.layout_continuation);
    }
    // Keep the historical prepared identity when this flag is false.
    if c.missing_stateless {
        h.byte(0xc1);
    }
    if c.neutral_checkpoint {
        h.byte(0xc2);
    }
}

fn feed_strings(h: &mut crate::langfile::IdentityHasher, values: &[SmallBytes]) {
    h.usizele(values.len());
    for v in values {
        h.blob(v);
    }
}

fn feed_opt_byte(h: &mut crate::langfile::IdentityHasher, v: Option<u8>) {
    h.u16le(v.map_or(256, u16::from));
}

fn feed_phase(h: &mut crate::langfile::IdentityHasher, v: Phase) {
    h.byte(match v {
        Phase::Open => 0,
        Phase::Content => 1,
        Phase::Close => 2,
        Phase::Escape => 3,
        Phase::Whole => 4,
        Phase::EmptyOpen => 5,
        Phase::EmptyBoundary => 6,
    });
}

fn feed_pattern(
    h: &mut crate::langfile::IdentityHasher,
    tag: u8,
    tables: &crate::lexer::LexTables,
    start: u32,
) {
    h.byte(tag);
    h.u32le(start);
    crate::langfile::lexer::feed_identity(tables, h);
}

fn feed_primitive(h: &mut crate::langfile::IdentityHasher, p: &Primitive) {
    match p {
        Primitive::Pattern { tables, start } => feed_pattern(h, 13, tables, *start),
        Primitive::Indented {
            tables,
            start,
            repeat_boundary,
        } => {
            let tag = if repeat_boundary.is_some() { 28 } else { 14 };
            feed_pattern(h, tag, tables, *start);
            if let Some(boundary) = repeat_boundary {
                h.byte(*boundary);
            }
        }
        Primitive::Balanced {
            prefixes,
            pairs,
            stops,
            escape,
            trim,
        } => {
            h.byte(if trim.is_some() { 27 } else { 15 });
            feed_strings(h, prefixes);
            h.blob(pairs);
            h.blob(stops);
            feed_opt_byte(h, *escape);
            if let Some(trim) = trim {
                h.blob(trim);
            }
        }
        Primitive::Eof => h.byte(16),
        Primitive::EofExhausted => h.byte(18),
        Primitive::Adjacent => h.byte(17),
        Primitive::Region { group, phase } => {
            h.byte(20);
            h.u16le(*group);
            feed_phase(h, *phase);
        }
        Primitive::Heredoc { group, phase } => {
            h.byte(21);
            h.u16le(*group);
            h.byte(phase.wire());
        }
        Primitive::Block {
            phase,
            markers,
            indicators,
        } => {
            h.byte(22);
            h.byte(phase.wire());
            h.blob(markers);
            h.blob(indicators);
        }
        Primitive::Never
        | Primitive::Start
        | Primitive::Literal { .. }
        | Primitive::LineEnd { .. }
        | Primitive::Boundary { .. }
        | Primitive::QuoteRun { .. }
        | Primitive::Delimiter { .. }
        | Primitive::Quoted { .. }
        | Primitive::Layout { .. }
        | Primitive::Tag { .. }
        | Primitive::Until { .. } => feed_primitive_scalar(h, p),
        p @ Primitive::Terminator { .. } => feed_terminator_identity(h, p),
    }
}

fn feed_primitive_scalar(h: &mut crate::langfile::IdentityHasher, p: &Primitive) {
    match p {
        Primitive::Never => h.byte(0),
        Primitive::Start => h.byte(1),
        Primitive::Literal {
            text,
            word,
            stack,
            suppress,
            newline,
        } => {
            h.byte(2);
            h.blob(text);
            h.flag(*word);
            h.byte(stack.wire());
            h.flag(*suppress);
            h.flag(*newline);
        }
        Primitive::LineEnd {
            eof,
            suppress,
            join,
            consume,
        } => {
            h.byte(3);
            h.flag(*eof);
            h.flag(*suppress);
            h.blob(join);
            h.flag(*consume);
        }
        Primitive::Boundary { following, unicode } => {
            h.byte(4);
            h.blob(following);
            h.flag(*unicode);
        }
        Primitive::QuoteRun {
            quote,
            length,
            end,
            extra,
        } => {
            h.byte(5);
            h.byte(*quote);
            h.byte(*length);
            h.flag(*end);
            h.byte(*extra);
        }
        Primitive::Delimiter { group, phase } => {
            h.byte(6);
            h.u16le(*group);
            feed_phase(h, *phase);
        }
        Primitive::Quoted { phase } => {
            h.byte(7);
            feed_phase(h, *phase);
        }
        Primitive::Layout {
            action,
            same_column,
        } => {
            h.byte(8);
            h.byte(action.wire());
            h.flag(*same_column);
        }
        Primitive::Tag { action, names } => {
            h.byte(9);
            h.byte(action.wire());
            feed_strings(h, names);
        }
        Primitive::Until {
            prefixes,
            stops,
            escape,
            empty,
            newline_content,
            require_stop,
            eof,
            ..
        } => {
            h.byte(match (eof, require_stop) {
                (Some(_), _) => 24,
                (None, true) => 23,
                (None, false) => 11,
            });
            feed_strings(h, prefixes);
            feed_strings(h, stops);
            feed_opt_byte(h, *escape);
            h.flag(*empty);
            h.flag(*newline_content);
            if let Some((external, symbol)) = eof {
                h.usizele(*external);
                h.u16le(*symbol);
            }
        }
        _ => {}
    }
}

fn feed_terminator_identity(h: &mut crate::langfile::IdentityHasher, p: &Primitive) {
    let Primitive::Terminator {
        closers,
        continuation,
        prefixes,
        words,
        exceptions,
        comments,
        same_line,
        interior_newline,
        hold_comments,
    } = p
    else {
        return;
    };
    let held = !hold_comments.is_empty();
    let extended = held || !same_line.is_empty() || *interior_newline;
    h.byte(match (held, extended) {
        (true, _) => 26,
        (false, true) => 25,
        (false, false) => 12,
    });
    h.blob(closers);
    h.blob(continuation);
    feed_strings(h, prefixes);
    feed_strings(h, words);
    feed_strings(h, exceptions);
    feed_byte_pairs(h, comments);
    if extended {
        feed_byte_pairs(h, same_line);
        h.flag(*interior_newline);
    }
    if held {
        feed_byte_pairs(h, hold_comments);
    }
}

type BytePair = (SmallBytes, SmallBytes);

fn feed_byte_pairs(h: &mut crate::langfile::IdentityHasher, pairs: &[BytePair]) {
    h.usizele(pairs.len());
    for (open, close) in pairs {
        h.blob(open);
        h.blob(close);
    }
}

fn feed_delimiters(delimiters: &[Delimiter], h: &mut crate::langfile::IdentityHasher) {
    h.usizele(delimiters.len());
    for d in delimiters {
        feed_strings(h, &d.prefixes);
        feed_strings(h, &d.tails);
        feed_opt_byte(h, d.marker);
        h.blob(&d.capture);
        h.u16le(d.capture_max);
        h.flag(d.empty);
        h.usizele(d.pairs.len());
        for (a, b) in &d.pairs {
            h.byte(*a);
            h.byte(*b);
        }
        feed_opt_byte(h, d.escape);
        h.byte(delimiter_flags(d));
        h.u16le(d.max);
        h.usizele(d.skips.len());
        for g in &d.skips {
            h.u16le(*g);
        }
        // Present only with flag bits 4-6: older identities are unchanged.
        for (tables, start) in d.lead.iter().chain(&d.word).chain(&d.escape_unit) {
            feed_pattern(h, 13, tables, *start);
        }
    }
}

fn feed_regions(regions: &[Region], h: &mut crate::langfile::IdentityHasher) {
    h.usizele(regions.len());
    for r in regions {
        feed_strings(h, &r.prefixes);
        h.blob(&r.quotes);
        h.blob(&r.pairs);
        h.blob(&r.raw);
        h.blob(&r.words);
        feed_strings(h, &r.stops);
        feed_opt_byte(h, r.escape);
        h.blob(&r.suffix);
        h.blob(&r.reject);
        h.flag(r.eof_fails);
    }
}

fn feed_heredocs(heredocs: &[Heredoc], h: &mut crate::langfile::IdentityHasher) {
    h.usizele(heredocs.len());
    for hd in heredocs {
        feed_strings(h, &hd.prefixes);
        h.blob(&hd.quotes);
        h.blob(&hd.raw_quotes);
        h.blob(&hd.modifiers);
        h.byte(hd.indent);
        feed_strings(h, &hd.stops);
        feed_opt_byte(h, hd.escape);
        h.flag(hd.skip_break);
        h.flag(hd.trim_break);
        h.blob(&hd.end_follow);
        h.flag(hd.end_eof);
        if hd.empty_name {
            h.byte(0xa3);
        }
        if !hd.name_class.is_empty() {
            h.byte(0xa4);
            h.blob(&hd.name_class);
        }
        if hd.end_indent {
            h.byte(0xa1);
        }
        if hd.escape_text {
            h.byte(0xa2);
        }
        if hd.literal_indent_stops {
            h.byte(0xa5);
        }
        if hd.content_at_eof {
            h.byte(0xa6);
        }
        if hd.end_at_label {
            h.byte(0xa7);
        }
    }
}

fn feed_quotes(q: &Quotes, h: &mut crate::langfile::IdentityHasher) {
    feed_strings(h, &q.prefixes);
    h.blob(&q.raw);
    h.blob(&q.interpolate);
    h.blob(&q.quotes);
    h.flag(!q.triple.is_empty());
    feed_opt_byte(h, q.escape);
    h.blob(&q.braces);
    // Hashed only when set: older identities are unchanged.
    if !q.bytes.is_empty() || !q.bytes_plain.is_empty() {
        h.byte(0xb7);
        h.blob(&q.bytes);
        h.blob(&q.bytes_plain);
    }
    if !q.triple.is_empty() && q.triple != q.quotes {
        h.byte(0xb8);
        h.blob(&q.triple);
    }
}

fn feed_tags(t: &Tags, h: &mut crate::langfile::IdentityHasher) {
    feed_strings(h, &t.void);
    h.usizele(t.implicit.len());
    for (name, next) in &t.implicit {
        h.blob(name);
        feed_strings(h, next);
    }
    h.usizele(t.children.len());
    for (name, next) in &t.children {
        h.blob(name);
        feed_strings(h, next);
    }
    h.blob(&t.open);
    h.blob(&t.close);
    h.blob(&t.self_close);
    h.blob(&t.name);
}

fn feed_entry(e: &Entry, h: &mut crate::langfile::IdentityHasher) {
    h.usizele(e.external);
    h.u16le(e.symbol);
    h.byte(
        match e.skip {
            Skip::None => 0,
            Skip::Horizontal => 1,
            Skip::Space => 2,
            Skip::Joined => 3,
        } | u8::from(e.peek) << 2
            | u8::from(e.hold == HoldAction::Clear) << 3,
    );
    context::feed_identity(h, e.context, e.guard.line_boundary.as_ref());
    feed_primitive(h, &e.primitive);
    feed_strings(h, &e.guard.reject);
    feed_strings(h, &e.guard.allow);
    feed_strings(h, &e.guard.follow);
    h.usizele(e.guard.adjacent.len());
    for &n in &e.guard.adjacent {
        h.usizele(n);
    }
    h.usizele(e.guard.absent.len());
    for &n in &e.guard.absent {
        h.usizele(n);
    }
    match &e.guard.lookahead {
        None => h.byte(0),
        Some(a) => {
            h.byte(1);
            h.blob(&a.when);
            feed_strings(h, &a.unless);
            h.blob(&a.stops);
            h.blob(&a.accept);
            h.flag(a.eof);
        }
    }
    // Rows without flags hash exactly as before.
    if entry_flags(e) != 0 {
        h.byte(0xa0 | entry_flags(e));
        for (tables, start) in e.lead.iter().chain(&e.refuse) {
            feed_pattern(h, 13, tables, *start);
        }
        match &e.guard.lookahead {
            Some(a) if !a.nest.is_empty() => h.blob(&a.nest),
            _ => {}
        }
        if let Some(a) = &e.guard.lookahead
            && a.extended()
        {
            h.byte(0x80);
            h.u16le(a.indent);
            feed_strings(h, &a.stop_prefixes);
            feed_strings(h, &a.accept_prefixes);
        }
        if !e.guard.present.is_empty() {
            h.usizele(e.guard.present.len());
            for &n in &e.guard.present {
                h.usizele(n);
            }
        }
    }
}

fn entry_flags(e: &Entry) -> u8 {
    let nest = e
        .guard
        .lookahead
        .as_ref()
        .is_some_and(|a| !a.nest.is_empty());
    u8::from(e.recovery)
        | u8::from(e.lead.is_some()) << 1
        | u8::from(nest) << 2
        | u8::from(e.refuse.is_some()) << 3
        | u8::from(e.hold == HoldAction::Arm) << 4
        | u8::from(!e.guard.present.is_empty()) << 5
        | u8::from(e.trim_break) << 6
        | u8::from(e.guard.lookahead.as_ref().is_some_and(Lookahead::extended)) << 7
}

fn delimiter_flags(d: &Delimiter) -> u8 {
    u8::from(d.nested)
        | u8::from(d.eof) << 1
        | u8::from(d.bare) << 2
        | u8::from(d.peek) << 3
        | u8::from(d.lead.is_some()) << 4
        | u8::from(d.word.is_some()) << 5
        | u8::from(d.escape_unit.is_some()) << 6
        | u8::from(d.layout_comment) << 7
}

#[allow(clippy::too_many_lines)]
fn validate(c: &ScannerConfig) -> Result<()> {
    require(
        c.entries.len() <= 65535 && (c.entries.is_empty() || c.tab > 0),
        "invalid scanner dimensions",
    )?;
    require(
        c.sentinel.is_none_or(|n| n < c.entries.len()),
        "scanner sentinel out of range",
    )?;
    require(
        c.delimiters.len() <= 65535,
        "too many scanner delimiter groups",
    )?;
    for d in &c.delimiters {
        require(
            !d.prefixes.is_empty()
                && d.prefixes.len() <= 65536
                && d.prefixes.len() == d.tails.len()
                && !d.pairs.is_empty()
                && (d.capture.is_empty() || (d.capture.len() == 32 && d.marker.is_none()))
                && d.skips.iter().all(|g| usize::from(*g) < c.delimiters.len()),
            "invalid scanner delimiter prefixes",
        )?;
        for (tables, start) in d.lead.iter().chain(&d.word).chain(&d.escape_unit) {
            require(
                lex_file::valid_start(tables, *start),
                "invalid scanner delimiter pattern",
            )?;
        }
    }
    require(
        c.regions.len() <= 65536 && c.heredocs.len() <= 65536,
        "too many scanner region or heredoc groups",
    )?;
    for region in &c.regions {
        require(
            !region.prefixes.is_empty() && region.pairs.len() % 2 == 0,
            "invalid scanner region configuration",
        )?;
    }
    for heredoc in &c.heredocs {
        require(
            !heredoc.prefixes.is_empty()
                && heredoc.indent <= 3
                && heredoc.modifiers.len() % 2 == 0
                && heredoc
                    .modifiers
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .all(|p| matches!(p[1], b'0'..=b'3')),
            "invalid scanner heredoc configuration",
        )?;
    }
    // An external may own several ordered recognizers (first match wins),
    // but the externals named must still be exactly 0..k, each at least once.
    let mut seen = vec![false; c.entries.len()];
    for e in &c.entries {
        require(e.external < seen.len(), "scanner external out of range")?;
        seen[e.external] = true;
    }
    let named = seen.iter().take_while(|s| **s).count();
    require(
        seen[named..].iter().all(|s| !*s),
        "scanner externals are not contiguous",
    )?;
    for e in &c.entries {
        if let Some(a) = &e.guard.lookahead {
            require(
                !a.stops.is_empty()
                    && a.accept.iter().all(|b| a.stops.contains(b))
                    && a.nest_valid(),
                "invalid scanner guard lookahead",
            )?;
        }
        require(
            e.guard
                .adjacent
                .iter()
                .chain(&e.guard.absent)
                .chain(&e.guard.present)
                .all(|&n| n < seen.len()),
            "scanner guard external out of range",
        )?;
        match &e.primitive {
            Primitive::Pattern { tables, start } | Primitive::Indented { tables, start, .. } => {
                require(
                    lex_file::valid_start(tables, *start),
                    "scanner DFA start out of range",
                )?;
            }
            Primitive::Balanced {
                prefixes, pairs, ..
            } => require(
                !prefixes.is_empty() && pairs.len() % 2 == 0,
                "invalid balanced scanner",
            )?,

            Primitive::Region { group, .. } => require(
                usize::from(*group) < c.regions.len(),
                "scanner region group out of range",
            )?,
            Primitive::Heredoc { group, .. } => require(
                usize::from(*group) < c.heredocs.len(),
                "invalid scanner heredoc group or phase",
            )?,
            Primitive::Literal { text, .. } => {
                require(!text.is_empty(), "invalid literal scanner")?;
            }
            Primitive::Tag { .. } => require(
                !c.tags.open.is_empty()
                    && !c.tags.close.is_empty()
                    && !c.tags.self_close.is_empty(),
                "scanner tag rows without tag spellings",
            )?,
            Primitive::Layout {
                action,
                same_column,
            } => require(
                !same_column || matches!(action, LayoutAction::Dedent | LayoutAction::DedentEof),
                "invalid layout same_column",
            )?,
            Primitive::QuoteRun { length, .. } => require(*length > 0, "empty quote run")?,
            Primitive::Delimiter { group, phase } => require(
                usize::from(*group) < c.delimiters.len() && *phase != Phase::Escape,
                "invalid delimiter scanner group or phase",
            )?,
            Primitive::Quoted { .. } => require(
                !c.quotes.prefixes.is_empty(),
                "missing scanner quote configuration",
            )?,

            Primitive::Until { stops, eof, .. } => require(
                !stops.is_empty()
                    && stops.iter().all(|s| !s.is_empty())
                    && eof.is_none_or(|(external, _)| external < seen.len()),
                "empty scanner stop or EOF external out of range",
            )?,
            Primitive::Terminator {
                comments,
                same_line,
                hold_comments,
                ..
            } => require(
                comments
                    .iter()
                    .chain(same_line)
                    .chain(hold_comments)
                    .all(|(a, b)| !a.is_empty() && !b.is_empty()),
                "empty terminator comment delimiter",
            )?,
            _ => {}
        }
        for (tables, start) in e.lead.iter().chain(&e.refuse) {
            require(
                lex_file::valid_start(tables, *start),
                "invalid scanner lead pattern",
            )?;
        }
    }
    Ok(())
}

pub(crate) fn validate_language(
    c: &ScannerConfig,
    language: &crate::language::Language,
) -> Result<()> {
    for entry in &c.entries {
        if let Primitive::Pattern { tables, .. } | Primitive::Indented { tables, .. } =
            &entry.primitive
        {
            lex_file::validate(tables, language.symbols.len())?;
        }
        for (tables, _) in entry.lead.iter().chain(&entry.refuse) {
            lex_file::validate(tables, language.symbols.len())?;
        }
        if let Primitive::Until {
            eof: Some((_, symbol)),
            ..
        } = &entry.primitive
        {
            require(
                usize::from(*symbol) < language.symbols.len(),
                "scanner symbol out of range",
            )?;
        }
    }
    for d in &c.delimiters {
        for (tables, _) in d.lead.iter().chain(&d.word).chain(&d.escape_unit) {
            lex_file::validate(tables, language.symbols.len())?;
        }
    }
    require(
        c.entries
            .iter()
            .all(|e| usize::from(e.symbol) < language.symbols.len()),
        "scanner symbol out of range",
    )?;
    // Externals are contiguous (validated); repeated rows share one column.
    let externals = c.entries.iter().map(|e| e.external + 1).max().unwrap_or(0);
    require(
        language
            .table
            .external_valid
            .iter()
            .all(|row| row.len() == externals),
        "scanner validity row width",
    )
}
