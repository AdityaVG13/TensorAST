package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"math"
	"runtime"
	"slices"
	"unsafe"
)

// Query is a compiled tree-sitter S-expression query for a specific [Language].
//
// Once configured (via DisableCapture / DisablePattern), a Query is safe for
// concurrent execution across goroutines. Call Close when finished.
type Query struct {
	ptr          *C.TaQuery
	captureNames []string
}

// QueryOptions configures execution bounds for [Query.Exec] and [Query.ExecNode].
// A zero-value QueryOptions imposes no byte range, match limit, or depth limit.
type QueryOptions struct {
	// StartByte and EndByte restrict matches to a byte range when EndByte > 0
	// (or StartByte > 0). Both zero means unbounded.
	StartByte uint32
	EndByte   uint32
	// MatchLimit caps the number of in-flight matches (0 means unlimited).
	MatchLimit uint32
	// MaxStartDepth caps the maximum tree depth at which a match may start.
	// A nil pointer means unlimited.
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
	if lang == nil || lang.ptr == nil {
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
	if q == nil || q.ptr == nil {
		return
	}
	runtime.SetFinalizer(q, nil)
	C.ta_query_free(q.ptr)
	q.ptr = nil
}

// PatternCount returns the number of patterns in the query.
func (q *Query) PatternCount() int {
	if q == nil || q.ptr == nil {
		return 0
	}
	n := int(C.ta_query_pattern_count(q.ptr))
	runtime.KeepAlive(q)
	return n
}

// CaptureCount returns the number of distinct capture names in the query.
func (q *Query) CaptureCount() int {
	if q == nil || q.ptr == nil {
		return 0
	}
	n := int(C.ta_query_capture_count(q.ptr))
	runtime.KeepAlive(q)
	return n
}

// CaptureName returns the capture name at index, or ("", false) if out of bounds.
func (q *Query) CaptureName(index uint32) (string, bool) {
	if q == nil || q.ptr == nil {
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
	if q == nil || q.ptr == nil || len(q.captureNames) == 0 {
		return nil
	}
	return slices.Clone(q.captureNames)
}

// CaptureIndexForName resolves a capture name to its numeric capture index.
func (q *Query) CaptureIndexForName(name string) (uint32, bool) {
	if q == nil || q.ptr == nil {
		return 0, false
	}
	ptr, n := cStringBytes(name)
	var outIdx C.uint32_t
	ok := bool(C.ta_query_capture_index_for_name(q.ptr, ptr, n, &outIdx))
	runtime.KeepAlive(name)
	runtime.KeepAlive(q)
	return uint32(outIdx), ok
}

// DisableCapture disables a capture by name. Must not be called concurrently
// with [Query.Exec].
func (q *Query) DisableCapture(name string) {
	if q == nil || q.ptr == nil {
		return
	}
	ptr, n := cStringBytes(name)
	C.ta_query_disable_capture(q.ptr, ptr, n)
	runtime.KeepAlive(name)
	runtime.KeepAlive(q)
}

// DisablePattern disables the pattern at patternIndex. Must not be called
// concurrently with [Query.Exec].
func (q *Query) DisablePattern(patternIndex int) {
	if q == nil || q.ptr == nil || patternIndex < 0 {
		return
	}
	C.ta_query_disable_pattern(q.ptr, C.size_t(patternIndex))
	runtime.KeepAlive(q)
}

// Exec runs the query over the entire tree using the source stored in tree.
func (q *Query) Exec(tree *Tree, opts *QueryOptions) (*QueryResult, error) {
	if q == nil || q.ptr == nil || tree == nil || tree.ptr == nil {
		return nil, ErrClosed
	}
	srcView := C.ta_tree_source(tree.ptr)
	res, err := q.execRaw(tree, 0, srcView.ptr, srcView.len, opts)
	runtime.KeepAlive(tree)
	return res, err
}

// ExecNode runs the query over the subtree rooted at node, evaluating
// predicates against src.
func (q *Query) ExecNode(node Node, src []byte, opts *QueryOptions) (*QueryResult, error) {
	if q == nil || q.ptr == nil {
		return nil, ErrClosed
	}
	if node.tree == nil || node.tree.ptr == nil {
		return nil, ErrClosed
	}
	ptr, n := cBytes(src)
	res, err := q.execRaw(node.tree, node.descendantIdx, ptr, n, opts)
	runtime.KeepAlive(src)
	return res, err
}

func (q *Query) execRaw(tree *Tree, rootDescIdx uint32, srcPtr *C.uint8_t, srcLen C.size_t, opts *QueryOptions) (*QueryResult, error) {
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
	for i, cm := range cMatches {
		start := int(cm.capture_start)
		count := int(cm.capture_count)
		var caps []QueryCapture
		if count > 0 && start >= 0 && start+count <= len(cCaptures) {
			caps = make([]QueryCapture, count)
			for j := range count {
				cc := cCaptures[start+j]
				idx := uint32(cc.capture_index)
				var name string
				if int(idx) < len(captureNames) {
					name = captureNames[idx]
				}
				caps[j] = QueryCapture{
					Node:  goNode(tree, cc.node),
					Index: idx,
					Name:  name,
				}
			}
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
