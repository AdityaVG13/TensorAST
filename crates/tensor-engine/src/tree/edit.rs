//! Edits relocate the old tree, not its syntax. Reparsing may therefore use a
//! full parse while remaining observably equivalent to parsing without reuse.
use super::{
    FLAG_EXTRA, FLAG_HAS_CHANGES, FieldId, InputEdit, Node, NodeRef, Point, Projection, Range,
    SymbolId, Tree, ref_add_point, ref_sub_point,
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

    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            nodes: Vec::with_capacity(capacity),
        }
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
            let (start, start_point) = relocate(old.start, points.0, edit);
            let (end, end_point) = relocate(old.end, points.1, edit);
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
                relocate(range.start_byte, range.start_point, edit);
            (range.end_byte, range.end_point) = relocate(range.end_byte, range.end_point, edit);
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
            || !self.body.extra_aliases.is_empty()
    }

    /// Public form of the alias a public extra borrows from its next
    /// structural raw sibling.
    fn borrowed_alias(&self, index: u32) -> Option<SymbolId> {
        let aliases = &self.body.extra_aliases;
        let at = aliases.binary_search_by_key(&index, |&(node, _)| node).ok()?;
        aliases[at].1.map(|alias| self.language.public_symbol(alias))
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
    /// inherited entry, it parents no fence, its lookup entries equal
    /// that canonical set, and each extra child already borrows the alias of
    /// its next non-extra child. This replaces the language-wide supertype and
    /// hidden-terminal reuse gates with a per-node fact. Evidence: json
    /// `{"a": 1}` publishes `_value` ancestry for the `number` under `pair`
    /// (query `(_value) @v` captures it), so `pair` does not reproduce while
    /// the key `"a"` does; the hidden-token fixture `aaq, bbq` fences `q`
    /// under `item`, so `item` does not reproduce while `word` does.
    #[allow(clippy::too_many_lines)]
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
        // `reuse::forge_into` lends each extra the alias of the next non-extra
        // public child; the raw order may have lent another one, or none.
        for (parent, node) in body.nodes.iter().enumerate() {
            let mut ahead = None;
            for offset in (0..node.child_count).rev() {
                if !permit(1) {
                    return None;
                }
                let child = NodeRef {
                    tree: self,
                    index: body.children[(node.first_child + offset) as usize],
                    projection: None,
                };
                if !child.is_extra() {
                    ahead = (child.grammar_id() != child.symbol()).then(|| child.symbol());
                } else if self.borrowed_alias(child.index) != ahead
                    && let Some(slot) = ok.get_mut(parent)
                {
                    *slot = false;
                }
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

type Length = (u32, Point);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Comparison {
    Differs,
    MayDiffer,
    Matches,
}

/// One raw child: a public node, a hidden leaf kept as its search fence, or
/// the hidden end-of-input token that closes the root and owns its trailing
/// padding.
#[derive(Clone, Copy)]
enum Slot {
    Node(u32),
    Fence(usize),
    Eof,
}

#[derive(Clone, Copy)]
struct Entry {
    slot: Slot,
    child_index: usize,
}

/// Raw sibling order of a published tree. Hidden rules stay flattened, but
/// every hidden leaf returns as its search fence in front of the public child
/// it preceded, so the reference walk stops at the same leaf ends.
struct RawOrder<'a, 'l> {
    tree: &'a Tree<'l>,
    offsets: Vec<usize>,
    slots: Vec<Slot>,
}

impl<'a, 'l> RawOrder<'a, 'l> {
    fn new(tree: &'a Tree<'l>, control: Option<&dyn Control>) -> Option<Self> {
        let body = &tree.body;
        let fences = &body.search_fences;
        let at = tree.root().start_byte();
        if !charge(
            control,
            Phase::Reconcile,
            at,
            body.nodes.len().saturating_add(fences.len()),
        ) {
            return None;
        }
        let key = |&i: &usize| (fences[i].parent, fences[i].before_child);
        let mut order: Vec<usize> = (0..fences.len()).collect();
        if !sort_charged(&mut order, key, control, Phase::Reconcile, at) {
            return None;
        }
        let mut offsets = Vec::with_capacity(body.nodes.len().saturating_add(1));
        let mut slots = Vec::with_capacity(body.children.len().saturating_add(fences.len()));
        let mut pending = order.into_iter().peekable();
        for (index, node) in body.nodes.iter().enumerate() {
            offsets.push(slots.len());
            for offset in 0..=node.child_count {
                while let Some(&fence) = pending.peek() {
                    let (parent, before) = key(&fence);
                    if parent as usize > index || parent as usize == index && before > offset {
                        break;
                    }
                    if parent as usize == index {
                        slots.push(Slot::Fence(fence));
                    }
                    pending.next();
                }
                if offset < node.child_count {
                    slots.push(Slot::Node(
                        body.children[(node.first_child + offset) as usize],
                    ));
                }
            }
            if index == body.root as usize {
                slots.push(Slot::Eof);
            }
        }
        offsets.push(slots.len());
        Some(Self {
            tree,
            offsets,
            slots,
        })
    }

    fn children(&self, node: u32) -> &[Slot] {
        let index = node as usize;
        match (self.offsets.get(index), self.offsets.get(index + 1)) {
            (Some(&from), Some(&to)) => &self.slots[from..to],
            _ => &[],
        }
    }

    fn node(&self, index: u32) -> NodeRef<'a, 'l> {
        NodeRef {
            tree: self.tree,
            index,
            projection: None,
        }
    }

    fn start(&self, slot: Slot) -> Length {
        match slot {
            Slot::Node(index) => {
                let node = self.node(index);
                (node.start_byte(), node.start_point())
            }
            Slot::Fence(fence) => {
                let range = self.tree.body.search_fences[fence].range;
                (range.start_byte, range.start_point)
            }
            Slot::Eof => self.end(slot),
        }
    }

    fn end(&self, slot: Slot) -> Length {
        match slot {
            Slot::Node(index) => {
                let node = self.node(index);
                (node.end_byte(), node.end_point())
            }
            Slot::Fence(fence) => {
                let range = self.tree.body.search_fences[fence].range;
                (range.end_byte, range.end_point)
            }
            Slot::Eof => self.end(Slot::Node(self.tree.body.root)),
        }
    }

    fn position(&self, node: u32) -> u32 {
        self.tree.body.edit.facts(node).padding_start
    }

    /// Where a slot's leading padding begins: a node records it, any other
    /// slot follows the previous raw sibling directly.
    fn padding_start(&self, slot: Slot, previous: Slot) -> u32 {
        match slot {
            Slot::Node(index) => self.position(index),
            Slot::Fence(_) | Slot::Eof => self.end(previous).0,
        }
    }

    /// The reference walk also sees an extra hidden leaf as visible when the
    /// next structural sibling is aliased: the extra shares its child index.
    fn visible(&self, slot: Slot) -> bool {
        match slot {
            Slot::Node(_) => true,
            Slot::Fence(fence) => self.tree.body.search_fences[fence].alias.is_some(),
            Slot::Eof => false,
        }
    }

    /// Public and grammar symbol of a visible slot, plus the alias a public
    /// extra borrows, compared as the reference compares alias and symbol.
    fn identity(&self, slot: Slot) -> (SymbolId, SymbolId, Option<SymbolId>) {
        match slot {
            Slot::Node(index) => {
                let node = self.node(index);
                (node.kind_id(), node.grammar_id(), self.tree.borrowed_alias(index))
            }
            Slot::Fence(fence) => {
                let fence = &self.tree.body.search_fences[fence];
                (fence.alias.unwrap_or(fence.symbol), fence.symbol, None)
            }
            Slot::Eof => (0, 0, None),
        }
    }
}

/// The reference changed-range iterator over one raw order.
struct Walker<'r, 'a, 'l> {
    raw: &'r RawOrder<'a, 'l>,
    stack: Vec<Entry>,
    visible_depth: usize,
    in_padding: bool,
}

impl<'r, 'a, 'l> Walker<'r, 'a, 'l> {
    fn new(raw: &'r RawOrder<'a, 'l>) -> Self {
        Self {
            raw,
            stack: vec![Entry {
                slot: Slot::Node(raw.tree.body.root),
                child_index: 0,
            }],
            visible_depth: 1,
            in_padding: false,
        }
    }

    fn done(&self) -> bool {
        self.stack.is_empty()
    }

    fn top_visible(&self) -> bool {
        self.stack
            .last()
            .is_some_and(|entry| self.raw.visible(entry.slot))
    }

    fn end(&self) -> Length {
        match self.stack.last() {
            Some(entry) if self.in_padding => self.raw.start(entry.slot),
            Some(entry) => self.raw.end(entry.slot),
            None => (u32::MAX, (u32::MAX, u32::MAX)),
        }
    }

    fn visible_slot(&self) -> Option<Slot> {
        let top = self.stack.len().checked_sub(1)?;
        let top = if self.in_padding {
            top.checked_sub(1)?
        } else {
            top
        };
        self.stack[..=top]
            .iter()
            .rev()
            .map(|entry| entry.slot)
            .find(|&slot| self.raw.visible(slot))
    }

    fn ascend(&mut self) {
        let Some(entry) = self.stack.last() else {
            return;
        };
        if self.raw.visible(entry.slot) && !self.in_padding {
            self.visible_depth = self.visible_depth.saturating_sub(1);
        }
        if entry.child_index > 0 {
            self.in_padding = false;
        }
        self.stack.pop();
    }

    fn descend(&mut self, goal: u32, control: Option<&dyn Control>) -> Option<bool> {
        if self.in_padding {
            return Some(false);
        }
        while let Some(&Entry {
            slot: Slot::Node(parent),
            ..
        }) = self.stack.last()
        {
            if !charge(control, Phase::Reconcile, goal, 1) {
                return None;
            }
            let children = self.raw.children(parent);
            let child_index = children.partition_point(|&slot| self.raw.end(slot).0 <= goal);
            let Some(&slot) = children.get(child_index) else {
                return Some(false);
            };
            self.stack.push(Entry { slot, child_index });
            if self.raw.visible(slot) {
                if self.raw.start(slot).0 > goal {
                    self.in_padding = true;
                } else {
                    self.visible_depth += 1;
                }
                return Some(true);
            }
        }
        Some(false)
    }

    fn advance(&mut self, control: Option<&dyn Control>) -> Option<()> {
        if self.in_padding {
            self.in_padding = false;
            if self.top_visible() {
                self.visible_depth += 1;
            } else {
                self.descend(0, control)?;
            }
            return Some(());
        }
        loop {
            if self.top_visible() {
                self.visible_depth = self.visible_depth.saturating_sub(1);
            }
            let Some(entry) = self.stack.pop() else {
                return Some(());
            };
            let Some(&Entry {
                slot: Slot::Node(parent),
                ..
            }) = self.stack.last()
            else {
                return Some(());
            };
            if !charge(control, Phase::Reconcile, self.raw.end(entry.slot).0, 1) {
                return None;
            }
            let child_index = entry.child_index + 1;
            if let Some(&slot) = self.raw.children(parent).get(child_index) {
                self.stack.push(Entry { slot, child_index });
                if !self.raw.visible(slot) {
                    self.descend(0, control)?;
                } else if self.raw.start(slot).0 > self.raw.padding_start(slot, entry.slot) {
                    self.in_padding = true;
                } else {
                    self.visible_depth += 1;
                }
                return Some(());
            }
        }
    }
}

fn compare(old: &Walker<'_, '_, '_>, new: &Walker<'_, '_, '_>) -> Comparison {
    let (old_slot, new_slot) = match (old.visible_slot(), new.visible_slot()) {
        (None, None) => return Comparison::Matches,
        (Some(old), Some(new)) => (old, new),
        _ => return Comparison::Differs,
    };
    if old.raw.identity(old_slot) != new.raw.identity(new_slot) {
        return Comparison::Differs;
    }
    let (Slot::Node(old_index), Slot::Node(new_index)) = (old_slot, new_slot) else {
        return Comparison::MayDiffer;
    };
    let (old_node, new_node) = (old.raw.node(old_index), new.raw.node(new_index));
    let size = |node: &NodeRef<'_, '_>| node.end_byte().saturating_sub(node.start_byte());
    if old.raw.position(old_index) != new.raw.position(new_index)
        || old_node.is_error()
        || size(&old_node) != size(&new_node)
        || old_node.has_error()
        || new_node.has_error()
        || old_node.has_changes()
    {
        Comparison::MayDiffer
    } else {
        Comparison::Matches
    }
}

fn add_range(ranges: &mut Vec<Range>, start: Length, end: Length) {
    if let Some(last) = ranges.last_mut()
        && start.0 <= last.end_byte
    {
        last.end_byte = end.0;
        last.end_point = end.1;
        return;
    }
    if start.0 < end.0 {
        ranges.push(Range {
            start_byte: start.0,
            end_byte: end.0,
            start_point: start.1,
            end_point: end.1,
        });
    }
}

fn earlier(left: Length, right: Length) -> Length {
    if left.0 < right.0 { left } else { right }
}

fn included_differences(
    old: &[Range],
    new: &[Range],
    control: Option<&dyn Control>,
) -> Option<Vec<Range>> {
    let mut differences = Vec::new();
    let (mut old_index, mut new_index) = (0, 0);
    let (mut in_old, mut in_new) = (false, false);
    let mut current: Length = (0, (0, 0));
    let bound = |ranges: &[Range], index: usize, inside: bool| match ranges.get(index) {
        Some(range) if inside => (range.end_byte, range.end_point),
        Some(range) => (range.start_byte, range.start_point),
        None => (u32::MAX, (u32::MAX, u32::MAX)),
    };
    while old_index < old.len() || new_index < new.len() {
        // A single token can span arbitrarily many windows. RawOrder's
        // node and fence charges cannot cover this independent boundary walk.
        if !charge(control, Phase::Reconcile, current.0, 1) {
            return None;
        }
        let next_old = bound(old, old_index, in_old);
        let next_new = bound(new, new_index, in_new);
        let next = earlier(next_old, next_new);
        if in_old != in_new {
            add_range(&mut differences, current, next);
        }
        if next_old.0 <= next_new.0 {
            old_index += usize::from(in_old);
            in_old = !in_old;
        }
        if next_new.0 <= next_old.0 {
            new_index += usize::from(in_new);
            in_new = !in_new;
        }
        current = next;
    }
    Some(differences)
}

/// Port of the reference `ts_subtree_get_changed_ranges`: walk both trees in
/// lockstep by position, descending where subtrees may differ and recording
/// the spans where the visible nodes at the same position differ.
fn collect_changed_ranges(
    old: &Tree<'_>,
    new: &Tree<'_>,
    control: Option<&dyn Control>,
) -> Option<Vec<Range>> {
    let old_raw = RawOrder::new(old, control)?;
    let new_raw = RawOrder::new(new, control)?;
    let differences = included_differences(
        &old.body.included_ranges,
        &new.body.included_ranges,
        control,
    )?;
    let mut old_walk = Walker::new(&old_raw);
    let mut new_walk = Walker::new(&new_raw);
    let mut result = Vec::new();
    let old_root = Slot::Node(old.body.root);
    let new_root = Slot::Node(new.body.root);
    let mut position = old_raw.start(old_root);
    let mut next = new_raw.start(new_root);
    if position.0 < next.0 {
        add_range(&mut result, position, next);
        position = next;
    } else if position.0 > next.0 {
        add_range(&mut result, next, position);
        next = position;
    }
    let mut difference = 0;
    loop {
        if !charge(control, Phase::Reconcile, position.0, 1) {
            return None;
        }
        while differences
            .get(difference)
            .is_some_and(|range| range.end_byte <= position.0)
        {
            if !charge(control, Phase::Reconcile, position.0, 1) {
                return None;
            }
            difference += 1;
        }
        let mut comparison = compare(&old_walk, &new_walk);
        let old_end = old_walk.end().0;
        if comparison == Comparison::Matches
            && differences
                .get(difference)
                .is_some_and(|range| range.start_byte < old_end)
        {
            comparison = Comparison::MayDiffer;
        }
        let mut changed = false;
        match comparison {
            Comparison::Matches => next = old_walk.end(),
            Comparison::MayDiffer => {
                if old_walk.descend(position.0, control)? {
                    if !new_walk.descend(position.0, control)? {
                        changed = true;
                        next = old_walk.end();
                    }
                } else if new_walk.descend(position.0, control)? {
                    changed = true;
                    next = new_walk.end();
                } else {
                    next = earlier(old_walk.end(), new_walk.end());
                }
            }
            Comparison::Differs => {
                changed = true;
                next = earlier(old_walk.end(), new_walk.end());
            }
        }
        for walk in [&mut old_walk, &mut new_walk] {
            while !walk.done() && walk.end().0 <= next.0 {
                walk.advance(control)?;
            }
        }
        while old_walk.visible_depth > new_walk.visible_depth && !old_walk.done() {
            old_walk.ascend();
        }
        while new_walk.visible_depth > old_walk.visible_depth && !new_walk.done() {
            new_walk.ascend();
        }
        if changed {
            add_range(&mut result, position, next);
        }
        position = next;
        if old_walk.done() || new_walk.done() {
            break;
        }
    }
    let old_size = old_raw.end(old_root);
    let new_size = new_raw.end(new_root);
    if old_size.0 < new_size.0 {
        add_range(&mut result, old_size, new_size);
    } else if new_size.0 < old_size.0 {
        add_range(&mut result, new_size, old_size);
    }
    Some(result)
}
