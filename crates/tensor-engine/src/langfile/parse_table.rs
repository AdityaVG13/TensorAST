//! Parse table section: packed rows (`packed_table.rs`) and the identity feed.
#[cfg(feature = "compiler")]
pub(crate) use super::packed_table::encode;
pub(crate) use super::packed_table::{decode_packed, PackedTable};
use super::packed_table::{canonical_rows, mode_fields};
use crate::table::ParseTable;

/// Rows feed in their canonical wire form, so compiled rows and the language
/// file `Language::to_bytes` writes for them bind one identity. The stream is
/// the one loaded tables always fed; the version 2 tag in
/// `langfile::prepared_identity` still moves every identity.
pub(crate) fn feed_identity(table: &ParseTable, h: &mut crate::langfile::IdentityHasher) {
    let state_count = table.state_count();
    let rows = canonical_rows(table);
    h.u32le(table.start);
    h.usizele(state_count);
    for modes in mode_fields(&rows, state_count) {
        h.bytes(modes);
    }
    h.byte(1);
    h.blob(&rows);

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
