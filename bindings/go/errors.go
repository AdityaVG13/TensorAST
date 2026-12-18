package tensorast

/*
#include "tensorast.h"
*/
import "C"

import (
	"errors"
	"fmt"
)

// Status represents a status code returned by the TensorAST C FFI.
type Status int32

const (
	StatusOK              Status = C.TA_OK
	StatusNullArg         Status = C.TA_ERR_NULL_ARG
	StatusInvalidUTF8     Status = C.TA_ERR_INVALID_UTF8
	StatusUnknownLanguage Status = C.TA_ERR_UNKNOWN_LANGUAGE
	StatusLanguageLoad    Status = C.TA_ERR_LANGUAGE_LOAD
	StatusParseRefused    Status = C.TA_ERR_PARSE_REFUSED
	StatusInvalidRange    Status = C.TA_ERR_INVALID_RANGE
	StatusQuery           Status = C.TA_ERR_QUERY
	StatusTags            Status = C.TA_ERR_TAGS
	StatusOutOfRange      Status = C.TA_ERR_OUT_OF_RANGE
	StatusPanic           Status = C.TA_ERR_PANIC
	StatusInvalidArg      Status = C.TA_ERR_INVALID_ARG
)

// String returns a human-readable label for the status code.
func (s Status) String() string {
	switch s {
	case StatusOK:
		return "ok"
	case StatusNullArg:
		return "null argument"
	case StatusInvalidUTF8:
		return "invalid UTF-8"
	case StatusUnknownLanguage:
		return "unknown language"
	case StatusLanguageLoad:
		return "language load error"
	case StatusParseRefused:
		return "parse refused"
	case StatusInvalidRange:
		return "invalid range"
	case StatusQuery:
		return "query error"
	case StatusTags:
		return "tags error"
	case StatusOutOfRange:
		return "out of range"
	case StatusPanic:
		return "internal panic across FFI boundary"
	case StatusInvalidArg:
		return "invalid argument"
	default:
		return fmt.Sprintf("unknown status (%d)", int32(s))
	}
}

// Sentinel errors returned via [Error.Unwrap] or directly by Go wrapper checks.
var (
	ErrNullArg         = errors.New("tensorast: null argument")
	ErrInvalidUTF8     = errors.New("tensorast: invalid UTF-8")
	ErrUnknownLanguage = errors.New("tensorast: unknown language")
	ErrLanguageLoad    = errors.New("tensorast: language load failed")
	ErrParseRefused    = errors.New("tensorast: parse refused")
	ErrInvalidRange    = errors.New("tensorast: invalid range")
	ErrQuery           = errors.New("tensorast: query error")
	ErrTags            = errors.New("tensorast: tags error")
	ErrOutOfRange      = errors.New("tensorast: out of range")
	ErrPanic           = errors.New("tensorast: internal panic")
	ErrInvalidArg      = errors.New("tensorast: invalid argument")
	ErrClosed          = errors.New("tensorast: handle is closed")
)

// Error represents a structured error returned by the TensorAST FFI.
type Error struct {
	Code    Status
	Message string
}

// Error implements the error interface.
func (e *Error) Error() string {
	if e == nil {
		return "<nil>"
	}
	if e.Message != "" {
		return fmt.Sprintf("tensorast: %s", e.Message)
	}
	return fmt.Sprintf("tensorast: %s", e.Code.String())
}

// Unwrap returns the sentinel error corresponding to e.Code so callers can use
// [errors.Is].
func (e *Error) Unwrap() error {
	if e == nil {
		return nil
	}
	switch e.Code {
	case StatusNullArg:
		return ErrNullArg
	case StatusInvalidUTF8:
		return ErrInvalidUTF8
	case StatusUnknownLanguage:
		return ErrUnknownLanguage
	case StatusLanguageLoad:
		return ErrLanguageLoad
	case StatusParseRefused:
		return ErrParseRefused
	case StatusInvalidRange:
		return ErrInvalidRange
	case StatusQuery:
		return ErrQuery
	case StatusTags:
		return ErrTags
	case StatusOutOfRange:
		return ErrOutOfRange
	case StatusPanic:
		return ErrPanic
	case StatusInvalidArg:
		return ErrInvalidArg
	default:
		return nil
	}
}
