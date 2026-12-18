package tensorast

import (
	"errors"
	"testing"
)

func TestPanicAcrossFFIBoundary(t *testing.T) {
	t.Parallel()

	err := triggerPanicForTest()
	if !errors.Is(err, ErrPanic) {
		t.Fatalf("triggerPanicForTest() err = %v, want ErrPanic", err)
	}
	var taErr *Error
	if !errors.As(err, &taErr) || taErr.Code != StatusPanic {
		t.Fatalf("triggerPanicForTest() = %#v, want *Error with StatusPanic", err)
	}
}
