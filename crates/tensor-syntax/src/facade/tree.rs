//! Public tree, node, and cursor wrappers over the engine CST.
use super::parser::ParseFailure;
use super::types::{abi_u32, InputEdit, Point, Range};
use super::{Language, LanguageRef, Parser, Query, QueryCursor, QueryError};
use std::num::NonZeroU16;
use tensor_engine::tree::Tree as EngineTree;
use tensor_engine::NodeRef;

/// A complete engine CST with public navigation, query and edit state.
#[derive(Clone)]
pub struct Tree {
    language: Language,
    inner: EngineTree<'static>,
}

impl Tree {
    pub(super) fn from_engine(language: Language, inner: EngineTree<'static>) -> Self {
        Self { language, inner }
    }

    pub(super) fn inner(&self) -> &EngineTree<'static> {
        &self.inner
    }

    /// Grammar owner retained by this tree.
    #[must_use]
    pub fn language(&self) -> LanguageRef<'_> {
        LanguageRef(&self.language)
    }

    /// Root node.
    #[must_use]
    pub fn root_node(&self) -> Node<'_> {
        Node {
            inner: self.inner.root_node(),
            language: &self.language,
        }
    }

    /// Root node translated by a containing document's byte and point offset.
    #[must_use]
    pub fn root_node_with_offset(&self, offset_bytes: usize, offset_extent: Point) -> Node<'_> {
        Node {
            inner: self
                .inner
                .root_node_with_offset(abi_u32(offset_bytes), offset_extent.to_engine()),
            language: &self.language,
        }
    }

    /// True when the root or a descendant is ERROR/MISSING.
    #[must_use]
    pub fn has_error(&self) -> bool {
        self.inner.root_node().has_error()
    }

    /// Source retained for native projections.
    #[must_use]
    pub fn source(&self) -> &str {
        self.inner.canonical_source().unwrap_or("")
    }

    /// Walk from the root.
    #[must_use]
    pub fn walk(&self) -> TreeCursor<'_> {
        TreeCursor {
            inner: self.inner.walk(),
            language: &self.language,
        }
    }

    /// Apply an edit; the next parse uses this tree as the old tree.
    pub fn edit(&mut self, edit: &InputEdit) {
        self.inner.edit(&edit.to_engine());
    }

    /// Reparse `src` using this tree as the old tree without panicking.
    ///
    /// # Errors
    ///
    /// Returns [`ParseFailure`] if the retained language cannot be bound or the
    /// engine refuses `src`.
    pub fn try_reparse(&self, src: &str) -> Result<Tree, ParseFailure> {
        let mut parser = Parser::new();
        parser
            .bind_language(&self.language)
            .map_err(ParseFailure::Language)?;
        parser.parse_bytes(src.as_bytes(), Some(self))
    }

    /// Reparse `src` using this tree as the old tree.
    ///
    /// # Panics
    ///
    /// Panics if the retained language cannot be bound or the engine refuses `src`.
    #[must_use]
    pub fn reparse(&self, src: &str) -> Tree {
        self.try_reparse(src).unwrap_or_else(|failure| {
            panic!("language {}: {failure}", self.language.selection_name())
        })
    }

    /// Compile a query against this tree's language and execute it on the root.
    ///
    /// # Errors
    ///
    /// Returns [`QueryError`] if `source` is not a valid query for this tree's language.
    pub fn query(&self, source: &str) -> Result<Vec<super::OwnedQueryMatch<'_>>, QueryError> {
        let query = Query::new(&self.language, source)?;
        Ok(QueryCursor::new().matches_owned(&query, self.root_node(), self.source().as_bytes()))
    }

    /// Preorder nodes whose kind equals `kind`.
    #[must_use]
    pub fn nodes_of_kind(&self, kind: &str) -> Vec<Node<'_>> {
        let mut out = Vec::new();
        let mut pending = vec![self.root_node()];
        while let Some(node) = pending.pop() {
            if node.kind() == kind {
                out.push(node);
            }
            for i in (0..node.child_count()).rev() {
                if let Some(child) = node.child(i) {
                    pending.push(child);
                }
            }
        }
        out
    }

    /// Syntactic changes from this (edited, old) tree to `other`, in `other`'s
    /// coordinates; delegates to the engine's changed-range traversal.
    pub fn changed_ranges(&self, other: &Self) -> impl ExactSizeIterator<Item = Range> {
        self.inner
            .changed_ranges(&other.inner)
            .map(Range::from_engine)
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// Whether this tree was parsed in whole-input mode, even after edits.
    #[must_use]
    pub fn parsed_whole_input(&self) -> bool {
        self.inner.parsed_whole_input()
    }

    /// Included ranges used to parse this tree, adjusted for edits.
    #[must_use]
    pub fn included_ranges(&self) -> Vec<Range> {
        self.inner
            .included_ranges()
            .iter()
            .copied()
            .map(Range::from_engine)
            .collect()
    }

    /// Append this tree as a Graphviz DOT graph to an open file descriptor.
    #[cfg(unix)]
    pub fn print_dot_graph(&self, file: &impl std::os::fd::AsFd) {
        let Ok(fd) = std::os::fd::AsFd::as_fd(file).try_clone_to_owned() else {
            return;
        };
        let _ = Self::append_dot_engine(&self.inner, &mut std::fs::File::from(fd));
    }

    /// Append this tree as a Graphviz DOT graph to an open file handle.
    #[cfg(windows)]
    pub fn print_dot_graph(&self, file: &impl std::os::windows::io::AsHandle) {
        let Ok(handle) = std::os::windows::io::AsHandle::as_handle(file).try_clone_to_owned()
        else {
            return;
        };
        let _ = Self::append_dot_engine(&self.inner, &mut std::fs::File::from(handle));
    }

    /// Append like the reference's `fdopen(fd, "a")`. Pipes and sockets cannot
    /// seek, so they keep their position.
    #[cfg(any(unix, windows))]
    pub(super) fn append_dot_engine(
        tree: &EngineTree<'static>,
        file: &mut std::fs::File,
    ) -> std::io::Result<()> {
        let _ = std::io::Seek::seek(file, std::io::SeekFrom::End(0));
        let mut output = std::io::BufWriter::new(file);
        Self::write_dot_engine(tree, &mut output)?;
        std::io::Write::flush(&mut output)
    }

    pub(super) fn write_dot_engine(
        tree: &EngineTree<'static>,
        output: &mut impl std::io::Write,
    ) -> std::io::Result<()> {
        writeln!(
            output,
            "digraph tree {{
edge [arrowhead=none]"
        )?;
        let mut next = 0;
        let root = tree.root_node();
        let mut pending = vec![(root, None)];
        while let Some((node, parent)) = pending.pop() {
            let id = next;
            next += 1;
            let range = node.range();
            writeln!(
                output,
                "tree_{id} [label=\"{}\"{}, tooltip=\"range: {} - {}\\nstate: {}\\nhas-changes: {}\\ndescendant-count: {}\"]",
                node.kind().replace('\\', "\\\\").replace('\"', "\\\""),
                if node.child_count() == 0 {
                    ", shape=plaintext"
                } else {
                    ""
                },
                range.start_byte,
                range.end_byte,
                node.parse_state(),
                u8::from(node.has_changes()),
                node.descendant_count(),
            )?;
            if let Some((parent, index)) = parent {
                writeln!(output, "tree_{parent} -> tree_{id} [tooltip={index}]")?;
            }
            for index in (0..node.child_count()).rev() {
                if let Some(child) = node.child(index) {
                    pending.push((child, Some((id, index))));
                }
            }
        }
        writeln!(output, "}}")
    }
}

/// A node in the public tree.
#[derive(Clone, Copy)]
pub struct Node<'a> {
    pub(super) inner: NodeRef<'a, 'static>,
    language: &'a Language,
}

impl<'a> Node<'a> {
    pub(super) fn with_inner(self, inner: NodeRef<'a, 'static>) -> Self {
        Self { inner, ..self }
    }

    /// Grammar retained by this node's tree.
    #[must_use]
    pub fn language(&self) -> LanguageRef<'a> {
        LanguageRef(self.language)
    }

    pub(super) fn canonical_range(self) -> std::ops::Range<usize> {
        self.inner.canonical_byte_range()
    }

    pub(super) fn inner(self) -> NodeRef<'a, 'static> {
        self.inner
    }

    /// Kind name.
    #[must_use]
    pub fn kind(&self) -> &'a str {
        self.inner.kind()
    }

    /// Named node.
    #[must_use]
    pub fn is_named(&self) -> bool {
        self.inner.is_named()
    }

    /// Extra node.
    #[must_use]
    pub fn is_extra(&self) -> bool {
        self.inner.is_extra()
    }

    /// MISSING token.
    #[must_use]
    pub fn is_missing(&self) -> bool {
        self.inner.is_missing()
    }

    /// ERROR node.
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.inner.is_error()
    }

    /// This node or a descendant is an error or missing.
    #[must_use]
    pub fn has_error(&self) -> bool {
        self.inner.has_error()
    }

    /// Start byte.
    #[must_use]
    pub fn start_byte(&self) -> usize {
        self.inner.start_byte() as usize
    }

    /// End byte.
    #[must_use]
    pub fn end_byte(&self) -> usize {
        self.inner.end_byte() as usize
    }

    /// Start point.
    #[must_use]
    pub fn start_position(&self) -> Point {
        Point::from_engine(self.inner.start_point())
    }

    /// End point.
    #[must_use]
    pub fn end_position(&self) -> Point {
        Point::from_engine(self.inner.end_point())
    }

    /// Child count.
    #[must_use]
    pub fn child_count(&self) -> u32 {
        self.inner.child_count()
    }

    /// Child `i`.
    #[must_use]
    pub fn child(&self, i: u32) -> Option<Self> {
        self.inner.child(i).map(|inner| self.with_inner(inner))
    }

    /// Named child count.
    #[must_use]
    pub fn named_child_count(&self) -> usize {
        self.inner.named_child_count() as usize
    }

    /// Named child `i`.
    #[must_use]
    pub fn named_child(&self, i: u32) -> Option<Self> {
        self.inner
            .named_child(i)
            .map(|inner| self.with_inner(inner))
    }

    /// Parent.
    #[must_use]
    pub fn parent(&self) -> Option<Self> {
        self.inner.parent().map(|inner| self.with_inner(inner))
    }

    /// Next sibling.
    #[must_use]
    pub fn next_sibling(&self) -> Option<Self> {
        self.inner
            .next_sibling()
            .map(|inner| self.with_inner(inner))
    }

    /// Previous sibling.
    #[must_use]
    pub fn prev_sibling(&self) -> Option<Self> {
        self.inner
            .prev_sibling()
            .map(|inner| self.with_inner(inner))
    }

    /// Next named sibling.
    #[must_use]
    pub fn next_named_sibling(&self) -> Option<Self> {
        self.inner
            .next_named_sibling()
            .map(|inner| self.with_inner(inner))
    }

    /// Previous named sibling.
    #[must_use]
    pub fn prev_named_sibling(&self) -> Option<Self> {
        self.inner
            .prev_named_sibling()
            .map(|inner| self.with_inner(inner))
    }

    /// Child by field name. Non-UTF-8 names match no field.
    #[must_use]
    pub fn child_by_field_name(&self, field: impl AsRef<[u8]>) -> Option<Self> {
        let field = core::str::from_utf8(field.as_ref()).ok()?;
        self.inner
            .child_by_field_name(field)
            .map(|inner| self.with_inner(inner))
    }

    /// Child by field id (zero matches nothing).
    #[must_use]
    pub fn child_by_field_id(&self, field_id: u16) -> Option<Self> {
        self.inner
            .child_by_field_id(field_id)
            .map(|inner| self.with_inner(inner))
    }

    /// Field name of child `i`.
    #[must_use]
    pub fn field_name_for_child(&self, i: u32) -> Option<&'a str> {
        self.inner.field_name_for_child(i)
    }

    /// Field name of named child `i`.
    #[must_use]
    pub fn field_name_for_named_child(&self, i: u32) -> Option<&'a str> {
        self.inner.named_child(i)?.field_name()
    }

    /// Children in order, driven by `cursor` (reset to this node).
    pub fn children<'cursor>(
        &self,
        cursor: &'cursor mut TreeCursor<'a>,
    ) -> impl ExactSizeIterator<Item = Node<'a>> + 'cursor + use<'a, 'cursor> {
        CountedChildren {
            inner: cursor_children(*self, cursor, ChildFilter::All),
            remaining: self.child_count() as usize,
        }
    }

    /// Named children in order, driven by `cursor` (reset to this node).
    pub fn named_children<'cursor>(
        &self,
        cursor: &'cursor mut TreeCursor<'a>,
    ) -> impl ExactSizeIterator<Item = Node<'a>> + 'cursor + use<'a, 'cursor> {
        CountedChildren {
            inner: cursor_children(*self, cursor, ChildFilter::Named),
            remaining: self.named_child_count(),
        }
    }

    /// Children on the edge named `field_name`.
    pub fn children_by_field_name<'cursor>(
        &self,
        field_name: &str,
        cursor: &'cursor mut TreeCursor<'a>,
    ) -> impl Iterator<Item = Node<'a>> + 'cursor + use<'a, 'cursor> {
        let field = self
            .language
            .field_id_for_name(field_name)
            .map_or(0, NonZeroU16::get);
        cursor_children(*self, cursor, ChildFilter::Field(field))
    }

    /// Children on the edge with field id `field_id`.
    pub fn children_by_field_id<'cursor>(
        &self,
        field_id: NonZeroU16,
        cursor: &'cursor mut TreeCursor<'a>,
    ) -> impl Iterator<Item = Node<'a>> + 'cursor + use<'a, 'cursor> {
        cursor_children(*self, cursor, ChildFilter::Field(field_id.get()))
    }

    /// The child of this node that contains `descendant` (possibly `descendant`
    /// itself); `None` when `descendant` is not strictly below this node.
    #[must_use]
    pub fn child_with_descendant(&self, descendant: Self) -> Option<Self> {
        let mut node = descendant;
        loop {
            let parent = node.parent()?;
            if parent == *self {
                return Some(node);
            }
            node = parent;
        }
    }

    /// First child ending after `byte`.
    #[must_use]
    pub fn first_child_for_byte(&self, byte: usize) -> Option<Self> {
        self.inner
            .first_child_for_byte(u32::try_from(byte).ok()?)
            .map(|inner| self.with_inner(inner))
    }

    /// First named child ending after `byte`.
    #[must_use]
    pub fn first_named_child_for_byte(&self, byte: usize) -> Option<Self> {
        self.inner
            .first_named_child_for_byte(u32::try_from(byte).ok()?)
            .map(|inner| self.with_inner(inner))
    }

    /// UTF-8 text covering this node.
    ///
    /// # Errors
    ///
    /// Returns [`core::str::Utf8Error`] if the covered slice of `src` is not valid UTF-8.
    pub fn utf8_text<'s>(&self, src: &'s [u8]) -> Result<&'s str, core::str::Utf8Error> {
        let slice = src.get(self.start_byte()..self.end_byte()).unwrap_or(&[]);
        core::str::from_utf8(slice)
    }

    /// Original UTF-16 units covering this node; the returned borrow belongs
    /// to the supplied source, independently of this tree's lifetime.
    #[must_use]
    pub fn utf16_text<'s>(&self, src: &'s [u16]) -> &'s [u16] {
        src.get(self.start_byte() / 2..self.end_byte() / 2)
            .unwrap_or(&[])
    }

    /// Named-node s-expression.
    #[must_use]
    pub fn to_sexp(&self) -> String {
        self.inner.to_sexp()
    }

    /// Walk from this node.
    #[must_use]
    pub fn walk(&self) -> TreeCursor<'a> {
        TreeCursor {
            inner: self.inner.walk(),
            language: self.language,
        }
    }

    /// Keep this handle in sync with an applied edit.
    ///
    /// Only the handle's start bytes and point move; its payload length,
    /// identity, kind, fields, flags and the tree are unchanged. Descendants
    /// keep their identities and inherit the translation, so their coordinates
    /// follow the handle while the rest of the tree stays in its old
    /// coordinates. This edits the handle, never the tree: use
    /// [`Tree::edit`] to relocate a whole tree.
    pub fn edit(&mut self, edit: &InputEdit) {
        self.inner = self.inner.edited(&edit.to_engine());
    }

    /// Named descendant covering `[start, end)`.
    #[must_use]
    pub fn named_descendant_for_byte_range(&self, start: usize, end: usize) -> Option<Self> {
        let (start, end) = (abi_u32(start), abi_u32(end));
        self.inner
            .named_descendant_for_byte_range(start, end)
            .map(|inner| self.with_inner(inner))
    }

    /// Descendant covering `[start, end)`.
    #[must_use]
    pub fn descendant_for_byte_range(&self, start: usize, end: usize) -> Option<Self> {
        let (start, end) = (abi_u32(start), abi_u32(end));
        self.inner
            .descendant_for_byte_range(start, end)
            .map(|inner| self.with_inner(inner))
    }

    /// Descendant covering the point range.
    #[must_use]
    pub fn descendant_for_point_range(&self, start: Point, end: Point) -> Option<Self> {
        self.inner
            .descendant_for_point_range(start.to_engine(), end.to_engine())
            .map(|inner| self.with_inner(inner))
    }

    /// Named descendant covering the point range.
    #[must_use]
    pub fn named_descendant_for_point_range(&self, start: Point, end: Point) -> Option<Self> {
        self.inner
            .named_descendant_for_point_range(start.to_engine(), end.to_engine())
            .map(|inner| self.with_inner(inner))
    }

    /// Descendant count including this node.
    #[must_use]
    pub fn descendant_count(&self) -> usize {
        self.inner.descendant_count() as usize
    }

    /// Has changes from an applied edit.
    #[must_use]
    pub fn has_changes(&self) -> bool {
        self.inner.has_changes()
    }

    /// Byte range.
    #[must_use]
    pub fn byte_range(&self) -> std::ops::Range<usize> {
        self.start_byte()..self.end_byte()
    }

    /// Symbol id.
    #[must_use]
    pub fn kind_id(&self) -> u16 {
        self.inner.symbol()
    }

    /// Opaque process-local id. Genuinely reused nodes retain it across
    /// reparses and clones even when their arena indexes change.
    #[must_use]
    pub fn id(&self) -> usize {
        self.inner.id()
    }

    /// Grammar symbol before aliasing.
    #[must_use]
    pub fn grammar_id(&self) -> u16 {
        self.inner.grammar_id()
    }

    /// Grammar rule name before aliasing.
    #[must_use]
    pub fn grammar_name(&self) -> &'a str {
        self.inner.grammar_name()
    }

    /// Engine parse state before this node (engine numbering, not the
    /// reference runtime's).
    #[must_use]
    pub fn parse_state(&self) -> u16 {
        u16::try_from(self.inner.parse_state()).unwrap_or(u16::MAX)
    }

    /// Engine parse state after this node.
    #[must_use]
    pub fn next_parse_state(&self) -> u16 {
        u16::try_from(self.inner.next_parse_state()).unwrap_or(u16::MAX)
    }

    /// Byte and point range.
    #[must_use]
    pub fn range(&self) -> Range {
        Range::from_engine(self.inner.range())
    }
}

#[derive(Clone, Copy)]
enum ChildFilter {
    All,
    Named,
    Field(u16),
}

struct ChildIter<'a, 'cursor> {
    cursor: &'cursor mut TreeCursor<'a>,
    left: u32,
    filter: ChildFilter,
}

/// Construction selects the first child; each yield advances before returning.
/// Dropping an iterator never rewinds or visits the unconsumed suffix.
fn cursor_children<'a, 'cursor>(
    node: Node<'a>,
    cursor: &'cursor mut TreeCursor<'a>,
    filter: ChildFilter,
) -> ChildIter<'a, 'cursor> {
    cursor.reset(node);
    let left = if matches!(filter, ChildFilter::Field(0)) {
        0
    } else {
        node.child_count()
    };
    if left != 0 {
        cursor.goto_first_child();
    }
    ChildIter {
        cursor,
        left,
        filter,
    }
}

impl<'a> Iterator for ChildIter<'a, '_> {
    type Item = Node<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        while self.left != 0 {
            let node = self.cursor.node();
            let keep = match self.filter {
                ChildFilter::All => true,
                ChildFilter::Named => node.is_named(),
                ChildFilter::Field(field) => {
                    self.cursor.field_id().map(NonZeroU16::get) == Some(field)
                }
            };
            self.left -= 1;
            self.cursor.goto_next_sibling();
            if keep {
                return Some(node);
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left as usize))
    }
}

struct CountedChildren<'a, 'cursor> {
    inner: ChildIter<'a, 'cursor>,
    remaining: usize,
}

impl<'a> Iterator for CountedChildren<'a, '_> {
    type Item = Node<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let node = self.inner.next();
        self.remaining = if node.is_some() {
            self.remaining - 1
        } else {
            0
        };
        node
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}
impl ExactSizeIterator for CountedChildren<'_, '_> {}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}
impl Eq for Node<'_> {}

impl std::hash::Hash for Node<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.id().hash(state);
        self.inner.index().hash(state);
    }
}

impl std::fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{{Node {} {} - {}}}",
            self.kind(),
            self.start_position(),
            self.end_position()
        )
    }
}

impl std::fmt::Display for Node<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let sexp = self.to_sexp();
        if f.alternate() {
            f.write_str(&format_sexp(&sexp, f.width().unwrap_or(0)))
        } else {
            f.write_str(&sexp)
        }
    }
}

impl std::fmt::Debug for Tree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{{Tree {:?}}}", self.root_node())
    }
}

/// Format an S-expression for `{node:#}` display.
#[doc(hidden)]
#[must_use]
pub fn format_sexp(sexp: &str, initial_indent: usize) -> String {
    let mut indent = initial_indent;
    let mut output = String::with_capacity(sexp.len());
    let mut field = false;
    let mut chars = sexp.chars().peekable();
    let mut scratch = String::new();
    let mut quote = '\0';
    let mut saw_paren = false;
    let mut did_last = false;
    let mut next = |scratch: &mut String| {
        scratch.clear();
        while let Some(c) = chars.next() {
            if c == '\'' || c == '"' {
                quote = c;
            } else if c == ' ' || (c == ')' && quote != '\0') {
                if chars.next_if_eq(&quote).is_some() {
                    scratch.push(c);
                    scratch.push(quote);
                    quote = '\0';
                    continue;
                }
                break;
            }
            if c == ')' {
                saw_paren = true;
                break;
            }
            scratch.push(c);
        }
        if chars.peek().is_none() && scratch.is_empty() {
            if saw_paren {
                saw_paren = false;
                return true;
            }
            if !did_last {
                did_last = true;
                return true;
            }
            return false;
        }
        true
    };
    while next(&mut scratch) {
        if scratch.is_empty() && indent > 0 {
            indent -= 1;
            output.push(')');
        } else if scratch.starts_with('(') {
            if field {
                field = false;
            } else {
                if indent > 0 {
                    output.push('\n');
                    output.push_str(&"  ".repeat(indent));
                }
                indent += 1;
            }
            output.push_str(&scratch);
            if scratch.starts_with("(MISSING") || scratch.starts_with("(UNEXPECTED") {
                next(&mut scratch);
                if scratch.is_empty() {
                    while indent > 0 {
                        indent -= 1;
                        output.push(')');
                    }
                } else {
                    output.push(' ');
                    output.push_str(&scratch);
                }
            }
        } else if scratch.ends_with(':') {
            output.push('\n');
            output.push_str(&"  ".repeat(indent));
            output.push_str(&scratch);
            output.push(' ');
            field = true;
            indent += 1;
        }
    }
    output
}

/// A traversal cursor over public children.
#[derive(Clone, Debug)]
pub struct TreeCursor<'a> {
    inner: tensor_engine::tree::TreeCursor<'a, 'static>,
    language: &'a Language,
}

impl<'a> TreeCursor<'a> {
    /// Current node.
    #[must_use]
    pub fn node(&self) -> Node<'a> {
        Node {
            inner: self.inner.node(),
            language: self.language,
        }
    }

    /// Field name on the current edge.
    #[must_use]
    pub fn field_name(&self) -> Option<&'a str> {
        self.inner.field_name()
    }

    /// Field id on the current edge; the cursor root has none.
    #[must_use]
    pub fn field_id(&self) -> Option<NonZeroU16> {
        NonZeroU16::new(self.inner.field_id())
    }

    /// Preorder index relative to the cursor root.
    #[must_use]
    pub fn descendant_index(&self) -> usize {
        self.inner.descendant_index() as usize
    }

    /// Move to the last child (walks the children to keep the preorder index).
    pub fn goto_last_child(&mut self) -> bool {
        if !self.inner.goto_first_child() {
            return false;
        }
        while self.inner.goto_next_sibling() {}
        true
    }

    /// Move to the previous sibling, never leaving the cursor root.
    pub fn goto_previous_sibling(&mut self) -> bool {
        self.inner.goto_previous_sibling()
    }

    /// Move to preorder descendant `index` of the cursor root.
    ///
    /// Reference behavior: a target equal to the tracked descendant index is a
    /// no-op, and an unreachable target (past the last descendant or beyond
    /// u32) returns to the cursor root.
    pub fn goto_descendant(&mut self, index: usize) {
        // Out-of-range goals (including `usize::MAX`) land on the cursor root
        // with descendant index zero, which the engine's own range check does;
        // truncating here would leave the reported index stale.
        self.inner
            .goto_descendant(u32::try_from(index).unwrap_or(u32::MAX));
    }

    /// Move to the first child ending after `byte`; returns its child index.
    pub fn goto_first_child_for_byte(&mut self, byte: usize) -> Option<usize> {
        self.inner
            .goto_first_child_for_byte(abi_u32(byte))
            .map(|i| i as usize)
    }

    /// Move to the first child ending after `point`; returns its child index.
    pub fn goto_first_child_for_point(&mut self, point: Point) -> Option<usize> {
        let point = point.to_engine();
        let mut probe = self.inner.clone();
        if !probe.goto_first_child() {
            return None;
        }
        let mut index = 0;
        loop {
            if probe.node().end_point() > point {
                self.inner = probe;
                return Some(index);
            }
            if !probe.goto_next_sibling() {
                return None;
            }
            index += 1;
        }
    }

    /// Re-root at `node`.
    pub fn reset(&mut self, node: Node<'a>) {
        self.inner.reset(node.inner);
        self.language = node.language;
    }

    /// Copy another cursor's root and position.
    pub fn reset_to(&mut self, cursor: &Self) {
        self.inner.clone_from(&cursor.inner);
        self.language = cursor.language;
    }

    /// Move to the first child.
    pub fn goto_first_child(&mut self) -> bool {
        self.inner.goto_first_child()
    }

    /// Move to the next sibling.
    pub fn goto_next_sibling(&mut self) -> bool {
        self.inner.goto_next_sibling()
    }

    /// Move to the parent.
    pub fn goto_parent(&mut self) -> bool {
        self.inner.goto_parent()
    }

    /// Depth relative to the cursor root.
    #[must_use]
    pub fn depth(&self) -> u32 {
        self.inner.depth()
    }
}
