package tensorast

type cursorFrame struct {
	node     Node
	childIdx uint32
}

// TreeCursor walks a [Tree] depth-first using a pure-Go stack.
//
// Because TreeCursor allocates no native C memory, it does not require a Close
// call and incurs zero cgo overhead for Node, Depth, FieldName, and GotoParent.
type TreeCursor struct {
	frames []cursorFrame
}

// NewTreeCursor creates a TreeCursor positioned at root.
func NewTreeCursor(root Node) *TreeCursor {
	if root.IsNull() {
		return &TreeCursor{}
	}
	frames := make([]cursorFrame, 1, 16)
	frames[0] = cursorFrame{node: root}
	return &TreeCursor{frames: frames}
}

// Reset repositions the cursor to node, reusing the underlying stack buffer.
func (c *TreeCursor) Reset(node Node) {
	if node.IsNull() {
		c.frames = c.frames[:0]
		return
	}
	if cap(c.frames) == 0 {
		c.frames = make([]cursorFrame, 1, 16)
	} else {
		c.frames = c.frames[:1]
	}
	c.frames[0] = cursorFrame{node: node}
}

// Node returns the [Node] at the cursor's current position, or a null Node if
// the cursor was initialized with a null node.
func (c *TreeCursor) Node() Node {
	if len(c.frames) == 0 {
		return Node{}
	}
	return c.frames[len(c.frames)-1].node
}

// Depth returns the current depth relative to the cursor's root node (0 at root).
func (c *TreeCursor) Depth() uint32 {
	if len(c.frames) <= 1 {
		return 0
	}
	return uint32(len(c.frames) - 1)
}

// FieldName returns the grammar field name of the current node relative to its
// parent, or "" when at the cursor root or when the node has no field name.
func (c *TreeCursor) FieldName() string {
	if len(c.frames) <= 1 {
		return ""
	}
	return c.frames[len(c.frames)-1].node.FieldName()
}

// GotoFirstChild moves the cursor to the first child of the current node and
// reports whether the move succeeded.
func (c *TreeCursor) GotoFirstChild() bool {
	if len(c.frames) == 0 {
		return false
	}
	curr := c.frames[len(c.frames)-1].node
	if curr.ChildCount() == 0 {
		return false
	}
	child := curr.Child(0)
	if child.IsNull() {
		return false
	}
	c.frames = append(c.frames, cursorFrame{node: child, childIdx: 0})
	return true
}

// GotoNextSibling moves the cursor to the next sibling of the current node and
// reports whether the move succeeded. Returns false at the cursor root.
func (c *TreeCursor) GotoNextSibling() bool {
	if len(c.frames) <= 1 {
		return false
	}
	parent := c.frames[len(c.frames)-2].node
	top := c.frames[len(c.frames)-1]
	nextIdx := top.childIdx + 1
	if nextIdx >= parent.ChildCount() {
		return false
	}
	next := top.node.NextSibling()
	if next.IsNull() {
		return false
	}
	c.frames[len(c.frames)-1] = cursorFrame{node: next, childIdx: nextIdx}
	return true
}

// GotoParent moves the cursor to the parent of the current node and reports
// whether the move succeeded. Returns false at the cursor root.
func (c *TreeCursor) GotoParent() bool {
	if len(c.frames) <= 1 {
		return false
	}
	c.frames = c.frames[:len(c.frames)-1]
	return true
}

// GotoFirstChildForByte moves the cursor to the first child of the current node
// that extends beyond byteOffset and returns that child's index, or -1 if no
// such child exists.
func (c *TreeCursor) GotoFirstChildForByte(byteOffset uint32) int64 {
	if len(c.frames) == 0 {
		return -1
	}
	curr := c.frames[len(c.frames)-1].node
	count := curr.ChildCount()
	if count == 0 {
		return -1
	}

	lo, hi := uint32(0), count
	var found Node
	for lo < hi {
		mid := lo + (hi-lo)/2
		child := curr.Child(mid)
		if child.IsNull() {
			return -1
		}
		if child.EndByte() > byteOffset {
			found = child
			hi = mid
		} else {
			lo = mid + 1
		}
	}
	if lo >= count {
		return -1
	}
	if found.IsNull() || found.StartByte() > byteOffset && lo > 0 {
		found = curr.Child(lo)
	}
	if found.IsNull() {
		return -1
	}
	c.frames = append(c.frames, cursorFrame{node: found, childIdx: lo})
	return int64(lo)
}
