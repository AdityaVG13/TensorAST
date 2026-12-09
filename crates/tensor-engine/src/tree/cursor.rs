//! A cursor's root is fixed until reset, even when it is not the tree root.
use super::{FieldId, NodeRef};

/// A traversal cursor over every public child, including anonymous nodes/extras.
#[derive(Clone, Debug)]
pub struct TreeCursor<'t, 'l> {
    path: Vec<(NodeRef<'t, 'l>, u32, u32)>,
}

impl<'t, 'l> TreeCursor<'t, 'l> {
    pub(super) fn new(node: NodeRef<'t, 'l>) -> Self {
        Self {
            path: vec![(node, 0, 0)],
        }
    }
    /// Current node.
    #[must_use]
    pub fn node(&self) -> NodeRef<'t, 'l> {
        self.path[self.path.len() - 1].0
    }
    /// Field on the current edge; a cursor's root always has no field.
    #[must_use]
    pub fn field_id(&self) -> FieldId {
        if self.path.len() == 1 {
            0
        } else {
            self.node().field_id()
        }
    }
    /// Name of the field on the current edge.
    #[must_use]
    pub fn field_name(&self) -> Option<&'t str> {
        self.node().tree.language.field_name(self.field_id())
    }
    /// Depth relative to the cursor's root.
    #[must_use]
    pub fn depth(&self) -> u32 {
        u32::try_from(self.path.len().saturating_sub(1)).unwrap_or(u32::MAX)
    }
    /// Index carried by the visible cursor frame. Reverse sibling navigation
    /// resets that frame's counter, even when the node is not the cursor root.
    #[must_use]
    pub fn descendant_index(&self) -> u32 {
        self.path[self.path.len() - 1].2
    }
    /// Structural preorder used by the tree API's deterministic inventory.
    #[must_use]
    pub fn preorder_index(&self) -> u32 {
        self.path[self.path.len() - 1].1
    }
    /// Move to the first public child; failure leaves the cursor unchanged.
    pub fn goto_first_child(&mut self) -> bool {
        let Some(child) = self.node().child(0) else {
            return false;
        };
        self.path.push((
            child,
            self.preorder_index().saturating_add(1),
            self.descendant_index().saturating_add(1),
        ));
        true
    }
    /// Move to the next public sibling; never leave this cursor's root.
    ///
    /// The retained path parent supplies the sibling list, so a projected
    /// subtree traversal stays inside the handle's own children instead of
    /// re-deriving a parent from edited coordinates.
    pub fn goto_next_sibling(&mut self) -> bool {
        if self.path.len() < 2 {
            return false;
        }
        let depth = self.path.len() - 1;
        let parent = self.path[depth - 1].0;
        let node = self.path[depth].0;
        let mut next = None;
        for i in 0..parent.child_count() {
            if parent.child(i) == Some(node) {
                next = parent.child(i.saturating_add(1));
                break;
            }
        }
        let Some(next) = next else {
            return false;
        };
        let width = node.descendant_count();
        self.path[depth] = (
            next,
            self.preorder_index().saturating_add(width),
            self.descendant_index().saturating_add(width),
        );
        true
    }
    /// Move back within the retained parent. A failed move preserves both indices.
    pub fn goto_previous_sibling(&mut self) -> bool {
        let Some(depth) = self.path.len().checked_sub(2) else {
            return false;
        };
        let parent = self.path[depth].0;
        let Some(position) = parent.children().position(|child| child == self.node()) else {
            return false;
        };
        let Some(previous) = position
            .checked_sub(1)
            .and_then(|i| u32::try_from(i).ok())
            .and_then(|i| parent.child(i))
        else {
            return false;
        };
        self.path[depth + 1] = (
            previous,
            self.preorder_index()
                .saturating_sub(previous.descendant_count()),
            0,
        );
        true
    }

    /// Move to the parent; never move above this cursor's root.
    pub fn goto_parent(&mut self) -> bool {
        if self.path.len() == 1 {
            return false;
        }
        self.path.pop();
        true
    }
    /// Move to the first child ending after `byte`. Return its public-child index.
    pub fn goto_first_child_for_byte(&mut self, byte: u32) -> Option<u32> {
        let node = self.node();
        let mut offset = 1_u32;
        for (i, child) in node.children().enumerate() {
            if child.end_byte() > byte {
                self.path.push((
                    child,
                    self.preorder_index().saturating_add(offset),
                    self.descendant_index().saturating_add(offset),
                ));
                return u32::try_from(i).ok();
            }
            offset = offset.saturating_add(child.descendant_count());
        }
        None
    }
    /// Seek within the nearest retained frame whose observed interval contains
    /// the target. An out-of-range target leaves the cursor at its own root.
    pub fn goto_descendant(&mut self, index: u32) {
        if index >= self.path[0].0.descendant_count() {
            self.path.truncate(1);
            return;
        }
        while self.depth() > 0 {
            let at = self.descendant_index();
            if index >= at && index - at < self.node().descendant_count() {
                break;
            }
            self.path.pop();
        }
        while self.descendant_index() != index {
            if self.goto_first_child() {
                while self
                    .descendant_index()
                    .saturating_add(self.node().descendant_count())
                    <= index
                {
                    if !self.goto_next_sibling() {
                        return;
                    }
                }
            } else {
                return;
            }
        }
    }
    /// Reset to a new root, with depth and descendant index zero.
    pub fn reset(&mut self, node: NodeRef<'t, 'l>) {
        self.path.clear();
        self.path.push((node, 0, 0));
    }
}
