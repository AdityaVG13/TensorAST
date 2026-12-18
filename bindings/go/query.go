package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"math"
	"runtime"
	"slices"
	"sync"
	"unsafe"
)

// Query is a compiled tree-sitter S-expression query for a specific [Language].
//
// Query methods are safe for concurrent use across goroutines; readers share an
// internal read lock while DisableCapture, DisablePattern, and Close take the
// write lock. Call Close when finished.
//
// Note: `#set!` query properties are not exposed by this API.
type Query struct {
	mu           sync.RWMutex
	ptr          *C.TaQuery
	captureNames []string
}

// QueryOptions configures execution bounds for [Query.Exec] and [Query.ExecNode].
// A zero-value QueryOptions imposes no byte range, match limit, or depth limit.
type QueryOptions struct {
	// StartByte and EndByte restrict matches to a half-open byte range
	// [StartByte, EndByte). When both are 0, the entire source is searched.
	// When StartByte > 0 and EndByte == 0, EndByte defaults to the end of the
	// source buffer. When EndByte > 0 and StartByte > EndByte, Exec returns
	// ErrInvalidRange.
	StartByte uint32
	EndByte   uint32
	// MatchLimit caps the number of in-flight matches (0 means unlimited).
	MatchLimit uint32
	// MaxStartDepth caps the maximum tree depth at which a match may start.
	// A nil pointer, 0, or math.MaxUint32 means unlimited.
	MaxStartDepth *uint32
}

// QueryCapture is a single captured node within a [QueryMatch].
type QueryCapture struct {
	Node  Node
	Index uint32
	Name  string
}

// QueryMatch is a single pattern match produced by [Query.Exec].
type QueryMatch struct {
	PatternIndex uint32
	Captures     []QueryCapture
}

// QueryResult holds all matches produced by a batch query execution.
type QueryResult struct {
	Matches             []QueryMatch
	DidExceedMatchLimit bool
}

// NewQuery compiles an S-expression query source against lang.
func NewQuery(lang *Language, source string) (*Query, error) {
	if lang == nil {
		return nil, ErrClosed
	}
	lang.mu.RLock()
	defer lang.mu.RUnlock()
	if lang.ptr == nil {
		return nil, ErrClosed
	}
	ptr, n := cStringBytes(source)
	var out *C.TaQuery
	var errOut C.TaOwnedStr
	st := C.ta_query_new(lang.ptr, ptr, n, &out, &errOut)
	runtime.KeepAlive(source)
	runtime.KeepAlive(lang)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	q := &Query{ptr: out}
	runtime.SetFinalizer(q, (*Query).Close)
	if n := q.CaptureCount(); n > 0 {
		names := make([]string, n)
		for i := range n {
			name, _ := q.CaptureName(uint32(i))
			names[i] = name
		}
		q.captureNames = names
	}
	return q, nil
}

// Close releases the underlying native query. Close is idempotent.
func (q *Query) Close() {
	if q == nil {
		return
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.ptr == nil {
		return
	}
	runtime.SetFinalizer(q, nil)
	C.ta_query_free(q.ptr)
	q.ptr = nil
}

// PatternCount returns the number of patterns in the query.
func (q *Query) PatternCount() int {
	if q == nil {
		return 0
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil {
		return 0
	}
	n := int(C.ta_query_pattern_count(q.ptr))
	runtime.KeepAlive(q)
	return n
}

// CaptureCount returns the number of distinct capture names in the query.
func (q *Query) CaptureCount() int {
	if q == nil {
		return 0
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil {
		return 0
	}
	n := int(C.ta_query_capture_count(q.ptr))
	runtime.KeepAlive(q)
	return n
}

// CaptureName returns the capture name at index, or ("", false) if out of bounds.
func (q *Query) CaptureName(index uint32) (string, bool) {
	if q == nil {
		return "", false
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil {
		return "", false
	}
	defer runtime.KeepAlive(q)
	v := C.ta_query_capture_name(q.ptr, C.uint32_t(index))
	if v.ptr == nil {
		return "", false
	}
	return goStringFromView(v), true
}

// CaptureNames returns all capture names in capture-index order.
func (q *Query) CaptureNames() []string {
	if q == nil {
		return nil
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil || len(q.captureNames) == 0 {
		return nil
	}
	return slices.Clone(q.captureNames)
}

// CaptureIndexForName resolves a capture name to its numeric capture index.
func (q *Query) CaptureIndexForName(name string) (uint32, bool) {
	if q == nil {
		return 0, false
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil {
		return 0, false
	}
	ptr, n := cStringBytes(name)
	var outIdx C.uint32_t
	ok := bool(C.ta_query_capture_index_for_name(q.ptr, ptr, n, &outIdx))
	runtime.KeepAlive(name)
	runtime.KeepAlive(q)
	return uint32(outIdx), ok
}

// DisableCapture disables a capture by name.
func (q *Query) DisableCapture(name string) {
	if q == nil {
		return
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.ptr == nil {
		return
	}
	ptr, n := cStringBytes(name)
	C.ta_query_disable_capture(q.ptr, ptr, n)
	runtime.KeepAlive(name)
	runtime.KeepAlive(q)
}

// DisablePattern disables the pattern at patternIndex.
func (q *Query) DisablePattern(patternIndex int) {
	if q == nil || patternIndex < 0 {
		return
	}
	q.mu.Lock()
	defer q.mu.Unlock()
	if q.ptr == nil {
		return
	}
	C.ta_query_disable_pattern(q.ptr, C.size_t(patternIndex))
	runtime.KeepAlive(q)
}

// Exec runs the query over the entire tree using the source stored in tree.
func (q *Query) Exec(tree *Tree, opts *QueryOptions) (*QueryResult, error) {
	if q == nil || tree == nil {
		return nil, ErrClosed
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil {
		return nil, ErrClosed
	}
	tree.mu.RLock()
	defer tree.mu.RUnlock()
	if tree.ptr == nil {
		return nil, ErrClosed
	}
	res, err := q.execRawLocked(tree, 0, nil, 0, opts)
	runtime.KeepAlive(tree)
	return res, err
}

// ExecNode runs the query over the subtree rooted at node, evaluating
// predicates against src. Pass nil/empty src to use the tree's stored source;
// passing non-empty bytes that do not match the tree's source returns an error.
func (q *Query) ExecNode(node Node, src []byte, opts *QueryOptions) (*QueryResult, error) {
	if q == nil || node.tree == nil {
		return nil, ErrClosed
	}
	q.mu.RLock()
	defer q.mu.RUnlock()
	if q.ptr == nil {
		return nil, ErrClosed
	}
	node.tree.mu.RLock()
	defer node.tree.mu.RUnlock()
	if node.tree.ptr == nil {
		return nil, ErrClosed
	}
	ptr, n := cBytes(src)
	res, err := q.execRawLocked(node.tree, node.descendantIdx, ptr, n, opts)
	runtime.KeepAlive(src)
	return res, err
}

func (q *Query) execRawLocked(tree *Tree, rootDescIdx uint32, srcPtr *C.uint8_t, srcLen C.size_t, opts *QueryOptions) (*QueryResult, error) {
	cOpts := C.TaQueryOptions{
		max_start_depth: C.uint32_t(math.MaxUint32),
	}
	if opts != nil {
		cOpts.start_byte = C.uint32_t(opts.StartByte)
		cOpts.end_byte = C.uint32_t(opts.EndByte)
		cOpts.match_limit = C.uint32_t(opts.MatchLimit)
		if opts.MaxStartDepth != nil {
			cOpts.max_start_depth = C.uint32_t(*opts.MaxStartDepth)
		}
	}

	var cRes C.TaQueryResult
	var errOut C.TaOwnedStr
	st := C.ta_query_exec(q.ptr, tree.ptr, C.uint32_t(rootDescIdx), srcPtr, srcLen, &cOpts, &cRes, &errOut)
	runtime.KeepAlive(tree)
	runtime.KeepAlive(q)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	defer C.ta_query_result_free(cRes)

	captureNames := q.captureNames
	matchCount := int(cRes.match_count)
	captureCount := int(cRes.capture_count)

	var cMatches []C.TaQueryMatch
	if matchCount > 0 && cRes.matches != nil {
		cMatches = unsafe.Slice(cRes.matches, matchCount)
	}
	var cCaptures []C.TaQueryCapture
	if captureCount > 0 && cRes.captures != nil {
		cCaptures = unsafe.Slice(cRes.captures, captureCount)
	}

	matches := make([]QueryMatch, matchCount)
	allCaps := make([]QueryCapture, len(cCaptures))
	if len(cCaptures) > 0 {
		strCache := make(map[cStrKey]string, 32)
		for i, cc := range cCaptures {
			idx := uint32(cc.capture_index)
			var name string
			if int(idx) < len(captureNames) {
				name = captureNames[idx]
			}
			allCaps[i] = QueryCapture{
				Node:  goNodeWithCache(tree, cc.node, strCache),
				Index: idx,
				Name:  name,
			}
		}
	}
	for i, cm := range cMatches {
		start := int(cm.capture_start)
		count := int(cm.capture_count)
		var caps []QueryCapture
		if count > 0 && start >= 0 && start+count <= len(allCaps) {
			caps = allCaps[start : start+count : start+count]
		}
		matches[i] = QueryMatch{
			PatternIndex: uint32(cm.pattern_index),
			Captures:     caps,
		}
	}

	return &QueryResult{
		Matches:             matches,
		DidExceedMatchLimit: bool(cRes.did_exceed_match_limit),
	}, nil
}
