//! Parse table section: packed rows (`packed_table.rs`) and the identity feed.
#[cfg(feature = "compiler")]
pub(crate) use super::packed_table::encode;
pub(crate) use super::packed_table::{decode_packed, PackedTable};
use crate::table::ParseTable;

pub(crate) fn feed_identity(table: &ParseTable, h: &mut crate::langfile::IdentityHasher) {
    h.u32le(table.start);
    h.usizele(table.state_count());
    // A language file table's modes come from its records (raw, as loaded).
    if let Some(p) = table.packed_rows() {
        for state in 0..p.state_count() {
            let (lex, external) = p.record_modes(state);
            h.u16le(lex);
            h.u16le(external);
        }
    }
    for s in &table.states {
        h.u16le(s.lex_mode);
        h.u16le(s.external_mode);
        h.usizele(s.actions.len());
        for (symbol, cell) in &s.actions {
            h.u16le(*symbol);
            h.usizele(cell.len());
            for &action in cell {
                crate::langfile::feed_action(h, action);
            }
        }
        h.usizele(s.gotos.len());
        for (symbol, target) in &s.gotos {
            h.u16le(*symbol);
            h.u32le(*target);
        }
    }
    match table.packed_rows() {
        Some(p) => {
            h.byte(1);
            h.blob(p.base_wire_slice());
        }
        None => h.byte(0),
    }

    h.usizele(table.external_valid.len());
    for row in &table.external_valid {
        h.usizele(row.len());
        for &v in row {
            h.flag(v);
        }
    }

    let end_cells_count = table.end_cells_count();
    h.usizele(end_cells_count);
    for id in 0..end_cells_count {
        if let Ok(id) = u16::try_from(id)
            && let Some(cell) = table.end_cell(id)
        {
            h.u32le(cell.prod_id);
            h.u16le(cell.arity);
            h.u16le(cell.lhs);
            h.byte(cell.flags);
        }
    }
    let state_count = table.state_count();
    h.usizele(state_count);
    for state in 0..state_count {
        let state_id = u32::try_from(state).unwrap_or(u32::MAX);
        h.u16le(table.end_borrow_class(state_id).to_policy());
        h.flag(table.allows_misplaced_layout_fallback(state_id));
    }
}
