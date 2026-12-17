// Package tensorast provides idiomatic Go bindings to TensorAST, a one-pass
// bounded-fuel syntax parser, query engine, and tag extractor supporting 40
// languages through a single C99 FFI runtime (crates/tensor-ffi).
//
// # Resource Management
//
// Handle types ([Language], [Parser], [Tree], [Query], and [TagsConfiguration])
// own native Rust heap allocations that are invisible to the Go garbage
// collector. Calling Close on every handle when finished is REQUIRED — a tree
// parsed from a 1 MB source file can retain ~100 MB of native memory while
// appearing tiny on the Go heap, so unclosed handles can OOM the process before
// GC runs. Close is idempotent and safe to call multiple times. A
// [runtime.SetFinalizer] fallback is registered only as a last-resort safety
// net, not a substitute for explicit Close calls.
//
// [Node] values are value snapshots holding copied metadata (including copied
// Go strings for Kind and FieldName) and a pointer to their owning [*Tree].
// [TreeCursor] walks a copied preorder snapshot in pure Go and requires no
// Close call.
//
// # Concurrency
//
//   - [Language], [Query] (after configuration via DisableCapture/DisablePattern),
//     and [TagsConfiguration] are safe for concurrent read-only use from
//     multiple goroutines.
//   - [Parser] is safe for concurrent use; all methods are serialized by an
//     internal mutex. For parallel parsing throughput, use one Parser per
//     goroutine.
//   - [Tree] and its [Node] values are safe for concurrent use: reads acquire a
//     shared [sync.RWMutex] read lock, while [Tree.Edit] and [Tree.Close]
//     acquire an exclusive write lock. Operations after Close return [ErrClosed]
//     or zero values cleanly.
package tensorast
