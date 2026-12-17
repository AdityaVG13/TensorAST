package tensorast_test

import (
	"bytes"
	"fmt"
	"testing"
	"time"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestPerfSiblingLoopLinear(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	var buf bytes.Buffer
	buf.WriteString("package perf\n")
	for i := range 2200 {
		fmt.Fprintf(&buf, "var v%04d = %d + %d\n", i, i, i+1)
	}
	src := buf.Bytes()

	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	start := time.Now()
	count := 0
	for n := tree.RootNode().NamedChild(0); !n.IsNull(); n = n.NextNamedSibling() {
		count++
	}
	elapsed := time.Since(start)

	if count < 2200 {
		t.Fatalf("visited %d siblings, want >= 2200", count)
	}
	if elapsed > 2*time.Second {
		t.Errorf("sibling loop over %d bytes (%d nodes) took %v, expected linear (<2s)", len(src), count, elapsed)
	}
}

func TestPerfPreorderWalkLargeJSON(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		t.Fatalf("LanguageNamed(json): %v", err)
	}
	defer lang.Close()

	const elems = 40000
	var buf bytes.Buffer
	buf.Grow(elems * 3)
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
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	start := time.Now()
	cur := tree.Walk()
	visited := 0
	if !cur.Node().IsNull() {
		for {
			visited++
			if cur.GotoFirstChild() {
				continue
			}
			if cur.GotoNextSibling() {
				continue
			}
			done := false
			for {
				if !cur.GotoParent() {
					done = true
					break
				}
				if cur.GotoNextSibling() {
					break
				}
			}
			if done {
				break
			}
		}
	}
	elapsed := time.Since(start)

	if visited < elems {
		t.Fatalf("preorder walk visited %d nodes, want >= %d", visited, elems)
	}
	if elapsed > 2*time.Second {
		t.Errorf("preorder walk over %d-element JSON array (%d nodes) took %v, expected linear (<2s)", elems, visited, elapsed)
	}
}

func TestPerfRangedQueryLargeFile(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	var buf bytes.Buffer
	buf.Grow(1024 * 1024)
	buf.WriteString("package perf\nfunc first() int { return 1 }\n")
	for buf.Len() < 1024*1024 {
		buf.WriteString("func filler(a, b int) int { return a + b }\n")
	}
	src := buf.Bytes()

	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)")
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer q.Close()

	start := time.Now()
	res, err := q.Exec(tree, &tensorast.QueryOptions{
		StartByte: 0,
		EndByte:   40,
	})
	elapsed := time.Since(start)
	if err != nil {
		t.Fatalf("Exec(range): %v", err)
	}
	if len(res.Matches) != 1 || res.Matches[0].Captures[0].Node.Text(src) != "first" {
		t.Fatalf("unexpected ranged matches: %+v", res.Matches)
	}
	if elapsed > 500*time.Millisecond {
		t.Errorf("ranged query on 1 MB file took %v, want <500ms", elapsed)
	}
}
