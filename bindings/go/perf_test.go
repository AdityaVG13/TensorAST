package tensorast_test

import (
	"bytes"
	"fmt"
	"testing"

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

	count := 0
	for n := tree.RootNode().NamedChild(0); !n.IsNull(); n = n.NextNamedSibling() {
		count++
	}

	if count < 2200 {
		t.Fatalf("visited %d siblings, want >= 2200", count)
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

	if visited < elems {
		t.Fatalf("preorder walk visited %d nodes, want >= %d", visited, elems)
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

	res, err := q.Exec(tree, &tensorast.QueryOptions{
		StartByte: 0,
		EndByte:   40,
	})
	if err != nil {
		t.Fatalf("Exec(range): %v", err)
	}
	if len(res.Matches) != 1 || res.Matches[0].Captures[0].Node.Text(src) != "first" {
		t.Fatalf("unexpected ranged matches: %+v", res.Matches)
	}
}
