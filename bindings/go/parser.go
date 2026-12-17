package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"runtime"
	"time"
	"unsafe"
)

// Parser parses source text into concrete syntax [Tree] values.
//
// A Parser is single-goroutine owned and must not be used concurrently without
// external synchronization. Call Close when finished.
type Parser struct {
	ptr *C.TaParser
}

// NewParser allocates a new Parser with no language configured.
func NewParser() *Parser {
	ptr := C.ta_parser_new()
	if ptr == nil {
		return nil
	}
	p := &Parser{ptr: ptr}
	runtime.SetFinalizer(p, (*Parser).Close)
	return p
}

// Close releases the underlying native parser. Close is idempotent.
func (p *Parser) Close() {
	if p == nil || p.ptr == nil {
		return
	}
	runtime.SetFinalizer(p, nil)
	C.ta_parser_free(p.ptr)
	p.ptr = nil
}

// SetLanguage configures the grammar used for subsequent parses.
func (p *Parser) SetLanguage(lang *Language) error {
	if p == nil || p.ptr == nil || lang == nil || lang.ptr == nil {
		return ErrClosed
	}
	var errOut C.TaOwnedStr
	st := C.ta_parser_set_language(p.ptr, lang.ptr, &errOut)
	runtime.KeepAlive(lang)
	runtime.KeepAlive(p)
	return statusError(st, errOut)
}

// SetTimeout sets the per-parse time budget. A non-positive duration disables
// the timeout.
func (p *Parser) SetTimeout(d time.Duration) {
	if d <= 0 {
		p.SetTimeoutMicros(0)
		return
	}
	p.SetTimeoutMicros(uint64(d / time.Microsecond))
}

// SetTimeoutMicros sets the per-parse timeout in microseconds (0 disables).
func (p *Parser) SetTimeoutMicros(micros uint64) {
	if p == nil || p.ptr == nil {
		return
	}
	C.ta_parser_set_timeout_micros(p.ptr, C.uint64_t(micros))
	runtime.KeepAlive(p)
}

// SetIncludedRanges restricts parsing to the specified non-overlapping,
// monotonically ordered ranges of the source buffer. Passing an empty slice
// clears any previously set ranges so the entire document is parsed.
func (p *Parser) SetIncludedRanges(ranges []Range) error {
	if p == nil || p.ptr == nil {
		return ErrClosed
	}
	var cPtr *C.TaRange
	var cRanges []C.TaRange
	if len(ranges) > 0 {
		cRanges = make([]C.TaRange, len(ranges))
		for i, r := range ranges {
			cRanges[i] = cRange(r)
		}
		cPtr = (*C.TaRange)(unsafe.Pointer(unsafe.SliceData(cRanges)))
	}
	var errOut C.TaOwnedStr
	st := C.ta_parser_set_included_ranges(p.ptr, cPtr, C.size_t(len(cRanges)), &errOut)
	runtime.KeepAlive(cRanges)
	runtime.KeepAlive(p)
	return statusError(st, errOut)
}

// Reset clears any internal parser state so the next parse starts fresh.
func (p *Parser) Reset() {
	if p == nil || p.ptr == nil {
		return
	}
	C.ta_parser_reset(p.ptr)
	runtime.KeepAlive(p)
}

// Parse parses src into a syntax [Tree]. If oldTree is non-nil (and has had
// [Tree.Edit] called on it), the parser may reuse unchanged subtrees.
func (p *Parser) Parse(src []byte, oldTree *Tree) (*Tree, error) {
	if p == nil || p.ptr == nil {
		return nil, ErrClosed
	}
	var oldPtr *C.TaTree
	if oldTree != nil {
		if oldTree.ptr == nil {
			return nil, ErrClosed
		}
		oldPtr = oldTree.ptr
	}
	ptr, n := cBytes(src)
	var out *C.TaTree
	var errOut C.TaOwnedStr
	st := C.ta_parser_parse(p.ptr, ptr, n, oldPtr, &out, &errOut)
	runtime.KeepAlive(src)
	runtime.KeepAlive(oldTree)
	runtime.KeepAlive(p)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newTreeHandle(out), nil
}

// ParseString is a convenience wrapper around Parse for string inputs.
func (p *Parser) ParseString(src string, oldTree *Tree) (*Tree, error) {
	return p.Parse([]byte(src), oldTree)
}
