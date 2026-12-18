package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"math"
	"runtime"
	"unsafe"
)

const walkNone uint32 = math.MaxUint32

type walkNode struct {
	node           Node
	parentIdx      uint32
	firstChildIdx  uint32
	nextSiblingIdx uint32
	depth          uint32
}

// TreeCursor walks a [Tree] or subtree depth-first over a flat preorder
// snapshot populated in a single C FFI call.
//
// Because TreeCursor copies its snapshot into Go memory and releases the C
// buffer immediately, it does not require a Close call and performs all
// traversal methods (Node, Depth, FieldName, GotoFirstChild, GotoNextSibling,
// GotoParent, and GotoFirstChildForByte) in pure Go with zero cgo overhead.
//
// All methods on a nil *TreeCursor are safe no-ops returning zero values.
type TreeCursor struct {
	nodes   []walkNode
	idx     int
	editGen uint64
}

// NewTreeCursor creates a TreeCursor positioned at root.
func NewTreeCursor(root Node) *TreeCursor {
	c := &TreeCursor{}
	c.loadSubtree(root)
	return c
}

func (c *TreeCursor) loadSubtree(root Node) {
	c.nodes = nil
	c.idx = 0
	c.editGen = 0
	if root.IsNull() {
		return
	}
	defer runtime.KeepAlive(root.tree)

	tp := root.rlockTree()
	if tp == nil {
		return
	}
	defer root.tree.mu.RUnlock()
	editGen := root.tree.editGen

	var outPtr *C.TaWalkNode
	var outLen C.size_t
	var errOut C.TaOwnedStr
	st := C.ta_node_walk_preorder(tp, C.uint32_t(root.descendantIdx), &outPtr, &outLen, &errOut)
	if errOut.ptr != nil {
		C.ta_string_free(errOut)
	}
	if outPtr != nil {
		defer C.ta_walk_nodes_free(outPtr, outLen)
	}
	if st != C.TA_OK || outPtr == nil || outLen == 0 {
		return
	}

	cSlice := unsafe.Slice(outPtr, outLen)
	nodes := make([]walkNode, len(cSlice))
	strCache := make(map[cStrKey]string, 32)
	for i, cw := range cSlice {
		p := uint32(cw.parent_idx)
		var depth uint32
		if p != walkNone && int(p) < i {
			depth = nodes[p].depth + 1
		}
		nodes[i] = walkNode{
			node:           goNodeWithCache(root.tree, cw.node, strCache),
			parentIdx:      p,
			firstChildIdx:  uint32(cw.first_child_idx),
			nextSiblingIdx: uint32(cw.next_sibling_idx),
			depth:          depth,
		}
	}
	c.nodes = nodes
	c.idx = 0
	c.editGen = editGen
}

// Reset repositions the cursor to node. If node matches the cursor's current
// root and its owning tree has not been edited since the snapshot was taken,
// Reset rewinds to index 0 without re-fetching the subtree.
func (c *TreeCursor) Reset(node Node) {
	if c == nil {
		return
	}
	if len(c.nodes) > 0 && !node.IsNull() && c.nodes[0].node.Equal(node) {
		node.tree.mu.RLock()
		sameGen := node.tree.ptr != nil && node.tree.editGen == c.editGen
		node.tree.mu.RUnlock()
		if sameGen &&
			c.nodes[0].node.startByte == node.startByte &&
			c.nodes[0].node.endByte == node.endByte {
			c.idx = 0
			return
		}
	}
	c.loadSubtree(node)
}

// Node returns the [Node] at the cursor's current position, or a null Node if
// the cursor is nil or was initialized with a null or closed node.
func (c *TreeCursor) Node() Node {
	if c == nil || len(c.nodes) == 0 {
		return Node{}
	}
	return c.nodes[c.idx].node
}

// Depth returns the current depth relative to the cursor's root node (0 at root).
func (c *TreeCursor) Depth() uint32 {
	if c == nil || len(c.nodes) == 0 {
		return 0
	}
	return c.nodes[c.idx].depth
}

// FieldName returns the grammar field name of the current node relative to its
// parent, or "" when at the cursor root or when the node has no field name.
func (c *TreeCursor) FieldName() string {
	if c == nil || len(c.nodes) == 0 || c.idx == 0 {
		return ""
	}
	return c.nodes[c.idx].node.FieldName()
}

// GotoFirstChild moves the cursor to the first child of the current node and
// reports whether the move succeeded.
func (c *TreeCursor) GotoFirstChild() bool {
	if c == nil || len(c.nodes) == 0 {
		return false
	}
	fc := c.nodes[c.idx].firstChildIdx
	if fc == walkNone || int(fc) >= len(c.nodes) {
		return false
	}
	c.idx = int(fc)
	return true
}

// GotoNextSibling moves the cursor to the next sibling of the current node and
// reports whether the move succeeded. Returns false at the cursor root.
func (c *TreeCursor) GotoNextSibling() bool {
	if c == nil || len(c.nodes) == 0 || c.idx == 0 {
		return false
	}
	ns := c.nodes[c.idx].nextSiblingIdx
	if ns == walkNone || int(ns) >= len(c.nodes) {
		return false
	}
	c.idx = int(ns)
	return true
}

// GotoParent moves the cursor to the parent of the current node and reports
// whether the move succeeded. Returns false at the cursor root.
func (c *TreeCursor) GotoParent() bool {
	if c == nil || len(c.nodes) == 0 || c.idx == 0 {
		return false
	}
	p := c.nodes[c.idx].parentIdx
	if p == walkNone || int(p) >= len(c.nodes) {
		return false
	}
	c.idx = int(p)
	return true
}

// GotoFirstChildForByte moves the cursor to the first child of the current node
// that extends beyond byteOffset and returns that child's index, or -1 if no
// such child exists.
func (c *TreeCursor) GotoFirstChildForByte(byteOffset uint32) int64 {
	if c == nil || len(c.nodes) == 0 {
		return -1
	}
	childIdx := c.nodes[c.idx].firstChildIdx
	var pos int64
	for childIdx != walkNone && int(childIdx) < len(c.nodes) {
		if c.nodes[childIdx].node.EndByte() > byteOffset {
			c.idx = int(childIdx)
			return pos
		}
		childIdx = c.nodes[childIdx].nextSiblingIdx
		pos++
	}
	return -1
}
