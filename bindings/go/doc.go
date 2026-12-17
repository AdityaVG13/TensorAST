// Package tensorast provides idiomatic Go bindings to TensorAST, a one-pass
// bounded-fuel syntax parser, query engine, and tag extractor supporting 40
// languages through a single C99 FFI runtime (crates/tensor-ffi).
//
// # Resource Management
//
// Handle types ([Language], [Parser], [Tree], [Query], and [TagsConfiguration])
// own native Rust allocations. Call Close on each handle when finished to
// release memory deterministically; Close is idempotent and safe to call
// multiple times. A [runtime.SetFinalizer] safety net is also registered on
// every handle so unclosed handles are eventually reclaimed by the Go garbage
// collector.
//
// [Node] values are lightweight snapshots that keep their owning [*Tree]
// reachable for garbage collection. [TreeCursor] is implemented in pure Go and
// requires no Close call.
//
// # Concurrency
//
//   - [Language], [Query] (after configuration via DisableCapture/DisablePattern),
//     and [TagsConfiguration] are safe for concurrent read-only use from
//     multiple goroutines.
//   - [Parser] is single-goroutine owned; create one Parser per goroutine or
//     synchronize access externally.
//   - [Tree] is safe for concurrent read-only traversal, querying, and tag
//     extraction, but [Tree.Edit] and [Tree.Close] must not race with any
//     concurrent access to the same Tree or its Nodes.
package tensorast
