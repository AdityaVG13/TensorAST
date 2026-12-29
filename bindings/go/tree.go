package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"runtime"
	"sync"
	"sync/atomic"
	"unsafe"
)

// Tree represents a parsed concrete syntax tree.
//
// Tree and its [Node] values are safe for concurrent use: read operations take
// a shared read lock, while [Tree.Edit] and [Tree.Close] take an exclusive
// write lock. Call Close when finished to release native memory
// deterministically.
type Tree struct {
	mu       sync.RWMutex
	ptr      *C.TaTree
	editGen  uint64
	strMu    sync.Mutex
	strCache atomic.Pointer[map[cStrKey]string]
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
	if t == nil {
		return
	}
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.ptr == nil {
		return
	}
	runtime.SetFinalizer(t, nil)
	C.ta_tree_free(t.ptr)
	t.ptr = nil
	t.strCache.Store(nil)
}

func (t *Tree) internCStr(ptr *C.uint8_t, n C.size_t) string {
	if ptr == nil || n == 0 {
		return ""
	}
	key := cStrKey{ptr: ptr, length: n}
	if m := t.strCache.Load(); m != nil {
		if s, ok := (*m)[key]; ok {
			return s
		}
	}
	return t.internCStrSlow(key)
}

func (t *Tree) internCStrSlow(key cStrKey) string {
	t.strMu.Lock()
	defer t.strMu.Unlock()
	old := t.strCache.Load()
	if old != nil {
		if s, ok := (*old)[key]; ok {
			return s
		}
	}
	s := string(unsafe.Slice((*byte)(unsafe.Pointer(key.ptr)), key.length))
	next := make(map[cStrKey]string, func() int {
		if old == nil {
			return 16
		}
		return len(*old) + 1
	}())
	if old != nil {
		for k, v := range *old {
			next[k] = v
		}
	}
	next[key] = s
	t.strCache.Store(&next)
	return s
}

// Clone creates an independent copy of the tree.
func (t *Tree) Clone() (*Tree, error) {
	if t == nil {
		return nil, ErrClosed
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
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
	if t == nil {
		return Node{}
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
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
	if t == nil {
		return false
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
		return false
	}
	res := bool(C.ta_tree_has_error(t.ptr))
	runtime.KeepAlive(t)
	return res
}

// Source returns a copy of the source bytes stored in the tree.
func (t *Tree) Source() []byte {
	if t == nil {
		return nil
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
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
	if t == nil {
		return nil, ErrClosed
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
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
	if t == nil {
		return
	}
	t.mu.Lock()
	defer t.mu.Unlock()
	if t.ptr == nil {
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
	t.editGen++
	runtime.KeepAlive(t)
}

// Reparse incrementally reparses src using this tree (after [Tree.Edit]) as the
// previous tree, preserving the parser timeout. A tree parsed over the whole
// input is reparsed over all of src, even after an insertion at the start; a
// tree parsed with restricted ranges keeps its edited included ranges.
func (t *Tree) Reparse(src []byte) (*Tree, error) {
	if t == nil {
		return nil, ErrClosed
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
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

// rlockTwoTrees acquires RLock on both trees in a deterministic pointer order
// to prevent AB-BA deadlocks when concurrent writers are present.
func rlockTwoTrees(a, b *Tree) func() {
	if a == b {
		a.mu.RLock()
		return a.mu.RUnlock
	}
	if uintptr(unsafe.Pointer(a)) < uintptr(unsafe.Pointer(b)) {
		a.mu.RLock()
		b.mu.RLock()
		return func() {
			b.mu.RUnlock()
			a.mu.RUnlock()
		}
	}
	b.mu.RLock()
	a.mu.RLock()
	return func() {
		a.mu.RUnlock()
		b.mu.RUnlock()
	}
}

// ChangedRanges returns the byte/point ranges whose syntax structure changed
// between t (the old tree) and other (the new tree).
func (t *Tree) ChangedRanges(other *Tree) ([]Range, error) {
	if t == nil || other == nil {
		return nil, ErrClosed
	}
	unlock := rlockTwoTrees(t, other)
	defer unlock()
	if t.ptr == nil || other.ptr == nil {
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
	if t == nil {
		return nil, ErrClosed
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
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
