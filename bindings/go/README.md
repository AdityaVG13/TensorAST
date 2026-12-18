# TensorAST Go Bindings

First-party Go bindings (`package tensorast`) for TensorAST via the C99 FFI in
[`crates/tensor-ffi`](../../crates/tensor-ffi).

All 40 shipped languages are embedded as compressed `.tlang.gz` artifacts in
`libtensor_ffi` with lazy one-time inflation on first activation, requiring no
grammar compilation toolchain or per-language C libraries at runtime.

## Prerequisites & Installation

- Rust 1.95+ (`cargo`) to build `tensor-ffi`
- Go 1.22+ with CGo enabled (`CGO_ENABLED=1`) and a C99 compiler (`gcc` or `clang`)

**Note on `go get`:** Running `go get github.com/AdityaVG13/TensorAST/bindings/go`
alone will fail at compile time (`tensorast.h: No such file or directory`)
because `cgo.go` links against relative paths (`../../crates/tensor-ffi/include`
and `../../target/release-ffi`). To use these bindings from another Go module:

1. Check out the TensorAST repository locally.
2. Build the native FFI library with the `release-ffi` profile:

   ```sh
   cargo build --profile release-ffi -p tensor-ffi
   ```

3. Point your module at the local checkout with a `replace` directive in `go.mod`:

   ```go
   replace github.com/AdityaVG13/TensorAST/bindings/go => /path/to/TensorAST/bindings/go
   ```

> Always build with `--profile release-ffi` rather than `--release`. The
> workspace `[profile.release]` uses `panic = "abort"`, which prevents the FFI
> boundary from catching Rust panics. `[profile.release-ffi]` inherits
> `release` with `panic = "unwind"` so panics convert cleanly into `ErrPanic`.

## Building & Testing

Build the native FFI library from the repository root first:

```sh
cargo build --profile release-ffi -p tensor-ffi
```

Then run `go vet` and the test suite (with race detection) inside `bindings/go`:

```sh
cd bindings/go
go vet ./...
go test -v -race ./...
```

On Linux, `cgo.go` links `libtensor_ffi.a` statically from
`target/release-ffi` (built with `cargo build --profile release-ffi -p tensor-ffi`,
falling back to `target/debug`), so `go test` and compiled Go binaries run
without `LD_LIBRARY_PATH`. On macOS, `cgo.go` embeds an `rpath` to
`target/release-ffi` and `target/debug` (**macOS is currently untested**; CI
runs the Go suite on Ubuntu Linux only). `target/release` is intentionally
excluded because the workspace `[profile.release]` uses `panic = "abort"`.

At package initialization, `cgo.go` verifies `ABIVersion()` against the header's
`TA_ABI_VERSION` and panics with a rebuild hint if the linked `libtensor_ffi`
library is stale.

## Quickstart

```go
package main

import (
	"fmt"
	"log"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func main() {
	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		log.Fatal(err)
	}
	defer lang.Close()

	src := []byte("package main\nfunc add(a, b int) int { return a + b }\n")
	tree, err := lang.Parse(src)
	if err != nil {
		log.Fatal(err)
	}
	defer tree.Close()

	root := tree.RootNode()
	fmt.Println(root.Kind(), "has_error:", tree.HasError())

	tags, err := tree.Tags()
	if err != nil {
		log.Fatal(err)
	}
	for _, tag := range tags.Tags {
		fmt.Printf("%s %s (%v)\n", tag.SyntaxType, tag.Name(src), tag.IsDefinition)
	}
}
```

## Resource Management & Concurrency

- **Explicit `Close()` is required**: `Language`, `Parser`, `Tree`, `Query`,
  and `TagsConfiguration` own native Rust heap allocations that Go's garbage
  collector cannot see (for example, a tree parsed from a 1 MB file can hold
  ~100 MB of native memory against a tiny Go heap footprint). Always call
  `Close()` deterministically (e.g. via `defer`); `Close()` is idempotent.
  `runtime.SetFinalizer` is registered only as a last-resort safety net and
  will not prevent OOMs under allocation pressure.
- **Value snapshots**: `Node` is a value type holding copied metadata
  (including copied Go `string` fields for `Kind` and `FieldName`) and a Go
  pointer to its owning `*Tree`. Metadata accessors on a `Node` require zero
  cgo calls. `TreeCursor` walks a copied preorder snapshot in pure Go and needs
  no `Close()`.
- **Concurrency**:
  - `Language`, `Query` (post-setup), and `TagsConfiguration` are safe for
    concurrent read-only use across goroutines.
  - `Parser` is safe for concurrent use (serialized internally by a mutex); use
    one `Parser` per goroutine for parallel parsing throughput.
  - `Tree` and its `Node` values are safe for concurrent use: reads hold a
    shared `sync.RWMutex` read lock while `Tree.Edit` and `Tree.Close` hold an
    exclusive write lock.

## Known Limitations

- **Language selection**: `LanguageNamed` accepts canonical catalog selection
  names only (see `LanguageNames()`); aliases such as `"js"` or `"golang"` are
  not accepted. Use `LanguageFromPath` to resolve by file extension.
- **Query properties**: `#set!` query properties are not exposed.
- **Built-in tags packs**: in the underlying `tensor-syntax` crate, the shipped
  C# (`csharp`) tags pack fails with an invalid `@module` capture, and the
  shipped Swift (`swift`) tags/locals packs fail `NewTagsConfiguration`.
- **Parse timeouts**: exceeding a `Parser` timeout returns `ErrParseRefused`.
  There is no out-of-band cancellation mechanism for an in-flight parse other
  than the parser timeout.

## Optional Corpus Validation

You can validate the Go bindings against any local directory of `.go` source
files using the opt-in `TENSOR_GO_CORPUS_DIR` environment variable:

```sh
TENSOR_GO_CORPUS_DIR=/path/to/go/repo go test -v -race -run TestCorpus ./...
```

When `TENSOR_GO_CORPUS_DIR` is unset, `TestCorpus` skips cleanly.
