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
