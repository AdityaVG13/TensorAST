package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"runtime"
	"sync"
	"time"
	"unsafe"
)

// Parser parses source text into concrete syntax [Tree] values.
//
// Parser methods are safe for concurrent use; all operations are serialized by
// an internal mutex. Call Close when finished to release native memory
// deterministically.
type Parser struct {
	mu  sync.Mutex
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
	if p == nil {
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ptr == nil {
		return
	}
	runtime.SetFinalizer(p, nil)
	C.ta_parser_free(p.ptr)
	p.ptr = nil
}

// SetLanguage configures the grammar used for subsequent parses.
func (p *Parser) SetLanguage(lang *Language) error {
	if p == nil || lang == nil {
		return ErrClosed
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ptr == nil {
		return ErrClosed
	}
	lang.mu.RLock()
	defer lang.mu.RUnlock()
	if lang.ptr == nil {
		return ErrClosed
	}
	var errOut C.TaOwnedStr
	st := C.ta_parser_set_language(p.ptr, lang.ptr, &errOut)
	runtime.KeepAlive(lang)
	runtime.KeepAlive(p)
	return statusError(st, errOut)
}

// SetTimeout sets the per-parse time budget. A non-positive duration disables
// the timeout. Positive durations below 1 microsecond round up to 1 microsecond
// rather than disabling the timeout. When a parse exceeds the budget, [Parser.Parse]
// returns an error matching [ErrParseRefused].
func (p *Parser) SetTimeout(d time.Duration) {
	if d <= 0 {
		p.SetTimeoutMicros(0)
		return
	}
	micros := uint64(d / time.Microsecond)
	if micros == 0 {
		micros = 1
	}
	p.SetTimeoutMicros(micros)
}

// SetTimeoutMicros sets the per-parse timeout in microseconds (0 disables).
// When a parse exceeds the budget, [Parser.Parse] returns an error matching
// [ErrParseRefused].
func (p *Parser) SetTimeoutMicros(micros uint64) {
	if p == nil {
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ptr == nil {
		return
	}
	C.ta_parser_set_timeout_micros(p.ptr, C.uint64_t(micros))
	runtime.KeepAlive(p)
}

// SetIncludedRanges restricts parsing to the specified non-overlapping,
// monotonically ordered ranges of the source buffer. Passing an empty slice
// clears any previously set ranges so the entire document is parsed.
func (p *Parser) SetIncludedRanges(ranges []Range) error {
	if p == nil {
		return ErrClosed
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ptr == nil {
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
	if p == nil {
		return
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ptr == nil {
		return
	}
	C.ta_parser_reset(p.ptr)
	runtime.KeepAlive(p)
}

// Parse parses UTF-8 src into a syntax [Tree]. If oldTree is non-nil (and has
// had [Tree.Edit] called on it), the parser may reuse unchanged subtrees.
//
// Non-UTF-8 input returns an error matching [ErrInvalidUTF8]. Exceeding the
// configured timeout or parsing without a language set returns an error
// matching [ErrParseRefused].
func (p *Parser) Parse(src []byte, oldTree *Tree) (*Tree, error) {
	ptr, n := cBytes(src)
	tree, err := p.parseRaw(ptr, n, oldTree)
	runtime.KeepAlive(src)
	return tree, err
}

// ParseString is a zero-copy convenience wrapper around Parse for string inputs.
func (p *Parser) ParseString(src string, oldTree *Tree) (*Tree, error) {
	ptr, n := cStringBytes(src)
	tree, err := p.parseRaw(ptr, n, oldTree)
	runtime.KeepAlive(src)
	return tree, err
}

func (p *Parser) parseRaw(ptr *C.uint8_t, n C.size_t, oldTree *Tree) (*Tree, error) {
	if p == nil {
		return nil, ErrClosed
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.ptr == nil {
		return nil, ErrClosed
	}
	var oldPtr *C.TaTree
	if oldTree != nil {
		oldTree.mu.RLock()
		defer oldTree.mu.RUnlock()
		if oldTree.ptr == nil {
			return nil, ErrClosed
		}
		oldPtr = oldTree.ptr
	}
	var out *C.TaTree
	var errOut C.TaOwnedStr
	st := C.ta_parser_parse(p.ptr, ptr, n, oldPtr, &out, &errOut)
	runtime.KeepAlive(oldTree)
	runtime.KeepAlive(p)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newTreeHandle(out), nil
}
