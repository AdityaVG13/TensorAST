//! Edits relocate the old tree, not its syntax. Reparsing may therefore use a
//! full parse while remaining observably equivalent to parsing without reuse.
use super::ranges::{add_point, sub_point};
use super::{
    FLAG_EXTRA, FLAG_HAS_CHANGES, FieldId, InputEdit, Node, NodeRef, Point, Projection, Range,
    Tree, ref_add_point, ref_sub_point,
};
use crate::control::{Control, Phase, charge, sort_charged};

/// One node's edit-attribution facts.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EditFact {
    /// Byte where this node's leading padding begins.
    pub padding_start: u32,
    /// The node is reached from the root by first-sibling edges only.
    pub spine: bool,
}

/// Per-node edit-attribution facts, parallel to the tree body's nodes.
///
/// Neither column is recoverable from the public arena. `padding_start` is the
/// end of the *previous sibling in the tree the node was projected from*,
/// inherited by a first sibling from its parent; the publish walk splices
/// hidden nodes out, yet a hidden sibling that occupies source (a separator
/// token) still ends a different padding span than the previous visible
/// sibling. `spine` records whether hidden nodes intervene between the node and
/// the root, which decides whether an insertion exactly at `padding_start`
/// belongs to the node or to the padding in front of it. Reference
/// `has_changes` attribution follows both facts; a visible-only derivation
/// over-marks insertions that land in front of a hidden-wrapped subtree. A
/// forged reuse unit needs no copy of them: it holds no hidden leaf (a fenced
/// parent does not reproduce) and no zero-width leaf (not deterministic), and
/// a hidden nonterminal inside it ends where its last visible descendant
/// ends, so the receiving publish walk derives the same facts (see
/// `parse::reuse`, invariant 5).
#[derive(Clone, Debug, Default)]
pub(crate) struct EditFacts {
    nodes: Vec<EditFact>,
}

impl EditFacts {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn push(&mut self, fact: EditFact) {
        self.nodes.push(fact);
    }

    /// Debug builds assert one fact per published node.
    #[cfg(debug_assertions)]
    pub(crate) fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// One fact per published node, indexed exactly like the node arena, which
    /// the two constructors guarantee. A missing entry is a broken invariant,
    /// not a fact to invent: every other parallel column panics the same way.
    pub(crate) fn facts(&self, index: u32) -> EditFact {
        self.nodes[index as usize]
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut EditFact> {
        self.nodes.iter_mut()
    }

    /// Derive the facts from an already-public arena.
    ///
    /// Hand-assembled trees carry no raw sibling order, so their own child
    /// order is the only authority: padding is the previous sibling's end and
    /// the spine is the first-child chain. That is the same law the publish
    /// walk applies to the raw arena, evaluated on the arena it is given.
    pub(super) fn from_arena(nodes: &[Node], children: &[u32], root: u32) -> Self {
        let mut facts = vec![
            EditFact {
                padding_start: 0,
                spine: false,
            };
            nodes.len()
        ];
        if let Some(slot) = facts.get_mut(root as usize) {
            *slot = EditFact {
                padding_start: 0,
                spine: true,
            };
        }
        let mut work = vec![(root, 0_u32, true)];
        while let Some((index, padding_start, spine)) = work.pop() {
            let node = nodes[index as usize];
            let mut previous_end = padding_start;
            for offset in 0..node.child_count {
                let child = children[(node.first_child + offset) as usize];
                let child_spine = spine && offset == 0;
                if let Some(slot) = facts.get_mut(child as usize) {
                    *slot = EditFact {
                        padding_start: previous_end,
                        spine: child_spine,
                    };
                }
                work.push((child, previous_end, child_spine));
                previous_end = nodes[child as usize].end;
            }
        }
        Self { nodes: facts }
    }

    /// Relocate padding spans exactly like the node coordinates they bound.
    fn shift(&mut self, edit: &InputEdit) {
        for fact in &mut self.nodes {
            fact.padding_start = shift_byte(fact.padding_start, edit);
        }
    }
}

fn shift_byte(byte: u32, edit: &InputEdit) -> u32 {
    if byte >= edit.old_end_byte {
        edit.new_end_byte.saturating_add(byte - edit.old_end_byte)
    } else if byte > edit.start_byte {
        edit.new_end_byte
    } else {
        byte
    }
}

fn shift_window_boundary(byte: u32, point: Point, edit: &InputEdit) -> (u32, Point) {
    if byte > edit.start_byte && byte < edit.old_end_byte {
        return (edit.start_byte, edit.start_position);
    }
    if byte.saturating_sub(edit.old_end_byte) > u32::MAX - edit.new_end_byte {
        return (u32::MAX, Range::FULL.end_point);
    }
    relocate(byte, point, edit)
}

fn shift(byte: u32, point: Point, edit: &InputEdit) -> (u32, Point) {
    let start = shift_byte(byte, edit);
    if byte >= edit.old_end_byte {
        (
            start,
            add_point(
                edit.new_end_position,
                sub_point(point, edit.old_end_position),
            ),
        )
    } else if byte > edit.start_byte {
        (start, edit.new_end_position)
    } else {
        (byte, point)
    }
}

/// Reference handle relocation: a byte at or after the old edit end moves with
/// the replacement, a byte inside the replacement snaps to its new end, and a
/// byte before the edit is untouched. Points use the reference's own addition.
fn relocate(byte: u32, point: Point, edit: &InputEdit) -> (u32, Point) {
    if byte >= edit.old_end_byte {
        (
            edit.new_end_byte.saturating_add(byte - edit.old_end_byte),
            ref_add_point(
                edit.new_end_position,
                ref_sub_point(point, edit.old_end_position),
            ),
        )
    } else if byte > edit.start_byte {
        (edit.new_end_byte, edit.new_end_position)
    } else {
        (byte, point)
    }
}

impl InputEdit {
    /// Relocate a point and byte using the same coordinate law as node handles.
    pub fn edit_point(&self, point: &mut Point, byte: &mut u32) {
        let (new_byte, new_point) = relocate(*byte, *point, self);
        *byte = new_byte;
        *point = new_point;
    }
}

impl NodeRef<'_, '_> {
    /// A copy of this handle moved by `edit`.
    ///
    /// Coordinates change; identity, kind, fields, flags and the tree do not.
    /// Only the start moves and the payload length is preserved, matching the
    /// reference handle. Descendants inherit the translation from the stored
    /// start to the current start. This never mutates the tree.
    #[must_use]
    pub fn edited(&self, edit: &InputEdit) -> Self {
        let current = self.projection.unwrap_or(Projection {
            origin_start: self.stored_start(),
            origin_point: self.stored_start_point(),
            start: self.stored_start(),
            start_point: self.stored_start_point(),
        });
        let (start, start_point) = relocate(current.start, current.start_point, edit);
        Self {
            projection: Some(Projection {
                start,
                start_point,
                ..current
            }),
            ..*self
        }
    }
}

impl Tree<'_> {
    /// Relocate all nodes into the edited source coordinates.
    ///
    /// Attribution reads the two per-node facts the publish walk recorded from
    /// the raw sibling order: `padding_start` (end of the previous raw
    /// sibling, inherited by a first sibling, 0 at the root) and `spine`
    /// (first-sibling edges all the way to the root).
    ///
    /// An insertion marks a node whose `end` it does not pass when it lands
    /// after that padding, or exactly on it for a spine node. A deletion marks
    /// a node whose `end` it does not pass when it reaches past that padding.
    /// So an insertion at the start of a token that follows another raw
    /// sibling is padding and marks nothing, while the same insertion in front
    /// of the root's own first child marks that child. These boundary rules are
    /// pinned by the json `.edit` fixtures and by the reference rows in
    /// `tests/tree/edits.rs`.
    pub fn edit(&mut self, edit: &InputEdit) {
        let body = &mut self.body;
        let insertion = edit.start_byte == edit.old_end_byte;
        let mut work = vec![body.root];
        while let Some(index) = work.pop() {
            let old = body.nodes[index as usize];
            for offset in 0..old.child_count {
                work.push(body.children[(old.first_child + offset) as usize]);
            }
            let fact = body.edit.facts(index);
            let changed = edit.start_byte <= old.end
                && if insertion {
                    edit.start_byte > fact.padding_start
                        || (fact.spine && edit.start_byte == fact.padding_start)
                } else {
                    edit.old_end_byte > fact.padding_start
                };
            let points = &mut body.geometry[index as usize].points;
            let (start, start_point) = shift(old.start, points.0, edit);
            let (end, end_point) = shift(old.end, points.1, edit);
            *points = (start_point, end_point);
            let node = &mut body.nodes[index as usize];
            node.start = start;
            node.end = end;
            if changed {
                node.flags |= FLAG_HAS_CHANGES;
            }
        }
        body.edit.shift(edit);
        if let Some(checkpoints) = &mut body.scanner_checkpoints {
            checkpoints.edit(crate::scan::reuse::ByteEdit {
                start_byte: edit.start_byte,
                old_end_byte: edit.old_end_byte,
                new_end_byte: edit.new_end_byte,
                starts_line_boundary: edit.old_end_byte != 0
                    && edit.new_end_byte != 0
                    && edit.old_end_position.1 == 0
                    && edit.new_end_position.1 == 0,
            });
        }
        for range in body
            .search_fences
            .iter_mut()
            .map(|f| &mut f.range)
            .chain(body.query_parents.iter_mut().map(|(_, r)| r))
        {
            (range.start_byte, range.start_point) =
                shift(range.start_byte, range.start_point, edit);
            (range.end_byte, range.end_point) = shift(range.end_byte, range.end_point, edit);
        }
        for (i, range) in body.included_ranges.iter_mut().enumerate() {
            let start = |point| shift_window_boundary(range.start_byte, point, edit);
            let end = |point| {
                if range.end_byte == u32::MAX {
                    (range.end_byte, point)
                } else {
                    shift_window_boundary(range.end_byte, point, edit)
                }
            };
            if let Some(points) = body.window_points.get_mut(i) {
                *points = (start(points.0).1, end(points.1).1);
            }
            (range.start_byte, range.start_point) = start(range.start_point);
            (range.end_byte, range.end_point) = end(range.end_point);
        }
    }

    /// Syntactic changes between two revisions, in the new coordinate system.
    /// Apply the input edits to the old tree before calling this method. Changes
    /// to token text alone (such as replacing one number with another) are not
    /// syntactic changes and do not produce ranges.
    pub fn changed_ranges(&self, new: &Tree<'_>) -> impl Iterator<Item = Range> {
        collect_changed_ranges(self, new, None)
            .unwrap_or_default()
            .into_iter()
    }

    /// Compare privately under the same caller-owned permission as parsing.
    ///
    /// The new revision supplies the reconciliation coordinates: its source is
    /// bound so `Reconcile` progress reports original points, and published
    /// ranges stay in the new coordinate system. Refusal publishes no partial
    /// ranges and leaves both trees unchanged.
    ///
    /// # Errors
    /// Returns [`crate::control::Refusal`] if `control` withholds permission.
    pub fn changed_ranges_with_control(
        &self,
        new: &Tree<'_>,
        control: &dyn Control,
    ) -> Result<impl Iterator<Item = Range>, crate::control::Refusal> {
        new.root().bind_control(control);
        if !control.checkpoint(Phase::Reconcile, new.root().start_byte()) {
            return Err(control.refusal());
        }
        match collect_changed_ranges(self, new, Some(control)) {
            Some(ranges) if control.checkpoint(Phase::Reconcile, new.root().end_byte()) => {
                Ok(ranges.into_iter())
            }
            _ => Err(control.refusal()),
        }
    }

    pub(crate) fn has_reuse_side_tables(&self) -> bool {
        !self.body.supertypes.is_empty()
            || !self.body.inherited_fields.is_empty()
            || !self.body.search_fences.is_empty()
            || !self.body.lookup_fields.is_empty()
    }

    /// Arena-indexed verdict: whether copying a node as a branch of direct,
    /// already-visible edges (each carrying the child's resolved field)
    /// makes the publish walk derive exactly this tree's side tables for it.
    ///
    /// Law: the publish walk derives supertype ancestry and inherited
    /// supertype fields per child, search fences per hidden leaf under a
    /// parent, and one lookup entry per raw field edge (first exposed child).
    /// A direct-edge copy yields no ancestry, no inherited field and no fence,
    /// and exactly one lookup entry per resolved child field (the first such
    /// child). So a node reproduces iff its children carry no supertype or
    /// inherited entry, it parents no fence, and its lookup entries equal
    /// that canonical set. This replaces the language-wide supertype and
    /// hidden-terminal reuse gates with a per-node fact. Evidence: json
    /// `{"a": 1}` publishes `_value` ancestry for the `number` under `pair`
    /// (query `(_value) @v` captures it), so `pair` does not reproduce while
    /// the key `"a"` does; the hidden-token fixture `aaq, bbq` fences `q`
    /// under `item`, so `item` does not reproduce while `word` does.
    pub(crate) fn reproducible_nodes(&self, control: Option<&dyn Control>) -> Option<Vec<bool>> {
        let body = &self.body;
        let at = self.root().start_byte();
        let permit = |work| charge(control, Phase::Reconcile, at, work);
        if !permit(body.nodes.len()) {
            return None;
        }
        let mut ok = vec![true; body.nodes.len()];
        let parent_of = |child: u32| {
            body.nodes
                .get(child as usize)
                .map_or(u32::MAX, |node| node.parent)
        };
        let ancestry = body.supertypes.iter().map(|entry| entry.0);
        let inherited = body.inherited_fields.iter().map(|entry| entry.0);
        for child in ancestry.chain(inherited) {
            if !permit(1) {
                return None;
            }
            if let Some(slot) = ok.get_mut(parent_of(child) as usize) {
                *slot = false;
            }
        }
        for fence in &body.search_fences {
            if !permit(1) {
                return None;
            }
            if let Some(slot) = ok.get_mut(fence.parent as usize) {
                *slot = false;
            }
        }
        let mut copy: Vec<(u32, FieldId, u32)> = Vec::new();
        for (parent, node) in body.nodes.iter().enumerate() {
            if !permit(1) {
                return None;
            }
            for offset in 0..node.child_count {
                if !permit(1) {
                    return None;
                }
                let child = body.children[(node.first_child + offset) as usize];
                let info = body.nodes[child as usize];
                if info.field != 0 && info.flags & FLAG_EXTRA == 0 {
                    copy.push((u32::try_from(parent).unwrap_or(u32::MAX), info.field, child));
                }
            }
        }
        if !sort_charged(&mut copy, |&entry| entry, control, Phase::Reconcile, at)
            || !permit(copy.len())
        {
            return None;
        }
        copy.dedup_by_key(|entry| (entry.0, entry.1));
        let real = &body.lookup_fields;
        let (mut i, mut j) = (0, 0);
        while i < copy.len() || j < real.len() {
            let parent = match (copy.get(i), real.get(j)) {
                (Some(a), Some(b)) => a.0.min(b.0),
                (Some(a), None) => a.0,
                (None, Some(b)) => b.0,
                (None, None) => break,
            };
            let (from_copy, from_real) = (i, j);
            while i < copy.len() && copy[i].0 == parent {
                if !permit(1) {
                    return None;
                }
                i += 1;
            }
            while j < real.len() && real[j].0 == parent {
                if !permit(1) {
                    return None;
                }
                j += 1;
            }
            if copy[from_copy..i] != real[from_real..j]
                && let Some(slot) = ok.get_mut(parent as usize)
            {
                *slot = false;
            }
        }
        Some(ok)
    }
}

type Signature = (u16, u16, u16, bool, bool, bool);

#[derive(Clone, Copy)]
struct Cover {
    syntax: Signature,
    identity: usize,
    start: u32,
    edited_spine: bool,
    changed: bool,
}
#[derive(Clone, Copy)]
struct Event {
    at: u32,
    side: usize,
    begin: bool,
    key: (u32, u32),
    signature: Cover,
}

fn collect_changed_ranges(
    old: &Tree<'_>,
    new: &Tree<'_>,
    control: Option<&dyn Control>,
) -> Option<Vec<Range>> {
    // Compare the grammatical ancestry covering each byte interval, not
    // corresponding child indices. One edited token can cover several new
    // tokens: json insert-comma changes only the comma, not the following
    // number. Endpoints from both trees partition all such intervals.
    let mut events = Vec::new();
    events_for(old.root(), 0, &mut events, control)?;
    events_for(new.root(), 1, &mut events, control)?;
    let sort_byte = events.first().map_or(0, |event| event.at);
    // Equal-`at` events touch distinct (side, key) slots, so sort stability
    // cannot change the sweep below.
    if !sort_charged(&mut events, |e| e.at, control, Phase::Reconcile, sort_byte) {
        return None;
    }
    let mut active = [
        std::collections::BTreeMap::new(),
        std::collections::BTreeMap::new(),
    ];
    let mut result: Vec<Range> = Vec::new();
    let mut i = 0;
    while i < events.len() {
        let start = events[i].at;
        // A changed old node ending here absorbed the edit into a visible
        // token (`[1` insert `9` at 1: `[` ends at 2). A new node that merely
        // starts earlier than its old pair is then still the same continuation.
        let mut absorbed = false;
        while i < events.len() && events[i].at == start {
            if !charge(control, Phase::Reconcile, start, 1) {
                return None;
            }
            let e = events[i];
            if !e.begin && e.side == 0 && e.signature.changed {
                absorbed = true;
            }
            if e.begin {
                active[e.side].insert(e.key, e.signature);
            } else {
                active[e.side].remove(&e.key);
            }
            i += 1;
        }
        let Some(next) = events.get(i) else { break };
        if signatures_equal(&active[0], &active[1], control, start, absorbed)? {
            continue;
        }
        let end = next.at;
        if !charge(control, Phase::Reconcile, end, 1) {
            return None;
        }
        let end_point = if end > new.root().end_byte() && end == old.root().end_byte() {
            old.root().end_point()
        } else {
            new.coordinate(end, true)
        };
        if let Some(last) = result.last_mut().filter(|r| r.end_byte == start) {
            last.end_byte = end;
            last.end_point = end_point;
        } else {
            result.push(Range {
                start_byte: start,
                end_byte: end,
                start_point: new.coordinate(start, false),
                end_point,
            });
        }
    }
    Some(result)
}

fn signatures_equal(
    old: &std::collections::BTreeMap<(u32, u32), Cover>,
    new: &std::collections::BTreeMap<(u32, u32), Cover>,
    control: Option<&dyn Control>,
    byte: u32,
    absorbed: bool,
) -> Option<bool> {
    if old.len() != new.len() {
        return Some(false);
    }
    for (left, right) in old.values().zip(new.values()) {
        if !charge(control, Phase::Reconcile, byte, 1) {
            return None;
        }
        // Overlap within the same relocated subtree is not a synchronization
        // point. The edited leading spine can still cover the shared prefix.
        // A new node that starts before the old node has swallowed the edit
        // only when neither cover is the edited spine that already owns that
        // shift. The spine's earlier start is the insertion in front of it
        // (`x = 1\n` + `z` at 0 stays `0..1`); a non-spine node that starts
        // earlier has taken a byte it does not own (`x <- 1\n` + `z` at 7
        // stays changed through the statement). A changed old token ending
        // here already owns the bytes (`[1` + `9` at 1 stays `1..2`).
        let swallowed = !(right.start >= left.start
            || left.edited_spine
            || right.edited_spine
            || absorbed && left.start == byte);
        if left.syntax != right.syntax
            || left.identity == right.identity
                && left.start != right.start
                && !left.edited_spine
                && !right.edited_spine
            || swallowed
        {
            return Some(false);
        }
    }
    Some(true)
}

fn events_for(
    root: NodeRef<'_, '_>,
    side: usize,
    events: &mut Vec<Event>,
    control: Option<&dyn Control>,
) -> Option<()> {
    let mut work = vec![(root, 0_u32)];
    let mut order = 0_u32;
    while let Some((node, depth)) = work.pop() {
        if !charge(control, Phase::Reconcile, node.start_byte(), 1) {
            return None;
        }
        let key = (depth, order);
        order = order.saturating_add(1);
        if node.start_byte() < node.end_byte() {
            let signature = (
                node.kind_id(),
                node.grammar_id(),
                node.field_id(),
                node.is_named(),
                node.is_extra(),
                node.is_missing(),
            );
            for (at, begin) in [(node.start_byte(), true), (node.end_byte(), false)] {
                if !charge(control, Phase::Reconcile, at, 1) {
                    return None;
                }
                events.push(Event {
                    at,
                    side,
                    begin,
                    key,
                    signature: Cover {
                        syntax: signature,
                        identity: node.id(),
                        start: node.start_byte(),
                        edited_spine: node.has_changes()
                            && node.tree.body.edit.facts(node.index()).spine,
                        changed: node.has_changes(),
                    },
                });
            }
        }
        for child in node.children().rev() {
            if !charge(control, Phase::Reconcile, child.start_byte(), 1) {
                return None;
            }
            work.push((child, depth.saturating_add(1)));
        }
    }
    Some(())
}
