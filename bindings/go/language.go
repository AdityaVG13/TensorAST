package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"runtime"
	"sync"
)

// Language is an immutable handle to a compiled TensorAST grammar.
//
// Language handles are safe for concurrent read-only use and concurrent Close
// across goroutines. Call Close when done to release the underlying native
// handle deterministically.
type Language struct {
	mu  sync.RWMutex
	ptr *C.TaLanguage
}

func newLanguageHandle(ptr *C.TaLanguage) *Language {
	if ptr == nil {
		return nil
	}
	l := &Language{ptr: ptr}
	runtime.SetFinalizer(l, (*Language).Close)
	return l
}

// Close releases the underlying native language handle. Close is idempotent.
func (l *Language) Close() {
	if l == nil {
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.ptr == nil {
		return
	}
	runtime.SetFinalizer(l, nil)
	C.ta_language_free(l.ptr)
	l.ptr = nil
}

// LanguageCount returns the number of languages registered in the embedded roster.
func LanguageCount() int {
	return int(C.ta_language_count())
}

// LanguageNames returns the selection names of all languages in the roster.
func LanguageNames() []string {
	n := LanguageCount()
	names := make([]string, 0, n)
	for i := 0; i < n; i++ {
		v := C.ta_language_name_at(C.size_t(i))
		if v.ptr != nil {
			names = append(names, goStringFromView(v))
		}
	}
	return names
}

// LanguageNamed selects a language by its canonical catalog selection name (for
// example "go", "rust", "python", "csharp", or "json"). Aliases such as "js"
// or "golang" are not accepted; use [LanguageNames] to inspect valid names or
// [LanguageFromPath] to resolve by file extension.
func LanguageNamed(name string) (*Language, error) {
	ptr, n := cStringBytes(name)
	var out *C.TaLanguage
	var errOut C.TaOwnedStr
	st := C.ta_language_named(ptr, n, &out, &errOut)
	runtime.KeepAlive(name)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newLanguageHandle(out), nil
}

// LanguageFromPath selects a language from a file path or filename based on
// its extension or well-known filename.
func LanguageFromPath(path string) (*Language, error) {
	ptr, n := cStringBytes(path)
	var out *C.TaLanguage
	var errOut C.TaOwnedStr
	st := C.ta_language_from_path(ptr, n, &out, &errOut)
	runtime.KeepAlive(path)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newLanguageHandle(out), nil
}

// LanguageFromSource detects a language from source content (such as shebangs
// or modelines).
func LanguageFromSource(src []byte) (*Language, error) {
	ptr, n := cBytes(src)
	var out *C.TaLanguage
	var errOut C.TaOwnedStr
	st := C.ta_language_from_source(ptr, n, &out, &errOut)
	runtime.KeepAlive(src)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newLanguageHandle(out), nil
}

// LanguageFromBytes loads a language from raw or gzip-compressed `.tlang` bytes.
func LanguageFromBytes(data []byte) (*Language, error) {
	ptr, n := cBytes(data)
	var out *C.TaLanguage
	var errOut C.TaOwnedStr
	st := C.ta_language_from_bytes(ptr, n, &out, &errOut)
	runtime.KeepAlive(data)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newLanguageHandle(out), nil
}

// LanguageLoadInstalled loads a language from the local offline TensorAST store.
func LanguageLoadInstalled(name string) (*Language, error) {
	ptr, n := cStringBytes(name)
	var out *C.TaLanguage
	var errOut C.TaOwnedStr
	st := C.ta_language_load_installed(ptr, n, &out, &errOut)
	runtime.KeepAlive(name)
	if err := statusError(st, errOut); err != nil {
		return nil, err
	}
	return newLanguageHandle(out), nil
}

// SelectionName returns the canonical roster selection name of the language,
// or an empty string if the language is closed or anonymous.
func (l *Language) SelectionName() string {
	if l == nil {
		return ""
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	if l.ptr == nil {
		return ""
	}
	defer runtime.KeepAlive(l)
	return goStringFromView(C.ta_language_selection_name(l.ptr))
}

// Name returns the grammar's self-reported name, or an empty string if closed
// or unavailable.
func (l *Language) Name() string {
	if l == nil {
		return ""
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	if l.ptr == nil {
		return ""
	}
	defer runtime.KeepAlive(l)
	return goStringFromView(C.ta_language_name(l.ptr))
}

// ABIVersion returns the ABI version of the compiled language artifact, or 0
// if the handle is closed.
func (l *Language) ABIVersion() uint32 {
	if l == nil {
		return 0
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	if l.ptr == nil {
		return 0
	}
	defer runtime.KeepAlive(l)
	return uint32(C.ta_language_abi_version_of(l.ptr))
}

// IsParseable reports whether the language has a parseable grammar artifact
// available in this build.
func (l *Language) IsParseable() bool {
	if l == nil {
		return false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	if l.ptr == nil {
		return false
	}
	defer runtime.KeepAlive(l)
	return bool(C.ta_language_is_parseable(l.ptr))
}

// QueryPack returns a built-in query pack (such as "highlights", "tags",
// "locals", "indents", or "injections") for the language, if present.
func (l *Language) QueryPack(pack string) (string, bool) {
	if l == nil {
		return "", false
	}
	l.mu.RLock()
	defer l.mu.RUnlock()
	if l.ptr == nil {
		return "", false
	}
	defer runtime.KeepAlive(l)
	ptr, n := cStringBytes(pack)
	v := C.ta_language_query_pack(l.ptr, ptr, n)
	runtime.KeepAlive(pack)
	if v.ptr == nil {
		return "", false
	}
	return goStringFromView(v), true
}

// Parse is a convenience helper that parses src with a temporary [Parser]
// configured for this language. For repeated parses, reuse a [Parser].
func (l *Language) Parse(src []byte) (*Tree, error) {
	if l == nil {
		return nil, ErrClosed
	}
	p := NewParser()
	defer p.Close()
	if err := p.SetLanguage(l); err != nil {
		return nil, err
	}
	return p.Parse(src, nil)
}

// ParseString is a zero-copy convenience helper equivalent to l.Parse([]byte(src)).
func (l *Language) ParseString(src string) (*Tree, error) {
	if l == nil {
		return nil, ErrClosed
	}
	p := NewParser()
	defer p.Close()
	if err := p.SetLanguage(l); err != nil {
		return nil, err
	}
	return p.ParseString(src, nil)
}
