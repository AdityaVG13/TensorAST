package tensorast_test

import (
	"bytes"
	"errors"
	"sync"
	"testing"
	"time"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestTreeBasicsAndClone(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	src := []byte("package demo\nfunc hello() string { return \"hi\" }\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	if tree.HasError() {
		t.Fatalf("HasError() = true, sexp = %s", tree.RootNode().ToSexp())
	}
	if !bytes.Equal(tree.Source(), src) {
		t.Errorf("Source() = %q, want %q", tree.Source(), src)
	}

	treeLang, err := tree.Language()
	if err != nil {
		t.Fatalf("Tree.Language(): %v", err)
	}
	defer treeLang.Close()
	if got := treeLang.SelectionName(); got != "go" {
		t.Errorf("Tree.Language().SelectionName() = %q, want %q", got, "go")
	}

	cloned, err := tree.Clone()
	if err != nil {
		t.Fatalf("Clone(): %v", err)
	}
	defer cloned.Close()

	if cloned.RootNode().ToSexp() != tree.RootNode().ToSexp() {
		t.Errorf("cloned sexp mismatch:\ngot:  %s\nwant: %s", cloned.RootNode().ToSexp(), tree.RootNode().ToSexp())
	}
}

func TestTreeEditReparseAndChangedRanges(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	oldSrc := []byte("package main\nfunc add(a int) int { return a + 1 }\n")
	newSrc := []byte("package main\nfunc add(a int) int { return a + 4200 }\n")

	oldTree, err := lang.Parse(oldSrc)
	if err != nil {
		t.Fatalf("Parse(oldSrc): %v", err)
	}
	defer oldTree.Close()

	// Replace "1" at byte 46..47 with "4200" at byte 46..50.
	idx := bytes.Index(oldSrc, []byte("1"))
	if idx < 0 {
		t.Fatal("could not locate edit byte")
	}
	col := uint32(idx - bytes.LastIndexByte(oldSrc[:idx], '\n') - 1)
	oldTree.Edit(tensorast.InputEdit{
		StartByte:   uint32(idx),
		OldEndByte:  uint32(idx + 1),
		NewEndByte:  uint32(idx + 4),
		StartPoint:  tensorast.Point{Row: 1, Column: col},
		OldEndPoint: tensorast.Point{Row: 1, Column: col + 1},
		NewEndPoint: tensorast.Point{Row: 1, Column: col + 4},
	})

	newTree, err := oldTree.Reparse(newSrc)
	if err != nil {
		t.Fatalf("Reparse: %v", err)
	}
	defer newTree.Close()

	if newTree.HasError() {
		t.Fatalf("newTree.HasError() = true, sexp = %s", newTree.RootNode().ToSexp())
	}
	if !bytes.Equal(newTree.Source(), newSrc) {
		t.Errorf("newTree.Source() = %q, want %q", newTree.Source(), newSrc)
	}

	changed, err := oldTree.ChangedRanges(newTree)
	if err != nil {
		t.Fatalf("ChangedRanges: %v", err)
	}
	// ChangedRanges should succeed and return valid ordered ranges.
	for _, r := range changed {
		if r.EndByte < r.StartByte {
			t.Errorf("invalid changed range: %+v", r)
		}
	}
}

func TestTreeCloseSafety(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("json")
	if err != nil {
		t.Fatalf("LanguageNamed(json): %v", err)
	}
	defer lang.Close()

	tree, err := lang.ParseString("[1, 2, 3]")
	if err != nil {
		t.Fatalf("ParseString: %v", err)
	}
	root := tree.RootNode()
	tree.Close()
	tree.Close()

	if !tree.RootNode().IsNull() {
		t.Errorf("closed RootNode().IsNull() = false, want true")
	}
	if !root.Child(0).IsNull() {
		t.Errorf("Child(0) on closed tree should return null Node")
	}
	if root.ToSexp() != "" {
		t.Errorf("ToSexp() on closed tree = %q, want empty", root.ToSexp())
	}
	if _, err := tree.Clone(); !errors.Is(err, tensorast.ErrClosed) {
		t.Errorf("closed Clone() err = %v, want ErrClosed", err)
	}
	if _, err := tree.Reparse([]byte("[]")); !errors.Is(err, tensorast.ErrClosed) {
		t.Errorf("closed Reparse() err = %v, want ErrClosed", err)
	}
}

func TestTreeReparsePreservesIncludedRangesAndTimeout(t *testing.T) {
	t.Parallel()

	t.Run("included_ranges", func(t *testing.T) {
		t.Parallel()

		lang, err := tensorast.LanguageNamed("json")
		if err != nil {
			t.Fatalf("LanguageNamed(json): %v", err)
		}
		defer lang.Close()

		p := tensorast.NewParser()
		defer p.Close()
		if err := p.SetLanguage(lang); err != nil {
			t.Fatalf("SetLanguage: %v", err)
		}

		// Valid JSON inside non-JSON surrounding text.
		oldSrc := []byte("prefix [1, 2] suffix")
		newSrc := []byte("prefix [1, 9] suffix")
		included := []tensorast.Range{{
			StartByte:  7,
			EndByte:    13,
			StartPoint: tensorast.Point{Row: 0, Column: 7},
			EndPoint:   tensorast.Point{Row: 0, Column: 13},
		}}
		if err := p.SetIncludedRanges(included); err != nil {
			t.Fatalf("SetIncludedRanges: %v", err)
		}

		tree, err := p.Parse(oldSrc, nil)
		if err != nil {
			t.Fatalf("Parse: %v", err)
		}
		defer tree.Close()

		// Edit "2" (11..12) -> "9" (11..12) inside the included range [7..13].
		tree.Edit(tensorast.InputEdit{
			StartByte:   11,
			OldEndByte:  12,
			NewEndByte:  12,
			StartPoint:  tensorast.Point{Row: 0, Column: 11},
			OldEndPoint: tensorast.Point{Row: 0, Column: 12},
			NewEndPoint: tensorast.Point{Row: 0, Column: 12},
		})

		reparsed, err := tree.Reparse(newSrc)
		if err != nil {
			t.Fatalf("Reparse: %v", err)
		}
		defer reparsed.Close()

		if reparsed.HasError() {
			t.Errorf("reparsed.HasError() = true, sexp = %s", reparsed.RootNode().ToSexp())
		}
		gotRanges, err := reparsed.IncludedRanges()
		if err != nil {
			t.Fatalf("reparsed.IncludedRanges(): %v", err)
		}
		if len(gotRanges) != 1 || gotRanges[0].StartByte != 7 || gotRanges[0].EndByte != 13 {
			t.Errorf("reparsed.IncludedRanges() = %+v, want [7..13]", gotRanges)
		}
	})

	t.Run("timeout", func(t *testing.T) {
		t.Parallel()

		lang, err := tensorast.LanguageNamed("go")
		if err != nil {
			t.Fatalf("LanguageNamed(go): %v", err)
		}
		defer lang.Close()

		p := tensorast.NewParser()
		defer p.Close()
		if err := p.SetLanguage(lang); err != nil {
			t.Fatalf("SetLanguage: %v", err)
		}

		// Generous enough for a 10-byte file, far too tight for a 2 MB file.
		p.SetTimeout(500 * time.Microsecond)
		smallSrc := []byte("package p\n")
		tree, err := p.Parse(smallSrc, nil)
		if err != nil {
			t.Fatalf("Parse(small): %v", err)
		}
		defer tree.Close()

		bigSrc := largeGoSource(2 * 1024 * 1024)
		tree.Edit(tensorast.InputEdit{
			StartByte:   0,
			OldEndByte:  uint32(len(smallSrc)),
			NewEndByte:  uint32(len(bigSrc)),
			StartPoint:  tensorast.Point{Row: 0, Column: 0},
			OldEndPoint: tensorast.Point{Row: 1, Column: 0},
			NewEndPoint: tensorast.Point{Row: 40000, Column: 0},
		})

		if _, err := tree.Reparse(bigSrc); !errors.Is(err, tensorast.ErrParseRefused) {
			t.Fatalf("Reparse(2MB with preserved 500us timeout) err = %v, want ErrParseRefused", err)
		}
	})
}

func TestTreeConcurrentReadsEditAndClose(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)")
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer q.Close()

	src := []byte("package p\nfunc alpha() {}\nfunc beta() {}\n")
	tree, err := lang.Parse(src)
	if err != nil {
		t.Fatalf("Parse: %v", err)
	}
	defer tree.Close()

	root := tree.RootNode()
	var wg sync.WaitGroup
	for range 8 {
		wg.Add(1)
		go func() {
			defer wg.Done()
			for range 25 {
				r := tree.RootNode()
				_ = r.Child(0)
				_ = root.Child(0)
				_ = root.ToSexp()
				_ = tree.HasError()
				_ = tree.Source()
				_, _ = tree.IncludedRanges()
				if cl, err := tree.Clone(); err == nil {
					cl.Close()
				}
				cur := tree.Walk()
				_ = cur.GotoFirstChild()
				_, _ = q.Exec(tree, nil)
				_, _ = tree.Tags()
			}
		}()
	}

	// Race Edit and Close against the concurrent readers.
	wg.Add(1)
	go func() {
		defer wg.Done()
		for range 5 {
			tree.Edit(tensorast.InputEdit{
				StartByte:   0,
				OldEndByte:  0,
				NewEndByte:  0,
				StartPoint:  tensorast.Point{},
				OldEndPoint: tensorast.Point{},
				NewEndPoint: tensorast.Point{},
			})
		}
		tree.Close()
	}()

	wg.Wait()
}
