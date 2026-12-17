package tensorast

/*
#cgo CFLAGS: -I${SRCDIR}/../../crates/tensor-ffi/include
#cgo linux LDFLAGS: -L${SRCDIR}/../../target/release-ffi -L${SRCDIR}/../../target/release -L${SRCDIR}/../../target/debug -Wl,-Bstatic -ltensor_ffi -Wl,-Bdynamic -lm -ldl -lpthread
#cgo darwin LDFLAGS: -L${SRCDIR}/../../target/release-ffi -L${SRCDIR}/../../target/release -L${SRCDIR}/../../target/debug -Wl,-rpath,${SRCDIR}/../../target/release-ffi -Wl,-rpath,${SRCDIR}/../../target/release -Wl,-rpath,${SRCDIR}/../../target/debug -ltensor_ffi -lm -ldl
#include "tensorast.h"
*/
import "C"

import (
	"bytes"
	"fmt"
	"runtime"
	"unsafe"
)

func init() {
	if got, want := ABIVersion(), uint32(C.TA_ABI_VERSION); got != want {
		panic(fmt.Sprintf(
			"tensorast: C FFI ABI version mismatch: linked libtensor_ffi reports %d, header expects %d; rebuild with `cargo build --profile release-ffi -p tensor-ffi`",
			got, want,
		))
	}
}

func triggerPanicForTest() error {
	var errOut C.TaOwnedStr
	st := C.ta_test_trigger_panic(&errOut)
	return statusError(st, errOut)
}

// ABIVersion returns the TensorAST C FFI ABI version implemented by the linked
// native library.
func ABIVersion() uint32 {
	return uint32(C.ta_abi_version())
}

// LanguageABIVersion returns the newest grammar ABI version supported by the
// linked TensorAST runtime.
func LanguageABIVersion() uint32 {
	return uint32(C.ta_language_abi_version())
}

// cBytes returns a C pointer and length for a Go byte slice without copying.
// Empty slices return (nil, 0), which the C ABI accepts as an empty slice.
func cBytes(b []byte) (*C.uint8_t, C.size_t) {
	if len(b) == 0 {
		return nil, 0
	}
	return (*C.uint8_t)(unsafe.Pointer(unsafe.SliceData(b))), C.size_t(len(b))
}

// cStringBytes returns a C pointer and length for a Go string without copying.
// Empty strings return (nil, 0), which the C ABI accepts as an empty slice.
func cStringBytes(s string) (*C.uint8_t, C.size_t) {
	if len(s) == 0 {
		return nil, 0
	}
	return (*C.uint8_t)(unsafe.Pointer(unsafe.StringData(s))), C.size_t(len(s))
}

// goStringFromView copies a borrowed C UTF-8 view into a Go string.
func goStringFromView(v C.TaStrView) string {
	if v.ptr == nil || v.len == 0 {
		return ""
	}
	return string(unsafe.Slice((*byte)(unsafe.Pointer(v.ptr)), v.len))
}

// goBytesFromView copies a borrowed C byte view into a Go byte slice.
func goBytesFromView(v C.TaStrView) []byte {
	if v.ptr == nil || v.len == 0 {
		return nil
	}
	return bytes.Clone(unsafe.Slice((*byte)(unsafe.Pointer(v.ptr)), v.len))
}

// goStringFromOwned copies an owned C UTF-8 buffer into a Go string and frees
// the underlying Rust allocation.
func goStringFromOwned(s C.TaOwnedStr) string {
	if s.ptr == nil {
		return ""
	}
	defer C.ta_string_free(s)
	if s.len == 0 {
		return ""
	}
	return string(unsafe.Slice((*byte)(unsafe.Pointer(s.ptr)), s.len))
}

type cStrKey struct {
	ptr    *C.uint8_t
	length C.size_t
}

func goStringFromPtr(ptr *C.uint8_t, n C.size_t) string {
	if ptr == nil || n == 0 {
		return ""
	}
	return string(unsafe.Slice((*byte)(unsafe.Pointer(ptr)), n))
}

func internCStrLocal(cache map[cStrKey]string, ptr *C.uint8_t, n C.size_t) string {
	if ptr == nil || n == 0 {
		return ""
	}
	key := cStrKey{ptr: ptr, length: n}
	if s, ok := cache[key]; ok {
		return s
	}
	s := string(unsafe.Slice((*byte)(unsafe.Pointer(ptr)), n))
	cache[key] = s
	return s
}

// statusError converts a non-OK C status and optional owned error message into
// a Go *Error, freeing errOut if populated.
func statusError(status C.TaStatus, errOut C.TaOwnedStr) error {
	msg := goStringFromOwned(errOut)
	if status == C.TA_OK {
		return nil
	}
	code := Status(status)
	if msg == "" {
		msg = code.String()
	}
	return &Error{
		Code:    code,
		Message: msg,
	}
}

func cPoint(p Point) C.TaPoint {
	return C.TaPoint{
		row:    C.uint32_t(p.Row),
		column: C.uint32_t(p.Column),
	}
}

func goPoint(p C.TaPoint) Point {
	return Point{
		Row:    uint32(p.row),
		Column: uint32(p.column),
	}
}

func cRange(r Range) C.TaRange {
	return C.TaRange{
		start_byte:  C.uint32_t(r.StartByte),
		end_byte:    C.uint32_t(r.EndByte),
		start_point: cPoint(r.StartPoint),
		end_point:   cPoint(r.EndPoint),
	}
}

func goRange(r C.TaRange) Range {
	return Range{
		StartByte:  uint32(r.start_byte),
		EndByte:    uint32(r.end_byte),
		StartPoint: goPoint(r.start_point),
		EndPoint:   goPoint(r.end_point),
	}
}

func goNode(tree *Tree, cn C.TaNode) Node {
	defer runtime.KeepAlive(tree)
	if cn.tree == nil {
		return Node{}
	}
	return Node{
		tree:            tree,
		kind:            tree.internCStr(cn.kind_ptr, cn.kind_len),
		fieldName:       tree.internCStr(cn.field_ptr, cn.field_len),
		id:              uint64(cn.node_id),
		descendantIdx:   uint32(cn.descendant_idx),
		childCount:      uint32(cn.child_count),
		namedChildCount: uint32(cn.named_child_count),
		startByte:       uint32(cn.start_byte),
		endByte:         uint32(cn.end_byte),
		startPoint:      goPoint(cn.start_point),
		endPoint:        goPoint(cn.end_point),
		kindID:          uint16(cn.kind_id),
		grammarID:       uint16(cn.grammar_id),
		flags:           uint8(cn.flags),
	}
}

func goNodeWithCache(tree *Tree, cn C.TaNode, cache map[cStrKey]string) Node {
	if cn.tree == nil {
		return Node{}
	}
	return Node{
		tree:            tree,
		kind:            internCStrLocal(cache, cn.kind_ptr, cn.kind_len),
		fieldName:       internCStrLocal(cache, cn.field_ptr, cn.field_len),
		id:              uint64(cn.node_id),
		descendantIdx:   uint32(cn.descendant_idx),
		childCount:      uint32(cn.child_count),
		namedChildCount: uint32(cn.named_child_count),
		startByte:       uint32(cn.start_byte),
		endByte:         uint32(cn.end_byte),
		startPoint:      goPoint(cn.start_point),
		endPoint:        goPoint(cn.end_point),
		kindID:          uint16(cn.kind_id),
		grammarID:       uint16(cn.grammar_id),
		flags:           uint8(cn.flags),
	}
}
