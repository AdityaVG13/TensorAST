package tensorast

/*
#include "tensorast.h"
*/
import "C"

import "runtime"

const (
	nodeFlagNamed      uint8 = C.TA_NODE_FLAG_NAMED
	nodeFlagExtra      uint8 = C.TA_NODE_FLAG_EXTRA
	nodeFlagMissing    uint8 = C.TA_NODE_FLAG_MISSING
	nodeFlagError      uint8 = C.TA_NODE_FLAG_ERROR
	nodeFlagHasError   uint8 = C.TA_NODE_FLAG_HAS_ERROR
	nodeFlagHasChanges uint8 = C.TA_NODE_FLAG_HAS_CHANGES
)

// Node is a lightweight value snapshot of a node within a [Tree].
//
// Metadata accessors (Kind, StartByte, EndByte, StartPoint, EndPoint, flags,
// ChildCount, Text, Equal) require zero cgo calls. Navigation methods return a
// zero (null) Node when no matching node exists or when the owning Tree has
// been closed.
type Node struct {
	tree            *Tree
	kind            string
	fieldName       string
	id              uint64
	descendantIdx   uint32
	childCount      uint32
	namedChildCount uint32
	startByte       uint32
	endByte         uint32
	startPoint      Point
	endPoint        Point
	kindID          uint16
	grammarID       uint16
	flags           uint8
}

// IsNull reports whether the node is absent/uninitialized.
func (n Node) IsNull() bool {
	return n.tree == nil
}

// ID returns the stable unique identifier of this node within its tree.
func (n Node) ID() uint64 {
	return n.id
}

// Kind returns the grammar node kind string (for example "function_declaration").
func (n Node) Kind() string {
	return n.kind
}

// KindID returns the numeric grammar symbol ID for this node.
func (n Node) KindID() uint16 {
	return n.kindID
}

// GrammarID returns the numeric grammar symbol ID before alias resolution.
func (n Node) GrammarID() uint16 {
	return n.grammarID
}

// FieldName returns the field name connecting this node to its parent, if any.
func (n Node) FieldName() string {
	return n.fieldName
}

// IsNamed reports whether this node is a named grammar rule (as opposed to an
// anonymous token such as punctuation).
func (n Node) IsNamed() bool {
	return n.flags&nodeFlagNamed != 0
}

// IsExtra reports whether this node is an extra token (such as a comment).
func (n Node) IsExtra() bool {
	return n.flags&nodeFlagExtra != 0
}

// IsMissing reports whether the parser inserted this node during error recovery.
func (n Node) IsMissing() bool {
	return n.flags&nodeFlagMissing != 0
}

// IsError reports whether this node is an ERROR node.
func (n Node) IsError() bool {
	return n.flags&nodeFlagError != 0
}

// HasError reports whether this node or any of its descendants is an ERROR or
// MISSING node.
func (n Node) HasError() bool {
	return n.flags&nodeFlagHasError != 0
}

// HasChanges reports whether this node was affected by a [Tree.Edit].
func (n Node) HasChanges() bool {
	return n.flags&nodeFlagHasChanges != 0
}

// StartByte returns the byte offset where this node starts.
func (n Node) StartByte() uint32 {
	return n.startByte
}

// EndByte returns the exclusive byte offset where this node ends.
func (n Node) EndByte() uint32 {
	return n.endByte
}

// ByteRange returns the half-open byte range [StartByte, EndByte).
func (n Node) ByteRange() (uint32, uint32) {
	return n.startByte, n.endByte
}

// StartPoint returns the (row, column) start position of this node.
func (n Node) StartPoint() Point {
	return n.startPoint
}

// EndPoint returns the (row, column) end position of this node.
func (n Node) EndPoint() Point {
	return n.endPoint
}

// Range returns the full byte and point [Range] covered by this node.
func (n Node) Range() Range {
	return Range{
		StartByte:  n.startByte,
		EndByte:    n.endByte,
		StartPoint: n.startPoint,
		EndPoint:   n.endPoint,
	}
}

// ChildCount returns the total number of direct children (named and anonymous).
func (n Node) ChildCount() uint32 {
	return n.childCount
}

// NamedChildCount returns the number of direct named children.
func (n Node) NamedChildCount() uint32 {
	return n.namedChildCount
}

// Text slices the source bytes covered by this node and returns them as a
// string. Returns "" if the node is null or its span exceeds src.
func (n Node) Text(src []byte) string {
	if n.IsNull() {
		return ""
	}
	start := int(n.startByte)
	end := int(n.endByte)
	if start < 0 || end < start || end > len(src) {
		return ""
	}
	return string(src[start:end])
}

// Equal reports whether n and other refer to the same node in the same tree.
func (n Node) Equal(other Node) bool {
	if n.IsNull() || other.IsNull() {
		return false
	}
	return n.tree == other.tree && n.id == other.id && n.descendantIdx == other.descendantIdx
}

// Walk creates a pure-Go [TreeCursor] rooted at this node.
func (n Node) Walk() *TreeCursor {
	return NewTreeCursor(n)
}

func (n Node) rlockTree() *C.TaTree {
	if n.tree == nil {
		return nil
	}
	n.tree.mu.RLock()
	if n.tree.ptr == nil {
		n.tree.mu.RUnlock()
		return nil
	}
	return n.tree.ptr
}

// Child returns the child at index i, or a null Node if out of bounds.
func (n Node) Child(i uint32) Node {
	if i >= n.childCount {
		return Node{}
	}
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_child(tp, C.uint32_t(n.descendantIdx), C.uint32_t(i))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// NamedChild returns the named child at index i, or a null Node if out of bounds.
func (n Node) NamedChild(i uint32) Node {
	if i >= n.namedChildCount {
		return Node{}
	}
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_named_child(tp, C.uint32_t(n.descendantIdx), C.uint32_t(i))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// ChildByFieldName returns the first child with the given grammar field name,
// or a null Node if no such child exists.
func (n Node) ChildByFieldName(name string) Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	ptr, length := cStringBytes(name)
	cn := C.ta_node_child_by_field_name(tp, C.uint32_t(n.descendantIdx), ptr, length)
	runtime.KeepAlive(name)
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// FieldNameForChild returns the field name of the child at index i, or "" if
// the child has no field name or i is out of bounds.
func (n Node) FieldNameForChild(i uint32) string {
	if i >= n.childCount {
		return ""
	}
	tp := n.rlockTree()
	if tp == nil {
		return ""
	}
	defer n.tree.mu.RUnlock()
	v := C.ta_node_field_name_for_child(tp, C.uint32_t(n.descendantIdx), C.uint32_t(i))
	res := goStringFromView(v)
	runtime.KeepAlive(n.tree)
	return res
}

// Parent returns the parent of this node, or a null Node if this is the root.
func (n Node) Parent() Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_parent(tp, C.uint32_t(n.descendantIdx))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// NextSibling returns the next sibling of this node, or a null Node if none.
func (n Node) NextSibling() Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_next_sibling(tp, C.uint32_t(n.descendantIdx))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// PrevSibling returns the previous sibling of this node, or a null Node if none.
func (n Node) PrevSibling() Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_prev_sibling(tp, C.uint32_t(n.descendantIdx))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// NextNamedSibling returns the next named sibling of this node, or a null Node.
func (n Node) NextNamedSibling() Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_next_named_sibling(tp, C.uint32_t(n.descendantIdx))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// PrevNamedSibling returns the previous named sibling of this node, or a null Node.
func (n Node) PrevNamedSibling() Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_prev_named_sibling(tp, C.uint32_t(n.descendantIdx))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// DescendantForByteRange returns the smallest descendant of this node spanning
// the half-open byte range [start, end). For an empty range (start == end), a
// boundary belongs to the child starting at start.
func (n Node) DescendantForByteRange(start, end uint32) Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_descendant_for_byte_range(tp, C.uint32_t(n.descendantIdx), C.uint32_t(start), C.uint32_t(end))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// NamedDescendantForByteRange returns the smallest named descendant of this
// node spanning the half-open byte range [start, end).
func (n Node) NamedDescendantForByteRange(start, end uint32) Node {
	tp := n.rlockTree()
	if tp == nil {
		return Node{}
	}
	defer n.tree.mu.RUnlock()
	cn := C.ta_node_named_descendant_for_byte_range(tp, C.uint32_t(n.descendantIdx), C.uint32_t(start), C.uint32_t(end))
	runtime.KeepAlive(n.tree)
	return goNode(n.tree, cn)
}

// ToSexp formats the subtree rooted at this node as a plain-text S-expression.
func (n Node) ToSexp() string {
	tp := n.rlockTree()
	if tp == nil {
		return ""
	}
	defer n.tree.mu.RUnlock()
	owned := C.ta_node_to_sexp(tp, C.uint32_t(n.descendantIdx))
	runtime.KeepAlive(n.tree)
	return goStringFromOwned(owned)
}
