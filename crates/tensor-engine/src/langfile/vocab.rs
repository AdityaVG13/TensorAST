#[cfg(feature = "compiler")]
use super::wire::Writer;
use super::{
    wire::{i32_at, u16_at, u32_at, Reader},
    Result,
};
use crate::language::{
    ChildInfo, Language, ProductionInfo, Steps, SymbolInfo, SymbolRole, ERROR, MAX_IDS,
};

#[cfg(feature = "compiler")]
pub(super) fn encode(language: &Language) -> (Vec<u8>, bool) {
    let mut w = Writer::new();
    w.bytes(language.name.as_bytes());
    let mut pool = Vec::new();
    w.count(language.symbols.len());
    for symbol in &language.symbols {
        w.u32(u32::try_from(pool.len()).unwrap_or(u32::MAX));
        w.u32(u32::try_from(symbol.name.len()).unwrap_or(u32::MAX));
        pool.extend_from_slice(symbol.name.as_bytes());
        w.u8(u8::from(symbol.named)
            | (u8::from(symbol.visible) << 1)
            | (u8::from(symbol.supertype) << 2));
        w.u8(symbol.role.to_byte());
        w.u16(0);
        w.u32(0);
    }
    w.count(language.fields.len());
    for field in &language.fields {
        w.u32(u32::try_from(pool.len()).unwrap_or(u32::MAX));
        w.u32(u32::try_from(field.len()).unwrap_or(u32::MAX));
        pool.extend_from_slice(field.as_bytes());
    }
    w.bytes(&pool);
    w.list(&language.supertypes, |w, &id| w.u16(id));
    w.count(language.subtypes.len());
    for subtypes in &language.subtypes {
        w.list(subtypes, |w, &id| w.u16(id));
    }
    w.count(language.symbols.len());
    for i in 0..language.symbols.len() {
        w.u16(language.public_symbol(u16::try_from(i).unwrap_or(u16::MAX)));
    }
    w.count(language.symbols.len());
    for i in 0..language.symbols.len() {
        w.bool(language.grammar_is_visible(u16::try_from(i).unwrap_or(u16::MAX)));
    }
    w.list(&language.lookup_symbols, |w, &id| w.u16(id));
    let has_order = super::states::encode(&language.public_states, &language.table, &mut w);
    (w.finish(), has_order)
}

fn text(r: &Reader<'_>, bytes: &[u8]) -> Result<Box<str>> {
    std::str::from_utf8(bytes)
        .map(Into::into)
        .map_err(|_| r.error("invalid UTF-8 name"))
}

fn pooled_bytes<'a>(r: &mut Reader<'_>, pool: &'a [u8]) -> Result<&'a [u8]> {
    let start = r.u32()? as usize;
    let n = r.u32()? as usize;
    let end = start
        .checked_add(n)
        .ok_or_else(|| r.error("name length overflow"))?;
    pool.get(start..end)
        .ok_or_else(|| r.error("name outside string pool"))
}

fn pooled(r: &mut Reader<'_>, pool: &[u8]) -> Result<Box<str>> {
    let bytes = pooled_bytes(r, pool)?;
    text(r, bytes)
}

pub(super) fn decode(
    mut r: Reader<'_>,
    version: u32,
    storage: &super::compact::Bytes,
    has_lookahead_order: bool,
) -> Result<Language> {
    let name_bytes = r.bytes()?;
    let symbols = r.records(16)?;
    let fields = r.records(8)?;
    let pool = r.bytes()?;
    r.check(
        symbols.len() > 0 && symbols.len() <= usize::from(ERROR),
        "invalid vocabulary size",
    )?;
    r.check(
        fields.len() > 0 && fields.len() <= MAX_IDS,
        "invalid field table",
    )?;
    // Pool spans need not be disjoint. Charge their expanded sum, not the pool
    // length, before allocating even the first vocabulary name or record vector.
    let mut expanded = name_bytes.len();
    r.check(
        expanded <= super::MAX_VOCABULARY_NAME_BYTES,
        "aggregate vocabulary name budget exceeded",
    )?;
    // The pool wire bytes were already charged by their own count; the overlap
    // above the pool length has no count of its own, so charge it explicitly.
    r.charge(name_bytes.len())?;
    for records in [symbols, fields] {
        for i in 0..records.len() {
            let bytes = pooled_bytes(&mut records.at(i)?, pool)?;
            expanded = expanded
                .checked_add(bytes.len())
                .filter(|&n| n <= super::MAX_VOCABULARY_NAME_BYTES)
                .ok_or_else(|| r.error("aggregate vocabulary name budget exceeded"))?;
            r.charge(bytes.len())?;
        }
    }
    let mut language = Language {
        name: text(&r, name_bytes)?,
        ..Language::default()
    };
    language.symbols.reserve(symbols.len());
    for i in 0..symbols.len() {
        let mut row = symbols.at(i)?;
        let name = pooled(&mut row, pool)?;
        let flags = row.u8()?;
        row.check(flags & !7 == 0, "unknown symbol flags")?;
        let role = SymbolRole::from_byte(row.u8()?)
            .ok_or_else(|| row.error("invalid symbol role"))?;
        row.zero16()?;
        row.zero32()?;
        language.symbols.push(SymbolInfo {
            name,
            role,
            named: flags & 1 != 0,
            visible: flags & 2 != 0,
            supertype: flags & 4 != 0,
        });
    }
    language.fields.reserve(fields.len());
    for i in 0..fields.len() {
        language.fields.push(pooled(&mut fields.at(i)?, pool)?);
    }
    language.supertypes = r.list(2, Reader::u16)?;
    // Version 10 adds the compiled subtype table, parallel to `supertypes`.
    language.subtypes = if version >= 10 {
        r.list(1, |r| r.list(2, Reader::u16))?
    } else {
        Vec::new()
    };
    language.public_symbols = r.list(2, Reader::u16)?;
    language.grammar_visible = r.list(1, Reader::bool)?;
    if version >= 8 {
        language.lookup_symbols = r.list(2, Reader::u16)?;
        r.check(
            language.lookup_symbols.is_empty()
                || (language.lookup_symbols.len() == language.symbols.len()
                    && language
                        .lookup_symbols
                        .iter()
                        .all(|&id| usize::from(id) < language.symbols.len())),
            "invalid kind lookup map",
        )?;
    }
    r.check(
        language.public_symbols.len() == language.symbols.len()
            && language.grammar_visible.len() == language.symbols.len(),
        "grammar/public symbol dimensions",
    )?;
    r.check(
        language
            .public_symbols
            .iter()
            .all(|&s| usize::from(s) < language.symbols.len()),
        "public alias symbol out of range",
    )?;
    if version >= 9 {
        language.public_states = super::states::decode(
            &mut r,
            version,
            language.symbols.len(),
            storage,
            has_lookahead_order,
        )?;
    }
    r.finish()?;
    Ok(language)
}

#[cfg(feature = "compiler")]
pub(super) fn encode_productions(productions: &[ProductionInfo]) -> Vec<u8> {
    let mut w = Writer::new();
    w.count(productions.len());
    let mut first = 0;
    for production in productions {
        w.u16(production.lhs);
        w.u16(0);
        w.i32(production.dynamic_precedence);
        let child_len = u32::try_from(production.children.len()).unwrap_or(u32::MAX);
        w.u32(first);
        w.u32(child_len);
        first += child_len;
    }
    w.count(first as usize);
    for production in productions {
        for child in &production.children {
            w.u16(child.alias.unwrap_or(ERROR));
            w.u16(child.field);
        }
    }
    w.count(first as usize);
    for production in productions {
        for &symbol in &production.rhs {
            w.u16(symbol);
        }
    }
    w.finish()
}

/// Decodes the production section and proves every reference it carries
/// (lhs, step symbols, aliases, fields, spans) against the vocabulary sizes,
/// so nothing about productions is re-walked by `validate::language`.
/// Also returns the dense child count per production, for the reduce-arity
/// proofs of later sections (a u16 each instead of a `ProductionInfo` walk).
pub(super) fn decode_productions(
    mut r: Reader<'_>,
    symbols: usize,
    fields: usize,
) -> Result<(Vec<ProductionInfo>, Vec<u16>)> {
    let productions = r.records(16)?;
    let children = r.records(4)?;
    let rhs = r.records(2)?;
    r.check(
        rhs.len() == children.len(),
        "production right-hand-side dimensions",
    )?;
    // Load cost law: spans are canonical (each step belongs to exactly one
    // production, proven in the row loop), so whole-array maxima prove every
    // step's symbol, alias and field range in branch-free, vectorizable passes.
    // `alias + 1` maps the ERROR sentinel (no alias) to 0.
    let max_symbol = rhs
        .raw()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16_at(c, 0))
        .fold(0, u16::max);
    let (max_alias, max_field) = children
        .raw()
        .as_chunks::<4>()
        .0
        .iter()
        .fold((0, 0), |(a, f), c| {
            (a.max(u16_at(c, 0).wrapping_add(1)), f.max(u16_at(c, 2)))
        });
    r.check(
        children.len() == 0 || usize::from(max_symbol) < symbols,
        "invalid production right-hand side",
    )?;
    r.check(
        usize::from(max_alias) <= symbols && usize::from(max_field) < fields,
        "production alias or field out of range",
    )?;
    // Long productions borrow from two per-language arenas (`Steps::shared`):
    // one allocation each instead of two per long production at load and drop
    // (gdb, scala load: per-production alloc/free was ~25% of samples).
    // Each arena carries `INLINE` default entries of tail padding so a short
    // production copies one fixed-size window (no variable-length memcpy).
    // `Arc<Vec<_>>`, not `Arc<[_]>`: the Vec is filled once and moved in; an
    // `Arc<[T]>` costs a collect or an extra copy, measured 14% (scala) to
    // 23% (moonbit) of load.
    let pad = Steps::<u16>::INLINE;
    let mut child_arena = Vec::with_capacity(children.len() + pad);
    child_arena.extend(children.raw().as_chunks::<4>().0.iter().map(|c| {
        let alias = u16_at(c, 0);
        ChildInfo {
            alias: (alias != ERROR).then_some(alias),
            field: u16_at(c, 2),
        }
    }));
    child_arena.resize(children.len() + pad, ChildInfo::default());
    let mut rhs_arena = Vec::with_capacity(rhs.len() + pad);
    rhs_arena.extend(rhs.raw().as_chunks::<2>().0.iter().map(|c| u16_at(c, 0)));
    rhs_arena.resize(rhs.len() + pad, 0);
    let (child_arena, rhs_arena) = (
        std::sync::Arc::new(child_arena),
        std::sync::Arc::new(rhs_arena),
    );
    let mut result = Vec::with_capacity(productions.len());
    let mut arity = Vec::with_capacity(productions.len());
    let mut first = 0usize;
    for (i, row) in productions.raw().as_chunks::<16>().0.iter().enumerate() {
        let lhs = u16_at(row, 0);
        let start = u32_at(row, 8) as usize;
        let count = u32_at(row, 12) as usize;
        let end = first + count; // first <= children.len() and count < 2^32
        if u16_at(row, 2) != 0
            || start != first
            || end > children.len()
            || count > usize::from(u16::MAX)
            || usize::from(lhs) >= symbols
        {
            return Err(production_error(&productions, i, first, &children));
        }
        // Short productions stay inline; long ones share the arenas.
        let (steps, kinds) = if count <= Steps::<u16>::INLINE {
            (
                Steps::from_window(&child_arena[first..first + pad], count),
                Steps::from_window(&rhs_arena[first..first + pad], count),
            )
        } else {
            (
                Steps::shared(&child_arena, first, count),
                Steps::shared(&rhs_arena, first, count),
            )
        };
        first = end;
        arity.push(u16::try_from(count).unwrap_or(u16::MAX));
        result.push(ProductionInfo {
            lhs,
            dynamic_precedence: i32_at(row, 4),
            children: steps,
            rhs: kinds,
        });
    }
    r.check(first == children.len(), "unclaimed production children")?;
    r.finish()?;
    Ok((result, arity))
}

#[cold]
fn production_error(
    productions: &super::wire::Records<'_>,
    i: usize,
    first: usize,
    children: &super::wire::Records<'_>,
) -> super::LangFileError {
    let refuse = |offset: usize, reason| super::LangFileError { offset, reason };
    let base = productions.base() + 16 * i;
    let row = &productions.raw()[16 * i..16 * i + 16];
    if row[2] != 0 || row[3] != 0 {
        refuse(base + 4, "nonzero reserved data")
    } else if u32_at(row, 8) as usize != first {
        refuse(base + 16, "noncanonical production children")
    } else if first + u32_at(row, 12) as usize > children.len() {
        refuse(children.base(), "record range outside array")
    } else {
        refuse(base, "invalid production")
    }
}
