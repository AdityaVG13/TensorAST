//! TSDUMP/2: preorder over every public child, including anonymous tokens/extras.
//! `path kind start end sr sc er ec field (n|a) extra missing error hasError child_count`.

use crate::tree::{NodeRef, Tree};
use std::fmt::Write;

/// Number of tab-separated cells in a TSDUMP/2 node row.
pub const TS2_COLUMNS: usize = 15;
/// Cell index of the `+`/`-` hasError flag in a TSDUMP/2 node row.
pub const TS2_HAS_ERROR: usize = 13;

/// Render `tree` as the oracle's TSDUMP/2 form.
#[must_use]
pub fn dump2(tree: &Tree<'_>) -> String {
    let mut out = String::with_capacity(tree.nodes().len().saturating_mul(80));
    out.push_str("TSDUMP/2\n");
    let root = tree.root();
    let mut path = String::from("0");
    row(&mut out, root, &path);
    let mut stack = vec![(root, 0_u32, 1_usize)];
    while let Some((parent, next, length)) = stack.last_mut() {
        if *next >= parent.child_count() {
            stack.pop();
            continue;
        }
        let index = *next;
        *next += 1;
        let Some(child) = parent.child(index) else {
            continue;
        };
        path.truncate(*length);
        let _ = write!(path, ".{index}");
        row(&mut out, child, &path);
        stack.push((child, 0, path.len()));
    }
    out
}

fn row(out: &mut String, node: NodeRef<'_, '_>, path: &str) {
    let ((sr, sc), (er, ec)) = (node.start_point(), node.end_point());
    let pm = |value: bool| if value { "+" } else { "-" };
    let _ = writeln!(
        out,
        "{path}\t{}\t{}\t{}\t{sr}\t{sc}\t{er}\t{ec}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        node.kind(),
        node.start_byte(),
        node.end_byte(),
        node.field_name().unwrap_or("-"),
        if node.is_named() { "n" } else { "a" },
        pm(node.is_extra()),
        pm(node.is_missing()),
        pm(node.is_error()),
        pm(node.has_error()),
        node.child_count(),
    );
}

fn api_path(node: Option<NodeRef<'_, '_>>) -> String {
    let Some(mut node) = node else {
        return "-".into();
    };
    let mut parts = Vec::new();
    while let Some(parent) = node.parent() {
        let i = parent
            .children()
            .position(|child| child == node)
            .unwrap_or(0);
        parts.push(i);
        node = parent;
    }
    let mut path = String::from("0");
    for i in parts.iter().rev() {
        let _ = write!(path, ".{i}");
    }
    path
}

/// Frozen-oracle observation format for the public tree API. Parse states are
/// deliberately excluded because engine state numbers are engine-owned values.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn tree_api(tree: &Tree<'_>, bytes: u32) -> String {
    let mut out = String::from("TREE-API/1\n");
    let root = tree.root();
    let _ = writeln!(out, "S\t{}", root.to_sexp());
    let mut cursor = tree.walk();
    loop {
        let n = cursor.node();
        let p = api_path(Some(n));
        let (s, e) = (n.start_point(), n.end_point());
        let _ = writeln!(
            out,
            "N\t{p}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            n.kind(),
            n.kind_id(),
            n.grammar_name(),
            n.grammar_id(),
            n.start_byte(),
            n.end_byte(),
            s.0,
            s.1,
            e.0,
            e.1,
            u8::from(n.is_named()),
            u8::from(n.is_extra()),
            u8::from(n.is_error()),
            u8::from(n.is_missing()),
            u8::from(n.has_error()),
            u8::from(n.has_changes()),
            n.child_count(),
            n.named_child_count(),
            api_path(n.parent()),
            api_path(n.prev_sibling()),
            api_path(n.next_sibling()),
            api_path(n.prev_named_sibling()),
            api_path(n.next_named_sibling()),
            cursor.field_name().unwrap_or("-"),
            cursor.field_id(),
            cursor.depth(),
            cursor.preorder_index()
        );
        for i in 0..n.child_count() {
            let _ = writeln!(
                out,
                "F\t{p}\t{i}\t{}",
                n.field_name_for_child(i).unwrap_or("-")
            );
        }
        let _ = writeln!(out, "T\t{p}\t{}", n.to_sexp());
        for i in 0..=n.named_child_count() {
            let _ = writeln!(out, "J\t{p}\t{i}\t{}", api_path(n.named_child(i)));
        }
        for id in 1..=tree.language().field_count() + 1 {
            let id = u16::try_from(id).unwrap_or(u16::MAX);
            let name = tree.language().field_name(id).unwrap_or("?");
            let list = n
                .children_by_field_id(id)
                .map(|n| api_path(Some(n)))
                .collect::<Vec<_>>()
                .join(",");
            let _ = writeln!(
                out,
                "G\t{p}\t{id}\t{name}\t{}\t{}\t{list}",
                api_path(n.child_by_field_id(id)),
                api_path(n.child_by_field_name(name))
            );
        }
        for (start, end) in [
            (n.start_byte(), n.start_byte()),
            (n.end_byte(), n.end_byte()),
            (n.start_byte(), n.end_byte()),
            (0, 0),
            (1, 0),
        ] {
            let _ = writeln!(
                out,
                "Q\t{p}\t{start}\t{end}\t{}\t{}",
                api_path(n.descendant_for_byte_range(start, end)),
                api_path(n.named_descendant_for_byte_range(start, end))
            );
        }
        for (start, end) in [(s, s), (e, e), (s, e), ((0, 0), (0, 0))] {
            let _ = writeln!(
                out,
                "P\t{p}\t{}\t{}\t{}\t{}\t{}\t{}",
                start.0,
                start.1,
                end.0,
                end.1,
                api_path(n.descendant_for_point_range(start, end)),
                api_path(n.named_descendant_for_point_range(start, end))
            );
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return api_lookups(out, root, bytes);
            }
        }
    }
}

fn api_lookups(mut out: String, root: NodeRef<'_, '_>, bytes: u32) -> String {
    for start in 0..=bytes.saturating_add(1) {
        for end in [start, start.saturating_add(1)] {
            let _ = writeln!(
                out,
                "B\t{start}\t{end}\t{}\t{}",
                api_path(root.descendant_for_byte_range(start, end)),
                api_path(root.named_descendant_for_byte_range(start, end))
            );
        }
        let mut cursor = root.walk();
        let found = cursor.goto_first_child_for_byte(start);
        let _ = writeln!(
            out,
            "L\t{start}\t{}\t{}\t{}\t{}",
            api_path(root.first_child_for_byte(start)),
            api_path(root.first_named_child_for_byte(start)),
            found.map_or_else(|| "-".into(), |i| i.to_string()),
            api_path(found.map(|_| cursor.node()))
        );
    }
    for index in 0..root.descendant_count().saturating_add(1) {
        let mut cursor = root.walk();
        cursor.goto_descendant(index);
        let _ = writeln!(
            out,
            "D\t{index}\t{}\t{}\t{}",
            api_path(Some(cursor.node())),
            cursor.depth(),
            cursor.preorder_index()
        );
    }
    out
}
