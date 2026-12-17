package tensorast_test

import (
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func collectRecursive(n tensorast.Node, out *[]string) {
	*out = append(*out, n.Kind())
	for i := range n.ChildCount() {
		collectRecursive(n.Child(i), out)
	}
}

func collectCursor(cur *tensorast.TreeCursor) []string {
	var out []string
	if cur.Node().IsNull() {
		return out
	}
	for {
		out = append(out, cur.Node().Kind())
		if cur.GotoFirstChild() {
			continue
		}
		if cur.GotoNextSibling() {
			continue
		}
		for {
			if !cur.GotoParent() {
				return out
			}
			if cur.GotoNextSibling() {
				break
			}
		}
	}
}

func TestTreeCursorMatchesRecursiveDFS(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	src := []byte(`package sample

type Pair struct {
	A int
	B string
}

func (p Pair) Sum(n int) int {
	return p.A + n
}
`)
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	var want []string
	collectRecursive(tree.RootNode(), &want)

	cur := tree.Walk()
	got := collectCursor(cur)

	if len(got) != len(want) {
		t.Fatalf("cursor visited %d nodes, recursive visited %d", len(got), len(want))
	}
	for i := range want {
		if got[i] != want[i] {
			t.Fatalf("node %d mismatch: cursor=%q, recursive=%q", i, got[i], want[i])
		}
	}
}

func TestTreeCursorSubtreeBoundsAndFieldName(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	src := []byte("package p\nfunc alpha() {}\nfunc beta() {}\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	var firstFn tensorast.Node
	root := tree.RootNode()
	for i := range root.NamedChildCount() {
		ch := root.NamedChild(i)
		if ch.Kind() == "function_declaration" {
			firstFn = ch
			break
		}
	}
	if firstFn.IsNull() {
		t.Fatal("function_declaration not found")
	}

	cur := firstFn.Walk()
	if cur.Depth() != 0 {
		t.Errorf("initial Depth() = %d, want 0", cur.Depth())
	}
	if cur.FieldName() != "" {
		t.Errorf("cursor root FieldName() = %q, want empty", cur.FieldName())
	}
	if cur.GotoNextSibling() {
		t.Errorf("GotoNextSibling() at cursor root should return false")
	}
	if cur.GotoParent() {
		t.Errorf("GotoParent() at cursor root should return false")
	}

	// Find child with field name "name".
	if !cur.GotoFirstChild() {
		t.Fatal("GotoFirstChild() returned false")
	}
	foundName := false
	for {
		if cur.Depth() != 1 {
			t.Errorf("child Depth() = %d, want 1", cur.Depth())
		}
		if cur.FieldName() == "name" {
			if cur.Node().Text(src) != "alpha" {
				t.Errorf("name field text = %q, want %q", cur.Node().Text(src), "alpha")
			}
			foundName = true
			break
		}
		if !cur.GotoNextSibling() {
			break
		}
	}
	if !foundName {
		t.Errorf("did not find field \"name\" via cursor")
	}

	if !cur.GotoParent() || cur.Depth() != 0 || !cur.Node().Equal(firstFn) {
		t.Errorf("GotoParent() did not return to cursor root")
	}

	// GotoFirstChildForByte targeting "beta" in root.
	cur.Reset(root)
	betaOffset := uint32(len("package p\nfunc alpha() {}\nfunc "))
	idx := cur.GotoFirstChildForByte(betaOffset)
	if idx < 0 {
		t.Fatalf("GotoFirstChildForByte(%d) = %d, want >= 0", betaOffset, idx)
	}
	if cur.Node().Kind() != "function_declaration" {
		t.Errorf("GotoFirstChildForByte landed on %q, want function_declaration", cur.Node().Kind())
	}
}

func TestTreeCursorNullNode(t *testing.T) {
	t.Parallel()

	cur := tensorast.NewTreeCursor(tensorast.Node{})
	if !cur.Node().IsNull() {
		t.Errorf("expected null Node")
	}
	if cur.GotoFirstChild() || cur.GotoNextSibling() || cur.GotoParent() {
		t.Errorf("expected all navigation methods to return false on null cursor")
	}
	if cur.GotoFirstChildForByte(0) != -1 {
		t.Errorf("expected GotoFirstChildForByte to return -1 on null cursor")
	}
}
