package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"runtime"
	"sync"
	"unsafe"
)

// Tag represents a symbol definition or reference extracted from source code.
//
// StartByte and EndByte cover the matched construct (joined with the name range
// when the name lies outside). NameStartByte, NameEndByte, StartPoint,
// EndPoint, UTF16ColumnStart, and UTF16ColumnEnd all cover the symbol name
// (@name) node specifically.
type Tag struct {
	StartByte        uint32
	EndByte          uint32
	NameStartByte    uint32
	NameEndByte      uint32
	LineStartByte    uint32
	LineEndByte      uint32
	StartPoint       Point
	EndPoint         Point
	UTF16ColumnStart uint32
	UTF16ColumnEnd   uint32
	SyntaxTypeID     uint32
	SyntaxType       string
	Docs             string
	IsDefinition     bool
}

// Name slices the symbol's identifier bytes from src.
func (t Tag) Name(src []byte) string {
	start, end := int(t.NameStartByte), int(t.NameEndByte)
	if start < 0 || end < start || end > len(src) {
		return ""
	}
	return string(src[start:end])
}

// Line slices the source line containing the tag from src.
func (t Tag) Line(src []byte) string {
	start, end := int(t.LineStartByte), int(t.LineEndByte)
	if start < 0 || end < start || end > len(src) {
		return ""
	}
	return string(src[start:end])
}

// TagsResult holds the symbol tags extracted from a source file or [Tree].
type TagsResult struct {
	Tags     []Tag
	HasError bool
}

// TagsConfiguration is a compiled tags extraction configuration for a [Language].
//
// A TagsConfiguration is safe for concurrent use and concurrent Close across
// goroutines. Call Close when finished.
type TagsConfiguration struct {
	mu  sync.RWMutex
	ptr *C.TaTagsConfig
}

// Tags extracts symbol definitions and references from the tree using the
// language's built-in tags query pack.
//
// Known core query-pack limitations: the shipped C# ("csharp") tags pack fails
// with an invalid @module capture, and the shipped Swift ("swift") tags/locals
// packs fail configuration in the underlying tensor-syntax crate.
func (t *Tree) Tags() (*TagsResult, error) {
	if t == nil {
		return nil, ErrClosed
	}
	t.mu.RLock()
	defer t.mu.RUnlock()
	if t.ptr == nil {
		return nil, ErrClosed
	}
	var cRes C.TaTagsResult
	var errOut C.TaOwnedStr
	st := C.ta_tree_tags(t.ptr, &cRes, &errOut)
	runtime.KeepAlive(t)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return copyAndFreeTagsResult(cRes), nil
}

// NewTagsConfiguration compiles a custom tags configuration from tagsQuery and
// an optional localsQuery (pass "" if unused).
func NewTagsConfiguration(lang *Language, tagsQuery, localsQuery string) (*TagsConfiguration, error) {
	if lang == nil {
		return nil, ErrClosed
	}
	lang.mu.RLock()
	defer lang.mu.RUnlock()
	if lang.ptr == nil {
		return nil, ErrClosed
	}
	tPtr, tLen := cStringBytes(tagsQuery)
	lPtr, lLen := cStringBytes(localsQuery)
	var out *C.TaTagsConfig
	var errOut C.TaOwnedStr
	st := C.ta_tags_config_new(lang.ptr, tPtr, tLen, lPtr, lLen, &out, &errOut)
	runtime.KeepAlive(tagsQuery)
	runtime.KeepAlive(localsQuery)
	runtime.KeepAlive(lang)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	cfg := &TagsConfiguration{ptr: out}
	runtime.SetFinalizer(cfg, (*TagsConfiguration).Close)
	return cfg, nil
}

// Close releases the underlying native tags configuration. Close is idempotent.
func (c *TagsConfiguration) Close() {
	if c == nil {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.ptr == nil {
		return
	}
	runtime.SetFinalizer(c, nil)
	C.ta_tags_config_free(c.ptr)
	c.ptr = nil
}

// Generate parses src and extracts all symbol tags defined by this configuration.
func (c *TagsConfiguration) Generate(src []byte) (*TagsResult, error) {
	if c == nil {
		return nil, ErrClosed
	}
	c.mu.RLock()
	defer c.mu.RUnlock()
	if c.ptr == nil {
		return nil, ErrClosed
	}
	ptr, n := cBytes(src)
	var cRes C.TaTagsResult
	var errOut C.TaOwnedStr
	st := C.ta_tags_generate(c.ptr, ptr, n, &cRes, &errOut)
	runtime.KeepAlive(src)
	runtime.KeepAlive(c)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return copyAndFreeTagsResult(cRes), nil
}

func copyAndFreeTagsResult(cRes C.TaTagsResult) *TagsResult {
	defer C.ta_tags_result_free(cRes)

	count := int(cRes.count)
	tags := make([]Tag, count)
	if count > 0 && cRes.tags != nil {
		cTags := unsafe.Slice(cRes.tags, count)
		typeCache := make(map[uint32]string, 16)
		for i, ct := range cTags {
			typeID := uint32(ct.syntax_type_id)
			syntaxType, ok := typeCache[typeID]
			if !ok {
				syntaxType = goStringFromPtr(ct.syntax_type_ptr, ct.syntax_type_len)
				typeCache[typeID] = syntaxType
			}
			tags[i] = Tag{
				StartByte:        uint32(ct.start_byte),
				EndByte:          uint32(ct.end_byte),
				NameStartByte:    uint32(ct.name_start_byte),
				NameEndByte:      uint32(ct.name_end_byte),
				LineStartByte:    uint32(ct.line_start_byte),
				LineEndByte:      uint32(ct.line_end_byte),
				StartPoint:       goPoint(ct.start_point),
				EndPoint:         goPoint(ct.end_point),
				UTF16ColumnStart: uint32(ct.utf16_col_start),
				UTF16ColumnEnd:   uint32(ct.utf16_col_end),
				SyntaxTypeID:     typeID,
				SyntaxType:       syntaxType,
				Docs:             goStringFromPtr(ct.docs_ptr, ct.docs_len),
				IsDefinition:     bool(ct.is_definition),
			}
		}
	}

	return &TagsResult{
		Tags:     tags,
		HasError: bool(cRes.has_error),
	}
}
