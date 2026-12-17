package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"runtime"
	"unsafe"
)

// Tree represents a parsed concrete syntax tree.
//
// Read-only operations on a Tree and its [Node] values are safe for concurrent
// use. [Tree.Edit] and [Tree.Close] mutate or release the tree and must not
// race with any concurrent access.
type Tree struct {
	ptr *C.TaTree
}

func newTreeHandle(ptr *C.TaTree) *Tree {
	if ptr == nil {
		return nil
	}
	t := &Tree{ptr: ptr}
	runtime.SetFinalizer(t, (*Tree).Close)
	return t
}

// Close releases the underlying native syntax tree. Close is idempotent.
// Calling navigation methods on [Node] values derived from a closed Tree
// returns zero (null) nodes cleanly.
func (t *Tree) Close() {
	if t == nil || t.ptr == nil {
		return
	}
	runtime.SetFinalizer(t, nil)
	C.ta_tree_free(t.ptr)
	t.ptr = nil
}

// Clone creates an independent copy of the tree.
func (t *Tree) Clone() (*Tree, error) {
	if t == nil || t.ptr == nil {
		return nil, ErrClosed
	}
	cloned := C.ta_tree_clone(t.ptr)
	runtime.KeepAlive(t)
	if cloned == nil {
		return nil, ErrClosed
	}
	return newTreeHandle(cloned), nil
}

// RootNode returns the root [Node] of the syntax tree, or a null Node if the
// tree is closed.
func (t *Tree) RootNode() Node {
	if t == nil || t.ptr == nil {
		return Node{}
	}
	cn := C.ta_tree_root_node(t.ptr)
	runtime.KeepAlive(t)
	return goNode(t, cn)
}

// Walk creates a pure-Go [TreeCursor] positioned at the root of the tree.
func (t *Tree) Walk() *TreeCursor {
	return NewTreeCursor(t.RootNode())
}

// HasError reports whether the tree contains any ERROR or MISSING syntax nodes.
func (t *Tree) HasError() bool {
	if t == nil || t.ptr == nil {
		return false
	}
	res := bool(C.ta_tree_has_error(t.ptr))
	runtime.KeepAlive(t)
	return res
}

// Source returns a copy of the source bytes stored in the tree.
func (t *Tree) Source() []byte {
	if t == nil || t.ptr == nil {
		return nil
	}
	v := C.ta_tree_source(t.ptr)
	res := goBytesFromView(v)
	runtime.KeepAlive(t)
	return res
}

// Language returns a newly owned [Language] handle for the grammar that
// produced this tree.
func (t *Tree) Language() (*Language, error) {
	if t == nil || t.ptr == nil {
		return nil, ErrClosed
	}
	ptr := C.ta_tree_language(t.ptr)
	runtime.KeepAlive(t)
	if ptr == nil {
		return nil, ErrClosed
	}
	return newLanguageHandle(ptr), nil
}

// Edit updates the tree's byte offsets and points in place to reflect an edit
// to the source buffer before calling [Tree.Reparse] or [Parser.Parse].
//
// Existing [Node] value snapshots obtained before Edit retain their pre-edit
// byte/point/flag metadata; re-fetch nodes via [Tree.RootNode] after editing.
func (t *Tree) Edit(edit InputEdit) {
	if t == nil || t.ptr == nil {
		return
	}
	ce := C.TaInputEdit{
		start_byte:    C.uint32_t(edit.StartByte),
		old_end_byte:  C.uint32_t(edit.OldEndByte),
		new_end_byte:  C.uint32_t(edit.NewEndByte),
		start_point:   cPoint(edit.StartPoint),
		old_end_point: cPoint(edit.OldEndPoint),
		new_end_point: cPoint(edit.NewEndPoint),
	}
	C.ta_tree_edit(t.ptr, &ce)
	runtime.KeepAlive(t)
}

// Reparse incrementally reparses src using this tree (after [Tree.Edit]) as the
// previous tree.
func (t *Tree) Reparse(src []byte) (*Tree, error) {
	if t == nil || t.ptr == nil {
		return nil, ErrClosed
	}
	ptr, n := cBytes(src)
	var out *C.TaTree
	var errOut C.TaOwnedStr
	st := C.ta_tree_reparse(t.ptr, ptr, n, &out, &errOut)
	runtime.KeepAlive(src)
	runtime.KeepAlive(t)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newTreeHandle(out), nil
}

// ChangedRanges returns the byte/point ranges whose syntax structure changed
// between t (the old tree) and other (the new tree).
func (t *Tree) ChangedRanges(other *Tree) ([]Range, error) {
	if t == nil || t.ptr == nil || other == nil || other.ptr == nil {
		return nil, ErrClosed
	}
	var outPtr *C.TaRange
	var outLen C.size_t
	var errOut C.TaOwnedStr
	st := C.ta_tree_changed_ranges(t.ptr, other.ptr, &outPtr, &outLen, &errOut)
	runtime.KeepAlive(t)
	runtime.KeepAlive(other)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return copyAndFreeRanges(outPtr, outLen), nil
}

// IncludedRanges returns the ranges that were included when this tree was parsed.
func (t *Tree) IncludedRanges() ([]Range, error) {
	if t == nil || t.ptr == nil {
		return nil, ErrClosed
	}
	var outPtr *C.TaRange
	var outLen C.size_t
	var errOut C.TaOwnedStr
	st := C.ta_tree_included_ranges(t.ptr, &outPtr, &outLen, &errOut)
	runtime.KeepAlive(t)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return copyAndFreeRanges(outPtr, outLen), nil
}

func copyAndFreeRanges(ptr *C.TaRange, length C.size_t) []Range {
	if ptr == nil {
		return nil
	}
	defer C.ta_ranges_free(ptr, length)
	n := int(length)
	if n == 0 {
		return nil
	}
	cSlice := unsafe.Slice(ptr, n)
	res := make([]Range, n)
	for i := range n {
		res[i] = goRange(cSlice[i])
	}
	return res
}
