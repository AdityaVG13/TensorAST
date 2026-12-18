package tensorast_test

import (
	"errors"
	"sync"
	"testing"

	tensorast "github.com/AdityaVG13/TensorAST/bindings/go"
)

func TestConcurrentHandleCloseAndMutatorRaces(t *testing.T) {
	t.Parallel()

	src := []byte("package main\nfunc Alpha() {}\nfunc Beta() {}\n")

	t.Run("query_exec_disable_and_close", func(t *testing.T) {
		t.Parallel()

		lang, err := tensorast.LanguageNamed("go")
		if err != nil {
			t.Fatalf("LanguageNamed(go): %v", err)
		}
		defer lang.Close()

		tree, err := lang.Parse(src)
		if err != nil {
			t.Fatalf("Parse: %v", err)
		}
		defer tree.Close()

		const pairs = 8
		var wg sync.WaitGroup
		for range pairs {
			q, err := tensorast.NewQuery(lang, "(function_declaration name: (identifier) @fn)\n(package_clause) @pkg")
			if err != nil {
				t.Fatalf("NewQuery: %v", err)
			}
			wg.Add(3)
			go func() {
				defer wg.Done()
				for range 32 {
					_, _ = q.Exec(tree, nil)
					_, _ = q.ExecNode(tree.RootNode(), nil, nil)
					_ = q.PatternCount()
					_ = q.CaptureCount()
					_, _ = q.CaptureName(0)
					_ = q.CaptureNames()
					_, _ = q.CaptureIndexForName("fn")
				}
			}()
			go func() {
				defer wg.Done()
				for range 16 {
					q.DisableCapture("pkg")
					q.DisablePattern(1)
				}
			}()
			go func() {
				defer wg.Done()
				q.Close()
				q.Close()
			}()
		}
		wg.Wait()
	})

	t.Run("language_methods_and_close", func(t *testing.T) {
		t.Parallel()

		const pairs = 8
		var wg sync.WaitGroup
		for range pairs {
			lang, err := tensorast.LanguageNamed("go")
			if err != nil {
				t.Fatalf("LanguageNamed(go): %v", err)
			}
			wg.Add(2)
			go func() {
				defer wg.Done()
				p := tensorast.NewParser()
				defer p.Close()
				for range 16 {
					_ = lang.SelectionName()
					_ = lang.Name()
					_ = lang.ABIVersion()
					_ = lang.IsParseable()
					_, _ = lang.QueryPack("tags")
					_ = p.SetLanguage(lang)
					if q, qErr := tensorast.NewQuery(lang, "(package_clause) @p"); qErr == nil {
						q.Close()
					}
				}
			}()
			go func() {
				defer wg.Done()
				lang.Close()
				lang.Close()
			}()
		}
		wg.Wait()
	})

	t.Run("tags_config_generate_and_close", func(t *testing.T) {
		t.Parallel()

		lang, err := tensorast.LanguageNamed("go")
		if err != nil {
			t.Fatalf("LanguageNamed(go): %v", err)
		}
		defer lang.Close()

		const tagsQ = "(function_declaration name: (identifier) @name) @definition.function"
		const pairs = 8
		var wg sync.WaitGroup
		for range pairs {
			cfg, err := tensorast.NewTagsConfiguration(lang, tagsQ, "")
			if err != nil {
				t.Fatalf("NewTagsConfiguration: %v", err)
			}
			wg.Add(2)
			go func() {
				defer wg.Done()
				for range 16 {
					_, _ = cfg.Generate(src)
				}
			}()
			go func() {
				defer wg.Done()
				cfg.Close()
				cfg.Close()
			}()
		}
		wg.Wait()
	})
}

func TestEditedTreeQueryAndShiftedRangesReparse(t *testing.T) {
	t.Parallel()

	jsonLang, err := tensorast.LanguageNamed("json")
	if err != nil {
		t.Fatalf("LanguageNamed(json): %v", err)
	}
	defer jsonLang.Close()

	// 1. Edited tree query: JSON `[1]`, insert space at byte 0, query with copy of
	//    tree.Source() and with nil must both return 1 match.
	tree, err := jsonLang.Parse([]byte("[1]"))
	if err != nil {
		t.Fatalf("Parse([1]): %v", err)
	}
	defer tree.Close()

	tree.Edit(tensorast.InputEdit{
		StartByte:   0,
		OldEndByte:  0,
		NewEndByte:  1,
		StartPoint:  tensorast.Point{Row: 0, Column: 0},
		OldEndPoint: tensorast.Point{Row: 0, Column: 0},
		NewEndPoint: tensorast.Point{Row: 0, Column: 1},
	})

	q, err := tensorast.NewQuery(jsonLang, `((number) @n (#eq? @n "1"))`)
	if err != nil {
		t.Fatalf("NewQuery: %v", err)
	}
	defer q.Close()

	resNil, err := q.ExecNode(tree.RootNode(), nil, nil)
	if err != nil {
		t.Fatalf("ExecNode(nil): %v", err)
	}
	if len(resNil.Matches) != 1 {
		t.Fatalf("ExecNode(nil) matches = %d, want 1", len(resNil.Matches))
	}

	resCopy, err := q.ExecNode(tree.RootNode(), tree.Source(), nil)
	if err != nil {
		t.Fatalf("ExecNode(tree.Source()): %v", err)
	}
	if len(resCopy.Matches) != 1 {
		t.Fatalf("ExecNode(tree.Source()) matches = %d, want 1", len(resCopy.Matches))
	}

	// 2. Shifted included ranges on reparse: JSON `x[1]` with range 1..4, insert `x` at 0 ->
	//    edited tree says 2..5, Reparse("xx[1]") must use 2..5.
	p := tensorast.NewParser()
	defer p.Close()
	if err := p.SetLanguage(jsonLang); err != nil {
		t.Fatalf("SetLanguage: %v", err)
	}
	if err := p.SetIncludedRanges([]tensorast.Range{{
		StartByte:  1,
		EndByte:    4,
		StartPoint: tensorast.Point{Row: 0, Column: 1},
		EndPoint:   tensorast.Point{Row: 0, Column: 4},
	}}); err != nil {
		t.Fatalf("SetIncludedRanges: %v", err)
	}
	rangedTree, err := p.Parse([]byte("x[1]"), nil)
	if err != nil {
		t.Fatalf("Parse(x[1]): %v", err)
	}
	defer rangedTree.Close()

	rangedTree.Edit(tensorast.InputEdit{
		StartByte:   0,
		OldEndByte:  0,
		NewEndByte:  1,
		StartPoint:  tensorast.Point{Row: 0, Column: 0},
		OldEndPoint: tensorast.Point{Row: 0, Column: 0},
		NewEndPoint: tensorast.Point{Row: 0, Column: 1},
	})

	reparsed, err := rangedTree.Reparse([]byte("xx[1]"))
	if err != nil {
		t.Fatalf("Reparse(xx[1]): %v", err)
	}
	defer reparsed.Close()
	if reparsed.HasError() {
		t.Fatalf("reparsed.HasError() = true, sexp = %s", reparsed.RootNode().ToSexp())
	}
	gotRanges, err := reparsed.IncludedRanges()
	if err != nil {
		t.Fatalf("IncludedRanges: %v", err)
	}
	if len(gotRanges) != 1 || gotRanges[0].StartByte != 2 || gotRanges[0].EndByte != 5 {
		t.Fatalf("IncludedRanges() = %+v, want [2..5]", gotRanges)
	}
}

func TestTagsGenerateRejectsInvalidUTF8(t *testing.T) {
	t.Parallel()

	lang, err := tensorast.LanguageNamed("go")
	if err != nil {
		t.Fatalf("LanguageNamed(go): %v", err)
	}
	defer lang.Close()

	cfg, err := tensorast.NewTagsConfiguration(
		lang,
		"(function_declaration name: (identifier) @name) @definition.function",
		"",
	)
	if err != nil {
		t.Fatalf("NewTagsConfiguration: %v", err)
	}
	defer cfg.Close()

	_, err = cfg.Generate([]byte("package p\n// \xff\nfunc A() {}\n"))
	if !errors.Is(err, tensorast.ErrInvalidUTF8) {
		t.Fatalf("Generate(invalid UTF-8) err = %v, want ErrInvalidUTF8", err)
	}
}
