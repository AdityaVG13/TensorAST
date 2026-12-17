# TensorAST Go Bindings

First-party Go bindings (`package tensorast`) for TensorAST via the C99 FFI in
[`crates/tensor-ffi`](../../crates/tensor-ffi).

All 40 shipped languages are embedded as compressed `.tlang.gz` artifacts in
`libtensor_ffi` with lazy one-time inflation on first activation, requiring no
grammar compilation toolchain or per-language C libraries at runtime.

## Prerequisites

- Rust 1.95+ (`cargo`) to build `tensor-ffi`
- Go 1.22+ with CGo enabled (`CGO_ENABLED=1`) and a C99 compiler (`gcc` or `clang`)

## Building & Testing

Build the native FFI library from the repository root first:

```sh
cargo build --release -p tensor-ffi
```

Then run `go vet` and the test suite (with race detection) inside `bindings/go`:

```sh
cd bindings/go
go vet ./...
go test -v -race ./...
```

On Linux, `cgo.go` links `libtensor_ffi.a` statically so `go test` and compiled
Go binaries run without `LD_LIBRARY_PATH`. On macOS, `cgo.go` embeds an `rpath`
to `target/release` and `target/debug`.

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

- **Deterministic cleanup**: `Language`, `Parser`, `Tree`, `Query`, and
  `TagsConfiguration` expose idempotent `Close()` methods and register
  `runtime.SetFinalizer` fallbacks.
- **Zero-allocation snapshots**: `Node` is a value type holding copied metadata
  and a Go pointer to its owning `*Tree`. `TreeCursor` is pure Go and needs no
  `Close()`.
- **Concurrency**:
  - `Language`, `Query` (post-setup), and `TagsConfiguration` are safe for
    concurrent read-only use across goroutines.
  - `Parser` is single-goroutine owned.
  - `Tree` supports concurrent reads, but `Tree.Edit` and `Tree.Close` must be
    externally synchronized against all concurrent accesses.

## Optional Corpus Validation

You can validate the Go bindings against any local directory of `.go` source
files using the opt-in `TENSOR_GO_CORPUS_DIR` environment variable:

```sh
TENSOR_GO_CORPUS_DIR=/path/to/go/repo go test -v -race -run TestCorpus ./...
```

When `TENSOR_GO_CORPUS_DIR` is unset, `TestCorpus` skips cleanly.
