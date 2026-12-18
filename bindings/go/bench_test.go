package tensorast_test

import (
	"bytes"
	"fmt"
	"strings"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func BenchmarkWalk40kJSON(b *testing.B) {
	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		b.Fatal(err)
	}
	defer lang.Close()

	const elems = 40000
	var buf bytes.Buffer
	buf.Grow(elems*2 + 2)
	buf.WriteByte('[')
	for i := range elems {
		if i > 0 {
			buf.WriteByte(',')
		}
		buf.WriteByte('1')
	}
	buf.WriteByte(']')
	src := buf.Bytes()

	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		tree, err := lang.Parse(src)
		if err != nil {
			b.Fatal(err)
		}
		cur := tree.Walk()
		if cur.Node().IsNull() {
			b.Fatal("null root")
		}
		tree.Close()
	}
}

func BenchmarkWalkCachedTree40kJSON(b *testing.B) {
	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		b.Fatal(err)
	}
	defer lang.Close()

	const elems = 40000
	var buf bytes.Buffer
	buf.Grow(elems*2 + 2)
	buf.WriteByte('[')
	for i := range elems {
		if i > 0 {
			buf.WriteByte(',')
		}
		buf.WriteByte('1')
	}
	buf.WriteByte(']')

	tree, err := lang.Parse(buf.Bytes())
	if err != nil {
		b.Fatal(err)
	}
	defer tree.Close()

	_ = tree.Walk()

	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		cur := tree.Walk()
		if cur.Node().IsNull() {
			b.Fatal("null root")
		}
	}
}

func BenchmarkSiblingLoop(b *testing.B) {
	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		b.Fatal(err)
	}
	defer lang.Close()

	var buf bytes.Buffer
	buf.WriteString("package bench\n")
	for i := range 2000 {
		fmt.Fprintf(&buf, "var v%04d = %d + %d\n", i, i, i+1)
	}
	tree, err := lang.Parse(buf.Bytes())
	if err != nil {
		b.Fatal(err)
	}
	defer tree.Close()

	root := tree.RootNode()
	_ = root.NamedChild(0)

	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		count := 0
		for n := root.NamedChild(0); !n.IsNull(); n = n.NextNamedSibling() {
			count++
		}
		if count < 2000 {
			b.Fatalf("count=%d", count)
		}
	}
}

func BenchmarkQueryFullFile(b *testing.B) {
	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		b.Fatal(err)
	}
	defer lang.Close()

	var buf bytes.Buffer
	buf.WriteString("package bench\n")
	for i := range 1000 {
		fmt.Fprintf(&buf, "func fn%04d(x int) int { return x + %d }\n", i, i)
	}
	tree, err := lang.Parse(buf.Bytes())
	if err != nil {
		b.Fatal(err)
	}
	defer tree.Close()

	q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)")
	if err != nil {
		b.Fatal(err)
	}
	defer q.Close()

	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		res, err := q.Exec(tree, nil)
		if err != nil {
			b.Fatal(err)
		}
		if len(res.Matches) != 1000 {
			b.Fatalf("matches=%d", len(res.Matches))
		}
	}
}

func BenchmarkQueryRanged1MB(b *testing.B) {
	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		b.Fatal(err)
	}
	defer lang.Close()

	var buf bytes.Buffer
	buf.Grow(1024 * 1024)
	buf.WriteString("package bench\nfunc first() int { return 1 }\n")
	for buf.Len() < 1024*1024 {
		buf.WriteString("func filler(a, b int) int { return a + b }\n")
	}
	tree, err := lang.Parse(buf.Bytes())
	if err != nil {
		b.Fatal(err)
	}
	defer tree.Close()

	q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)")
	if err != nil {
		b.Fatal(err)
	}
	defer q.Close()

	opts := &tensorast.QueryOptions{StartByte: 0, EndByte: 40}
	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		res, err := q.Exec(tree, opts)
		if err != nil {
			b.Fatal(err)
		}
		if len(res.Matches) != 1 {
			b.Fatalf("matches=%d", len(res.Matches))
		}
	}
}

func BenchmarkParseString(b *testing.B) {
	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		b.Fatal(err)
	}
	defer lang.Close()

	p := tensorast.NewParser()
	defer p.Close()
	if err := p.SetLanguage(lang); err != nil {
		b.Fatal(err)
	}

	var sb strings.Builder
	sb.WriteString("package bench\n")
	for i := range 200 {
		fmt.Fprintf(&sb, "func fn%03d(x int) int { return x + %d }\n", i, i)
	}
	src := sb.String()

	b.ReportAllocs()
	b.ResetTimer()
	for range b.N {
		tree, err := p.ParseString(src, nil)
		if err != nil {
			b.Fatal(err)
		}
		tree.Close()
	}
}
