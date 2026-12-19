//! Cross-table references are checked once, before any public runtime call.
use super::{require, Result};
use crate::language::{Language, SymbolRole, ERROR, MAX_IDS};
use crate::table::Action;

pub(super) fn language(l: &Language) -> Result<()> {
    let symbol = |s| usize::from(s) < l.symbols.len();
    require(
        !l.symbols.is_empty() && l.symbols.len() <= usize::from(ERROR),
        "invalid vocabulary size",
    )?;
    require(
        l.symbols[0].role == SymbolRole::End
            && l.symbols.iter().skip(1).all(|s| s.role != SymbolRole::End),
        "invalid end symbol",
    )?;
    require(
        !l.fields.is_empty() && l.fields.len() <= MAX_IDS && l.fields[0].is_empty(),
        "invalid field table",
    )?;
    if l.symbols.len() <= 2048 {
        let mut supertypes = [0_u64; 32];
        for &s in &l.supertypes {
            require(symbol(s), "supertype out of range")?;
            let idx = usize::from(s);
            let mask = 1_u64 << (idx % 64);
            require(supertypes[idx / 64] & mask == 0, "duplicate supertype")?;
            supertypes[idx / 64] |= mask;
        }
        require(
            l.symbols
                .iter()
                .enumerate()
                .all(|(idx, s)| s.supertype == ((supertypes[idx / 64] >> (idx % 64)) & 1 != 0)),
            "supertype metadata differs from index",
        )?;
    } else {
        let mut supertypes = vec![false; l.symbols.len()];
        for &s in &l.supertypes {
            require(symbol(s), "supertype out of range")?;
            require(!supertypes[usize::from(s)], "duplicate supertype")?;
            supertypes[usize::from(s)] = true;
        }
        require(
            l.symbols
                .iter()
                .zip(supertypes)
                .all(|(s, yes)| s.supertype == yes),
            "supertype metadata differs from index",
        )?;
    }
    require(
        l.subtypes.len() <= l.supertypes.len() || l.subtypes.is_empty(),
        "subtype table longer than the supertype list",
    )?;
    for subtypes in &l.subtypes {
        for &s in subtypes {
            require(symbol(s), "subtype out of range")?;
        }
    }
    // Production lhs, steps, aliases, fields and arity were proven by
    // `vocab::decode_productions` against these vocabulary sizes.
    let state_count = l.table.state_count();
    require(
        (l.table.start as usize) < state_count,
        "parse start state out of range",
    )?;
    require(
        !l.table.external_valid.is_empty() && l.table.external_valid.len() <= MAX_IDS,
        "invalid external mode count",
    )?;
    // Packed parse rows (including v11 end cells, policies and layout fallback)
    // and action sets are proven by `packed_table::decode_packed` or on first read.
    super::lexer::validate(&l.lexer, l.symbols.len())?;
    // Deferred plans (actions, graph, ranks) were proven by `deferred::decode`.
    crate::scan::langfile::validate_language(&l.scanner, l)
}

pub(crate) fn action(l: &Language, action: Action, allow_deferred: bool) -> Result<()> {
    match action {
        Action::Shift { state, .. } => require(
            (state as usize) < l.table.state_count(),
            "shift state out of range",
        ),
        Action::Reduce {
            production,
            child_count,
        } => {
            let p = l
                .productions
                .get(production as usize)
                .ok_or(super::LangFileError {
                    offset: 0,
                    reason: "reduce production out of range",
                })?;
            require(
                p.children.len() == usize::from(child_count),
                "reduce arity differs from production",
            )
        }
        Action::Deferred { decision } => require(
            allow_deferred && (decision as usize) < l.deferred.len(),
            "invalid or recursive deferred action",
        ),
        Action::Accept => Ok(()),
    }
}
