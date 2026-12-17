package tensorast_test

import (
	"errors"
	"sync"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestQueryCompileAndExec(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	qSrc := `
(function_declaration name: (identifier) @fn.name)
(type_spec name: (type_identifier) @type.name)
`
	q, err := tensorast.NewQuery(lang, qSrc)
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer q.Close()

	if got := q.PatternCount(); got != 2 {
		t.Errorf("PatternCount() = %d, want 2", got)
	}
	if got := q.CaptureCount(); got != 2 {
		t.Errorf("CaptureCount() = %d, want 2", got)
	}

	idx, ok := q.CaptureIndexForName("fn.name")
	if !ok {
		t.Fatalf("CaptureIndexForName(\"fn.name\") = false")
	}
	name, ok := q.CaptureName(idx)
	if !ok || name != "fn.name" {
		t.Errorf("CaptureName(%d) = (%q, %v), want (\"fn.name\", true)", idx, name, ok)
	}

	src := []byte("package p\ntype Widget struct{}\nfunc Build() Widget { return Widget{} }\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	res, err := q.Exec(tree, nil)
	if err != nil {
		t.Fatalf("Exec: %v", err)
	}
	if res.DidExceedMatchLimit {
		t.Errorf("DidExceedMatchLimit = true, want false")
	}

	found := map[string]string{}
	for _, m := range res.Matches {
		for _, c := range m.Captures {
			found[c.Name] = c.Node.Text(src)
		}
	}
	if found["fn.name"] != "Build" {
		t.Errorf("fn.name = %q, want %q", found["fn.name"], "Build")
	}
	if found["type.name"] != "Widget" {
		t.Errorf("type.name = %q, want %q", found["type.name"], "Widget")
	}
}

func TestQueryOptionsAndDisable(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	q, err := tensorast.NewQuery(lang, `
(function_declaration name: (identifier) @fn)
(var_spec name: (identifier) @var)
`)
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer q.Close()

	src := []byte("package p\nvar x = 1\nfunc a() {}\nfunc b() {}\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	// Disable pattern 1 (var_spec).
	q.DisablePattern(1)
	res, err := q.Exec(tree, nil)
	if err != nil {
		t.Fatalf("Exec: %v", err)
	}
	for _, m := range res.Matches {
		if m.PatternIndex == 1 {
			t.Errorf("disabled pattern 1 still matched")
		}
	}

	// Byte range restricting to the second function only.
	bStart := uint32(len("package p\nvar x = 1\nfunc a() {}\n"))
	resRange, err := q.Exec(tree, &tensorast.QueryOptions{
		StartByte: bStart,
		EndByte:   uint32(len(src)),
	})
	if err != nil {
		t.Fatalf("Exec(range): %v", err)
	}
	if len(resRange.Matches) != 1 || len(resRange.Matches[0].Captures) != 1 || resRange.Matches[0].Captures[0].Node.Text(src) != "b" {
		t.Errorf("ranged matches = %+v, want single match for 'b'", resRange.Matches)
	}

	// Lone StartByte (EndByte == 0) searches from StartByte to end of source.
	resLoneStart, err := q.Exec(tree, &tensorast.QueryOptions{
		StartByte: bStart,
	})
	if err != nil {
		t.Fatalf("Exec(lone StartByte): %v", err)
	}
	if len(resLoneStart.Matches) != 1 || len(resLoneStart.Matches[0].Captures) != 1 || resLoneStart.Matches[0].Captures[0].Node.Text(src) != "b" {
		t.Errorf("lone StartByte matches = %+v, want single match for 'b'", resLoneStart.Matches)
	}

	// Invalid byte range (StartByte > EndByte > 0) should return ErrInvalidRange.
	if _, err := q.Exec(tree, &tensorast.QueryOptions{StartByte: 20, EndByte: 10}); !errors.Is(err, tensorast.ErrInvalidRange) {
		t.Errorf("Exec(invalid range) err = %v, want ErrInvalidRange", err)
	}

	// MaxStartDepth = 0 means unlimited (matching C TaQueryOptions zero-init).
	zeroDepth := uint32(0)
	resZeroDepth, err := q.Exec(tree, &tensorast.QueryOptions{MaxStartDepth: &zeroDepth})
	if err != nil {
		t.Fatalf("Exec(MaxStartDepth=0): %v", err)
	}
	if len(resZeroDepth.Matches) != 2 {
		t.Errorf("MaxStartDepth=0 matches = %d, want 2 (unlimited)", len(resZeroDepth.Matches))
	}

	// MaxStartDepth = 1 matches depth-1 function_declaration but excludes deeper nodes.
	qDeep, err := tensorast.NewQuery(lang, "(identifier) @id")
	if err != nil {
		t.Fatalf("NewQuery(deep): %v", err)
	}
	defer qDeep.Close()
	depthOne := uint32(1)
	resDepth1, err := qDeep.Exec(tree, &tensorast.QueryOptions{MaxStartDepth: &depthOne})
	if err != nil {
		t.Fatalf("Exec(MaxStartDepth=1): %v", err)
	}
	if len(resDepth1.Matches) != 0 {
		t.Errorf("MaxStartDepth=1 identifier matches = %d, want 0 (identifiers are at depth >= 2)", len(resDepth1.Matches))
	}

	// MatchLimit = 1 caps in-flight matches cleanly.
	resLimit, err := q.Exec(tree, &tensorast.QueryOptions{MatchLimit: 1})
	if err != nil {
		t.Fatalf("Exec(MatchLimit=1): %v", err)
	}
	if len(resLimit.Matches) > 2 {
		t.Errorf("unexpected MatchLimit=1 match count = %d", len(resLimit.Matches))
	}

	// ExecNode scoped to a single function_declaration subtree.
	var secondFn tensorast.Node
	root := tree.RootNode()
	for i := range root.NamedChildCount() {
		ch := root.NamedChild(i)
		if ch.Kind() == "function_declaration" && ch.ChildByFieldName("name").Text(src) == "b" {
			secondFn = ch
			break
		}
	}
	if secondFn.IsNull() {
		t.Fatal("could not find second function_declaration")
	}
	resNode, err := q.ExecNode(secondFn, src, nil)
	if err != nil {
		t.Fatalf("ExecNode: %v", err)
	}
	if len(resNode.Matches) != 1 || resNode.Matches[0].Captures[0].Node.Text(src) != "b" {
		t.Errorf("ExecNode matches = %+v, want single match for 'b'", resNode.Matches)
	}

	// ExecNode with nil src uses the tree's stored source.
	resNodeNilSrc, err := q.ExecNode(secondFn, nil, nil)
	if err != nil {
		t.Fatalf("ExecNode(nil src): %v", err)
	}
	if len(resNodeNilSrc.Matches) != 1 || resNodeNilSrc.Matches[0].Captures[0].Node.Text(src) != "b" {
		t.Errorf("ExecNode(nil src) matches = %+v, want single match for 'b'", resNodeNilSrc.Matches)
	}

	// ExecNode with mismatched non-empty src returns ErrInvalidArg.
	if _, err := q.ExecNode(secondFn, []byte("different source"), nil); !errors.Is(err, tensorast.ErrInvalidArg) {
		t.Errorf("ExecNode(mismatched src) err = %v, want ErrInvalidArg", err)
	}

	// DisableCapture suppresses captures for @fn.
	q.DisableCapture("fn")
	resDisabled, err := q.Exec(tree, nil)
	if err != nil {
		t.Fatalf("Exec(after DisableCapture): %v", err)
	}
	for _, m := range resDisabled.Matches {
		if len(m.Captures) != 0 {
			t.Errorf("expected 0 captures after DisableCapture(\"fn\"), got %+v", m.Captures)
		}
	}
}

func TestQueryInvalidSyntaxAndConcurrency(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	if _, err := tensorast.NewQuery(lang, "(not_a_real_node_kind_xyz) @bad"); !errors.Is(err, tensorast.ErrQuery) {
		t.Errorf("NewQuery(invalid) err = %v, want ErrQuery", err)
	}

	q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)")
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer q.Close()

	src := []byte("package p\nfunc one() {}\nfunc two() {}\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	var wg sync.WaitGroup
	for range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for range 10 {
				res, err := q.Exec(tree, nil)
				if err != nil {
					t.Errorf("concurrent Exec: %v", err)
					return
				}
				if len(res.Matches) != 2 {
					t.Errorf("concurrent Exec matches = %d, want 2", len(res.Matches))
				}
			}
		}()
	}
	wg.Wait()
}
