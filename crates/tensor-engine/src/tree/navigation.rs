//! Public navigation uses flattened children; range searches also retain the
//! ordering of hidden leaves that can fence off a later public descendant.
use super::{FLAG_HAS_CHANGES, FLAG_NESTED, FieldId, NodeRef, Point, Range, StateId, SymbolId, TreeCursor};

impl<'t, 'l> NodeRef<'t, 'l> {
    /// Public kind id (after aliasing).
    #[must_use]
    pub fn kind_id(&self) -> SymbolId {
        self.symbol()
    }
    /// Symbol of the underlying grammar rule, before aliasing.
    #[must_use]
    pub fn grammar_id(&self) -> SymbolId {
        if self.node().grammar_symbol == 0 {
            self.node().symbol
        } else {
            self.node().grammar_symbol
        }
    }
    /// Name of the underlying grammar rule.
    #[must_use]
    pub fn grammar_name(&self) -> &'t str {
        self.tree.language.symbol_name(self.grammar_id())
    }
    /// Whether an edit touched this node or its leading padding.
    #[must_use]
    pub fn has_changes(&self) -> bool {
        self.node().flags & FLAG_HAS_CHANGES != 0
    }
    /// Grammar-state provenance before this node; older artifacts retain engine numbering.
    #[must_use]
    pub fn parse_state(&self) -> StateId {
        if self.tree.language.public_states.is_empty() {
            self.node().parse_state
        } else {
            u32::from(self.node().public_states.entry.id())
        }
    }
    /// Grammar-state continuation, independent of the execution continuation.
    #[must_use]
    pub fn next_parse_state(&self) -> StateId {
        if self.tree.language.public_states.is_empty() {
            self.node().next_parse_state
        } else {
            u32::from(self.node().public_states.exit.id())
        }
    }
    pub(crate) fn execution_parse_state(&self) -> StateId {
        self.node().parse_state
    }
    pub(crate) fn execution_next_parse_state(&self) -> StateId {
        self.node().next_parse_state
    }
    pub(crate) fn public_node_states(&self) -> crate::states::NodeStates {
        self.node().public_states
    }
    /// Membership in an actual hidden supertype ancestry, not a global subtype list.
    #[must_use]
    pub fn has_supertype(&self, supertype: SymbolId) -> bool {
        self.tree
            .body
            .supertypes
            .binary_search(&(self.index, supertype))
            .is_ok()
    }
    /// Byte and point range.
    #[must_use]
    pub fn range(&self) -> Range {
        Range {
            start_byte: self.start_byte(),
            end_byte: self.end_byte(),
            start_point: self.start_point(),
            end_point: self.end_point(),
        }
    }
    /// Half-open byte range.
    #[must_use]
    pub fn byte_range(&self) -> std::ops::Range<u32> {
        self.start_byte()..self.end_byte()
    }
    /// Start point, using the reference API spelling.
    #[must_use]
    pub fn start_position(&self) -> Point {
        self.start_point()
    }
    /// End point, using the reference API spelling.
    #[must_use]
    pub fn end_position(&self) -> Point {
        self.end_point()
    }
    /// All children, including anonymous tokens and extras, in source order.
    pub fn children(&self) -> impl DoubleEndedIterator<Item = Self> + 't {
        let parent = *self;
        (0..self.child_count()).filter_map(move |i| parent.child(i))
    }
    /// Named children, including named extras, in source order.
    pub fn named_children(&self) -> impl DoubleEndedIterator<Item = Self> + 't {
        self.children().filter(Self::is_named)
    }
    /// Number of named children (extras are not filtered out).
    #[must_use]
    pub fn named_child_count(&self) -> u32 {
        u32::try_from(self.named_children().count()).unwrap_or(u32::MAX)
    }
    /// Named child at the given named-child index.
    #[must_use]
    pub fn named_child(&self, index: u32) -> Option<Self> {
        self.named_children().nth(index as usize)
    }
    /// Index of this node in its parent's public children.
    fn child_index(&self) -> Option<u32> {
        let parent = self.parent()?;
        let ord = self.tree.body.geometry[self.index as usize].child_ordinal;
        if parent.child(ord).is_some_and(|c| c.index == self.index) {
            return Some(ord);
        }
        parent
            .children()
            .position(|n| n.index == self.index)
            .and_then(|i| u32::try_from(i).ok())
    }
    /// Next public sibling.
    #[must_use]
    pub fn next_sibling(&self) -> Option<Self> {
        if self.projection.is_some() {
            return self.projected_next();
        }
        let p = self.parent()?;
        // Entirely deleted, zero-total-size subtrees do not stop a forward walk;
        // prev_sibling and the cursor still visit them. Oracle: missing.api
        // (number before a MISSING `]` has no next sibling, `]` has a prev) and
        // replace-all.edit.
        (self.child_index()? + 1..p.child_count())
            .filter_map(|i| p.child(i))
            .find(|n| n.end_byte() > self.end_byte())
    }
    /// Previous public sibling.
    #[must_use]
    pub fn prev_sibling(&self) -> Option<Self> {
        if self.projection.is_some() {
            return self.projected_prev();
        }
        self.parent()?.child(self.child_index()?.checked_sub(1)?)
    }

    /// Sibling before `node`, by stored arena position.
    fn stored_prev_sibling(node: Self) -> Option<Self> {
        let parent = node.stored_parent()?;
        let index = node.stored_child_index()?;
        parent.stored_child(index.checked_sub(1)?)
    }

    /// Deepest node whose stored range contains `[start, end)`, searched from
    /// this tree's root with the same last-fit descent as descendant lookups.
    fn deepest_covering(&self, start: u32, end: u32) -> Self {
        let mut node = self.tree.root();
        loop {
            let mut next = None;
            for child in node.stored_children() {
                if child.stored_start() <= start && end <= child.stored_end() {
                    next = Some(child);
                }
            }
            match next {
                Some(child) => node = child,
                None => return node,
            }
        }
    }

    /// Stored preorder nodes of the whole tree.
    fn preorder(&self) -> Vec<Self> {
        let mut out = Vec::new();
        let mut stack = vec![self.tree.root()];
        while let Some(node) = stack.pop() {
            out.push(node);
            let children: Vec<_> = node.stored_children().collect();
            stack.extend(children.into_iter().rev());
        }
        out
    }

    /// Reference parent of an edited handle.
    ///
    /// The covering node is the parent unless it is a leaf or the handle
    /// itself; a covering sibling before the handle wins, and a covering root
    /// child is returned directly (verified against external reference observations).
    pub(super) fn projected_parent(&self) -> Option<Self> {
        let root = self.tree.root();
        if self.index == root.index {
            return None;
        }
        let (start, end) = (self.start_byte(), self.end_byte());
        let found = self.deepest_covering(start, end);
        if found.index == root.index {
            return Some(root);
        }
        if found.index == self.index || found.node().child_count == 0 {
            return found.stored_parent();
        }
        let owner = self.stored_parent();
        let found_parent = found.stored_parent();
        if let (Some(owner), Some(found_parent)) = (owner, found_parent)
            && owner.index == found_parent.index
        {
            if found_parent.index == root.index {
                return Some(found);
            }
            if found.index < self.index {
                return Some(found);
            }
            return Some(found_parent);
        }
        Some(found)
    }

    /// Reference next sibling of an edited handle: the first following sibling
    /// whose stored end is past the handle's end.
    fn projected_next(&self) -> Option<Self> {
        let parent = self.projected_parent()?;
        let (start, end) = (self.start_byte(), self.end_byte());
        let mut after = 0;
        for (i, child) in parent.stored_children().enumerate() {
            if child.stored_start() <= start && end <= child.stored_end() {
                after = i + 1;
            }
        }
        parent
            .stored_children()
            .skip(after)
            .find(|child| child.stored_end() > end)
    }

    /// Reference previous sibling of an edited handle.
    ///
    /// An internal handle before its own parent's end follows the stored
    /// sibling before the covering node of the largest end below its own end.
    /// A leaf handle prefers the stored node exactly at its coordinates, then
    /// its own sibling list, then the last sibling starting before it (verified
    /// against external reference observations).
    fn projected_prev(&self) -> Option<Self> {
        let root = self.tree.root();
        if self.index == root.index {
            return None;
        }
        let (start, end) = (self.start_byte(), self.end_byte());
        let parent = self.projected_parent();
        let owner = self.stored_parent();
        if self.node().child_count != 0 {
            if let (Some(owner), Some(parent)) = (owner, parent)
                && owner.index != root.index
                && owner.index == parent.index
            {
                return Self::stored_prev_sibling(*self);
            }
            let covered: Vec<_> = self
                .preorder()
                .into_iter()
                .filter(|node| {
                    node.index != root.index && !node.is_within(self) && node.stored_end() < end
                })
                .collect();
            let last = covered.iter().map(Self::stored_end).max()?;
            return covered
                .into_iter()
                .filter(|node| node.stored_end() == last)
                .min_by_key(Self::stored_depth);
        }
        let exact = self.preorder().into_iter().find(|node| {
            node.index != self.index && node.stored_start() == start && node.stored_end() == end
        });
        if let Some(exact) = exact {
            if exact.node().child_count != 0
                && parent.is_some_and(|parent| parent.index == exact.index)
            {
                return exact.stored_child(0);
            }
            if let (Some(owner), Some(exact_owner)) = (owner, exact.stored_parent())
                && owner.index == exact_owner.index
                && self.index < exact.index
            {
                return Self::stored_prev_sibling(*self);
            }
            return Self::stored_prev_sibling(exact);
        }
        let parent = parent?;
        let mut before = None;
        for child in parent.stored_children() {
            if child.index != self.index && child.stored_end() <= start {
                before = Some(child);
            }
        }
        if before.is_some() {
            return before;
        }
        for child in parent.stored_children() {
            if child.index != self.index && child.stored_start() < start {
                before = Some(child);
            }
        }
        before
    }
    /// Next named sibling, including extras.
    #[must_use]
    pub fn next_named_sibling(&self) -> Option<Self> {
        let mut n = self.next_sibling();
        while let Some(sibling) = n {
            if sibling.is_named() {
                return n;
            }
            n = sibling.next_sibling();
        }
        None
    }
    /// Previous named sibling, including extras.
    #[must_use]
    pub fn prev_named_sibling(&self) -> Option<Self> {
        let mut n = self.prev_sibling();
        while let Some(sibling) = n {
            if sibling.is_named() {
                return n;
            }
            n = sibling.prev_sibling();
        }
        None
    }
    /// First field result. Unlike the cursor's edge projection, inherited
    /// entries cross grammar-hidden children even when an alias exposes them,
    /// but only a child of the receiver's own production: an alias reached
    /// through a flattened hidden node is a boundary (reference scratch
    /// grammars: `outer: _mid`, `_mid: alias(_hid, box)` hides `_hid`'s
    /// fields from the parent, as do repeats and supertypes). An ERROR has no
    /// production, so it answers no lookup even where the cursor still labels
    /// its children (reference: every ERROR across 14 grammars' corpora).
    #[must_use]
    pub fn child_by_field_id(&self, field: FieldId) -> Option<Self> {
        self.lookup_field_with(field, || true).continue_value().flatten()
    }

    pub(crate) fn lookup_field_with(
        &self,
        field: FieldId,
        mut permit: impl FnMut() -> bool,
    ) -> std::ops::ControlFlow<(), Option<Self>> {
        use std::ops::ControlFlow::{Break, Continue};
        if field == 0 || self.is_error() {
            return Continue(None);
        }
        let mut work = vec![(*self, 0, true)];
        while let Some((parent, position, hidden_fields)) = work.pop() {
            let Some(child) = parent.child(position) else { continue };

            if !permit() {
                return Break(());
            }
            work.push((parent, position + 1, hidden_fields));
            if child.extra_scoped() {
                continue;
            }
            // Test direct results at their position in the public child order,
            // retaining earlier inherited lookups through alias-visible nodes.
            if let Ok(at) = self
                .tree
                .body
                .lookup_fields
                .binary_search_by_key(&(child.node().parent, field), |entry| (entry.0, entry.1))
                && self.tree.body.lookup_fields[at].2 == child.index
            {
                return Continue(Some(child));
            }
            let inherited = self
                .tree
                .body
                .inherited_fields
                .binary_search(&(child.index, field))
                .is_ok();
            if child.field_id() == field && !inherited {
                return Continue(Some(child));
            }
            if inherited {
                work.push((child, 0, true));
            } else if hidden_fields
                && child.node().flags & FLAG_NESTED == 0
                && !self.tree.language.grammar_is_visible(child.grammar_id())
            {
                // Consult this hidden rule's own field edges, not fields owned
                // by its separately aliased children. Inherited entries above
                // explicitly delegate when a deeper owner must be consulted.
                work.push((child, 0, false));
            }
        }
        Continue(None)
    }
    /// First child carrying a field name.
    #[must_use]
    pub fn child_by_field_name(&self, field: &str) -> Option<Self> {
        self.child_by_field_id(self.tree.language.field_id(field)?)
    }
    /// Direct children whose own edge carries the field id. Unlike
    /// [`Self::child_by_field_id`], hidden and inherited field edges are not
    /// followed (oracle: fields-direct.api `inner` has no direct children).
    pub fn children_by_field_id(&self, field: FieldId) -> impl Iterator<Item = Self> + 't {
        self.children()
            .filter(move |n| field != 0 && n.field_id() == field)
    }
    /// All children with a given field name. Unknown fields produce no children.
    pub fn children_by_field_name(&self, field: &str) -> impl Iterator<Item = Self> + 't {
        self.children_by_field_id(self.tree.language.field_id(field).unwrap_or(0))
    }
    /// Smallest descendant containing the byte range. For an empty range, a
    /// boundary belongs to the child on its right, not the child ending there.
    /// An out-of-bounds range falls back to the receiver (oracle json byte 9).
    #[must_use]
    pub fn descendant_for_byte_range(&self, start: u32, end: u32) -> Option<Self> {
        self.descendant(start, end, false, true, |r| (r.start_byte, r.end_byte))
    }
    /// Smallest named descendant containing the byte range.
    #[must_use]
    pub fn named_descendant_for_byte_range(&self, start: u32, end: u32) -> Option<Self> {
        self.descendant(start, end, true, true, |r| (r.start_byte, r.end_byte))
    }
    /// Smallest descendant containing the point range.
    #[must_use]
    pub fn descendant_for_point_range(&self, start: Point, end: Point) -> Option<Self> {
        self.descendant(
            start,
            end,
            false,
            !self.has_declared_range_origins(),
            |r| (r.start_point, r.end_point),
        )
    }
    /// Smallest named descendant containing the point range.
    #[must_use]
    pub fn named_descendant_for_point_range(&self, start: Point, end: Point) -> Option<Self> {
        self.descendant(
            start,
            end,
            true,
            !self.has_declared_range_origins(),
            |r| (r.start_point, r.end_point),
        )
    }
    fn descendant<T: Copy + Ord>(
        &self,
        start: T,
        end: T,
        named: bool,
        monotonic: bool,
        span: impl Fn(Range) -> (T, T),
    ) -> Option<Self> {
        if start > end {
            return None;
        }
        let mut node = *self;
        let mut result = Some(node);
        let contains = |range| {
            let (s, e) = span(range);
            s <= start && end <= e && (start < e || s == e)
        };
        loop {
            let count = node.child_count();
            let lo = if monotonic {
                let mut lo = 0_u32;
                let mut hi = count;
                while lo < hi {
                    let mid = lo + (hi - lo) / 2;
                    let Some(c) = node.child(mid) else { break };
                    if span(c.range()).1 < start {
                        lo = mid + 1;
                    } else {
                        hi = mid;
                    }
                }
                lo
            } else {
                0
            };
            let mut found = None;
            for offset in lo..count {
                let Some(child) = node.child(offset) else {
                    break;
                };
                let range = child.range();
                let (s, e) = span(range);
                if monotonic && s > end {
                    break;
                }
                if !contains(range) {
                    continue;
                }
                // A collapsed child can contain its endpoint while the
                // half-open hidden group that exposes it does not.
                if s != e || child.query_parent_range().is_none_or(contains) {
                    found = Some((offset, child));
                    break;
                }
            }
            let Some((offset, child)) = found else { break };
            let fences = &node.tree.body.search_fences;
            let first = fences.partition_point(|fence| fence.parent < node.index);
            if fences[first..]
                .iter()
                .take_while(|fence| fence.parent == node.index && fence.before_child <= offset)
                .any(|fence| contains(node.project_range(fence.range)))
            {
                break;
            }
            node = child;
            if !named || node.is_named() {
                result = Some(node);
            }
        }
        result
    }
    /// First child extending beyond the byte, even when it starts after the byte.
    #[must_use]
    pub fn first_child_for_byte(&self, byte: u32) -> Option<Self> {
        let count = self.child_count();
        let mut lo = 0_u32;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let c = self.child(mid)?;
            if c.end_byte() <= byte {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        self.child(lo)
    }
    /// First named child extending beyond the byte.
    #[must_use]
    pub fn first_named_child_for_byte(&self, byte: u32) -> Option<Self> {
        let count = self.child_count();
        let mut lo = 0_u32;
        let mut hi = count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let c = self.child(mid)?;
            if c.end_byte() <= byte {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        (lo..count)
            .filter_map(|i| self.child(i))
            .find(Self::is_named)
    }
    /// Number of public descendants, including this node.
    #[must_use]
    pub fn descendant_count(&self) -> u32 {
        self.tree.body.geometry[self.index as usize].descendant_count
    }
    /// Start a cursor rooted at this node; it cannot move above this node.
    #[must_use]
    pub fn walk(&self) -> TreeCursor<'t, 'l> {
        TreeCursor::new(*self)
    }
}
